//! DRC-041: copper that tracks of other nets keep out of (`eak_engineering::protected`, ADR-0100).

use crate::report::{finding, rule, Finding, RuleInfo, Severity::*};
use eak_core::Project;
use eak_engineering::board::BoardGeometry;
use eak_engineering::protected::{cuts, under_parts};

const RULE: &str = "DRC-041";

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Protected copper",
        "no track or via of another net splits a pour of a net with a declared current of 1 A or more, or any pour but ground over at most a quarter of the board, into more pieces of 2 mm² or more; no track of another net runs between the pads of a two-pad series part of a declared pair or a net with a target impedance",
        "EAK default (engineering judgement, not a standard value)",
    )
}

pub(crate) fn check(p: &Project, geo: &BoardGeometry, f: &mut Vec<Finding>) {
    for c in cuts(p, &geo.copper) {
        let (net, layer, by) = (&c.net, c.layer.name(), c.by.join(", "));
        let mut objects = vec![c.zone.clone()];
        objects.extend(c.tracks);
        f.push(
            finding(
                RULE,
                Error,
                format!(
                    "the {net} pour on {layer} is cut into {} pieces by tracks or vias of {by}: its current cannot cross",
                    c.pieces
                ),
                objects,
                Some(c.at),
            )
            .key(&c.zone)
            .fix(format!(
                "Take the tracks and vias of {by} out of the {net} pour: clear those nets and run AutoRoute again, which routes them around it or on another layer."
            )),
        );
    }
    for (track, net, gap) in under_parts(p, geo) {
        f.push(
            finding(
                RULE,
                Warning,
                format!(
                    "{net} runs through {}",
                    gap.label.trim_end_matches(" [DRC-041]")
                ),
                vec![track, gap.object.clone()],
                Some(gap.shape.bbox().center()),
            )
            .key(&format!("{net}:{}", gap.object))
            .fix(format!("Route {net} around the part or on another layer.")),
        );
    }
}
