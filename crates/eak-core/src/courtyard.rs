//! Real courtyard shapes, hollow bodies and footprint keep-outs (schema v16, ADR-0121).
//!
//! A footprint always has a rectangular courtyard about its origin (`courtyard_half_w`,
//! `courtyard_half_h`). When the real one is not that rectangle (a ring around a shield can, a
//! circle, an L), [`FootprintDef::courtyard`] holds it and the rectangle is only its envelope.
//! Arcs and circles are stored exactly and flattened to within [`crate::pcb_objects::ARC_FLATTEN_ERR_NM`] for
//! geometry.

use crate::geom::{polygon_area2, polygon_self_intersects, Nm, Point, Rect, Rotation};
use crate::ir::Side;
use crate::library::{FootprintDef, PadDef, PadKind, PadSide};
use crate::pcb_objects::{flatten_outline, validate_outline_arcs, OutlineArc, RegionObject};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Overlaps of real shapes narrower than twice this are rounding, not overlaps (nm).
const SLIVER: f64 = 50.0;
/// Most corners (arcs flattened) in all loops of one courtyard or cavity.
pub const MAX_COURTYARD_POINTS: usize = 4000;
/// Share of the courtyard a body is taken to fill, in percent.
pub const BODY_SHARE: Nm = 85;
/// Pads whose centres and sizes agree within this lie on each other (nm).
const SAME_PLACE: Nm = 1_000;

/// One closed loop: corners in order, the last joined to the first. An arc edge starts at the
/// corner `edge`; a circle is two corners and two half turns. Reading also accepts
/// `{"circle": {"center": .., "radius": ..}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LoopInput")]
pub struct CourtyardLoop {
    pub points: Vec<Point>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arcs: Vec<OutlineArc>,
}

#[derive(Deserialize)]
struct LoopInput {
    #[serde(default)]
    points: Vec<Point>,
    #[serde(default)]
    arcs: Vec<OutlineArc>,
    #[serde(default)]
    circle: Option<CircleInput>,
}

#[derive(Deserialize)]
struct CircleInput {
    center: Point,
    radius: Nm,
}

impl TryFrom<LoopInput> for CourtyardLoop {
    type Error = String;

    fn try_from(l: LoopInput) -> Result<CourtyardLoop, String> {
        match l.circle {
            None => Ok(CourtyardLoop {
                points: l.points,
                arcs: l.arcs,
            }),
            Some(_) if !l.points.is_empty() || !l.arcs.is_empty() => {
                Err("give a loop as points or as a circle, not both".into())
            }
            Some(c) if c.radius <= 0 => Err("a circle needs a positive radius".into()),
            Some(c) => Ok(CourtyardLoop::circle(c.center, c.radius)),
        }
    }
}

impl CourtyardLoop {
    pub fn polygon(points: Vec<Point>) -> CourtyardLoop {
        CourtyardLoop {
            points,
            arcs: vec![],
        }
    }

    pub fn rect(r: Rect) -> CourtyardLoop {
        CourtyardLoop::polygon(corners(&r))
    }

    pub fn circle(center: Point, radius: Nm) -> CourtyardLoop {
        let arc = |edge| OutlineArc {
            edge,
            sweep_deg: 180.0,
        };
        CourtyardLoop {
            points: vec![
                Point::new(center.x - radius, center.y),
                Point::new(center.x + radius, center.y),
            ],
            arcs: vec![arc(0), arc(1)],
        }
    }

    /// Centre and radius when the loop is a circle as [`CourtyardLoop::circle`] makes it.
    pub fn as_circle(&self) -> Option<(Point, Nm)> {
        let [a, b] = self.points[..] else {
            return None;
        };
        let half = |k: usize| {
            self.arcs
                .iter()
                .any(|x| x.edge == k && x.sweep_deg == 180.0)
        };
        let whole = self.arcs.len() == 2 && half(0) && half(1) && a.y == b.y && a.x < b.x;
        whole.then(|| (Point::new((a.x + b.x) / 2, a.y), (b.x - a.x) / 2))
    }

    /// The loop as a polygon.
    pub fn flat(&self) -> Vec<Point> {
        flatten_outline(&self.points, &self.arcs)
    }

    /// The loop shifted by `-by`.
    pub fn minus(mut self, by: Point) -> CourtyardLoop {
        for p in &mut self.points {
            *p = p.minus(by);
        }
        self
    }

    fn problems(&self, what: &str) -> Vec<String> {
        let mut out = validate_outline_arcs(&self.points, &self.arcs);
        if out.is_empty() {
            let flat = self.flat();
            if flat.len() < 3 || polygon_area2(&flat) == 0 || polygon_self_intersects(&flat) {
                out.push("it must be a closed loop that does not cross itself".into());
            }
        }
        out.into_iter().map(|m| format!("{what}: {m}")).collect()
    }
}

/// One piece of a courtyard: the inside of `outline` without the `holes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CourtyardRegion {
    pub outline: CourtyardLoop,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<CourtyardLoop>,
}

/// Room under a body: a shield can is a wall around it and a lid over it. Other parts may stand
/// inside when they are lower than `clear_height`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BodyCavity {
    /// Where the room is, in the footprint's frame; empty: the holes of the courtyard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outlines: Vec<CourtyardLoop>,
    /// Free height between the board and the lid. `None`: not known, so nothing inside passes.
    #[serde(default)]
    pub clear_height: Option<Nm>,
    /// Nothing covers the room (a bare frame): parts of any height may stand in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_top: bool,
}

/// Copper layers of a footprint keep-out, seen from the part: they follow it to the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepoutLayer {
    /// The side the part stands on.
    Front,
    /// The other outer side.
    Back,
    /// Every inner layer.
    Inner,
}

/// An area the footprint keeps free, in its own frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootprintKeepout {
    pub outline: Vec<Point>,
    /// Empty: every copper layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<KeepoutLayer>,
    pub forbid: BTreeSet<RegionObject>,
}

/// What stands over the room in a hollow body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Headroom {
    /// Nothing.
    Open,
    /// A lid, this far above the board.
    Below(Nm),
    /// Nobody said.
    Unknown,
}

/// The room in a hollow part.
#[derive(Debug, Clone, PartialEq)]
pub struct Cavity {
    pub area: Area,
    pub headroom: Headroom,
}

/// Flat regions with holes, for overlap tests. A courtyard that is a plain rectangle stays one, so
/// the common case is as fast and as exact as it was.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Area {
    regions: Vec<Piece>,
    bbox: Option<Rect>,
    /// The area is exactly its bounding box.
    boxed: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Piece {
    outline: Vec<Point>,
    holes: Vec<Vec<Point>>,
}

fn corners(r: &Rect) -> Vec<Point> {
    vec![
        r.min,
        Point::new(r.max.x, r.min.y),
        r.max,
        Point::new(r.min.x, r.max.y),
    ]
}

fn edges_of(ring: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
}

/// Even-odd test. Which side a point on an edge falls is open.
fn in_ring(x: f64, y: f64, ring: &[Point]) -> bool {
    let mut inside = false;
    for (a, b) in edges_of(ring) {
        let (ax, ay, bx, by) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64);
        if (ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay) {
            inside = !inside;
        }
    }
    inside
}

/// Whether the segment runs through the inside of `r`, not only along or up to its border.
fn passes_through(a: Point, b: Point, r: &Rect) -> bool {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (from, d, lo, hi) in [
        (a.x, b.x - a.x, r.min.x, r.max.x),
        (a.y, b.y - a.y, r.min.y, r.max.y),
    ] {
        if d == 0 {
            if from <= lo || from >= hi {
                return false;
            }
            continue;
        }
        let (p, q) = ((lo - from) as f64 / d as f64, (hi - from) as f64 / d as f64);
        t0 = t0.max(p.min(q));
        t1 = t1.min(p.max(q));
    }
    t1 - t0 > 1e-9
}

/// Where the edge `a`-`b` meets the edge `c`-`d`, as fractions of `a`-`b`.
fn crossings(a: Point, b: Point, c: Point, d: Point, out: &mut Vec<f64>) {
    let v = |p: Point, q: Point| ((q.x - p.x) as f64, (q.y - p.y) as f64);
    let cross = |p: (f64, f64), q: (f64, f64)| p.0 * q.1 - p.1 * q.0;
    let (ab, cd, ac) = (v(a, b), v(c, d), v(a, c));
    let (la, lc) = (ab.0.hypot(ab.1), cd.0.hypot(cd.1));
    if la == 0.0 || lc == 0.0 {
        return;
    }
    let den = cross(ab, cd);
    if den.abs() > 1e-9 * la * lc {
        let (t, u) = (cross(ac, cd) / den, cross(ac, ab) / den);
        if (-1e-9..=1.0 + 1e-9).contains(&u) {
            out.push(t);
        }
    } else if cross(ab, ac).abs() / la < 1.0 {
        // On one line: the ends of the other edge divide this one.
        for q in [c, d] {
            let aq = v(a, q);
            out.push((aq.0 * ab.0 + aq.1 * ab.1) / (la * la));
        }
    }
}

impl Area {
    fn new(regions: Vec<Piece>) -> Area {
        let all: Vec<Point> = regions.iter().flat_map(|r| r.outline.clone()).collect();
        Area {
            bbox: Rect::from_points(&all),
            regions,
            boxed: false,
        }
    }

    pub fn from_rect(r: Rect) -> Area {
        let mut area = Area::new(vec![Piece {
            outline: corners(&r),
            holes: vec![],
        }]);
        area.boxed = true;
        area
    }

    pub fn from_regions(regions: &[CourtyardRegion]) -> Area {
        let piece = |r: &CourtyardRegion| Piece {
            outline: r.outline.flat(),
            holes: r.holes.iter().map(CourtyardLoop::flat).collect(),
        };
        Area::new(regions.iter().map(piece).collect())
    }

    /// The inside of every loop.
    pub fn from_loops<'a>(loops: impl IntoIterator<Item = &'a CourtyardLoop>) -> Area {
        let piece = |l: &CourtyardLoop| Piece {
            outline: l.flat(),
            holes: vec![],
        };
        Area::new(loops.into_iter().map(piece).collect())
    }

    /// This area without `other`, whose own holes do not count.
    pub fn without(mut self, other: &Area) -> Area {
        for r in &mut self.regions {
            r.holes
                .extend(other.regions.iter().map(|o| o.outline.clone()));
        }
        self.boxed &= other.regions.is_empty();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    pub fn bbox(&self) -> Option<Rect> {
        self.bbox
    }

    /// The bounding box, when the area is exactly that.
    pub fn as_rect(&self) -> Option<Rect> {
        self.bbox.filter(|_| self.boxed)
    }

    /// Every closed line that bounds the area.
    pub fn rings(&self) -> impl Iterator<Item = &Vec<Point>> {
        self.regions
            .iter()
            .flat_map(|r| std::iter::once(&r.outline).chain(&r.holes))
    }

    fn map(&self, f: impl Fn(Point) -> Point) -> Area {
        let ring = |r: &Vec<Point>| r.iter().copied().map(&f).collect::<Vec<_>>();
        let piece = |r: &Piece| Piece {
            outline: ring(&r.outline),
            holes: r.holes.iter().map(ring).collect(),
        };
        let mut out = Area::new(self.regions.iter().map(piece).collect());
        out.boxed = self.boxed;
        out
    }

    /// The area of a part at `at`, as `Project::pad_position` places its pads.
    pub fn placed(&self, at: Point, rot: Rotation, side: Side) -> Area {
        self.map(|p| at.plus(rot.apply(on_side(p, side))))
    }

    fn body(&self) -> Area {
        self.map(|p| Point::new(p.x * BODY_SHARE / 100, p.y * BODY_SHARE / 100))
    }

    pub fn contains(&self, p: Point) -> bool {
        self.covers(p.x as f64, p.y as f64)
    }

    fn covers(&self, x: f64, y: f64) -> bool {
        self.regions
            .iter()
            .any(|r| in_ring(x, y, &r.outline) && !r.holes.iter().any(|h| in_ring(x, y, h)))
    }

    /// Whether the area and the inside of `r` have a point in common.
    pub fn meets_rect(&self, r: &Rect) -> bool {
        let Some(bbox) = self.bbox.filter(|b| b.intersects(r)) else {
            return false;
        };
        if self.boxed {
            return bbox.intersects(r);
        }
        let c = r.center();
        self.rings()
            .flat_map(|ring| edges_of(ring))
            .any(|(a, b)| passes_through(a, b, r))
            || self.covers(c.x as f64, c.y as f64)
    }

    /// Whether the two areas overlap.
    pub fn meets(&self, o: &Area) -> bool {
        match (self.as_rect(), o.as_rect()) {
            (_, Some(r)) => self.meets_rect(&r),
            (Some(r), _) => o.meets_rect(&r),
            _ => self.overlap(o).is_some(),
        }
    }

    /// Bounding box of what the two areas share; `None` when they only touch or stay apart.
    pub fn overlap(&self, o: &Area) -> Option<Rect> {
        let (a, b) = (self.bbox?, o.bbox?);
        if !a.intersects(&b) {
            return None;
        }
        if self.boxed && o.boxed {
            return Some(Rect {
                min: Point::new(a.min.x.max(b.min.x), a.min.y.max(b.min.y)),
                max: Point::new(a.max.x.min(b.max.x), a.max.y.min(b.max.y)),
            });
        }
        self.combined(o, |x, y| x && y)
    }

    /// Bounding box of the part of `o` outside this area; `None` when `o` lies inside it.
    pub fn outside(&self, o: &Area) -> Option<Rect> {
        self.combined(o, |x, y| y && !x)
    }

    /// Bounding box of the points where `keep(in self, in other)` holds. The boundary of that set
    /// runs along edges of the two areas, so every edge is cut where another meets it and each
    /// piece is judged by the points just left and right of its middle.
    fn combined(&self, o: &Area, keep: impl Fn(bool, bool) -> bool) -> Option<Rect> {
        let rings = self.rings().chain(o.rings());
        let edges: Vec<(Point, Point)> = rings.flat_map(|r| edges_of(r)).collect();
        let mut found: Vec<Point> = vec![];
        for &(a, b) in &edges {
            let length = a.dist(b);
            if length == 0.0 {
                continue;
            }
            let mut cuts = vec![0.0, 1.0];
            for &(c, d) in &edges {
                let apart = a.x.max(b.x) < c.x.min(d.x)
                    || c.x.max(d.x) < a.x.min(b.x)
                    || a.y.max(b.y) < c.y.min(d.y)
                    || c.y.max(d.y) < a.y.min(b.y);
                if !apart {
                    crossings(a, b, c, d, &mut cuts);
                }
            }
            cuts.retain(|t| (0.0..=1.0).contains(t));
            cuts.sort_by(f64::total_cmp);
            let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
            let normal = (-dy / length * SLIVER, dx / length * SLIVER);
            let at = |t: f64| (a.x as f64 + t * dx, a.y as f64 + t * dy);
            for w in cuts.windows(2) {
                if (w[1] - w[0]) * length < 2.0 * SLIVER {
                    continue;
                }
                let (x, y) = at((w[0] + w[1]) / 2.0);
                let side = |s: f64| {
                    let (x, y) = (x + s * normal.0, y + s * normal.1);
                    keep(self.covers(x, y), o.covers(x, y))
                };
                if side(1.0) != side(-1.0) {
                    let ends = [at(w[0]), at(w[1])];
                    found.extend(ends.map(|(x, y)| Point::new(x.round() as Nm, y.round() as Nm)));
                }
            }
        }
        Rect::from_points(&found)
    }
}

/// `p` of the footprint's frame on `side`, before the part is turned: the bottom mirrors X.
fn on_side(p: Point, side: Side) -> Point {
    match side {
        Side::Top => p,
        Side::Bottom => Point::new(-p.x, p.y),
    }
}

impl FootprintKeepout {
    /// Whether it holds on the outer layer of `side`, for a part that stands on `part`.
    pub fn on_side(&self, part: Side, side: Side) -> bool {
        let layer = if part == side {
            KeepoutLayer::Front
        } else {
            KeepoutLayer::Back
        };
        self.layers.is_empty() || self.layers.contains(&layer)
    }

    /// The outline of the keep-out of a part at `at`.
    pub fn placed(&self, at: Point, rot: Rotation, side: Side) -> Vec<Point> {
        let place = |p: &Point| at.plus(rot.apply(on_side(*p, side)));
        self.outline.iter().map(place).collect()
    }
}

impl FootprintDef {
    /// The rectangle about the origin that holds the courtyard.
    pub fn courtyard_box(&self) -> Rect {
        let half = Point::new(self.courtyard_half_w, self.courtyard_half_h);
        Rect {
            min: Point::new(-half.x, -half.y),
            max: half,
        }
    }

    /// The courtyard in the footprint's frame: its real shape, else the rectangle.
    pub fn courtyard_area(&self) -> Area {
        if self.courtyard.is_empty() {
            Area::from_rect(self.courtyard_box())
        } else {
            Area::from_regions(&self.courtyard)
        }
    }

    /// The room inside a hollow part, in the footprint's frame. A courtyard with a hole and no
    /// `body_cavity` is a frame nobody gave a height: the room is there, its headroom unknown.
    pub fn cavity(&self) -> Option<Cavity> {
        let stated = self.body_cavity.as_ref();
        let outlines = stated.map_or(&[] as &[CourtyardLoop], |c| &c.outlines[..]);
        let area = if outlines.is_empty() {
            Area::from_loops(self.courtyard.iter().flat_map(|r| &r.holes))
        } else {
            Area::from_loops(outlines)
        };
        if area.is_empty() {
            return None;
        }
        let headroom = match stated {
            Some(c) if c.open_top => Headroom::Open,
            Some(BodyCavity {
                clear_height: Some(h),
                ..
            }) => Headroom::Below(*h),
            _ => Headroom::Unknown,
        };
        Some(Cavity { area, headroom })
    }

    /// What the body covers on the board, in the footprint's frame: the wall of a hollow part,
    /// else [`BODY_SHARE`] percent of the courtyard.
    pub fn body_area(&self) -> Area {
        let court = self.courtyard_area();
        match self.cavity() {
            Some(c) => court.without(&c.area),
            None => court.body(),
        }
    }

    /// Pads with copper that lie exactly on each other on one side of the board.
    pub fn stacked_pads(&self) -> Vec<(&PadDef, &PadDef)> {
        let near = |a: Nm, b: Nm| (a - b).abs() <= SAME_PLACE;
        let copper: Vec<&PadDef> = self.pads.iter().filter(|p| p.has_copper()).collect();
        let mut out = vec![];
        for (i, a) in copper.iter().enumerate() {
            for b in &copper[i + 1..] {
                let same = a.kind == b.kind
                    && a.side == b.side
                    && near(a.position.x, b.position.x)
                    && near(a.position.y, b.position.y)
                    && near(a.size_x, b.size_x)
                    && near(a.size_y, b.size_y);
                if same {
                    out.push((*a, *b));
                }
            }
        }
        out
    }

    /// Problems with the courtyard shape, the cavity, the keep-outs and the pad sides; empty when
    /// valid.
    pub fn shape_problems(&self) -> Vec<String> {
        let mut out = vec![];
        for p in &self.pads {
            if p.kind == PadKind::Tht && p.side != PadSide::Front {
                out.push(format!(
                    "through-hole pad {} is on every layer; side is for SMD pads",
                    p.number
                ));
            }
        }
        if self.body_height_assumed && self.body_height.is_none() {
            out.push("body_height_assumed without a body_height".into());
        }
        for k in &self.keepouts {
            out.extend(CourtyardLoop::polygon(k.outline.clone()).problems("footprint keep-out"));
            if k.forbid.is_empty() {
                out.push("a footprint keep-out forbids nothing".into());
            }
        }
        let rooms = self.body_cavity.iter().flat_map(|c| &c.outlines[..]);
        let regions = self.courtyard.iter();
        let loops = regions.flat_map(|r| std::iter::once(&r.outline).chain(&r.holes));
        let size: usize = loops.chain(rooms.clone()).map(|l| l.flat().len()).sum();
        if size > MAX_COURTYARD_POINTS {
            out.push(format!(
                "the courtyard has {size} corners; the limit is {MAX_COURTYARD_POINTS}"
            ));
            return out;
        }
        let mut broken = vec![];
        for r in &self.courtyard {
            broken.extend(r.outline.problems("courtyard outline"));
            for h in &r.holes {
                broken.extend(h.problems("courtyard hole"));
            }
        }
        for l in rooms {
            broken.extend(l.problems("body_cavity outline"));
        }
        if !broken.is_empty() {
            out.extend(broken);
            return out;
        }
        for r in &self.courtyard {
            let whole = Area::from_loops([&r.outline]);
            for h in &r.holes {
                if whole.outside(&Area::from_loops([h])).is_some() {
                    out.push("a courtyard hole reaches outside its outline".into());
                }
            }
        }
        if let Some(b) = Area::from_regions(&self.courtyard).bbox() {
            let need = Point::new(b.max.x.max(-b.min.x), b.max.y.max(-b.min.y));
            // Flattened arcs are rounded to whole nanometres.
            let beyond = |need: Nm, half: Nm| need > half + SAME_PLACE;
            if beyond(need.x, self.courtyard_half_w) || beyond(need.y, self.courtyard_half_h) {
                out.push(format!(
                    "the courtyard shape reaches {} x {} nm from the origin; courtyard_half_w and courtyard_half_h must be at least that",
                    need.x, need.y
                ));
            }
        }
        if let Some(c) = &self.body_cavity {
            if self.cavity().is_none() {
                out.push(
                    "body_cavity needs outlines, or a courtyard with a hole that shows where the room is"
                        .into(),
                );
            }
            match (c.clear_height, self.body_height) {
                (Some(_), _) if c.open_top => out.push(
                    "body_cavity is open at the top, so it has no clear_height; give one of them"
                        .into(),
                ),
                (Some(h), _) if h <= 0 => {
                    out.push("body_cavity clear_height must be positive".into())
                }
                (Some(h), Some(top)) if h >= top => out.push(format!(
                    "body_cavity clear_height {h} nm is not below the body height {top} nm; for a frame without a lid set open_top"
                )),
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::mm;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect {
            min: Point::mm(x0, y0),
            max: Point::mm(x1, y1),
        }
    }

    fn frame() -> FootprintDef {
        let mut fp = crate::builtin::get("R_0603").unwrap().footprint;
        fp.courtyard_half_w = mm(10.0);
        fp.courtyard_half_h = mm(8.0);
        fp.courtyard = vec![CourtyardRegion {
            outline: CourtyardLoop::rect(rect(-10.0, -8.0, 10.0, 8.0)),
            holes: vec![CourtyardLoop::rect(rect(-9.0, -7.0, 9.0, 7.0))],
        }];
        fp
    }

    #[test]
    fn a_ring_meets_what_touches_its_wall_and_not_what_stands_inside() {
        let ring = frame().courtyard_area();
        assert!(!ring.meets_rect(&rect(-1.0, -1.0, 1.0, 1.0)));
        // Up to the wall is not an overlap, across it is.
        assert!(!ring.meets_rect(&rect(5.0, -1.0, 9.0, 1.0)));
        assert!(ring.meets_rect(&rect(5.0, -1.0, 9.1, 1.0)));
        assert!(ring.meets_rect(&rect(-20.0, -20.0, 20.0, 20.0)));
        assert!(ring.meets_rect(&rect(9.2, 0.0, 9.8, 1.0)));
        assert!(!ring.meets_rect(&rect(10.0, 0.0, 12.0, 1.0)));
        let inner = Area::from_rect(rect(8.0, -1.0, 9.5, 1.0));
        assert_eq!(ring.overlap(&inner), Some(rect(9.0, -1.0, 9.5, 1.0)));
        assert_eq!(inner.overlap(&ring), ring.overlap(&inner));
    }

    #[test]
    fn two_shapes_overlap_where_they_share_area() {
        let circle =
            |x: f64| Area::from_loops([&CourtyardLoop::circle(Point::mm(x, 0.0), mm(2.0))]);
        assert!(circle(0.0).overlap(&circle(4.1)).is_none());
        let shared = circle(0.0).overlap(&circle(3.0)).unwrap();
        assert!((shared.min.x - mm(1.0)).abs() <= 20_000, "{shared:?}");
        assert!((shared.max.x - mm(2.0)).abs() <= 20_000, "{shared:?}");
        // The corners of the bounding boxes meet, the circles do not.
        let corner = Area::from_loops([&CourtyardLoop::circle(Point::mm(3.2, 3.2), mm(2.0))]);
        assert!(!circle(0.0).meets(&corner));
        assert!(circle(0.0)
            .bbox()
            .unwrap()
            .intersects(&corner.bbox().unwrap()));
        // The same shape twice overlaps itself.
        assert!(circle(0.0).meets(&circle(0.0)));
        // A frame around a smaller frame of the same kind.
        let ring = frame().courtyard_area();
        assert!(!ring.meets(&circle(0.0)));
        assert!(ring.outside(&circle(0.0)).is_some());
        assert!(Area::from_rect(rect(-3.0, -3.0, 3.0, 3.0))
            .outside(&circle(0.0))
            .is_none());
    }

    #[test]
    fn a_placed_shape_turns_and_mirrors_like_the_pads() {
        let l = CourtyardLoop::polygon(vec![
            Point::mm(0.0, 0.0),
            Point::mm(4.0, 0.0),
            Point::mm(4.0, 1.0),
            Point::mm(1.0, 1.0),
            Point::mm(1.0, 3.0),
            Point::mm(0.0, 3.0),
        ]);
        let a = Area::from_loops([&l]);
        let at = Point::mm(10.0, 10.0);
        let turned = a.placed(at, Rotation::R90, Side::Top);
        assert_eq!(turned.bbox(), Some(rect(7.0, 10.0, 10.0, 14.0)));
        assert!(turned.contains(Point::mm(9.5, 13.0)));
        assert!(!turned.contains(Point::mm(8.0, 13.0)));
        let below = a.placed(at, Rotation::R0, Side::Bottom);
        assert_eq!(below.bbox(), Some(rect(6.0, 10.0, 10.0, 13.0)));
        assert!(below.contains(Point::mm(7.0, 10.5)));
    }

    #[test]
    fn a_circle_is_read_and_kept_exactly() {
        let l: CourtyardLoop = serde_json::from_str(
            r#"{"circle": {"center": {"x": 1000000, "y": 0}, "radius": 2000000}}"#,
        )
        .unwrap();
        assert_eq!(l.as_circle(), Some((Point::mm(1.0, 0.0), mm(2.0))));
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<CourtyardLoop>(&json).unwrap(), l);
        for p in l.flat() {
            let r = p.dist(Point::mm(1.0, 0.0));
            assert!((r - 2e6).abs() < 2.0, "{r}");
        }
        for bad in [
            r#"{"circle": {"center": {"x": 0, "y": 0}, "radius": 0}}"#,
            r#"{"points": [{"x": 0, "y": 0}], "circle": {"center": {"x": 0, "y": 0}, "radius": 1}}"#,
        ] {
            assert!(serde_json::from_str::<CourtyardLoop>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_frame_is_hollow_and_its_headroom_is_unknown_until_stated() {
        let mut fp = frame();
        assert_eq!(fp.shape_problems(), Vec::<String>::new());
        assert_eq!(fp.cavity().unwrap().headroom, Headroom::Unknown);
        assert!(!fp.body_area().contains(Point::mm(0.0, 0.0)));
        fp.body_height = Some(mm(6.0));
        fp.body_cavity = Some(BodyCavity {
            clear_height: Some(mm(5.8)),
            ..Default::default()
        });
        assert_eq!(fp.shape_problems(), Vec::<String>::new());
        assert_eq!(fp.cavity().unwrap().headroom, Headroom::Below(mm(5.8)));
        // A solid part has no room and a body smaller than its courtyard.
        let solid = crate::builtin::get("R_0603").unwrap().footprint;
        assert!(solid.cavity().is_none());
        let (body, court) = (solid.body_area(), solid.courtyard_area());
        assert!(body.bbox().unwrap().width() < court.bbox().unwrap().width());
    }

    #[test]
    fn impossible_shapes_are_named() {
        type Change = fn(&mut FootprintDef);
        let with = |change: Change| {
            let mut fp = frame();
            fp.body_height = Some(mm(6.0));
            change(&mut fp);
            fp.shape_problems().join("; ")
        };
        let cases: [(Change, &str); 7] = [
            (|f| f.courtyard_half_w = mm(9.0), "courtyard_half_w"),
            (
                |f| f.courtyard[0].holes[0].points[0].x = mm(-12.0),
                "outside its outline",
            ),
            (|f| f.courtyard[0].outline.points.truncate(2), "closed loop"),
            (
                |f| {
                    f.body_cavity = Some(BodyCavity {
                        clear_height: Some(mm(6.0)),
                        ..Default::default()
                    })
                },
                "not below the body height",
            ),
            (
                |f| {
                    f.courtyard.clear();
                    f.body_cavity = Some(BodyCavity::default());
                },
                "needs outlines",
            ),
            (
                |f| {
                    f.body_cavity = Some(BodyCavity {
                        clear_height: Some(mm(5.0)),
                        open_top: true,
                        ..Default::default()
                    })
                },
                "open at the top",
            ),
            (
                |f| {
                    f.keepouts = vec![FootprintKeepout {
                        outline: corners(&rect(0.0, 0.0, 1.0, 1.0)),
                        layers: vec![],
                        forbid: BTreeSet::new(),
                    }]
                },
                "forbids nothing",
            ),
        ];
        for (change, want) in cases {
            let got = with(change);
            assert!(got.contains(want), "{want}: {got}");
        }
    }

    #[test]
    fn pads_on_two_sides_are_not_stacked() {
        let mut fp = crate::builtin::get("R_0603").unwrap().footprint;
        let mut twin = fp.pads[0].clone();
        twin.number = "1_2".into();
        fp.pads.push(twin);
        assert_eq!(fp.stacked_pads().len(), 1);
        fp.pads.last_mut().unwrap().side = PadSide::Back;
        assert!(fp.stacked_pads().is_empty());
        assert!(fp.shape_problems().is_empty());
    }
}
