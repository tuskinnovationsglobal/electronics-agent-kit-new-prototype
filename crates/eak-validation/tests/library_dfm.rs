//! Every built-in footprint can be made by the default fabrication profiles: a design must not fail
//! DFM because of a part it took from the library.

use eak_core::geom::to_mm;
use eak_core::{builtin, PadKind};
use eak_validation::dfm::{eak_multilayer, fabricator_standard};

#[test]
fn every_built_in_footprint_passes_the_default_profiles() {
    let mut bad = vec![];
    for fab in [fabricator_standard(), eak_multilayer()] {
        for def in builtin::components() {
            let pads = &def.footprint.pads;
            for p in pads.iter().filter(|p| p.kind == PadKind::Tht) {
                let mut fail = |what: &str, have: f64, limit: f64| {
                    let (id, pad) = (&def.id, &p.number);
                    bad.push(format!(
                        "{}: {id} pad {pad}: {what} {have:.3}, limit {limit:.3}",
                        fab.id
                    ));
                };
                let drill = to_mm(p.drill.expect("a drilled pad"));
                let least = match (p.slot.is_some(), p.plated) {
                    (true, true) => fab.min_plated_slot_width_mm.unwrap_or(fab.min_drill_mm),
                    (true, false) => fab.min_npth_slot_width_mm.unwrap_or(fab.min_drill_mm),
                    _ => fab.min_drill_mm,
                };
                if drill + 1e-9 < least {
                    fail("drill", drill, least);
                }
                if drill > fab.max_drill_mm {
                    fail("drill", drill, fab.max_drill_mm);
                }
                if let Some(ring) = p.annular_ring().map(to_mm) {
                    if ring + 1e-9 < fab.min_pth_annular_ring_mm {
                        fail("annular ring", ring, fab.min_pth_annular_ring_mm);
                    }
                }
            }
            for (i, a) in pads.iter().enumerate() {
                for b in pads[i + 1..]
                    .iter()
                    .filter(|b| a.has_copper() && b.has_copper())
                {
                    let apart = |d: i64, x: i64, y: i64| to_mm(d.abs() - (x + y) / 2).max(0.0);
                    let dx = apart(a.position.x - b.position.x, a.size_x, b.size_x);
                    let dy = apart(a.position.y - b.position.y, a.size_y, b.size_y);
                    let gap = dx.hypot(dy);
                    if gap + 1e-9 < fab.min_clearance_mm {
                        let (id, a, b) = (&def.id, &a.number, &b.number);
                        bad.push(format!(
                            "{}: {id} pads {a} and {b} are {gap:.3} mm apart",
                            fab.id
                        ));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
