//! Property-based invariants over randomized `Command` sequences (600+ steps across seeds).
//!
//! Verifies:
//! - Monotonic `revision` increments on accepted commands, unchanged on rejected commands.
//! - Lossless `eak_core::to_json` / `from_json` round-trip and `migrate()` idempotency at checkpoints.
//! - Zero panics on invalid inputs (stale revisions, missing symbol IDs, invalid outlines/stackups).

use eak_core::{from_json, migrate::migrate, to_json, Point, Project, Rotation, Stackup, FR4_ER};
use eak_runtime::command::Command;
use eak_runtime::engine::{Actor, CommandRequest, Engine};

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn mm_coord(&mut self) -> f64 {
        let steps = (self.next_u64() % 80) as f64;
        5.0 + steps * 1.25
    }
}

fn run_fuzz_seed(seed: u64, steps: usize) {
    let mut rng = Rng(seed);
    let mut engine = Engine::in_memory(Project::new(&format!("prop-seed-{seed}")));
    let actor = Actor::human();
    let mut placed_symbols: Vec<eak_core::Id> = Vec::new();

    for step in 0..steps {
        let rev_before = engine.project().revision;
        let json_before = to_json(engine.project());

        let action = rng.range(10);
        let resp = match action {
            0..=1 => {
                // PlaceSymbol (resistor/capacitor from built-in library)
                let comp = if rng.range(2) == 0 {
                    "resistor"
                } else {
                    "capacitor"
                };
                let rot = match rng.range(4) {
                    0 => Rotation::R0,
                    1 => Rotation::R90,
                    2 => Rotation::R180,
                    _ => Rotation::R270,
                };
                engine.execute(CommandRequest {
                    expected_revision: rev_before,
                    actor: actor.clone(),
                    command: Command::PlaceSymbol {
                        sheet_id: None,
                        component_id: comp.into(),
                        position: Point::mm(rng.mm_coord(), rng.mm_coord()),
                        rotation: rot,
                        refdes: None,
                        value: Some("10k".into()),
                        mirror: false,
                        no_connects: vec![],
                    },
                    approval: None,
                })
            }
            2 => {
                // MoveSymbol (valid or deliberately missing id)
                let id = if !placed_symbols.is_empty() && rng.range(4) != 0 {
                    placed_symbols[rng.range(placed_symbols.len())].clone()
                } else {
                    "sym_missing_999".into()
                };
                engine.execute(CommandRequest {
                    expected_revision: rev_before,
                    actor: actor.clone(),
                    command: Command::MoveSymbol {
                        symbol_id: id,
                        position: Point::mm(rng.mm_coord(), rng.mm_coord()),
                    },
                    approval: None,
                })
            }
            3 => {
                // RotateSymbol (valid or missing)
                let id = if !placed_symbols.is_empty() && rng.range(4) != 0 {
                    placed_symbols[rng.range(placed_symbols.len())].clone()
                } else {
                    "sym_missing_999".into()
                };
                let rot = match rng.range(4) {
                    0 => Rotation::R0,
                    1 => Rotation::R90,
                    2 => Rotation::R180,
                    _ => Rotation::R270,
                };
                engine.execute(CommandRequest {
                    expected_revision: rev_before,
                    actor: actor.clone(),
                    command: Command::RotateSymbol {
                        symbol_id: id,
                        rotation: rot,
                    },
                    approval: None,
                })
            }
            4 => {
                // AddWire (valid or zero-length)
                let ax = rng.mm_coord();
                let ay = rng.mm_coord();
                let (bx, by) = if rng.range(5) == 0 {
                    (ax, ay)
                } else {
                    (ax + 5.0, ay + 2.5)
                };
                engine.execute(CommandRequest {
                    expected_revision: rev_before,
                    actor: actor.clone(),
                    command: Command::AddWire {
                        sheet_id: None,
                        a: Point::mm(ax, ay),
                        b: Point::mm(bx, by),
                    },
                    approval: None,
                })
            }
            5 => {
                // SetBoardOutline (valid rectangle or deliberately invalid degenerate polygon)
                let points = if rng.range(4) == 0 {
                    vec![Point::mm(0.0, 0.0), Point::mm(10.0, 0.0)]
                } else {
                    let w = 20.0 + (rng.range(40) as f64);
                    let h = 20.0 + (rng.range(40) as f64);
                    vec![
                        Point::mm(0.0, 0.0),
                        Point::mm(w, 0.0),
                        Point::mm(w, h),
                        Point::mm(0.0, h),
                    ]
                };
                engine.execute(CommandRequest {
                    expected_revision: rev_before,
                    actor: actor.clone(),
                    command: Command::SetBoardOutline { points },
                    approval: None,
                })
            }
            6 => {
                // SetStackup (valid 2-layer FR4 or invalid zero thickness)
                let stackup = if rng.range(5) == 0 {
                    Stackup::two_layer(0, 1.0, "FR-4", FR4_ER)
                } else {
                    Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER)
                };
                engine.execute(CommandRequest {
                    expected_revision: rev_before,
                    actor: actor.clone(),
                    command: Command::SetStackup { stackup },
                    approval: None,
                })
            }
            7 => engine.undo(rev_before, &actor),
            8 => engine.redo(rev_before, &actor),
            _ => {
                // Deliberately stale expected_revision
                engine.execute(CommandRequest {
                    expected_revision: rev_before + 99,
                    actor: actor.clone(),
                    command: Command::AddWire {
                        sheet_id: None,
                        a: Point::mm(1.0, 1.0),
                        b: Point::mm(6.0, 1.0),
                    },
                    approval: None,
                })
            }
        };

        let rev_after = engine.project().revision;
        if resp.accepted {
            assert_eq!(
                rev_after,
                rev_before + 1,
                "accepted step {step} must increment revision monotonically"
            );
            if matches!(action, 0..=1) && !resp.created.is_empty() {
                placed_symbols.push(resp.created[0].clone());
            }
        } else {
            assert_eq!(
                rev_after, rev_before,
                "rejected step {step} must not change revision"
            );
            assert_eq!(
                to_json(engine.project()),
                json_before,
                "rejected step {step} must not mutate project state"
            );
        }

        if step.is_multiple_of(25) || step + 1 == steps {
            let serialized = to_json(engine.project());
            let round_tripped = from_json(&serialized).expect("checkpoint project must reload");
            assert_eq!(
                &round_tripped,
                engine.project(),
                "lossless round-trip failed at step {step}"
            );
            let raw: serde_json::Value = serde_json::from_str(&serialized).unwrap();
            let mig1 = migrate(raw).expect("migrate succeeds");
            let mig2 = migrate(mig1.clone()).expect("migrate is idempotent");
            assert_eq!(mig1, mig2, "migrate must be idempotent at step {step}");
        }
    }
}

#[test]
fn property_invariants_across_randomized_command_sequences() {
    run_fuzz_seed(0xE4_1101, 220);
    run_fuzz_seed(0xE4_2202, 220);
    run_fuzz_seed(0xE4_3303, 220);
}
