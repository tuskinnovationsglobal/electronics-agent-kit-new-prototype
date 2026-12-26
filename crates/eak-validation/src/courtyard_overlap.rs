//! DRC-007: courtyards that overlap, and parts inside a hollow one (a shield can) that are too tall
//! or whose fit is not known. The geometry is `eak_engineering::courtyards` (ADR-0121).

use crate::report::{finding, Bound, Finding, Severity::*};
use eak_core::geom::to_mm;
use eak_core::{Id, Project};
use eak_engineering::courtyards::{
    courtyards, filled_frame_hint, filled_frames, meetings, Clash, Meeting, Standing,
};
use std::collections::BTreeSet;

pub(crate) const PARAMETERS: &str = "true courtyard shapes (arcs flattened, chord error ≤ 10 µm), else the rectangle of the half extents; a part inside a hollow one must be lower than its clear height, and an unknown height, or one only read from a name or description, leaves the rule UNKNOWN";

/// A conflict and its finding.
pub(crate) struct Conflict {
    pub meeting: Meeting,
    /// The part of the two that is probably a frame drawn filled.
    pub frame: Option<Id>,
    pub finding: Finding,
}

/// Findings of `check`, and why it could not judge every pair.
pub(crate) fn check(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let (found, unknown) = conflicts(p, &courtyards(p));
    f.extend(found.into_iter().map(|c| c.finding));
    unknown_text(&unknown)
}

/// The conflicts among `parts`, and in words the pairs that cannot be judged.
pub(crate) fn conflicts(p: &Project, parts: &[Standing]) -> (Vec<Conflict>, Vec<String>) {
    let found = meetings(parts);
    if found.is_empty() {
        return (vec![], vec![]);
    }
    let frames = filled_frames(parts);
    let mut out = vec![];
    let mut unknown = vec![];
    for m in found {
        if !m.is_error() {
            unknown.push(m.describe(p, "courtyards"));
            continue;
        }
        let name = |id| p.pcb.footprints[id].refdes.clone();
        let (a, b) = (name(&m.a), name(&m.b));
        let frame = [&m.a, &m.b]
            .into_iter()
            .find_map(|id| Some((id, *frames.get(id)?)));
        let fix = match (&m.clash, frame) {
            (Clash::TooTall { .. }, _) => too_tall_fix(p, &m),
            (_, Some((id, inside))) => filled_frame_hint(p, id, inside),
            _ => format!(
                "Move or rotate {a} or {b} until their courtyards no longer overlap, or place one of them on the other side of the board."
            ),
        };
        let mut one = finding(
            "DRC-007",
            Error,
            m.describe(p, "courtyards"),
            vec![m.a.clone(), m.b.clone()],
            Some(m.region.center()),
        );
        if let Clash::TooTall {
            height,
            clear_height,
            ..
        } = m.clash
        {
            one = one
                .measured(to_mm(height), "mm")
                .required(Bound::Max, to_mm(clear_height), "mm");
        }
        let frame = frame.map(|(id, _)| id.clone());
        out.push(Conflict {
            finding: one.fix(fix),
            frame,
            meeting: m,
        });
    }
    (out, unknown)
}

pub(crate) fn too_tall_fix(p: &Project, m: &Meeting) -> String {
    let Clash::TooTall { outer, inner, .. } = &m.clash else {
        return String::new();
    };
    let name = |id| p.pcb.footprints[id].refdes.as_str();
    format!(
        "Move {} out of {}, or choose a lower part or a higher shield.",
        name(inner),
        name(outer)
    )
}

/// The first few unknown fits in one sentence.
pub(crate) fn unknown_text(all: &[String]) -> Option<String> {
    const SHOWN: usize = 3;
    let unique: BTreeSet<&String> = all.iter().collect();
    let mut text = unique
        .iter()
        .take(SHOWN)
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    if unique.len() > SHOWN {
        text.push_str(&format!("; and {} more", unique.len() - SHOWN));
    }
    (!unique.is_empty()).then_some(text)
}
