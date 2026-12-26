//! DRC-048: two pads of one part exactly on each other. Pads of one pin may be built from several
//! shapes, but two equal ones in one place are a drawing fault: most often an edge connector whose
//! far-side pads lost their side and lie on the near ones.

use crate::report::{finding, rule, Finding, RuleInfo, Severity::*};
use eak_core::geom::to_mm;
use eak_core::Project;

pub(crate) const RULE: &str = "DRC-048";

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Pads on top of each other",
        "no two copper pads of one part with the same place, size and kind on the same side, whatever their nets",
        "EAK (ADR-0121)",
    )
}

pub(crate) fn check(p: &Project, f: &mut Vec<Finding>) {
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for (a, b) in def.footprint.stacked_pads() {
            f.push(
                finding(
                    RULE,
                    Error,
                    format!(
                        "pads {} and {} of {} lie exactly on each other ({:.3} x {:.3} mm, same side)",
                        a.number,
                        b.number,
                        fp.refdes,
                        to_mm(a.size_x),
                        to_mm(a.size_y)
                    ),
                    vec![fp.id.clone()],
                    Some(p.pad_position(fp, a)),
                )
                .key(&format!("{}|{}", a.number, b.number))
                .fix(format!(
                    "Correct library part {}: give the pad of the far side \"side\": \"back\" (an edge connector), or remove the duplicate. import_kicad_part reads the side of each pad from the file.",
                    fp.component_id
                )),
            );
        }
    }
}
