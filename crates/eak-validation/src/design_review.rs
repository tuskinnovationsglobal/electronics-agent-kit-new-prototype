//! Design review checks (ERC-026..032): what a senior engineer looks for in a schematic review
//! that connectivity alone does not show: decoupling per supply pin, I2C pull-ups, floating control
//! pins, USB-C CC termination, crystal load capacitors, regulator capacitors and LED current
//! limiting.
//!
//! These are heuristics on names, pin types and values, so findings are warnings (an LED straight
//! across a supply is an error). A part or net a rule cannot judge is returned as not checked
//! with the reason, which makes the rule UNKNOWN; it never passes silently.
//!
//! How things are recognised:
//! * component class: the library `category` first, then the reference prefix (`refdes_prefix`,
//!   else the placed reference). A discrete class or an unknown part with a supply pin (more than
//!   two pins, one of them a non-ground `PowerIn`) is treated as an IC;
//! * ground net: `erc::is_ground_net` on the last part of the name without trailing digits, or a
//!   net whose only power pins are ground pins;
//! * supply net: a power port, a power output, a non-ground power input, or a rail name (`+5V`,
//!   `3V3`, `VCC`, `VBUS`, ...);
//! * supply pin: a non-ground `PowerIn` pin, or a passive pin with a supply name;
//! * regulator: "regulator", "LDO", "buck", "boost" or "SMPS" in the category or name, or an IC
//!   with a VIN-like power input and a power output, VOUT or switch pin.

use crate::erc::{is_ground_net, is_supply_pin};
use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::{ComponentDef, Id, PinType, Point, Project, SymbolInstance, SymbolPin};
use eak_engineering::calc::parse_value;
use eak_engineering::netlist::{Net, Netlist, PinRef};
use std::collections::{BTreeMap, BTreeSet};

/// The largest capacitor that decouples an IC's supply pin; larger ones are bulk storage.
const LOCAL_MAX_F: f64 = 4.7e-6;
/// The smallest bulk capacitor, and the smallest regulator output capacitor when the part has no
/// `output_capacitance_min` rating.
const STORAGE_MIN_F: f64 = 1e-6;
/// An IC with this many supply pins on a net wants a bulk capacitor besides the local ones.
const BULK_PINS: usize = 3;
/// A resistor up to this value in series with a capacitor adds ESR; the capacitor still counts.
const ESR_MAX_OHM: f64 = 1.0;
/// Series resistors up to this value keep an I2C line one line (damping resistors).
const I2C_SERIES_MAX_OHM: f64 = 470.0;
/// I2C low-level output: 3 mA at 0.4 V, which sets the smallest pull-up.
const I2C_SINK_A: f64 = 3e-3;
const I2C_VOL_V: f64 = 0.4;
/// Smallest pull-up when the voltage of the pull-up rail is not declared.
const I2C_MIN_OHM: f64 = 1000.0;
/// USB Type-C sink termination Rd and its accepted deviation.
const CC_RD_OHM: f64 = 5100.0;
const CC_RD_TOLERANCE: f64 = 0.1;
/// Stray capacitance range assumed for the crystal load formula.
const STRAY_MIN_F: f64 = 2e-12;
const STRAY_MAX_F: f64 = 7e-12;
/// Largest relative difference between the two load capacitors.
const LOAD_MATCH: f64 = 0.1;

pub(crate) fn rules() -> Vec<RuleInfo> {
    let src = "EAK design review heuristic (eak-validation::design_review)";
    vec![
        rule(
            "ERC-026",
            "Decoupling capacitor per supply pin",
            "every supply pin of an IC needs its own capacitor to ground of at most 4.7 uF on its net; larger ones, one per regulator on the net and the bulk capacitor of an IC with three or more supply pins do not count",
            src,
        ),
        rule(
            "ERC-027",
            "I2C pull-ups",
            "each SDA/SCL line needs exactly one pull-up to a supply, not below (V - 0.4 V) / 3 mA (1 kOhm when the rail voltage is not declared)",
            src,
        ),
        rule(
            "ERC-028",
            "Floating control pin",
            "enable, reset, boot and chip-select inputs are driven, pulled, tied or marked no-connect",
            src,
        ),
        rule(
            "ERC-029",
            "USB-C CC termination",
            "a USB-C receptacle used as a sink needs its own 5.1 kOhm +/-10 % resistor from CC1 and from CC2 to ground",
            src,
        ),
        rule(
            "ERC-030",
            "Crystal load capacitors",
            "a capacitor to ground on each crystal pin, equal within 10 %, and C = 2 (CL - Cstray) for Cstray 2 to 7 pF when the part has a load_capacitance rating",
            src,
        ),
        rule(
            "ERC-031",
            "Regulator input and output capacitors",
            "a capacitor to ground on each regulator input and output net (behind the inductor or diode for a switching regulator, also across the coupling capacitor of a SEPIC, Zeta or Cuk converter); per output one of at least output_capacitance_min (1 uF when the part has no such rating), besides one bulk capacitor per IC with three or more supply pins on the net",
            src,
        ),
        rule(
            "ERC-032",
            "LED without current limiting",
            "an LED between a supply, ground or a driving IC pin needs a series resistance; straight across a supply is an error",
            src,
        ),
    ]
}

/// What these rules do not cover, for the report's limitations.
pub(crate) fn limitations() -> Vec<String> {
    vec![
        "ERC-026..032 are name, pin-type and value heuristics; a warning needs an engineer's judgement and no finding does not prove the circuit".into(),
        "ERC-026 counts capacitors per net against supply pins and names the pins left over by distance on the sheet: the count is reliable, the pin named is a guess, and an extra capacitor on one IC can hide a missing one on another".into(),
        "ERC-027 finds a bus by a pin named only SDA/SCL or a net named SDA/SCL; a multi-function pin alone does not make one, and pull-ups inside an IC are not known".into(),
        "ERC-028 knows control pins by name only: strapping pins named as plain GPIO (ESP32 IO0, IO2, IO8, IO9 and similar) are not checked, nor is the level a pin is tied to".into(),
        "ERC-030 does not know load capacitors built into the oscillator pins of an IC".into(),
        "ERC-031 does not check input capacitance, ESR, DC bias loss or voltage, and assumes 1 uF as the smallest output capacitor when the part has no output_capacitance_min rating".into(),
        "ERC-031 does not recognise the output of a converter with a transformer, a transistor as rectifier or no switch pin: it is UNKNOWN until a person declares it (eak converter-output)".into(),
        "ERC-032 checks that a series resistance exists, not the resulting LED current".into(),
    ]
}

/// Findings for ERC-026..032, and per rule the reasons a part or net was not checked.
pub(crate) fn check(
    p: &Project,
    nl: &Netlist,
    f: &mut Vec<Finding>,
) -> Vec<(&'static str, String)> {
    let c = Ctx::new(p, nl);
    let mut out = Out {
        f,
        unknown: BTreeMap::new(),
    };
    for s in p.schematic.symbols.values() {
        if !p.library.contains_key(&s.component_id) {
            for r in rules() {
                let why = format!("{}: no library definition", s.refdes);
                out.unknown.entry(r.id).or_default().push(why);
            }
        }
    }
    decoupling(&c, &mut out);
    i2c_pull_ups(&c, &mut out);
    control_pins(&c, &mut out);
    usb_c_termination(&c, &mut out);
    crystal_load(&c, &mut out);
    regulator_capacitors(&c, &mut out);
    led_current(&c, &mut out);
    let mut reasons = vec![];
    for r in RULE_IDS {
        if let Some(mut why) = out.unknown.remove(r) {
            let more = why.len().saturating_sub(10);
            why.truncate(10);
            let tail = match more {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            reasons.push((r, format!("not checked: {}{tail}", why.join("; "))));
        }
    }
    reasons
}

const RULE_IDS: [&str; 7] = [
    "ERC-026", "ERC-027", "ERC-028", "ERC-029", "ERC-030", "ERC-031", "ERC-032",
];

struct Out<'f> {
    f: &'f mut Vec<Finding>,
    unknown: BTreeMap<String, Vec<String>>,
}

impl Out<'_> {
    fn warn(&mut self, rule: &str, msg: String, at: Place, key: &str, fix: String) {
        let found = finding(rule, Warning, msg, at.objects, at.point);
        self.f.push(found.key(key).fix(fix));
    }

    fn not_checked(&mut self, rule: &str, why: String) {
        self.unknown.entry(rule.into()).or_default().push(why);
    }
}

/// The objects a finding is about and where it is on the sheet.
struct Place {
    objects: Vec<Id>,
    point: Option<Point>,
}

// ---- Names and values

/// Upper-case words of a name: `~{RESET}` is RESET, `PB7/I2C1_SDA` is PB7, I2C1, SDA.
fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_uppercase())
        .collect()
}

/// A word without its trailing index: `VDD2` is VDD.
fn stem(word: &str) -> &str {
    word.trim_end_matches(|c: char| c.is_ascii_digit())
}

fn has_word(words: &[String], list: &str) -> bool {
    list.split(' ').any(|w| words.iter().any(|t| t == w))
}

fn ground_pin(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let named = "VEE V- 0V EP EPAD PAD".split(' ').any(|w| w == n);
    named || n.contains("GND") || ["VSS", "AVSS", "DVSS"].iter().any(|w| n.starts_with(w))
}

/// The switching node of a DC-DC converter.
fn switch_node(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    "SW LX PH PHASE".split(' ').any(|w| w == stem(&n))
}

/// The bootstrap pin of a converter: its capacitor goes to the switch node, not to ground.
fn bootstrap(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    "BOOT BST CBOOT".split(' ').any(|w| w == stem(&n))
}

fn supply_pin(pin: &SymbolPin) -> bool {
    if ground_pin(&pin.name) || switch_node(&pin.name) || bootstrap(&pin.name) {
        return false;
    }
    match pin.electrical_type {
        PinType::PowerIn => true,
        PinType::Passive => is_supply_pin(&pin.name),
        _ => false,
    }
}

/// `3V3`, `5V`, `12V`.
fn voltage_word(word: &str) -> bool {
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    word.split_once('V')
        .is_some_and(|(a, b)| !a.is_empty() && digits(a) && digits(b))
}

/// A net name made only of rail words: `+5V`, `VCC_3V3`, `VBUS`; not `VBAT_SENSE`.
fn rail_name(name: &str) -> bool {
    let words = tokens(name);
    let rails = "VCC VDD VDDA VDDIO VCCIO VBUS VBAT VIN VSYS AVDD AVCC DVDD";
    let rail = |t: &String| voltage_word(t) || rails.split(' ').any(|w| w == stem(t));
    let index = |t: &String| t.chars().all(|c| c.is_ascii_digit());
    words.iter().any(rail) && words.iter().all(|t| rail(t) || index(t))
}

fn base_name(net: &str) -> &str {
    net.rsplit('/').next().unwrap_or(net)
}

fn ground(net: &Net) -> bool {
    let named = |n: &str| is_ground_net(n) || is_ground_net(stem(base_name(n)));
    if named(&net.name) || net.label_names.iter().any(|n| named(n)) {
        return true;
    }
    let power = |ground: bool| {
        net.pins
            .iter()
            .any(|q| q.electrical_type == PinType::PowerIn && ground_pin(&q.pin_name) == ground)
    };
    let driven = net
        .pins
        .iter()
        .any(|q| q.electrical_type == PinType::PowerOut);
    power(true) && !power(false) && !driven && !rail_name(base_name(&net.name))
}

/// Whether a net that is not ground is a supply.
fn supply(net: &Net) -> bool {
    let named = net.label_names.iter().any(|n| rail_name(n));
    let fed = net.pins.iter().any(|q| match q.electrical_type {
        PinType::PowerOut => true,
        PinType::PowerIn => !ground_pin(&q.pin_name),
        _ => false,
    });
    net.has_power_port || named || fed
}

/// The leading value of a part's value text (`100nF/16V X7R`, `5.1 kΩ 1%`), in base units.
pub(crate) fn leading_value(text: &str) -> Option<f64> {
    let text = text.replace('\u{3bc}', "u").replace('\u{2126}', "Ω");
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || "/|;_".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    let first = *words.first()?;
    let unit = words
        .get(1)
        .filter(|w| w.starts_with(|c: char| c.is_alphabetic()));
    let mut value = first.to_string();
    if let (Ok(_), Some(unit)) = (first.parse::<f64>(), unit) {
        value.push_str(unit);
    }
    if let Some(i) = value.to_ascii_lowercase().find("ohm") {
        value.truncate(i);
    }
    parse_value(&value).filter(|v| v.is_finite() && *v >= 0.0)
}

/// Capacitance in farads; a value with no unit or prefix (`104`) is not one.
fn farads(value: &str) -> Option<f64> {
    leading_value(value).filter(|v| *v > 0.0 && *v < 1.0)
}

fn ohm_text(r: f64) -> String {
    if r >= 1000.0 {
        format!("{} kΩ", (r / 10.0).round() / 100.0)
    } else {
        format!("{} Ω", (r * 10.0).round() / 10.0)
    }
}

/// Picofarads rounded to 0.01 pF.
fn pf(c: f64) -> f64 {
    (c * 1e14).round() / 100.0
}

// ---- Component classes

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Resistor,
    Capacitor,
    Inductor,
    Ferrite,
    Diode,
    Led,
    Crystal,
    Connector,
    Transistor,
    Switch,
    Fuse,
    Ic,
    Other,
}

fn category_kind(category: &str) -> Option<Kind> {
    let words = tokens(category);
    let classes = [
        (Kind::Capacitor, "CAPACITOR CAPACITORS MLCC"),
        (Kind::Resistor, "RESISTOR RESISTORS"),
        (Kind::Ferrite, "FERRITE FERRITES"),
        (Kind::Inductor, "INDUCTOR INDUCTORS"),
        (Kind::Connector, "CONNECTOR CONNECTORS HEADER HEADERS"),
        (Kind::Crystal, "CRYSTAL CRYSTALS RESONATOR RESONATORS"),
        (Kind::Ic, "DRIVER DRIVERS REGULATOR REGULATORS IC ICS"),
        (Kind::Transistor, "TRANSISTOR TRANSISTORS MOSFET MOSFETS"),
        (Kind::Led, "LED LEDS"),
        (Kind::Diode, "DIODE DIODES TVS"),
        (Kind::Fuse, "FUSE FUSES"),
        (Kind::Ic, "MCU MICROCONTROLLER MICROCONTROLLERS POWER"),
        (Kind::Ic, "SENSOR SENSORS MEMORY FPGA AMPLIFIER AMPLIFIERS"),
        (Kind::Switch, "SWITCH SWITCHES BUTTON BUTTONS"),
    ];
    classes
        .iter()
        .find(|(_, list)| has_word(&words, list))
        .map(|(kind, _)| *kind)
}

fn prefix_kind(refdes: &str) -> Kind {
    let prefix: String = refdes
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    match prefix.to_ascii_uppercase().as_str() {
        "R" | "RN" => Kind::Resistor,
        "C" => Kind::Capacitor,
        "L" => Kind::Inductor,
        "FB" => Kind::Ferrite,
        "D" => Kind::Diode,
        "LED" => Kind::Led,
        "Y" | "X" | "XTAL" => Kind::Crystal,
        "J" | "P" | "CN" | "CON" | "USB" | "TB" => Kind::Connector,
        "Q" => Kind::Transistor,
        "SW" | "S" => Kind::Switch,
        "F" => Kind::Fuse,
        "U" | "IC" => Kind::Ic,
        _ => Kind::Other,
    }
}

pub(crate) fn kind_of(s: &SymbolInstance, def: &ComponentDef) -> Kind {
    let refdes = if def.refdes_prefix.is_empty() {
        &s.refdes
    } else {
        &def.refdes_prefix
    };
    let kind = category_kind(&def.category).unwrap_or_else(|| prefix_kind(refdes));
    let pins = &def.symbol.pins;
    let powered = pins
        .iter()
        .any(|q| q.electrical_type == PinType::PowerIn && !ground_pin(&q.name));
    let discrete = [
        Kind::Diode,
        Kind::Led,
        Kind::Crystal,
        Kind::Transistor,
        Kind::Switch,
        Kind::Other,
    ];
    if powered && pins.len() > 2 && discrete.contains(&kind) {
        return Kind::Ic;
    }
    let text = tokens(&format!("{} {}", def.name, s.value));
    match kind {
        // Two-pin parts filed under an IC category (references, thermistors).
        Kind::Ic if pins.len() <= 2 => Kind::Other,
        Kind::Diode if has_word(&text, "LED") => Kind::Led,
        k => k,
    }
}

// ---- Connectivity around a part

struct Part<'a> {
    s: &'a SymbolInstance,
    def: &'a ComponentDef,
    kind: Kind,
}

impl Part<'_> {
    fn words(&self) -> Vec<String> {
        tokens(&format!("{} {}", self.def.category, self.def.name))
    }

    fn has_switch_node(&self) -> bool {
        self.def.symbol.pins.iter().any(|q| switch_node(&q.name))
    }
}

struct Ctx<'a> {
    p: &'a Project,
    nl: &'a Netlist,
    parts: BTreeMap<&'a str, Part<'a>>,
    nc: BTreeSet<(&'a str, &'a str)>,
    grounds: BTreeSet<&'a str>,
    supplies: BTreeSet<&'a str>,
}

impl<'a> Ctx<'a> {
    fn new(p: &'a Project, nl: &'a Netlist) -> Ctx<'a> {
        let mut parts = BTreeMap::new();
        for s in p.schematic.symbols.values() {
            if let Some(def) = p.library.get(&s.component_id) {
                let kind = kind_of(s, def);
                parts.insert(s.id.as_str(), Part { s, def, kind });
            }
        }
        let nc = p
            .schematic
            .no_connects
            .values()
            .map(|n| (n.symbol_id.as_str(), n.pin.as_str()))
            .collect();
        let mut grounds = BTreeSet::new();
        let mut supplies = BTreeSet::new();
        for net in nl.nets.values() {
            if ground(net) {
                grounds.insert(net.name.as_str());
            } else if supply(net) {
                supplies.insert(net.name.as_str());
            }
        }
        Ctx {
            p,
            nl,
            parts,
            nc,
            grounds,
            supplies,
        }
    }

    fn is_ground(&self, net: &str) -> bool {
        self.grounds.contains(net)
    }

    fn is_supply(&self, net: &str) -> bool {
        self.supplies.contains(net)
    }

    fn is_nc(&self, part: &Part, pin: &str) -> bool {
        self.nc.contains(&(part.s.id.as_str(), pin))
    }

    fn of_kind(&self, kind: Kind) -> Vec<&Part<'a>> {
        let mut v: Vec<&Part<'a>> = self.parts.values().filter(|x| x.kind == kind).collect();
        v.sort_by(|a, b| (&a.s.refdes, &a.s.id).cmp(&(&b.s.refdes, &b.s.id)));
        v
    }

    fn net_of(&self, part: &Part, pin: &str) -> Option<&'a Net> {
        let nl = self.nl;
        let name = nl.pin_net.get(&(part.s.id.clone(), pin.to_string()))?;
        nl.nets.get(name)
    }

    /// The net of a pin that is wired or labelled; a lone pin is ERC-001's.
    fn wired(&self, part: &Part, pin: &str) -> Option<&'a Net> {
        self.net_of(part, pin)
            .filter(|n| n.pins.len() + n.label_ids.len() > 1)
    }

    /// Pins on a net with their parts.
    fn on(&self, net: &str) -> Vec<(&'a PinRef, &Part<'a>)> {
        let nl = self.nl;
        let mut v = vec![];
        for pin in nl.nets.get(net).into_iter().flat_map(|n| &n.pins) {
            if let Some(part) = self.parts.get(pin.symbol_id.as_str()) {
                v.push((pin, part));
            }
        }
        v
    }

    /// Parts of one kind on a net, each once.
    fn parts_on(&self, net: &str, kind: Kind) -> Vec<&Part<'a>> {
        let mut seen = BTreeSet::new();
        let mut v = vec![];
        for (pin, part) in self.on(net) {
            if part.kind == kind && seen.insert(pin.symbol_id.as_str()) {
                v.push(part);
            }
        }
        v
    }

    /// The other net of a two-terminal part; `None` with more pins or both ends on `net`.
    fn other_end(&self, part: &Part, net: &str) -> Option<&'a str> {
        let [a, b] = part.def.symbol.pins.as_slice() else {
            return None;
        };
        let a = self.net_of(part, &a.number)?.name.as_str();
        let b = self.net_of(part, &b.number)?.name.as_str();
        match (a == net, b == net) {
            (true, false) => Some(b),
            (false, true) => Some(a),
            _ => None,
        }
    }

    /// The other nets of a part with any number of pins (a coupled inductor, a double diode).
    fn far_nets(&self, part: &Part, net: &str) -> BTreeSet<&'a str> {
        let pins = part.def.symbol.pins.iter();
        pins.filter_map(|q| self.net_of(part, &q.number))
            .map(|n| n.name.as_str())
            .filter(|n| *n != net)
            .collect()
    }

    /// Capacitors from a net to ground.
    fn caps_to_ground(&self, net: &str) -> Vec<&Part<'a>> {
        let mut caps = self.parts_on(net, Kind::Capacitor);
        caps.retain(|cap| {
            cap.def.symbol.pins.iter().any(|q| {
                self.net_of(cap, &q.number)
                    .is_some_and(|n| self.is_ground(&n.name))
            })
        });
        caps
    }

    /// Capacitors from a net to ground, also behind a small series (ESR) resistor.
    fn rail_caps(&self, net: &str) -> Vec<&Part<'a>> {
        let mut caps = self.caps_to_ground(net);
        for (r, other) in self.resistors(net) {
            let esr = leading_value(&r.s.value).is_some_and(|v| v <= ESR_MAX_OHM);
            if esr && !self.is_ground(other) && !self.is_supply(other) {
                caps.extend(self.caps_to_ground(other));
            }
        }
        caps
    }

    /// Two-terminal resistors on a net with their other net.
    fn resistors(&self, net: &str) -> Vec<(&Part<'a>, &'a str)> {
        let mut v = vec![];
        for r in self.parts_on(net, Kind::Resistor) {
            if let Some(other) = self.other_end(r, net) {
                v.push((r, other));
            }
        }
        v
    }

    /// A resistor network on a net: which of its pins belong together is not known.
    fn network(&self, net: &str) -> Option<&Part<'a>> {
        let mut v = self.parts_on(net, Kind::Resistor);
        v.retain(|r| r.def.symbol.pins.len() > 2);
        v.first().copied()
    }

    fn place(&self, part: &Part, pin: &str) -> Place {
        Place {
            objects: vec![part.s.id.clone()],
            point: self.p.pin_position(part.s, pin),
        }
    }
}

fn names(parts: &[&Part]) -> String {
    let v: Vec<&str> = parts.iter().map(|x| x.s.refdes.as_str()).collect();
    v.join(", ")
}

// ---- Regulators, ERC-026 and ERC-031

fn is_regulator(part: &Part) -> bool {
    if part.kind != Kind::Ic {
        return false;
    }
    // A person who names its output says that it is one.
    if part.s.converter_output.is_some() {
        return true;
    }
    if has_word(&part.words(), "REGULATOR REGULATORS LDO BUCK BOOST SMPS") {
        return true;
    }
    let pins = &part.def.symbol.pins;
    let input = pins
        .iter()
        .any(|q| q.electrical_type == PinType::PowerIn && input_name(&q.name));
    let output = pins.iter().any(|q| {
        q.electrical_type == PinType::PowerOut || output_name(&q.name) || switch_node(&q.name)
    });
    input && output
}

/// Whether this pin of a placed part is the output or the switch node of a converter.
pub(crate) fn converter_drives(s: &SymbolInstance, def: &ComponentDef, pin: &str) -> bool {
    let kind = kind_of(s, def);
    is_regulator(&Part { s, def, kind }) && (output_name(pin) || switch_node(pin))
}

pub(crate) fn input_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    "VIN PVIN AVIN IN VI".split(' ').any(|w| w == stem(&n))
}

fn output_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    "VOUT VO OUT".split(' ').any(|w| w == stem(&n))
}

/// The input and output nets of a regulator, each with the pin (and inductor) that leads to it.
struct Rails<'a> {
    inputs: BTreeMap<&'a str, String>,
    outputs: BTreeMap<&'a str, String>,
    /// Why a side could not be found.
    unknown: Vec<String>,
}

fn rails<'a>(c: &Ctx<'a>, part: &Part<'a>) -> Rails<'a> {
    let mut r = Rails {
        inputs: BTreeMap::new(),
        outputs: BTreeMap::new(),
        unknown: vec![],
    };
    let refdes = &part.s.refdes;
    let pins = &part.def.symbol.pins;
    let is_input = |q: &SymbolPin| supply_pin(q) || input_name(&q.name);
    let is_output = |q: &SymbolPin| {
        let power = q.electrical_type == PinType::PowerOut;
        let special = ground_pin(&q.name) || switch_node(&q.name) || bootstrap(&q.name);
        !special && (power || output_name(&q.name))
    };
    for q in pins {
        let Some(net) = c.wired(part, &q.number) else {
            continue;
        };
        if c.is_ground(&net.name) {
            continue;
        }
        let side = if is_input(q) {
            &mut r.inputs
        } else if is_output(q) {
            &mut r.outputs
        } else {
            continue;
        };
        side.entry(net.name.as_str())
            .or_insert_with(|| q.name.clone());
    }
    if !pins.iter().any(is_input) {
        let why = format!("{refdes}: no input pin recognised (VIN, IN or a power input)");
        r.unknown.push(why);
    }
    let named_output = pins.iter().any(|q| output_name(&q.name));
    let switches: Vec<&SymbolPin> = pins.iter().filter(|q| switch_node(&q.name)).collect();
    if switches.is_empty() && !pins.iter().any(is_output) {
        let why = format!("{refdes}: no output pin recognised (VOUT, OUT or a power output)");
        r.unknown.push(why);
    }
    let switch_nets: BTreeSet<&str> = switches
        .iter()
        .filter_map(|q| c.net_of(part, &q.number))
        .map(|n| n.name.as_str())
        .collect();
    let mut found = BTreeMap::new();
    for net in &switch_nets {
        for l in c.parts_on(net, Kind::Inductor) {
            let Some(other) = c.other_end(l, net) else {
                continue;
            };
            let boost = r.inputs.contains_key(other) || switch_nets.contains(other);
            if !boost && !c.is_ground(other) {
                found.insert(other, format!("output through {}", l.s.refdes));
            }
        }
        // A boost converter's output is behind its rectifier diode.
        for d in c.parts_on(net, Kind::Diode) {
            if let Some(other) = c.other_end(d, net).filter(|n| !c.is_ground(n)) {
                if !r.inputs.contains_key(other) {
                    found.insert(other, format!("output through {}", d.s.refdes));
                }
            }
        }
    }
    if found.is_empty() {
        let boot = pins.iter().filter(|q| bootstrap(&q.name));
        let boot: BTreeSet<&str> = boot
            .filter_map(|q| c.net_of(part, &q.number))
            .map(|n| n.name.as_str())
            .collect();
        for net in &switch_nets {
            for cap in c.parts_on(net, Kind::Capacitor) {
                let node = c
                    .other_end(cap, net)
                    .filter(|n| !c.is_ground(n) && !boot.contains(n) && !r.inputs.contains_key(n));
                let inner = |n: &str| switch_nets.contains(n) || r.inputs.contains_key(n);
                for (out, by) in node.into_iter().flat_map(|n| behind_coupling(c, n, inner)) {
                    let cap = &cap.s.refdes;
                    found.insert(out, format!("output through {by}, coupled by {cap}"));
                }
            }
        }
    }
    let mut lost = vec![];
    if !switches.is_empty() && found.is_empty() && !named_output {
        lost.push(format!(
            "{refdes}: no output found behind its switch pin (inductor or diode, also behind a coupling capacitor)"
        ));
    }
    match part.s.converter_output.as_deref() {
        Some(net) => match declared_output(c, part, &r.inputs, &switch_nets, net) {
            Ok(net) => {
                found.entry(net).or_insert_with(|| DECLARED.to_string());
                r.unknown
                    .retain(|why| !why.contains("no output pin recognised"));
            }
            Err(why) => r.unknown.push(why),
        },
        None => r.unknown.append(&mut lost),
    }
    for (net, how) in found {
        r.outputs.entry(net).or_insert(how);
    }
    r
}

/// How [`rails`] names an output a person declared.
const DECLARED: &str = "output declared by a person";

/// The outputs of a converter whose energy crosses a capacitor from the switch node to `node`:
/// * SEPIC: an inductor from `node` to ground, a diode from `node` to the output;
/// * Zeta and Cuk (inverting): a diode between `node` and ground, an inductor from `node` to the
///   output.
///
/// The two inductors may share a core and be one part; `inner` says which nets are the input or
/// the switch node. Each output comes with the part that leads to it.
fn behind_coupling<'a>(
    c: &Ctx<'a>,
    node: &'a str,
    inner: impl Fn(&str) -> bool,
) -> Vec<(&'a str, String)> {
    let coils = c.parts_on(node, Kind::Inductor);
    let diodes = c.parts_on(node, Kind::Diode);
    let grounded = |part: &Part| c.far_nets(part, node).iter().any(|n| c.is_ground(n));
    let lead = if coils.iter().any(|l| grounded(l)) && !diodes.iter().any(|d| grounded(d)) {
        diodes
    } else if diodes.iter().any(|d| grounded(d)) {
        coils
    } else {
        return vec![];
    };
    let mut out = vec![];
    for part in lead {
        let mut ends = c.far_nets(part, node);
        ends.retain(|n| !c.is_ground(n) && !inner(n));
        // More than one net left: which winding is the output is not known.
        if let (Some(net), 1) = (ends.first(), ends.len()) {
            out.push((*net, part.s.refdes.clone()));
        }
    }
    out
}

/// Whether `net` can be the output of the converter `part`: a net of the design that is neither
/// ground, nor its input, nor its switch node, and that its circuit leads to through inductors,
/// diodes, capacitors, transistors or a transformer.
fn declared_output<'a>(
    c: &Ctx<'a>,
    part: &Part<'a>,
    inputs: &BTreeMap<&'a str, String>,
    switch_nets: &BTreeSet<&'a str>,
    net: &str,
) -> Result<&'a str, String> {
    let refdes = &part.s.refdes;
    let no = |why: &str| Err(format!("{net} cannot be the output of {refdes}: {why}"));
    let Some((net_name, _)) = c.nl.nets.get_key_value(net) else {
        return no("there is no such net");
    };
    if c.is_ground(net) {
        return no("it is ground");
    }
    if inputs.contains_key(net) {
        return no("it is the input");
    }
    if switch_nets.contains(net) {
        return no("it is the switch node");
    }
    let mut open: Vec<&str> = c.far_nets(part, "").into_iter().collect();
    let mut seen: BTreeSet<&str> = open.iter().copied().collect();
    while let Some(here) = open.pop() {
        if here == net {
            return Ok(net_name.as_str());
        }
        if c.is_ground(here) || inputs.contains_key(here) {
            continue;
        }
        for (_, by) in c.on(here) {
            let carries = match by.kind {
                Kind::Inductor | Kind::Diode | Kind::Capacitor | Kind::Transistor => true,
                Kind::Ferrite | Kind::Fuse => true,
                _ => has_word(&by.words(), "TRANSFORMER TRANSFORMERS"),
            };
            if carries {
                let next = c.far_nets(by, here).into_iter();
                open.extend(next.filter(|n| seen.insert(*n)));
            }
        }
    }
    no("no inductor, diode, transistor, capacitor or transformer leads to it from the converter")
}

/// Why `net` cannot be declared as the output of the converter `symbol_id` (ADR-0130), `None` when
/// it can. A declared output is then checked like a recognised one.
pub fn converter_output_problem(p: &Project, symbol_id: &str, net: &str) -> Option<String> {
    let nl = eak_engineering::netlist::build(p);
    let c = Ctx::new(p, &nl);
    let part = c.parts.get(symbol_id)?;
    if part.kind != Kind::Ic {
        return Some(format!("{} is not a converter IC", part.s.refdes));
    }
    let r = rails(&c, part);
    let pins = part.def.symbol.pins.iter().filter(|q| switch_node(&q.name));
    let switch_nets = pins
        .filter_map(|q| c.net_of(part, &q.number))
        .map(|n| n.name.as_str())
        .collect();
    declared_output(&c, part, &r.inputs, &switch_nets, net).err()
}

/// A supply pin of an IC.
type SupplyPin<'c, 'a> = (&'c Part<'a>, &'a SymbolPin);

/// What wants a capacitor on a supply net: supply pins of ICs, and regulators.
#[derive(Default)]
struct Need<'c, 'a> {
    pins: Vec<SupplyPin<'c, 'a>>,
    regulators: Vec<&'c Part<'a>>,
}

impl<'c, 'a> Need<'c, 'a> {
    /// ICs with so many supply pins on the net that they want a bulk capacitor too.
    fn bulk_users(&self) -> Vec<&'c Part<'a>> {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        let mut v = vec![];
        for (part, _) in &self.pins {
            let n = count.entry(part.s.id.as_str()).or_default();
            *n += 1;
            if *n == BULK_PINS {
                v.push(*part);
            }
        }
        v
    }
}

fn supply_needs<'c, 'a>(c: &'c Ctx<'a>) -> BTreeMap<&'a str, Need<'c, 'a>> {
    let mut needs: BTreeMap<&'a str, Need<'c, 'a>> = BTreeMap::new();
    for part in c.of_kind(Kind::Ic) {
        // A clamp on the rail draws no supply current.
        if part
            .def
            .ratings
            .iter()
            .any(|r| r.name == "reverse_standoff_voltage")
        {
            continue;
        }
        if is_regulator(part) {
            let r = rails(c, part);
            let nets: BTreeSet<&str> = r.inputs.keys().chain(r.outputs.keys()).copied().collect();
            for net in nets {
                needs.entry(net).or_default().regulators.push(part);
            }
            continue;
        }
        let mut seen = BTreeSet::new();
        for q in part.def.symbol.pins.iter().filter(|q| supply_pin(q)) {
            let Some(net) = c.wired(part, &q.number) else {
                continue;
            };
            let net = net.name.as_str();
            // Pins drawn on top of each other are one supply pin group.
            let drawn = (net, q.name.as_str(), q.position.x, q.position.y);
            if !c.is_ground(net) && seen.insert(drawn) {
                needs.entry(net).or_default().pins.push((part, q));
            }
        }
    }
    needs
}

/// Capacitance of a part, 0 when its value cannot be read.
fn cap_size(part: &Part) -> f64 {
    farads(&part.s.value).unwrap_or(0.0)
}

/// The supply pins left without a capacitor when each capacitor serves one pin, nearest pairs
/// on the sheet first.
fn bare_pins<'c, 'a>(
    c: &Ctx,
    pins: &[SupplyPin<'c, 'a>],
    caps: &[&Part],
) -> Vec<SupplyPin<'c, 'a>> {
    let mut pairs = vec![];
    for (i, (part, q)) in pins.iter().enumerate() {
        let pin = c.p.pin_position(part.s, &q.number);
        let at = pin.unwrap_or(part.s.position);
        for (k, cap) in caps.iter().enumerate() {
            let to = cap.s.position;
            let far = ((at.x - to.x) as f64).hypot((at.y - to.y) as f64);
            pairs.push((part.s.sheet_id != cap.s.sheet_id, far, i, k));
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let (mut served, mut used) = (BTreeSet::new(), BTreeSet::new());
    for (_, _, i, k) in pairs {
        if !served.contains(&i) && !used.contains(&k) {
            served.insert(i);
            used.insert(k);
        }
    }
    let all = pins.iter().enumerate();
    let left = all.filter(|(i, _)| !served.contains(i));
    left.map(|(_, pin)| *pin).collect()
}

/// ERC-026: a local capacitor to ground for every supply pin of an IC.
fn decoupling(c: &Ctx, out: &mut Out) {
    for part in c.of_kind(Kind::Ic) {
        let (refdes, pins) = (&part.s.refdes, &part.def.symbol.pins);
        if !is_regulator(part) && !pins.iter().any(supply_pin) {
            let why = format!("{refdes}: no supply pin in its library definition");
            out.not_checked("ERC-026", why);
        }
    }
    for (net, need) in supply_needs(c) {
        if need.pins.is_empty() {
            continue;
        }
        let caps = c.rail_caps(net);
        let mut local = caps.clone();
        local.retain(|x| cap_size(x) <= LOCAL_MAX_F * 1.001);
        local.sort_by(|a, b| {
            let size = cap_size(b).total_cmp(&cap_size(a));
            size.then_with(|| a.s.refdes.cmp(&b.s.refdes))
        });
        // Regulators and bulk storage use the larger capacitors first. What they still lack comes
        // out of the local ones: any size for a regulator, 1 µF and up for bulk storage.
        let big = caps.len() - local.len();
        let regulators = need.regulators.len();
        let lacking = regulators.saturating_sub(big);
        let claims = (regulators + need.bulk_users().len()).saturating_sub(big);
        let first = local.iter().take(claims);
        let storage = first.filter(|x| cap_size(x) >= STORAGE_MIN_F * 0.999);
        let taken = storage.count().max(lacking).min(local.len());
        let local = local.split_off(taken);

        let bare = bare_pins(c, &need.pins, &local);
        let Some((first, first_pin)) = bare.first() else {
            let mut unread = local.clone();
            unread.retain(|x| farads(&x.s.value).is_none());
            if local.len() - unread.len() < need.pins.len() {
                let why = format!("{net}: the value of {} cannot be read", names(&unread));
                out.not_checked("ERC-026", why);
            }
            continue;
        };
        let users: Vec<String> = bare
            .iter()
            .map(|(x, q)| format!("{}.{} ({})", x.s.refdes, q.name, q.number))
            .collect();
        let users = users.join(", ");
        let mut msg = format!(
            "supply net {net}: no decoupling capacitor left for {users}; {} supply pin(s) share {} local capacitor(s)",
            need.pins.len(),
            local.len()
        );
        if !local.is_empty() {
            msg.push_str(&format!(" ({})", names(&local)));
        }
        if big + taken > 0 {
            let n = big + taken;
            msg.push_str(&format!(", {n} more are bulk or regulator capacitors"));
        }
        let ids: BTreeSet<&Id> = bare.iter().map(|(x, _)| &x.s.id).collect();
        let at = Place {
            objects: ids.into_iter().cloned().collect(),
            point: c.p.pin_position(first.s, &first_pin.number),
        };
        let fix = format!(
            "Give {users} its own decoupling capacitor from {net} to ground next to the pin (100 nF is usual; take value and count from the datasheet)."
        );
        out.warn("ERC-026", msg, at, &format!("net:{net}"), fix);
    }
}

/// The smallest output capacitor of a regulator, `None` where any capacitor will do: internal
/// supplies brought out by a switching regulator (VCC) and voltage references.
fn min_output_f(part: &Part, how: &str) -> Option<f64> {
    let main = output_name(how) || how.starts_with("output through") || how == DECLARED;
    let aux = part.has_switch_node() && !main;
    if aux || has_word(&part.words(), "REFERENCE REFERENCES") {
        return None;
    }
    let mut ratings = part.def.ratings.iter();
    let rated = ratings.find(|r| r.name == "output_capacitance_min" && r.unit == "F");
    Some(rated.map_or(STORAGE_MIN_F, |r| r.value))
}

/// ERC-031: a capacitor to ground on every input and output net of a regulator, and one of at
/// least the minimum output capacitance per output that no bulk user of the net needs itself.
fn regulator_capacitors(c: &Ctx, out: &mut Out) {
    let needs = supply_needs(c);
    // Regulator outputs seen on each net so far: each needs its own capacitor.
    let mut outputs: BTreeMap<&str, usize> = BTreeMap::new();
    for part in c.of_kind(Kind::Ic) {
        if !is_regulator(part) {
            continue;
        }
        let refdes = &part.s.refdes;
        let r = rails(c, part);
        for why in r.unknown {
            out.not_checked("ERC-031", why);
        }
        for (side, nets) in [("input", r.inputs), ("output", r.outputs)] {
            for (net, how) in nets {
                let caps = c.rail_caps(net);
                let mut msg =
                    format!("{refdes} {side} net {net} ({how}) has no capacitor to ground");
                if !caps.is_empty() {
                    if side == "input" {
                        continue;
                    }
                    let Some(min) = min_output_f(part, &how) else {
                        continue;
                    };
                    let nth = outputs.entry(net).or_default();
                    *nth += 1;
                    let bulk = needs.get(net).map(Need::bulk_users).unwrap_or_default();
                    let wanted = *nth + bulk.len();
                    let from = |min: f64| {
                        let sizes = caps.iter().map(|x| cap_size(x));
                        sizes.filter(|v| *v >= min * 0.999).count()
                    };
                    let (fit, storage) = (from(min), from(min.min(STORAGE_MIN_F)));
                    let enough = |more: usize| fit + more >= *nth && storage + more >= wanted;
                    if enough(0) {
                        continue;
                    }
                    let mut unread = caps.clone();
                    unread.retain(|x| farads(&x.s.value).is_none());
                    if enough(unread.len()) {
                        let list = names(&unread);
                        let why = format!("{refdes} {net}: the value of {list} cannot be read");
                        out.not_checked("ERC-031", why);
                        continue;
                    }
                    let min_uf = (min * 1e9).round() / 1e3;
                    msg = format!(
                        "{refdes} output net {net} ({how}) has {fit} capacitor(s) of {min_uf} µF or more to ground among {}; one per regulator output is expected",
                        names(&caps)
                    );
                    if !bulk.is_empty() {
                        let list = names(&bulk);
                        msg.push_str(&format!(" besides the bulk capacitor of {list}"));
                    }
                }
                let at = Place {
                    objects: vec![part.s.id.clone()],
                    point: Some(part.s.position),
                };
                let fix = format!(
                    "Add the {side} capacitor of {refdes} from {net} to ground; take value, ESR and voltage rating from the regulator datasheet."
                );
                out.warn("ERC-031", msg, at, &format!("{side}:{net}"), fix);
            }
        }
    }
}

// ---- ERC-027

#[derive(Clone, Copy, PartialEq, Eq)]
enum I2cPin {
    Yes,
    /// An SDA/SCL pin of a part that also has a chip select which is not wired: I2C or SPI.
    Maybe,
    No,
}

/// SDA or SCL when it is a word of `name`, and whether the name says nothing else.
fn i2c_line(name: &str) -> Option<(&'static str, bool)> {
    let words = tokens(name);
    let has = |w: &str| words.iter().any(|t| stem(t) == w);
    let line = if has("SDA") {
        "SDA"
    } else if has("SCL") {
        "SCL"
    } else {
        return None;
    };
    // `I2C1` without its index is `I2C`.
    let bus = |t: &String| [line, "I2C", "TWI", "IIC", ""].contains(&stem(t));
    Some((line, words.iter().all(bus)))
}

fn i2c_pin(c: &Ctx, part: &Part, name: &str) -> I2cPin {
    let only = i2c_line(name).is_some_and(|(_, only)| only);
    if part.kind != Kind::Ic || !only {
        return I2cPin::No;
    }
    let mut pins = part.def.symbol.pins.iter();
    let Some(cs) = pins.find(|q| control(&q.name) == Some(CHIP_SELECT)) else {
        return I2cPin::Yes;
    };
    match c.wired(part, &cs.number) {
        // Chip select tied high selects I2C on sensors that speak both.
        Some(n) if c.is_supply(&n.name) => I2cPin::Yes,
        Some(_) => I2cPin::No,
        None => I2cPin::Maybe,
    }
}

/// ERC-027: one pull-up per I2C line.
fn i2c_pull_ups(c: &Ctx, out: &mut Out) {
    let mut done: BTreeSet<&str> = BTreeSet::new();
    for net in c.nl.nets.values() {
        let name = net.name.as_str();
        if done.contains(name) || c.is_ground(name) || c.is_supply(name) {
            continue;
        }
        let on = c.on(name);
        let has = |want: I2cPin| on.iter().any(|(q, x)| i2c_pin(c, x, &q.pin_name) == want);
        // A pin of a part whose chip select is in use: these are SPI lines.
        let spi = on.iter().any(|(q, x)| {
            let bus = i2c_line(&q.pin_name).is_some_and(|(_, only)| only);
            bus && x.kind == Kind::Ic && i2c_pin(c, x, &q.pin_name) == I2cPin::No
        });
        let label = net.label_names.iter().find_map(|n| i2c_line(n));
        let mut lines = on.iter().filter_map(|(q, _)| i2c_line(&q.pin_name));
        let Some((line, _)) = label.or_else(|| lines.next()) else {
            continue;
        };
        if !has(I2cPin::Yes) && (spi || label.is_none()) {
            if has(I2cPin::Maybe) {
                let why = format!("{name}: {line} of a part whose chip select is not wired");
                out.not_checked("ERC-027", why);
            }
            continue;
        }
        // A lone pin is ERC-001's; a line of pins marked no-connect is unused.
        let lone = net.pins.len() + net.label_ids.len() < 2;
        if lone || on.iter().all(|(q, x)| c.is_nc(x, &q.pin)) {
            continue;
        }
        // The line continues through small series resistors.
        let mut group = vec![name];
        let mut next = 0;
        while next < group.len() {
            for (r, other) in c.resistors(group[next]) {
                let small = leading_value(&r.s.value).is_some_and(|v| v <= I2C_SERIES_MAX_OHM);
                let rail = c.is_ground(other) || c.is_supply(other);
                if small && !rail && !group.contains(&other) {
                    group.push(other);
                }
            }
            next += 1;
        }
        done.extend(&group);
        i2c_line_check(c, out, line, &group);
    }
}

fn i2c_line_check(c: &Ctx, out: &mut Out, line: &str, group: &[&str]) {
    let name = group[0];
    let mut pulls: Vec<(&Part, &str)> = vec![];
    let mut odd: Vec<String> = vec![];
    let mut ics = BTreeSet::new();
    let mut connectors = vec![];
    for net in group {
        for (r, other) in c.resistors(net) {
            if c.is_supply(other) {
                pulls.push((r, other));
            } else if !c.is_ground(other) && !group.contains(&other) {
                odd.push(format!("{} goes to {other}", r.s.refdes));
            }
        }
        if let Some(n) = c.network(net) {
            odd.push(format!("resistor network {}", n.s.refdes));
        }
        for x in c.parts_on(net, Kind::Ic) {
            ics.insert(x.s.id.clone());
        }
        connectors.extend(c.parts_on(net, Kind::Connector));
    }
    let first = c.on(name).into_iter().next();
    let at = |extra: &[(&Part, &str)]| Place {
        objects: match extra.is_empty() {
            true => ics.iter().cloned().collect(),
            false => extra.iter().map(|(r, _)| r.s.id.clone()).collect(),
        },
        point: first.and_then(|(q, x)| c.p.pin_position(x.s, &q.pin)),
    };
    let key = format!("net:{name}");
    if pulls.is_empty() {
        if !odd.is_empty() {
            let odd = odd.join(", ");
            let why = format!("{name}: no pull-up to a known supply, but {odd}");
            out.not_checked("ERC-027", why);
        } else if ics.len() < 2 && !connectors.is_empty() {
            let why = format!(
                "{name}: leaves the board through {}, the pull-up may be on the other side",
                names(&connectors)
            );
            out.not_checked("ERC-027", why);
        } else {
            let msg = format!("I2C {line} net {name} has no pull-up resistor to a supply");
            let fix = format!(
                "Add one pull-up resistor from {name} to the I2C supply (2.2 kΩ to 10 kΩ is usual; size it for the bus capacitance and speed)."
            );
            out.warn("ERC-027", msg, at(&[]), &format!("{key}|none"), fix);
        }
        return;
    }
    let list: Vec<String> = pulls
        .iter()
        .map(|(r, to)| format!("{} {} to {to}", r.s.refdes, r.s.value))
        .collect();
    let list = list.join(", ");
    if pulls.len() > 1 {
        let n = pulls.len();
        let msg = format!("I2C {line} net {name} has {n} pull-up resistors ({list}); one expected");
        let fix = format!(
            "Keep one pull-up on {name} and remove the others; pull-ups on different supplies also feed one rail from the other."
        );
        out.warn("ERC-027", msg, at(&pulls), &format!("{key}|many"), fix);
    }
    let mut siemens = 0.0;
    for (r, _) in &pulls {
        match leading_value(&r.s.value).filter(|v| *v > 0.0) {
            Some(v) => siemens += 1.0 / v,
            None => {
                let why = format!("{name}: value '{}' of {}", r.s.value, r.s.refdes);
                out.not_checked("ERC-027", format!("{why} is not a resistance"));
                return;
            }
        }
    }
    let total = 1.0 / siemens;
    let volts = pulls
        .iter()
        .filter_map(|(_, to)| c.p.constraints.net_voltages_v.get(*to).copied())
        .fold(0.0, f64::max);
    let least = if volts > I2C_VOL_V {
        (volts - I2C_VOL_V) / I2C_SINK_A
    } else {
        I2C_MIN_OHM
    };
    if total < least {
        let (have, min) = (ohm_text(total), ohm_text(least));
        let msg = format!("I2C {line} net {name} is pulled up with {have} ({list}), below {min}");
        let fix = format!(
            "Raise the pull-up of {name} to at least {min}: a device sinking 3 mA cannot pull the line below 0.4 V otherwise."
        );
        let place = at(&pulls);
        let found = finding("ERC-027", Warning, msg, place.objects, place.point)
            .key(&format!("{key}|low"))
            .measured(total.round(), "Ω")
            .required(Bound::Min, least.round(), "Ω")
            .fix(fix);
        out.f.push(found);
    }
}

// ---- ERC-028

const ENABLE: &str = "enable";
const RESET: &str = "reset";
const BOOT: &str = "boot strap";
const CHIP_SELECT: &str = "chip select";

/// What a control pin does, from the words of its name; `None` for any other pin. Active-low
/// marks (`nRST`, `RESETN`, `CSB`) are accepted.
fn control(name: &str) -> Option<&'static str> {
    let upper = name.to_ascii_uppercase();
    if upper.contains("CHIP_PU") || upper.contains("CH_PD") {
        return Some(ENABLE);
    }
    let role = |w: &str| match w {
        "EN" | "ENA" | "ENABLE" | "CE" | "OE" | "SHDN" | "SHUTDOWN" => Some(ENABLE),
        "RESET" | "RST" | "MCLR" | "XRES" => Some(RESET),
        "BOOT" | "BOOTSEL" => Some(BOOT),
        "CS" | "NSS" | "SCS" => Some(CHIP_SELECT),
        _ => None,
    };
    for t in tokens(name) {
        let t = stem(&t);
        let low = t.strip_prefix('N');
        let marked = [low, t.strip_suffix('N'), t.strip_suffix('B')];
        let found = role(t).or_else(|| marked.into_iter().flatten().find_map(role));
        if found.is_some() {
            return found;
        }
    }
    None
}

enum Level {
    Set,
    /// Something on the net may set it.
    Maybe(String),
    /// Only these parts are on the net.
    Floating(BTreeSet<String>),
}

/// Whether anything defines the level of a pin's net: a rail, a driving pin, or either of them
/// behind resistors, inductors, ferrites or fuses.
fn level(c: &Ctx, me: &Part, my_pin: &str, net: &str) -> Level {
    let mut nets = vec![net];
    let mut next = 0;
    let mut maybe = None;
    let mut idle = BTreeSet::new();
    while next < nets.len() {
        let here = nets[next];
        next += 1;
        if c.is_ground(here) || c.is_supply(here) {
            return Level::Set;
        }
        for (pin, part) in c.on(here) {
            if part.s.id == me.s.id && pin.pin == my_pin {
                continue;
            }
            let refdes = &part.s.refdes;
            let unsure = || Some(format!("{refdes}.{} may set it", pin.pin_name));
            let series = [Kind::Resistor, Kind::Inductor, Kind::Ferrite, Kind::Fuse];
            if series.contains(&part.kind) {
                match c.other_end(part, here) {
                    Some(other) if !nets.contains(&other) => nets.push(other),
                    None if part.def.symbol.pins.len() > 2 => maybe = unsure(),
                    _ => {}
                }
                continue;
            }
            match part.kind {
                Kind::Connector => maybe = unsure(),
                Kind::Switch if part.def.symbol.pins.len() > 2 => maybe = unsure(),
                Kind::Ic | Kind::Other => match pin.electrical_type {
                    PinType::Output | PinType::Bidirectional | PinType::PowerOut => {
                        return Level::Set;
                    }
                    PinType::Passive => maybe = unsure(),
                    _ => {
                        idle.insert(refdes.clone());
                    }
                },
                _ => {
                    idle.insert(refdes.clone());
                }
            }
        }
    }
    match maybe {
        Some(why) => Level::Maybe(why),
        None => Level::Floating(idle),
    }
}

/// ERC-028: enable, reset, boot and chip-select inputs with no defined level.
fn control_pins(c: &Ctx, out: &mut Out) {
    for part in c.of_kind(Kind::Ic) {
        let switcher = part.has_switch_node();
        for q in &part.def.symbol.pins {
            let Some(role) = control(&q.name) else {
                continue;
            };
            // BOOT of a converter is its bootstrap pin.
            if (switcher && role == BOOT) || c.is_nc(part, &q.number) {
                continue;
            }
            // A bidirectional reset or boot pin usually has an internal pull, and an imported
            // part may have only passive pins: floating is then possible, not certain.
            let certain = match part.s.pin_type(q) {
                PinType::Input => true,
                PinType::Passive => false,
                PinType::Bidirectional if role == RESET || role == BOOT => false,
                _ => continue,
            };
            let refdes = &part.s.refdes;
            let who = format!("{refdes} {role} pin {} ({})", q.name, q.number);
            let Some(net) = c.net_of(part, &q.number) else {
                continue;
            };
            let idle = match level(c, part, &q.number, &net.name) {
                Level::Set => continue,
                Level::Maybe(why) => {
                    out.not_checked("ERC-028", format!("{who} on {}: {why}", net.name));
                    continue;
                }
                Level::Floating(idle) => idle,
            };
            if !certain {
                let why = format!("{who}: nothing sets it, and whether it has an internal pull");
                out.not_checked("ERC-028", format!("{why} is not in the library"));
                continue;
            }
            let only: Vec<String> = idle.into_iter().collect();
            let only = match only.is_empty() {
                true => String::new(),
                false => format!(" (only {} on it)", only.join(", ")),
            };
            let msg = format!(
                "{who} on net {} is not driven, pulled or tied to a level{only}",
                net.name
            );
            let fix = format!(
                "Pull or tie {refdes}.{} to the level the datasheet asks for (10 kΩ to the supply or to ground is usual), drive it, or mark it no-connect if it may float.",
                q.name
            );
            let key = format!("pin:{}", q.number);
            out.warn("ERC-028", msg, c.place(part, &q.number), &key, fix);
        }
    }
}

// ---- ERC-029

/// ERC-029: Rd on CC1 and CC2 of a USB-C receptacle used as a sink.
fn usb_c_termination(c: &Ctx, out: &mut Out) {
    for part in c.of_kind(Kind::Connector) {
        let refdes = &part.s.refdes;
        let pins = &part.def.symbol.pins;
        let cc = |w: &str| pins.iter().find(|q| has_word(&tokens(&q.name), w));
        let (Some(cc1), Some(cc2)) = (cc("CC1"), cc("CC2")) else {
            let words = tokens(&format!("{} {}", part.def.name, part.s.value));
            let split = |w: &[String]| (w[0] == "USB" || w[0] == "TYPE") && w[1] == "C";
            if words.windows(2).any(split) || has_word(&words, "USBC TYPEC") {
                let why = format!("{refdes}: a USB-C part without pins named CC1 and CC2");
                out.not_checked("ERC-029", why);
            }
            continue;
        };
        let nets = (c.net_of(part, &cc1.number), c.net_of(part, &cc2.number));
        let (Some(net1), Some(net2)) = nets else {
            continue;
        };
        let place = c.place(part, &cc1.number);
        if net1.name == net2.name {
            let msg = format!("{refdes} CC1 and CC2 share net {}", net1.name);
            let fix = format!(
                "Separate CC1 and CC2 of {refdes} and give each its own 5.1 kΩ resistor to ground: with one shared resistor an e-marked cable is not detected as a sink."
            );
            out.warn("ERC-029", msg, place, "shared", fix);
            continue;
        }
        for (pin, net) in [(cc1, net1), (cc2, net2)] {
            cc_resistor(c, out, part, pin, &net.name);
        }
    }
}

fn cc_resistor(c: &Ctx, out: &mut Out, part: &Part, pin: &SymbolPin, net: &str) {
    let who = format!("{} {}", part.s.refdes, pin.name);
    // A Type-C or PD controller terminates the line itself.
    let is_cc = |q: &PinRef| tokens(&q.pin_name).iter().any(|t| stem(t) == "CC");
    let on = c.on(net);
    let controller = on.iter().any(|(q, x)| x.kind == Kind::Ic && is_cc(q));
    if controller {
        return;
    }
    let resistors = c.resistors(net);
    if let Some((r, to)) = resistors.iter().find(|(_, to)| c.is_supply(to)) {
        let why = format!("{who}: {} pulls it up to {to}", r.s.refdes);
        out.not_checked("ERC-029", format!("{why} (a source, not a sink)"));
        return;
    }
    let mut down = resistors;
    down.retain(|(_, to)| c.is_ground(to));
    let key = format!("pin:{}", pin.number);
    let fix = format!(
        "Connect one 5.1 kΩ (1 %) resistor from {who} to ground, separate from the other CC pin."
    );
    if down.is_empty() {
        if let Some(n) = c.network(net) {
            let why = format!("{who}: resistor network {}", n.s.refdes);
            out.not_checked("ERC-029", format!("{why}, its pin pairs are not known"));
            return;
        }
        let msg = format!("{who} on net {net} has no 5.1 kΩ resistor to ground");
        out.warn("ERC-029", msg, c.place(part, &pin.number), &key, fix);
        return;
    }
    let mut siemens = 0.0;
    let mut list = vec![];
    for (r, _) in &down {
        let Some(v) = leading_value(&r.s.value).filter(|v| *v > 0.0) else {
            let why = format!("{who}: value '{}' of {}", r.s.value, r.s.refdes);
            out.not_checked("ERC-029", format!("{why} is not a resistance"));
            return;
        };
        siemens += 1.0 / v;
        list.push(format!("{} {}", r.s.refdes, r.s.value));
    }
    let total = 1.0 / siemens;
    if (total - CC_RD_OHM).abs() <= CC_RD_OHM * CC_RD_TOLERANCE {
        return;
    }
    let (bound, limit) = if total < CC_RD_OHM {
        (Bound::Min, CC_RD_OHM * (1.0 - CC_RD_TOLERANCE))
    } else {
        (Bound::Max, CC_RD_OHM * (1.0 + CC_RD_TOLERANCE))
    };
    let (have, list) = (ohm_text(total), list.join(", "));
    let msg = format!("{who} is pulled down with {have} ({list}); a sink needs 5.1 kΩ");
    let place = c.place(part, &pin.number);
    let found = finding("ERC-029", Warning, msg, place.objects, place.point)
        .key(&key)
        .measured(total.round(), "Ω")
        .required(bound, limit.round(), "Ω")
        .fix(fix);
    out.f.push(found);
}

// ---- ERC-030

/// The crystal's load capacitance in farads from its `load_capacitance` (or `cl`) rating.
fn load_capacitance(def: &ComponentDef) -> Option<f64> {
    let r = def.ratings.iter().find(|r| {
        let n = r.name.to_ascii_lowercase();
        n == "load_capacitance" || n == "cl"
    })?;
    let value = match r.unit.as_str() {
        "F" => r.value,
        "pF" => r.value * 1e-12,
        _ => return None,
    };
    (value > 0.0).then_some(value)
}

/// ERC-030: load capacitors of a crystal.
fn crystal_load(c: &Ctx, out: &mut Out) {
    for part in c.of_kind(Kind::Crystal) {
        let refdes = &part.s.refdes;
        if has_word(&part.words(), "RESONATOR RESONATORS") {
            let why = format!("{refdes}: a resonator may have built-in load capacitors");
            out.not_checked("ERC-030", why);
            continue;
        }
        let mut terminals = vec![];
        for q in &part.def.symbol.pins {
            let used = q.electrical_type != PinType::NoConnect && !c.is_nc(part, &q.number);
            if let Some(net) = c.net_of(part, &q.number) {
                if used && !ground_pin(&q.name) && !c.is_ground(&net.name) {
                    terminals.push((q, net.name.as_str()));
                }
            }
        }
        if terminals.len() != 2 {
            let n = terminals.len();
            let why = format!("{refdes}: {n} pins that are not ground, two crystal pins expected");
            out.not_checked("ERC-030", why);
            continue;
        }
        let mut loads = vec![];
        for (q, net) in &terminals {
            let caps = c.caps_to_ground(net);
            if caps.is_empty() {
                let msg = format!(
                    "{refdes} pin {} on net {net} has no load capacitor to ground",
                    q.number
                );
                let fix = format!(
                    "Add a load capacitor from {net} to ground, C = 2 (CL - Cstray) with CL from the crystal datasheet, unless the IC datasheet states built-in load capacitors."
                );
                let key = format!("pin:{}", q.number);
                out.warn("ERC-030", msg, c.place(part, &q.number), &key, fix);
                continue;
            }
            let mut sum = Some(0.0);
            for cap in &caps {
                sum = sum.zip(farads(&cap.s.value)).map(|(a, b)| a + b);
            }
            match sum {
                Some(v) => loads.push((v, names(&caps))),
                None => {
                    let why = format!("{refdes}: value of {}", names(&caps));
                    out.not_checked("ERC-030", format!("{why} is not a capacitance"));
                }
            }
        }
        if let [(a, na), (b, nb)] = loads.as_slice() {
            crystal_values(out, part, (*a, na.as_str()), (*b, nb.as_str()));
        }
    }
}

fn crystal_values(out: &mut Out, part: &Part, a: (f64, &str), b: (f64, &str)) {
    let refdes = &part.s.refdes;
    let ((ca, na), (cb, nb)) = (a, b);
    let place = || Place {
        objects: vec![part.s.id.clone()],
        point: Some(part.s.position),
    };
    let have = format!("{na} {} pF and {nb} {} pF", pf(ca), pf(cb));
    if (ca - cb).abs() > LOAD_MATCH * ca.max(cb) {
        let msg = format!("{refdes} load capacitors differ: {have}");
        let fix = format!("Use the same value for {na} and {nb}.");
        out.warn("ERC-030", msg, place(), "match", fix);
    }
    let Some(cl) = load_capacitance(part.def) else {
        let why = format!("{refdes}: no load_capacitance rating (F or pF)");
        out.not_checked("ERC-030", format!("{why}, so {have} is not checked"));
        return;
    };
    // Two capacitors in series load the crystal: the equal pair with the same effect.
    let each = 2.0 * ca * cb / (ca + cb);
    let low = (2.0 * (cl - STRAY_MAX_F)).max(0.0);
    let high = 2.0 * (cl - STRAY_MIN_F);
    let slack = 1e-15;
    if each >= low - slack && each <= high + slack {
        return;
    }
    let (bound, limit) = if each < low {
        (Bound::Min, low)
    } else {
        (Bound::Max, high.max(0.0))
    };
    let msg = format!(
        "{refdes} load capacitors {have} do not suit CL {} pF: {} to {} pF each expected",
        pf(cl),
        pf(low),
        pf(high.max(0.0))
    );
    let fix = format!(
        "Choose {na} and {nb} from C = 2 (CL - Cstray) with Cstray 2 to 7 pF, and confirm CL in the crystal datasheet (library value {} pF).",
        pf(cl)
    );
    let at = place();
    let found = finding("ERC-030", Warning, msg, at.objects, at.point)
        .key("value")
        .measured(pf(each), "pF")
        .required(bound, pf(limit), "pF")
        .fix(fix);
    out.f.push(found);
}

// ---- ERC-032

/// Pin types that can source or sink LED current.
const DRIVING: [PinType; 4] = [
    PinType::Output,
    PinType::Bidirectional,
    PinType::OpenCollector,
    PinType::PowerOut,
];

enum Side {
    /// A series resistance or a current source.
    Limited,
    /// A rail or a driving pin with nothing in between.
    Hard(String),
    Unknown(String),
    /// Leads nowhere.
    Open,
}

/// What feeds an LED terminal on `net`. `pole` is the LED's pin name there: other diodes with
/// the same pole on the net are in parallel, those with the opposite pole are in series.
fn side<'a>(
    c: &Ctx<'a>,
    me: &Part<'a>,
    pole: &str,
    net: &'a str,
    seen: &mut BTreeSet<&'a str>,
) -> Side {
    if c.is_ground(net) || c.is_supply(net) {
        return Side::Hard(net.to_string());
    }
    if !seen.insert(net) {
        return Side::Open;
    }
    let mut unknown = None;
    for (pin, part) in c.on(net) {
        if part.kind != Kind::Ic {
            continue;
        }
        let who = format!("{}.{}", part.s.refdes, pin.pin_name);
        let words = part.words();
        if has_word(&words, "LED LEDS") && has_word(&words, "DRIVER DRIVERS CONTROLLER") {
            return Side::Limited;
        }
        if part.has_switch_node() {
            unknown = Some(format!("{who} may regulate the LED current"));
            continue;
        }
        if DRIVING.contains(&pin.electrical_type) {
            return Side::Hard(who);
        }
        if pin.electrical_type == PinType::Passive {
            unknown = Some(format!("{who} is a passive pin"));
        }
    }
    let mut paths = vec![];
    for (r, other) in c.resistors(net) {
        if leading_value(&r.s.value).is_none_or(|v| v >= 1.0) {
            return Side::Limited;
        }
        paths.push(other);
    }
    for (pin, part) in c.on(net) {
        if part.s.id == me.s.id {
            continue;
        }
        let refdes = &part.s.refdes;
        let straight = c.other_end(part, net);
        let other = match part.kind {
            Kind::Connector => {
                unknown = Some(format!("it leaves through {refdes}"));
                continue;
            }
            // The same pole on the same net: in parallel with this LED.
            Kind::Led | Kind::Diode if pin.pin_name.eq_ignore_ascii_case(pole) => continue,
            Kind::Led | Kind::Diode => straight,
            Kind::Switch | Kind::Inductor | Kind::Ferrite | Kind::Fuse => straight,
            Kind::Transistor => channel(c, part, &pin.pin_name),
            Kind::Resistor if part.def.symbol.pins.len() > 2 => None,
            _ => continue,
        };
        match other {
            Some(other) => paths.push(other),
            None => unknown = Some(format!("the path through {refdes} is not known")),
        }
    }
    let mut limited = false;
    for other in paths {
        match side(c, me, pole, other, seen) {
            Side::Hard(what) => return Side::Hard(what),
            Side::Unknown(why) => unknown = Some(why),
            Side::Limited => limited = true,
            Side::Open => {}
        }
    }
    match unknown {
        Some(why) => Side::Unknown(why),
        None if limited => Side::Limited,
        None => Side::Open,
    }
}

/// The net at the other end of a transistor's channel, by pin names (D/S, C/E).
fn channel<'a>(c: &Ctx<'a>, part: &Part, pin_name: &str) -> Option<&'a str> {
    let other = match pin_name.to_ascii_uppercase().as_str() {
        "D" | "DRAIN" => ["S", "SOURCE"],
        "S" | "SOURCE" => ["D", "DRAIN"],
        "C" | "COLLECTOR" => ["E", "EMITTER"],
        "E" | "EMITTER" => ["C", "COLLECTOR"],
        _ => return None,
    };
    let mut pins = part.def.symbol.pins.iter();
    let q = pins.find(|q| other.contains(&q.name.to_ascii_uppercase().as_str()))?;
    Some(c.net_of(part, &q.number)?.name.as_str())
}

/// ERC-032: LEDs with no series resistance on either side.
fn led_current(c: &Ctx, out: &mut Out) {
    for part in c.of_kind(Kind::Led) {
        let refdes = &part.s.refdes;
        let [a, b] = part.def.symbol.pins.as_slice() else {
            let why = format!("{refdes}: an LED part with more than two pins");
            out.not_checked("ERC-032", why);
            continue;
        };
        let nets = (c.net_of(part, &a.number), c.net_of(part, &b.number));
        let (Some(na), Some(nb)) = nets else {
            continue;
        };
        if na.name == nb.name {
            out.not_checked("ERC-032", format!("{refdes}: both pins are on {}", na.name));
            continue;
        }
        let sa = side(c, part, &a.name, &na.name, &mut BTreeSet::new());
        let sb = side(c, part, &b.name, &nb.name, &mut BTreeSet::new());
        let (from, to) = match (sa, sb) {
            (Side::Limited, _) | (_, Side::Limited) => continue,
            (Side::Hard(x), Side::Hard(y)) => (x, y),
            (Side::Unknown(why), _) | (_, Side::Unknown(why)) => {
                out.not_checked("ERC-032", format!("{refdes}: {why}"));
                continue;
            }
            _ => {
                let why = format!("{refdes}: one side is not connected to a source or ground");
                out.not_checked("ERC-032", why);
                continue;
            }
        };
        let across = |x: &str, y: &str| c.is_supply(x) && c.is_ground(y);
        let direct = across(&na.name, &nb.name) || across(&nb.name, &na.name);
        let severity = if direct { Error } else { Warning };
        let msg = format!("{refdes} is connected between {from} and {to} with no series resistor");
        let fix = format!(
            "Put a resistor in series with {refdes}, R = (Vsupply - Vf) / If with Vf and If from the LED datasheet, or feed it from a constant-current LED driver."
        );
        let at = c.place(part, &a.number);
        let found = finding("ERC-032", severity, msg, at.objects, at.point).fix(fix);
        out.f.push(found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_from_the_usual_notations() {
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() <= b * 1e-9);
        assert!(near(leading_value("5.1k"), 5100.0));
        assert!(near(leading_value("5k1 1%"), 5100.0));
        assert!(near(leading_value("5.1 kΩ"), 5100.0));
        assert!(near(leading_value("330ohm"), 330.0));
        assert!(near(farads("100nF/16V X7R"), 100e-9));
        assert!(near(farads("100 nF"), 100e-9));
        assert!(near(farads("18p 50V"), 18e-12));
        assert_eq!(farads("104"), None);
        assert_eq!(leading_value("DNP"), None);
    }

    #[test]
    fn names_are_classified() {
        for n in ["EN", "~{RESET}", "nRST", "RESETN", "BOOT0", "CSB"] {
            assert!(control(n).is_some(), "{n}");
        }
        for n in ["IO9", "GPIO0", "VDD", "SCLK", "OUT", "SENSE"] {
            assert!(control(n).is_none(), "{n}");
        }
        for n in ["+5V", "3V3", "VCC_3V3", "VBUS", "VDD2"] {
            assert!(rail_name(n), "{n}");
        }
        for n in ["VBAT_SENSE", "LED_3V3", "EN", "RESET", "N_U1_4"] {
            assert!(!rail_name(n), "{n}");
        }
        assert_eq!(i2c_line("I2C1_SDA"), Some(("SDA", true)));
        assert_eq!(i2c_line("PB7/SDA"), Some(("SDA", false)));
        assert_eq!(i2c_line("SCLK"), None);
    }
}
