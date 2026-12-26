//! The part of the DRC an edit is judged by at once (ADR-0123): shorts, clearance, board edge,
//! holes and drills, layers and vias, and connectivity. The full DRC runs the same functions, so a
//! finding of the fast tier is the finding the full report has, with the same id.
//!
//! Every rule takes a [`Focus`]: the whole board, or the objects an edit touched. With a focus a
//! rule looks at those objects and at what lies near them, found through a grid per layer. A pair
//! is looked at when either of its objects is in the focus.

use crate::drc::core_to_ring;
use crate::holes;
use crate::insulation::{FillRects, Need, Voltages};
use crate::report::{finding, Finding, Severity::*};
use eak_core::budget::{checkpoint, part};
use eak_core::geom::{point_in_polygon, point_segment_distance, polygon_self_intersects, to_mm};
use eak_core::{Id, Nm, ObjectClass, PadKind, Point, Project, Rect};
use eak_engineering::board::{not_placed, BoardGeometry};
use eak_engineering::copper::{self, distance, Connectivity, Core, ZoneFill};
use eak_engineering::insulation::Place;
use eak_engineering::spatial::CopperIndex;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

/// The rules of the fast tier.
pub const RULES: [&str; 15] = [
    "DRC-002", "DRC-003", "DRC-004", "DRC-005", "DRC-006", "DRC-009", "DRC-016", "DRC-018",
    "DRC-019", "DRC-032", "DRC-033", "DRC-034", "DRC-035", "DRC-036", "DRC-043",
];

/// The objects a rule looks at.
#[derive(Debug, Clone, Default)]
pub struct Focus {
    /// `None`: everything.
    only: Option<BTreeSet<Id>>,
    /// Where the copper an edit touched is and was, for a rule about groups of objects: a group is
    /// another one when a member that is gone stood in it. `None`: not known.
    near: Option<Vec<Rect>>,
}

impl Focus {
    pub fn all() -> Focus {
        Focus::default()
    }
    pub fn on(ids: BTreeSet<Id>) -> Focus {
        Focus {
            only: Some(ids),
            near: None,
        }
    }
    /// Whether anything in `area` can differ, as far as this focus knows.
    pub(crate) fn meets(&self, area: &Rect) -> bool {
        let near = self.near.as_ref();
        near.is_none_or(|boxes| boxes.iter().any(|b| b.touches(area)))
    }
    pub fn is_all(&self) -> bool {
        self.only.is_none()
    }
    pub fn has(&self, id: &str) -> bool {
        self.only.as_ref().is_none_or(|o| o.contains(id))
    }
}

/// The board as the fast rules read it: `geo` without the parts that are not placed.
pub(crate) struct Board<'a> {
    pub(crate) p: &'a Project,
    pub(crate) geo: &'a BoardGeometry,
    pub(crate) voltages: &'a Voltages,
    pub(crate) index: CopperIndex,
    pub(crate) boxes: Vec<Rect>,
    pub(crate) classes: Vec<ObjectClass>,
    /// Indices of the copper of each object.
    pub(crate) of: HashMap<&'a str, Vec<usize>>,
    /// The filled rectangles of each fill.
    pub(crate) rects: Vec<FillRects>,
}

fn mm(v: f64) -> String {
    format!("{:.3} mm", v / 1e6)
}

/// Order-independent id key for a pair of copper items.
fn pair_key(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a}|{b}")
    } else {
        format!("{b}|{a}")
    }
}

/// Approximate point of a gap or contact between two items: the centre of the overlap of
/// their bounding boxes, each grown by half the gap. Falls back to the midpoint of the
/// box centres when the grown boxes do not overlap.
fn gap_point(a: &Rect, b: &Rect, gap: f64) -> Point {
    let half = (gap.max(0.0) / 2.0).ceil() as i64;
    let (a, b) = (a.inflate(half), b.inflate(half));
    let (x0, y0) = (a.min.x.max(b.min.x), a.min.y.max(b.min.y));
    let (x1, y1) = (a.max.x.min(b.max.x), a.max.y.min(b.max.y));
    if x0 <= x1 && y0 <= y1 {
        Point::new((x0 + x1) / 2, (y0 + y1) / 2)
    } else {
        let (ca, cb) = (a.center(), b.center());
        Point::new((ca.x + cb.x) / 2, (ca.y + cb.y) / 2)
    }
}

impl<'a> Board<'a> {
    pub(crate) fn new(p: &'a Project, geo: &'a BoardGeometry, voltages: &'a Voltages) -> Board<'a> {
        let items = &geo.copper;
        let mut of: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, it) in items.iter().enumerate() {
            of.entry(it.object_id.as_str()).or_default().push(i);
        }
        Board {
            p,
            geo,
            voltages,
            index: CopperIndex::new(items),
            boxes: items.iter().map(|i| i.shape.bbox()).collect(),
            classes: items.iter().map(|i| copper::object_class(p, i)).collect(),
            of,
            rects: geo.fills.iter().map(FillRects::new).collect(),
        }
    }

    /// The copper in `focus`, ascending.
    fn focused(&self, focus: &Focus) -> Vec<usize> {
        match &focus.only {
            None => (0..self.geo.copper.len()).collect(),
            Some(ids) => {
                let all = ids.iter().filter_map(|id| self.of.get(id.as_str()));
                let mut out: Vec<usize> = all.flatten().copied().collect();
                out.sort_unstable();
                out
            }
        }
    }

    /// Pairs of copper of different nets and objects near each other, one of them in `focus`,
    /// from left to right as (left, right).
    fn pairs(&self, focus: &Focus) -> Vec<(usize, usize)> {
        let items = &self.geo.copper;
        let reach = eak_engineering::clearance::largest(&self.voltages.c);
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by_key(|&i| self.boxes[i].min.x);
        let mut rank = vec![0; items.len()];
        for (k, &i) in order.iter().enumerate() {
            rank[i] = k;
        }
        let mut out = vec![];
        for i in self.focused(focus) {
            let a = &items[i];
            for j in self.index.near(a.layer, &self.boxes[i].inflate(reach)) {
                let b = &items[j];
                // Of two objects in the focus each pair comes up twice.
                if j == i || (rank[j] < rank[i] && focus.has(&b.object_id)) {
                    continue;
                }
                if a.net == b.net && !a.net.is_empty() {
                    continue;
                }
                if a.kind == b.kind && a.object_id == b.object_id {
                    continue;
                }
                out.push((rank[i].min(rank[j]), rank[i].max(rank[j])));
            }
        }
        out.sort_unstable();
        out.into_iter().map(|(x, y)| (order[x], order[y])).collect()
    }
}

/// DRC-002 and DRC-003 between pads, tracks and vias. Places too close only at the highest voltage
/// an undeclared net may have go to `open`.
pub(crate) fn copper_pairs(b: &Board, focus: &Focus, f: &mut Vec<Finding>, open: &mut Vec<String>) {
    let (c, voltages, boxes) = (&b.p.constraints, b.voltages, &b.boxes);
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    // What the net classes and voltages ask between two nets.
    let mut needs: HashMap<(&str, &str, eak_core::CopperLayer), (Nm, Need)> = HashMap::new();
    for (i, j) in b.pairs(focus) {
        checkpoint();
        let (a, o) = (&b.geo.copper[i], &b.geo.copper[j]);
        let (class, need) = needs
            .entry((a.net.as_str(), o.net.as_str(), a.layer))
            .or_insert_with(|| {
                (
                    eak_engineering::clearance::class_clearance(c, &a.net, &o.net),
                    // The same rule the interactive router keeps (ADR-0044).
                    voltages.need(&a.net, &o.net, a.layer, Place::Apart),
                )
            });
        let mut req = c.min_clearance.max(*class) as f64;
        let mut basis = "net class".to_string();
        if let Some(s) = &need.firm {
            if s.straight_mm() * 1e6 > req {
                req = s.straight_mm() * 1e6;
                let (kind, volts) = (s.kind.label(), s.peak_v);
                basis = format!(
                    "{}, {kind} insulation for {volts:.0} V (unverified table)",
                    s.basis()
                );
            }
        }
        // Phase 1 C5 (ADR-0046): the clearance-matrix cell of the two object classes and the
        // net-pair rule of the two nets raise the requirement; the largest rule wins.
        if let Some(m) = c.matrix_cell(b.classes[i], b.classes[j]) {
            if m as f64 > req {
                req = m as f64;
                basis = format!(
                    "clearance matrix {} / {}",
                    b.classes[i].label(),
                    b.classes[j].label()
                );
            }
        }
        if let Some(m) = c.net_pair_clearance(&a.net, &o.net) {
            if m as f64 > req {
                req = m as f64;
                basis = format!("net pair rule {} / {}", a.net, o.net);
            }
        }
        let d = distance(&a.shape, &o.shape);
        let short = d <= 0.0 && !a.net.is_empty() && !o.net.is_empty();
        let bound = need
            .bound
            .as_ref()
            .filter(|s| d < s.straight_mm() * 1e6 - 1.0);
        if !short && d >= req - 1.0 && bound.is_none() {
            continue;
        }
        let (la, lb) = (a.label(), o.label());
        let id_key = pair_key(&la, &lb);
        let key = (la.clone(), lb.clone());
        if short {
            if reported.insert(key) {
                f.push(
                    finding(
                        "DRC-003",
                        Error,
                        format!(
                            "short: {} ({}) touches {} ({}) on {}",
                            la, a.net, lb, o.net, a.layer.name()
                        ),
                        vec![a.object_id.clone(), o.object_id.clone()],
                        Some(gap_point(&boxes[i], &boxes[j], 0.0)),
                    )
                    .key(&id_key)
                    .fix(format!(
                        "Move or reroute {la} or {lb} so that {} and {} no longer touch on {}, keeping at least {} between them; if they are meant to be one net, join them in the schematic.",
                        a.net,
                        o.net,
                        a.layer.name(),
                        mm(req)
                    )),
                );
            }
        } else if d < req - 1.0 && reported.insert(key) {
            f.push(
                finding(
                    "DRC-002",
                    Error,
                    format!(
                        "clearance {} between {} ({}) and {} ({}) on {} is below {} [{basis}]",
                        mm(d.max(0.0)),
                        la,
                        a.net,
                        lb,
                        o.net,
                        a.layer.name(),
                        mm(req)
                    ),
                    vec![a.object_id.clone(), o.object_id.clone()],
                    Some(gap_point(&boxes[i], &boxes[j], d)),
                )
                .key(&id_key)
                .mm_min(d.max(0.0) / 1e6, req / 1e6)
                .fix(format!(
                    "Move or reroute {la} or {lb} to open the gap to at least {} (requirement from {basis}), or narrow a track where its width rules allow.",
                    mm(req)
                )),
            );
        } else if let Some(s) = bound {
            // Too close only if an undeclared net has the highest voltage its supplies allow.
            let nets = voltages.undeclared([&a.net, &o.net]).join(" and ");
            open.push(format!(
                "{la} ({}) and {lb} ({}) are {} apart, less than the {} for up to {:.0} V: declare the voltage of {nets}",
                a.net,
                o.net,
                mm(d),
                mm(s.straight_mm() * 1e6),
                s.peak_v
            ));
        }
    }
}

/// Whether the board has an outline to measure against.
pub(crate) fn has_outline(geo: &BoardGeometry) -> bool {
    geo.outline.len() >= 3 && !polygon_self_intersects(&geo.outline)
}

/// DRC-009.
pub(crate) fn outline(b: &Board, f: &mut Vec<Finding>) {
    if !has_outline(b.geo) {
        f.push(
            finding(
                "DRC-009",
                Error,
                "board outline is missing or not a simple closed polygon",
                vec![],
                None,
            )
            .fix("Draw a closed board outline with at least three vertices whose edges do not cross."),
        );
    }
}

/// DRC-006: drills and annular rings.
pub(crate) fn drills(b: &Board, focus: &Focus, f: &mut Vec<Finding>) {
    let (p, c) = (b.p, &b.p.constraints);
    for v in p.pcb.vias.values().filter(|v| focus.has(&v.id)) {
        if v.drill < c.min_drill {
            f.push(
                finding(
                    "DRC-006",
                    Error,
                    format!(
                        "via drill {} below minimum {}",
                        mm(v.drill as f64),
                        mm(c.min_drill as f64)
                    ),
                    vec![v.id.clone()],
                    Some(v.position),
                )
                .key("drill")
                .mm_min(to_mm(v.drill), to_mm(c.min_drill))
                .fix(format!(
                    "Increase the drill of via {} to at least {} and grow its diameter to keep the annular ring.",
                    v.id,
                    mm(c.min_drill as f64)
                )),
            );
        }
        let ring = (v.diameter - v.drill) / 2;
        if ring < c.min_annular_ring {
            f.push(
                finding(
                    "DRC-006",
                    Error,
                    format!(
                        "via annular ring {} below minimum {}",
                        mm(ring as f64),
                        mm(c.min_annular_ring as f64)
                    ),
                    vec![v.id.clone()],
                    Some(v.position),
                )
                .key("ring")
                .mm_min(to_mm(ring), to_mm(c.min_annular_ring))
                .fix(format!(
                    "Increase the diameter of via {} to at least {} (drill + 2 x minimum ring), or reduce its drill if the drill rule allows.",
                    v.id,
                    mm((v.drill + 2 * c.min_annular_ring) as f64)
                )),
            );
        }
    }
    for fp in p.pcb.footprints.values().filter(|x| focus.has(&x.id)) {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for pad in def.footprint.pads.iter().filter(|p| p.kind == PadKind::Tht) {
            let Some(d) = pad.drill else { continue };
            let pos = p.pad_position(fp, pad);
            if d < c.min_drill {
                f.push(
                    finding(
                        "DRC-006",
                        Error,
                        format!(
                            "{} pad {} drill {} below minimum",
                            fp.refdes,
                            pad.number,
                            mm(d as f64)
                        ),
                        vec![fp.id.clone()],
                        Some(pos),
                    )
                    .key(&format!("pad:{}:drill", pad.number))
                    .mm_min(to_mm(d), to_mm(c.min_drill))
                    .fix(format!(
                        "Pad drills come from the footprint: use a footprint for {} whose pad {} drill is at least {}, or confirm the fabricator can drill {} and lower the rule.",
                        fp.refdes,
                        pad.number,
                        mm(c.min_drill as f64),
                        mm(d as f64)
                    )),
                );
            }
            // A non-plated hole has no ring to check.
            let Some(ring) = pad.annular_ring() else {
                continue;
            };
            if ring < c.min_annular_ring {
                f.push(
                    finding(
                        "DRC-006",
                        Error,
                        format!(
                            "{} pad {} annular ring {} below minimum",
                            fp.refdes,
                            pad.number,
                            mm(ring as f64)
                        ),
                        vec![fp.id.clone()],
                        Some(pos),
                    )
                    .key(&format!("pad:{}:ring", pad.number))
                    .mm_min(to_mm(ring), to_mm(c.min_annular_ring))
                    .fix(format!(
                        "Pad sizes come from the footprint: use a footprint for {} whose pad {} leaves at least {} of copper on every side of its hole.",
                        fp.refdes,
                        pad.number,
                        mm(c.min_annular_ring as f64)
                    )),
                );
            }
        }
    }
}

/// DRC-032: zone fills of different nets, measured between the filled cells the Gerber emits
/// (ADR-0070). The fill already keeps this distance, so a finding means that it failed to.
pub(crate) fn fill_pairs(board: &Board, focus: &Focus, f: &mut Vec<Finding>) {
    let (p, fills) = (board.p, &board.geo.fills);
    for (i, a) in fills.iter().enumerate() {
        checkpoint();
        for (j, b) in fills.iter().enumerate().skip(i + 1) {
            if a.layer != b.layer || a.net == b.net {
                continue;
            }
            if !focus.has(&a.zone_id) && !focus.has(&b.zone_id) {
                continue;
            }
            let (Some(za), Some(zb)) = (p.pcb.zones.get(&a.zone_id), p.pcb.zones.get(&b.zone_id))
            else {
                continue;
            };
            let req = copper::zone_clearance(&board.voltages.c, za, zb);
            let copper = ((a, &board.rects[i].all[..]), (b, &board.rects[j].all[..]));
            let limit = (req - 1.0).max(0.0);
            let Some((gap, at)) = copper::rects_gap(copper.0, copper.1, limit) else {
                continue;
            };
            let what = if gap <= 0.0 {
                "touches".to_string()
            } else {
                format!("is {} from", mm(gap))
            };
            f.push(
                finding(
                    "DRC-032",
                    Error,
                    format!(
                        "copper of zone {} ({}) {what} zone {} ({}) on {}; {} is required",
                        a.zone_id,
                        a.net,
                        b.zone_id,
                        b.net,
                        a.layer.name(),
                        mm(req)
                    ),
                    vec![a.zone_id.clone(), b.zone_id.clone()],
                    Some(at),
                )
                .mm_min(gap / 1e6, req / 1e6)
                .fix(format!(
                    "Redraw zone {} or {} so their outlines are at least {} apart on {}.",
                    a.zone_id,
                    b.zone_id,
                    mm(req),
                    a.layer.name()
                )),
            );
        }
    }
}

/// DRC-005: copper inside the board with the edge clearance, and clear of its cut-outs.
pub(crate) fn board_edge(b: &Board, focus: &Focus, f: &mut Vec<Finding>) {
    let (p, c, outline) = (b.p, &b.p.constraints, &b.geo.outline);
    let mine = b.focused(focus);
    if has_outline(b.geo) {
        let edge = c.board_edge_clearance as f64;
        let mut seen = BTreeSet::new();
        for &i in &mine {
            checkpoint();
            let (it, class) = (&b.geo.copper[i], &b.classes[i]);
            // The clearance-matrix cell between this item's class and the outline raises the
            // edge clearance for it (Phase 1 C5, ADR-0046).
            let edge = c
                .matrix_cell(*class, ObjectClass::Outline)
                .map_or(edge, |m| edge.max(m as f64));
            let pts: Vec<_> = match &it.shape.core {
                Core::Segment(a, b) => vec![*a, *b],
                Core::Polygon(poly) => poly.clone(),
            };
            // Worst point: outside the board, else the smallest copper-to-edge distance.
            let mut outside: Option<Point> = None;
            let mut nearest: Option<(f64, Point)> = None;
            for pt in &pts {
                if !point_in_polygon(*pt, outline) {
                    outside.get_or_insert(*pt);
                    continue;
                }
                let gap = (0..outline.len())
                    .map(|k| {
                        point_segment_distance(*pt, outline[k], outline[(k + 1) % outline.len()])
                    })
                    .fold(f64::INFINITY, f64::min)
                    - it.shape.radius;
                if nearest.is_none_or(|(g, _)| gap < g) {
                    nearest = Some((gap, *pt));
                }
            }
            let near_edge = nearest.filter(|(g, _)| *g < edge - 1.0);
            if (outside.is_some() || near_edge.is_some()) && seen.insert(it.label()) {
                let label = it.label();
                let mut fd = finding(
                    "DRC-005",
                    Error,
                    format!(
                        "{} is outside the board or within {} of the edge",
                        label,
                        mm(edge)
                    ),
                    vec![it.object_id.clone()],
                    outside.or(near_edge.map(|(_, pt)| pt)),
                )
                .key(&label);
                // A distance to the edge is only meaningful while the item is inside the board.
                if let (None, Some((g, _))) = (outside, near_edge) {
                    fd = fd.mm_min(g.max(0.0) / 1e6, edge / 1e6);
                }
                f.push(fd.fix(format!(
                    "Move {label} inward so its copper stays at least {} inside the board outline.",
                    mm(edge)
                )));
            }
        }
        for z in p.pcb.zones.values().filter(|z| focus.has(&z.id)) {
            if let Some(q) = z.outline.iter().find(|q| !point_in_polygon(**q, outline)) {
                f.push(
                    finding("DRC-005", Warning, format!("zone {} extends beyond the board outline (fill is clipped to the board edge clearance)", z.id), vec![z.id.clone()], Some(*q))
                        .key("zone")
                        .fix(format!("Pull the outline of zone {} inside the board outline; the fill is clipped at the edge clearance either way.", z.id)),
                );
            }
        }
    }

    // DRC-005 (schema v4): copper inside a board cut-out or within the edge clearance of its edge.
    {
        let edge = c.board_edge_clearance as f64;
        for cut in p.pcb.cutouts.values() {
            let mut seen = BTreeSet::new();
            let Some(near) = Rect::from_points(&cut.outline) else {
                continue;
            };
            let near = near.inflate(c.board_edge_clearance + 1);
            for &i in mine.iter().filter(|i| near.touches(&b.boxes[**i])) {
                let it = &b.geo.copper[i];
                let (d, at) = core_to_ring(&it.shape.core, &cut.outline);
                let gap = d - it.shape.radius;
                let label = it.label();
                if gap < edge - 1.0 && seen.insert(label.clone()) {
                    let mut fd = finding(
                        "DRC-005",
                        Error,
                        format!(
                            "{label} is inside cut-out {} or within {} of its edge",
                            cut.id,
                            mm(edge)
                        ),
                        vec![it.object_id.clone(), cut.id.clone()],
                        Some(at),
                    )
                    .key(&format!("{label}|{}", cut.id));
                    if gap.is_finite() {
                        fd = fd.mm_min(gap.max(0.0) / 1e6, edge / 1e6);
                    }
                    f.push(fd.fix(format!(
                        "Move {label} so its copper stays at least {} from the edge of cut-out {}, or move the cut-out.",
                        mm(edge),
                        cut.id
                    )));
                }
            }
        }
    }
}

/// DRC-004: unrouted connections.
pub(crate) fn unrouted(conn: &Connectivity, f: &mut Vec<Finding>) {
    for (net, groups) in &conn.net_groups {
        if *groups > 1 {
            let n = conn.ratsnest.iter().filter(|r| &r.0 == net).count();
            f.push(
                finding(
                    "DRC-004",
                    Error,
                    format!(
                        "net {net} has {n} unrouted connection(s) ({groups} separate copper groups)"
                    ),
                    vec![],
                    conn.ratsnest.iter().find(|r| &r.0 == net).map(|r| r.1),
                )
                .key(&format!("net:{net}"))
                .fix(format!(
                    "Route the remaining {n} connection(s) of {net} along the ratsnest with tracks and vias, or join the copper groups with a {net} zone."
                )),
            );
        }
    }
}

/// DRC-016: copper on a layer the stackup does not have (tracks, zones, via barrels), and DRC-033.
pub(crate) fn layers(b: &Board, focus: &Focus, f: &mut Vec<Finding>) {
    let (p, c, st) = (b.p, &b.p.constraints, &b.p.pcb.board.stackup);
    let tracks = p.pcb.tracks.values().filter(|t| focus.has(&t.id));
    for t in tracks.filter(|t| !st.contains(t.layer)) {
        f.push(
            finding(
                "DRC-016",
                Error,
                format!("track {} is on {}, which the {}-layer stackup does not have", t.id, t.layer.name(), st.copper_layers()),
                vec![t.id.clone()],
                Some(t.a),
            )
            .fix(format!("Move track {} to a layer in the stackup, or add the layer with SetStackup/SetLayerCount.", t.id)),
        );
    }
    let zones = p.pcb.zones.values().filter(|z| focus.has(&z.id));
    for z in zones.filter(|z| !st.contains(z.layer)) {
        f.push(
            finding(
                "DRC-016",
                Error,
                format!(
                    "zone {} is on {}, which the {}-layer stackup does not have",
                    z.id,
                    z.layer.name(),
                    st.copper_layers()
                ),
                vec![z.id.clone()],
                z.outline.first().copied(),
            )
            .fix(format!(
                "Move zone {} to a layer in the stackup, or add the layer.",
                z.id
            )),
        );
    }
    for v in p.pcb.vias.values().filter(|v| focus.has(&v.id)) {
        let reach = v.layers(st);
        if !st.contains(v.from) || !st.contains(v.to) || v.from == v.to || reach.len() < 2 {
            f.push(
                finding(
                    "DRC-016",
                    Error,
                    format!("via {} spans {}→{}, which is not a valid span of at least two layers in this stackup", v.id, v.from.name(), v.to.name()),
                    vec![v.id.clone()],
                    Some(v.position),
                )
                .fix(format!("Replace via {} with one whose start and end are different layers of the stackup.", v.id)),
            );
        } else if !c.via_span_allowed(st, v.from, v.to) {
            // DRC-033: a blind or buried via nobody declared (ADR-0070).
            f.push(
                finding(
                    "DRC-033",
                    Error,
                    format!(
                        "via {} spans {}-{}, which this board does not allow; allowed: {}",
                        v.id,
                        v.from.name(),
                        v.to.name(),
                        c.allowed_via_spans()
                    ),
                    vec![v.id.clone()],
                    Some(v.position),
                )
                .fix(format!(
                    "Replace via {} with a through via, or declare the {}-{} span with SetViaSpans if the fabricator offers it.",
                    v.id,
                    v.from.name(),
                    v.to.name()
                )),
            );
        }
    }
}

/// DRC-018, DRC-019, DRC-034, DRC-035 and DRC-036 (ADR-0079).
pub(crate) fn hole_rules(b: &Board, focus: &Focus, f: &mut Vec<Finding>) {
    let c = &b.p.constraints;
    f.extend(holes::copper_to_hole(b, focus, c.min_clearance));
    checkpoint();
    f.extend(holes::fill_to_hole(b, focus, c.min_clearance));
    checkpoint();
    f.extend(holes::slot_dimensions(&b.geo.holes, focus));
    f.extend(holes::via_in_pad(b, focus));
    // The hole/hole matrix cell raises the minimum (Phase 1 C5, ADR-0046).
    let (min, basis) = match c.matrix_cell(ObjectClass::Hole, ObjectClass::Hole) {
        Some(m) if m > crate::drc::HOLE_TO_HOLE_MIN => (m, "clearance matrix hole / hole"),
        _ => (crate::drc::HOLE_TO_HOLE_MIN, "EAK default"),
    };
    let holes = &b.geo.holes;
    f.extend(holes::hole_pairs(holes, focus, min, "DRC-019", basis));
}

/// The id key of the finding that counts the parts that are not placed.
const NOT_PLACED: &str = "not placed";

/// The parts waiting beside the board, as one finding of DRC-005 (ADR-0123).
pub(crate) fn waiting(p: &Project, off: &BTreeSet<Id>, f: &mut Vec<Finding>) {
    if off.is_empty() {
        return;
    }
    let mut names: Vec<&str> = off
        .iter()
        .filter_map(|id| p.pcb.footprints.get(id))
        .map(|fp| fp.refdes.as_str())
        .collect();
    names.sort_unstable();
    let more = match names.len().saturating_sub(12) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    names.truncate(12);
    let mut one = finding(
        "DRC-005",
        Error,
        format!(
            "{} part(s) not placed: they lie beside the board, outside its outline: {}{more}",
            off.len(),
            names.join(", ")
        ),
        vec![],
        None,
    )
    .key(NOT_PLACED)
    .fix("Place them with AutoPlace {\"only_unplaced\":true} or MoveFootprint. The geometry rules look at them once they are on the board.");
    one.objects = off.iter().cloned().collect();
    f.push(one);
}

/// `p` without the parts `off`.
pub(crate) fn placed<'a>(p: &'a Project, off: &BTreeSet<Id>) -> Cow<'a, Project> {
    if off.is_empty() {
        return Cow::Borrowed(p);
    }
    let mut q = p.clone();
    q.pcb.footprints.retain(|id, _| !off.contains(id));
    Cow::Owned(q)
}

/// The groups the rules run in, the cheapest and most important first.
const GROUPS: [&[&str]; 8] = [
    &["DRC-002", "DRC-003"],
    &["DRC-005", "DRC-009"],
    &["DRC-006"],
    &["DRC-016", "DRC-033"],
    &["DRC-018", "DRC-019", "DRC-034", "DRC-035", "DRC-036"],
    &["DRC-004"],
    &["DRC-043"],
    &["DRC-032"],
];

/// One state of a project, ready for the fast rules. The severities are the default ones: what the
/// project's rule configuration turns off or down is left to the report.
pub struct State {
    p: Project,
    off: BTreeSet<Id>,
    /// All the copper, and without the parts that are not placed when there are any.
    all: BoardGeometry,
    on_board: Option<BoardGeometry>,
    placed: Option<Project>,
    voltages: Voltages,
    connectivity: OnceLock<Connectivity>,
}

/// What the fast rules found.
#[derive(Debug, Default)]
pub struct Found {
    pub findings: Vec<Finding>,
    /// The rules that ran to the end.
    pub ran: Vec<&'static str>,
    /// Places that break DRC-002 only at the highest voltage an undeclared net may have.
    pub(crate) open: Vec<String>,
}

/// The rules of `wanted` that a group shares with it.
fn wanted_of(group: &[&'static str], wanted: &[&str]) -> Vec<&'static str> {
    let mut both = group.to_vec();
    both.retain(|r| wanted.contains(r));
    both
}

impl State {
    pub fn new(p: &Project) -> State {
        let off = not_placed(p);
        checkpoint();
        let all = BoardGeometry::copper_only(p);
        checkpoint();
        let some = !off.is_empty();
        State {
            on_board: some.then(|| all.without(&off)),
            placed: some.then(|| placed(p, &off).into_owned()),
            voltages: Voltages::new(p),
            connectivity: OnceLock::new(),
            p: p.clone(),
            off,
            all,
        }
    }

    pub fn project(&self) -> &Project {
        &self.p
    }

    /// How many parts are not placed.
    pub fn waiting(&self) -> usize {
        self.off.len()
    }

    /// Connections that are not routed.
    pub fn unrouted(&self) -> usize {
        self.connectivity().ratsnest.len()
    }

    fn connectivity(&self) -> &Connectivity {
        self.connectivity.get_or_init(|| self.all.connectivity())
    }

    pub(crate) fn geometry(&self) -> &BoardGeometry {
        &self.all
    }

    pub(crate) fn voltages(&self) -> &Voltages {
        &self.voltages
    }

    fn board(&self) -> Board<'_> {
        let geo = self.on_board.as_ref().unwrap_or(&self.all);
        Board::new(self.placed.as_ref().unwrap_or(&self.p), geo, &self.voltages)
    }

    /// Runs one group of rules.
    fn group(&self, b: &Board, focus: &Focus, group: &[&str], out: &mut Found) {
        let f = &mut out.findings;
        match group[0] {
            "DRC-002" => {
                copper_pairs(b, focus, f, &mut out.open);
                crate::zone_clearance::check(b, focus, f, &mut out.open);
            }
            "DRC-005" => {
                outline(b, f);
                board_edge(b, focus, f);
                waiting(&self.p, &self.off, f);
                let edge = b.p.constraints.board_edge_clearance;
                f.extend(holes::bare_hole_to_edge(b.geo, focus, edge));
            }
            "DRC-006" => drills(b, focus, f),
            "DRC-016" => layers(b, focus, f),
            "DRC-018" => hole_rules(b, focus, f),
            "DRC-004" => unrouted(self.connectivity(), f),
            "DRC-043" => crate::plane_webs::check(b.p, b.geo, focus, f),
            _ => fill_pairs(b, focus, f),
        }
    }

    /// Runs the rules `wanted` for the objects in `focus`.
    pub fn check(&self, focus: &Focus, wanted: &[&str]) -> Found {
        let b = self.board();
        let mut out = Found::default();
        for group in GROUPS {
            let rules = wanted_of(group, wanted);
            if !rules.is_empty() {
                self.group(&b, focus, group, &mut out);
                out.ran.extend(rules);
            }
        }
        out.findings
            .retain(|f| wanted.contains(&f.rule_id.as_str()));
        out
    }

    /// The parts and fills that can have a finding they did not have in `before`, or the other way
    /// round. Everything, when the rules, the stack-up, the edge or a part in use changed.
    fn differs(&self, before: &State) -> Focus {
        let (a, b) = (&before.p, &self.p);
        let mut rules = a.constraints.clone();
        rules.rules.clone_from(&b.constraints.rules);
        let used: BTreeSet<&str> = b
            .pcb
            .footprints
            .values()
            .map(|fp| fp.component_id.as_str())
            .collect();
        let same = rules == b.constraints
            && before.voltages.circuit.derived == self.voltages.circuit.derived
            && before.voltages.c == self.voltages.c
            && a.pcb.board == b.pcb.board
            && a.pcb.cutouts == b.pcb.cutouts
            && a.manufacturing == b.manufacturing
            && used
                .iter()
                .all(|id| a.library.get(*id) == b.library.get(*id));
        if !same {
            return Focus::all();
        }
        let mut ids = BTreeSet::new();
        changed(&a.pcb.footprints, &b.pcb.footprints, &mut ids);
        changed(&a.pcb.tracks, &b.pcb.tracks, &mut ids);
        changed(&a.pcb.vias, &b.pcb.vias, &mut ids);
        changed(&a.pcb.zones, &b.pcb.zones, &mut ids);
        // An unchanged part whose place is another now that the board counts it as placed.
        ids.extend(before.off.symmetric_difference(&self.off).cloned());
        let mut near = vec![];
        for s in [before, self] {
            let own = s.all.copper.iter().filter(|i| ids.contains(&i.object_id));
            near.extend(own.map(|i| i.shape.bbox()));
            let zones = s.p.pcb.zones.values().filter(|z| ids.contains(&z.id));
            near.extend(zones.filter_map(|z| Rect::from_points(&z.outline)));
        }
        let fills = |s: &State| -> BTreeMap<Id, ZoneFill> {
            let all = s.all.fills.iter();
            all.map(|f| (f.zone_id.clone(), f.clone())).collect()
        };
        changed(&fills(before), &fills(self), &mut ids);
        Focus {
            only: Some(ids),
            near: Some(near),
        }
    }
}

/// The keys whose value differs between two maps.
fn changed<T: PartialEq>(a: &BTreeMap<Id, T>, b: &BTreeMap<Id, T>, out: &mut BTreeSet<Id>) {
    let gone = a.keys().filter(|id| !b.contains_key(*id));
    let new = b.iter().filter(|(id, x)| a.get(*id) != Some(*x));
    out.extend(gone.chain(new.map(|(id, _)| id)).cloned());
}

/// What an edit changed in the findings of the fast rules.
#[derive(Debug, Default)]
pub struct Changes {
    pub new: Vec<Finding>,
    pub fixed: Vec<Finding>,
    pub ran: Vec<&'static str>,
    /// Rules the time was up for.
    pub skipped: Vec<&'static str>,
    /// How many objects were looked at again with what lies near them; `None`: all of them.
    pub objects: Option<usize>,
}

/// The findings of `rules` that `after` has and `before` has not, and the other way round. Only what
/// changed is looked at, in both states, with everything near it; nothing else can differ. Under a
/// budget that runs out it is left like any other work: no part of it is taken for all.
pub fn changes(before: &State, after: &State, rules: &[&str]) -> Changes {
    let out = changes_in_time(before, after, rules);
    if !out.skipped.is_empty() {
        checkpoint();
    }
    out
}

/// [`changes`] as far as the current budget reaches: a group of rules that was not finished gives
/// no finding and is named in [`Changes::skipped`].
pub fn changes_in_time(before: &State, after: &State, rules: &[&str]) -> Changes {
    let ready = part(|| {
        let focus = after.differs(before);
        checkpoint();
        let boards = (before.board(), after.board());
        checkpoint();
        (focus, boards)
    });
    let Ok((focus, (a, b))) = ready else {
        let skipped = GROUPS.iter().flat_map(|g| wanted_of(g, rules)).collect();
        return Changes {
            skipped,
            objects: Some(0),
            ..Changes::default()
        };
    };
    let mut out = Changes {
        objects: focus.only.as_ref().map(BTreeSet::len),
        ..Changes::default()
    };
    for group in GROUPS {
        let wanted = wanted_of(group, rules);
        if wanted.is_empty() {
            continue;
        }
        let both = part(|| {
            checkpoint();
            let (mut old, mut new) = (Found::default(), Found::default());
            before.group(&a, &focus, group, &mut old);
            checkpoint();
            after.group(&b, &focus, group, &mut new);
            (old, new)
        });
        let Ok((old, new)) = both else {
            out.skipped.extend(wanted);
            continue;
        };
        let ids =
            |f: &Found| -> BTreeSet<String> { f.findings.iter().map(|x| x.id.clone()).collect() };
        let (was, is) = (ids(&old), ids(&new));
        let mine = |f: &Finding| wanted.contains(&f.rule_id.as_str());
        let new = new.findings.into_iter().filter(|f| !was.contains(&f.id));
        out.new.extend(new.filter(mine));
        let old = old.findings.into_iter().filter(|f| !is.contains(&f.id));
        out.fixed.extend(old.filter(mine));
        out.ran.extend(wanted);
    }
    out
}
