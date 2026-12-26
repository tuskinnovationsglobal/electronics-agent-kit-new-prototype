//! Part-rating facts shared by validation (ERC-022..024) and the harness: the rating names EAK
//! libraries use and the derating fractions with their sources. Moved here from
//! `eak-intelligence::mental` so the verification engine does not depend on the agent crate.

use serde::Serialize;

/// A derating fact: use at most `max_fraction` of the rating.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Derating {
    /// Reference-designator prefix the fact applies to (`*` = any part).
    pub refdes_prefix: &'static str,
    /// `voltage` or `current`.
    pub quantity: &'static str,
    pub max_fraction: f64,
    pub source: &'static str,
}

/// Derating facts. Most specific first; `derating` picks the first match.
pub const DERATING: &[Derating] = &[
    Derating {
        refdes_prefix: "C",
        quantity: "voltage",
        max_fraction: 0.5,
        source: "DESK component-selection skill: 50 % voltage derating for ceramic capacitors (DC-bias loss); assumes MLCC",
    },
    Derating {
        refdes_prefix: "L",
        quantity: "current",
        max_fraction: 0.75,
        source: "DESK component-selection skill: 25 % current derating for power inductors",
    },
    Derating {
        refdes_prefix: "Q",
        quantity: "current",
        max_fraction: 0.75,
        source: "DESK component-selection skill: 25 % current derating for MOSFETs",
    },
    Derating {
        refdes_prefix: "D",
        quantity: "current",
        max_fraction: 0.75,
        source: "DESK component-selection skill: 25 % current derating for diodes",
    },
    Derating {
        refdes_prefix: "*",
        quantity: "voltage",
        max_fraction: 0.8,
        source: "DESK ipc.py default derating 0.8",
    },
];

/// The derating fact for a part and quantity, if any.
pub fn derating(refdes: &str, quantity: &str) -> Option<&'static Derating> {
    let prefix: String = refdes
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    DERATING
        .iter()
        .find(|d| d.quantity == quantity && (d.refdes_prefix == "*" || d.refdes_prefix == prefix))
}

/// Rating names EAK libraries use for a voltage limit that is derated ([`derating`]). A supply
/// limit is not one of them: see [`SUPPLY_VOLTAGE_RATINGS`].
pub const VOLTAGE_RATINGS: &[&str] = &[
    "voltage",
    "voltage_max",
    "vds_max",
    "vce_max",
    "reverse_voltage_max",
];

/// Rating names for the highest voltage a converter or regulator accepts at its input, compared
/// with the rail on that pin and never derated.
pub const INPUT_VOLTAGE_RATINGS: &[&str] = &["input_voltage_max", "input_voltage_abs_max"];

/// Rating names for the highest supply voltage a part accepts. A hard limit compared directly
/// with the rail, never derated: 80 % of a 3.6 V limit would refuse the 3.3 V rail the part is
/// made for.
pub const SUPPLY_VOLTAGE_RATINGS: &[&str] = &["supply_voltage_max", "supply_voltage_abs_max"];

/// Rating names for the recommended-operating supply maximum: a rail above it, but within the
/// hard limit, is a warning.
pub const RECOMMENDED_SUPPLY_RATINGS: &[&str] = &["supply_voltage_recommended_max"];

/// Rating names EAK libraries use for a current limit of a series (rail-current) part.
pub const CURRENT_RATINGS: &[&str] = &[
    "saturation_current",
    "current",
    "current_max",
    "drain_current_max",
    "collector_current_max",
    "forward_current_max",
];

/// Names that describe a part and limit nothing a check could compare.
const DESCRIPTIVE: &[&str] = &[
    "clamping_voltage_max",
    "dropout_voltage",
    "load_capacitance",
    "reverse_standoff_voltage",
    "supply_voltage_min",
    "zener_voltage",
];

/// Whether some check reads a rating of this name, or it describes the part only. Rating names are
/// free text: a limit under any other name would be ignored without a word.
pub fn is_known(name: &str) -> bool {
    let lists = [
        VOLTAGE_RATINGS,
        INPUT_VOLTAGE_RATINGS,
        SUPPLY_VOLTAGE_RATINGS,
        RECOMMENDED_SUPPLY_RATINGS,
        CURRENT_RATINGS,
        POWER_RATINGS,
        THETA_JA_RATINGS,
        TJ_MAX_RATINGS,
        QUIESCENT_CURRENT_RATINGS,
        DESCRIPTIVE,
    ];
    lists.iter().any(|l| l.contains(&name))
}

/// Rating names EAK libraries use for a power (dissipation) limit.
pub const POWER_RATINGS: &[&str] = &["power", "power_max"];

/// Rating names for the junction-to-ambient thermal resistance (unit `°C/W`).
pub const THETA_JA_RATINGS: &[&str] = &["theta_ja"];

/// Rating names for the maximum junction temperature (unit `°C`).
pub const TJ_MAX_RATINGS: &[&str] = &["tj_max"];

/// Rating names for a regulator's quiescent (ground) current (unit `A`).
pub const QUIESCENT_CURRENT_RATINGS: &[&str] = &["quiescent_current"];

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: the supply limit was in the derated list, so 3.3 V on a 3.6 V part failed.
    #[test]
    fn a_supply_limit_is_never_derated() {
        for name in SUPPLY_VOLTAGE_RATINGS
            .iter()
            .chain(RECOMMENDED_SUPPLY_RATINGS)
        {
            assert!(!VOLTAGE_RATINGS.contains(name), "{name}");
        }
        assert!(derating("U1", "supply voltage").is_none());
        assert_eq!(derating("U1", "voltage").unwrap().max_fraction, 0.8);
    }
}
