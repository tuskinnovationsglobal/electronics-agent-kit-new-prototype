//! Placement findings that are cheap to compute: courtyard overlaps (DRC-007) and pads whose nets
//! differ from the schematic (DRC-010). DRC reports them, and the routing gate asks for them alone
//! (ADR-0122): it has to answer at once, and a full DRC fills every zone first.

use crate::report::{finding, Finding, Severity::Error};
use eak_core::{FootprintInstance, Id, Project, Rect};
use eak_engineering::netlist::Netlist;
use std::collections::BTreeMap;

/// From this many enclosed parts on, a courtyard is taken for a filled frame.
pub const FRAME_PARTS: usize = 3;

/// Two parts on the same side whose courtyards overlap.
#[derive(Debug, Clone)]
pub struct Overlap {
    pub parts: [Id; 2],
    /// The box both courtyards claim.
    pub area: Rect,
    /// Set when one part stands wholly inside the courtyard of the other and clear of its pads.
    pub enclosed: Option<Enclosed>,
    pub finding: Finding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enclosed {
    pub outer: Id,
    pub inner: Id,
    /// Parts that stand inside `outer` in this way.
    pub parts: usize,
}

/// The courtyard of a placed part, as a box.
pub fn courtyard(p: &Project, fp: &FootprintInstance) -> Option<Rect> {
    let def = &p.library.get(&fp.component_id)?.footprint;
    let (w, h) = fp
        .rotation
        .apply_size(def.courtyard_half_w * 2, def.courtyard_half_h * 2);
    Some(Rect::centered(fp.position, w, h))
}

fn common(a: &Rect, b: &Rect) -> Rect {
    let mut r = *a;
    r.min.x = a.min.x.max(b.min.x);
    r.min.y = a.min.y.max(b.min.y);
    r.max.x = a.max.x.min(b.max.x);
    r.max.y = a.max.y.min(b.max.y);
    r
}

/// Whether `inner` lies in the courtyard of `fp` and touches none of its pads.
fn encloses(p: &Project, fp: &FootprintInstance, outer: &Rect, inner: &Rect) -> bool {
    if outer == inner || !(outer.contains(inner.min) && outer.contains(inner.max)) {
        return false;
    }
    let Some(def) = p.library.get(&fp.component_id) else {
        return false;
    };
    !def.footprint.pads.iter().any(|pad| {
        let (w, h) = fp.rotation.apply_size(pad.size_x, pad.size_y);
        Rect::centered(p.pad_position(fp, pad), w, h).intersects(inner)
    })
}

/// Every pair of parts on one side whose courtyards overlap.
pub fn overlaps(p: &Project) -> Vec<Overlap> {
    let placed: Vec<(&FootprintInstance, Rect)> = p
        .pcb
        .footprints
        .values()
        .filter_map(|f| Some((f, courtyard(p, f)?)))
        .collect();
    let mut pairs = vec![];
    let mut inside: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, (a, ra)) in placed.iter().enumerate() {
        for (b, rb) in &placed[i + 1..] {
            if a.side != b.side || !ra.intersects(rb) {
                continue;
            }
            let outer = if encloses(p, a, ra, rb) {
                Some((*a, *b))
            } else if encloses(p, b, rb, ra) {
                Some((*b, *a))
            } else {
                None
            };
            if let Some((outer, _)) = outer {
                *inside.entry(outer.id.as_str()).or_default() += 1;
            }
            pairs.push((*a, *b, *ra, common(ra, rb), outer));
        }
    }
    pairs
        .into_iter()
        .map(|(a, b, ra, area, outer)| {
            let enclosed = outer.map(|(o, i)| Enclosed {
                outer: o.id.clone(),
                inner: i.id.clone(),
                parts: inside[o.id.as_str()],
            });
            let fix = match (outer, &enclosed) {
                (Some((o, i)), Some(e)) => enclosed_advice(o, i, e.parts),
                _ => format!(
                    "Move or rotate {} or {} until their courtyards no longer overlap, or place one of them on the other side of the board.",
                    a.refdes, b.refdes
                ),
            };
            let finding = finding(
                "DRC-007",
                Error,
                format!("courtyards of {} and {} overlap", a.refdes, b.refdes),
                vec![a.id.clone(), b.id.clone()],
                Some(ra.center()),
            )
            .fix(fix);
            Overlap {
                parts: [a.id.clone(), b.id.clone()],
                area,
                enclosed,
                finding,
            }
        })
        .collect()
}

fn enclosed_advice(outer: &FootprintInstance, inner: &FootprintInstance, parts: usize) -> String {
    let (o, part) = (&outer.refdes, &outer.component_id);
    if parts >= FRAME_PARTS {
        format!("{o} encloses {parts} parts and none of them touches its pads, so the likely cause is the library courtyard of {part}: a frame, shield or socket drawn as a filled rectangle. Correct that courtyard (import the part again, or edit its footprint); do not move the parts out of {o}.")
    } else {
        format!("{} stands inside the courtyard of {o} and clear of its pads. If {o} is a frame, shield or socket, correct the library courtyard of {part}; if {o} has a solid body there, one of the two has to move.", inner.refdes)
    }
}

/// Parts whose pad nets differ from the schematic netlist `nl` (DRC-010).
pub fn stale_pad_nets(p: &Project, nl: &Netlist) -> Vec<Finding> {
    let mut out = vec![];
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        for (pin, pads) in &def.pin_map {
            if let Some(net) = nl.pin_net.get(&(fp.symbol_id.clone(), pin.clone())) {
                let single = nl
                    .nets
                    .get(net)
                    .is_none_or(|n| n.pins.len() + n.label_ids.len() <= 1);
                if !single {
                    for pad in pads {
                        expected.insert(pad.clone(), net.clone());
                    }
                }
            }
        }
        if expected != fp.pad_nets {
            out.push(
                finding(
                    "DRC-010",
                    Error,
                    format!(
                        "{} pad nets differ from the schematic netlist (run schematic → PCB sync)",
                        fp.refdes
                    ),
                    vec![fp.id.clone(), fp.symbol_id.clone()],
                    Some(fp.position),
                )
                .fix(format!(
                    "Run schematic → PCB sync to update the pad nets of {} from the schematic, then re-check the copper connected to its pads.",
                    fp.refdes
                )),
            );
        }
    }
    out
}
