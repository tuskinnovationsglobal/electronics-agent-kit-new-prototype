//! Design rules check: geometry, clearance, connectivity, drill, edge, current capacity,
//! thermal-relief spokes, silkscreen over soldermask openings and schematic/PCB consistency.

use crate::holes;
use crate::insulation::Voltages;
use crate::report::{finding, rule, Bound, Finding, Report, Severity::*};
use crate::state::CheckState;
use eak_core::geom::{
    point_in_polygon, point_segment_distance, polygon_self_intersects, segment_segment_distance,
    to_mm,
};
use eak_core::{Nm, ObjectClass, PadKind, Point, Project, Rect, RegionObject, Side};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{self, distance, Core, ItemKind};
use eak_engineering::insulation::Place;
use eak_engineering::ipc;
use eak_engineering::route_rules::{FanOut, FAN_OUT_NM};
use eak_engineering::verify::{self, Verdict};
use eak_engineering::{current, netlist, pathres, placement_intel, power_path, silk};
use std::collections::{BTreeMap, BTreeSet};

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

pub fn run(p: &Project) -> Report {
    run_with(p, &BoardGeometry::build(p))
}

/// DRC of `p` against `geo`, the board geometry the 2D and 3D views draw (ADR-0052): every copper,
/// fill, hole and legend check reads `geo`, so what is checked is what is drawn.
pub fn run_with(p: &Project, geo: &BoardGeometry) -> Report {
    let c = &p.constraints;
    let mut f: Vec<Finding> = Vec::new();
    // Arc edges (schema v4) are checked on the flattened outline (chord error ≤ 10 µm).
    let outline = &geo.outline;
    let has_outline = outline.len() >= 3 && !polygon_self_intersects(outline);
    if !has_outline {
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

    // DRC-008 / DRC-027: what has to flow between the power parts of each net.
    let path = power_path::of_board(p);
    let currents = current::net_currents(p, &path);
    let carried = current::weak_copper(p, &path, &currents, &geo.copper, &geo.fills);
    crate::current::weak_findings(p, &currents, &carried, &mut f);
    // DRC-001 / DRC-008: track widths, including IPC-2221 current capacity.
    let fan_out = FanOut::new(&geo.copper);
    for t in p.pcb.tracks.values() {
        // An impedance sets the width of a pair with a declared width and of a class with a target
        // (DRC-026, DRC-031), not the class; near its pads a track may be narrower than its class.
        let pair_width = c.diff_pairs.iter().find(|d| d.has(&t.net));
        let class = c.class_for(&t.net);
        let class_width = match pair_width.and_then(|d| d.width) {
            _ if fan_out.holds(t) => 0,
            Some(_) if pair_width.is_some_and(|d| d.target_zdiff_ohm.is_some()) => 0,
            Some(width) => width.min(class.track_width),
            None if class.target_z0_ohm.is_some() => 0,
            None => class.track_width,
        };
        if t.width < c.min_track_width {
            f.push(
                finding(
                    "DRC-001",
                    Error,
                    format!(
                        "track width {} below minimum {}",
                        mm(t.width as f64),
                        mm(c.min_track_width as f64)
                    ),
                    vec![t.id.clone()],
                    Some(t.a),
                )
                .mm_min(to_mm(t.width), to_mm(c.min_track_width))
                .fix(format!(
                    "Widen track {} to at least {}, or reroute it through an area with room for that width.",
                    t.id,
                    mm(c.min_track_width as f64)
                )),
            );
        } else if t.width < class_width {
            f.push(
                finding(
                    "DRC-001",
                    Warning,
                    format!(
                        "track on {} narrower ({}) than its net class width",
                        t.net,
                        mm(t.width as f64)
                    ),
                    vec![t.id.clone()],
                    Some(t.a),
                )
                .mm_min(to_mm(t.width), to_mm(class_width))
                .fix(format!(
                    "Widen track {} to the {} net class width of {}, or change the net class if the narrower width is intended.",
                    t.id,
                    t.net,
                    mm(class_width as f64)
                )),
            );
        }
        let declared = c.net_currents_a.get(&t.net);
        if let Some(&amps) = declared.filter(|_| !carried.checked.contains(&t.net)) {
            // The copper weight of the layer this track is on; a layer missing from the
            // stackup yields 0 oz, which the sizing rejects as an error (never a pass).
            let oz = p.pcb.board.stackup.copper_oz(t.layer).unwrap_or(0.0);
            // Inner layers are buried in laminate: IPC-2221 halves the constant for them.
            let inner = !t.layer.is_outer();
            match ipc::trace_width_mm(amps, inner, oz, c.temp_rise_c) {
                Ok(req) => {
                    if to_mm(t.width) + 1e-9 < req {
                        f.push(
                            finding(
                                "DRC-008",
                                Error,
                                format!("track on {} is {:.3} mm but {:.2} A needs ≥ {:.3} mm (IPC-2221, ΔT {} °C, {} oz; table not verified against standard text)", t.net, to_mm(t.width), amps, req, c.temp_rise_c, oz),
                                vec![t.id.clone()],
                                Some(t.a),
                            )
                            .mm_min(to_mm(t.width), req)
                            .fix(format!(
                                "Widen track {} to at least {:.3} mm for {:.2} A, or share the current over a pour or a second layer. This rule checks each track on its own, and the width comes from an IPC-2221 table that is not verified against the standard.",
                                t.id, req, amps
                            )),
                        );
                    }
                }
                Err(e) => f.push(
                    finding(
                        "DRC-008",
                        Error,
                        format!("current sizing for {} failed: {e}", t.net),
                        vec![t.id.clone()],
                        Some(t.a),
                    )
                    .fix(format!(
                        "Check the declared current for {}, the temperature rise and the copper weight; current capacity could not be computed from them.",
                        t.net
                    )),
                ),
            }
        }
    }

    // DRC-006: drills and annular rings.
    for v in p.pcb.vias.values() {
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
    for fp in p.pcb.footprints.values() {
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

    // Copper items and pairwise clearance (DRC-002) — sweep on x for efficiency.
    let voltages = Voltages::new(p);
    let mut voltage_open: Vec<String> = vec![];
    let items = &geo.copper;
    let boxes: Vec<Rect> = items.iter().map(|i| i.shape.bbox()).collect();
    let classes: Vec<ObjectClass> = items.iter().map(|i| holes::object_class(p, i)).collect();
    let max_req = {
        let mut m = c.min_clearance.max(c.default_class.clearance);
        for nc in &c.net_classes {
            m = m.max(nc.clearance);
        }
        // Clearance-matrix cells and net-pair rules (Phase 1 C5, ADR-0046).
        for cell in &c.clearance_matrix {
            m = m.max(cell.clearance);
        }
        for r in &c.net_pair_rules {
            m = m.max(r.clearance);
        }
        // Broad-phase bound of the voltage and isolation part.
        m.max((eak_engineering::insulation::largest_mm(&voltages.c) * 1e6).ceil() as i64)
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| boxes[i].min.x);
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    for (oi, &i) in order.iter().enumerate() {
        for &j in &order[oi + 1..] {
            if boxes[j].min.x > boxes[i].max.x + max_req {
                break;
            }
            let (a, b) = (&items[i], &items[j]);
            if a.layer != b.layer || a.net == b.net && !a.net.is_empty() {
                continue;
            }
            if a.kind == b.kind && a.object_id == b.object_id {
                continue;
            }
            if !boxes[i].inflate(max_req).intersects(&boxes[j]) {
                continue;
            }
            let class = eak_engineering::clearance::class_clearance(c, &a.net, &b.net);
            let mut req = c.min_clearance.max(class) as f64;
            let mut basis = "net class".to_string();
            // The same rule the interactive router keeps (ADR-0044).
            let need = voltages.need(&a.net, &b.net, a.layer, Place::Apart);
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
            // Phase 1 C5 (ADR-0046): the clearance-matrix cell of the two object classes and
            // the net-pair rule of the two nets raise the requirement; the largest rule wins.
            if let Some(m) = c.matrix_cell(classes[i], classes[j]) {
                if m as f64 > req {
                    req = m as f64;
                    basis = format!(
                        "clearance matrix {} / {}",
                        classes[i].label(),
                        classes[j].label()
                    );
                }
            }
            if let Some(m) = c.net_pair_clearance(&a.net, &b.net) {
                if m as f64 > req {
                    req = m as f64;
                    basis = format!("net pair rule {} / {}", a.net, b.net);
                }
            }
            let d = distance(&a.shape, &b.shape);
            let (la, lb) = (a.label(), b.label());
            let id_key = pair_key(&la, &lb);
            let key = (la.clone(), lb.clone());
            if d <= 0.0 && !a.net.is_empty() && !b.net.is_empty() {
                if reported.insert(key) {
                    f.push(
                        finding(
                            "DRC-003",
                            Error,
                            format!(
                                "short: {} ({}) touches {} ({}) on {}",
                                la, a.net, lb, b.net, a.layer.name()
                            ),
                            vec![a.object_id.clone(), b.object_id.clone()],
                            Some(gap_point(&boxes[i], &boxes[j], 0.0)),
                        )
                        .key(&id_key)
                        .fix(format!(
                            "Move or reroute {la} or {lb} so that {} and {} no longer touch on {}, keeping at least {} between them; if they are meant to be one net, join them in the schematic.",
                            a.net,
                            b.net,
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
                            b.net,
                            a.layer.name(),
                            mm(req)
                        ),
                        vec![a.object_id.clone(), b.object_id.clone()],
                        Some(gap_point(&boxes[i], &boxes[j], d)),
                    )
                    .key(&id_key)
                    .mm_min(d.max(0.0) / 1e6, req / 1e6)
                    .fix(format!(
                        "Move or reroute {la} or {lb} to open the gap to at least {} (requirement from {basis}), or narrow a track where its width rules allow.",
                        mm(req)
                    )),
                );
            } else if let Some(s) = need.bound.filter(|s| d < s.straight_mm() * 1e6 - 1.0) {
                // Too close only if an undeclared net has the highest voltage its supplies allow.
                let nets = voltages.undeclared([&a.net, &b.net]).join(" and ");
                voltage_open.push(format!(
                    "{la} ({}) and {lb} ({}) are {} apart, less than the {} for up to {:.0} V: declare the voltage of {nets}",
                    a.net,
                    b.net,
                    mm(d),
                    mm(s.straight_mm() * 1e6),
                    s.peak_v
                ));
            }
        }
    }

    crate::zone_clearance::check(p, geo, &voltages, &mut f, &mut voltage_open);

    // DRC-032: zone fills of different nets, measured between the filled cells the Gerber emits
    // (ADR-0070). The fill already keeps this distance, so a finding means that it failed to.
    for (i, a) in geo.fills.iter().enumerate() {
        for b in &geo.fills[i + 1..] {
            if a.layer != b.layer || a.net == b.net {
                continue;
            }
            let (Some(za), Some(zb)) = (p.pcb.zones.get(&a.zone_id), p.pcb.zones.get(&b.zone_id))
            else {
                continue;
            };
            let req = copper::zone_clearance(&voltages.c, za, zb);
            let Some((gap, at)) = copper::fill_gap(a, b, (req - 1.0).max(0.0)) else {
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

    // DRC-005: copper inside board with edge clearance.
    if has_outline {
        let edge = c.board_edge_clearance as f64;
        let mut seen = BTreeSet::new();
        for (it, class) in items.iter().zip(&classes) {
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
        for z in p.pcb.zones.values() {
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
            for it in items {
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

    // DRC-021 keep-out regions and DRC-022 constraint-region track widths (schema v4, ADR-0042).
    for r in &placement_intel::regions(p) {
        let mut seen = BTreeSet::new();
        for it in items {
            if !r.applies_to(it.layer) {
                continue;
            }
            let (d, at) = core_to_ring(&it.shape.core, &r.outline);
            if d - it.shape.radius > 0.0 {
                continue;
            }
            let label = it.label();
            let what = match it.kind {
                ItemKind::Track => RegionObject::Tracks,
                ItemKind::Via => RegionObject::Vias,
                ItemKind::Pad => RegionObject::Components,
                ItemKind::Zone => RegionObject::Zones,
            };
            if r.forbids(what) && seen.insert(("DRC-021", label.clone())) {
                f.push(
                    finding(
                        "DRC-021",
                        Error,
                        format!(
                            "{label} on {} is inside {}, which keeps out {}",
                            it.layer.name(),
                            r.label(),
                            region_object_name(what)
                        ),
                        vec![it.object_id.clone(), r.id.clone()],
                        Some(at),
                    )
                    .key(&format!("{label}|{}", r.id))
                    .fix(format!(
                        "Move {label} out of {}, or change the region if {} are allowed there.",
                        r.label(),
                        region_object_name(what)
                    )),
                );
            }
            if it.kind != ItemKind::Track {
                continue;
            }
            let Some(t) = p.pcb.tracks.get(&it.object_id) else {
                continue;
            };
            let narrow = r.min_track_width.filter(|w| t.width < *w);
            let wide = r.max_track_width.filter(|w| t.width > *w);
            let (limit, word, bound) = match (narrow, wide) {
                (Some(w), _) => (w, "narrower than the minimum", Bound::Min),
                (None, Some(w)) => (w, "wider than the maximum", Bound::Max),
                (None, None) => continue,
            };
            if seen.insert(("DRC-022", label.clone())) {
                f.push(
                    finding(
                        "DRC-022",
                        Error,
                        format!(
                            "track {} is {} wide, {word} {} of {}",
                            t.id,
                            mm(t.width as f64),
                            mm(limit as f64),
                            r.label()
                        ),
                        vec![t.id.clone(), r.id.clone()],
                        Some(at),
                    )
                    .key(&format!("{label}|{}", r.id))
                    .measured(to_mm(t.width), "mm")
                    .required(bound, to_mm(limit), "mm")
                    .fix(format!(
                        "Set track {} to a width the region allows ({}), or reroute it outside {}.",
                        t.id,
                        region_width_range(r),
                        r.label()
                    )),
                );
            }
        }
    }

    // DRC-023: PCB text and dimension labels on the silk must be legible and drawable.
    let labels = p
        .pcb
        .texts
        .values()
        .map(|t| (t.id.clone(), t.text.clone(), t.size, t.layer, t.position))
        .chain(p.pcb.dimensions.values().map(|d| {
            let g = d.drawing();
            (d.id.clone(), g.label, g.text_size, d.layer, g.label_at)
        }));
    for (id, text, size, layer, at) in labels {
        if layer.silk_side().is_none() {
            continue;
        }
        if size < MIN_SILK_TEXT {
            f.push(
                finding(
                    "DRC-023",
                    Warning,
                    format!(
                        "silkscreen text \"{text}\" ({id}) is {} high, below the {} legibility minimum",
                        mm(size as f64),
                        mm(MIN_SILK_TEXT as f64)
                    ),
                    vec![id.clone()],
                    Some(at),
                )
                .key("size")
                .mm_min(to_mm(size), to_mm(MIN_SILK_TEXT))
                .fix(format!(
                    "Make {id} at least {} high, or move it to the documentation layer.",
                    mm(MIN_SILK_TEXT as f64)
                )),
            );
        }
        let missing: String = text.chars().filter(|ch| !silk::has_glyph(*ch)).collect();
        if !missing.is_empty() {
            f.push(
                finding(
                    "DRC-023",
                    Warning,
                    format!(
                        "silkscreen text \"{text}\" ({id}) has characters the stroke font cannot draw ({missing}); they print as boxes"
                    ),
                    vec![id.clone()],
                    Some(at),
                )
                .key("glyph")
                .fix("Use letters, digits, space and - + _ . / only on the silkscreen."),
            );
        }
    }

    // DRC-004: unrouted connections; DRC-013 zone islands.
    let conn = geo.connectivity();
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
    for (z, zone) in &p.pcb.zones {
        let at = zone.outline.first().copied();
        if let Some(fill) = geo.fill(z) {
            let mut touched = BTreeSet::new();
            for it in items
                .iter()
                .filter(|i| i.kind == ItemKind::Pad && i.layer == fill.layer && i.net == fill.net)
            {
                touched.extend(fill.islands_touching(&it.shape));
            }
            // An island also belongs to the net through a track, or through a via that meets
            // other copper of the net on another layer.
            for it in items
                .iter()
                .filter(|i| i.layer == fill.layer && i.net == fill.net)
            {
                let joined = match it.kind {
                    ItemKind::Track => true,
                    ItemKind::Via => {
                        geo.fills.iter().any(|o| {
                            let barrel = |i: &&copper::CopperItem| {
                                i.kind == ItemKind::Via
                                    && i.object_id == it.object_id
                                    && i.layer == o.layer
                            };
                            o.net == fill.net
                                && o.layer != fill.layer
                                && items
                                    .iter()
                                    .find(barrel)
                                    .is_some_and(|i| !o.islands_touching(&i.shape).is_empty())
                        }) || items.iter().any(|i| {
                            i.net == fill.net
                                && i.layer != fill.layer
                                && matches!(i.kind, ItemKind::Track | ItemKind::Pad)
                                && distance(&i.shape, &it.shape) <= 0.0
                        })
                    }
                    _ => false,
                };
                if joined {
                    touched.extend(fill.islands_touching(&it.shape));
                }
            }
            let isolated = (1..=fill.islands).filter(|k| !touched.contains(k)).count();
            if fill.islands == 0 && fill.removed_islands > 0 {
                f.push(
                    finding(
                        "DRC-013",
                        Warning,
                        format!("zone {z} has no fill: its {} island(s) touch no {} copper on {} and were removed as dead copper", fill.removed_islands, fill.net, fill.layer.name()),
                        vec![z.clone()],
                        at,
                    )
                    .fix(format!(
                        "Give zone {z} a {} anchor on {}: a {} pad, track or via inside it (StitchZones adds stitching vias), or delete the zone.", fill.net, fill.layer.name(), fill.net
                    )),
                );
            } else if fill.islands == 0 {
                f.push(
                    finding(
                        "DRC-013",
                        Warning,
                        format!("zone {z} has no fill (completely cleared)"),
                        vec![z.clone()],
                        at,
                    )
                    .fix(format!(
                        "Make room for zone {z}: enlarge its outline inside the board, or move other copper and keepouts that clear it completely."
                    )),
                );
            } else if isolated > 0 {
                f.push(
                    finding("DRC-013", Warning, format!("zone {} has {isolated} isolated copper island(s) not connected to any {} pad", z, fill.net), vec![z.clone()], at)
                        .fix(format!("Reshape zone {z} so the isolated island(s) are not created, or so they reach a {} pad; an island counts as connected when it touches a pad or track of the net, or a via that reaches other copper of it.", fill.net)),
                );
            }
            f.extend(thermal_reliefs(p, fill));
        }
    }

    // DRC-015: silkscreen over soldermask openings (checks the legend as fabricated).
    for side in [Side::Top, Side::Bottom] {
        f.extend(silk_over_openings(
            geo.legend(side),
            &silk::mask_openings(p, side.copper()),
            silk::MASK_CLEARANCE,
            side,
        ));
    }

    f.extend(crate::silk_text::check(p));

    // DRC-007: courtyard overlaps on the same side.
    let fps: Vec<_> = p.pcb.footprints.values().collect();
    let court = |fp: &eak_core::FootprintInstance| {
        p.library.get(&fp.component_id).map(|d| {
            let (w, h) = fp.rotation.apply_size(
                d.footprint.courtyard_half_w * 2,
                d.footprint.courtyard_half_h * 2,
            );
            Rect::centered(fp.position, w, h)
        })
    };
    for i in 0..fps.len() {
        for j in i + 1..fps.len() {
            if fps[i].side != fps[j].side {
                continue;
            }
            if let (Some(a), Some(b)) = (court(fps[i]), court(fps[j])) {
                if a.intersects(&b) {
                    f.push(
                        finding(
                            "DRC-007",
                            Error,
                            format!(
                                "courtyards of {} and {} overlap",
                                fps[i].refdes, fps[j].refdes
                            ),
                            vec![fps[i].id.clone(), fps[j].id.clone()],
                            Some(a.center()),
                        )
                        .fix(format!(
                            "Move or rotate {} or {} until their courtyards no longer overlap, or place one of them on the other side of the board.",
                            fps[i].refdes, fps[j].refdes
                        )),
                    );
                }
            }
        }
    }

    // DRC-010 / DRC-011: schematic ↔ PCB consistency.
    let nl = netlist::build(p);
    let realised: BTreeSet<&str> = p
        .pcb
        .footprints
        .values()
        .map(|f| f.symbol_id.as_str())
        .collect();
    for s in p.schematic.symbols.values() {
        if !realised.contains(s.id.as_str()) {
            f.push(
                finding(
                    "DRC-011",
                    Warning,
                    format!(
                        "{} has no footprint on the PCB (run schematic → PCB sync)",
                        s.refdes
                    ),
                    vec![s.id.clone()],
                    None,
                )
                .fix(format!(
                    "Run schematic → PCB sync to place a footprint for {}, then position it on the board.",
                    s.refdes
                )),
            );
        }
    }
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
            f.push(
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

    // DRC-012: dangling track ends.
    for t in p.pcb.tracks.values() {
        for (end_name, end) in [("a", t.a), ("b", t.b)] {
            let probe = copper::Shape {
                core: Core::Segment(end, end),
                radius: t.width as f64 / 2.0,
            };
            let touches =
                items.iter().any(|it| {
                    it.layer == t.layer
                        && it.net == t.net
                        && !(it.kind == ItemKind::Track && it.object_id == t.id)
                        && distance(&probe, &it.shape) <= 0.0
                }) || p.pcb.zones.values().any(|z| {
                    z.layer == t.layer && z.net == t.net && point_in_polygon(end, &z.outline)
                });
            if !touches {
                f.push(
                    finding(
                        "DRC-012",
                        Warning,
                        format!("track {} on {} has a dangling end", t.id, t.net),
                        vec![t.id.clone()],
                        Some(end),
                    )
                    .key(&format!("end:{end_name}"))
                    .fix(format!(
                        "Extend the end of track {} to a {} pad, via, track or zone, or delete the stub.",
                        t.id, t.net
                    )),
                );
            }
        }
    }

    // DRC-016: copper on a layer the stackup does not have (tracks, zones, via barrels).
    // DRC-017: an inner plane layer that has no zone.
    {
        let st = &p.pcb.board.stackup;
        for t in p.pcb.tracks.values().filter(|t| !st.contains(t.layer)) {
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
        for z in p.pcb.zones.values().filter(|z| !st.contains(z.layer)) {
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
        for v in p.pcb.vias.values() {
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
        for l in st
            .layers
            .iter()
            .filter(|l| l.kind == eak_core::LayerKind::Plane)
        {
            if !p.pcb.zones.values().any(|z| z.layer == l.layer) {
                f.push(
                    finding(
                        "DRC-017",
                        Warning,
                        format!("plane layer {} has no zone, so it carries no copper", l.layer.name()),
                        vec![],
                        None,
                    )
                    .fix(format!("Add a zone over the board outline on {} for the plane net (for example GND), or set the layer to signal.", l.layer.name())),
                );
            }
        }
        let ground = |z: &&eak_core::Zone| eak_engineering::power::is_reference_net(&z.net);
        let routed = !p.pcb.tracks.is_empty();
        if routed && st.copper_layers() > 2 && !p.pcb.zones.values().any(|z| ground(&z)) {
            let message = format!(
                "{} copper layers and no ground plane: no signal has a reference and no return path is defined",
                st.copper_layers()
            );
            f.push(
                finding("DRC-017", Warning, message, vec![], None)
                    .key("no ground plane")
                    .fix("Give one inner layer to ground: SetStackup kind plane, then AddZone for GND over the board outline."),
            );
        }
    }

    // DRC-018 / DRC-019 / DRC-020: holes and silkscreen-to-edge.
    f.extend(holes::copper_to_hole(p, geo, c.min_clearance));
    // DRC-034 / DRC-035 and the DRC-005 part for holes without copper (ADR-0079).
    f.extend(holes::fill_to_hole(geo, c.min_clearance));
    f.extend(holes::bare_hole_to_edge(geo, c.board_edge_clearance));
    f.extend(holes::slot_dimensions(&geo.holes));
    f.extend(holes::via_in_pad(p, geo));
    // The hole/hole and silk/outline matrix cells raise these minimums (Phase 1 C5, ADR-0046).
    let (hole_min, hole_basis) = match c.matrix_cell(ObjectClass::Hole, ObjectClass::Hole) {
        Some(m) if m > HOLE_TO_HOLE_MIN => (m, "clearance matrix hole / hole"),
        _ => (HOLE_TO_HOLE_MIN, "EAK default"),
    };
    f.extend(holes::hole_to_hole(
        &geo.holes, hole_min, "DRC-019", hole_basis,
    ));
    let silk_min = c
        .matrix_cell(ObjectClass::Silk, ObjectClass::Outline)
        .map_or(SILK_TO_EDGE_MIN, |m| m.max(SILK_TO_EDGE_MIN));
    f.extend(holes::silk_to_edge(geo, silk_min));
    // DRC-024..026: declared differential pairs.
    let pair_unknown = crate::pairs::check(p, &geo.copper, &mut f);
    // DRC-040: length groups.
    let group_unknown = crate::pairs::check_groups(p, &geo.copper, &mut f);
    // DRC-041: pours that carry a load, and the gaps under series parts of controlled nets.
    crate::protected::check(p, geo, &mut f);
    // DRC-039: reference planes and return paths of controlled nets.
    let plane_unknown = crate::reference::check(p, geo, &mut f);
    // DRC-027: via barrel current.
    let via_unknown = via_current(p, &carried.checked, &mut f);
    // DRC-028: DC voltage drop along the routed copper.
    let drop_unknown = voltage_drop(p, &mut f);
    // DRC-029..031: insulation distances, thermal power density, and requirements traceability.
    let insulation_unknown = crate::insulation::check(p, geo, &voltages, &mut f);
    let thermal_unknown = crate::requirements::thermal_power_density(p, &mut f);
    let req_trace = crate::requirements::trace_requirements(p, &mut f);
    // DRC-042..047: planes, screw heads, thermal vias, connector marking and pour edges (ADR-0111).
    let taps = crate::plane_return::Taps::new(p, geo);
    let return_unknown = crate::plane_return::check(p, geo, &taps, &mut f);
    crate::plane_webs::check(p, geo, &mut f);
    let hardware_unknown = crate::hardware_room::check(p, geo, &mut f);
    let pads_unknown = crate::thermal_pads::check(p, geo, &taps, &mut f);
    let marking_unknown = crate::connector_text::check(p, &mut f);
    crate::via_on_pour::check(p, geo, &mut f);

    let mut rules = vec![
        rule("DRC-001", "Minimum / net-class track width", format!("min {}; the class width except within {} of a pad of the net and where a target impedance sets the width", mm(c.min_track_width as f64), mm(FAN_OUT_NM)), "Project constraints"),
        rule("DRC-002", "Copper clearance", format!("min {}, net classes, net voltages and insulation (declared, or bounded by the supplies of the parts on a net), clearance-matrix cells, net-pair rules", mm(c.min_clearance as f64)), "Project constraints; IPC-2221B Table 6-1 and IEC 60664-1 for voltages (tables unverified against standard text)"),
        rule("DRC-003", "Shorts between nets", "", "EAK"),
        rule("DRC-004", "Unrouted connections", "physical copper connectivity incl. zone fill islands (0.1 mm raster)", "EAK"),
        rule("DRC-005", "Board edge clearance", format!("{} from the outline (arc edges flattened, chord error ≤ 10 µm) and from every board cut-out; non-plated holes keep the same distance", mm(c.board_edge_clearance as f64)), "Project constraints"),
        rule("DRC-006", "Drill size / annular ring", format!("drill ≥ {}, ring ≥ {}", mm(c.min_drill as f64), mm(c.min_annular_ring as f64)), "Project constraints"),
        rule("DRC-007", "Courtyard overlap", "", "EAK"),
        rule("DRC-008", "Track and pour current capacity", format!("current between the power parts of a net through its tracks in parallel (else the net current through each track), ΔT {} °C, IPC-2221 k 0.048 on outer / 0.024 on inner layers, copper weight of each track's own layer ({})", c.temp_rise_c, p.pcb.board.stackup.layers.iter().map(|l| format!("{} {} oz", l.layer.name(), l.copper_oz)).collect::<Vec<_>>().join(", ")), "IPC-2221 (via DESK audit; verified_against_standard = false)"),
        rule("DRC-009", "Board outline", "closed simple polygon", "EAK"),
        rule("DRC-010", "Schematic/PCB net consistency", "", "EAK"),
        rule("DRC-011", "Missing footprints", "", "EAK"),
        rule("DRC-012", "Dangling tracks", "", "EAK"),
        rule("DRC-013", "Zone islands", "", "EAK"),
        rule("DRC-014", "Thermal-relief spokes", format!("4 axis spokes per same-net pad; gap = zone clearance; spoke = net-class track width (≥ {}); ≥ {MIN_SPOKES} must land in fill; a spoke that cannot be min track width wide is left out of the fill; self-heating of the spoke necks at the current of the part, for pads in the current path; pads of parts carrying 2 A or more join solidly", mm(c.min_track_width as f64)), "EAK relief geometry; neck heating by steady conduction to both ends (textbook physics, not a standard)"),
        rule("DRC-015", "Silkscreen over soldermask openings", format!("legend ink ≥ {} from pad openings (mask expansion {})", mm(silk::MASK_CLEARANCE as f64), mm(p.manufacturing.mask_expansion as f64)), "EAK default (common fabricator practice, not an IPC value; unverified)"),
        rule("DRC-016", "Copper on layers of the stackup", "tracks, zones and via spans must use layers the stackup has", "EAK"),
        rule("DRC-017", "Plane layers carry a zone", "every plane layer needs at least one zone, and a routed board of more than two layers at least one ground zone", "EAK"),
        rule("DRC-018", "Copper-to-hole clearance", format!("round plated holes: other-net copper ≥ {} (min clearance) from drill edges, on the layers each hole spans", mm(c.min_clearance as f64)), "Project constraints"),
        rule("DRC-019", "Hole-to-hole spacing", format!("drill edges ≥ {} apart", mm(HOLE_TO_HOLE_MIN as f64)), "EAK default (common fabricator practice; unverified)"),
        rule("DRC-020", "Silkscreen-to-board-edge clearance", format!("legend ink ≥ {} inside the outline", mm(SILK_TO_EDGE_MIN as f64)), "EAK default (common fabricator practice; unverified)"),
        rule("DRC-021", "Keep-out regions", "tracks, vias and component pads may not touch a region that forbids them on its layers; copper pours are kept out of the fill. The antenna area of a radio module counts as such a region", "EAK (ADR-0042)"),
        rule("DRC-022", "Constraint-region track width", "tracks touching a region must be within its min/max track width", "EAK (ADR-0042)"),
        rule("DRC-023", "Silkscreen text and dimensions", format!("silk text and dimension labels ≥ {} high and drawable by the stroke font", mm(MIN_SILK_TEXT as f64)), "EAK default (common fabricator practice; unverified)"),
    ];
    rules.extend(crate::pairs::rules());
    rules.push(rule(
        "DRC-027",
        "Via current capacity",
        format!(
            "current between the power parts of a net through its vias in parallel (else the net current through each via), ΔT {} °C, plating {}",
            c.temp_rise_c,
            c.via_plating_um
                .map_or("not declared".into(), |t| format!("{t} µm"))
        ),
        verify::SOURCE_VIA,
    ));
    rules.push(rule(
        "DRC-028",
        "DC voltage drop",
        format!(
            "net current × copper-network resistance from the source pad to each sink pad against net_max_drop_v; conductor at ambient {} + ΔT {} °C",
            c.ambient_temp_c
                .map_or("not declared".into(), |t| format!("{t} °C")),
            c.temp_rise_c
        ),
        pathres::SOURCE_PATH,
    ));
    rules.push(rule(
        "DRC-029",
        "Insulation distances (clearance and creepage)",
        crate::insulation::PARAMETERS,
        crate::insulation::SOURCE,
    ));
    rules.push(rule(
        "DRC-030",
        "Thermal power density",
        crate::requirements::DRC_030_PARAMETERS,
        "EAK thermal heuristic",
    ));
    rules.push(rule(
        "DRC-031",
        "Executable requirements traceability",
        crate::requirements::DRC_031_PARAMETERS,
        "EAK RequirementSet",
    ));
    rules.push(rule(
        "DRC-032",
        "Copper zones of different nets",
        "gap between zone fills on one layer ≥ the largest of min clearance, net classes, declared voltages, net-pair rule, zone / zone matrix cell and both zone clearances; where zones overlap the smaller outline keeps its copper",
        "EAK (ADR-0070)",
    ));
    rules.push(rule(
        "DRC-033",
        "Via layer spans",
        format!("allowed: {}", c.allowed_via_spans()),
        "Project constraints (SetViaSpans); EAK (ADR-0070)",
    ));
    rules.push(rule(
        "DRC-034",
        "Slot and non-plated hole to copper clearance",
        format!(
            "copper of another net and zone fill ≥ {} (min clearance) from the edge of every slot; for a non-plated hole all copper, on every layer",
            mm(c.min_clearance as f64)
        ),
        "Project constraints; EAK (ADR-0079)",
    ));
    rules.push(rule(
        "DRC-035",
        "Slot dimensions",
        format!(
            "plated slot ≥ {} wide, non-plated slot ≥ {} wide, length ≥ 2 x width",
            mm(holes::MIN_PLATED_SLOT as f64),
            mm(holes::MIN_BARE_SLOT as f64)
        ),
        "EAK default (common fabricator practice; unverified)",
    ));
    rules.push(rule(
        "DRC-036",
        "Via in SMD pad",
        "no via copper on a surface-mount pad, of any net (error); on an exposed (thermal) pad or a tab the hole lies wholly inside or wholly outside (warning); not judged when the board's vias are declared filled and capped",
        "EAK default (common assembly practice; unverified)",
    ));
    rules.push(crate::silk_text::rule_info());
    rules.push(crate::reference::rule_info(p));
    rules.push(crate::protected::rule_info());
    rules.push(crate::pairs::group_rule());
    rules.push(crate::plane_return::rule_info());
    rules.push(crate::plane_webs::rule_info());
    rules.push(crate::hardware_room::rule_info());
    rules.push(crate::thermal_pads::rule_info());
    rules.push(crate::connector_text::rule_info());
    rules.push(crate::via_on_pour::rule_info());
    let not_implemented = vec![
        "Signal integrity beyond the checks of declared pairs and net classes with a target impedance (DRC-024 to 026, DRC-031, DRC-037, DRC-039): crosstalk, reflections, via stubs, losses and timing".into(),
        "DC voltage drop through copper zones (DRC-028 leaves a net with a pour UNKNOWN)".into(),
        "Thermal analysis and copper current density in zones (only relief-spoke width vs declared net current is checked)".into(),
        "Creepage paths longer than the straight distance (slots, cut-outs, board edges); DRC-029 uses the straight distance"
            .into(),
        "Solder-mask sliver and paste checks".into(),
        "Acid traps and copper slivers".into(),
        "Region clearance rules, keep-outs on silkscreen or mask layers, and priority between overlapping regions".into(),
        format!(
            "Clearance-matrix cells not enforced by this build: {}",
            unenforced_cells().join(", ")
        ),
    ];
    let mut limitations: Vec<String> = vec![
        "Zone fill is a 0.1 mm raster: a neck narrower than the minimum track width does not connect, and its width is known to within one raster step".into(),
        "Thermal reliefs: relief gap and spoke width are derived from the zone clearance and net class (no per-zone/per-pad relief settings in the IR yet; pads of power parts carrying 2 A or more connect solidly); vias and tracks connect solidly".into(),
        "Zone priority is fixed (smaller outline area wins, then net name, then id) and cannot be set per zone; a zone yields to the whole outline of a higher-priority zone, even where that zone has no fill".into(),
        "DRC-033 checks only which layers a via joins, not its drill against the declared span's drill, nor whether the fabricator can make the span".into(),
        "The autorouter routes every signal layer with through vias, and blind/buried vias of an allowed span (SetViaSpans) only where a through via does not fit. Via aspect ratio and drill-to-layer-span limits are not checked".into(),
        "Pad shapes: rectangle, circle, oval (no rounded-rectangle or custom polygons)".into(),
        "Arc tracks and arc board edges are checked as chords with at most 10 µm error; the autorouter avoids keep-out regions, the auto-placer does not (DRC-021 reports what it puts there)".into(),
        "Text and dimensions on the documentation layer are not fabricated and not checked; DRC-038 does not compare dimension drawings with other silk".into(),
        "The route tool, zone stitching and the autorouter keep the clearance-matrix cells of tracks and vias to copper, holes and the outline; zone fills keep those of zones to pads, tracks, vias and zones, not to holes, the outline or silkscreen (ADR-0046)".into(),
        "Differential pairs: skew counts tracks and the depth between layers at a layer change, not delays; the gap rule checks only the closest approach, not where the members run apart; impedance uses the positive member's width and is not checked on uncoupled segments; DRC-037 reports a pair that runs mostly uncoupled; the default skew limit of a pair with only a target impedance is EAK's, not that of an interface standard".into(),
        "Impedance estimates (DRC-026, DRC-031) leave out solder mask, plating and etch taper, which lower the impedance of outer tracks by some percent: a value near the upper limit may be in the band on the finished board, one near the lower limit may be out of it. On an inner layer between two dielectrics (a core and a prepreg) they use an effective permittivity: the exact value lies between those for the lower and the higher one (calc_impedance gives that range); permittivities more than a factor of 1.44 apart leave the rule UNKNOWN".into(),
        "DRC-039 judges only nets declared as a pair or in a net class with a target impedance: a fast net declared as neither is not checked (DRC-037 names those whose names say so)".into(),
        "DRC-036 takes any SMD pad at least 2 mm wide both ways, and one at least 1 mm wide at the centre of its part, for a thermal pad; whether vias are filled is what SetManufacturing declares".into(),
    ];
    limitations.extend(pathres::LIMITATIONS.iter().map(|l| l.to_string()));
    limitations.extend(crate::insulation::LIMITATIONS.iter().map(|l| l.to_string()));
    let nets: BTreeSet<String> = items.iter().map(|i| i.net.clone()).collect();
    limitations.extend(voltages.derivation(&nets));
    limitations.extend(undeclared_nets_not_evaluated(p));
    limitations.extend(crate::plane_return::limitations());
    limitations.push(crate::plane_webs::limitation());
    limitations.push(crate::hardware_room::limitation());
    limitations.push(crate::thermal_pads::limitation());
    limitations.push(crate::connector_text::limitation());
    limitations.extend(crate::current::limitations(&currents, &carried));
    let (no_current, no_voltage) = undeclared_nets(p, items, &voltages);
    let mut report = Report::new("DRC", p, rules, f, not_implemented, limitations);
    // Fail-closed: a current/voltage rule over nets with no declared value checked nothing for
    // those nets, so it is UNKNOWN (never PASS) until the value is declared (EVALUATION C1).
    if !no_current.is_empty() {
        let why = format!("no declared current for: {}", no_current.join(", "));
        report = report
            .degrade("DRC-008", CheckState::Unknown, &why)
            .degrade("DRC-014", CheckState::Unknown, &why)
            .degrade("DRC-027", CheckState::Unknown, &why);
    }
    if !no_voltage.is_empty() {
        let why = format!(
            "no declared voltage for: {} (net-class clearance was checked; voltage-based clearance was not)",
            no_voltage.join(", ")
        );
        report = report.degrade("DRC-002", CheckState::Unknown, &why);
    }
    if let Some(why) = group_unknown {
        report = report.degrade("DRC-040", CheckState::Unknown, &why);
    }
    if let Some(why) = plane_unknown {
        report = report.degrade("DRC-039", CheckState::Unknown, &why);
    }
    if !voltage_open.is_empty() {
        let more = voltage_open.len() - 1;
        let mut why = voltage_open.swap_remove(0);
        if more > 0 {
            why += &format!(" (and {more} more places)");
        }
        report = report.degrade("DRC-002", CheckState::Unknown, &why);
    }
    for (rule, why) in pair_unknown {
        report = report.degrade(rule, CheckState::Unknown, &why);
    }
    if let Some(why) = via_unknown {
        report = report.degrade("DRC-027", CheckState::Unknown, &why);
    }
    if let Some(why) = drop_unknown {
        report = report.degrade("DRC-028", CheckState::Unknown, &why);
    }
    if let Some(why) = insulation_unknown {
        report = report.degrade("DRC-029", CheckState::Unknown, &why);
    }
    for (rule, why) in [
        (crate::plane_return::RULE, return_unknown),
        (crate::hardware_room::RULE, hardware_unknown),
        (crate::thermal_pads::RULE, pads_unknown),
        (crate::connector_text::RULE, marking_unknown),
    ] {
        if let Some(why) = why {
            report = report.degrade(rule, CheckState::Unknown, &why);
        }
    }
    if let Some(why) = thermal_unknown {
        report = report.degrade("DRC-030", CheckState::Unknown, &why);
    }
    if !req_trace.unknown_reasons.is_empty() {
        report = report.degrade(
            "DRC-031",
            CheckState::Unknown,
            &req_trace.unknown_reasons.join("; "),
        );
    }
    if let Some(why) = eak_engineering::clearance::spacing_unknown(c) {
        report = report.degrade("DRC-002", CheckState::Unknown, &why);
    }
    // A configured clearance-matrix cell no rule enforces is reported, never assumed met.
    let unchecked: Vec<String> = c
        .clearance_matrix
        .iter()
        .filter(|cell| matrix_cell_rule(cell.a, cell.b).is_none())
        .map(|cell| {
            format!(
                "{} / {} ({})",
                cell.a.label(),
                cell.b.label(),
                mm(cell.clearance as f64)
            )
        })
        .collect();
    if !unchecked.is_empty() {
        let why = format!(
            "configured clearance-matrix cells this build does not check: {}",
            unchecked.join(", ")
        );
        report = report.degrade("DRC-002", CheckState::Unknown, &why);
    }
    report
}

/// DRC-027: each via on a net with a declared current against its IPC-2221 barrel capacity, with
/// the whole net current through that one via (as DRC-008 sizes every track for it). Returns why
/// it could not be evaluated.
fn via_current(p: &Project, flow: &BTreeSet<String>, f: &mut Vec<Finding>) -> Option<String> {
    let c = &p.constraints;
    let mut why = None;
    for v in p.pcb.vias.values() {
        let Some(&amps) = c.net_currents_a.get(&v.net) else {
            continue;
        };
        // Judged together with the vias beside it. With the plating not declared that check only
        // finds what fails with a generous one.
        if flow.contains(&v.net) {
            if c.via_plating_um.is_none() {
                why = Some("via_plating_um is not declared (SetEngineeringInputs)".into());
            }
            continue;
        }
        let drill = to_mm(v.drill);
        let rise = Some(c.temp_rise_c);
        let ch = verify::via_current(Some(amps), drill, c.via_plating_um, rise, 1);
        match ch.verdict {
            Verdict::Pass => {}
            Verdict::Fail => {
                let cap = ch.limit.unwrap_or(0.0);
                let id = &v.id;
                let msg = format!("via {id} carries {amps} A, above its {cap:.2} A capacity");
                f.push(
                    finding("DRC-027", Error, msg, vec![v.id.clone()], Some(v.position))
                        .measured(amps, "A")
                        .required(Bound::Max, cap, "A")
                        .fix(format!(
                            "Use a larger drill or several vias in parallel for net {} at via {}.",
                            v.net, v.id
                        )),
                );
            }
            Verdict::Unknown | Verdict::Blocked => why = Some(ch.reason),
        }
    }
    why
}

/// DRC-028: each net with an allowed drop (`net_max_drop_v`): net current × the copper-network
/// resistance from its source pad to its worst sink pad. Without a single power-output part the
/// worst pad pair bounds the drop for any source: it can pass, but exceeding it is UNKNOWN.
/// A power net with no allowed drop is UNKNOWN (fail-closed, like DRC-008 for undeclared
/// currents), never a pass. Returns why a net could not be evaluated.
fn voltage_drop(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let c = &p.constraints;
    let mut why = vec![];
    let mut power: BTreeSet<String> = crate::gates::power_nets(p).into_iter().collect();
    power.extend(pathres::driven_nets(p));
    let no_drop: Vec<String> = power
        .into_iter()
        .filter(|n| !n.is_empty() && !eak_engineering::power::is_reference_net(n))
        .filter(|n| !c.net_max_drop_v.contains_key(n))
        .collect();
    if !no_drop.is_empty() {
        why.push(format!(
            "missing input: allowed drop (net_max_drop_v) for power net {}",
            no_drop.join(", ")
        ));
    }
    for (net, &max) in &c.net_max_drop_v {
        let path = match pathres::net_path(p, net) {
            Ok(path) => path,
            Err((_, reason)) => {
                why.push(format!("{net}: {reason}"));
                continue;
            }
        };
        let Some(worst) = path.worst() else { continue };
        // Every sink shares the source's copper node: nothing to drop across.
        if worst.resistance_ohm <= 0.0 {
            continue;
        }
        let amps = c.net_currents_a.get(net).copied();
        let ch = verify::voltage_drop(amps, Some(worst.resistance_ohm), Some(max));
        let drop = ch.value.unwrap_or(0.0);
        match (ch.verdict, &path.source) {
            (Verdict::Pass, _) => {}
            (Verdict::Fail, Some(_)) => {
                let msg = format!(
                    "net {net}: up to {drop:.3} V drop from {} to {} ({:.1} mΩ), above the allowed {max} V",
                    worst.from,
                    worst.to,
                    worst.resistance_ohm * 1e3
                );
                f.push(
                    finding("DRC-028", Error, msg, vec![worst.to_footprint.clone()], Some(worst.at))
                        .measured(drop, "V")
                        .required(Bound::Max, max, "V")
                        .fix(format!(
                            "Widen or shorten the {net} copper between {} and {}, add parallel copper or a pour, or use heavier copper.",
                            worst.from, worst.to
                        )),
                );
            }
            (Verdict::Fail, None) => why.push(format!(
                "{net}: missing input: source pad (no single part drives the net through a power-output pin); the worst pad pair {} – {} drops {drop:.3} V, above {max} V",
                worst.from, worst.to
            )),
            (Verdict::Unknown | Verdict::Blocked, _) => why.push(format!("{net}: {}", ch.reason)),
        }
    }
    (!why.is_empty()).then(|| why.join("; "))
}
/// The rule that enforces a clearance-matrix cell, `None` when no rule does (Phase 1 C5,
/// ADR-0046). Copper pairs, zone fills to other copper included, are DRC-002 (between different nets), zone to zone DRC-032, copper to
/// holes DRC-018 (DRC-034 for slots and non-plated holes), holes to holes DRC-019, copper to the outline DRC-005 and silkscreen to the
/// outline DRC-020.
pub fn matrix_cell_rule(a: ObjectClass, b: ObjectClass) -> Option<&'static str> {
    use ObjectClass::*;
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let copper = |k: ObjectClass| matches!(k, Track | SmdPad | ThPad | Via);
    match (a, b) {
        (x, y) if copper(x) && copper(y) => Some("DRC-002"),
        (x, Zone) if copper(x) => Some("DRC-002"),
        (Zone, Zone) => Some("DRC-032"),
        (x, Hole) if copper(x) => Some("DRC-018"),
        (Hole, Hole) => Some("DRC-019"),
        (x, Outline) if copper(x) => Some("DRC-005"),
        (Outline, Silk) => Some("DRC-020"),
        _ => None,
    }
}

/// Every unordered class pair no rule enforces, as `a / b` labels.
pub fn unenforced_cells() -> Vec<String> {
    let all = ObjectClass::ALL;
    let mut out = vec![];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i..] {
            if matrix_cell_rule(*a, *b).is_none() {
                out.push(format!("{} / {}", a.label(), b.label()));
            }
        }
    }
    out
}

/// Copper nets with no declared current, and with no voltage: neither declared, nor bounded by the
/// supplies of the parts on them (a reference net is 0 V).
fn undeclared_nets(
    p: &Project,
    items: &[copper::CopperItem],
    voltages: &Voltages,
) -> (Vec<String>, Vec<String>) {
    let c = &p.constraints;
    let nets: BTreeSet<String> = items
        .iter()
        .map(|i| i.net.clone())
        .filter(|n| !n.is_empty())
        .collect();
    let missing = |declared: &dyn Fn(&String) -> bool| -> Vec<String> {
        nets.iter().filter(|n| !declared(n)).cloned().collect()
    };
    (
        missing(&|n| c.net_currents_a.contains_key(n)),
        missing(&|n| voltages.known(n)),
    )
}

/// Nets on the board with no declared current or voltage: DRC-008 / DRC-014 current capacity and
/// the voltage part of DRC-002 evaluate nothing for them. Listed per net so a clean report is
/// never read as "current and voltage rules passed".
pub fn undeclared_nets_not_evaluated(p: &Project) -> Vec<String> {
    let c = &p.constraints;
    let nets: BTreeSet<String> = copper::items(p)
        .into_iter()
        .map(|i| i.net)
        .filter(|n| !n.is_empty())
        .collect();
    let no_current: Vec<&str> = nets
        .iter()
        .filter(|n| !c.net_currents_a.contains_key(*n))
        .map(String::as_str)
        .collect();
    let voltages = Voltages::new(p);
    let no_voltage: Vec<&str> = nets
        .iter()
        .filter(|n| !voltages.known(n))
        .map(String::as_str)
        .collect();
    let mut out = Vec::new();
    if !no_current.is_empty() {
        out.push(format!(
            "NOT EVALUATED: DRC-008 track current capacity and DRC-014 relief current for nets without a declared current: {}",
            no_current.join(", ")
        ));
    }
    if !no_voltage.is_empty() {
        out.push(format!(
            "NOT EVALUATED: DRC-002 voltage-based clearance (IPC-2221B) for nets without a declared voltage (net-class clearance still applies): {}",
            no_voltage.join(", ")
        ));
    }
    out
}

/// DRC-023 minimum silkscreen character height (EAK default, common fabricator practice;
/// unverified).
pub const MIN_SILK_TEXT: Nm = silk::MIN_TEXT_HEIGHT;

fn region_object_name(o: RegionObject) -> &'static str {
    match o {
        RegionObject::Tracks => "tracks",
        RegionObject::Vias => "vias",
        RegionObject::Components => "component pads",
        RegionObject::Zones => "copper pours",
    }
}

fn region_width_range(r: &eak_core::Region) -> String {
    match (r.min_track_width, r.max_track_width) {
        (Some(lo), Some(hi)) => format!("{} to {}", mm(lo as f64), mm(hi as f64)),
        (Some(lo), None) => format!("at least {}", mm(lo as f64)),
        (None, Some(hi)) => format!("at most {}", mm(hi as f64)),
        (None, None) => "any width".into(),
    }
}

/// Distance from a copper core to the boundary of the closed `ring`, with a point to report it
/// at; minus infinity when the core reaches inside the ring (or the ring lies inside a polygon
/// core).
fn core_to_ring(core: &Core, ring: &[Point]) -> (f64, Point) {
    let segs: Vec<(Point, Point)> = match core {
        Core::Segment(a, b) => vec![(*a, *b)],
        Core::Polygon(poly) => (0..poly.len())
            .map(|i| (poly[i], poly[(i + 1) % poly.len()]))
            .collect(),
    };
    let Some(&(first, _)) = segs.first() else {
        return (f64::INFINITY, Point::default());
    };
    if let (Core::Polygon(poly), Some(r0)) = (core, ring.first()) {
        if point_in_polygon(*r0, poly) {
            return (f64::NEG_INFINITY, *r0);
        }
    }
    let mut best = (f64::INFINITY, first);
    for &(a, b) in &segs {
        if point_in_polygon(a, ring) {
            return (f64::NEG_INFINITY, a);
        }
        for (k, &c0) in ring.iter().enumerate() {
            let c1 = ring[(k + 1) % ring.len()];
            let d = segment_segment_distance(a, b, c0, c1);
            if d < best.0 {
                best = (d, a);
            }
        }
    }
    best
}

/// DRC-019 minimum drill-edge to drill-edge spacing (EAK default, unverified); the autorouter
/// keeps the same value.
pub const HOLE_TO_HOLE_MIN: Nm = eak_engineering::clearance::HOLE_TO_HOLE_MIN;
/// DRC-020 minimum legend-to-board-edge clearance (EAK default, unverified).
pub const SILK_TO_EDGE_MIN: Nm = silk::EDGE_CLEARANCE;

/// Minimum number of relief spokes that must land in zone fill.
pub const MIN_SPOKES: usize = 2;

/// Hottest point of relief necks of `width_mm` in total and `length_mm` long, above the copper at
/// both their ends: ΔT = ρ·J²·L² / (8·k). A neck is far too short for the IPC-2221 formula, which
/// describes a long track that loses its heat to the air. `None` without copper.
fn neck_rise_c(amps: f64, width_mm: f64, oz: f64, length_mm: f64) -> Option<f64> {
    /// Resistivity of copper at 100 °C, and its thermal conductivity.
    const RHO_OHM_M: f64 = 2.26e-8;
    const K_W_PER_M_K: f64 = 385.0;
    let area_m2 = width_mm * 1e-3 * oz * 34.8e-6;
    if area_m2 <= 0.0 {
        return None;
    }
    let density = amps / area_m2;
    Some(RHO_OHM_M * (density * length_mm * 1e-3).powi(2) / (8.0 * K_W_PER_M_K))
}

/// DRC-014 for one zone fill: spoke count, spoke width and current capacity per relief.
fn thermal_reliefs(p: &Project, fill: &copper::ZoneFill) -> Vec<Finding> {
    let c = &p.constraints;
    let mut f = Vec::new();
    // With the power parts of the net known, only their pads carry the load: a capacitor or a gate
    // resistor on the same net does not.
    let known = !power_path::of_board(p)
        .trunk_terminals(&fill.net)
        .is_empty();
    let power = current::power_pads(p);
    for rel in &fill.reliefs {
        let name = p
            .pcb
            .footprints
            .get(&rel.footprint_id)
            .map_or(rel.footprint_id.as_str(), |fp| fp.refdes.as_str());
        let name = format!("{name}.{}", rel.pad);
        let objs = vec![rel.footprint_id.clone(), fill.zone_id.clone()];
        let n = rel.connected_spokes();
        if n < MIN_SPOKES {
            f.push(finding(
                "DRC-014",
                Warning,
                format!(
                    "thermal relief of {name} in zone {} lands {n} of {} spokes in the fill (minimum {MIN_SPOKES})",
                    fill.zone_id,
                    rel.spokes.len()
                ),
                objs.clone(),
                Some(rel.center),
            )
            .fix(format!(
                "Free the sides of {name}: move the tracks, vias or parts of other nets that cut its spokes, or draw the outline of zone {} further past the pad. A track from the pad into the fill also carries the current.",
                fill.zone_id
            )));
        }
        for s in rel.spokes.iter().filter(|s| s.connected) {
            if s.width < c.min_track_width {
                f.push(finding(
                    "DRC-014",
                    Error,
                    format!(
                        "thermal spoke {:?} of {name} is {} wide on the fill raster, below the minimum track width {}",
                        s.dir,
                        mm(s.width as f64),
                        mm(c.min_track_width as f64)
                    ),
                    objs.clone(),
                    Some(rel.center),
                )
                .fix(format!(
                    "Move what squeezes the spoke at {name}, or set the track width of the {} net class (UpsertNetClass) to at least {} so that the spoke is drawn wide enough.",
                    fill.net,
                    mm(c.min_track_width as f64)
                )));
            }
        }
        let amps = if known {
            power.get(&(rel.footprint_id.clone(), rel.pad.clone()))
        } else {
            c.net_currents_a.get(&fill.net)
        };
        let Some(&amps) = amps else {
            continue;
        };
        if n == 0 {
            continue;
        }
        let oz = p.pcb.board.stackup.copper_oz(fill.layer).unwrap_or(0.0);
        let gap = p.pcb.zones.get(&fill.zone_id).map_or(0, |z| z.clearance);
        let have = to_mm(rel.connected_width());
        match neck_rise_c(amps, have, oz, to_mm(gap)) {
            Some(rise) if rise <= c.temp_rise_c => {}
            Some(rise) => f.push(finding(
                "DRC-014",
                // Warning, not error: with the parts of the net unknown, the full net current is
                // only an upper bound on what this pad carries.
                Warning,
                format!("thermal relief of {name} has {n} spoke(s) totalling {have:.3} mm: {amps:.2} A on {} heats their necks by {rise:.0} °C (allowed {} °C) if all of it flows through this pad; widen the {} net class", fill.net, c.temp_rise_c, fill.net),
                objs.clone(),
                Some(rel.center),
            )
            .fix(format!(
                "Widen the track width of the {} net class (UpsertNetClass): the spokes take that width. Or join {name} to the fill with extra tracks. If this pad carries less than {amps:.2} A, declare the current of {} (SetNetCurrent) as it is.",
                fill.net, fill.net
            ))),
            None => f.push(finding(
                "DRC-014",
                Error,
                format!("the copper weight of {} is not known: the relief of {name} cannot be sized", fill.layer.name()),
                objs.clone(),
                Some(rel.center),
            )
            .fix(format!(
                "Give {} its copper weight in the stack-up (SetStackup).",
                fill.layer.name()
            ))),
        }
    }
    f
}

/// DRC-015: legend ink on `side` that overlaps (error) or comes within `clearance`
/// (warning) of a soldermask opening. One finding per offending opening.
pub fn silk_over_openings(
    strokes: &[silk::Stroke],
    openings: &[silk::Opening],
    clearance: Nm,
    side: Side,
) -> Vec<Finding> {
    let mut f = Vec::new();
    for o in openings {
        let ob = o.shape.bbox().inflate(clearance);
        let worst = strokes
            .iter()
            .filter(|s| s.shape().bbox().intersects(&ob))
            .map(|s| distance(&s.shape(), &o.shape))
            .fold(f64::INFINITY, f64::min);
        if worst >= clearance as f64 - 1.0 {
            continue;
        }
        let (severity, what) = if worst <= 0.0 {
            (Error, "overlaps".to_string())
        } else {
            (Warning, format!("is {} from", mm(worst)))
        };
        f.push(finding(
            "DRC-015",
            severity,
            format!(
                "{side:?} silkscreen {what} the soldermask opening of {}.{} (minimum {})",
                o.refdes,
                o.pad,
                mm(clearance as f64)
            ),
            vec![o.footprint_id.clone()],
            None,
        ));
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{CopperLayer, FootprintInstance, Point, Rotation, Zone};
    use eak_engineering::copper::pad_shape;

    /// 20 × 20 mm board, one single-pad THT footprint "J1" on GND at (10, 10) and a bottom
    /// GND zone with the given outline.
    fn board(zone: &[Point]) -> Project {
        let mut p = Project::new("drc");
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
        p.pcb.footprints.insert(
            "fp".into(),
            FootprintInstance {
                id: "fp".into(),
                symbol_id: "sym".into(),
                component_id: def.id.clone(),
                refdes: "J1".into(),
                position: Point::mm(10.0, 10.0),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: [("1".to_string(), "GND".to_string())].into(),
                locked: false,
            },
        );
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

    /// Regression: DRC-008 sized inner-layer tracks with the external IPC-2221 constant, passing a
    /// buried 0.5 mm track at 1 A / 1 oz / 10 °C that needs about 0.78 mm.
    #[test]
    fn inner_layer_track_current_uses_the_internal_constant() {
        let mut p = Project::new("inner");
        let four = eak_core::Stackup::multilayer(4, 1_600_000, 1.0, 1.0, "FR-4", 4.5);
        p.pcb.board.stackup = four;
        p.constraints.temp_rise_c = 10.0;
        p.constraints.net_currents_a.insert("PWR".into(), 1.0);
        let drc008 = |layer: CopperLayer| {
            let mut q = p.clone();
            q.pcb.tracks.insert(
                "t".into(),
                eak_core::Track {
                    id: "t".into(),
                    layer,
                    width: 500_000,
                    a: Point::mm(2.0, 2.0),
                    b: Point::mm(12.0, 2.0),
                    net: "PWR".into(),
                    arc_deg: None,
                },
            );
            run(&q)
                .findings
                .into_iter()
                .filter(|f| f.rule_id == "DRC-008" && f.severity == Error)
                .count()
        };
        assert_eq!(drc008(CopperLayer::Top), 0);
        assert_eq!(drc008(CopperLayer::Inner(1)), 1);
    }

    /// Two bottom zones, "z" (GND) and "z2" (PWR, x from `x0` to 19 mm), each with a track of its
    /// net so its fill is kept.
    fn two_zones(x0: f64) -> Project {
        let rect = |x0: f64, x1: f64| {
            vec![
                Point::mm(x0, 2.0),
                Point::mm(x1, 2.0),
                Point::mm(x1, 18.0),
                Point::mm(x0, 18.0),
            ]
        };
        let mut p = board(&rect(2.0, 12.0));
        let mut z2 = p.pcb.zones["z"].clone();
        z2.id = "z2".into();
        z2.net = "PWR".into();
        z2.outline = rect(x0, 19.0);
        p.pcb.zones.insert("z2".into(), z2);
        p.pcb.tracks.insert(
            "t".into(),
            eak_core::Track {
                id: "t".into(),
                layer: CopperLayer::Bottom,
                width: 250_000,
                a: Point::mm(17.0, 9.0),
                b: Point::mm(17.0, 11.0),
                net: "PWR".into(),
                arc_deg: None,
            },
        );
        p
    }

    fn drc032(p: &Project, geo: &BoardGeometry) -> Vec<Finding> {
        let mut f = run_with(p, geo).findings;
        f.retain(|f| f.rule_id == "DRC-032");
        f
    }

    #[test]
    fn zone_fills_of_different_nets_that_touch_or_come_too_close_are_errors() {
        // The fill cuts overlapping zones apart: nothing to report.
        let p = two_zones(10.0);
        let geo = BoardGeometry::build(&p);
        assert_eq!(geo.fills.len(), 2);
        assert!(drc032(&p, &geo).is_empty());

        // Forced: each zone filled as if the other did not exist.
        let forced = |p: &Project| {
            let mut geo = BoardGeometry::build(p);
            for (k, other) in ["z2", "z"].into_iter().enumerate() {
                let mut q = p.clone();
                q.pcb.zones.remove(other);
                geo.fills[k] = BoardGeometry::build(&q).fills.remove(0);
            }
            geo
        };
        let geo = forced(&p);
        let f = drc032(&p, &geo);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].severity, Error);
        assert!(f[0].message.contains("touches"), "{}", f[0].message);
        assert_eq!(f[0].objects, vec!["z".to_string(), "z2".to_string()]);
        assert_eq!(run_with(&p, &geo).state_of("DRC-032"), CheckState::Fail);

        // 0.2 mm between outlines whose zones ask for 0.3 mm.
        let p = two_zones(12.2);
        let f = drc032(&p, &forced(&p));
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].message.contains("is 0."), "{}", f[0].message);
        assert!(drc032(&p, &BoardGeometry::build(&p)).is_empty());

        // One net: overlap is fine.
        let mut p = two_zones(10.0);
        p.pcb.zones.get_mut("z2").unwrap().net = "GND".into();
        assert!(drc032(&p, &forced(&p)).is_empty());
    }

    #[test]
    fn a_via_span_the_board_does_not_allow_is_an_error() {
        let mut p = Project::new("spans");
        p.pcb.board.stackup = eak_core::Stackup::multilayer(16, 1_600_000, 1.0, 0.5, "FR-4", 4.5);
        for (id, to) in [
            ("blind", CopperLayer::Inner(2)),
            ("through", CopperLayer::Bottom),
        ] {
            p.pcb.vias.insert(
                id.into(),
                eak_core::Via {
                    id: id.into(),
                    position: Point::mm(5.0, 5.0),
                    drill: 300_000,
                    diameter: 600_000,
                    net: "N".into(),
                    from: CopperLayer::Top,
                    to,
                },
            );
        }
        let drc033 = |p: &Project| {
            let mut f = run(p).findings;
            f.retain(|f| f.rule_id == "DRC-033");
            f
        };
        let f = drc033(&p);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].severity, Error);
        assert_eq!(f[0].objects, vec!["blind".to_string()]);
        assert!(f[0].message.contains("F.Cu-In2.Cu"), "{}", f[0].message);
        // Declaring the span (either way round) allows it.
        p.constraints.via_spans.push(eak_core::ViaSpanRule {
            from: CopperLayer::Inner(2),
            to: CopperLayer::Top,
            drill: 300_000,
            diameter: 600_000,
        });
        assert!(drc033(&p).is_empty());
    }

    #[test]
    fn undeclared_current_and_voltage_are_unknown_not_pass() {
        let p = board(&[
            Point::mm(0.0, 0.0),
            Point::mm(20.0, 0.0),
            Point::mm(20.0, 20.0),
            Point::mm(0.0, 20.0),
        ]);
        let r = run(&p);
        assert_eq!(r.state_of("DRC-008"), CheckState::Unknown);
        // The only net is ground, which is 0 V without a declaration.
        assert_ne!(r.state_of("DRC-002"), CheckState::Unknown);
        assert!(!r.overall.certifies());
        let mut q = p.clone();
        q.constraints.net_currents_a.insert("GND".into(), 1.0);
        q.pcb.tracks.insert(
            "t".into(),
            eak_core::Track {
                id: "t".into(),
                layer: CopperLayer::Bottom,
                width: 500_000,
                a: Point::mm(2.0, 2.0),
                b: Point::mm(5.0, 2.0),
                net: "SIG".into(),
                arc_deg: None,
            },
        );
        q.constraints.net_currents_a.insert("SIG".into(), 0.1);
        let r = run(&q);
        assert_eq!(r.state_of("DRC-002"), CheckState::Unknown);
        q.constraints.net_voltages_v.insert("SIG".into(), 3.3);
        let r = run(&q);
        assert_ne!(r.state_of("DRC-008"), CheckState::Unknown);
        assert_ne!(r.state_of("DRC-002"), CheckState::Unknown);
    }

    fn drc014(p: &Project) -> Vec<Finding> {
        run(p)
            .findings
            .into_iter()
            .filter(|f| f.rule_id == "DRC-014")
            .collect()
    }

    #[test]
    fn well_connected_relief_passes_and_rules_are_declared() {
        let p = board(&[
            Point::mm(1.0, 1.0),
            Point::mm(19.0, 1.0),
            Point::mm(19.0, 19.0),
            Point::mm(1.0, 19.0),
        ]);
        let r = run(&p);
        assert!(r.findings.iter().all(|f| f.rule_id != "DRC-014"));
        assert!(r.findings.iter().all(|f| f.rule_id != "DRC-015"));
        for id in ["DRC-014", "DRC-015"] {
            assert!(r.rules.iter().any(|x| x.id == id));
        }
        assert!(r.limitations.iter().any(|l| l.contains("Thermal reliefs")));
    }

    #[test]
    fn starved_relief_and_undersized_spokes_are_reported() {
        // Zone strip starting right of the pad edge: only the +X spoke lands.
        let mut p = board(&[
            Point::mm(9.0, 9.6),
            Point::mm(19.0, 9.6),
            Point::mm(19.0, 10.4),
            Point::mm(9.0, 10.4),
        ]);
        let f = drc014(&p);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].severity, Warning);
        assert!(f[0].message.contains("J1.1") && f[0].message.contains("1 of 4"));
        // At 5 A the pads join solidly, and no spoke is left to starve.
        p.constraints.net_currents_a.insert("GND".into(), 5.0);
        assert!(drc014(&p).is_empty());
        // 0.3 mm of 1 oz copper, 0.2 mm long, 10 A: 2.26e-8 (9.58e8 x 2e-4)^2 / (8 x 385).
        let rise = neck_rise_c(10.0, 0.3, 1.0, 0.2).unwrap();
        assert!((rise - 0.269).abs() < 0.002, "{rise}");
        assert_eq!(neck_rise_c(10.0, 0.3, 0.0, 0.2), None);
    }

    #[test]
    fn a_high_current_pour_joins_its_pads_solidly() {
        let mut p = board(&[
            Point::mm(1.0, 1.0),
            Point::mm(19.0, 1.0),
            Point::mm(19.0, 19.0),
            Point::mm(1.0, 19.0),
        ]);
        p.constraints.net_currents_a.insert("GND".into(), 5.0);
        let zone = p.pcb.zones.keys().next().unwrap().clone();
        let joined = |p: &Project| {
            let fill = copper::fill_zone(p, &zone, &copper::items(p)).unwrap();
            fill.reliefs.is_empty()
        };
        assert!(joined(&p));
        assert!(drc014(&p).is_empty(), "{:?}", drc014(&p));
        p.constraints.net_currents_a.insert("GND".into(), 0.5);
        assert!(!joined(&p));
    }

    #[test]
    fn silkscreen_over_or_near_an_opening_is_reported_once_per_opening() {
        let o = silk::Opening {
            footprint_id: "fp".into(),
            refdes: "U1".into(),
            pad: "3".into(),
            shape: pad_shape(
                Point::mm(5.0, 0.0),
                Rotation::R0,
                eak_core::PadShape::Rect,
                1_000_000,
                1_000_000,
            ),
        };
        let line = |y: f64| silk::Stroke {
            a: Point::mm(0.0, y),
            b: Point::mm(10.0, y),
            width: silk::LINE_WIDTH,
        };
        let check = |s: &[silk::Stroke]| {
            silk_over_openings(s, std::slice::from_ref(&o), silk::MASK_CLEARANCE, Side::Top)
        };
        let over = check(&[line(0.0), line(0.2)]);
        assert_eq!(over.len(), 1);
        assert_eq!(over[0].severity, Error);
        assert!(over[0].message.contains("U1.3"));
        // Ink edge 0.05 mm from the opening: closer than the 0.1 mm minimum.
        let near = check(&[line(0.625)]);
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].severity, Warning);
        assert!(check(&[line(0.8)]).is_empty());
        // The clipped legend model is clean against the same opening.
        let clipped = silk::clip(&line(0.0), std::slice::from_ref(&o), silk::MASK_CLEARANCE);
        assert!(!clipped.is_empty());
        assert!(check(&clipped).is_empty());
    }

    #[test]
    fn generated_legend_is_clean_against_its_own_openings() {
        let mut p = board(&[]);
        p.pcb.zones.clear();
        // Move J1's courtyard outline over its own pad by shrinking the courtyard.
        let def = p.library.values_mut().next().unwrap();
        def.footprint.courtyard_half_w = 500_000;
        def.footprint.courtyard_half_h = 500_000;
        let raw = silk::raw_legend(&p, Side::Top);
        let openings = silk::mask_openings(&p, CopperLayer::Top);
        assert!(!silk_over_openings(&raw, &openings, silk::MASK_CLEARANCE, Side::Top).is_empty());
        let r = run(&p);
        assert!(
            r.findings.iter().all(|f| f.rule_id != "DRC-015"),
            "{:?}",
            r.findings
        );
        assert!(!silk::legend(&p, Side::Top).is_empty());
    }
}
