//! The circuits: each function turns validated parameters into parts, nets and computed values.
//! Numbers come from `calc`; the rules are cited by their generic source, never quoted.

use super::values::{farad_text, hertz_text, ohm_text, Series};
use super::*;
use crate::calc;
use crate::rating::{POWER_RATINGS, THETA_JA_RATINGS, TJ_MAX_RATINGS};

pub(super) fn build(b: &mut Builder, block: &CircuitBlock) -> Result<(), BlockError> {
    match block {
        CircuitBlock::UsbCSink(q) => usb_c_sink(b, q),
        CircuitBlock::LdoRegulator(q) => ldo_regulator(b, q),
        CircuitBlock::McuMinimum(q) => mcu_minimum(b, q),
        CircuitBlock::I2cPullups(q) => i2c_pullups(b, q),
        CircuitBlock::IndicatorLed(q) => indicator_led(b, q),
        CircuitBlock::Crystal(q) => crystal(b, q),
        CircuitBlock::ResetButton(q) => reset_button(b, q),
        CircuitBlock::ResistorDivider(q) => resistor_divider(b, q),
        CircuitBlock::BuckConverter(q) => power::buck_converter(b, q),
        CircuitBlock::InputProtection(q) => power::input_protection(b, q),
        CircuitBlock::HalfBridge(q) => power::half_bridge(b, q),
        CircuitBlock::CurrentSense(q) => power::current_sense(b, q),
        CircuitBlock::LowSideSwitch(q) => io::low_side_switch(b, q),
        CircuitBlock::OptoInput(q) => io::opto_input(b, q),
        CircuitBlock::Rs485Port(q) => io::rs485_port(b, q),
    }
}

// ---- pin roles, by name

/// The alternatives in a pin name such as `IO18/USB_D-` or `GND/ADJ`, upper case.
fn segments(name: &str) -> Vec<String> {
    let name = name.to_uppercase().replace("I/O", "IO");
    name.split('/').map(|s| s.trim().to_string()).collect()
}

pub(super) fn named_any(pin: &str, names: &[&str]) -> bool {
    segments(pin).iter().any(|s| names.contains(&s.as_str()))
}

/// A segment without its digits and underscores is one of `names` (`VBUS_A4`, `GND2`).
pub(super) fn stem_any(pin: &str, names: &[&str]) -> bool {
    segments(pin).iter().any(|s| {
        let stem = s.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
        names.contains(&stem)
    })
}

/// `GND`, `PGND`, `GNDA`, `VSS`, `VSSA`, `AVSS`, ...
pub(super) fn is_ground(pin: &str) -> bool {
    let ground = |s: &String| {
        s.contains("GND") || s.starts_with("VSS") || s.starts_with("AVSS") || s.starts_with("DVSS")
    };
    segments(pin).iter().any(ground)
}

// ---- USB-C

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsbPin {
    Vbus,
    Gnd,
    Cc1,
    Cc2,
    Dp,
    Dm,
    Shield,
    /// Sideband and SuperSpeed pins, unused by a USB 2.0 sink.
    Unused,
}

fn usb_pin(name: &str) -> Option<UsbPin> {
    let data = |names: &[&str]| {
        segments(name).iter().any(|s| {
            let s = s.trim_start_matches("USB").replace('_', "");
            let s: String = s.chars().filter(|c| !c.is_ascii_digit()).collect();
            names.contains(&s.as_str())
        })
    };
    let superspeed = ["SBU", "TX", "RX", "SSTX", "SSRX"];
    Some(if stem_any(name, &["VBUS"]) {
        UsbPin::Vbus
    } else if is_ground(name) {
        UsbPin::Gnd
    } else if named_any(name, &["CC1"]) {
        UsbPin::Cc1
    } else if named_any(name, &["CC2"]) {
        UsbPin::Cc2
    } else if stem_any(name, &["SHIELD", "SHELL", "SH", "SHLD", "CHASSIS", "EP"]) {
        UsbPin::Shield
    } else if segments(name)
        .iter()
        .any(|s| superspeed.iter().any(|x| s.starts_with(x)))
    {
        UsbPin::Unused
    } else if data(&["D+", "DP"]) {
        UsbPin::Dp
    } else if data(&["D-", "DM", "DN"]) {
        UsbPin::Dm
    } else {
        return None;
    })
}

fn is_receptacle(def: &ComponentDef) -> bool {
    let roles: Vec<_> = def.symbol.pins.iter().map(|x| usb_pin(&x.name)).collect();
    [UsbPin::Vbus, UsbPin::Gnd, UsbPin::Cc1, UsbPin::Cc2]
        .iter()
        .all(|r| roles.contains(&Some(*r)))
        // A Type-C port controller has the same pins.
        && def.refdes_prefix != "U"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EsdPin {
    Io1,
    Io2,
    Gnd,
    Supply,
}

fn esd_pin(name: &str) -> Option<EsdPin> {
    if named_any(name, &["IO1", "IO_1"]) {
        Some(EsdPin::Io1)
    } else if named_any(name, &["IO2", "IO_2"]) {
        Some(EsdPin::Io2)
    } else if is_ground(name) {
        Some(EsdPin::Gnd)
    } else if named_any(name, &["VBUS", "VCC", "VP"]) {
        Some(EsdPin::Supply)
    } else {
        None
    }
}

fn is_esd_array(def: &ComponentDef) -> bool {
    let roles: Vec<_> = def.symbol.pins.iter().map(|x| esd_pin(&x.name)).collect();
    [EsdPin::Io1, EsdPin::Io2, EsdPin::Gnd]
        .iter()
        .all(|r| roles.contains(&Some(*r)))
        && !roles.contains(&None)
}

/// One Rd to ground on each CC pin.
fn rd_resistors(b: &mut Builder, cc: [usize; 2], gnd: usize, rd: f64) -> Result<(), BlockError> {
    b.value(
        "Rd",
        rd,
        "Ω",
        "fixed by the USB Type-C specification for a sink: Rd = 5.1 kΩ on each CC pin",
        &[],
    );
    // Strongest advertisement (3 A) sources 330 µA into Rd.
    let watts = calc::resistor_power_w(330e-6, rd)?;
    for (n, net) in ["CC1", "CC2"].into_iter().zip(cc) {
        let r = b.resistor(&format!("Rd on {n}"), rd, watts)?;
        b.chain(net, vec![r], &[], gnd);
    }
    b.cite("USB Type-C specification: a sink presents Rd = 5.1 kΩ to ground on CC1 and on CC2, each with its own resistor");
    b.note("Do not connect a USB PD controller that has Rd inside to these CC nets: the two pull-downs in parallel are no valid Rd. Use pd_controller: true instead.");
    Ok(())
}

fn usb_c_sink(b: &mut Builder, q: &UsbCSink) -> Result<(), BlockError> {
    const RD: f64 = 5100.0;
    let pd = q.pd_controller.unwrap_or(false);
    if q.vbus_max_v.is_some() && !pd {
        return Err(BlockError::Invalid(
            "vbus_max_v needs pd_controller: true; without Power Delivery VBUS is 5 V".into(),
        ));
    }
    let vbus_v = if pd {
        positive_or("vbus_max_v", q.vbus_max_v, 20.0)?
    } else {
        5.0
    };
    if !(5.0..=48.0).contains(&vbus_v) {
        return Err(BlockError::Invalid(format!(
            "vbus_max_v {vbus_v} V is outside the 5 V to 48 V USB Power Delivery offers"
        )));
    }
    let current = positive_or("current_a", q.current_a, 0.5)?;
    if current > 3.0 && !pd {
        return Err(BlockError::Invalid(format!(
            "current_a {current} A is above the 3 A a Type-C sink may draw at 5 V without USB Power Delivery; with a PD controller set pd_controller: true"
        )));
    }
    if current > 5.0 {
        return Err(BlockError::Invalid(format!(
            "current_a {current} A is above the 5 A limit of USB Type-C"
        )));
    }
    let bulk = positive_or("vbus_capacitance_f", q.vbus_capacitance_f, 4.7e-6)?;
    if !(0.999e-6..=10.01e-6).contains(&bulk) {
        return Err(BlockError::Invalid(format!(
            "vbus_capacitance_f {bulk:e} F is outside the 1 µF to 10 µF USB allows directly on VBUS; put more behind a soft-start switch on another net"
        )));
    }
    let data = q.usb2_data.unwrap_or(true);
    let esd = q.esd.unwrap_or(data);
    if esd && !data {
        return Err(BlockError::Invalid(
            "esd protects D+ and D-, which usb2_data: false leaves unconnected".into(),
        ));
    }
    let what = "USB-C receptacle (pins VBUS, GND, CC1, CC2)";
    let missing = || BlockError::PartNotInLibrary(what.into());
    let def = match &q.receptacle {
        Some(id) => find_part(b.p, id)?,
        None => search_parts(b.p, is_receptacle).ok_or_else(missing)?,
    };
    if !is_receptacle(&def) {
        let why = "a USB-C receptacle needs pins named VBUS, GND, CC1 and CC2";
        return Err(unsupported(&def.id, why));
    }
    let array = match (esd, &q.esd_part) {
        (false, _) => None,
        (true, Some(id)) => Some(find_part(b.p, id)?),
        (true, None) => Some(search_parts(b.p, is_esd_array).ok_or_else(|| {
            BlockError::PartNotInLibrary(
                "two-line ESD array (pins IO1, IO2, GND, VBUS); add one, name it in esd_part, or accept no protection with esd: false".to_string(),
            )
        })?),
    };
    if let Some(d) = array.as_ref().filter(|d| !is_esd_array(d)) {
        let why = "an ESD array needs pins named IO1, IO2, GND and VBUS only";
        return Err(unsupported(&d.id, why));
    }

    match ["current_max", "contact_current_max"]
        .iter()
        .find_map(|n| rating(&def, n, "A"))
    {
        Some(max) if current > max => {
            let why = format!("{current} A is above its rating of {max} A");
            return Err(unsupported(&def.id, why));
        }
        None if current > 3.0 => b.warn(format!(
            "{} has no current_max rating; confirm that its VBUS and GND contacts carry {current} A",
            def.id
        )),
        _ => {}
    }

    let j = b.add_main(def.clone(), "USB-C receptacle", None);
    let vbus = b.port("vbus", Some(vbus_v))?;
    let gnd = b.port("gnd", None)?;
    let cc = if pd {
        [b.port("cc1", None)?, b.port("cc2", None)?]
    } else {
        [b.internal("CC1")?, b.internal("CC2")?]
    };
    let pair = if data {
        Some([b.port("dp", None)?, b.port("dm", None)?])
    } else {
        None
    };
    let mut shield = vec![];
    for pin in &def.symbol.pins {
        let net = match (usb_pin(&pin.name), pair) {
            (Some(UsbPin::Vbus), _) => vbus,
            (Some(UsbPin::Gnd), _) => gnd,
            (Some(UsbPin::Cc1), _) => cc[0],
            (Some(UsbPin::Cc2), _) => cc[1],
            (Some(UsbPin::Dp), Some([dp, _])) => dp,
            (Some(UsbPin::Dm), Some([_, dm])) => dm,
            (Some(UsbPin::Shield), _) => {
                shield.push(pin.number.clone());
                continue;
            }
            (Some(_), _) => {
                b.no_connect(j, &pin.number);
                continue;
            }
            (None, _) if pin.electrical_type == PinType::NoConnect => continue,
            (None, _) => {
                let why = format!("the block does not know what its pin {} is for", pin.name);
                return Err(unsupported(&def.id, why));
            }
        };
        b.join(net, j, &pin.number);
    }
    let unused = |n: &PlanNet| n.kind == NetKind::Signal && n.pins.is_empty();
    if data && b.nets.iter().any(unused) {
        let why = "it has no D+ and D- pins; set usb2_data: false for a power-only connector";
        return Err(unsupported(&def.id, why));
    }

    if let (Some(d), Some([dp, dm])) = (array, pair) {
        let pins = d.symbol.pins.clone();
        let u = b.add_main(d, "ESD array on D+ and D-", None);
        for pin in &pins {
            let net = match esd_pin(&pin.name) {
                Some(EsdPin::Io1) => dp,
                Some(EsdPin::Io2) => dm,
                Some(EsdPin::Gnd) => gnd,
                _ => vbus,
            };
            b.join(net, u, &pin.number);
        }
        b.note("Place the ESD array next to the receptacle, with D+ and D- running through its pads before anything else.");
        b.cite("IEC 61000-4-2 practice: protect user-accessible connector lines at the connector");
    }

    if pd {
        b.note("Connect USB_CC1 and USB_CC2 to the PD controller. It must present Rd itself, dead battery included: if its datasheet asks for external 5.1 kΩ resistors, add them; if it has them inside, a second pair halves Rd and the source sees no valid sink.");
        b.cite(
            "USB Type-C specification: exactly one Rd of 5.1 kΩ to ground on each CC pin of a sink",
        );
    } else {
        rd_resistors(b, cc, gnd, RD)?;
    }

    let c = b.capacitor("VBUS capacitor", bulk, vbus_v)?;
    b.chain(vbus, vec![c], &[], gnd);
    b.cite("USB 2.0 / Type-C: 1 µF to 10 µF directly on VBUS of a device, to bound the inrush at attach");
    b.note("Cable hot-plug can ring VBUS well above its nominal voltage: check the input rating of whatever VBUS feeds, or add a TVS.");
    if pd {
        b.warn(format!(
            "VBUS is declared at {vbus_v} V, the highest contract; everything on it must stand that voltage, and the load must stay off until the contract is made"
        ));
    } else if current > 0.5 {
        b.warn(format!(
            "{current} A is above the 500 mA default USB 2.0 current: the design must read the CC voltage and stay within what the source advertises (default, 1.5 A or 3 A)"
        ));
    }

    if shield.is_empty() {
        b.note("The receptacle has no shield pin in the library, so the shield tie is not drawn.");
    } else if q.shield.unwrap_or_default() == ShieldTie::Direct {
        for n in &shield {
            b.join(gnd, j, n);
        }
        b.note("Shield tied directly to ground.");
    } else {
        let net = b.internal("SHIELD")?;
        for n in &shield {
            b.join(net, j, n);
        }
        let r = b.resistor("shield bleed", 1e6, 0.0)?;
        b.chain(net, vec![r], &[], gnd);
        let c = b.capacitor("shield RF bypass", 4.7e-9, vbus_v)?;
        b.chain(net, vec![c], &[], gnd);
        b.assume("Shield network 1 MΩ in parallel with 4.7 nF: common practice, not a USB requirement; choose the capacitor voltage for the ESD level the product must pass.");
    }
    Ok(())
}

// ---- LDO

fn ldo_regulator(b: &mut Builder, q: &LdoRegulator) -> Result<(), BlockError> {
    let vin = positive("vin_v", q.vin_v)?;
    let vout = positive("vout_v", q.vout_v)?;
    let iout = positive("iout_a", q.iout_a)?;
    let vin_min = positive_or("vin_min_v", q.vin_min_v, vin)?;
    if vin_min > vin {
        return Err(BlockError::Invalid(format!(
            "vin_min_v {vin_min} V is above vin_v {vin} V, the highest input"
        )));
    }
    let def = find_part(b.p, &q.regulator)?;
    let id = def.id.clone();
    let pins = def.symbol.pins.clone();
    let vin_pin = |n: &str| stem_any(n, &["VIN", "IN", "VI"]);
    let vout_pin = |n: &str| stem_any(n, &["VOUT", "OUT", "VO"]);
    let has = |f: &dyn Fn(&str) -> bool| pins.iter().any(|x| f(&x.name));
    if !(has(&vin_pin) && has(&vout_pin) && has(&is_ground)) {
        return Err(unsupported(
            &id,
            "a regulator needs pins named VIN, VOUT and GND",
        ));
    }
    // Only the rating counts: a name such as "30 V 150 mA 3.3 V LDO" holds other voltages too.
    let stated = rating(&def, "output_voltage", "V");
    match stated {
        Some(v) if (v - vout).abs() > 0.02 * vout => {
            return Err(unsupported(
                &id,
                format!("its output is {v} V, not the {vout} V asked for"),
            ));
        }
        Some(_) => {}
        None => b.warn(format!(
            "{id} has no output_voltage rating in the library; confirm it is a {vout} V version"
        )),
    }
    let limit = |name: &str, unit: &str, value: f64, what: &str| match rating(&def, name, unit) {
        Some(max) if value > max => Err(unsupported(
            &id,
            format!("{what} {value} {unit} is above its {name} rating of {max} {unit}"),
        )),
        found => Ok(found),
    };
    let vin_rated = limit("input_voltage_max", "V", vin, "input")?;
    limit("input_voltage_abs_max", "V", vin, "input")?;
    let iout_rated = limit("output_current_max", "A", iout, "output current")?;
    for (found, name) in [
        (vin_rated, "input_voltage_max"),
        (iout_rated, "output_current_max"),
    ] {
        if found.is_none() {
            b.warn(format!(
                "{id} has no {name} rating; that limit was not checked"
            ));
        }
    }
    let headroom = vin_min - vout;
    let from = [("Vin,min", vin_min, "V"), ("Vout", vout, "V")];
    b.value("dropout headroom", headroom, "V", "Vin,min - Vout", &from);
    match rating(&def, "dropout_voltage", "V") {
        Some(d) if headroom < d => {
            return Err(unsupported(
                &id,
                format!("{headroom:.3} V of headroom is below its {d} V dropout"),
            ));
        }
        Some(_) => {}
        None if headroom <= 0.0 => {
            return Err(unsupported(&id, "the lowest input is not above the output"));
        }
        None => b.warn(format!(
            "{id} has no dropout_voltage rating; dropout was not checked"
        )),
    }

    let watts = calc::linear_reg_dissipation_w(vin, vout, iout, 0.0)?;
    let from = [("Vin", vin, "V"), ("Vout", vout, "V"), ("Iout", iout, "A")];
    b.value("dissipation", watts, "W", "(Vin - Vout) * Iout", &from);
    thermal(b, &def, watts, q.ambient_c)?;

    let old_style = def.default_value.contains("1117");
    let cin = regulator_capacitor(b, &def, "input", q.input_capacitance_f, 10e-6)?;
    let default = if old_style { 22e-6 } else { 10e-6 };
    let cout = regulator_capacitor(b, &def, "output", q.output_capacitance_f, default)?;
    let esr_min = rating(&def, "output_esr_min", "Ω").filter(|r| *r > 0.0);
    let esr = match (q.output_esr_ohm, esr_min) {
        (Some(r), Some(m)) if r < m => {
            return Err(BlockError::Invalid(format!(
                "output_esr_ohm {r} Ω is below the {m} Ω minimum of {id}"
            )));
        }
        (Some(r), _) => Some(positive("output_esr_ohm", r)?),
        (None, Some(m)) => Some(Series::E24.at_least(m)?),
        (None, None) => None,
    };
    if let (Some(r), Some(max)) = (esr, rating(&def, "output_esr_max", "Ω")) {
        if r > max {
            return Err(BlockError::Invalid(format!(
                "output ESR {r} Ω is above the {max} Ω maximum of {id}"
            )));
        }
    }
    if esr.is_none() && old_style {
        b.warn("1117-class regulators are usually specified for output capacitors with some ESR (tantalum); a bare ceramic may oscillate. Check the stability range in the datasheet, and set output_esr_ohm to add series resistance.");
    } else if esr.is_none() {
        b.assume(format!(
            "{id} is taken as stable with a low-ESR ceramic output capacitor; the library has no output_esr_min. Confirm it in the datasheet."
        ));
    }

    let u = b.add_main(def, "regulator", None);
    let input = b.port("vin", Some(vin))?;
    let output = b.port("vout", Some(vout))?;
    let gnd = b.port("gnd", None)?;
    for pin in &pins {
        let net = if is_ground(&pin.name) {
            gnd
        } else if vin_pin(&pin.name) {
            input
        } else if vout_pin(&pin.name) {
            output
        } else if named_any(&pin.name, &["EN", "CE", "ENABLE"]) {
            b.port("en", None)?
        } else if pin.electrical_type == PinType::NoConnect {
            continue;
        } else if stem_any(&pin.name, &["NC", "PG", "PGOOD", "POK", "BYP", "NR"]) {
            b.no_connect(u, &pin.number);
            b.note(format!(
                "Pin {} of {id} is left unconnected; the datasheet says what it offers.",
                pin.name
            ));
            continue;
        } else {
            let why = format!("the block does not know what its pin {} is for", pin.name);
            return Err(unsupported(&id, why));
        };
        b.join(net, u, &pin.number);
    }
    let c = b.capacitor("input capacitor", cin, vin)?;
    b.chain(input, vec![c], &[], gnd);
    let c = b.capacitor("output capacitor", cout, vout)?;
    match esr {
        Some(r) => {
            let r = b.resistor("output ESR", r, 0.0)?;
            b.chain(output, vec![r, c], &[None], gnd);
        }
        None => b.chain(output, vec![c], &[], gnd),
    }
    let en = b.nets.iter().position(|n| n.port.as_deref() == Some("en"));
    match (en, q.enable_pullup) {
        (Some(en), None | Some(true)) => {
            let watts = vin * vin / 100e3;
            let r = b.resistor("enable pull-up", 100e3, watts)?;
            b.chain(input, vec![r], &[], en);
            b.note("EN is pulled to the input: check that the EN pin is rated for the full input voltage.");
        }
        (Some(_), Some(false)) => b.note("EN has no pull-up: something else must drive it."),
        (None, Some(true)) => return Err(unsupported(&id, "it has no enable pin to pull up")),
        (None, _) => {}
    }
    b.cite("Linear regulator dissipation (Vin - Vout) * Iout; quiescent current ignored");
    b.cite("Ceramic capacitors used at no more than half their rated voltage (DC-bias loss)");
    Ok(())
}

/// The `side` (input or output) capacitor of a regulator: as given, else twice the minimum the
/// library states, else `default` with the assumption recorded.
fn regulator_capacitor(
    b: &mut Builder,
    def: &ComponentDef,
    side: &str,
    given: Option<f64>,
    default: f64,
) -> Result<f64, BlockError> {
    let id = &def.id;
    let name = format!("{side}_capacitance_min");
    let least = rating(def, &name, "F").filter(|m| *m > 0.0);
    match (given, least) {
        (Some(c), Some(m)) if c < m => Err(BlockError::Invalid(format!(
            "{side}_capacitance_f {} is below the {} minimum of {id}",
            farad_text(c),
            farad_text(m)
        ))),
        (Some(c), _) => positive(&format!("{side}_capacitance_f"), c),
        (None, Some(m)) => {
            let c = Series::E6.at_least(2.0 * m)?;
            let formula = "next E6 value not below 2 * Cmin (margin for DC-bias loss)";
            let from = [("Cmin", m, "F")];
            b.value(&format!("{side} capacitor"), c, "F", formula, &from);
            Ok(c)
        }
        (None, None) => {
            b.assume(format!(
                "{id} has no {name} in the library: {}F taken as a conservative {side} capacitor; confirm it in the datasheet",
                farad_text(default)
            ));
            Ok(default)
        }
    }
}

/// Junction temperature and package limit of a part that dissipates `watts`, as far as the
/// library knows its thermal data.
pub(super) fn thermal(
    b: &mut Builder,
    def: &ComponentDef,
    watts: f64,
    ambient: Option<f64>,
) -> Result<(), BlockError> {
    let first = |names: &[&str], unit: &str| names.iter().find_map(|n| rating(def, n, unit));
    let theta = first(THETA_JA_RATINGS, "°C/W");
    let tj_max = first(TJ_MAX_RATINGS, "°C");
    let power = first(POWER_RATINGS, "W");
    let id = &def.id;
    if let Some(max) = power.filter(|max| watts > *max) {
        b.warn(format!(
            "{id} dissipates {watts:.2} W, above its {max} W package limit"
        ));
    }
    if let Some(theta) = theta {
        let ta = match ambient.or(b.p.constraints.ambient_temp_c) {
            Some(t) if t.is_finite() => t,
            Some(t) => {
                return Err(BlockError::Invalid(format!(
                    "ambient_c must be a finite temperature, got {t}"
                )));
            }
            None => {
                b.assume("Ambient 25 °C: neither ambient_c nor the project states one.");
                25.0
            }
        };
        let tj = calc::junction_temp_c(ta, watts, theta)?;
        let from = [("Ta", ta, "°C"), ("P", watts, "W"), ("θJA", theta, "°C/W")];
        b.value("junction temperature", tj, "°C", "Ta + P * θJA", &from);
        match tj_max {
            Some(max) if tj > max => b.warn(format!(
                "{id} would reach {tj:.0} °C, above its {max} °C junction limit: lower the input voltage or current, or use a better cooled package"
            )),
            Some(_) => {}
            None => b.warn(format!(
                "{id} has no tj_max rating; the junction estimate was not compared with a limit"
            )),
        }
    } else if power.is_none() {
        b.warn(format!(
            "{id} has no thermal data in the library: whether the package can dissipate {watts:.2} W was NOT checked"
        ));
    }
    Ok(())
}

// ---- MCU

const RESET_NAMES: &[&str] = &[
    "NRST", "RESET", "RST", "EN", "CHIP_PU", "MCLR", "RUN", "RESETN", "NRESET", "RSTN",
];

/// The one pin of `def` with this number or name.
fn find_pin(def: &ComponentDef, wanted: &str) -> Result<usize, BlockError> {
    let pins = &def.symbol.pins;
    if let Some(i) = pins.iter().position(|x| x.number == wanted) {
        return Ok(i);
    }
    let name = wanted.trim().to_uppercase();
    let hits: Vec<usize> = (0..pins.len())
        .filter(|i| {
            let pin = &pins[*i].name;
            pin.to_uppercase() == name || segments(pin).contains(&name)
        })
        .collect();
    match hits[..] {
        [i] => Ok(i),
        [] => Err(BlockError::Invalid(format!(
            "{} has no pin {wanted}",
            def.id
        ))),
        _ => Err(BlockError::Invalid(format!(
            "{} has {} pins named {wanted}; use a pin number",
            def.id,
            hits.len()
        ))),
    }
}

/// Net-name form of a pin name: its first alternative, unusual characters replaced.
fn net_suffix(name: &str) -> String {
    let first = segments(name).into_iter().next().unwrap_or_default();
    let keep = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-');
    first
        .chars()
        .map(|c| if keep(c) { c } else { '_' })
        .collect()
}

fn mcu_minimum(b: &mut Builder, q: &McuMinimum) -> Result<(), BlockError> {
    let supply = positive("supply_v", q.supply_v)?;
    let decoupling = positive_or("decoupling_f", q.decoupling_f, 100e-9)?;
    let bulk = positive_or("bulk_f", q.bulk_f, 10e-6)?;
    let pullup = positive_or("reset_pullup_ohm", q.reset_pullup_ohm, 10e3)?;
    let def = find_part(b.p, &q.mcu)?;
    let id = def.id.clone();
    let pins = def.symbol.pins.clone();
    for (name, bad) in [("supply_voltage_max", 1.0), ("supply_voltage_min", -1.0)] {
        match rating(&def, name, "V") {
            Some(r) if (supply - r) * bad > 0.0 => {
                let why = format!("supply_v {supply} V is outside its {name} of {r} V");
                return Err(unsupported(&id, why));
            }
            Some(_) => {}
            None => b.warn(format!(
                "{id} has no {name} rating; that limit was not checked"
            )),
        }
    }
    let is_supply =
        |i: usize| pins[i].electrical_type == PinType::PowerIn && !is_ground(&pins[i].name);
    let grounds: Vec<usize> = (0..pins.len())
        .filter(|i| is_ground(&pins[*i].name))
        .collect();
    let supplies: Vec<usize> = (0..pins.len()).filter(|i| is_supply(*i)).collect();
    let negative = |i: &&usize| named_any(&pins[**i].name, &["VEE", "V-"]);
    if let Some(i) = supplies.iter().find(negative) {
        let why = format!("its pin {} is a negative supply", pins[*i].name);
        return Err(unsupported(&id, why));
    }
    if grounds.is_empty() || supplies.is_empty() {
        let why = "an MCU needs a ground pin and a power-input supply pin";
        return Err(unsupported(&id, why));
    }
    let reset = match &q.reset_pin {
        Some(name) => Some(find_pin(&def, name)?),
        None => RESET_NAMES
            .iter()
            .find_map(|n| pins.iter().position(|x| named_any(&x.name, &[*n]))),
    };
    let esp32 = id.to_uppercase().contains("ESP32");
    let reset_cap = if esp32 { 1e-6 } else { 100e-9 };
    let reset_cap = positive_or("reset_capacitance_f", q.reset_capacitance_f, reset_cap)?;

    let u = b.add_main(def.clone(), "MCU", None);
    let vdd = b.port("vdd", Some(supply))?;
    let gnd = b.port("gnd", None)?;
    // Net of every pin the block connects, by pin index.
    let mut nets: BTreeMap<usize, usize> = BTreeMap::new();
    nets.extend(grounds.iter().map(|i| (*i, gnd)));
    nets.extend(supplies.iter().map(|i| (*i, vdd)));
    if let Some(i) = reset {
        if nets.contains_key(&i) {
            let why = format!("its pin {} is a supply, not a reset", pins[i].name);
            return Err(unsupported(&id, why));
        }
        let net = b.port("reset", None)?;
        b.warn_of_other_resets("reset", net);
        nets.insert(i, net);
    }
    for (name, net) in &q.pin_nets {
        let i = find_pin(&def, name)?;
        if nets.contains_key(&i) {
            return Err(BlockError::Invalid(format!(
                "pin_nets: {name} already has a net in this block (supply, ground, reset or named twice)"
            )));
        }
        let net = net.trim();
        if net.is_empty() {
            return Err(BlockError::Invalid(format!(
                "pin_nets: {name} has no net name"
            )));
        }
        nets.insert(i, b.named(net, NetKind::Signal, None)?);
    }
    let mut straps = vec![];
    for s in &q.straps {
        let i = find_pin(&def, &s.pin)?;
        let ohm = positive_or("straps ohm", s.ohm, 10e3)?;
        if straps.iter().any(|(x, _, _)| *x == i) {
            return Err(BlockError::Invalid(format!(
                "straps: {} is named twice",
                s.pin
            )));
        }
        if grounds.contains(&i) || supplies.contains(&i) || reset == Some(i) {
            return Err(BlockError::Invalid(format!(
                "straps: {} is a supply, ground or reset pin",
                s.pin
            )));
        }
        if let std::collections::btree_map::Entry::Vacant(e) = nets.entry(i) {
            e.insert(b.internal(&net_suffix(&pins[i].name))?);
        }
        straps.push((i, s.level, ohm));
    }
    let mut header = vec![];
    for entry in &q.header {
        let net = match entry.trim().to_uppercase().as_str() {
            "VDD" => vdd,
            "GND" => gnd,
            "RESET" => match reset {
                Some(i) => nets[&i],
                None => {
                    let why = "it has no reset pin for the header; name it in reset_pin";
                    return Err(unsupported(&id, why));
                }
            },
            _ => {
                let i = find_pin(&def, entry)?;
                match nets.get(&i) {
                    Some(net) => *net,
                    None => {
                        let net = b.internal(&net_suffix(&pins[i].name))?;
                        nets.insert(i, net);
                        net
                    }
                }
            }
        };
        header.push(net);
    }
    if !(header.is_empty() || (2..=10).contains(&header.len())) {
        return Err(BlockError::Invalid(format!(
            "header has {} entries; 2 to 10 are possible",
            header.len()
        )));
    }

    let mut open = vec![];
    for (i, pin) in pins.iter().enumerate() {
        if let Some(net) = nets.get(&i) {
            b.join(*net, u, &pin.number);
        } else if pin.electrical_type != PinType::NoConnect {
            open.push(pin.name.clone());
            if q.unused_pins == Some(UnusedPins::NoConnect) {
                b.no_connect(u, &pin.number);
            }
        }
    }
    if !header.is_empty() {
        let conn = find_part(b.p, &format!("CONN_1x{:02}_P2.54", header.len()))?;
        let numbers: Vec<String> = conn.symbol.pins.iter().map(|x| x.number.clone()).collect();
        let j = b.add_main(conn, "programming header", None);
        for (net, number) in header.iter().zip(&numbers) {
            b.join(*net, j, number);
        }
    }
    for i in &supplies {
        let role = format!("decoupling of {} (pin {})", pins[*i].name, pins[*i].number);
        let c = b.capacitor(&role, decoupling, supply)?;
        b.chain(vdd, vec![c], &[], gnd);
    }
    let c = b.capacitor("bulk capacitor", bulk, supply)?;
    b.chain(vdd, vec![c], &[], gnd);
    if let Some(i) = reset {
        let r = b.resistor("reset pull-up", pullup, supply * supply / pullup)?;
        let c = b.capacitor("reset capacitor", reset_cap, supply)?;
        b.chain(vdd, vec![r, c], &[Some(nets[&i])], gnd);
        let tau = calc::rc_time_constant_s(pullup, reset_cap)?;
        let from = [("R", pullup, "Ω"), ("C", reset_cap, "F")];
        b.value("reset time constant", tau, "s", "R * C", &from);
    } else {
        b.warn(format!(
            "{id} has no pin with a known reset name, so there is no reset circuit; name it in reset_pin"
        ));
    }
    for (i, level, ohm) in straps {
        let role = format!("strap of {}", pins[i].name);
        let r = b.resistor(&role, ohm, supply * supply / ohm)?;
        match level {
            StrapLevel::High => b.chain(vdd, vec![r], &[], nets[&i]),
            StrapLevel::Low => b.chain(nets[&i], vec![r], &[], gnd),
        }
    }

    if q.straps.is_empty() {
        b.warn(format!(
            "no strapping resistors were asked for: check the boot-mode pins of {id} in its datasheet"
        ));
    }
    if !open.is_empty() && q.unused_pins != Some(UnusedPins::NoConnect) {
        b.note(format!(
            "{} pins are open for later wiring and ERC-001 reports them until then: {}",
            open.len(),
            open.join(", ")
        ));
    }
    if let Some(name) = open.iter().find(|n| {
        ["VCAP", "VREF", "VDD", "VCORE"]
            .iter()
            .any(|x| n.to_uppercase().starts_with(x))
    }) {
        b.warn(format!(
            "pin {name} is not a plain supply input and was not connected; the datasheet says what it needs"
        ));
    }
    if esp32 {
        b.cite("Espressif hardware design guidance: RC delay on EN of about 10 kΩ and 1 µF");
    }
    b.cite("Common MCU practice: one 100 nF ceramic at every supply pin and one bulk capacitor per supply");
    b.note("Place each decoupling capacitor at its own supply pin.");
    Ok(())
}

// ---- I2C

fn i2c_pullups(b: &mut Builder, q: &I2cPullups) -> Result<(), BlockError> {
    let vdd = positive("supply_v", q.supply_v)?;
    let cb = positive("bus_capacitance_f", q.bus_capacitance_f)?;
    // Rise time and bus capacitance limits, and the low-level sink current above 2 V.
    let (mode, rise, most, sink) = match q.speed {
        I2cSpeed::Standard => ("Standard-mode", 1000e-9, 400e-12, 3e-3),
        I2cSpeed::Fast => ("Fast-mode", 300e-9, 400e-12, 3e-3),
        I2cSpeed::FastPlus => ("Fast-mode Plus", 120e-9, 550e-12, 20e-3),
    };
    if cb > most * 1.000_001 {
        return Err(BlockError::Invalid(format!(
            "bus_capacitance_f {} is above the {} limit of {mode}; split the bus with a buffer",
            farad_text(cb),
            farad_text(most)
        )));
    }
    let (vol, iol) = if vdd > 2.0 {
        (0.4, sink)
    } else {
        (0.2 * vdd, 2e-3)
    };
    let low = calc::i2c_pullup_min_ohm(vdd, vol, iol)?;
    let high = calc::i2c_pullup_max_ohm(rise, cb)?;
    let from = [("Vdd", vdd, "V"), ("VOL", vol, "V"), ("IOL", iol, "A")];
    b.value("Rmin", low, "Ω", "(Vdd - VOL) / IOL", &from);
    let from = [("tr", rise, "s"), ("Cb", cb, "F")];
    b.value("Rmax", high, "Ω", "tr / (0.8473 * Cb)", &from);
    if low > high {
        return Err(BlockError::Invalid(format!(
            "no resistor satisfies {mode} at {vdd} V and {}: at least {low:.0} Ω for the sink current, at most {high:.0} Ω for the rise time; lower the capacitance or the speed",
            farad_text(cb)
        )));
    }
    let ohm = match q.pullup_ohm {
        Some(r) if !(low..=high).contains(&r) => {
            return Err(BlockError::Invalid(format!(
                "pullup_ohm {r} Ω is outside the {low:.0} Ω to {high:.0} Ω that {mode} allows here"
            )));
        }
        Some(r) => r,
        None => {
            let r = Series::E24.nearest((low * high).sqrt())?;
            let from = [("Rmin", low, "Ω"), ("Rmax", high, "Ω")];
            let formula = "E24 value nearest to sqrt(Rmin * Rmax), equal margin to both limits";
            b.value("pull-up", r, "Ω", formula, &from);
            r
        }
    };
    if !(low..=high).contains(&ohm) {
        return Err(BlockError::Invalid(format!(
            "no E24 value lies between {low:.0} Ω and {high:.0} Ω; give pullup_ohm"
        )));
    }

    let watts = vdd * vdd / ohm;
    let sda = b.resistor("SDA pull-up", ohm, watts)?;
    let scl = b.resistor("SCL pull-up", ohm, watts)?;
    let vcc = b.port("vcc", Some(vdd))?;
    for (port, link) in [("sda", sda), ("scl", scl)] {
        let net = b.port(port, None)?;
        let name = b.nets[net].name.clone();
        let present = pullups_on(b.p, &b.netlist, &name);
        if !present.is_empty() {
            return Err(BlockError::Conflict(format!(
                "{name} already has pull-ups ({}): a bus gets one pair, not one per device",
                present.join(", ")
            )));
        }
        b.chain(vcc, vec![link], &[], net);
    }
    b.assume(format!(
        "Total capacitance of one line {}: the caller's estimate of pins, tracks and cable.",
        farad_text(cb)
    ));
    b.note("Modules with their own pull-ups add in parallel: remove those, or count them here.");
    b.cite("I2C-bus specification (NXP UM10204): rise time 0.3 to 0.7 Vdd, VOL and IOL limits and bus capacitance per mode");
    Ok(())
}

/// Resistors from `net` to a net that a power port or power output drives, ground excepted.
fn pullups_on(p: &Project, nl: &Netlist, net: &str) -> Vec<String> {
    let on = nl.nets.get(net).into_iter().flat_map(|n| &n.pins);
    on.filter(|pin| {
        let Some(s) = p.schematic.symbols.get(&pin.symbol_id) else {
            return false;
        };
        let Some(def) = p.library.get(&s.component_id) else {
            return false;
        };
        def.category == "Resistor"
            && def.symbol.pins.iter().any(|other| {
                nl.pin_net
                    .get(&(s.id.clone(), other.number.clone()))
                    .filter(|n| n.as_str() != net && !is_ground(n))
                    .and_then(|n| nl.nets.get(n))
                    .is_some_and(|n| n.has_power_port || has_source(n))
            })
    })
    .map(|pin| pin.refdes.clone())
    .collect()
}

// ---- LED

fn indicator_led(b: &mut Builder, q: &IndicatorLed) -> Result<(), BlockError> {
    let ideal = calc::led_resistor_ohm(q.supply_v, q.forward_v, q.current_a)?;
    let ohm = Series::E24.at_least(ideal)?;
    let from = [
        ("Vs", q.supply_v, "V"),
        ("Vf", q.forward_v, "V"),
        ("If", q.current_a, "A"),
    ];
    b.value("ideal resistor", ideal, "Ω", "(Vs - Vf) / If", &from);
    let from = [("R", ideal, "Ω")];
    b.value("resistor", ohm, "Ω", "next E24 value not below R", &from);
    let amps = (q.supply_v - q.forward_v) / ohm;
    let from = [
        ("Vs", q.supply_v, "V"),
        ("Vf", q.forward_v, "V"),
        ("R", ohm, "Ω"),
    ];
    b.value("LED current", amps, "A", "(Vs - Vf) / R", &from);
    let watts = calc::resistor_power_w(amps, ohm)?;
    let from = [("If", amps, "A"), ("R", ohm, "Ω")];
    b.value("resistor dissipation", watts, "W", "If^2 * R", &from);

    let def = find_part(b.p, q.led.as_deref().unwrap_or("LED_0603"))?;
    match rating(&def, "forward_current_max", "A") {
        Some(max) if q.current_a > max => {
            let why = format!("{} A is above its {max} A forward current", q.current_a);
            return Err(unsupported(&def.id, why));
        }
        Some(_) => {}
        None => b.warn(format!(
            "{} has no forward_current_max rating; the LED current was not checked",
            def.id
        )),
    }
    let r = b.resistor("series resistor", ohm, watts)?;
    let d = b.add(def, "indicator LED", q.color.clone());
    let d = b.link(d, Some("A"))?;
    let drive = q.drive.unwrap_or_default();
    let top = match drive {
        LedDrive::ActiveHigh => b.port("signal", None)?,
        _ => b.port("vcc", Some(q.supply_v))?,
    };
    let bottom = match drive {
        LedDrive::ActiveLow => b.port("signal", None)?,
        _ => b.port("gnd", None)?,
    };
    b.chain(top, vec![r, d], &[None], bottom);
    if drive != LedDrive::AlwaysOn {
        b.note(format!(
            "The driving pin must carry {:.1} mA; its own voltage drop lowers the LED current.",
            amps * 1e3
        ));
    }
    b.assume(format!(
        "Forward voltage {} V at {} A as given; it varies with colour, part and temperature.",
        q.forward_v, q.current_a
    ));
    b.cite("Ohm's law across the series resistor");
    Ok(())
}

// ---- crystal

fn crystal(b: &mut Builder, q: &Crystal) -> Result<(), BlockError> {
    let hertz = positive("frequency_hz", q.frequency_hz)?;
    let def = find_part(b.p, q.crystal.as_deref().unwrap_or("XTAL_3225"))?;
    let rated = rating(&def, "load_capacitance", "F");
    let load = match (q.load_capacitance_f, rated) {
        (Some(c), _) => positive("load_capacitance_f", c)?,
        (None, Some(c)) => {
            b.assume(format!(
                "Load capacitance {} from the library's {}; confirm it for the crystal bought.",
                farad_text(c),
                def.id
            ));
            c
        }
        (None, None) => {
            return Err(BlockError::Invalid(format!(
                "{} has no load_capacitance rating; give load_capacitance_f",
                def.id
            )));
        }
    };
    let stray = match q.stray_capacitance_f {
        Some(c) => c,
        None => {
            b.assume(
                "Stray capacitance 3 pF (pins and tracks); measure or estimate it for the layout.",
            );
            3e-12
        }
    };
    let ideal = calc::crystal_load_capacitor_f(load, stray)?;
    let cap = Series::E24.nearest(ideal)?;
    let from = [("CL", load, "F"), ("Cstray", stray, "F")];
    b.value("ideal capacitor", ideal, "F", "2 * (CL - Cstray)", &from);
    let from = [("C", ideal, "F")];
    b.value("load capacitor", cap, "F", "nearest E24 value", &from);
    let got = cap / 2.0 + stray;
    let from = [("C", cap, "F"), ("Cstray", stray, "F")];
    b.value("resulting load", got, "F", "C / 2 + Cstray", &from);

    let two: Vec<String> = def
        .symbol
        .pins
        .iter()
        .filter(|x| !is_ground(&x.name) && x.electrical_type != PinType::NoConnect)
        .map(|x| x.number.clone())
        .collect();
    let case: Vec<String> = def
        .symbol
        .pins
        .iter()
        .filter(|x| is_ground(&x.name))
        .map(|x| x.number.clone())
        .collect();
    let [a, z] = &two[..] else {
        return Err(unsupported(&def.id, "a crystal needs two terminals"));
    };
    let y = b.add_main(def, "crystal", Some(hertz_text(hertz)));
    let xin = b.port("xin", None)?;
    let xout = b.port("xout", None)?;
    let gnd = b.port("gnd", None)?;
    b.join(xin, y, a);
    b.join(xout, y, z);
    for n in &case {
        b.join(gnd, y, n);
    }
    for (role, net) in [("load capacitor XIN", xin), ("load capacitor XOUT", xout)] {
        let c = b.capacitor(role, cap, 5.0)?;
        b.chain(net, vec![c], &[], gnd);
    }
    b.note("Use C0G/NP0 load capacitors and keep crystal, capacitors and MCU pins close together.");
    b.note("Drive level and oscillator gain margin are NOT checked: they need the crystal ESR and the MCU's transconductance.");
    b.cite("Parallel-resonant crystal load: CL = C1 * C2 / (C1 + C2) + Cstray with C1 = C2");
    Ok(())
}

// ---- reset button

fn reset_button(b: &mut Builder, q: &ResetButton) -> Result<(), BlockError> {
    let supply = positive("supply_v", q.supply_v)?;
    let only = q.switch_only.unwrap_or(false);
    if only && (q.pullup_ohm.is_some() || q.debounce_s.is_some()) {
        return Err(BlockError::Invalid(
            "switch_only places no pull-up or capacitor, so pullup_ohm and debounce_s do not apply"
                .into(),
        ));
    }
    let def = find_part(b.p, q.switch.as_deref().unwrap_or("SW_Tactile_6x6_THT"))?;
    let s = b.add(def, "push button", None);
    let s = b.link(s, None)?;
    let out = b.port("out", None)?;
    b.warn_of_other_resets("out", out);
    let gnd = b.port("gnd", None)?;
    b.chain(out, vec![s], &[], gnd);
    if only {
        b.note("Only the button was placed: the net needs its own pull-up.");
        return Ok(());
    }
    let ohm = positive_or("pullup_ohm", q.pullup_ohm, 10e3)?;
    let wanted = positive_or("debounce_s", q.debounce_s, 1e-3)?;
    let cap = Series::E6.nearest(wanted / ohm)?;
    let from = [("tau", wanted, "s"), ("R", ohm, "Ω")];
    let formula = "E6 value nearest to tau / R";
    b.value("debounce capacitor", cap, "F", formula, &from);
    let tau = calc::rc_time_constant_s(ohm, cap)?;
    let from = [("R", ohm, "Ω"), ("C", cap, "F")];
    b.value("debounce time constant", tau, "s", "R * C", &from);
    let vcc = b.port("vcc", Some(supply))?;
    let r = b.resistor("pull-up", ohm, supply * supply / ohm)?;
    let c = b.capacitor("debounce capacitor", cap, supply)?;
    b.chain(vcc, vec![r, c], &[Some(out)], gnd);
    b.note("The RC filters the release edge; a press discharges the capacitor through the contacts at once.");
    b.cite("RC debounce: time constant R * C against contact bounce of a few milliseconds");
    Ok(())
}

// ---- divider

fn resistor_divider(b: &mut Builder, q: &ResistorDivider) -> Result<(), BlockError> {
    let bottom = positive_or("bottom_ohm", q.bottom_ohm, 10e3)?;
    let low = Series::E96.nearest(bottom)?;
    let pct = positive_or("tolerance_pct", q.tolerance_pct, 1.0)?;
    if pct >= 50.0 {
        return Err(BlockError::Invalid(format!(
            "tolerance_pct {pct} is too large"
        )));
    }
    let ideal = calc::divider_top_ohm(q.vin_v, q.vout_v, low)?;
    let top = Series::E96.nearest(ideal)?;
    let from = [
        ("Vin", q.vin_v, "V"),
        ("Vout", q.vout_v, "V"),
        ("R2", low, "Ω"),
    ];
    b.value("ideal R1", ideal, "Ω", "R2 * (Vin / Vout - 1)", &from);
    let from = [("R1", ideal, "Ω")];
    b.value("R1", top, "Ω", "nearest E96 value", &from);
    let from = [("R2", bottom, "Ω")];
    b.value("R2", low, "Ω", "nearest E96 value", &from);
    let t = pct / 100.0;
    for (name, r1, r2) in [
        ("output", top, low),
        ("lowest output", top * (1.0 + t), low * (1.0 - t)),
        ("highest output", top * (1.0 - t), low * (1.0 + t)),
    ] {
        let v = calc::divider_vout(q.vin_v, r1, r2)?;
        let from = [("Vin", q.vin_v, "V"), ("R1", r1, "Ω"), ("R2", r2, "Ω")];
        b.value(name, v, "V", "Vin * R2 / (R1 + R2)", &from);
    }
    let amps = q.vin_v / (top + low);
    let from = [("Vin", q.vin_v, "V"), ("R1", top, "Ω"), ("R2", low, "Ω")];
    b.value("divider current", amps, "A", "Vin / (R1 + R2)", &from);

    let r1 = b.resistor("top resistor", top, calc::resistor_power_w(amps, top)?)?;
    let r2 = b.resistor("bottom resistor", low, calc::resistor_power_w(amps, low)?)?;
    let vin = b.port("vin", Some(q.vin_v))?;
    let out = b.port("out", None)?;
    let gnd = b.port("gnd", None)?;
    b.chain(vin, vec![r1, r2], &[Some(out)], gnd);
    if let Some(c) = q.filter_f {
        let farad = positive("filter_f", c)?;
        let ohm = top * low / (top + low);
        let tau = calc::rc_time_constant_s(ohm, farad)?;
        let from = [("R1||R2", ohm, "Ω"), ("C", farad, "F")];
        b.value("filter time constant", tau, "s", "(R1 || R2) * C", &from);
        let c = b.capacitor("filter capacitor", farad, q.vout_v)?;
        b.chain(out, vec![c], &[], gnd);
    }
    b.assume(format!(
        "Unloaded output: whatever it feeds must draw far less than the {} divider current.",
        micro_amps(amps)
    ));
    b.cite(
        "Unloaded resistive divider; worst case with both resistors at opposite tolerance limits",
    );
    b.note(format!(
        "Resistors {} over {}, {pct} % parts.",
        ohm_text(top),
        ohm_text(low)
    ));
    Ok(())
}

fn micro_amps(amps: f64) -> String {
    format!("{:.0} µA", amps * 1e6)
}
