//! The power path of a design: the parts the load current runs through (connectors, fuses,
//! shunts, transistors, inductors, rectifiers, converters), the nets between them and the
//! switching nodes. Placement groups parts by it, and the current rules use it to tell the copper
//! that carries the load from a branch that only feeds a divider or a small capacitor.
//!
//! Read from library categories, pin names, reference prefixes and values, so it is a heuristic:
//! a part it does not recognise is simply not on the path, and nothing here is a verification.

use crate::calc::parse_value;
use crate::netlist;
use crate::placement_intel::{classify, is_ground, Role};
use eak_core::library::SymbolPin;
use eak_core::{ComponentDef, Id, PinType, Project};
use std::collections::{BTreeMap, BTreeSet};

/// Resistors up to this value in the current path measure current.
pub const SHUNT_MAX_OHM: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Transistor,
    Diode,
    Inductor,
    Fuse,
    Shunt,
    Bead,
}

/// The pads of one part on one net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub net: String,
    pub pads: Vec<String>,
}

/// A part the current runs through from one net to another. For a transistor `a` is the drain (or
/// collector) and `b` the source (or emitter); for a diode `a` is the anode.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Footprint id from [`of_board`], symbol id from [`of_schematic`].
    pub part: Id,
    pub refdes: String,
    pub kind: Kind,
    pub a: End,
    pub b: End,
    /// The part's own current rating (A), when the library or its value states one.
    pub rating_a: Option<f64>,
}

impl Element {
    pub fn ends(&self) -> [&End; 2] {
        [&self.a, &self.b]
    }
    /// The end on `net`.
    pub fn on(&self, net: &str) -> Option<&End> {
        self.ends().into_iter().find(|e| e.net == net)
    }
    /// The end that is not on `net`, when the other one is.
    pub fn across(&self, net: &str) -> Option<&End> {
        if self.a.net == net {
            Some(&self.b)
        } else if self.b.net == net {
            Some(&self.a)
        } else {
            None
        }
    }
}

/// A voltage regulator or converter IC.
#[derive(Debug, Clone, PartialEq)]
pub struct Converter {
    pub part: Id,
    pub refdes: String,
    pub inputs: Vec<End>,
    /// The switch pin, for a converter with an integrated switch.
    pub switch: Option<End>,
    /// Supply outputs, for one without a switch pin.
    pub outputs: Vec<End>,
    pub grounds: Vec<End>,
    /// Rated output current (A).
    pub output_max_a: Option<f64>,
}

/// A connector and its nets.
#[derive(Debug, Clone, PartialEq)]
pub struct Terminal {
    pub part: Id,
    pub refdes: String,
    pub value: String,
    pub ends: Vec<End>,
}

/// A capacitor from a net straight to ground.
#[derive(Debug, Clone, PartialEq)]
pub struct RailCap {
    pub part: Id,
    pub refdes: String,
    pub net: String,
    pub pad: String,
    pub ground_pad: String,
}

/// A part the load current of one net passes, with its pads on that net.
#[derive(Debug, Clone, PartialEq)]
pub struct Trunk {
    pub part: Id,
    pub pads: Vec<String>,
    /// The most it can take (A), when a rating bounds it.
    pub limit_a: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct PowerPath {
    pub elements: Vec<Element>,
    pub converters: Vec<Converter>,
    pub terminals: Vec<Terminal>,
    pub caps: Vec<RailCap>,
    /// Nets that switch between rails: a converter's switch pin, the middle of a half bridge.
    pub switch_nodes: BTreeSet<String>,
}

/// One part with the nets of its pins.
struct View<'a> {
    id: &'a str,
    refdes: &'a str,
    def: &'a ComponentDef,
    value: &'a str,
    pins: Vec<(&'a SymbolPin, Vec<String>, String)>,
}

impl View<'_> {
    /// The pins `want` picks, one end per net, in net order.
    fn ends(&self, want: impl Fn(&SymbolPin) -> bool) -> Vec<End> {
        let mut by_net: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (pin, pads, net) in &self.pins {
            if want(pin) {
                by_net.entry(net).or_default().extend(pads.iter().cloned());
            }
        }
        by_net
            .into_iter()
            .map(|(net, pads)| End {
                net: net.into(),
                pads,
            })
            .collect()
    }

    /// The end of the pins with one of these names, when they are on one net.
    fn named(&self, names: &[&str]) -> Option<End> {
        let mut ends = self.ends(|pin| {
            let n = pin.name.to_ascii_uppercase();
            names.contains(&n.trim_end_matches(|c: char| c.is_ascii_digit()))
        });
        (ends.len() == 1).then(|| ends.remove(0))
    }

    fn rating(&self, names: &[&str]) -> Option<f64> {
        let found = self.def.ratings.iter().find(|r| {
            names.contains(&r.name.as_str())
                && r.unit == "A"
                && r.value.is_finite()
                && r.value > 0.0
        });
        found.map(|r| r.value)
    }
}

fn prefix(refdes: &str) -> String {
    let letters = refdes.chars().take_while(|c| c.is_ascii_alphabetic());
    letters.collect::<String>().to_ascii_uppercase()
}

/// Resistance of a value such as `1m`, `R005`, `5mR`, `0.002` or `2 mOhm`.
pub fn ohms(value: &str) -> Option<f64> {
    let first = value.split_whitespace().next()?;
    let v = first
        .trim_end_matches("ohm")
        .trim_end_matches("Ohm")
        .trim_end_matches('Ω');
    let v = if v.ends_with("mR") {
        &v[..v.len() - 1]
    } else {
        v
    };
    parse_value(v).filter(|r| r.is_finite() && *r > 0.0)
}

/// The current written in a value such as `5A`, `24V 20A` or `T 6.3A 250V`.
pub fn amps_in(value: &str) -> Option<f64> {
    let words = value.split(|c: char| c.is_whitespace() || matches!(c, '/' | ',' | '_'));
    let mut found = words.filter_map(|w| {
        let digits = w.strip_suffix('A').or_else(|| w.strip_suffix('a'))?;
        let (number, scale) = match digits.strip_suffix('m') {
            Some(n) => (n, 1e-3),
            None => (digits, 1.0),
        };
        number.parse::<f64>().ok().map(|n| n * scale)
    });
    found.find(|a| a.is_finite() && *a > 0.0)
}

/// Clamps to the supply: they carry current in a fault only.
fn is_clamp(def: &ComponentDef) -> bool {
    let text = format!("{} {} {}", def.id, def.name, def.category).to_ascii_uppercase();
    [
        "TVS",
        "ESD",
        "ZENER",
        "SMAJ",
        "SMBJ",
        "SMCJ",
        "BZT",
        "BZX",
        "TRANSIENT",
    ]
    .iter()
    .any(|k| text.contains(k))
}

fn kind_of(v: &View) -> Option<Kind> {
    let category = v.def.category.to_ascii_lowercase();
    let has = |k: &str| category.contains(k);
    let p = prefix(v.refdes);
    if has("transistor") || has("mosfet") || has("igbt") || p == "Q" {
        Some(Kind::Transistor)
    } else if has("ferrite") || p == "FB" {
        Some(Kind::Bead)
    } else if has("inductor") || p == "L" {
        Some(Kind::Inductor)
    } else if has("fuse") || p == "F" {
        Some(Kind::Fuse)
    } else if has("diode") && !is_clamp(v.def) {
        Some(Kind::Diode)
    } else if (has("resistor") || p == "R") && ohms(v.value).is_some_and(|r| r <= SHUNT_MAX_OHM) {
        Some(Kind::Shunt)
    } else {
        None
    }
}

fn element(v: &View) -> Option<Element> {
    let kind = kind_of(v)?;
    let (a, b) = match kind {
        Kind::Transistor => (
            v.named(&["D", "DRAIN", "C", "COLLECTOR"])?,
            v.named(&["S", "SOURCE", "E", "EMITTER"])?,
        ),
        Kind::Diode => (v.named(&["A", "ANODE"])?, v.named(&["K", "CATHODE", "C"])?),
        _ => {
            let mut ends = v.ends(|_| true);
            if ends.len() != 2 {
                return None;
            }
            let b = ends.remove(1);
            (ends.remove(0), b)
        }
    };
    if a.net == b.net {
        return None;
    }
    let rating_a = match kind {
        Kind::Fuse => amps_in(v.value).or_else(|| v.rating(&["current", "current_max"])),
        Kind::Transistor => v.rating(&["drain_current_max", "collector_current_max"]),
        Kind::Diode => v.rating(&["forward_current_max", "current_max"]),
        _ => v.rating(&[
            "saturation_current",
            "rated_current",
            "current",
            "current_max",
        ]),
    };
    Some(Element {
        part: v.id.into(),
        refdes: v.refdes.into(),
        kind,
        a,
        b,
        rating_a,
    })
}

fn converter(v: &View) -> Option<Converter> {
    let output_max_a = v.rating(&["output_current_max"]);
    let typed = |t: PinType| {
        let mut ends = v.ends(|pin| pin.electrical_type == t);
        ends.retain(|e| !is_ground(&e.net));
        ends
    };
    let power = v.def.category.eq_ignore_ascii_case("power");
    let outputs = typed(PinType::PowerOut);
    if kind_of(v).is_some() || !(power || (output_max_a.is_some() && !outputs.is_empty())) {
        return None;
    }
    let inputs = typed(PinType::PowerIn);
    if inputs.is_empty() {
        return None;
    }
    let switch = v.named(&["SW", "LX", "PH", "PHASE", "SWITCH"]);
    Some(Converter {
        part: v.id.into(),
        refdes: v.refdes.into(),
        inputs,
        // Beside a switch pin a supply output is the converter's own bias rail.
        outputs: if switch.is_some() { vec![] } else { outputs },
        switch,
        grounds: v
            .ends(|_| true)
            .into_iter()
            .filter(|e| is_ground(&e.net))
            .collect(),
        output_max_a,
    })
}

fn rail_cap(v: &View) -> Option<RailCap> {
    let category = v.def.category.to_ascii_lowercase();
    if !category.contains("capacitor") && prefix(v.refdes) != "C" {
        return None;
    }
    let ends = v.ends(|_| true);
    let [a, b] = ends.as_slice() else { return None };
    let (hot, ground) = match (is_ground(&a.net), is_ground(&b.net)) {
        (true, false) => (b, a),
        (false, true) => (a, b),
        _ => return None,
    };
    Some(RailCap {
        part: v.id.into(),
        refdes: v.refdes.into(),
        net: hot.net.clone(),
        pad: hot.pads.first()?.clone(),
        ground_pad: ground.pads.first()?.clone(),
    })
}

fn build(mut views: Vec<View>) -> PowerPath {
    views.sort_by(|a, b| (a.refdes, a.id).cmp(&(b.refdes, b.id)));
    let mut out = PowerPath::default();
    for v in &views {
        if classify(v.refdes, Some(v.def)) == Role::Connector {
            out.terminals.push(Terminal {
                part: v.id.into(),
                refdes: v.refdes.into(),
                value: v.value.into(),
                ends: v.ends(|_| true),
            });
        } else if let Some(cap) = rail_cap(v) {
            out.caps.push(cap);
        } else if let Some(c) = converter(v) {
            out.converters.push(c);
        } else if let Some(e) = element(v) {
            out.elements.push(e);
        }
    }
    let mut nodes: BTreeSet<String> = out
        .converters
        .iter()
        .filter_map(|c| c.switch.as_ref())
        .map(|e| e.net.clone())
        .collect();
    for e in out.elements.iter().filter(|e| e.kind == Kind::Transistor) {
        nodes.extend(e.ends().map(|x| x.net.clone()).into_iter().filter(|net| {
            let far = e.across(net).map(|x| x.net.as_str());
            let smooth = out.caps.iter().any(|c| c.net == *net);
            let sensed = out
                .elements
                .iter()
                .any(|o| o.kind == Kind::Shunt && o.on(net).is_some());
            // A partner that leads somewhere else: the other half of the bridge, an inductor or
            // a freewheeling diode.
            let partner = out.elements.iter().any(|o| {
                let switches = matches!(o.kind, Kind::Transistor | Kind::Inductor | Kind::Diode);
                let other = o.across(net).map(|x| x.net.as_str());
                o.part != e.part && switches && other.is_some() && other != far
            });
            !is_ground(net) && !smooth && !sensed && partner
        }));
    }
    out.switch_nodes = nodes;
    out
}

/// The power path as placed on the board; ids are footprint ids.
pub fn of_board(p: &Project) -> PowerPath {
    let views = p.pcb.footprints.values().filter_map(|fp| {
        let def = p.library.get(&fp.component_id)?;
        let pins = def.symbol.pins.iter().filter_map(|pin| {
            let pads = def.pin_map.get(&pin.number)?;
            let net = pads.iter().find_map(|pad| fp.pad_nets.get(pad))?;
            (!net.is_empty()).then(|| (pin, pads.clone(), net.clone()))
        });
        let symbol = p.schematic.symbols.get(&fp.symbol_id);
        Some(View {
            id: &fp.id,
            refdes: &fp.refdes,
            def,
            value: symbol.map_or(def.default_value.as_str(), |s| s.value.as_str()),
            pins: pins.collect(),
        })
    });
    build(views.collect())
}

/// The power path as drawn; ids are symbol ids.
pub fn of_schematic(p: &Project) -> PowerPath {
    let nl = netlist::build(p);
    let views = p.schematic.symbols.values().filter_map(|s| {
        let def = p.library.get(&s.component_id)?;
        let pins = def.symbol.pins.iter().filter_map(|pin| {
            let net = nl.pin_net.get(&(s.id.clone(), pin.number.clone()))?;
            let pads = def.pin_map.get(&pin.number).cloned().unwrap_or_default();
            Some((pin, pads, net.clone()))
        });
        Some(View {
            id: &s.id,
            refdes: &s.refdes,
            def,
            value: &s.value,
            pins: pins.collect(),
        })
    });
    build(views.collect())
}

impl PowerPath {
    /// What drives switching node `net` from the supply side: the converter's switch pin or the
    /// transistor whose far end is a rail with a capacitor to ground, as (part, pads on `net`).
    pub fn driver(&self, net: &str) -> Option<(&Id, &End)> {
        let ic = self.converters.iter().find_map(|c| {
            let end = c.switch.as_ref().filter(|e| e.net == net)?;
            Some((&c.part, end))
        });
        ic.or_else(|| {
            let e = self.high_side(net)?;
            Some((&e.part, e.on(net)?))
        })
        .or_else(|| {
            let mut fets = self.elements.iter().filter(|e| e.kind == Kind::Transistor);
            fets.find_map(|e| Some((&e.part, e.on(net)?)))
        })
    }

    fn high_side(&self, net: &str) -> Option<&Element> {
        self.elements.iter().find(|e| {
            let far = e.across(net).map(|x| &x.net);
            e.kind == Kind::Transistor
                && far.is_some_and(|f| !is_ground(f) && self.caps.iter().any(|c| c.net == *f))
        })
    }

    /// The transistors or rectifier that close the switching loop from `net` to ground, directly
    /// or through a shunt.
    fn low_side(&self, net: &str) -> impl Iterator<Item = &Element> + '_ {
        let net = net.to_string();
        self.elements.iter().filter(move |e| {
            let returns = |n: &str| {
                is_ground(n)
                    || self.elements.iter().any(|s| {
                        s.kind == Kind::Shunt && s.across(n).is_some_and(|x| is_ground(&x.net))
                    })
            };
            matches!(e.kind, Kind::Transistor | Kind::Diode)
                && e.across(&net).is_some_and(|x| returns(&x.net))
        })
    }

    /// Every half bridge built of discrete parts, as (node, high side, low side).
    pub fn half_bridges(&self) -> Vec<(&str, &Element, &Element)> {
        let mut out = vec![];
        for net in &self.switch_nodes {
            if let Some(high) = self.high_side(net) {
                let low = self.low_side(net).filter(|l| l.part != high.part);
                out.extend(low.map(|l| (net.as_str(), high, l)));
            }
        }
        out
    }

    /// The parts the load current of `net` enters or leaves through, with their pads on it. A
    /// connector with many different nets carries signals, unless it gives `net` several pins.
    pub fn trunk_terminals(&self, net: &str) -> Vec<Trunk> {
        let mut out: BTreeMap<Id, Trunk> = BTreeMap::new();
        let mut add = |part: &Id, end: &End, limit_a: Option<f64>| {
            if end.net != net {
                return;
            }
            // Two pins of one part on the net: the larger limit holds for both.
            let t = out.entry(part.clone()).or_insert_with(|| Trunk {
                part: part.clone(),
                pads: vec![],
                limit_a,
            });
            t.pads.extend(end.pads.iter().cloned());
            t.limit_a = match (t.limit_a, limit_a) {
                (Some(a), Some(b)) => Some(a.max(b)),
                _ => None,
            };
        };
        for e in &self.elements {
            for x in e.ends() {
                add(&e.part, x, None);
            }
        }
        for c in &self.converters {
            for x in c.inputs.iter().chain(&c.switch).chain(&c.outputs) {
                add(&c.part, x, c.output_max_a);
            }
        }
        for t in &self.terminals {
            for x in &t.ends {
                if t.ends.len() <= 3 || x.pads.len() > 1 {
                    add(&t.part, x, None);
                }
            }
        }
        out.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{FootprintInstance, Point, Rotation, Side};

    fn add(p: &mut Project, refdes: &str, part: &str, nets: &[(&str, &str)]) {
        let def = eak_core::builtin::get(part).unwrap();
        let fp = FootprintInstance {
            id: format!("fp_{refdes}"),
            symbol_id: format!("sym_{refdes}"),
            component_id: part.into(),
            refdes: refdes.into(),
            position: Point::mm(0.0, 0.0),
            rotation: Rotation::R0,
            side: Side::Top,
            locked: false,
            pad_nets: nets
                .iter()
                .flat_map(|(pin, net)| {
                    let pads = def.pin_map[*pin].iter();
                    pads.map(move |pad| (pad.clone(), net.to_string()))
                })
                .collect(),
        };
        p.library.insert(def.id.clone(), def);
        p.pcb.footprints.insert(fp.id.clone(), fp);
    }

    #[test]
    fn a_half_bridge_has_one_switching_node_and_a_shunt_net_is_not_one() {
        let mut p = Project::new("bridge");
        add(
            &mut p,
            "J1",
            "TERM_1x02_P5.08",
            &[("1", "VBAT"), ("2", "GND")],
        );
        add(&mut p, "C1", "C_1210", &[("1", "VBAT"), ("2", "GND")]);
        let fet = "AO4406A_SO-8";
        add(
            &mut p,
            "Q1",
            fet,
            &[("5", "VBAT"), ("1", "SW"), ("4", "GH")],
        );
        add(
            &mut p,
            "Q2",
            fet,
            &[("5", "SW"), ("1", "ISNS"), ("4", "GL")],
        );
        add(&mut p, "R1", "R_1210", &[("1", "ISNS"), ("2", "GND")]);
        // The library value of R1 is 10k: only a value of milliohms makes it a shunt.
        assert!(of_board(&p).elements.iter().all(|e| e.refdes != "R1"));
        p.library.get_mut("R_1210").unwrap().default_value = "1m".into();
        let path = of_board(&p);
        let nodes: Vec<&str> = path.switch_nodes.iter().map(String::as_str).collect();
        assert_eq!(nodes, ["SW"]);
        let bridges = path.half_bridges();
        assert_eq!(bridges.len(), 1);
        assert_eq!((&*bridges[0].1.refdes, &*bridges[0].2.refdes), ("Q1", "Q2"));
        let trunk = path.trunk_terminals("VBAT");
        let parts: Vec<&str> = trunk.iter().map(|t| t.part.as_str()).collect();
        assert_eq!(parts, ["fp_J1", "fp_Q1"], "a capacitor is not on the way");
        assert_eq!(trunk[1].pads, ["5", "6", "7", "8"]);
    }

    #[test]
    fn a_converter_drives_its_switching_node() {
        let mut p = Project::new("buck");
        let u1 = [("2", "VIN"), ("1", "GND"), ("8", "SW"), ("6", "VCC")];
        add(&mut p, "U1", "LMR33630_HSOIC-8", &u1);
        add(&mut p, "L1", "L_SRP1038A", &[("1", "SW"), ("2", "+5V")]);
        add(&mut p, "D1", "SMAJ24A_SMA", &[("1", "VIN"), ("2", "GND")]);
        let path = of_board(&p);
        let (part, end) = path.driver("SW").unwrap();
        assert_eq!((part.as_str(), end.net.as_str()), ("fp_U1", "SW"));
        assert_eq!(path.converters[0].output_max_a, Some(3.0));
        assert!(path.converters[0].outputs.is_empty(), "VCC is a bias rail");
        assert!(path.elements.iter().all(|e| e.refdes != "D1"), "a clamp");
    }

    #[test]
    fn values_are_read_as_engineers_write_them() {
        assert_eq!(ohms("1m"), Some(0.001));
        assert_eq!(ohms("5mR"), Some(0.005));
        assert_eq!(ohms("R010"), Some(0.01));
        assert_eq!(ohms("10k"), Some(10_000.0));
        assert_eq!(amps_in("24V 20A"), Some(20.0));
        assert_eq!(amps_in("24V_20A"), Some(20.0));
        assert_eq!(amps_in("500mA"), Some(0.5));
        assert_eq!(amps_in("CONN_1x02"), None);
        assert_eq!(amps_in("DATA"), None);
    }
}
