//! Names of part ratings (ADR-0103). Rules find a rating by its exact name, so one they do not
//! know protects nothing: a definition that uses one gets a warning with the right name.

/// (name, unit, meaning). Volts, amperes and ohms are plain SI: 3.3 mΩ is 0.0033.
pub const KNOWN: &[(&str, &str, &str)] = &[
    (
        "voltage",
        "V",
        "rated voltage of a capacitor, connector or switch",
    ),
    ("voltage_max", "V", "highest working voltage"),
    (
        "input_voltage_max",
        "V",
        "highest recommended input voltage",
    ),
    ("input_voltage_min", "V", "lowest input voltage"),
    (
        "input_voltage_abs_max",
        "V",
        "absolute maximum input voltage",
    ),
    ("supply_voltage_max", "V", "highest supply voltage"),
    ("supply_voltage_min", "V", "lowest supply voltage"),
    (
        "supply_voltage_abs_max",
        "V",
        "absolute maximum supply voltage",
    ),
    (
        "supply_voltage_recommended_max",
        "V",
        "highest recommended supply voltage",
    ),
    ("output_voltage", "V", "fixed output voltage of a regulator"),
    (
        "dropout_voltage",
        "V",
        "dropout of a linear regulator at full load",
    ),
    ("feedback_voltage", "V", "reference at the feedback pin"),
    ("vds_max", "V", "drain-source voltage of a MOSFET"),
    ("vgs_max", "V", "gate-source voltage of a MOSFET, magnitude"),
    ("vce_max", "V", "collector-emitter voltage"),
    ("gate_threshold_voltage_max", "V", "highest gate threshold"),
    ("reverse_voltage_max", "V", "reverse voltage of a diode"),
    (
        "forward_voltage",
        "V",
        "forward voltage of a diode at its rated current",
    ),
    ("zener_voltage", "V", "zener voltage"),
    ("reverse_standoff_voltage", "V", "working voltage of a TVS"),
    (
        "clamping_voltage_max",
        "V",
        "clamping voltage of a TVS at its peak pulse",
    ),
    ("isolation_voltage", "V", "isolation test voltage"),
    ("coil_voltage", "V", "nominal coil voltage of a relay"),
    ("current", "A", "rated current of a passive or connector"),
    (
        "supply_current_max",
        "A",
        "highest current all supply pins of an IC draw together",
    ),
    ("current_max", "A", "highest current"),
    ("contact_current_max", "A", "current of one contact"),
    ("continuous_current", "A", "continuous current of a switch"),
    (
        "rated_current",
        "A",
        "current of an inductor for its rated temperature rise",
    ),
    (
        "saturation_current",
        "A",
        "current at which an inductor loses its stated share of inductance",
    ),
    ("drain_current_max", "A", "continuous drain current"),
    ("collector_current_max", "A", "continuous collector current"),
    (
        "forward_current_max",
        "A",
        "average forward current of a diode",
    ),
    (
        "output_current_max",
        "A",
        "highest output current of a regulator",
    ),
    ("current_limit_min", "A", "lowest value of a current limit"),
    ("current_limit_max", "A", "highest value of a current limit"),
    (
        "high_side_current_limit_max",
        "A",
        "highest peak current limit of a converter",
    ),
    ("quiescent_current", "A", "own consumption"),
    (
        "hold_current",
        "A",
        "current a resettable fuse carries without tripping",
    ),
    (
        "trip_current",
        "A",
        "current at which a resettable fuse trips",
    ),
    (
        "rds_on_max",
        "Ω",
        "on-resistance at the stated gate voltage",
    ),
    ("dcr", "Ω", "winding resistance of an inductor"),
    (
        "output_esr_min",
        "Ω",
        "smallest output capacitor ESR of a regulator",
    ),
    (
        "output_esr_max",
        "Ω",
        "largest output capacitor ESR of a regulator",
    ),
    (
        "impedance_100mhz",
        "Ω",
        "impedance of a ferrite bead at 100 MHz",
    ),
    ("resistance", "Ω", "resistance"),
    ("coil_resistance", "Ω", "coil resistance of a relay"),
    ("power", "W", "power a resistor may dissipate"),
    ("power_max", "W", "highest dissipation"),
    ("peak_pulse_power", "W", "pulse power of a TVS"),
    ("gate_charge", "C", "total gate charge of a MOSFET"),
    ("load_capacitance", "F", "load capacitance of a crystal"),
    ("input_capacitance_min", "F", "smallest input capacitor"),
    ("output_capacitance_min", "F", "smallest output capacitor"),
    (
        "junction_capacitance",
        "F",
        "capacitance of a diode or ESD part",
    ),
    ("theta_ja", "°C/W", "junction-to-ambient thermal resistance"),
    ("theta_jc", "°C/W", "junction-to-case thermal resistance"),
    (
        "heatsink_thermal_resistance",
        "°C/W",
        "thermal resistance of the heatsink fitted to the part",
    ),
    (
        "hardware_keepout_diameter",
        "mm",
        "room of the screw head and washer on a mounting hole",
    ),
    ("tj_max", "°C", "highest junction temperature"),
    ("temperature_max", "°C", "highest ambient temperature"),
    (
        "switching_frequency",
        "Hz",
        "switching frequency of a converter",
    ),
    ("tolerance", "%", "tolerance of the value"),
];

/// Other spellings people use, with the name the rules read.
const ALIASES: &[(&str, &str)] = &[
    ("isat", "saturation_current"),
    ("isat_a", "saturation_current"),
    ("irms", "rated_current"),
    ("irms_a", "rated_current"),
    ("rms_current", "rated_current"),
    ("dcr_ohm", "dcr"),
    ("dc_resistance", "dcr"),
    ("rds_on", "rds_on_max"),
    ("rdson", "rds_on_max"),
    ("vds", "vds_max"),
    ("vgs", "vgs_max"),
    ("id", "drain_current_max"),
    ("id_max", "drain_current_max"),
    ("qg", "gate_charge"),
    ("vin_max", "input_voltage_max"),
    ("vin_min", "input_voltage_min"),
    ("vout", "output_voltage"),
    ("iout_max", "output_current_max"),
    ("vf", "forward_voltage"),
    ("vr", "reverse_voltage_max"),
    ("vrrm", "reverse_voltage_max"),
    ("rated_voltage", "voltage"),
    ("voltage_rating", "voltage"),
    ("current_rating", "current"),
    ("power_rating", "power"),
    ("cl", "load_capacitance"),
    ("r_theta_ja", "theta_ja"),
];

fn same_unit(have: &str, want: &str) -> bool {
    let plain = |u: &str| match u.trim() {
        "ohm" | "Ohm" | "ohms" | "\u{2126}" => "Ω".to_string(),
        "K/W" | "C/W" | "degC/W" => "°C/W".to_string(),
        "C" | "degC" | "coulomb" => "C".to_string(),
        u => u.to_string(),
    };
    let (have, want) = (plain(have), plain(want));
    have == want || (have == "C" && want == "°C")
}

/// What is wrong with a rating's name or unit, if anything.
pub fn problem(name: &str, unit: &str) -> Option<String> {
    if let Some((_, want, _)) = KNOWN.iter().find(|k| k.0 == name) {
        return (!same_unit(unit, want))
            .then(|| format!("rating {name} is read in {want}, not {unit:?}"));
    }
    let lower = name.trim().to_lowercase().replace([' ', '-'], "_");
    let alias = ALIASES.iter().find(|a| a.0 == lower).map(|a| a.1);
    let exact = KNOWN.iter().find(|k| k.0 == lower).map(|k| k.0);
    let near: Vec<&str> = match alias.or(exact) {
        Some(n) => vec![n],
        None => KNOWN
            .iter()
            .map(|k| k.0)
            .filter(|k| {
                let mut words = lower.split('_').filter(|w| w.len() > 2);
                words.any(|w| k.split('_').any(|x| x == w))
            })
            .collect(),
    };
    let names = if near.is_empty() {
        KNOWN.iter().map(|k| k.0).collect()
    } else {
        near
    };
    Some(format!(
        "no rule reads a rating named {name:?}, so it protects nothing; use one of: {}",
        names.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_names_and_units_get_the_right_one() {
        assert_eq!(problem("vds_max", "V"), None);
        assert_eq!(problem("impedance_100mhz", "ohm"), None);
        assert!(problem("vds_max", "mV").unwrap().contains("read in V"));
        let said = problem("isat_a", "A").unwrap();
        assert!(said.ends_with("one of: saturation_current"), "{said}");
        assert!(problem("max drain current", "A")
            .unwrap()
            .contains("drain_current_max"));
        assert!(problem("xyzzy", "A").unwrap().contains("rds_on_max"));
    }

    #[test]
    fn every_built_in_rating_has_a_known_name() {
        for d in crate::builtin::components() {
            for r in &d.ratings {
                assert_eq!(problem(&r.name, &r.unit), None, "{}", d.id);
            }
        }
        let known = |n: &str| KNOWN.iter().any(|k| k.0 == n);
        assert!(ALIASES.iter().all(|a| known(a.1) && !known(a.0)));
    }
}
