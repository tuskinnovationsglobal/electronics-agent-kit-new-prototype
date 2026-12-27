//! The copper of a zone as polygons with holes (ADR-0136).
//!
//! [`solve`] computes the pour from the same [`FillInputs`] as the raster, by polygon clipping on
//! integer nanometres instead of sampling: the zone outline minus every obstacle grown by the
//! clearance it asks for. Straight edges stay straight, and the edge around a round object is a
//! polyline that keeps the full clearance and lies at most [`TOLERANCE`] outside it.
//!
//! Copper narrower than the narrowest track of the board is removed by an opening: the copper is
//! computed half that width too small (every obstacle grown by so much more), where a sliver has no
//! area left, and is then grown back by the same half width. An opening never adds copper, so the
//! clearances hold after it.
//!
//! Thermal reliefs are constructed, not left over: the pour keeps the relief gap around the whole
//! pad, and each spoke is a rectangle that is drawn only where it keeps every clearance over its
//! full length and ends in copper.

use super::{FillInputs, Own};
use crate::copper::{
    core_center, core_distance, Core, ItemKind, ReliefMode, Shape, Spoke, ThermalRelief,
    DIAG_SPOKE_DIRS, SPOKE_DIRS,
};
use eak_core::geom::{point_in_polygon, polygon_area2, segment_segment_distance};
use eak_core::{Nm, Point, Rect};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay::{IntOverlayOptions, Overlay, ShapeType};
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::core::solver::Solver;
use i_overlay::i_float::int::point::IntPoint;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// How far (nm) the edge of a pour may lie outside the exact clearance of a round obstacle. It
/// never lies inside.
pub const TOLERANCE: f64 = 5_000.0;
/// Kept on top of every clearance (nm): more than all rounding to whole nanometres can take away.
const MARGIN: f64 = 100.0;
/// How far (nm) the corners of the copper itself, rounded by the opening, may lie inside the arc.
const CORNER_TOLERANCE: f64 = 1_000.0;
/// How far (nm) a spoke runs into the copper it ends in: past everything [`TOLERANCE`] and
/// [`MARGIN`] can move the edge of the relief gap.
const LANDING: f64 = 12_000.0;
/// Pieces and holes below this area (nm²: 10 x 10 um) are rounding, not copper.
const SPECK: i64 = 100_000_000;

type Dot = IntPoint<i32>;
type Ring = Vec<Dot>;

/// A slit from a hole to another ring: where it ends there, the hole, and its corner.
type Slit = (Point, usize, usize);

/// One connected piece of copper: its outer edge counter-clockwise and its holes clockwise (Y up),
/// each ring closed from its last point to its first.
// `Eq`, so that two `Arc`s to the same pieces compare without a look at the corners.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Piece {
    pub outer: Vec<Point>,
    pub holes: Vec<Vec<Point>>,
}

impl Piece {
    pub fn rings(&self) -> impl Iterator<Item = &Vec<Point>> {
        std::iter::once(&self.outer).chain(&self.holes)
    }
    pub fn area_mm2(&self) -> f64 {
        let twice: i128 = self.rings().map(|r| polygon_area2(r)).sum();
        twice.abs() as f64 / 2e12
    }

    /// The piece as one closed line without holes, for formats that know none: a slit joins every
    /// hole to the ring on its left. A slit is horizontal and passed once in each direction, so it
    /// has no area.
    pub fn cut_open(&self) -> Vec<Point> {
        let rings: Vec<&Vec<Point>> = self.rings().collect();
        let mut starts = vec![];
        let mut all = vec![];
        for (k, ring) in rings.iter().enumerate() {
            starts.push(all.len());
            all.extend(edges(ring).map(|(a, b)| (a, b, k as u32)));
        }
        let all = Edges::of(all);
        let left = |k: usize| rings[k].iter().map(|p| (p.x, p.y)).min();
        // By ring and corner: the slits on the edge after it.
        let mut slits: BTreeMap<(usize, usize), Vec<Slit>> = BTreeMap::new();
        for (h, ring) in rings.iter().enumerate().skip(1) {
            let corners = ring.iter().enumerate();
            let Some((corner, from)) = corners.min_by_key(|(_, p)| (p.x, p.y)) else {
                continue;
            };
            let mut best: Option<(Point, usize)> = None;
            let band = ((from.y - all.low) / all.step.max(1)) as usize;
            for &i in all.bands.get(band).into_iter().flatten() {
                let (a, b, k) = all.edges[i as usize];
                // A slit goes to the outer ring or to a hole that starts farther left, so that no
                // two holes wait for each other.
                let onward = k == 0 || left(k as usize) < Some((from.x, from.y));
                if !onward || k as usize == h || (a.y > from.y) == (b.y > from.y) {
                    continue;
                }
                let part = (from.y - a.y) as f64 / (b.y - a.y) as f64;
                let x = a.x + (part * (b.x - a.x) as f64).round() as Nm;
                if x <= from.x && best.is_none_or(|(p, _)| x > p.x) {
                    best = Some((Point::new(x, from.y), i as usize));
                }
            }
            let (at, edge) = best.unwrap_or((self.outer[0], 0));
            let k = all.edges[edge].2 as usize;
            let on = slits.entry((k, edge - starts[k])).or_default();
            on.push((at, h, corner));
        }
        for ((ring, corner), on) in &mut slits {
            let from = rings[*ring][*corner];
            on.sort_by(|x, y| from.dist(x.0).total_cmp(&from.dist(y.0)));
        }
        enum Step {
            /// Ring, corner it starts from, corners passed.
            Walk(usize, usize, usize),
            Dot(Point),
        }
        let mut out: Vec<Point> = vec![];
        let mut todo = vec![Step::Walk(0, 0, 0)];
        while let Some(step) = todo.pop() {
            let (k, start, passed) = match step {
                Step::Walk(k, start, passed) => (k, start, passed),
                Step::Dot(p) => {
                    out.push(p);
                    continue;
                }
            };
            let n = rings[k].len();
            let corner = (start + passed) % n;
            if passed == n {
                if k > 0 {
                    out.push(rings[k][start]);
                }
                continue;
            }
            out.push(rings[k][corner]);
            todo.push(Step::Walk(k, start, passed + 1));
            for (at, hole, from) in slits.get(&(k, corner)).into_iter().flatten().rev() {
                todo.push(Step::Dot(*at));
                todo.push(Step::Walk(*hole, *from, 0));
                todo.push(Step::Dot(*at));
            }
        }
        out.dedup();
        out
    }
}

/// The copper of one zone.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pour {
    pub pieces: Vec<Piece>,
    pub edges: Edges,
    /// Pieces left out because they touch no copper of the zone net on the layer.
    pub removed: u32,
    /// One entry per pad of the zone net with a relief that the zone surrounds or reaches.
    pub reliefs: Vec<ThermalRelief>,
    /// The spokes drawn: from the middle of the pad to the end, and the width.
    pub spokes: Vec<(Point, Point, Nm)>,
}

/// Board coordinates to and from the 32-bit coordinates of the polygon engine.
struct Frame {
    origin: Point,
    /// Nanometres per engine unit: 1, more only for a board of over two metres.
    unit: Nm,
}

impl Frame {
    fn over(points: impl Iterator<Item = Point>) -> Frame {
        let all: Vec<Point> = points.collect();
        let bb = Rect::from_points(&all).unwrap_or(Rect {
            min: Point::default(),
            max: Point::default(),
        });
        let reach = bb.width().max(bb.height()) / 2 + 20_000_000;
        Frame {
            origin: bb.center(),
            unit: reach / 1_000_000_000 + 1,
        }
    }
    fn dot(&self, x: f64, y: f64) -> Dot {
        let of = |v: f64, o: Nm| ((v - o as f64) / self.unit as f64).round() as i32;
        IntPoint::new(of(x, self.origin.x), of(y, self.origin.y))
    }
    fn ring(&self, ring: &[Point]) -> Ring {
        let dot = |p: &Point| self.dot(p.x as f64, p.y as f64);
        ring.iter().map(dot).collect()
    }
    fn point(&self, d: Dot) -> Point {
        Point::new(
            self.origin.x + Nm::from(d.x) * self.unit,
            self.origin.y + Nm::from(d.y) * self.unit,
        )
    }
    fn overlay(&self, subject: &[Ring], clip: &[Ring], how: OverlayRule, rule: FillRule) -> Shapes {
        let count = subject.iter().chain(clip).map(Vec::len).sum();
        let options = IntOverlayOptions {
            min_output_area: (SPECK / (self.unit * self.unit)) as u64,
            ..Default::default()
        };
        let mut o = Overlay::<i32>::new_custom(count, options, Solver::AUTO);
        for r in subject {
            o.add_contour(r, ShapeType::Subject);
        }
        for r in clip {
            o.add_contour(r, ShapeType::Clip);
        }
        o.overlay(how, rule)
    }

    /// The ring at distance `r` around the convex `core` (one point, two, or a counter-clockwise
    /// polygon). Its corners are arcs drawn as tangents: every point within `r` lies inside, and
    /// no point of it is farther than `r` + [`TOLERANCE`].
    fn around(&self, core: &[Point], r: f64) -> Ring {
        let r = r.max(0.0);
        let n = core.len();
        let mut out = Ring::new();
        if n == 0 {
            return out;
        }
        let heading = |i: usize| {
            let (a, b) = (core[i % n], core[(i + 1) % n]);
            ((b.y - a.y) as f64).atan2((b.x - a.x) as f64)
        };
        let most = 2.0 * (r / (r + TOLERANCE)).acos();
        for (i, at) in core.iter().enumerate() {
            let (from, turn) = if n == 1 {
                (0.0, TAU)
            } else {
                let (before, after) = (heading(i + n - 1), heading(i));
                let turn = (after - before).rem_euclid(TAU);
                // Rounding can make "straight on" a hair less than a full turn.
                (
                    before - FRAC_PI_2,
                    if turn > TAU - 1e-6 { 0.0 } else { turn },
                )
            };
            let steps = if r == 0.0 {
                1.0
            } else {
                (turn / most).ceil().max(1.0)
            };
            let half = turn / steps / 2.0;
            let far = r / half.cos();
            for k in 0..steps as usize {
                let a = from + half * (2 * k + 1) as f64;
                out.push(self.dot(at.x as f64 + far * a.cos(), at.y as f64 + far * a.sin()));
            }
        }
        out
    }

    /// Adds rings whose union is `core` grown by `r`, all counter-clockwise or holes of one that is.
    fn grow(&self, core: &Core, r: f64, out: &mut Vec<Ring>) {
        match core {
            Core::Segment(a, b) if a == b => out.push(self.around(&[*a], r)),
            Core::Segment(a, b) => out.push(self.around(&[*a, *b], r)),
            Core::Polygon(poly) => match convex(poly) {
                Some(ring) => out.push(self.around(&ring, r)),
                None => {
                    let whole = self.overlay(
                        &[self.ring(poly)],
                        &[],
                        OverlayRule::Subject,
                        FillRule::EvenOdd,
                    );
                    out.extend(whole.into_iter().flatten());
                    self.grow_edge(poly, r, out);
                }
            },
        }
    }

    /// Adds the band of `r` on both sides of a closed line.
    fn grow_edge(&self, ring: &[Point], r: f64, out: &mut Vec<Ring>) {
        for (a, b) in edges(ring).filter(|(a, b)| a != b) {
            out.push(self.around(&[a, b], r));
        }
    }

    /// Grows copper by `h`: its convex corners become arcs, its concave ones stay sharp.
    fn widen(&self, shapes: Shapes, h: f64) -> Shapes {
        let h = h / self.unit as f64;
        if h <= 0.0 {
            return shapes;
        }
        let tolerance = CORNER_TOLERANCE / self.unit as f64;
        let most = 2.0 * (1.0 - tolerance / h).max(0.0).acos();
        let raw: Vec<Ring> = shapes
            .iter()
            .flatten()
            .map(|r| offset_ring(r, h, most))
            .collect();
        // Where a ring folds over itself its winding is not positive (Vatti offsetting).
        self.overlay(&raw, &[], OverlayRule::Subject, FillRule::Positive)
    }
}

type Shapes = Vec<Vec<Ring>>;

fn edges(ring: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
}

/// The ring moved to its right by `h` (outwards for copper on its left), before folds are removed.
fn offset_ring(ring: &[Dot], h: f64, most: f64) -> Ring {
    let n = ring.len();
    let mut out = Ring::with_capacity(3 * n);
    let heading = |a: Dot, b: Dot| {
        let (dx, dy) = (
            f64::from(b.x) - f64::from(a.x),
            f64::from(b.y) - f64::from(a.y),
        );
        let l = dx.hypot(dy).max(f64::MIN_POSITIVE);
        (dx / l, dy / l)
    };
    for i in 0..n {
        let (before, at, after) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
        let (u, v) = (heading(before, at), heading(at, after));
        let mut push = |nx: f64, ny: f64| {
            let to = |c: i32, d: f64| (f64::from(c) + h * d).round() as i32;
            out.push(IntPoint::new(to(at.x, nx), to(at.y, ny)));
        };
        let (cross, dot) = (u.0 * v.1 - u.1 * v.0, u.0 * v.0 + u.1 * v.1);
        if cross > 0.0 {
            let turn = cross.atan2(dot);
            let steps = (turn / most).ceil().max(1.0);
            for k in 0..=steps as usize {
                let (s, c) = (turn * k as f64 / steps).sin_cos();
                // The right-hand normal (u.1, -u.0), turned to the left.
                push(u.1 * c + u.0 * s, u.1 * s - u.0 * c);
            }
        } else if cross < 0.0 {
            push(u.1, -u.0);
            push(0.0, 0.0);
            push(v.1, -v.0);
        } else {
            push(u.1, -u.0);
        }
    }
    out
}

/// `poly` counter-clockwise and without repeated points, when it is convex.
fn convex(poly: &[Point]) -> Option<Vec<Point>> {
    let mut ring = poly.to_vec();
    ring.dedup();
    while ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 3 {
        return None;
    }
    if polygon_area2(&ring) < 0 {
        ring.reverse();
    }
    let n = ring.len();
    let mut turned = 0.0;
    for i in 0..n {
        let (a, b, c) = (ring[i], ring[(i + 1) % n], ring[(i + 2) % n]);
        let (ux, uy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
        let (vx, vy) = ((c.x - b.x) as f64, (c.y - b.y) as f64);
        let (cross, dot) = (ux * vy - uy * vx, ux * vx + uy * vy);
        if cross < 0.0 || (cross == 0.0 && dot < 0.0) {
            return None;
        }
        turned += cross.atan2(dot);
    }
    // A star turns left at every corner too, but more than once round.
    (turned < TAU + PI / 2.0).then_some(ring)
}

/// Square tiles over the box of a pour, each with the edges that pass through it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Tiles {
    origin: Point,
    size: Nm,
    cols: usize,
    rows: usize,
    /// Where the edges of each tile start in `edges`, and the end of the last.
    first: Vec<u32>,
    edges: Vec<u32>,
    /// For a tile without an edge: the piece that covers all of it from 1, or 0.
    covered: Vec<u32>,
}

/// The most tiles of one pour.
const MAX_TILES: f64 = 250_000.0;

impl Tiles {
    fn new(bbox: &Rect, edges: &[(Point, Point, u32)]) -> Tiles {
        // Two tiles for each edge: most of a pour with holes has none within reach.
        let count = (2.0 * edges.len() as f64).clamp(1.0, MAX_TILES);
        let (w, h) = (bbox.width() as f64, bbox.height() as f64);
        // A long narrow box has more tiles along it than its area says.
        let size = (w * h / count).sqrt().max(w.max(h) / count);
        let size = size.ceil() as Nm + 1;
        let mut t = Tiles {
            origin: bbox.min,
            size,
            cols: (bbox.width() / size) as usize + 1,
            rows: (bbox.height() / size) as usize + 1,
            ..Tiles::default()
        };
        let mut first = vec![0u32; t.cols * t.rows + 1];
        for (a, b, _) in edges {
            t.along(*a, *b).for_each(|k| first[k + 1] += 1);
        }
        for k in 1..first.len() {
            first[k] += first[k - 1];
        }
        let mut next = first.clone();
        t.edges = vec![0; first.last().map_or(0, |n| *n as usize)];
        for (i, (a, b, _)) in edges.iter().enumerate() {
            for k in t.along(*a, *b) {
                t.edges[next[k] as usize] = i as u32;
                next[k] += 1;
            }
        }
        t.first = first;
        t
    }

    /// The tiles that the line from `a` to `b` touches, and perhaps one beside it.
    fn along(&self, a: Point, b: Point) -> impl Iterator<Item = usize> {
        let whole = edge_box(a, b);
        let (o, size, cols) = (self.origin, self.size, self.cols as Nm);
        let row = move |y: Nm| (y - o.y) / size;
        (row(whole.min.y)..=row(whole.max.y)).flat_map(move |r| {
            // The part of the line in this row, two nanometres wider for the rounding.
            let low = (o.y + r * size).max(whole.min.y);
            let high = (o.y + (r + 1) * size).min(whole.max.y);
            let x = |y: Nm| {
                let part = (y - a.y) as f64 / (b.y - a.y) as f64;
                a.x + (part * (b.x - a.x) as f64).round() as Nm
            };
            let (p, q) = if a.y == b.y {
                (a.x, b.x)
            } else {
                (x(low), x(high))
            };
            let from = ((p.min(q) - 2 - o.x) / size).max(0);
            let to = ((p.max(q) + 2 - o.x) / size).min(cols - 1);
            (from..=to).map(move |c| (r * cols + c) as usize)
        })
    }

    /// The tiles that `window` touches.
    fn under(&self, window: &Rect) -> impl Iterator<Item = usize> {
        let span = |lo: Nm, hi: Nm, n: usize| {
            let from = lo.div_euclid(self.size).max(0) as usize;
            let to = (hi.div_euclid(self.size) + 1).clamp(0, n as Nm) as usize;
            from..to
        };
        let (o, cols) = (self.origin, self.cols);
        let columns = span(window.min.x - o.x, window.max.x - o.x, self.cols);
        let rows = span(window.min.y - o.y, window.max.y - o.y, self.rows);
        rows.flat_map(move |r| columns.clone().map(move |c| r * cols + c))
    }

    fn edges_of(&self, tile: usize) -> &[u32] {
        &self.edges[self.first[tile] as usize..self.first[tile + 1] as usize]
    }

    /// The tile that `at` lies in.
    fn at(&self, at: Point) -> Option<usize> {
        let (x, y) = (at.x - self.origin.x, at.y - self.origin.y);
        if self.size == 0 || x < 0 || y < 0 {
            return None;
        }
        let (c, r) = ((x / self.size) as usize, (y / self.size) as usize);
        (c < self.cols && r < self.rows).then_some(r * self.cols + c)
    }
}

/// The edges of a pour, to ask where a point or a shape lies and how far other copper is: sorted
/// into tiles for what is near a place, and into horizontal bands for a line across the pour.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edges {
    /// Both ends, and the number of the piece.
    edges: Vec<(Point, Point, u32)>,
    /// The first edge of every piece.
    firsts: Vec<u32>,
    bbox: Option<Rect>,
    low: Nm,
    step: Nm,
    bands: Vec<Vec<u32>>,
    tiles: Tiles,
}

impl Edges {
    pub fn new(pieces: &[Piece]) -> Edges {
        let mut all = vec![];
        for (k, piece) in pieces.iter().enumerate() {
            let of = piece.rings().flat_map(|r| edges(r));
            all.extend(of.map(|(a, b)| (a, b, k as u32)));
        }
        Edges::of(all)
    }

    fn of(edges: Vec<(Point, Point, u32)>) -> Edges {
        let corners: Vec<Point> = edges.iter().map(|(a, _, _)| *a).collect();
        let bbox = Rect::from_points(&corners);
        let (low, high) = bbox.as_ref().map_or((0, 0), |b| (b.min.y, b.max.y));
        let starts = |i: &usize| *i == 0 || edges[*i].2 != edges[*i - 1].2;
        let firsts = (0..edges.len()).filter(starts).map(|i| i as u32).collect();
        let count = (edges.len() as Nm / 8).clamp(1, 1024);
        let step = (high - low) / count + 1;
        let mut bands = vec![vec![]; count as usize];
        for (i, (a, b, _)) in edges.iter().enumerate() {
            let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
            for band in (y0 - low) / step..=(y1 - low) / step {
                bands[band as usize].push(i as u32);
            }
        }
        let tiles = bbox.map_or_else(Tiles::default, |b| Tiles::new(&b, &edges));
        let mut all = Edges {
            edges,
            firsts,
            bbox,
            low,
            step,
            bands,
            tiles,
        };
        all.tiles.covered = all.covered();
        all
    }

    /// `Tiles::covered`: the piece at the middle of every tile, which counts where no edge is.
    fn covered(&self) -> Vec<u32> {
        let t = &self.tiles;
        let mut out = vec![0; t.cols * t.rows];
        for r in 0..t.rows {
            let y = t.origin.y + r as Nm * t.size + t.size / 2;
            for (piece, from, to) in self.row(y) {
                let tile = |x: f64| {
                    let c = (x - t.origin.x as f64) / t.size as f64 - 0.5;
                    c.ceil().clamp(0.0, t.cols as f64) as usize
                };
                let (from, to) = (tile(from), tile(to));
                out[r * t.cols + from..r * t.cols + to.max(from)].fill(piece + 1);
            }
        }
        out
    }

    pub fn len(&self) -> usize {
        self.edges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    /// The edges of the bands from `y0` to `y1`; an edge of several bands comes more than once.
    fn between(&self, y0: Nm, y1: Nm) -> impl Iterator<Item = &(Point, Point, u32)> {
        let last = self.bands.len() as Nm - 1;
        let step = self.step.max(1);
        let a = (y0 - self.low).div_euclid(step);
        let b = (y1 - self.low).div_euclid(step);
        let range = if b < 0 || a > last {
            0..0
        } else {
            a.max(0) as usize..b.min(last) as usize + 1
        };
        let bands = self.bands[range].iter().flatten();
        bands.map(move |i| &self.edges[*i as usize])
    }

    /// The edges that may pass through `window`; an edge of several tiles comes more than once.
    fn near(&self, window: Rect) -> impl Iterator<Item = &(Point, Point, u32)> {
        let tiles = self.edges.first().map(|_| self.tiles.under(&window));
        let all = tiles.into_iter().flatten();
        let all = all.flat_map(move |k| self.tiles.edges_of(k));
        let all = all.map(move |i| &self.edges[*i as usize]);
        all.filter(move |(a, b, _)| edge_box(*a, *b).touches(&window))
    }

    /// Whether an edge may pass through `window`.
    pub fn any_near(&self, window: Rect) -> bool {
        self.near(window).next().is_some()
    }

    /// The smallest distance (nm) from `s` to the copper below `limit`, and the middle of the gap.
    /// 0 when they touch.
    pub fn nearest(&self, s: &Shape, limit: f64) -> Option<(f64, Point)> {
        if limit <= 0.0 {
            return None;
        }
        let bb = s.bbox();
        if let Some(p) = inner_point(&s.core).filter(|p| self.piece_at(*p).is_some()) {
            return Some((0.0, p));
        }
        let mut best: Option<(f64, Point)> = None;
        for (a, b, _) in self.near(bb.inflate(limit.ceil() as Nm + 1)) {
            let d = core_distance(&Core::Segment(*a, *b), &s.core) - s.radius;
            if d < limit && best.is_none_or(|x| d < x.0) {
                best = Some((d.max(0.0), middle(&bb, &edge_box(*a, *b))));
            }
        }
        best
    }

    /// The smallest distance (nm) between the copper of two pours that is not above `limit`, and
    /// the middle of the gap. 0 when they touch or overlap.
    pub fn gap(&self, other: &Edges, limit: f64) -> Option<(f64, Point)> {
        let reach = limit.max(0.0).ceil() as Nm + 1;
        let window = other.bbox.as_ref()?.inflate(reach);
        if !self.bbox.as_ref()?.touches(&window) {
            return None;
        }
        // One inside the other without a common edge.
        for (x, y) in [(self, other), (other, self)] {
            let mut starts = x.firsts.iter().map(|i| x.edges[*i as usize].0);
            if let Some(at) = starts.find(|at| y.piece_at(*at).is_some()) {
                return Some((0.0, at));
            }
        }
        let mut best: Option<(f64, Point)> = None;
        for (a, b, _) in self.near(window) {
            let own = edge_box(*a, *b);
            for (c, d, _) in other.near(own.inflate(reach)) {
                let far = segment_segment_distance(*a, *b, *c, *d);
                if far <= limit && best.is_none_or(|x| far < x.0) {
                    best = Some((far, middle(&own, &edge_box(*c, *d))));
                }
            }
        }
        best
    }

    /// Where a horizontal line at `y` runs through copper, as (piece, from, to).
    pub fn row(&self, y: Nm) -> Vec<(u32, f64, f64)> {
        let mut cuts: Vec<(u32, f64)> = vec![];
        for (a, b, k) in self.between(y, y) {
            if (a.y > y) != (b.y > y) {
                let part = (y - a.y) as f64 / (b.y - a.y) as f64;
                cuts.push((*k, a.x as f64 + part * (b.x - a.x) as f64));
            }
        }
        cuts.sort_by(|p, q| p.0.cmp(&q.0).then(p.1.total_cmp(&q.1)));
        // A piece is entered and left again, so its crossings come in pairs.
        let (pairs, _) = cuts.as_chunks::<2>();
        pairs.iter().map(|[a, b]| (a.0, a.1, b.1)).collect()
    }

    /// The piece that `at` lies in.
    pub fn piece_at(&self, at: Point) -> Option<usize> {
        let tile = self.tiles.at(at)?;
        if self.tiles.edges_of(tile).is_empty() {
            return (self.tiles.covered[tile] as usize).checked_sub(1);
        }
        // Pieces with an odd number of edges to the right of the point.
        let mut odd: Vec<u32> = vec![];
        for (a, b, k) in self.between(at.y, at.y) {
            if (a.y > at.y) == (b.y > at.y) {
                continue;
            }
            let (lo, hi) = if a.y < b.y { (a, b) } else { (b, a) };
            let cross = i128::from(hi.x - lo.x) * i128::from(at.y - lo.y)
                - i128::from(hi.y - lo.y) * i128::from(at.x - lo.x);
            if cross > 0 {
                match odd.iter().position(|x| x == k) {
                    Some(i) => {
                        odd.swap_remove(i);
                    }
                    None => odd.push(*k),
                }
            }
        }
        odd.first().map(|k| *k as usize)
    }

    /// The pieces that `s` touches.
    pub fn touching(&self, s: &Shape) -> BTreeSet<usize> {
        // A shape that meets no edge lies in one piece or in none.
        let inside = inner_point(&s.core).and_then(|p| self.piece_at(p));
        let mut out: BTreeSet<usize> = inside.into_iter().collect();
        let bb = s.bbox();
        for (a, b, k) in self.near(bb) {
            if !out.contains(&(*k as usize)) {
                let edge = Core::Segment(*a, *b);
                if core_distance(&edge, &s.core) <= s.radius {
                    out.insert(*k as usize);
                }
            }
        }
        out
    }
}

/// A point of a core.
fn inner_point(core: &Core) -> Option<Point> {
    match core {
        Core::Segment(a, _) => Some(*a),
        Core::Polygon(poly) => poly.first().copied(),
    }
}

fn edge_box(a: Point, b: Point) -> Rect {
    Rect {
        min: Point::new(a.x.min(b.x), a.y.min(b.y)),
        max: Point::new(a.x.max(b.x), a.y.max(b.y)),
    }
}

/// The middle of the gap between two boxes, or of their overlap.
fn middle(a: &Rect, b: &Rect) -> Point {
    let mid = |a0: Nm, a1: Nm, b0: Nm, b1: Nm| (a0.max(b0) + a1.min(b1)) / 2;
    Point::new(
        mid(a.min.x, a.max.x, b.min.x, b.max.x),
        mid(a.min.y, a.max.y, b.min.y, b.max.y),
    )
}

/// One spoke that keeps every clearance.
struct Arm {
    /// The rectangle, counter-clockwise, from the centre of the pad to just past the relief gap.
    ring: Vec<Point>,
    end: Point,
    width: Nm,
    /// Points across its end, and whether each lies in the pour around the reliefs.
    ends: [(Point, bool); 3],
}

/// A spoke that is part of the pour.
struct Drawn {
    ring: Vec<Point>,
    /// From the middle of the pad to the end, and the width.
    line: (Point, Point, Nm),
}

struct Relief<'a> {
    pad: &'a Own,
    center: Point,
    inside: bool,
    void: Shape,
    /// The spokes along the axes and the diagonal ones, which are tried when no other holds.
    arms: [[Option<Arm>; 4]; 2],
}

/// What a spoke of one pad must keep clear of, with the distance to keep.
struct Room {
    keep: Vec<(Core, f64)>,
}

impl Room {
    fn near(x: &FillInputs, void: &Shape) -> Room {
        let around = void.bbox().inflate(2 * LANDING as Nm);
        let mut keep: Vec<(Core, f64)> = vec![];
        let mut add = |core: Core, need: f64| {
            let shape = Shape { core, radius: need };
            if shape.bbox().touches(&around) {
                keep.push((shape.core, need));
            }
        };
        for s in &x.blocked {
            add(s.core.clone(), s.radius);
        }
        // An edge that asks for no distance must still not be crossed.
        let edge = x.edge.max(1.0);
        for (a, b) in edges(&x.outline) {
            add(Core::Segment(a, b), 1.0);
        }
        for (a, b) in edges(&x.board) {
            add(Core::Segment(a, b), edge);
        }
        for c in &x.cutouts {
            add(Core::Polygon(c.clone()), edge);
        }
        for k in &x.keepouts {
            add(Core::Polygon(k.clone()), 1.0);
        }
        Room { keep }
    }

    /// How much farther than needed `core` stays from the nearest thing; negative when too close.
    fn around(&self, core: &Core) -> f64 {
        let room = self
            .keep
            .iter()
            .map(|(k, need)| core_distance(core, k) - need);
        room.fold(f64::INFINITY, f64::min)
    }
}

/// The distance from `center` along `dir` (a unit vector) at which the way out leaves `void`.
fn way_out(center: Point, dir: (f64, f64), void: &Shape) -> f64 {
    let bb = void.bbox();
    let (mut inside, mut outside) = (0.0, (bb.width() + bb.height()) as f64);
    while outside - inside > 1.0 {
        let half = (inside + outside) / 2.0;
        if void.contains(along(center, dir, half, 0.0)) {
            inside = half;
        } else {
            outside = half;
        }
    }
    outside
}

/// The point `far` along `dir` from `from` and `aside` to the left of it.
fn along(from: Point, dir: (f64, f64), far: f64, aside: f64) -> Point {
    let x = dir.0 * far - dir.1 * aside;
    let y = dir.1 * far + dir.0 * aside;
    Point::new(from.x + x.round() as Nm, from.y + y.round() as Nm)
}

/// The spoke of a pad in one direction, as wide as asked for or as wide as fits, but never
/// narrower than the narrowest track.
fn arm(
    x: &FillInputs,
    center: Point,
    void: &Shape,
    dir: (i64, i64),
    room: &Room,
    pour: &Edges,
) -> Option<Arm> {
    let l = (dir.0 as f64).hypot(dir.1 as f64);
    let u = (dir.0 as f64 / l, dir.1 as f64 / l);
    let far = way_out(center, u, void) + LANDING;
    let line = Core::Segment(center, along(center, u, far, 0.0));
    let least = x.min_track_width.max(1);
    let full = x.rule.spoke_width;
    let fits = (2.0 * room.around(&line)).clamp(0.0, full as f64) as Nm;
    let ring = |w: Nm| {
        let half = w as f64 / 2.0;
        vec![
            along(center, u, 0.0, -half),
            along(center, u, far, -half),
            along(center, u, far, half),
            along(center, u, 0.0, half),
        ]
    };
    let (width, ring) = [full, fits, least]
        .into_iter()
        .filter(|w| (least..=full).contains(w))
        .map(|w| (w, ring(w)))
        .find(|(_, r)| room.around(&Core::Polygon(r.clone())) >= 0.0)?;
    let half = (width as f64 / 2.0 - 1_000.0).max(0.0);
    let ends = [-half, 0.0, half].map(|aside| {
        let at = along(center, u, far, aside);
        (at, pour.piece_at(at).is_some())
    });
    Some(Arm {
        ring,
        end: along(center, u, far, 0.0),
        width,
        ends,
    })
}

/// The reliefs of `pads` with the spokes that end in copper: in `pour`, or in a spoke of another
/// pad that is itself drawn.
fn reliefs(x: &FillInputs, pads: &[&Own], pour: &Edges) -> (Vec<ThermalRelief>, Vec<Drawn>) {
    let all: Vec<Relief> = pads
        .iter()
        .map(|&pad| {
            let void = relief_void(x, pad);
            let center = core_center(&pad.shape.core);
            let on_board = x.board.len() < 3 || point_in_polygon(center, &x.board);
            let inside = point_in_polygon(center, &x.outline);
            let room = Room::near(x, &void);
            let arms = [SPOKE_DIRS, DIAG_SPOKE_DIRS].map(|dirs| {
                dirs.map(|dir| {
                    let open = inside && on_board;
                    open.then(|| arm(x, center, &void, dir, &room, pour))?
                })
            });
            Relief {
                pad,
                center,
                inside,
                void,
                arms,
            }
        })
        .collect();
    let boxes: Vec<Rect> = all
        .iter()
        .map(|r| r.void.bbox().inflate(2 * LANDING as Nm))
        .collect();
    let near: Vec<Vec<usize>> = (0..all.len())
        .map(|i| {
            let meets = |j: &usize| *j != i && boxes[i].touches(&boxes[*j]);
            (0..all.len()).filter(meets).collect()
        })
        .collect();
    let cardinal = |r: &Relief| r.arms[0].each_ref().map(Option::is_some);
    let mut diagonal = vec![false; all.len()];
    let mut on: Vec<[bool; 4]> = all.iter().map(cardinal).collect();
    loop {
        let mut next = on.clone();
        for (i, r) in all.iter().enumerate() {
            for d in (0..4).filter(|d| on[i][*d]) {
                let Some(arm) = &r.arms[usize::from(diagonal[i])][d] else {
                    continue;
                };
                let met = |at: Point| {
                    near[i].iter().any(|&j| {
                        let arms = &all[j].arms[usize::from(diagonal[j])];
                        let drawn = arms.iter().zip(on[j]).filter(|(_, on)| *on);
                        let mut drawn = drawn.filter_map(|(a, _)| a.as_ref());
                        drawn.any(|a| point_in_polygon(at, &a.ring))
                    })
                };
                next[i][d] = arm.ends.iter().all(|(at, in_pour)| *in_pour || met(*at));
            }
        }
        let mut turned = false;
        for (i, r) in all.iter().enumerate() {
            if !diagonal[i] && next[i] == [false; 4] && r.inside {
                diagonal[i] = true;
                turned = true;
                next[i] = r.arms[1].each_ref().map(Option::is_some);
            }
        }
        if next == on && !turned {
            break;
        }
        on = next;
    }
    let (mut found, mut drawn) = (vec![], vec![]);
    for (i, r) in all.iter().enumerate() {
        let dirs = [SPOKE_DIRS, DIAG_SPOKE_DIRS][usize::from(diagonal[i])];
        let mut spokes = vec![];
        for ((dir, arm), on) in dirs
            .iter()
            .zip(&r.arms[usize::from(diagonal[i])])
            .zip(on[i])
        {
            let arm = arm.as_ref().filter(|_| on);
            drawn.extend(arm.map(|a| Drawn {
                ring: a.ring.clone(),
                line: (r.center, a.end, a.width),
            }));
            spokes.push(Spoke {
                dir: *dir,
                connected: arm.is_some(),
                width: arm.map_or(0, |a| a.width),
            });
        }
        if r.inside {
            found.push(ThermalRelief {
                footprint_id: r.pad.object_id.clone(),
                pad: r.pad.sub.clone(),
                center: r.center,
                spokes,
            });
        }
    }
    (found, drawn)
}

/// The pad with the relief gap around it.
fn relief_void(x: &FillInputs, pad: &Own) -> Shape {
    Shape {
        core: pad.shape.core.clone(),
        radius: pad.shape.radius + x.rule.gap as f64,
    }
}

/// The copper of the zone that `x` describes.
pub fn solve(x: &FillInputs) -> Pour {
    if x.outline.len() < 3 {
        return Pour::default();
    }
    let relieved = x.rule.mode != ReliefMode::Solid && !x.net.is_empty();
    let pads: Vec<&Own> = x
        .own
        .iter()
        .filter(|o| relieved && o.kind == ItemKind::Pad && !o.solid)
        .collect();
    let voids: Vec<Shape> = pads.iter().map(|pad| relief_void(x, pad)).collect();
    let corners = |s: &Shape| {
        let bb = s.bbox();
        [bb.min, bb.max]
    };
    let rings = x
        .cutouts
        .iter()
        .chain(&x.keepouts)
        .chain([&x.board, &x.outline]);
    let shapes = x.blocked.iter().chain(&voids);
    let f = Frame::over(rings.flatten().copied().chain(shapes.flat_map(corners)));

    // The board part of the zone.
    let one = |ring: &[Point]| vec![f.ring(ring)];
    let mut area = f.overlay(
        &one(&x.outline),
        &[],
        OverlayRule::Subject,
        FillRule::EvenOdd,
    );
    if x.board.len() >= 3 {
        let zone: Vec<Ring> = area.into_iter().flatten().collect();
        area = f.overlay(
            &zone,
            &one(&x.board),
            OverlayRule::Intersect,
            FillRule::EvenOdd,
        );
    }
    // Minus everything it keeps away from, each grown by half the narrowest copper more.
    let half = x.min_track_width.max(0) as f64 / 2.0;
    let more = half + MARGIN * f.unit as f64;
    let mut cut: Vec<Ring> = vec![];
    f.grow_edge(&x.outline, more, &mut cut);
    if x.board.len() >= 3 {
        f.grow_edge(&x.board, x.edge.max(0.0) + more, &mut cut);
    }
    for c in &x.cutouts {
        f.grow(&Core::Polygon(c.clone()), x.edge.max(0.0) + more, &mut cut);
    }
    for k in &x.keepouts {
        f.grow(&Core::Polygon(k.clone()), more, &mut cut);
    }
    for s in x.blocked.iter().chain(&voids) {
        f.grow(&s.core, s.radius + more, &mut cut);
    }
    let zone: Vec<Ring> = area.into_iter().flatten().collect();
    let thin = f.overlay(&zone, &cut, OverlayRule::Difference, FillRule::NonZero);
    let mut copper = f.widen(thin, half);

    let around = pieces(&f, &copper);
    let (reliefs, spokes) = reliefs(x, &pads, &Edges::new(&around));
    if !spokes.is_empty() {
        let mut all: Vec<Ring> = copper.into_iter().flatten().collect();
        all.extend(spokes.iter().map(|s| f.ring(&s.ring)));
        copper = f.overlay(&all, &[], OverlayRule::Subject, FillRule::NonZero);
    }
    let mut pieces = pieces(&f, &copper);
    let mut edges = Edges::new(&pieces);
    let mut removed = 0;
    if x.finished {
        let own = x.own.iter().flat_map(|o| edges.touching(&o.shape));
        let live: BTreeSet<usize> = own.collect();
        if live.len() < pieces.len() {
            removed = (pieces.len() - live.len()) as u32;
            let mut k = 0;
            pieces.retain(|_| {
                k += 1;
                live.contains(&(k - 1))
            });
            edges = Edges::new(&pieces);
        }
    }
    Pour {
        pieces,
        edges,
        removed,
        reliefs,
        spokes: spokes.into_iter().map(|s| s.line).collect(),
    }
}

fn pieces(f: &Frame, shapes: &[Vec<Ring>]) -> Vec<Piece> {
    let ring = |r: &Ring| -> Vec<Point> { r.iter().map(|d| f.point(*d)).collect() };
    let piece = |s: &Vec<Ring>| {
        let (outer, holes) = s.split_first()?;
        Some(Piece {
            outer: ring(outer),
            holes: holes.iter().map(ring).collect(),
        })
    };
    shapes.iter().filter_map(piece).collect()
}
