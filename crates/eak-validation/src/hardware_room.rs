//! DRC-041: copper of other nets under the screw head or washer of a mounting hole or a bolted
//! lug. Solder mask is not insulation: tightening the screw cuts through it and joins the two.
//! The diameter comes from `eak_engineering::hardware`, which the pours and the autorouter use too.

use crate::report::{finding, rule, Finding, RuleInfo, Severity::Error};
use eak_core::geom::to_mm;
use eak_core::{CopperLayer, Id, Project};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{distance, Core, Shape};
use eak_engineering::hardware::{self, KEEPOUT_RATING};
use std::collections::BTreeMap;

pub(crate) const RULE: &str = "DRC-041";

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Room for screw heads and washers",
        format!(
            "no copper of another net on the outer layers within the hardware diameter of a mounting hole or bolted lug: the part's rating {KEEPOUT_RATING}, else M2 4.5 mm, M2.5 5.5 mm, M3 7 mm, M4 9 mm, M5 11 mm by the screw it names or the size of its hole"
        ),
        "EAK default (a pan head with a plain washer; not taken from a standard)",
    )
}

pub(crate) fn limitation() -> String {
    format!("{RULE} assumes a pan head or nut with a plain washer on both sides of the board. Hexagon spacers, spring washers and cable lugs that turn can need more: state {KEEPOUT_RATING}. The autorouter keeps out of the area of a hole without a net only")
}

/// Findings, and the holes whose hardware size is not known.
pub(crate) fn check(p: &Project, geo: &BoardGeometry, f: &mut Vec<Finding>) -> Option<String> {
    let mut unknown = vec![];
    for h in hardware::on_board(p) {
        let Some(d) = h.keepout else {
            unknown.push(h.refdes);
            continue;
        };
        let foreign = |net: &str| h.net.is_empty() || net != h.net;
        let centre = Shape {
            core: Core::Segment(h.center, h.center),
            radius: 0.0,
        };
        let radius = d as f64 / 2.0;
        // By net: the nearest copper (distance from the centre, name, object) and all objects.
        let mut inside: BTreeMap<&str, (f64, String, Vec<Id>)> = BTreeMap::new();
        let mut add = |net, at: f64, name: String, id: &Id| {
            let e = inside.entry(net).or_insert((at, name.clone(), vec![]));
            if at < e.0 {
                (e.0, e.1) = (at, name);
            }
            if !e.2.contains(id) {
                e.2.push(id.clone());
            }
        };
        let outer = |l: CopperLayer| matches!(l, CopperLayer::Top | CopperLayer::Bottom);
        for it in geo
            .copper
            .iter()
            .filter(|i| outer(i.layer) && foreign(&i.net))
        {
            let at = distance(&centre, &it.shape).max(0.0);
            if it.object_id == h.footprint_id || at >= radius - 2.0 {
                continue;
            }
            let name = match p.pcb.footprints.get(&it.object_id) {
                Some(fp) => format!("pad {}.{}", fp.refdes, it.sub),
                None => it.label(),
            };
            add(
                it.net.as_str(),
                at,
                format!("{name} on {}", it.layer.name()),
                &it.object_id,
            );
        }
        for fill in geo
            .fills
            .iter()
            .filter(|z| outer(z.layer) && foreign(&z.net))
        {
            // The pour keeps out by itself: a cell clearly inside means that it did not.
            let area = Shape {
                core: Core::Segment(h.center, h.center),
                radius: (radius - fill.pitch as f64).max(0.0),
            };
            let cells = fill.cells_under(&area).into_iter();
            let near = cells.map(|i| {
                fill.cell_center(i % fill.cols, i / fill.cols)
                    .dist(h.center)
            });
            let near = near.fold(f64::INFINITY, f64::min);
            if near.is_finite() {
                let name = format!("zone {} on {}", fill.zone_id, fill.layer.name());
                add(fill.net.as_str(), near, name, &fill.zone_id);
            }
        }
        for (net, (at, name, ids)) in inside {
            let shown = if net.is_empty() { "no net" } else { net };
            let own = match h.net.as_str() {
                "" => "which has no net".to_string(),
                own => format!("which is {own}"),
            };
            let more = match ids.len() {
                1 => String::new(),
                n => format!(" and {} more objects", n - 1),
            };
            let mut objects = vec![h.footprint_id.clone()];
            objects.extend(ids);
            f.push(
                finding(
                    RULE,
                    Error,
                    format!(
                        "{name} ({shown}){more} lies under the screw head or washer of {}, {own}: {:.2} mm from the hole centre, {:.2} mm is needed ({})",
                        h.refdes,
                        at / 1e6,
                        to_mm(d) / 2.0,
                        h.basis
                    ),
                    objects,
                    Some(h.center),
                )
                .key(&format!("{}|{net}", h.refdes))
                .mm_min(at / 1e6, to_mm(d) / 2.0)
                .fix(format!(
                    "Move this copper at least {:.2} mm from the centre of {} (MoveTrack, MoveVia, MoveFootprint, EditZone), or move the hole. If the hardware is smaller, state {KEEPOUT_RATING} in mm as a rating of the part (UpsertComponentDefinition).",
                    to_mm(d) / 2.0,
                    h.refdes
                )),
            );
        }
    }
    (!unknown.is_empty()).then(|| {
        format!(
            "no hardware diameter for {}: state {KEEPOUT_RATING} as a rating of the part",
            unknown.join(", ")
        )
    })
}
