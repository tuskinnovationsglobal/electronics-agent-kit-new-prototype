//! DRC-039: reference planes and return paths of controlled nets
//! (`eak_engineering::reference`, ADR-0088).

use crate::report::{finding, rule, Finding, RuleInfo, Severity};
use eak_core::geom::to_mm;
use eak_core::Project;
use eak_engineering::board::BoardGeometry;
use eak_engineering::reference::{
    analyse, controlled_nets, return_distance, ANTIPAD_RUN_NM,
};
use eak_engineering::route_rules::FAN_OUT_NM;

const RULE: &str = "DRC-039";

pub(crate) fn rule_info(p: &Project) -> RuleInfo {
    rule(
        RULE,
        "Reference plane and return path",
        format!(
            "members of declared pairs and nets of classes with a target impedance run over unbroken filled copper of one net on the layer above or below (from {} mm away from their pads; antipads up to {} mm in a row are no gap); at a layer change a via of the plane net is within {} mm, or a capacitor between the two plane nets within twice that",
            FAN_OUT_NM / 1e6,
            ANTIPAD_RUN_NM / 1e6,
            to_mm(return_distance(p))
        ),
        "EAK default (engineering judgement, not a standard value)",
    )
}

/// Findings, and why the rule could not be evaluated.
pub(crate) fn check(p: &Project, geo: &BoardGeometry, f: &mut Vec<Finding>) -> Option<String> {
    let seen = analyse(p, geo);
    let grade = |bad: bool| match bad {
        true => Severity::Error,
        false => Severity::Warning,
    };
    for b in seen.breaks {
        let layer = b.layer.name();
        f.push(
            finding(
                RULE,
                grade(b.duty.target),
                format!(
                    "{} on {layer} loses its reference plane at ({:.2}, {:.2}) mm: {}",
                    b.net,
                    to_mm(b.at.x),
                    to_mm(b.at.y),
                    b.what
                ),
                vec![b.track.clone()],
                Some(b.at),
            )
            .key(&format!("{}:{layer}", b.net))
            .fix(format!(
                "Give {} one solid plane next to {layer} along its whole way: pour the plane without a split there, or route {} beside the split.",
                b.net, b.net
            )),
        );
    }
    for g in seen.gaps {
        let [(la, a), (lb, b)] = &g.planes;
        let near = to_mm(return_distance(p));
        let fix = match g.join() {
            Some(net) => format!(
                "Place a {net} via within {near:.1} mm of via {} (StitchZones does, where there is room).",
                g.via
            ),
            None => format!(
                "Keep {} on layers that refer to one plane net, or place a capacitor between {a} and {b} within {:.1} mm of via {}.",
                g.net,
                2.0 * near,
                g.via
            ),
        };
        f.push(
            finding(
                RULE,
                grade(g.duty.target),
                format!(
                    "{}: via {} moves the return current from {a} on {} to {b} on {}, and nothing joins them nearby",
                    g.net,
                    g.via,
                    la.name(),
                    lb.name()
                ),
                vec![g.via.clone()],
                Some(g.at),
            )
            .key(&format!("{}:{}", la.name(), lb.name()))
            .fix(fix),
        );
    }
    let bare: Vec<String> = controlled_nets(p)
        .into_keys()
        .filter(|net| !p.pcb.tracks.values().any(|t| &t.net == net))
        .collect();
    (!bare.is_empty()).then(|| format!("no tracks yet: {}", bare.join(", ")))
}
