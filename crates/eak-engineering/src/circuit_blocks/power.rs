//! Power circuits: buck converter, supply input protection, half bridge and current sensing.
//! A part is taken only when the block knows what every one of its pins is for.

use super::blocks::{is_ground, named_any, stem_any, thermal};
use super::values::{farad_text, henry_text, ohm_text, Series};
use super::*;
use crate::calc;
use eak_core::units::parse_value;

/// Share of a current rating that is used, from the derating table (25 % off).
fn current_share(refdes: &str) -> f64 {
    derating(refdes, "current").map_or(0.75, |d| d.max_fraction)
}

/// The part with the smallest `name` rating of at least `need` among those that suit; project
/// parts first.
pub(super) fn smallest(
    b: &Builder,
    name: &str,
    unit: &str,
    need: f64,
    suits: impl Fn(&ComponentDef) -> bool,
) -> Option<ComponentDef> {
    let fits = |d: &ComponentDef| suits(d) && rating(d, name, unit).is_some_and(|r| r >= need);
    let best = |list: Vec<ComponentDef>| {
        let level = |d: &ComponentDef| rating(d, name, unit).unwrap_or(f64::MAX);
        let mut list: Vec<ComponentDef> = list.into_iter().filter(|d| fits(d)).collect();
        list.sort_by(|x, y| level(x).total_cmp(&level(y)).then(x.id.cmp(&y.id)));
        list.into_iter().next()
    };
    best(b.p.library.values().cloned().collect()).or_else(|| best(builtin::components()))
}

pub(super) fn missing(what: String) -> BlockError {
    BlockError::PartNotInLibrary(format!(
        "{what}; add one with make_part or import_kicad_part, or name a part in the parameters"
    ))
}

/// The number of the pin called one of `names`.
pub(super) fn pin_of(def: &ComponentDef, names: &[&str]) -> Result<String, BlockError> {
    let pin = def.symbol.pins.iter().find(|x| named_any(&x.name, names));
    pin.map(|x| x.number.clone())
        .ok_or_else(|| unsupported(&def.id, format!("it has no pin {}", names.join(" or "))))
}

pub(super) fn check_limit(
    b: &mut Builder,
    def: &ComponentDef,
    name: &str,
    unit: &str,
    value: f64,
    what: &str,
) -> Result<(), BlockError> {
    match rating(def, name, unit) {
        Some(max) if value > max => Err(unsupported(
            &def.id,
            format!("{what} {value} {unit} is above its {name} rating of {max} {unit}"),
        )),
        Some(_) => Ok(()),
        None => {
            b.warn(format!(
                "{} has no {name} rating; that limit was not checked",
                def.id
            ));
            Ok(())
        }
    }
}

// ---- buck converter

pub(super) fn buck_converter(b: &mut Builder, q: &BuckConverter) -> Result<(), BlockError> {
    let vin = positive("vin_v", q.vin_v)?;
    let vout = positive("vout_v", q.vout_v)?;
    let iout = positive("iout_a", q.iout_a)?;
    let def = find_part(b.p, &q.converter)?;
    let id = def.id.clone();
    check_limit(b, &def, "input_voltage_max", "V", vin, "input")?;
    check_limit(b, &def, "output_current_max", "A", iout, "output current")?;
    let duty = calc::buck_duty_cycle(vin, vout)?;
    let known = |given: Option<f64>, name: &str, unit: &str, param: &str| {
        let v = given.or_else(|| rating(&def, name, unit));
        v.ok_or_else(|| {
            BlockError::Invalid(format!(
                "{id} has no {name} in the library; read it from the datasheet and pass {param}"
            ))
        })
    };
    let fsw = known(
        q.switching_frequency_hz,
        "switching_frequency",
        "Hz",
        "switching_frequency_hz",
    )?;
    let fsw = positive("switching_frequency_hz", fsw)?;

    // Output voltage: a fixed version, or the divider.
    let fixed = rating(&def, "output_voltage", "V").filter(|_| q.feedback_v.is_none());
    let divider = match fixed {
        Some(v) if (v - vout).abs() > 0.02 * vout => {
            let why = format!("its output is {v} V, not the {vout} V asked for");
            return Err(unsupported(&id, why));
        }
        Some(_) => None,
        None => {
            let vref = known(q.feedback_v, "feedback_voltage", "V", "feedback_v")?;
            let vref = positive("feedback_v", vref)?;
            if vout < vref {
                let why = format!("it cannot regulate below its {vref} V reference");
                return Err(unsupported(&id, why));
            }
            Some(vref).filter(|v| vout > 1.005 * v)
        }
    };

    // Inductor: ripple from the highest input, saturation above the converter's own limit.
    let ripple_share = positive_or("ripple_ratio", q.ripple_ratio, 0.3)?;
    let least = (vin - vout) * duty / (fsw * ripple_share * iout);
    let inductance = match q.inductance_h {
        Some(l) => positive("inductance_h", l)?,
        None => Series::E6.at_least(least)?,
    };
    let from = [
        ("Vin", vin, "V"),
        ("Vout", vout, "V"),
        ("fsw", fsw, "Hz"),
        ("Iout", iout, "A"),
        ("ripple ratio", ripple_share, ""),
    ];
    let formula = "(Vin - Vout) * Vout / Vin / (fsw * ratio * Iout), next E6 value";
    b.value("inductance", inductance, "H", formula, &from);
    let ripple = calc::buck_inductor_ripple_a(vin, vout, inductance, fsw)?;
    let from = [("L", inductance, "H"), ("fsw", fsw, "Hz")];
    let formula = "(Vin - Vout) * D / (L * fsw)";
    b.value("inductor ripple", ripple, "A", formula, &from);
    let peak = iout + ripple / 2.0;
    let limits = ["high_side_current_limit_max", "current_limit_max"];
    let limit = limits.iter().find_map(|n| rating(&def, n, "A"));
    let need = match limit {
        Some(max) => max.max(peak),
        None => {
            b.warn(format!(
                "{id} has no high_side_current_limit_max rating: the inductor is chosen for 1.5 times the peak current; compare its saturation current with the limit in the datasheet"
            ));
            1.5 * peak
        }
    };
    let from = [("Iout", iout, "A"), ("ripple", ripple, "A")];
    let formula = "highest current limit of the converter, or 1.5 * (Iout + ripple / 2)";
    b.value("inductor saturation needed", need, "A", formula, &from);
    let same = |d: &ComponentDef| {
        let own = parse_value(&d.default_value);
        d.mpn.is_none() || own.is_some_and(|l| (l / inductance - 1.0).abs() < 0.05)
    };
    let choke = match &q.inductor {
        Some(id) => find_part(b.p, id)?,
        None => smallest(b, "saturation_current", "A", need, |d| {
            d.category == "Inductor" && d.symbol.pins.len() == 2 && same(d)
        })
        .ok_or_else(|| missing(format!("inductor with a saturation current of {need:.1} A")))?,
    };
    check_limit(b, &choke, "saturation_current", "A", need, "peak current")?;

    // The converter and its pins.
    let pins = def.symbol.pins.clone();
    let u = b.add_main(def.clone(), "converter", None);
    let input = b.port("vin", Some(vin))?;
    let output = b.port("vout", Some(vout))?;
    let gnd = b.port("gnd", None)?;
    let (mut sw, mut boot, mut vcc, mut fb, mut en) = (None, None, None, None, None);
    for pin in &pins {
        let name = pin.name.as_str();
        let net = if is_ground(name) || named_any(name, &["EP", "PAD"]) {
            gnd
        } else if stem_any(name, &["VIN", "IN", "PVIN", "AVIN"]) {
            input
        } else if stem_any(name, &["SW", "LX"]) {
            match sw {
                Some(net) => net,
                None => *sw.insert(b.internal("SW")?),
            }
        } else if named_any(name, &["BOOT", "BST", "VBST", "BTST", "CB", "CBOOT"]) {
            *boot.insert(b.internal("BOOT")?)
        } else if named_any(name, &["FB", "VFB", "VSENSE"]) {
            match divider {
                Some(_) => *fb.insert(b.internal("FB")?),
                None => output,
            }
        } else if named_any(name, &["EN", "EN/UVLO", "ENABLE"]) {
            *en.insert(b.port("en", None)?)
        } else if named_any(name, &["VCC"]) {
            *vcc.insert(b.internal("VCC")?)
        } else if pin.electrical_type == PinType::NoConnect {
            continue;
        } else if stem_any(name, &["NC", "PG", "PGOOD", "POK"]) {
            b.no_connect(u, &pin.number);
            b.note(format!(
                "Pin {name} of {id} is left unconnected; the datasheet says what it offers."
            ));
            continue;
        } else {
            let why = format!(
                "the block does not know what its pin {name} is for; draw this converter from its datasheet circuit"
            );
            return Err(unsupported(&id, why));
        };
        b.join(net, u, &pin.number);
    }
    let sw = sw.ok_or_else(|| unsupported(&id, "it has no pin SW"))?;
    if divider.is_some() && fb.is_none() {
        return Err(unsupported(&id, "it has no pin FB"));
    }

    // Input: bulk, and a small capacitor for the switching edges.
    let bulk = positive_or("input_capacitance_f", q.input_capacitance_f, 10e-6)?;
    for (role, farad) in [("input capacitor", bulk), ("input bypass", 100e-9)] {
        let c = b.capacitor(role, farad, vin)?;
        b.chain(input, vec![c], &[], gnd);
    }
    if let Some(boot) = boot {
        let c = b.capacitor("bootstrap capacitor", 100e-9, 5.0)?;
        b.chain(boot, vec![c], &[], sw);
    }
    if let Some(vcc) = vcc {
        let c = b.capacitor("internal supply capacitor", 1e-6, 5.0)?;
        b.chain(vcc, vec![c], &[], gnd);
    }
    let coil = b.add(choke, "inductor", Some(henry_text(inductance)));
    let coil = b.link(coil, None)?;
    b.chain(sw, vec![coil], &[], output);

    for net in [sw, output] {
        b.carry(net, iout);
    }
    b.note("The input current is not declared: it is highest at the lowest input voltage, which the block does not know. Set it with SetNetCurrent.");

    // Output: ripple, and half the load arriving before the loop answers.
    let step = 3.0 * 0.5 * iout / (fsw * 0.05 * vout);
    let wave = ripple / (8.0 * fsw * 0.01 * vout);
    let total = match q.output_capacitance_f {
        Some(c) => positive("output_capacitance_f", c)?,
        None => step.max(wave).max(44e-6),
    };
    let count = (total / 22e-6 - 1e-6).ceil().clamp(1.0, 8.0) as usize;
    if total > 8.0 * 22e-6 * 1.001 {
        b.warn(format!(
            "{}F of output capacitance is needed and 176u is drawn; add a polymer capacitor",
            farad_text(total)
        ));
    }
    let from = [
        ("Iout", iout, "A"),
        ("fsw", fsw, "Hz"),
        ("Vout", vout, "V"),
        ("ripple", ripple, "A"),
    ];
    let formula = "larger of 1.5 * Iout / (fsw * 5 % * Vout) and ripple / (8 * fsw * 1 % * Vout), at least 44 µF";
    b.value("output capacitance", total, "F", formula, &from);
    for _ in 0..count {
        let c = b.capacitor("output capacitor", 22e-6, vout)?;
        b.chain(output, vec![c], &[], gnd);
    }

    if let (Some(vref), Some(fb)) = (divider, fb) {
        let bottom = 10e3;
        let top = Series::E96.nearest(calc::divider_top_ohm(vout, vref, bottom)?)?;
        let real = vref * (1.0 + top / bottom);
        let from = [("Vref", vref, "V"), ("Rt", top, "Ω"), ("Rb", bottom, "Ω")];
        b.value("output voltage", real, "V", "Vref * (1 + Rt / Rb)", &from);
        let upper = b.resistor("feedback, top", top, 0.0)?;
        let lower = b.resistor("feedback, bottom", bottom, 0.0)?;
        b.chain(output, vec![upper, lower], &[Some(fb)], gnd);
    }
    match (en, q.enable_pullup) {
        (Some(en), None | Some(true)) => {
            let r = b.resistor("enable pull-up", 100e3, vin * vin / 100e3)?;
            b.chain(input, vec![r], &[], en);
            b.note("EN is pulled to the input: check that the EN pin is rated for the full input voltage.");
        }
        (Some(_), Some(false)) => b.note("EN has no pull-up: something else must drive it."),
        (None, Some(true)) => return Err(unsupported(&id, "it has no enable pin to pull up")),
        (None, _) => {}
    }

    let efficiency = positive_or("efficiency", q.efficiency, 0.88)?;
    if efficiency >= 1.0 {
        return Err(BlockError::Invalid("efficiency must be below 1".into()));
    }
    if q.efficiency.is_none() {
        b.assume("88 % efficiency for the loss estimate; read the curve in the datasheet and pass efficiency.");
    }
    let watts = vout * iout * (1.0 / efficiency - 1.0);
    let from = [("Pout", vout * iout, "W"), ("efficiency", efficiency, "")];
    let formula = "Pout * (1 / efficiency - 1), inductor loss included";
    b.value("loss", watts, "W", formula, &from);
    thermal(b, &def, watts, q.ambient_c)?;
    b.assume(format!(
        "{id} is synchronous and compensated inside: no rectifier diode and no loop network are drawn. Confirm it, and the range of inductance and output capacitance it is stable with, in the datasheet."
    ));
    b.note("Layout: input capacitors at VIN and GND first, SW copper short, feedback divider at the FB pin with its trace away from SW and the inductor.");
    b.cite("Ideal continuous-conduction buck equations; inductor saturation above the converter's current limit");
    b.cite("Ceramic capacitors used at no more than half their rated voltage (DC-bias loss)");
    Ok(())
}

// ---- input protection

fn channel(def: &ComponentDef) -> Option<char> {
    let names: Vec<String> = def
        .symbol
        .pins
        .iter()
        .map(|x| x.name.to_uppercase())
        .collect();
    let gate = ["G", "S", "D"].iter().all(|n| names.iter().any(|x| x == n));
    if def.category != "Transistor" || !gate {
        return None;
    }
    let text = format!("{} {} {}", def.id, def.name, def.default_value).to_uppercase();
    match (
        text.contains("P-CHANNEL") || text.contains("PMOS"),
        text.contains("N-CHANNEL") || text.contains("NMOS"),
    ) {
        (true, false) => Some('P'),
        (false, true) => Some('N'),
        _ => None,
    }
}

/// A MOSFET of `kind` for `volts` with a quarter to spare and `amps` at 75 % of its rating.
pub(super) fn fet(
    b: &mut Builder,
    given: &Option<String>,
    kind: char,
    volts: f64,
    amps: f64,
) -> Result<ComponentDef, BlockError> {
    let (vds, id) = (1.25 * volts, amps / current_share("Q1"));
    let def = match given {
        Some(id) => find_part(b.p, id)?,
        None => smallest(b, "drain_current_max", "A", id, |d| {
            channel(d) == Some(kind) && rating(d, "vds_max", "V").is_some_and(|v| v >= vds)
        })
        .ok_or_else(|| {
            missing(format!(
                "{kind}-channel MOSFET for {vds:.0} V and {id:.0} A"
            ))
        })?,
    };
    if channel(&def).is_some_and(|c| c != kind) {
        return Err(unsupported(
            &def.id,
            format!("a {kind}-channel MOSFET is needed"),
        ));
    }
    check_limit(b, &def, "vds_max", "V", volts, "voltage")?;
    check_limit(b, &def, "drain_current_max", "A", amps, "current")?;
    Ok(def)
}

pub(super) fn input_protection(b: &mut Builder, q: &InputProtection) -> Result<(), BlockError> {
    let vin = positive("vin_v", q.vin_v)?;
    let amps = positive("current_a", q.current_a)?;
    let fused = q.fuse != Some(false);
    let clamped = q.tvs != Some(false);
    let reverse = q.reverse != Some(false);
    if !(fused || clamped || reverse) {
        return Err(BlockError::Invalid(
            "nothing to draw: fuse, tvs and reverse are all false".into(),
        ));
    }
    let transistor = match reverse {
        true => Some(fet(b, &q.mosfet, 'P', vin, amps)?),
        false => None,
    };
    let zener = match reverse && vin > 10.0 {
        true => Some(
            smallest(b, "zener_voltage", "V", 9.0, |d| {
                rating(d, "zener_voltage", "V").is_some_and(|v| v <= 13.0)
            })
            .ok_or_else(|| missing("zener diode of 9 to 13 V".into()))?,
        ),
        false => None,
    };
    let tvs = match clamped {
        true => Some(
            smallest(b, "reverse_standoff_voltage", "V", vin, |d| {
                d.category == "Diode" && d.symbol.pins.len() == 2
            })
            .ok_or_else(|| missing(format!("TVS diode with {vin} V standoff")))?,
        ),
        false => None,
    };

    // The transistor first, so that the block's own nets carry its name.
    let q1 = transistor.map(|d| (b.add_main(d.clone(), "reverse-polarity switch", None), d));
    let input = b.port("vin", Some(vin))?;
    let gnd = b.port("gnd", None)?;
    // Behind the fuse, when a transistor still follows.
    let middle = match (fused, reverse) {
        (true, true) => b.internal("FUSED")?,
        (true, false) => b.port("vout", Some(vin))?,
        (false, _) => input,
    };
    if fused {
        let need = amps / current_share("F1");
        let size = [
            0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 7.0, 10.0, 15.0, 20.0, 25.0, 30.0,
        ];
        let value = size.into_iter().find(|s| *s >= need).ok_or_else(|| {
            BlockError::Invalid(format!(
                "a {need:.0} A fuse is not a board part; pass fuse: false"
            ))
        })?;
        let from = [("I", amps, "A")];
        b.value("fuse", value, "A", "next size above I / 0.75", &from);
        let def = find_part(b.p, q.fuse_part.as_deref().unwrap_or("F_1206"))?;
        if q.fuse_part.is_none() && value > 10.0 {
            b.warn(format!(
                "a 1206 fuse for {value} A is unusual; name a holder or a larger fuse in fuse_part"
            ));
        }
        let f = b.add(def, "fuse", Some(format!("{value}A")));
        let f = b.link(f, None)?;
        b.chain(input, vec![f], &[], middle);
        b.note("Choose the fuse for the interrupting voltage and the inrush of the capacitors behind it.");
    }
    if let Some(def) = tvs {
        if let Some(clamp) = rating(&def, "clamping_voltage_max", "V") {
            b.warn(format!(
                "the TVS clamps at up to {clamp} V: everything on this rail must survive that"
            ));
        } else {
            b.warn(format!("{} has no clamping_voltage_max: check that every part on this rail survives the clamping voltage", def.id));
        }
        let d = b.add(def, "surge clamp", None);
        let d = b.link(d, Some("K"))?;
        b.chain(middle, vec![d], &[], gnd);
    }
    if let Some((part, def)) = q1 {
        let output = b.port("vout", Some(vin))?;
        let gate = b.internal("GATE")?;
        // The body diode conducts at power-on, then the channel takes over.
        for (net, name) in [(middle, "D"), (output, "S"), (gate, "G")] {
            b.join(net, part, &pin_of(&def, &[name])?);
        }
        let r = b.resistor("gate pull-down", 100e3, vin * vin / 100e3)?;
        b.chain(gate, vec![r], &[], gnd);
        if let Some(z) = zener {
            let z = b.add(z, "gate clamp", None);
            let z = b.link(z, Some("K"))?;
            b.chain(output, vec![z], &[], gate);
        }
        b.note("The input side of the P-channel MOSFET is its drain: the body diode points to the load.");
        b.warn(format!("{}: on-resistance and gate voltage limit are not in the library; check loss and gate drive in the datasheet", def.id));
    }
    let mut path = vec![input, middle];
    if fused || reverse {
        path.push(b.port("vout", Some(vin))?);
    }
    path.sort_unstable();
    path.dedup();
    for net in path {
        b.carry(net, amps);
    }
    b.cite("P-channel reverse-polarity switch with gate clamp; fuse at 75 % load; TVS standoff at or above the highest input");
    Ok(())
}

// ---- half bridge

pub(super) fn half_bridge(b: &mut Builder, q: &HalfBridge) -> Result<(), BlockError> {
    let bus = positive("bus_v", q.bus_v)?;
    let amps = positive("current_a", q.current_a)?;
    let drive = positive_or("drive_v", q.drive_v, 12.0)?;
    let gate_ohm = positive_or("gate_ohm", q.gate_ohm, 10.0)?;
    let charge = positive_or("gate_charge_c", q.gate_charge_c, 100e-9)?;
    let driver = find_part(b.p, q.driver.as_deref().unwrap_or("LM5109B_SOIC-8"))?;
    let id = driver.id.clone();
    check_limit(b, &driver, "voltage_max", "V", bus, "bus")?;
    let switch = fet(b, &q.mosfet, 'N', bus, amps)?;
    let reverse = bus + drive;
    let diode = smallest(b, "reverse_voltage_max", "V", reverse, |d| {
        let two = d.symbol.pins.len() == 2;
        two && d.category == "Diode" && rating(d, "zener_voltage", "V").is_none()
    })
    .ok_or_else(|| missing(format!("bootstrap diode for {reverse:.0} V")))?;

    let roles: [(&str, &[&str]); 8] = [
        ("vdrive", &["VCC", "VDD"]),
        ("in_high", &["HIN", "HI"]),
        ("in_low", &["LIN", "LI"]),
        ("gnd", &["COM", "VSS", "GND"]),
        ("LO", &["LO"]),
        ("phase", &["VS", "HS"]),
        ("HO", &["HO"]),
        ("BOOT", &["VB", "HB", "BOOT"]),
    ];
    for pin in &driver.symbol.pins {
        if !roles.iter().any(|r| named_any(&pin.name, r.1)) {
            let why = format!("the block does not know what its pin {} is for", pin.name);
            return Err(unsupported(&id, why));
        }
    }
    let u = b.add_main(driver.clone(), "gate driver", None);
    let high = b.add_main(switch.clone(), "high-side switch", None);
    let low = b.add_main(switch.clone(), "low-side switch", None);
    let supply = b.port("vbus", Some(bus))?;
    let gate_supply = b.port("vdrive", Some(drive))?;
    let gnd = b.port("gnd", None)?;
    let phase = b.port("phase", None)?;
    let source = match q.low_side_shunt {
        Some(true) => b.port("low_source", None)?,
        _ => gnd,
    };
    let mut nets = BTreeMap::new();
    for (role, names) in roles {
        let net = match role {
            "vdrive" => gate_supply,
            "gnd" => gnd,
            "phase" => phase,
            "in_high" | "in_low" => b.port(role, None)?,
            _ => b.internal(role)?,
        };
        nets.insert(role, net);
        b.join(net, u, &pin_of(&driver, names)?);
    }
    for (part, name, drain, src, out) in [
        (high, "GH", supply, phase, "HO"),
        (low, "GL", phase, source, "LO"),
    ] {
        let gate = b.internal(name)?;
        for (net, pin) in [(drain, "D"), (src, "S"), (gate, "G")] {
            b.join(net, part, &pin_of(&switch, &[pin])?);
        }
        let r = b.resistor("gate resistor", gate_ohm, 0.0)?;
        b.chain(nets[out], vec![r], &[], gate);
        let r = b.resistor("gate pull-down", 10e3, drive * drive / 10e3)?;
        b.chain(gate, vec![r], &[], src);
    }
    b.carry(supply, amps);
    b.carry(phase, amps);
    if source != gnd {
        b.carry(source, amps);
    }
    let d = b.add(diode, "bootstrap diode", None);
    let d = b.link(d, Some("A"))?;
    b.chain(gate_supply, vec![d], &[], nets["BOOT"]);
    let least = 10.0 * charge / drive;
    let cap = Series::E6.at_least(least.max(100e-9))?;
    let from = [("Qg", charge, "C"), ("Vdrive", drive, "V")];
    let formula = "10 * Qg / Vdrive, at least 100 nF, next E6 value";
    b.value("bootstrap capacitor", cap, "F", formula, &from);
    if q.gate_charge_c.is_none() {
        b.assume("Gate charge 100 nC; pass gate_charge_c from the MOSFET's datasheet.");
    }
    let c = b.capacitor("bootstrap capacitor", cap, drive)?;
    b.chain(nets["BOOT"], vec![c], &[], phase);
    let supply_cap = Series::E6.at_least((10.0 * cap).max(1e-6))?;
    let c = b.capacitor("driver supply capacitor", supply_cap, drive)?;
    b.chain(gate_supply, vec![c], &[], gnd);
    for (role, farad) in [("bus bypass", 100e-9), ("bus capacitor", 2.2e-6)] {
        let c = b.capacitor(role, farad, bus)?;
        b.chain(supply, vec![c], &[], gnd);
    }
    b.note("Draw one half bridge per phase; three make a three-phase stage. The bus also needs bulk capacitance for the ripple current of the whole stage.");
    b.note(
        "Bootstrap supply: the low side must switch on regularly, so 100 % duty is not possible.",
    );
    b.note("Layout: bus bypass across the two switches, gate loops short, the driver's phase pin joined at the high-side source.");
    b.warn("Dead time, shoot-through protection and overcurrent shutdown are the controller's job; this block has none.");
    b.warn(format!("{}: conduction and switching loss were not checked; the library has no on-resistance for it", switch.id));
    b.cite("Bootstrap capacitor at ten times the gate charge over the drive voltage; MOSFET voltage with 25 % margin and current at 75 %");
    Ok(())
}

// ---- current sensing

pub(super) fn current_sense(b: &mut Builder, q: &CurrentSense) -> Result<(), BlockError> {
    let amps = positive("current_a", q.current_a)?;
    let supply = positive("supply_v", q.supply_v)?;
    let gain = positive_or("gain", q.gain, 20.0)?;
    let both_ways = q.bidirectional == Some(true);
    let amplifier = find_part(b.p, q.amplifier.as_deref().unwrap_or("INA240A1_SOIC-8"))?;
    let id = amplifier.id.clone();
    if q.gain.is_none() {
        b.assume(format!(
            "Gain 20 V/V, the version EAK's library holds; confirm it for {id}."
        ));
    }
    let has = |n: &str| {
        amplifier
            .symbol
            .pins
            .iter()
            .any(|x| named_any(&x.name, &[n]))
    };
    if both_ways && !(has("REF1") && has("REF2")) {
        return Err(unsupported(
            &id,
            "measuring in both directions needs pins REF1 and REF2",
        ));
    }
    // 0.2 V are kept free at the end of the output range.
    let swing = if both_ways { supply / 2.0 } else { supply } - 0.2;
    if swing <= 0.0 {
        return Err(BlockError::Invalid(format!(
            "supply_v {supply} V is too low"
        )));
    }
    let most = swing / (gain * amps);
    let shunt = match q.shunt_ohm {
        Some(r) if r > most * 1.001 => {
            return Err(BlockError::Invalid(format!(
                "shunt_ohm {} saturates the amplifier at {amps} A; at most {}",
                ohm_text(r),
                ohm_text(most)
            )));
        }
        Some(r) => positive("shunt_ohm", r)?,
        None => {
            // The values shunts are stocked in.
            const STOCK: [f64; 14] = [
                0.0002, 0.0005, 0.001, 0.002, 0.003, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0,
                2.0,
            ];
            let found = STOCK.iter().rev().find(|r| **r <= most);
            *found.ok_or_else(|| {
                BlockError::Invalid(format!(
                    "{amps} A needs less than 0.2 mΩ; use a Hall sensor or a lower gain"
                ))
            })?
        }
    };
    let from = [
        ("swing", swing, "V"),
        ("gain", gain, "V/V"),
        ("I", amps, "A"),
    ];
    b.value(
        "shunt",
        shunt,
        "Ω",
        "largest stock value up to swing / (gain * I)",
        &from,
    );
    let watts = calc::resistor_power_w(amps, shunt)?;
    b.value(
        "shunt dissipation",
        watts,
        "W",
        "I^2 * R",
        &[("I", amps, "A"), ("R", shunt, "Ω")],
    );
    let part = match &q.shunt {
        Some(id) => find_part(b.p, id)?,
        None => smallest(b, "power", "W", 2.0 * watts, |d| {
            d.symbol.pins.iter().any(|x| x.name == "S1") && d.category == "Resistor"
        })
        .ok_or_else(|| missing(format!("four-terminal shunt for {:.1} W", 2.0 * watts)))?,
    };

    let u = b.add_main(amplifier.clone(), "current-sense amplifier", None);
    let r = b.add_main(part.clone(), "shunt", Some(ohm_text(shunt)));
    let vs = b.port("vs", Some(supply))?;
    let gnd = b.port("gnd", None)?;
    let (from, to) = (b.port("in", None)?, b.port("out", None)?);
    b.carry(from, amps);
    b.carry(to, amps);
    let sense = match part.symbol.pins.len() {
        4 => {
            let sense = [b.internal("SP")?, b.internal("SN")?];
            for (net, name) in [(from, "I1"), (to, "I2"), (sense[0], "S1"), (sense[1], "S2")] {
                b.join(net, r, &pin_of(&part, &[name])?);
            }
            sense
        }
        2 => {
            b.join(from, r, &part.symbol.pins[0].number);
            b.join(to, r, &part.symbol.pins[1].number);
            b.warn("a two-terminal shunt: route the sense lines from the inner edges of its pads yourself, the netlist cannot say it");
            [from, to]
        }
        _ => return Err(unsupported(&part.id, "a shunt has two or four terminals")),
    };
    for pin in amplifier.symbol.pins.clone() {
        let net = match pin.name.to_uppercase().as_str() {
            "IN+" => sense[0],
            "IN-" => sense[1],
            "OUT" => b.port("signal", None)?,
            "VS" | "V+" | "VCC" => vs,
            "REF1" if both_ways => vs,
            "REF" | "REF1" | "REF2" => gnd,
            n if is_ground(n) => gnd,
            n => {
                let why = format!("the block does not know what its pin {n} is for");
                return Err(unsupported(&id, why));
            }
        };
        b.join(net, u, &pin.number);
    }
    let c = b.capacitor("supply bypass", 100e-9, supply)?;
    b.chain(vs, vec![c], &[], gnd);
    if both_ways {
        b.note("REF1 on the supply and REF2 on ground put zero current at half the supply.");
    }
    b.note("Check the amplifier's common-mode range against the voltage of the measured line.");
    b.cite("Shunt from the amplifier's output swing over gain and highest current; power at half the shunt's rating");
    Ok(())
}
