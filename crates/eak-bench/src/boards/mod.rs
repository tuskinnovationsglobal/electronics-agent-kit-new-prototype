//! The benchmark boards: one registry, two sets.
//!
//! Small boards are checked-in command scripts (`fixtures/<set>/*.json`); large and regular ones
//! are generated (`tuning.rs`, `held_out.rs`). Both are the same command format.

mod held_out;
mod tuning;
mod wiring;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Which set a board belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Set {
    /// Placement and routing changes may be developed against it.
    Tuning,
    /// Only its scores may be read: it shows whether a change generalises.
    HeldOut,
}

impl Set {
    pub fn label(self) -> &'static str {
        match self {
            Set::Tuning => "tuning",
            Set::HeldOut => "held-out",
        }
    }
}

/// Nets that should end up equally long: declared with `SetLengthGroup` at the end of the script.
#[derive(Debug, Clone)]
pub struct MatchGroup {
    pub name: &'static str,
    pub nets: &'static [&'static str],
    pub max_spread_mm: f64,
}

enum Source {
    Json(&'static str),
    Generated(fn() -> Vec<Value>),
}

pub struct Board {
    pub name: &'static str,
    pub set: Set,
    /// Difficulty, 1 (easy) to 5.
    pub level: u8,
    pub summary: &'static str,
    /// Wall-clock budget of one case (build, place, route and score).
    pub budget_s: u64,
    pub groups: &'static [MatchGroup],
    source: Source,
}

impl Board {
    /// The board's command script, placement and length groups included, without `AutoPlace` or `AutoRoute`.
    pub fn script(&self) -> Vec<Value> {
        let mut script: Vec<Value> = match self.source {
            Source::Json(text) => {
                serde_json::from_str(text).expect("fixture is a JSON array of commands")
            }
            Source::Generated(f) => f(),
        };
        script.extend(self.groups.iter().map(|g| {
            serde_json::json!({"type": "SetLengthGroup", "rule": {
                "name": g.name,
                "nets": g.nets,
                "tolerance": (g.max_spread_mm * 1e6) as i64
            }})
        }));
        script
    }
}

const SDRAM_GROUP: &[MatchGroup] = &[MatchGroup {
    name: "DATA",
    nets: &["D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7", "CLK"],
    max_spread_mm: 1.0,
}];

const PHY_GROUP: &[MatchGroup] = &[MatchGroup {
    name: "GMII",
    nets: &["G0", "G1", "G2", "G3", "GCK", "GEN"],
    max_spread_mm: 1.0,
}];

/// Every board, easiest first within its set.
pub fn all() -> Vec<Board> {
    vec![
        Board {
            name: "usbc_sensor_2l",
            set: Set::Tuning,
            level: 2,
            summary: "MCU, USB-C (0.5 mm pitch), LDO, sensors",
            budget_s: 180,
            groups: &[],
            source: Source::Json(include_str!("../../fixtures/tuning/usbc_sensor_2l.json")),
        },
        Board {
            name: "mixed_tht_2l",
            set: Set::Tuning,
            level: 1,
            summary: "DIP-28 controller, relay drivers, terminals; THT and SMD",
            budget_s: 180,
            groups: &[],
            source: Source::Json(include_str!("../../fixtures/tuning/mixed_tht_2l.json")),
        },
        Board {
            name: "keepout_cutout_2l",
            set: Set::Tuning,
            level: 2,
            summary: "Antenna keep-out, slot, mounting holes",
            budget_s: 180,
            groups: &[],
            source: Source::Json(include_str!("../../fixtures/tuning/keepout_cutout_2l.json")),
        },
        Board {
            name: "bus_2l",
            set: Set::Tuning,
            level: 2,
            summary: "Permuted 32-bit bus between 2x20 headers",
            budget_s: 180,
            groups: &[],
            source: Source::Generated(tuning::bus_2l),
        },
        Board {
            name: "qfp_planes_4l",
            set: Set::Tuning,
            level: 3,
            summary: "LQFP-64 and QFN-32 (0.5 mm), GND and 3V3 planes",
            budget_s: 240,
            groups: &[],
            source: Source::Generated(tuning::qfp_planes_4l),
        },
        Board {
            name: "usb_mem_pairs_4l",
            set: Set::Tuning,
            level: 4,
            summary: "USB and LVDS pairs, nine-net matched group",
            budget_s: 300,
            groups: SDRAM_GROUP,
            source: Source::Generated(tuning::usb_mem_pairs_4l),
        },
        Board {
            name: "bga256_6l",
            set: Set::Tuning,
            level: 4,
            summary: "0.8 mm BGA-256 fan-out",
            budget_s: 480,
            groups: &[],
            source: Source::Generated(tuning::bga256_6l),
        },
        Board {
            name: "dual_bga_16l",
            set: Set::Tuning,
            level: 5,
            summary: "1.0 mm and 0.8 mm BGAs, six planes, blind/buried spans, pairs",
            budget_s: 1500,
            groups: &[],
            source: Source::Generated(tuning::dual_bga_16l),
        },
        Board {
            name: "usbc_charger_2l",
            set: Set::HeldOut,
            level: 2,
            summary: "USB-C charger, QFN-16 and QFN-20",
            budget_s: 180,
            groups: &[],
            source: Source::Json(include_str!("../../fixtures/held_out/usbc_charger_2l.json")),
        },
        Board {
            name: "bus_slots_4l",
            set: Set::HeldOut,
            level: 3,
            summary: "Permuted 48-signal bus past slots and keep-outs",
            budget_s: 300,
            groups: &[],
            source: Source::Generated(held_out::bus_slots_4l),
        },
        Board {
            name: "qfn_pairs_4l",
            set: Set::HeldOut,
            level: 4,
            summary: "QFN-48, USB and serial pairs, six-net matched group",
            budget_s: 300,
            groups: PHY_GROUP,
            source: Source::Generated(held_out::qfn_pairs_4l),
        },
        Board {
            name: "bga196_8l",
            set: Set::HeldOut,
            level: 5,
            summary: "0.8 mm BGA-196 four-ring escape, LQFP-64",
            budget_s: 480,
            groups: &[],
            source: Source::Generated(held_out::bga196_8l),
        },
    ]
}

/// Board by name.
pub fn get(name: &str) -> Option<Board> {
    all().into_iter().find(|b| b.name == name)
}
