//! DRC-043: rows of vias that perforate a plane. The clearance holes of neighbouring vias of other
//! nets leave a web of plane copper between them. Where a row of webs is narrow, return current
//! goes around the row as it would around a slot; where the webs are gone, the plane is cut.

use crate::fast::Focus;
use crate::holes::object_class;
use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::geom::{point_in_polygon, polygon_area2, to_mm};
use eak_core::{LayerKind, ObjectClass, Point, Project, Rect};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{distance, CopperItem, ItemKind, Shape, ZoneFill};
use eak_engineering::placement_intel::is_ground;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RULE: &str = "DRC-043";

const MIN_WEB_MM: f64 = 0.3;
const MAX_RUN_MM: f64 = 5.0;
/// A via of the plane's own net needs a way out of the field through webs at least this wide.
const LAST_WEB_MM: f64 = 0.2;
/// Smaller pieces between the holes are slivers, not a part of the plane.
const MIN_PIECE_MM2: f64 = 10.0;

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Planes perforated by rows of vias",
        format!(
            "webs between the clearance holes of vias and plated pads of other nets ≥ {MIN_WEB_MM} mm, or a run of narrower ones ≤ {MAX_RUN_MM} mm long; on plane layers and on ground pours over at least half the board. An error where the run parts the plane into pieces of {MIN_PIECE_MM2} mm² or more, or leaves a via of the plane's own net without a web of {LAST_WEB_MM} mm"
        ),
        "EAK default (common layout practice; unverified)",
    )
}

pub(crate) fn limitation() -> String {
    format!("{RULE} looks at the clearance holes of vias and plated pads. Slots that tracks, board cut-outs or bare holes make in a plane are not measured, nor is the inductance a slot adds")
}

fn is_plane(p: &Project, geo: &BoardGeometry, fill: &ZoneFill) -> bool {
    if p.pcb.board.stackup.kind_of(fill.layer) == Some(LayerKind::Plane) {
        return true;
    }
    let area = |ring: &[Point]| polygon_area2(ring).abs();
    let zone = p.pcb.zones.get(&fill.zone_id);
    is_ground(&fill.net) && zone.is_some_and(|z| area(&z.outline) * 2 >= area(&geo.outline))
}

/// Groups of `holes` whose neighbours leave less than the minimum web, as indices.
fn runs(holes: &[&CopperItem], clearance: f64, outline: &[Point]) -> Vec<Vec<usize>> {
    let boxes: Vec<Rect> = holes.iter().map(|i| i.shape.bbox()).collect();
    let reach = 2.0 * clearance + MIN_WEB_MM * 1e6;
    let mut order: Vec<usize> = (0..holes.len()).collect();
    order.sort_by_key(|i| boxes[*i].min.x);
    let mut group: Vec<usize> = (0..holes.len()).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for (n, &i) in order.iter().enumerate() {
        eak_core::budget::checkpoint();
        for &j in &order[n + 1..] {
            if boxes[j].min.x as f64 > boxes[i].max.x as f64 + reach {
                break;
            }
            let (a, b) = (boxes[i].center(), boxes[j].center());
            let middle = Point::new((a.x + b.x) / 2, (a.y + b.y) / 2);
            // 1 nm for rounding.
            let narrow = distance(&holes[i].shape, &holes[j].shape) < reach - 1.0;
            if narrow && point_in_polygon(middle, outline) {
                let (x, y) = (root(&mut group, i), root(&mut group, j));
                group[x] = y;
            }
        }
    }
    let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..holes.len() {
        out.entry(root(&mut group, i)).or_default().push(i);
    }
    out.into_values().filter(|g| g.len() > 1).collect()
}

/// Everything that decides about a run of `holes`: what stands outside neither joins the run nor is
/// a way out of it.
fn around(holes: &[&CopperItem], clearance: f64) -> Option<Rect> {
    let edge = clearance.ceil() as i64 + 1_000_000;
    let reach = (2.0 * clearance + MIN_WEB_MM * 1e6).ceil() as i64;
    let boxes = holes.iter().map(|i| i.shape.bbox());
    let all = boxes.reduce(|a, b| a.union(&b))?;
    Some(all.inflate(edge.max(reach)))
}

/// Vias of the plane's own net between the `holes` of a run that no web of [`LAST_WEB_MM`] joins
/// to the plane around the run.
fn cut_off<'a>(
    holes: &[&CopperItem],
    own: &[&'a CopperItem],
    clearance: f64,
    outline: &[Point],
) -> Vec<&'a CopperItem> {
    const STEP: i64 = 50_000;
    let Some(area) = around(holes, clearance) else {
        return vec![];
    };
    let inside: Vec<&CopperItem> = own
        .iter()
        .copied()
        .filter(|i| area.contains(i.shape.bbox().center()))
        .collect();
    if inside.is_empty() {
        return inside;
    }
    let (cols, rows) = (area.width() / STEP + 1, area.height() / STEP + 1);
    let at = |c: i64, r: i64| Point::new(area.min.x + c * STEP, area.min.y + r * STEP);
    let index = |c: i64, r: i64| (r * cols + c) as usize;
    // Grid points covered by `shape` grown by `by`.
    let cover = |shape: &Shape, by: f64| {
        let grown = Shape {
            core: shape.core.clone(),
            radius: shape.radius + by,
        };
        let b = grown.bbox();
        let span = |lo: i64, hi: i64, from: i64, n: i64| {
            let first = ((lo - from) / STEP).clamp(0, n - 1);
            first..=((hi - from) / STEP + 1).clamp(0, n - 1)
        };
        let mut out = vec![];
        for r in span(b.min.y, b.max.y, area.min.y, rows) {
            for c in span(b.min.x, b.max.x, area.min.x, cols) {
                if grown.contains(at(c, r)) {
                    out.push((c, r));
                }
            }
        }
        out
    };
    let mut open = vec![true; (cols * rows) as usize];
    // Half a grid step of slack, so that a web of exactly the minimum passes.
    let half = LAST_WEB_MM * 1e6 / 2.0 - STEP as f64 / 2.0;
    for hole in holes {
        for (c, r) in cover(&hole.shape, clearance + half) {
            open[index(c, r)] = false;
        }
    }
    let border = |c: i64, r: i64| c == 0 || r == 0 || c == cols - 1 || r == rows - 1;
    let beside = |c: i64, r: i64| {
        let next = [(c - 1, r), (c + 1, r), (c, r - 1), (c, r + 1)];
        let on = |(x, y): &(i64, i64)| (0..cols).contains(x) && (0..rows).contains(y);
        next.into_iter().filter(on)
    };
    // The plane that hangs together with the edge of the area, once for all vias.
    let mut plane = vec![false; open.len()];
    let edges = (0..cols).flat_map(|c| [(c, 0), (c, rows - 1)]);
    let edges = edges.chain((0..rows).flat_map(|r| [(0, r), (cols - 1, r)]));
    let mut queue: Vec<(i64, i64)> = edges.collect();
    while let Some((c, r)) = queue.pop() {
        let k = index(c, r);
        if plane[k] || !open[k] || !point_in_polygon(at(c, r), outline) {
            continue;
        }
        plane[k] = true;
        queue.extend(beside(c, r));
    }
    let out = |via: &CopperItem| {
        let own = cover(&via.shape, 0.0);
        own.into_iter()
            .any(|(c, r)| border(c, r) || beside(c, r).any(|(x, y)| plane[index(x, y)]))
    };
    inside.into_iter().filter(|via| !out(via)).collect()
}

/// Pieces of the plane that border the clearance hole of `it`.
fn pieces(fill: &ZoneFill, it: &CopperItem, clearance: f64, out: &mut BTreeSet<u32>) {
    let mut around = it.shape.clone();
    // The fill keeps 0.71 cells more than the clearance; the next cells are plane.
    around.radius += clearance + 2.8 * fill.pitch as f64;
    out.extend(fill.islands_touching(&around));
}

/// With a focus: the runs near what an edit touched, on the planes it changed. Whether a run exists
/// depends on nothing else.
pub(crate) fn check(p: &Project, geo: &BoardGeometry, focus: &Focus, f: &mut Vec<Finding>) {
    for fill in geo.fills.iter().filter(|z| is_plane(p, geo, z)) {
        let Some(zone) = p.pcb.zones.get(&fill.zone_id) else {
            continue;
        };
        let clearance = zone.clearance.max(0) as f64;
        let holes: Vec<&CopperItem> = geo
            .copper
            .iter()
            .filter(|i| i.layer == fill.layer && i.net != fill.net)
            .filter(|i| {
                i.kind == ItemKind::Via
                    || (i.kind == ItemKind::Pad && object_class(p, i) == ObjectClass::ThPad)
            })
            .collect();
        let own =
            |i: &&CopperItem| i.kind == ItemKind::Via && i.layer == fill.layer && i.net == fill.net;
        let own: Vec<&CopperItem> = geo.copper.iter().filter(own).collect();
        let mut area: BTreeMap<u32, usize> = BTreeMap::new();
        for run in runs(&holes, clearance, &zone.outline) {
            let ring: Vec<&CopperItem> = run.iter().map(|i| holes[*i]).collect();
            if !around(&ring, clearance).is_some_and(|area| focus.meets(&area)) {
                continue;
            }
            eak_core::budget::checkpoint();
            let centre = |i: usize| holes[i].shape.bbox().center();
            let radius = |i: usize| {
                let b = holes[i].shape.bbox();
                b.width().min(b.height()) as f64 / 2.0 + clearance
            };
            // The two holes farthest apart, and the length of the opening they span.
            let mut ends = (0.0, run[0], run[0]);
            for (n, &i) in run.iter().enumerate() {
                for &j in &run[n + 1..] {
                    let long = centre(i).dist(centre(j)) + radius(i) + radius(j);
                    if long > ends.0 {
                        ends = (long, i, j);
                    }
                }
            }
            let long = ends.0 / 1e6;
            if long <= MAX_RUN_MM {
                continue;
            }
            // How many narrow webs the run has, and the narrowest.
            let (mut webs, mut web) = (0, f64::INFINITY);
            for (n, &i) in run.iter().enumerate() {
                for &j in &run[n + 1..] {
                    let gap = distance(&holes[i].shape, &holes[j].shape) - 2.0 * clearance;
                    webs += usize::from(gap < MIN_WEB_MM * 1e6 - 1.0);
                    web = web.min(gap);
                }
            }
            let web = web.max(0.0) / 1e6;
            let mut sides = BTreeSet::new();
            run.iter()
                .for_each(|i| pieces(fill, holes[*i], clearance, &mut sides));
            if area.is_empty() {
                for k in fill.cells.iter().filter(|k| **k != 0) {
                    *area.entry(*k).or_default() += 1;
                }
            }
            let cell = to_mm(fill.pitch).powi(2);
            sides.retain(|k| area.get(k).copied().unwrap_or(0) as f64 * cell >= MIN_PIECE_MM2);
            // Another pour of the net on the layer can bridge the cut.
            let bridged = geo
                .fills
                .iter()
                .any(|z| z.layer == fill.layer && z.net == fill.net && z.zone_id != fill.zone_id);
            let cut = sides.len() > 1 && !bridged;
            let nets: BTreeSet<&str> = run.iter().map(|i| holes[*i].net.as_str()).collect();
            let nets: Vec<&str> = nets.into_iter().filter(|n| !n.is_empty()).collect();
            let named = match nets.len() {
                0..=3 => nets.join(", "),
                n => format!("{} and {} more nets", nets[..3].join(", "), n - 3),
            };
            let (a, b) = (centre(ends.1), centre(ends.2));
            let place = |q: Point| format!("({:.2}, {:.2})", to_mm(q.x), to_mm(q.y));
            let lost = cut_off(&ring, &own, clearance, &zone.outline);
            if !lost.is_empty() {
                let ids: Vec<String> = lost.iter().map(|v| v.object_id.clone()).collect();
                let shown = ids.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
                let message = format!(
                    "{} via(s) of {} have no web of {LAST_WEB_MM} mm left to the plane {} on {}: {shown}",
                    ids.len(),
                    fill.net,
                    fill.zone_id,
                    fill.layer.name()
                );
                let at = lost[0].shape.bbox().center();
                f.push(
                    finding(RULE, Error, message, ids, Some(at))
                        .key(&format!("cut off|{}", fill.zone_id))
                        .fix("Move the vias around them (MoveVia), so that a web of plane copper reaches each of these vias."),
                );
            }
            let effect = match cut {
                true => format!("cuts the plane into {} separate pieces", sides.len()),
                false => {
                    "leaves the plane in one piece, but return current has to go around it".into()
                }
            };
            let mut objects = vec![fill.zone_id.clone()];
            objects.extend(run.iter().map(|i| holes[*i].object_id.clone()));
            objects.dedup();
            let pitch = 2.0 * (radius(run[0]) / 1e6) + MIN_WEB_MM;
            f.push(
                finding(
                    RULE,
                    if cut { Error } else { Warning },
                    format!(
                        "a row or field of {} vias or pads ({named}) from {} to {} mm perforates the {} plane {} on {} over {long:.1} mm with {webs} webs narrower than {MIN_WEB_MM} mm, down to {web:.2} mm, and {effect}",
                        run.len(),
                        place(a),
                        place(b),
                        fill.net,
                        fill.zone_id,
                        fill.layer.name()
                    ),
                    objects,
                    Some(Point::new((a.x + b.x) / 2, (a.y + b.y) / 2)),
                )
                .measured((web * 1e3).round() / 1e3, "mm")
                .required(Bound::Min, MIN_WEB_MM, "mm")
                .fix(format!(
                    "Set the vias at least {pitch:.2} mm apart, or leave a gap of 1 mm of plane copper in the row every few vias (MoveVia, DeleteVia); for vias of one net in a pour, fewer and larger ones do the same work."
                )),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::CopperLayer;
    use eak_engineering::copper::Core;

    fn via(x: f64) -> CopperItem {
        let at = Point::mm(x, 5.0);
        CopperItem {
            kind: ItemKind::Via,
            object_id: format!("v{x}"),
            sub: String::new(),
            layer: CopperLayer::Inner(1),
            net: "24V".into(),
            shape: Shape {
                core: Core::Segment(at, at),
                radius: 300_000.0,
            },
        }
    }

    /// Audit p07: 0.14 mm webs under a 1.0 mm grid are usual. A via of the plane between them is
    /// lost only when no wider web leads out.
    #[test]
    fn a_plane_via_in_a_field_needs_one_wide_web() {
        let ring = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
        let ring = ring.map(|(x, y)| Point::mm(x, y));
        let at = |x: f64, y: f64| {
            let mut v = via(x);
            let at = Point::mm(x, y);
            v.shape = Shape {
                core: Core::Segment(at, at),
                radius: 280_000.0,
            };
            v
        };
        let mut field = vec![];
        for x in 5..12 {
            for y in 5..12 {
                if (x, y) != (8, 8) {
                    field.push(at(f64::from(x), f64::from(y)));
                }
            }
        }
        let own = at(8.0, 8.0);
        let lost = |field: &[CopperItem]| {
            let holes: Vec<&CopperItem> = field.iter().collect();
            cut_off(&holes, &[&own], 150_000.0, &ring).len()
        };
        assert_eq!(lost(&field), 1);
        // One column depopulated beside it: the way out.
        field.retain(|v| v.shape.bbox().center().x != 9_000_000);
        assert_eq!(lost(&field), 0);
    }

    #[test]
    fn webs_join_a_run_only_below_the_minimum() {
        let ring = [(0.0, 0.0), (40.0, 0.0), (40.0, 10.0), (0.0, 10.0)];
        let ring = ring.map(|(x, y)| Point::mm(x, y));
        // 0.6 mm vias with 0.2 mm clearance: a pitch of 1.3 mm leaves 0.3 mm.
        let row = |pitch: f64| {
            (0..5)
                .map(|i| via(5.0 + pitch * f64::from(i)))
                .collect::<Vec<_>>()
        };
        let count = |pitch: f64| {
            let row = row(pitch);
            runs(&row.iter().collect::<Vec<_>>(), 200_000.0, &ring).len()
        };
        assert_eq!((count(1.24), count(1.3)), (1, 0));
    }
}
