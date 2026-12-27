//! PCB copper model: exact shapes for pads, tracks and vias, shape-to-shape distance,
//! rasterised zone fill and physical copper connectivity.

use crate::clearance;
use crate::fill::{Filler, Piece};
use crate::fill_view::rects_of;
use crate::spatial::CopperIndex;
use eak_core::geom::{
    point_in_polygon, point_segment_distance, polygon_area2, segment_segment_distance,
};
use eak_core::{
    Constraints, CopperLayer, Id, Nm, ObjectClass, PadKind, PadShape, Point, Project, Rect,
    Rotation, Zone,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Core geometry of a copper shape; the final shape is the core inflated by `radius`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Core {
    Segment(Point, Point),
    Polygon(Vec<Point>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shape {
    pub core: Core,
    pub radius: f64,
}

impl Shape {
    pub fn bbox(&self) -> Rect {
        let pts: Vec<Point> = match &self.core {
            Core::Segment(a, b) => vec![*a, *b],
            Core::Polygon(p) => p.clone(),
        };
        Rect::from_points(&pts)
            .unwrap_or(Rect {
                min: Point::default(),
                max: Point::default(),
            })
            .inflate(self.radius.ceil() as Nm)
    }
    pub fn contains(&self, p: Point) -> bool {
        match &self.core {
            Core::Segment(a, b) => point_segment_distance(p, *a, *b) <= self.radius,
            Core::Polygon(poly) => {
                point_in_polygon(p, poly) || poly_boundary_dist(p, poly) <= self.radius
            }
        }
    }
}

pub(crate) fn poly_boundary_dist(p: Point, poly: &[Point]) -> f64 {
    let mut best = f64::INFINITY;
    for i in 0..poly.len() {
        best = best.min(point_segment_distance(
            p,
            poly[i],
            poly[(i + 1) % poly.len()],
        ));
    }
    best
}

pub(crate) fn core_distance(a: &Core, b: &Core) -> f64 {
    match (a, b) {
        (Core::Segment(a1, a2), Core::Segment(b1, b2)) => {
            segment_segment_distance(*a1, *a2, *b1, *b2)
        }
        (Core::Segment(s1, s2), Core::Polygon(poly))
        | (Core::Polygon(poly), Core::Segment(s1, s2)) => {
            if point_in_polygon(*s1, poly) || point_in_polygon(*s2, poly) {
                return 0.0;
            }
            let mut best = f64::INFINITY;
            for i in 0..poly.len() {
                best = best.min(segment_segment_distance(
                    *s1,
                    *s2,
                    poly[i],
                    poly[(i + 1) % poly.len()],
                ));
            }
            best
        }
        (Core::Polygon(p1), Core::Polygon(p2)) => {
            if p1.iter().any(|v| point_in_polygon(*v, p2))
                || p2.iter().any(|v| point_in_polygon(*v, p1))
            {
                return 0.0;
            }
            let mut best = f64::INFINITY;
            for i in 0..p1.len() {
                for j in 0..p2.len() {
                    best = best.min(segment_segment_distance(
                        p1[i],
                        p1[(i + 1) % p1.len()],
                        p2[j],
                        p2[(j + 1) % p2.len()],
                    ));
                }
            }
            best
        }
    }
}

/// Edge-to-edge distance between two shapes (≤ 0 means touching/overlapping).
pub fn distance(a: &Shape, b: &Shape) -> f64 {
    core_distance(&a.core, &b.core) - a.radius - b.radius
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Pad,
    Track,
    Via,
    Zone,
}

/// One piece of copper on one layer.
#[derive(Debug, Clone, Serialize)]
pub struct CopperItem {
    pub kind: ItemKind,
    /// Owning object id (footprint id for pads, track/via/zone id otherwise).
    pub object_id: Id,
    /// Pad number for pads.
    pub sub: String,
    pub layer: CopperLayer,
    pub net: String,
    pub shape: Shape,
}

impl CopperItem {
    pub fn label(&self) -> String {
        match self.kind {
            ItemKind::Pad => format!("pad {}.{}", self.object_id, self.sub),
            ItemKind::Track => format!("track {}", self.object_id),
            ItemKind::Via => format!("via {}", self.object_id),
            ItemKind::Zone => format!("zone {}", self.object_id),
        }
    }
}

pub fn pad_shape(center: Point, rot: Rotation, shape: PadShape, sx: Nm, sy: Nm) -> Shape {
    let (w, h) = rot.apply_size(sx, sy);
    match shape {
        PadShape::Circle => Shape {
            core: Core::Segment(center, center),
            radius: w.min(h) as f64 / 2.0,
        },
        PadShape::Oval => {
            let r = w.min(h) as f64 / 2.0;
            let (dx, dy) = if w >= h {
                ((w - h) / 2, 0)
            } else {
                (0, (h - w) / 2)
            };
            Shape {
                core: Core::Segment(
                    Point::new(center.x - dx, center.y - dy),
                    Point::new(center.x + dx, center.y + dy),
                ),
                radius: r,
            }
        }
        PadShape::Rect => {
            let r = Rect::centered(center, w, h);
            Shape {
                core: Core::Polygon(vec![
                    r.min,
                    Point::new(r.max.x, r.min.y),
                    r.max,
                    Point::new(r.min.x, r.max.y),
                ]),
                radius: 0.0,
            }
        }
    }
}

/// The bare (non-plated) holes as netless obstacles, one per hole and copper layer, and the screw
/// heads on holes without a net, on the outer layers. They are not copper: only code that places
/// copper or vias uses them (ADR-0079).
pub fn hole_obstacles(p: &Project) -> Vec<CopperItem> {
    let layers = p.pcb.board.stackup.layer_ids();
    let mut out = Vec::new();
    for h in crate::board::holes(p).iter().filter(|h| !h.plated) {
        for &layer in &layers {
            out.push(CopperItem {
                kind: ItemKind::Pad,
                object_id: h.object_id.clone(),
                sub: h.pad.clone(),
                layer,
                net: String::new(),
                shape: h.shape(),
            });
        }
    }
    for h in crate::hardware::on_board(p)
        .iter()
        .filter(|h| h.net.is_empty())
    {
        let Some(d) = h.keepout else { continue };
        // New copper keeps at least the minimum clearance to an obstacle: together the keep-out.
        let radius = (d / 2 - p.constraints.min_clearance) as f64;
        for layer in [CopperLayer::Top, CopperLayer::Bottom] {
            out.push(CopperItem {
                kind: ItemKind::Pad,
                object_id: h.footprint_id.clone(),
                sub: "screw head".into(),
                layer,
                net: String::new(),
                shape: Shape {
                    core: Core::Segment(h.center, h.center),
                    radius: radius.max(0.0),
                },
            });
        }
    }
    out
}

/// Everything new copper must stay clear of: [`items`] and [`hole_obstacles`].
pub fn obstacles(p: &Project) -> Vec<CopperItem> {
    let mut out = items(p);
    out.extend(hole_obstacles(p));
    out
}

/// Every copper item of the design except zones (zones are handled via their fill).
pub fn items(p: &Project) -> Vec<CopperItem> {
    let mut out = Vec::new();
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for pad in def.footprint.pads.iter().filter(|x| x.has_copper()) {
            let c = p.pad_position(fp, pad);
            let shape = pad_shape(c, fp.rotation, pad.shape, pad.size_x, pad.size_y);
            let net = fp.pad_nets.get(&pad.number).cloned().unwrap_or_default();
            let layers: Vec<CopperLayer> = match pad.kind {
                PadKind::Tht => p.pcb.board.stackup.layer_ids(),
                PadKind::Smd => vec![pad.side_on(fp.side).copper()],
            };
            for layer in layers {
                out.push(CopperItem {
                    kind: ItemKind::Pad,
                    object_id: fp.id.clone(),
                    sub: pad.number.clone(),
                    layer,
                    net: net.clone(),
                    shape: shape.clone(),
                });
            }
        }
    }
    // An arc track (schema v4) is its flattened centre line: one segment item per chord, all
    // with the track's id, so connectivity treats them as one conductor.
    for t in p.pcb.tracks.values() {
        for w in t.path().windows(2) {
            out.push(CopperItem {
                kind: ItemKind::Track,
                object_id: t.id.clone(),
                sub: String::new(),
                layer: t.layer,
                net: t.net.clone(),
                shape: Shape {
                    core: Core::Segment(w[0], w[1]),
                    radius: t.width as f64 / 2.0,
                },
            });
        }
    }
    for v in p.pcb.vias.values() {
        for layer in v.layers(&p.pcb.board.stackup) {
            out.push(CopperItem {
                kind: ItemKind::Via,
                object_id: v.id.clone(),
                sub: String::new(),
                layer,
                net: v.net.clone(),
                shape: Shape {
                    core: Core::Segment(v.position, v.position),
                    radius: v.diameter as f64 / 2.0,
                },
            });
        }
    }
    out
}

/// Rasterised zone fill: zone polygon minus (other-net copper and higher-priority zones of other
/// nets, inflated by clearance), with thermal reliefs around same-net pads (a copper-free gap
/// bridged by up to four spokes).
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneFill {
    pub zone_id: Id,
    pub layer: CopperLayer,
    pub net: String,
    pub origin: Point,
    pub pitch: Nm,
    pub cols: usize,
    pub rows: usize,
    /// Island index per cell (0 = empty, k = island k).
    pub cells: Vec<u32>,
    pub islands: u32,
    /// Islands dropped as dead copper: they touched no copper of the zone net on their layer
    /// (DESK `copper_fill` / KiCad "remove islands"). Not part of `cells` or `islands`.
    pub removed_islands: u32,
    /// One entry per same-net pad on this layer that the zone surrounds or reaches.
    pub reliefs: Vec<ThermalRelief>,
    /// The same copper as polygons with holes, computed from the obstacles themselves and not from
    /// `cells` (ADR-0136).
    pub pieces: Vec<Piece>,
}

impl ZoneFill {
    pub fn cell_center(&self, c: usize, r: usize) -> Point {
        Point::new(
            self.origin.x + c as Nm * self.pitch + self.pitch / 2,
            self.origin.y + r as Nm * self.pitch + self.pitch / 2,
        )
    }
    /// Islands touched by a shape on the same layer.
    pub fn islands_touching(&self, s: &Shape) -> BTreeSet<u32> {
        self.cells_under(s)
            .into_iter()
            .map(|i| self.cells[i])
            .collect()
    }
    /// Filled cells whose centre lies in a shape on the same layer.
    pub fn cells_under(&self, s: &Shape) -> Vec<usize> {
        let mut out = vec![];
        let bb = s.bbox();
        let c0 = ((bb.min.x - self.origin.x) / self.pitch).max(0) as usize;
        let r0 = ((bb.min.y - self.origin.y) / self.pitch).max(0) as usize;
        // A shape left of the raster or below it covers no cell; without the bound its negative
        // column would wrap round to the last one and every cell would be looked at.
        let c1 = ((((bb.max.x - self.origin.x) / self.pitch).max(-1) + 1) as usize).min(self.cols);
        let r1 = ((((bb.max.y - self.origin.y) / self.pitch).max(-1) + 1) as usize).min(self.rows);
        for r in r0..r1 {
            for c in c0..c1 {
                let i = r * self.cols + c;
                if self.cells[i] != 0 && s.contains(self.cell_center(c, r)) {
                    out.push(i);
                }
            }
        }
        out
    }
    /// Distance of every filled cell to the nearest empty one, in fifths of the pitch (5 beside an
    /// edge). Steps count 5 straight and 7 diagonally, within a few percent of the true distance.
    pub fn depths(&self) -> Vec<u32> {
        let (w, h) = (self.cols as i64, self.rows as i64);
        let mut d: Vec<u32> = self
            .cells
            .iter()
            .map(|k| if *k == 0 { 0 } else { u32::MAX })
            .collect();
        let mut pass = |order: &mut dyn Iterator<Item = i64>, steps: [(i64, i64, u32); 4]| {
            for i in order {
                let (c, r) = (i % w, i / w);
                let mut best = d[i as usize];
                for (dx, dy, step) in steps {
                    let (x, y) = (c + dx, r + dy);
                    let inside = x >= 0 && y >= 0 && x < w && y < h;
                    let there = if inside { d[(y * w + x) as usize] } else { 0 };
                    best = best.min(there.saturating_add(step));
                }
                if d[i as usize] != 0 {
                    d[i as usize] = best;
                }
            }
        };
        pass(
            &mut (0..w * h),
            [(-1, 0, 5), (0, -1, 5), (-1, -1, 7), (1, -1, 7)],
        );
        pass(
            &mut (0..w * h).rev(),
            [(1, 0, 5), (0, 1, 5), (1, 1, 7), (-1, 1, 7)],
        );
        d
    }
    pub fn filled_area_mm2(&self) -> f64 {
        let n = self.cells.iter().filter(|&&k| k != 0).count() as f64;
        n * (self.pitch as f64 / 1e6).powi(2)
    }
    /// The raster's extent: every filled cell lies inside it.
    pub fn bbox(&self) -> Rect {
        let (w, h) = (self.cols as Nm * self.pitch, self.rows as Nm * self.pitch);
        Rect {
            min: self.origin,
            max: Point::new(self.origin.x + w, self.origin.y + h),
        }
    }
}

/// Zone priority (ADR-0070): whether `a` keeps its copper where it overlaps `b`, a zone of
/// another net on the same layer. The zone with the smaller outline area wins, so an island drawn
/// inside a plane is cut out of the plane; equal areas go to the net name, then the zone id.
/// A strict total order, so exactly one of two zones yields.
pub fn zone_outranks(a: &Zone, b: &Zone) -> bool {
    let area = |z: &Zone| polygon_area2(&z.outline).unsigned_abs();
    (area(a), &a.net, &a.id) < (area(b), &b.net, &b.id)
}

/// The clearance (nm) kept between the fills of two zones of different nets on one layer: the
/// largest of the DRC-002 rule between the nets, both zones' own clearances and the zone / zone
/// clearance-matrix cell. The fill keeps it and DRC-032 checks it.
pub fn zone_clearance(c: &Constraints, a: &Zone, b: &Zone) -> f64 {
    let own = a.clearance.max(b.clearance);
    let cell = c
        .matrix_cell(ObjectClass::Zone, ObjectClass::Zone)
        .unwrap_or(0);
    clearance::required(c, &a.net, &b.net, a.layer).max(own.max(cell) as f64)
}

/// Clearance-matrix class of a copper item (Phase 1 C5): pads are SMD or TH by their footprint
/// pad; a pad whose footprint or pad definition is missing counts as SMD.
pub fn object_class(p: &Project, it: &CopperItem) -> ObjectClass {
    match it.kind {
        ItemKind::Track => ObjectClass::Track,
        ItemKind::Via => ObjectClass::Via,
        ItemKind::Zone => ObjectClass::Zone,
        ItemKind::Pad => {
            let fp = p.pcb.footprints.get(&it.object_id);
            let def = fp.and_then(|fp| p.library.get(&fp.component_id));
            let pad = def.and_then(|d| d.footprint.pads.iter().find(|x| x.number == it.sub));
            if pad.is_some_and(|x| x.kind == PadKind::Tht) {
                ObjectClass::ThPad
            } else {
                ObjectClass::SmdPad
            }
        }
    }
}

/// The clearance (nm) between the fill of `z` and copper of another net: the larger of the
/// DRC-002 rule (net classes, net-pair rule, voltage and insulation, clearance-matrix cell) and
/// the zone's own clearance. The fill keeps it and DRC-002 checks it.
pub fn item_clearance(c: &Constraints, z: &Zone, net: &str, class: ObjectClass) -> f64 {
    clearance::between(
        c,
        (z.net.as_str(), ObjectClass::Zone),
        (net, class),
        z.layer,
    )
    .max(z.clearance as f64)
}

/// The smallest gap (nm) between the filled copper of two fills on one layer and the middle of
/// that gap, or `None` when it is more than `limit`. 0 = the copper touches or overlaps. Measured
/// between the filled cells themselves, which are what the Gerber writer emits.
pub fn fill_gap(a: &ZoneFill, b: &ZoneFill, limit: f64) -> Option<(f64, Point)> {
    let reach = limit.max(0.0).ceil() as Nm;
    if a.layer != b.layer || !a.bbox().inflate(reach + 1).intersects(&b.bbox()) {
        return None;
    }
    rects_gap((a, &rects_of(a)), (b, &rects_of(b)), limit)
}

/// [`fill_gap`] with the rectangles of both fills (`fill_view::rects_of`) at hand.
pub fn rects_gap(
    (a, rects_a): (&ZoneFill, &[[Nm; 4]]),
    (b, rects_b): (&ZoneFill, &[[Nm; 4]]),
    limit: f64,
) -> Option<(f64, Point)> {
    let reach = limit.max(0.0).ceil() as Nm;
    if a.layer != b.layer || !a.bbox().inflate(reach + 1).intersects(&b.bbox()) {
        return None;
    }
    // Rectangles of `f` within reach of `other`, sorted by their first row.
    let near = |rects: &[[Nm; 4]], other: &ZoneFill| {
        let bb = other.bbox().inflate(reach);
        let close = |r: &&[Nm; 4]| {
            r[0] <= bb.max.x && r[2] >= bb.min.x && r[1] <= bb.max.y && r[3] >= bb.min.y
        };
        let mut rects: Vec<[Nm; 4]> = rects.iter().filter(close).copied().collect();
        rects.sort_by_key(|r| r[1]);
        rects
    };
    let (ra, rb) = (near(rects_a, b), near(rects_b, a));
    let mut best: Option<(f64, Point)> = None;
    let mut first = 0;
    for r in &ra {
        while first < rb.len() && rb[first][3] + reach < r[1] {
            first += 1;
        }
        for q in &rb[first..] {
            if q[1] > r[3] + reach {
                break;
            }
            let dx = (q[0] - r[2]).max(r[0] - q[2]).max(0);
            let dy = (q[1] - r[3]).max(r[1] - q[3]).max(0);
            let d = (dx as f64).hypot(dy as f64);
            if d > limit || best.is_some_and(|(g, _)| d >= g) {
                continue;
            }
            let mid = |k: usize| (r[k].max(q[k]) + r[k + 2].min(q[k + 2])) / 2;
            best = Some((d, Point::new(mid(0), mid(1))));
            if dx == 0 && dy == 0 {
                return best;
            }
        }
    }
    best
}

pub const ZONE_FILL_PITCH: Nm = 100_000; // 0.1 mm
pub const MAX_ZONE_CELLS: usize = 250_000;

/// Adaptive raster pitch: uses `ZONE_FILL_PITCH` (0.1 mm) on normal boards and scales up
/// smoothly on large boards so each zone stays within `MAX_ZONE_CELLS`.
pub fn adaptive_fill_pitch(bb: &Rect) -> Nm {
    let cols_base = (bb.width() / ZONE_FILL_PITCH) as u128 + 1;
    let rows_base = (bb.height() / ZONE_FILL_PITCH) as u128 + 1;
    if cols_base.saturating_mul(rows_base) <= MAX_ZONE_CELLS as u128 {
        return ZONE_FILL_PITCH;
    }
    let area = (bb.width().max(1) as f64) * (bb.height().max(1) as f64);
    let raw = (area / MAX_ZONE_CELLS as f64).sqrt();
    let step = 50_000.0;
    ((raw / step).ceil() as Nm).max(2) * 50_000
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReliefMode {
    Thermal,
    Solid,
}

/// Thermal-relief geometry applied to same-net pads inside a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReliefRule {
    /// Copper-free ring kept between the pad and the surrounding fill.
    pub gap: Nm,
    /// Nominal width of each spoke.
    pub spoke_width: Nm,
    /// Thermal-relief vs solid direct connection.
    pub mode: ReliefMode,
}

/// Relief parameters used for zone `z`.
pub fn relief_rule(p: &Project, z: &Zone) -> ReliefRule {
    let c = &p.constraints;
    ReliefRule {
        gap: z.clearance.max(0),
        spoke_width: c.class_for(&z.net).track_width.max(c.min_track_width),
        mode: ReliefMode::Thermal,
    }
}

/// Per-zone / per-pad configurable relief rule.
pub fn relief_rule_with_mode(p: &Project, z: &Zone, mode: ReliefMode) -> ReliefRule {
    let mut r = relief_rule(p, z);
    r.mode = mode;
    r
}

/// Spoke directions, in order +X, +Y, -X, -Y.
pub const SPOKE_DIRS: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
/// 45-degree diagonal fallback spoke directions when cardinal spokes are blocked.
pub const DIAG_SPOKE_DIRS: [(i64, i64); 4] = [(1, 1), (-1, 1), (-1, -1), (1, -1)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spoke {
    pub dir: (i64, i64),
    /// True when the spoke's copper runs unbroken from the pad across the gap into zone fill.
    pub connected: bool,
    /// Narrowest copper width of the spoke across the gap as filled on the raster
    /// (0 when not connected).
    pub width: Nm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThermalRelief {
    pub footprint_id: Id,
    pub pad: String,
    pub center: Point,
    pub spokes: Vec<Spoke>,
}

impl ThermalRelief {
    pub fn connected_spokes(&self) -> usize {
        self.spokes.iter().filter(|s| s.connected).count()
    }
    /// Total copper width of the connected spokes.
    pub fn connected_width(&self) -> Nm {
        self.spokes
            .iter()
            .filter(|s| s.connected)
            .map(|s| s.width)
            .sum()
    }
}

pub(crate) fn core_center(core: &Core) -> Point {
    match core {
        Core::Segment(a, b) => Point::new((a.x + b.x) / 2, (a.y + b.y) / 2),
        Core::Polygon(poly) => Rect::from_points(poly)
            .map(|r| r.center())
            .unwrap_or_default(),
    }
}

/// Zone fill as fabricated: the raw fill with dead islands removed (`remove_dead_islands`).
/// For more than one zone use [`fill_zones`].
pub fn fill_zone(p: &Project, zone_id: &str, copper: &[CopperItem]) -> Option<ZoneFill> {
    p.pcb.zones.get(zone_id)?;
    Filler::new(p, copper).fill(zone_id)
}

/// The fills of every zone with a usable outline, in zone-id order.
pub fn fill_zones(p: &Project, copper: &[CopperItem]) -> Vec<ZoneFill> {
    if p.pcb.zones.is_empty() {
        return vec![];
    }
    Filler::new(p, copper).fills()
}

/// Zone fill before dead-island removal (`removed_islands` is 0). Stitching uses it to find the
/// islands that a via could still anchor.
pub fn fill_zone_raw(p: &Project, zone_id: &str, copper: &[CopperItem]) -> Option<ZoneFill> {
    let z = p.pcb.zones.get(zone_id)?;
    fill_zone_raw_with_relief(p, zone_id, copper, relief_rule(p, z))
}

/// Zone fill with explicit per-zone/per-pad relief rule (thermal or solid-connect).
pub fn fill_zone_raw_with_relief(
    p: &Project,
    zone_id: &str,
    copper: &[CopperItem],
    rule: ReliefRule,
) -> Option<ZoneFill> {
    let z = p.pcb.zones.get(zone_id)?;
    Filler::new(p, copper).raw_with(z, rule)
}

/// Empty the cells of a fill that lie in copper narrower than `min_width`, the narrowest track the
/// board may have: a fab may etch such a sliver away, so it neither connects nor is drawn. A cell
/// stays when a filled square of that width covers it. Widths count in whole cells, as
/// `trace_spoke` measures the spokes; a raster coarser than `min_width` keeps everything.
pub(crate) fn drop_slivers(cells: &mut [u32], cols: usize, rows: usize, min_width: Nm, pitch: Nm) {
    let k = ((min_width + pitch - 1) / pitch).max(1) as usize;
    if k == 1 {
        return;
    }
    let mut keep = vec![false; cells.len()];
    for r in 0..(rows + 1).saturating_sub(k) {
        for c in 0..(cols + 1).saturating_sub(k) {
            let square = || (r..r + k).flat_map(move |y| (c..c + k).map(move |x| y * cols + x));
            if square().all(|i| cells[i] != 0) {
                square().for_each(|i| keep[i] = true);
            }
        }
    }
    for (cell, keep) in cells.iter_mut().zip(keep) {
        if !keep {
            *cell = 0;
        }
    }
}

/// Drop islands that touch no copper (pad, track or via) of the zone net on the zone layer and
/// renumber the rest. Such copper carries no current and only adds antennas and sliver risk;
/// DESK removes it after every fill (`desk/copper_fill.py`), as KiCad does with "remove islands".
/// `own` is the copper of the zone net on its layer.
pub(crate) fn remove_dead_islands<'a>(fill: &mut ZoneFill, own: impl Iterator<Item = &'a Shape>) {
    let mut anchored = BTreeSet::new();
    for shape in own {
        anchored.extend(fill.islands_touching(shape));
    }
    if anchored.len() == fill.islands as usize {
        return;
    }
    let mut remap = vec![0u32; fill.islands as usize + 1];
    let mut kept = 0u32;
    for old in 1..=fill.islands {
        if anchored.contains(&old) {
            kept += 1;
            remap[old as usize] = kept;
        }
    }
    for c in fill.cells.iter_mut() {
        *c = remap[*c as usize];
    }
    fill.removed_islands = fill.islands - kept;
    fill.islands = kept;
}

/// Result of physical connectivity analysis.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Connectivity {
    /// For each net: number of physically separate copper groups containing its pads
    /// (1 = fully connected, >1 = unrouted connections remain).
    pub net_groups: BTreeMap<String, usize>,
    /// Pairs of different nets whose copper touches (shorts): (net a, net b, item a, item b).
    pub shorts: Vec<(String, String, String, String)>,
    /// Ratsnest: unrouted pad-to-pad connections per net (from, to) in nm.
    pub ratsnest: Vec<(String, Point, Point)>,
}

struct Dsu(Vec<usize>);
impl Dsu {
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.0[r] != r {
            r = self.0[r];
        }
        self.0[x] = r;
        r
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.0[ra] = rb;
        }
    }
}

pub fn analyse(p: &Project) -> Connectivity {
    let items = items(p);
    let fills = fill_zones(p, &items);
    analyse_with(&items, &fills)
}

/// Connectivity of `items` joined through the zone `fills` built from them.
pub fn analyse_with(items: &[CopperItem], fills: &[ZoneFill]) -> Connectivity {
    analyse_among(items, fills, &|_| true)
}

/// The same, counting and joining only the pads whose centre is `wanted`.
pub(crate) fn analyse_among(
    items: &[CopperItem],
    fills: &[ZoneFill],
    wanted: &dyn Fn(Point) -> bool,
) -> Connectivity {
    // Node layout: items, then one node per (fill, island).
    let mut island_node: BTreeMap<(usize, u32), usize> = BTreeMap::new();
    let mut n = items.len();
    for (fi, f) in fills.iter().enumerate() {
        for k in 1..=f.islands {
            island_node.insert((fi, k), n);
            n += 1;
        }
    }
    let mut dsu = Dsu((0..n).collect());
    let mut shorts = BTreeSet::new();
    // Same object across layers (THT pads, vias) is one conductor.
    let mut by_obj: BTreeMap<(ItemKind, &str, &str), usize> = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        let key = (it.kind, it.object_id.as_str(), it.sub.as_str());
        if let Some(&j) = by_obj.get(&key) {
            dsu.union(i, j);
        } else {
            by_obj.insert(key, i);
        }
    }
    // Geometric contact on the same layer (bounding-box prefilter).
    let index = CopperIndex::new(items);
    for (i, a) in items.iter().enumerate() {
        eak_core::budget::checkpoint();
        let window = a.shape.bbox().inflate(1);
        for j in index.near(a.layer, &window).into_iter().filter(|j| *j > i) {
            let b = &items[j];
            if a.kind == b.kind && a.object_id == b.object_id && a.sub == b.sub {
                continue;
            }
            if distance(&a.shape, &b.shape) <= 0.0 {
                if a.net != b.net && !a.net.is_empty() && !b.net.is_empty() {
                    let (x, y) = if a.net < b.net { (a, b) } else { (b, a) };
                    shorts.insert((x.net.clone(), y.net.clone(), x.label(), y.label()));
                } else {
                    dsu.union(i, j);
                }
            }
        }
    }
    // Zone islands connect same-net items they touch.
    for (fi, f) in fills.iter().enumerate() {
        for i in index.near(f.layer, &f.bbox().inflate(f.pitch)) {
            let it = &items[i];
            if it.net != f.net {
                continue;
            }
            for k in f.islands_touching(&it.shape) {
                dsu.union(i, island_node[&(fi, k)]);
            }
        }
    }
    // Fills of different nets that touch. `fill_zone` cuts them apart, so this only finds copper
    // that rule failed to separate.
    for (i, a) in fills.iter().enumerate() {
        for b in &fills[i + 1..] {
            if a.net == b.net || a.net.is_empty() || b.net.is_empty() {
                continue;
            }
            if fill_gap(a, b, 0.0).is_some() {
                let (x, y) = if a.net < b.net { (a, b) } else { (b, a) };
                shorts.insert((
                    x.net.clone(),
                    y.net.clone(),
                    format!("zone {}", x.zone_id),
                    format!("zone {}", y.zone_id),
                ));
            }
        }
    }
    // Count pad groups per net and compute ratsnest between groups (nearest pads).
    let mut net_pads: BTreeMap<String, Vec<(usize, Point)>> = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        if it.kind == ItemKind::Pad && !it.net.is_empty() {
            let c = core_center(&it.shape.core);
            if wanted(c) {
                net_pads.entry(it.net.clone()).or_default().push((i, c));
            }
        }
    }
    let mut conn = Connectivity {
        shorts: shorts.into_iter().collect(),
        ..Default::default()
    };
    for (net, pads) in &net_pads {
        let mut groups: BTreeMap<usize, Vec<Point>> = BTreeMap::new();
        for (i, c) in pads {
            let r = dsu.find(*i);
            groups.entry(r).or_default().push(*c);
        }
        conn.net_groups.insert(net.clone(), groups.len());
        // Prim over groups for a minimal ratsnest.
        // Groups and their pads in coordinate order, not item order: item order follows the
        // (random) object ids, and the first strict minimum below would pick different pad
        // pairs on ties, so the same board would route differently on every run.
        let mut gs: Vec<Vec<Point>> = groups.into_values().collect();
        gs.iter_mut().for_each(|g| g.sort());
        gs.sort();
        if gs.len() > 1 {
            // The shortest way from the tree to each group outside it, as (length, group of the
            // tree, from, to). Of equal lengths the lower group and the earlier pads win.
            let mut ways: Vec<Option<(f64, usize, Point, Point)>> = vec![None; gs.len()];
            let mut in_tree = vec![false; gs.len()];
            in_tree[0] = true;
            let mut last = 0;
            for _ in 1..gs.len() {
                for (b, gb) in gs.iter().enumerate().filter(|(b, _)| !in_tree[*b]) {
                    let mut best: Option<(f64, Point, Point)> = None;
                    for pa in &gs[last] {
                        for pb in gb {
                            let d = pa.dist(*pb);
                            if best.is_none_or(|x| d < x.0) {
                                best = Some((d, *pa, *pb));
                            }
                        }
                    }
                    let Some((d, pa, pb)) = best else { continue };
                    if ways[b].is_none_or(|w| d < w.0 || (d == w.0 && last < w.1)) {
                        ways[b] = Some((d, last, pa, pb));
                    }
                }
                let open = ways.iter().enumerate().filter(|(b, _)| !in_tree[*b]);
                let open = open.filter_map(|(b, w)| w.map(|w| (b, w)));
                let next = open.min_by(|(b, x), (c, y)| {
                    x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then(b.cmp(c))
                });
                let Some((b, (_, _, pa, pb))) = next else {
                    break;
                };
                in_tree[b] = true;
                last = b;
                conn.ratsnest.push((net.clone(), pa, pb));
            }
        }
    }
    conn
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{ClearanceCell, FootprintInstance, NetPairRule, Side, Track};

    /// A 20 × 20 mm board with a bottom GND zone and one single-pad THT footprint per entry
    /// of `pads` (1.7 mm square pad, 1.0 mm drill) on net GND.
    fn board(pads: &[Point], zone: &[Point]) -> Project {
        let mut p = Project::new("relief");
        let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
        def.footprint.pads.truncate(1);
        def.footprint.pads[0].position = Point::default();
        p.library.insert(def.id.clone(), def.clone());
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(20.0, 0.0),
            Point::mm(20.0, 20.0),
            Point::mm(0.0, 20.0),
        ];
        for (k, at) in pads.iter().enumerate() {
            let id = format!("fp{k}");
            p.pcb.footprints.insert(
                id.clone(),
                FootprintInstance {
                    id,
                    symbol_id: format!("sym{k}"),
                    component_id: def.id.clone(),
                    refdes: format!("J{}", k + 1),
                    position: *at,
                    rotation: Rotation::R0,
                    side: Side::Top,
                    pad_nets: [("1".to_string(), "GND".to_string())].into(),
                    locked: false,
                },
            );
        }
        p.pcb.zones.insert(
            "z".into(),
            Zone {
                id: "z".into(),
                layer: CopperLayer::Bottom,
                net: "GND".into(),
                outline: zone.to_vec(),
                clearance: 300_000,
            },
        );
        p
    }

    fn full_zone() -> Vec<Point> {
        vec![
            Point::mm(1.0, 1.0),
            Point::mm(19.0, 1.0),
            Point::mm(19.0, 19.0),
            Point::mm(1.0, 19.0),
        ]
    }

    fn fill(p: &Project) -> ZoneFill {
        fill_zone(p, "z", &items(p)).unwrap()
    }

    fn cell_at(f: &ZoneFill, pt: Point) -> u32 {
        let c = ((pt.x - f.origin.x) / f.pitch) as usize;
        let r = ((pt.y - f.origin.y) / f.pitch) as usize;
        f.cells[r * f.cols + c]
    }

    #[test]
    fn fill_keeps_clear_of_a_bare_slot_even_on_a_netless_zone() {
        let mut p = board(&[Point::mm(10.0, 10.0)], &full_zone());
        let id = p.pcb.footprints["fp0"].component_id.clone();
        let pad = &mut p.library.get_mut(&id).unwrap().footprint.pads[0];
        pad.plated = false;
        pad.drill = Some(1_000_000);
        pad.slot = Some(eak_core::Slot {
            length: 4_000_000,
            axis: eak_core::SlotAxis::X,
        });
        (pad.size_x, pad.size_y) = (4_000_000, 1_000_000);
        let fp = p.pcb.footprints.get_mut("fp0").unwrap();
        fp.pad_nets.clear();
        fp.rotation = Rotation::R90;
        // The slot has no copper, yet it is an obstacle on both layers.
        assert!(items(&p).is_empty());
        assert_eq!(obstacles(&p).len(), 2);
        for net in ["GND", ""] {
            p.pcb.zones.get_mut("z").unwrap().net = net.into();
            // Raw fill: nothing touches the pour, so the finished fill would drop it as dead.
            let f = fill_zone_raw(&p, "z", &items(&p)).unwrap();
            // Turned with the footprint, the slot runs from y = 8 to y = 12 mm.
            assert_eq!(cell_at(&f, Point::mm(10.05, 11.95)), 0);
            assert_eq!(cell_at(&f, Point::mm(10.05, 12.25)), 0);
            assert_ne!(cell_at(&f, Point::mm(11.55, 10.05)), 0);
            let slot = crate::board::holes(&p)[0].shape();
            for r in crate::fill_view::rects_of(&f) {
                let copper = Shape {
                    core: Core::Polygon(vec![
                        Point::new(r[0], r[1]),
                        Point::new(r[2], r[1]),
                        Point::new(r[2], r[3]),
                        Point::new(r[0], r[3]),
                    ]),
                    radius: 0.0,
                };
                assert!(distance(&slot, &copper) >= 300_000.0);
            }
        }
    }

    #[test]
    fn same_net_pad_gets_four_spokes_and_a_relief_gap() {
        let p = board(&[Point::mm(10.0, 10.0)], &full_zone());
        let f = fill(&p);
        let rule = relief_rule(&p, &p.pcb.zones["z"]);
        assert_eq!(f.reliefs.len(), 1);
        let rel = &f.reliefs[0];
        assert_eq!((rel.footprint_id.as_str(), rel.pad.as_str()), ("fp0", "1"));
        assert_eq!(rel.connected_spokes(), 4);
        for s in &rel.spokes {
            assert!(s.width >= rule.spoke_width, "{s:?}");
            assert!(s.width < rule.spoke_width + 2 * ZONE_FILL_PITCH, "{s:?}");
        }
        // The diagonal of the gap is copper-free; the spoke axis and outer fill are copper.
        assert_eq!(cell_at(&f, Point::mm(11.05, 11.05)), 0);
        assert_eq!(cell_at(&f, Point::mm(8.95, 8.95)), 0);
        assert_ne!(cell_at(&f, Point::mm(11.05, 10.0)), 0);
        assert_ne!(cell_at(&f, Point::mm(10.0, 8.95)), 0);
        assert_ne!(cell_at(&f, Point::mm(12.0, 12.0)), 0);
        // One island: the pad is joined to the pour through its spokes.
        assert_eq!(f.islands, 1);
        assert_eq!(f.islands_touching(&items(&p)[0].shape).len(), 1);
    }

    #[test]
    fn blocked_spoke_is_removed_and_connectivity_follows_the_spokes() {
        let mut p = board(&[Point::mm(10.0, 10.0), Point::mm(4.0, 10.0)], &full_zone());
        // An other-net track just past the +X relief gap of J1 blocks that spoke's landing.
        p.pcb.tracks.insert(
            "t".into(),
            Track {
                id: "t".into(),
                layer: CopperLayer::Bottom,
                width: 250_000,
                a: Point::mm(11.6, 8.5),
                b: Point::mm(11.6, 11.5),
                net: "SIG".into(),
                arc_deg: None,
            },
        );
        let f = fill(&p);
        let rel = f.reliefs.iter().find(|r| r.footprint_id == "fp0").unwrap();
        let conn: Vec<bool> = rel.spokes.iter().map(|s| s.connected).collect();
        assert_eq!(conn, vec![false, true, true, true]);
        assert_eq!(rel.spokes[0].width, 0);
        // No dangling stub is left in the gap of the removed spoke.
        assert_eq!(cell_at(&f, Point::mm(11.05, 10.0)), 0);
        // Both GND pads still join through the remaining spokes and the pour.
        assert_eq!(analyse(&p).net_groups["GND"], 1);
    }

    #[test]
    fn pad_without_landing_fill_has_no_connected_spokes() {
        // The zone ends left of the pad: no spoke can land, so the pad is not connected.
        let zone = vec![
            Point::mm(1.0, 1.0),
            Point::mm(8.0, 1.0),
            Point::mm(8.0, 19.0),
            Point::mm(1.0, 19.0),
        ];
        let p = board(&[Point::mm(10.0, 10.0), Point::mm(4.0, 10.0)], &zone);
        let f = fill(&p);
        assert!(f.reliefs.iter().all(|r| r.footprint_id != "fp0"));
        assert_eq!(analyse(&p).net_groups["GND"], 2);
        // Pads at a zone edge keep only the spokes that land in fill.
        let zone = vec![
            Point::mm(9.0, 9.6),
            Point::mm(19.0, 9.6),
            Point::mm(19.0, 10.4),
            Point::mm(9.0, 10.4),
        ];
        let p = board(&[Point::mm(10.0, 10.0)], &zone);
        let f = fill(&p);
        let conn: Vec<bool> = f.reliefs[0].spokes.iter().map(|s| s.connected).collect();
        assert_eq!(conn, vec![true, false, false, false]);
    }

    #[test]
    fn adaptive_fill_pitch_bounds_large_board_cells() {
        let big = Rect {
            min: Point::mm(0.0, 0.0),
            max: Point::mm(300.0, 300.0),
        };
        let p = adaptive_fill_pitch(&big);
        assert!(p > ZONE_FILL_PITCH);
        let cols = (big.width() / p) as usize + 1;
        let rows = (big.height() / p) as usize + 1;
        assert!(cols * rows <= MAX_ZONE_CELLS + 10_000);
    }

    #[test]
    fn diagonal_fallback_spokes_and_solid_connect_work() {
        let zone = vec![
            Point::mm(2.0, 2.0),
            Point::mm(18.0, 2.0),
            Point::mm(18.0, 18.0),
            Point::mm(2.0, 18.0),
        ];
        let mut p = board(&[Point::mm(10.0, 10.0)], &zone);
        // Block all 4 cardinal directions near the pad with SIG tracks, leaving diagonals open.
        for (i, (a, b)) in [
            (Point::mm(11.3, 9.7), Point::mm(11.3, 10.3)),
            (Point::mm(8.7, 9.7), Point::mm(8.7, 10.3)),
            (Point::mm(9.7, 11.3), Point::mm(10.3, 11.3)),
            (Point::mm(9.7, 8.7), Point::mm(10.3, 8.7)),
        ]
        .into_iter()
        .enumerate()
        {
            p.pcb.tracks.insert(
                format!("blk_{i}"),
                Track {
                    id: format!("blk_{i}"),
                    layer: CopperLayer::Bottom,
                    width: 200_000,
                    a,
                    b,
                    net: "SIG".into(),
                    arc_deg: None,
                },
            );
        }
        let f = fill(&p);
        let rel = f.reliefs.iter().find(|r| r.footprint_id == "fp0").unwrap();
        assert!(rel
            .spokes
            .iter()
            .any(|s| s.connected && s.dir.0 != 0 && s.dir.1 != 0));

        // Solid-connect mode produces no thermal void.
        let z = &p.pcb.zones["z"];
        let solid_rule = relief_rule_with_mode(&p, z, ReliefMode::Solid);
        let geo = crate::board::BoardGeometry::build(&p);
        let f_solid = fill_zone_raw_with_relief(&p, "z", &geo.copper, solid_rule).unwrap();
        assert!(f_solid.reliefs.is_empty());
    }

    /// The 20 × 20 mm board without zones or pads.
    fn bare() -> Project {
        let mut p = board(&[], &full_zone());
        p.pcb.zones.clear();
        p
    }

    /// Zone `id` from x0 to x1 (y 2 to 18 mm), with a short track of its net at `anchor` that
    /// keeps its fill from being dropped as dead copper.
    fn add_zone(p: &mut Project, id: &str, layer: CopperLayer, net: &str, x: [f64; 3]) {
        let [x0, x1, anchor] = x;
        p.pcb.zones.insert(
            id.into(),
            Zone {
                id: id.into(),
                layer,
                net: net.into(),
                outline: vec![
                    Point::mm(x0, 2.0),
                    Point::mm(x1, 2.0),
                    Point::mm(x1, 18.0),
                    Point::mm(x0, 18.0),
                ],
                clearance: 300_000,
            },
        );
        let t = format!("t_{id}");
        p.pcb.tracks.insert(
            t.clone(),
            Track {
                id: t,
                layer,
                width: 250_000,
                a: Point::mm(anchor, 9.0),
                b: Point::mm(anchor, 11.0),
                net: net.into(),
                arc_deg: None,
            },
        );
    }

    /// Fills of the board, in zone-id order.
    fn fills(p: &Project) -> Vec<ZoneFill> {
        crate::board::BoardGeometry::build(p).fills
    }

    /// Regression: overlapping zones of different nets were both filled over the overlap, a silent
    /// short in the Gerber.
    #[test]
    fn overlapping_zones_of_different_nets_are_cut_apart_by_the_clearance() {
        let mut p = bare();
        add_zone(&mut p, "a", CopperLayer::Bottom, "GND", [2.0, 12.0, 4.0]);
        add_zone(&mut p, "b", CopperLayer::Bottom, "PWR", [10.0, 19.0, 17.0]);
        let f = fills(&p);
        let (gap, at) = fill_gap(&f[0], &f[1], 1e6).expect("the zones are neighbours");
        assert!((300_000.0..=700_000.0).contains(&gap), "{gap}");
        assert!((9_000_000..=10_100_000).contains(&at.x), "{at:?}");
        assert!(fill_gap(&f[0], &f[1], 299_999.0).is_none());
        // The smaller zone keeps all its copper; the larger one yields.
        let mut alone = p.clone();
        alone.pcb.zones.remove("a");
        assert_eq!(f[1].cells, fills(&alone)[0].cells);
        assert_ne!(cell_at(&f[0], Point::mm(9.0, 10.0)), 0);
        assert_eq!(cell_at(&f[0], Point::mm(11.0, 10.0)), 0);
        assert!(analyse(&p).shorts.is_empty());
    }

    #[test]
    fn overlapping_zones_of_one_net_both_keep_their_copper() {
        let mut p = bare();
        add_zone(&mut p, "a", CopperLayer::Bottom, "GND", [2.0, 12.0, 4.0]);
        add_zone(&mut p, "b", CopperLayer::Bottom, "GND", [10.0, 19.0, 17.0]);
        let f = fills(&p);
        assert_eq!(fill_gap(&f[0], &f[1], 0.0).map(|g| g.0), Some(0.0));
        assert_ne!(cell_at(&f[0], Point::mm(11.0, 10.0)), 0);
        assert_ne!(cell_at(&f[1], Point::mm(11.0, 10.0)), 0);
        assert!(analyse(&p).shorts.is_empty());
    }

    /// A supply area drawn over an inner ground plane splits the plane with the clearance the
    /// rules ask for between the two nets.
    #[test]
    fn split_inner_plane_keeps_the_largest_applicable_clearance() {
        let mut p = bare();
        p.pcb.board.stackup = eak_core::Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", 4.5);
        let l = CopperLayer::Inner(1);
        add_zone(&mut p, "plane", l, "GND", [1.0, 19.0, 3.0]);
        add_zone(&mut p, "split", l, "PWR", [10.0, 18.0, 14.0]);
        let gap = |p: &Project| {
            let f = fills(p);
            assert!(f.iter().all(|f| f.islands > 0), "both nets keep copper");
            fill_gap(&f[0], &f[1], 5e6).unwrap().0
        };
        assert!(gap(&p) >= 300_000.0);
        p.constraints.net_pair_rules.push(NetPairRule {
            net_a: "GND".into(),
            net_b: "PWR".into(),
            clearance: 1_000_000,
        });
        assert!(gap(&p) >= 1_000_000.0);
        p.constraints.clearance_matrix.push(ClearanceCell {
            a: ObjectClass::Zone,
            b: ObjectClass::Zone,
            clearance: 1_500_000,
        });
        assert!(gap(&p) >= 1_500_000.0);
        assert!(analyse(&p).shorts.is_empty());
        // The same outlines on different layers do not affect each other.
        p.pcb.zones.get_mut("split").unwrap().layer = CopperLayer::Inner(2);
        let f = fills(&p);
        assert_ne!(cell_at(&f[0], Point::mm(14.0, 5.0)), 0);
    }

    #[test]
    fn zone_priority_is_a_strict_order() {
        let mut p = bare();
        add_zone(&mut p, "a", CopperLayer::Bottom, "PWR", [2.0, 12.0, 4.0]);
        add_zone(&mut p, "b", CopperLayer::Bottom, "GND", [8.0, 18.0, 16.0]);
        let (a, b) = (&p.pcb.zones["a"], &p.pcb.zones["b"]);
        // Equal areas: the net name decides, whatever the ids are.
        assert!(zone_outranks(b, a) && !zone_outranks(a, b));
        assert!(!zone_outranks(a, a));
        let f = fills(&p);
        assert!(fill_gap(&f[0], &f[1], 0.0).is_none());
    }

    #[test]
    fn touching_fills_of_different_nets_are_a_short() {
        let mut p = bare();
        add_zone(&mut p, "a", CopperLayer::Bottom, "GND", [2.0, 12.0, 4.0]);
        add_zone(&mut p, "b", CopperLayer::Bottom, "PWR", [10.0, 19.0, 17.0]);
        // Fill each zone as if the other did not exist, as before the priority rule.
        let alone = |other: &str| {
            let mut q = p.clone();
            q.pcb.zones.remove(other);
            fills(&q).remove(0)
        };
        let shorts = analyse_with(&[], &[alone("b"), alone("a")]).shorts;
        assert_eq!(shorts.len(), 1, "{shorts:?}");
        assert_eq!((shorts[0].0.as_str(), shorts[0].1.as_str()), ("GND", "PWR"));
        assert_eq!(shorts[0].2, "zone a");
    }
}
