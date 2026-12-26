//! Circuits at the edge of a board: a switched load, an isolated input and an RS-485 port.

use super::blocks::{is_ground, named_any};
use super::power::{check_limit, fet, missing, pin_of, smallest};
use super::values::Series;
use super::*;

/// Least current transfer ratio assumed for an optocoupler; ordinary grades start here.
const LEAST_CTR: f64 = 0.5;
/// Characteristic impedance of RS-485 cable, and so the termination.
const LINE_OHM: f64 = 120.0;
/// Voltage across an idle bus that every receiver reads as a one.
const IDLE_V: f64 = 0.2;

// ---- low-side switch

pub(super) fn low_side_switch(b: &mut Builder, q: &LowSideSwitch) -> Result<(), BlockError> {
    let volts = positive("load_v", q.load_v)?;
    let amps = positive("current_a", q.current_a)?;
    let drive = positive("drive_v", q.drive_v)?;
    let gate_ohm = positive_or("gate_ohm", q.gate_ohm, 100.0)?;
    let switch = fet(b, &q.mosfet, 'N', volts, amps)?;
    let diode = match q.inductive != Some(false) {
        true => Some(
            smallest(b, "forward_current_max", "A", amps, |d| {
                d.category == "Diode"
                    && d.symbol.pins.len() == 2
                    && rating(d, "zener_voltage", "V").is_none()
                    && rating(d, "reverse_voltage_max", "V").is_some_and(|v| v >= 1.25 * volts)
            })
            .ok_or_else(|| missing(format!("flyback diode for {volts} V and {amps} A")))?,
        ),
        false => None,
    };

    let t = b.add_main(switch.clone(), "switch", None);
    let gnd = b.port("gnd", None)?;
    let load = b.port("load", None)?;
    let input = b.port("in", None)?;
    let gate = b.internal("GATE")?;
    b.carry(load, amps);
    for (net, pin) in [(load, "D"), (gnd, "S"), (gate, "G")] {
        b.join(net, t, &pin_of(&switch, &[pin])?);
    }
    let r = b.resistor("gate resistor", gate_ohm, 0.0)?;
    b.chain(input, vec![r], &[], gate);
    let r = b.resistor("gate pull-down", 100e3, drive * drive / 100e3)?;
    b.chain(gate, vec![r], &[], gnd);
    if let Some(d) = diode {
        let supply = b.port("vload", Some(volts))?;
        b.carry(supply, amps);
        let d = b.add(d, "flyback diode", None);
        let d = b.link(d, Some("K"))?;
        b.chain(supply, vec![d], &[], load);
        b.note("The flyback diode makes a coil release slowly; a relay or valve that must open fast needs a clamp of higher voltage.");
    }
    b.warn(format!(
        "{}: check in the datasheet that it is fully on at a gate voltage of {drive} V (on-resistance stated at or below that voltage), and its loss at {amps} A; the library does not hold it",
        switch.id
    ));
    b.cite("Low-side N-channel switch, off while its input floats; MOSFET voltage with 25 % margin and current at 75 %; flyback diode rated for the load current");
    Ok(())
}

// ---- isolated input

pub(super) fn opto_input(b: &mut Builder, q: &OptoInput) -> Result<(), BlockError> {
    let volts = positive("input_v", q.input_v)?;
    let supply = positive("supply_v", q.supply_v)?;
    let wanted = positive_or("current_a", q.current_a, 0.005)?;
    let forward = positive_or("forward_v", q.forward_v, 1.2)?;
    let pullup = positive_or("pullup_ohm", q.pullup_ohm, 10e3)?;
    if volts <= forward {
        return Err(BlockError::Invalid(format!(
            "input_v {volts} V does not exceed the LED's {forward} V"
        )));
    }
    let part = find_part(b.p, q.optocoupler.as_deref().unwrap_or("PC817_DIP-4"))?;
    if part.symbol.pins.len() != 4 {
        return Err(unsupported(
            &part.id,
            "an optocoupler with the pins A, K, C and E is needed",
        ));
    }
    let ohm = Series::E24.nearest((volts - forward) / wanted)?;
    let from = [
        ("Vin", volts, "V"),
        ("Vf", forward, "V"),
        ("I", wanted, "A"),
    ];
    b.value(
        "series resistor",
        ohm,
        "Ω",
        "(Vin - Vf) / I, nearest E24 value",
        &from,
    );
    let current = (volts - forward) / ohm;
    let from = [("Vin", volts, "V"), ("Vf", forward, "V"), ("R", ohm, "Ω")];
    b.value("LED current", current, "A", "(Vin - Vf) / R", &from);
    // Twice the pull-up current, so that the output saturates with an aged LED.
    let need = 2.0 * supply / pullup / LEAST_CTR;
    let from = [
        ("Vcc", supply, "V"),
        ("pull-up", pullup, "Ω"),
        ("least CTR", LEAST_CTR, ""),
    ];
    b.value(
        "LED current needed",
        need,
        "A",
        "2 * Vcc / pull-up / CTR",
        &from,
    );
    if current < need {
        return Err(BlockError::Invalid(format!(
            "{:.2} mA through the LED may not pull the output low: {:.2} mA are needed; raise current_a or pullup_ohm",
            current * 1e3,
            need * 1e3
        )));
    }

    let u = b.add_main(part.clone(), "optocoupler", None);
    let positive_side = b.port("in_pos", None)?;
    let negative_side = b.port("in_neg", None)?;
    let vcc = b.port("vcc", Some(supply))?;
    let gnd = b.port("gnd", None)?;
    let out = b.port("out", None)?;
    let anode = b.internal("LED")?;
    for (net, pin) in [(anode, "A"), (negative_side, "K"), (out, "C"), (gnd, "E")] {
        b.join(net, u, &pin_of(&part, &[pin])?);
    }
    let r = b.resistor("series resistor", ohm, (volts - forward) * current)?;
    b.chain(positive_side, vec![r], &[], anode);
    let d = find_part(b.p, "1N4148W_SOD-123")?;
    let d = b.add(d, "reverse voltage clamp", None);
    let d = b.link(d, Some("K"))?;
    b.chain(anode, vec![d], &[], negative_side);
    let r = b.resistor("output pull-up", pullup, supply * supply / pullup)?;
    b.chain(vcc, vec![r], &[], out);
    b.assume(format!(
        "LED forward voltage {forward} V and a current transfer ratio of at least {:.0} %; compare both with the datasheet of {}.",
        LEAST_CTR * 100.0,
        part.id
    ));
    b.note("The output is low while the input is energised.");
    b.warn("The input is isolated only as far as the layout keeps it so: no copper, plane or ground of the logic side under the input side, and in_neg must not be the board's ground. The block does not check creepage.");
    b.cite("LED series resistor from the nominal input; output saturated with twice the pull-up current at the least transfer ratio");
    Ok(())
}

// ---- RS-485 port

pub(super) fn rs485_port(b: &mut Builder, q: &Rs485Port) -> Result<(), BlockError> {
    let supply = positive("supply_v", q.supply_v)?;
    let part = find_part(b.p, q.transceiver.as_deref().unwrap_or("LTC2850_SOIC-8"))?;
    let id = part.id.clone();
    check_limit(b, &part, "supply_voltage_max", "V", supply, "supply")?;
    let u = b.add_main(part.clone(), "RS-485 transceiver", None);
    let vcc = b.port("vcc", Some(supply))?;
    let gnd = b.port("gnd", None)?;
    let (a_line, b_line) = (b.port("a", None)?, b.port("b", None)?);
    let direction = b.port("transmit", None)?;
    let receive = b.port("rxd", None)?;
    for pin in part.symbol.pins.clone() {
        let name = pin.name.as_str();
        let net = if is_ground(name) {
            gnd
        } else if named_any(name, &["VCC", "VDD"]) {
            vcc
        } else if named_any(name, &["RO", "R", "RXD"]) {
            receive
        } else if named_any(name, &["DI", "D", "TXD"]) {
            b.port("txd", None)?
        } else if named_any(name, &["DE", "NRE", "RE", "~RE", "/RE", "~{RE}"]) {
            direction
        } else if named_any(name, &["A"]) {
            a_line
        } else if named_any(name, &["B"]) {
            b_line
        } else if pin.electrical_type == PinType::NoConnect {
            continue;
        } else {
            let why = format!("the block does not know what its pin {name} is for");
            return Err(unsupported(&id, why));
        };
        b.join(net, u, &pin.number);
    }
    let c = b.capacitor("supply bypass", 100e-9, supply)?;
    b.chain(vcc, vec![c], &[], gnd);
    let r = b.resistor("receive while released", 10e3, supply * supply / 10e3)?;
    b.chain(direction, vec![r], &[], gnd);
    let r = b.resistor("receiver output pull-up", 10e3, supply * supply / 10e3)?;
    b.chain(vcc, vec![r], &[], receive);
    if q.terminate != Some(false) {
        // The driver can put at most its supply across the line.
        let r = b.resistor("line termination", LINE_OHM, supply * supply / LINE_OHM)?;
        b.chain(a_line, vec![r], &[], b_line);
        b.note(
            "Terminate only the two ends of the bus; pass terminate: false for a node in between.",
        );
    }
    if q.bias == Some(true) {
        let line = LINE_OHM / 2.0;
        let most = (supply / IDLE_V - 1.0) * line / 2.0;
        let ohm = Series::E24.at_most(most)?;
        let from = [
            ("Vcc", supply, "V"),
            ("idle voltage", IDLE_V, "V"),
            ("bus", line, "Ω"),
        ];
        let formula = "(Vcc / 0.2 - 1) * bus / 2, next lower E24 value";
        b.value("bias resistor", ohm, "Ω", formula, &from);
        let watts = (supply / (2.0 * ohm)).powi(2) * ohm;
        let r = b.resistor("bias of A", ohm, watts)?;
        b.chain(vcc, vec![r], &[], a_line);
        let r = b.resistor("bias of B", ohm, watts)?;
        b.chain(b_line, vec![r], &[], gnd);
        b.note("Bias the bus at one node only.");
    }
    b.warn("No surge or ESD clamp is drawn on A and B: the library has none for the -7 to 12 V range of the bus. Add one at the connector for a cable that leaves the enclosure.");
    b.note("transmit high drives the bus, low listens. Route A and B as a pair, and carry a ground with them in the cable.");
    b.cite(
        "TIA-485 bus: 120 Ω at both ends, 0.2 V across the idle bus with both terminations fitted",
    );
    Ok(())
}
