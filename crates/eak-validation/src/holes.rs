//! Drilled holes and the spacing rules around them, shared by DRC (project constraints) and
//! DFM (fabrication profile): copper-to-hole (DRC-018, DRC-034 for slots and non-plated holes),
//! hole-to-hole (DRC-019 / DFM-005), non-plated hole to board edge (DRC-005), slot dimensions
//! (DRC-035) and silkscreen-to-board-edge (DRC-020).

use crate::fast::{Board, Focus};
use crate::report::{finding, Finding, Severity::*};
use eak_core::geom::{point_in_polygon, to_mm};
use eak_core::{CopperLayer, Nm, ObjectClass, Point, Rect, Side};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{distance, Core, Shape};
use eak_engineering::spatial::Grid;
use eak_engineering::via_in_pad::{smd_pads, PadUse};
use std::collections::BTreeSet;

pub use eak_engineering::copper::object_class;

// The hole list is part of the one board geometry (ADR-0052); re-exported for DFM and tests.
pub use eak_engineering::board::{holes, Hole};

/// DRC-035 narrowest plated slot (EAK default, common fabricator practice, unverified).
pub const MIN_PLATED_SLOT: Nm = 500_000;
/// DRC-035 narrowest non-plated slot (EAK default, common fabricator practice, unverified).
pub const MIN_BARE_SLOT: Nm = 1_000_000;

/// The rule that owns copper clearance to `h`: DRC-034 for slots and non-plated holes, DRC-018
/// for round plated holes.
fn copper_rule(h: &Hole) -> &'static str {
    if h.is_slot() || !h.plated {
        "DRC-034"
    } else {
        "DRC-018"
    }
}

fn hole_name(h: &Hole) -> &'static str {
    match (h.plated, h.is_slot()) {
        (true, false) => "hole",
        (true, true) => "slot",
        (false, false) => "non-plated hole",
        (false, true) => "non-plated slot",
    }
}

fn mm(v: f64) -> String {
    format!("{:.3} mm", v / 1e6)
}

/// DRC-018 / DRC-034: copper of another net (or unconnected copper) closer than `min` to the edge
/// of a hole, on the layers the hole's own copper spans; for a non-plated hole any copper, on every
/// layer. The clearance-matrix cell between
/// holes and the copper item's class raises `min` for that item (Phase 1 C5, ADR-0046).
pub(crate) fn copper_to_hole(b: &Board, focus: &Focus, min: Nm) -> Vec<Finding> {
    let items = &b.geo.copper;
    let cells = &b.p.constraints;
    let reach_min = ObjectClass::ALL
        .iter()
        .filter_map(|k| cells.matrix_cell(ObjectClass::Hole, *k))
        .fold(min, Nm::max);
    let mut f = Vec::new();
    for h in &b.geo.holes {
        // The layers whose copper has to keep clear: those of the hole's own, or all of them.
        let own = b.of.get(h.object_id.as_str()).into_iter().flatten();
        let layers: BTreeSet<CopperLayer> = match h.plated {
            true => own
                .map(|i| &items[*i])
                .filter(|it| h.is_owner(it))
                .map(|it| it.layer)
                .collect(),
            false => b.index.layers().collect(),
        };
        let whole = focus.has(&h.object_id);
        let hs = h.shape();
        let reach = hs.bbox().inflate(reach_min);
        let mut seen = BTreeSet::new();
        let mut near: Vec<usize> = layers
            .iter()
            .flat_map(|l| b.index.near(*l, &reach))
            .collect();
        near.sort_unstable();
        for k in near {
            let it = &items[k];
            if h.is_owner(it) || !(whole || focus.has(&it.object_id)) {
                continue;
            }
            if !h.net.is_empty() && it.net == h.net {
                continue;
            }
            let min = cells
                .matrix_cell(ObjectClass::Hole, b.classes[k])
                .map_or(min, |m| m.max(min));
            let d = distance(&hs, &it.shape);
            if d < min as f64 - 1.0 && seen.insert(it.label()) {
                f.push(
                    finding(
                        copper_rule(h),
                        Error,
                        format!(
                            "{} ({}) is {} from the {} of {} on {} (minimum {})",
                            it.label(),
                            it.net,
                            mm(d.max(0.0)),
                            hole_name(h),
                            h.label,
                            it.layer.name(),
                            mm(min as f64)
                        ),
                        vec![h.object_id.clone(), it.object_id.clone()],
                        Some(h.center),
                    )
                    .key(&format!("{}|{}", h.pad, it.label()))
                    .mm_min(d.max(0.0) / 1e6, to_mm(min))
                    .fix(format!(
                        "Move {} or the hole of {} apart to leave at least {} between the copper and the drill edge.",
                        it.label(),
                        h.label,
                        mm(min as f64)
                    )),
                );
            }
        }
    }
    f
}

/// DRC-034 for zone fills: filled copper closer than `min` to a slot or non-plated hole, measured
/// to the filled cells the Gerber emits. The fill keeps this distance itself, so a finding means
/// that it failed to.
pub(crate) fn fill_to_hole(b: &Board, focus: &Focus, min: Nm) -> Vec<Finding> {
    let g = b.geo;
    let mut f = Vec::new();
    let special = |h: &&Hole| h.is_slot() || !h.plated;
    if !g.holes.iter().any(|h| special(&h)) {
        return f;
    }
    for (fill, rects) in g.fills.iter().zip(&b.rects) {
        let whole = focus.has(&fill.zone_id);
        for h in g.holes.iter().filter(special) {
            if h.plated && !h.net.is_empty() && h.net == fill.net {
                continue;
            }
            if !whole && !focus.has(&h.object_id) {
                continue;
            }
            if let Some((d, _)) = rects.nearest(&h.shape(), min as f64 - 1.0) {
                f.push(
                    finding(
                        "DRC-034",
                        Error,
                        format!(
                            "copper of zone {} ({}) is {} from the {} of {} on {} (minimum {})",
                            fill.zone_id,
                            fill.net,
                            mm(d.max(0.0)),
                            hole_name(h),
                            h.label,
                            fill.layer.name(),
                            mm(min as f64)
                        ),
                        vec![h.object_id.clone(), fill.zone_id.clone()],
                        Some(h.center),
                    )
                    .key(&format!("{}|zone {}", h.pad, fill.zone_id))
                    .mm_min(d.max(0.0) / 1e6, to_mm(min))
                    .fix(format!(
                        "Redraw zone {} at least {} away from {}.",
                        fill.zone_id,
                        mm(min as f64),
                        h.label
                    )),
                );
            }
        }
    }
    f
}

/// DRC-005 for non-plated holes, which have no copper for the copper-to-edge check to find: the
/// hole edge must stay `min` inside the outline and away from every cut-out.
pub(crate) fn bare_hole_to_edge(g: &BoardGeometry, focus: &Focus, min: Nm) -> Vec<Finding> {
    let mut f = Vec::new();
    if g.outline.len() < 3 {
        return f;
    }
    let bare = g.holes.iter().filter(|h| !h.plated);
    for h in bare.filter(|h| focus.has(&h.object_id)) {
        let hs = h.shape();
        let to_ring = |ring: &Vec<Point>| {
            (0..ring.len())
                .map(|i| Shape {
                    core: Core::Segment(ring[i], ring[(i + 1) % ring.len()]),
                    radius: 0.0,
                })
                .map(|e| distance(&hs, &e))
                .fold(f64::INFINITY, f64::min)
        };
        let off_board = !point_in_polygon(h.center, &g.outline)
            || g.cutouts.iter().any(|c| point_in_polygon(h.center, c));
        let d = if off_board {
            0.0
        } else {
            let cuts = g.cutouts.iter().map(to_ring);
            cuts.fold(to_ring(&g.outline), f64::min)
        };
        if d < min as f64 - 1.0 {
            f.push(
                finding(
                    "DRC-005",
                    Error,
                    format!(
                        "the {} of {} is {} from the board edge or a cut-out (minimum {})",
                        hole_name(h),
                        h.label,
                        mm(d.max(0.0)),
                        mm(min as f64)
                    ),
                    vec![h.object_id.clone()],
                    Some(h.center),
                )
                .key(&format!("hole:{}", h.pad))
                .mm_min(d.max(0.0) / 1e6, to_mm(min))
                .fix(format!(
                    "Move {} so its hole is at least {} inside the board edge.",
                    h.label,
                    mm(min as f64)
                )),
            );
        }
    }
    f
}

/// DRC-036: vias that touch an SMD pad, of any net, once for each pad and via: an error unless the
/// board's vias are filled and capped. Exposed pads and tabs are left out where the hole lies wholly
/// inside: those vias are there on purpose.
pub(crate) fn via_in_pad(b: &Board, focus: &Focus) -> Vec<Finding> {
    let p = b.p;
    let filled = p.manufacturing.vias_filled_capped;
    let stack = &p.pcb.board.stackup;
    let pads = smd_pads(p, &b.geo.copper);
    let grid = Grid::new(pads.iter().map(|x| x.shape().bbox()).collect());
    let mut f = Vec::new();
    for v in p.pcb.vias.values() {
        let span = (v.from, v.to);
        let whole = focus.has(&v.id);
        let round = Rect::centered(v.position, v.diameter + 2, v.diameter + 2);
        for pad in grid.near(&round).into_iter().map(|k| &pads[k]) {
            if !whole && !focus.has(pad.footprint()) {
                continue;
            }
            if !pad.under(stack, (v.position, v.diameter), span)
                || (filled && !pad.too_small_for(v.diameter))
            {
                continue;
            }
            let drilled = pad.under(stack, (v.position, v.drill), span);
            let thermal = pad.usage == PadUse::Thermal;
            if thermal && (!drilled || pad.encloses(v.position, v.drill)) {
                continue;
            }
            let what = match (thermal, drilled) {
                (true, _) => "cuts the edge of",
                (false, true) => "drills into",
                (false, false) => "overlaps",
            };
            let label = pad.item.label();
            let fix = if filled {
                format!(
                    "Move via {} off the pad and join it with a short track: the pad is narrower than the via, also when it is filled.",
                    v.id
                )
            } else {
                format!(
                    "Move via {} off the pad and join it with a short track, or have the vias filled and capped and declare that with SetManufacturing (vias_filled_capped).",
                    v.id
                )
            };
            f.push(
                finding(
                    "DRC-036",
                    if thermal { Warning } else { Error },
                    format!("via {} ({}) {what} SMD {label}", v.id, v.net),
                    vec![v.id.clone(), pad.footprint().clone()],
                    Some(v.position),
                )
                .key(&label)
                .fix(fix),
            );
        }
    }
    f
}

/// DRC-035: slots narrower than fabricators route (an error), or shorter than twice their width,
/// where the tool wanders (a warning).
pub(crate) fn slot_dimensions(hs: &[Hole], focus: &Focus) -> Vec<Finding> {
    let mut f = Vec::new();
    let slots = hs.iter().filter(|h| h.is_slot());
    for h in slots.filter(|h| focus.has(&h.object_id)) {
        let min = if h.plated {
            MIN_PLATED_SLOT
        } else {
            MIN_BARE_SLOT
        };
        if h.drill < min {
            f.push(
                finding(
                    "DRC-035",
                    Error,
                    format!(
                        "the {} of {} is {} wide (minimum {})",
                        hole_name(h),
                        h.label,
                        mm(h.drill as f64),
                        mm(min as f64)
                    ),
                    vec![h.object_id.clone()],
                    Some(h.center),
                )
                .key(&format!("{}:width", h.label))
                .mm_min(to_mm(h.drill), to_mm(min))
                .fix(format!(
                    "Slots come from the footprint: use one whose slot {} is at least {} wide, or confirm that the fabricator can route {}.",
                    h.label,
                    mm(min as f64),
                    mm(h.drill as f64)
                )),
            );
        }
        if h.length() < 2 * h.drill {
            f.push(
                finding(
                    "DRC-035",
                    Warning,
                    format!(
                        "the {} of {} is {} long, less than twice its {} width",
                        hole_name(h),
                        h.label,
                        mm(h.length() as f64),
                        mm(h.drill as f64)
                    ),
                    vec![h.object_id.clone()],
                    Some(h.center),
                )
                .key(&format!("{}:length", h.label))
                .mm_min(to_mm(h.length()), to_mm(2 * h.drill))
                .fix(format!(
                    "Lengthen slot {} to at least twice its width, use a round hole, or confirm it with the fabricator.",
                    h.label
                )),
            );
        }
    }
    f
}

/// Hole-to-hole edge spacing below `min`; `rule_id` lets DRC and DFM share the geometry.
pub fn hole_to_hole(hs: &[Hole], min: Nm, rule_id: &str, basis: &str) -> Vec<Finding> {
    hole_pairs(hs, &Focus::all(), min, rule_id, basis)
}

/// [`hole_to_hole`] for the pairs with a hole in `focus`.
pub(crate) fn hole_pairs(
    hs: &[Hole],
    focus: &Focus,
    min: Nm,
    rule_id: &str,
    basis: &str,
) -> Vec<Finding> {
    let mut f = Vec::new();
    let grid = Grid::new(hs.iter().map(|h| h.shape().bbox()).collect());
    for (i, a) in hs.iter().enumerate() {
        let whole = focus.has(&a.object_id);
        let window = grid.bbox(i).inflate(min.max(0) + 1);
        for b in grid
            .near(&window)
            .into_iter()
            .filter(|j| *j > i)
            .map(|j| &hs[j])
        {
            if !whole && !focus.has(&b.object_id) {
                continue;
            }
            // Two holes of one net drilled at the same point (stacked vias left by routing) are
            // one physical hole: reported as a duplicate drill, not a spacing violation.
            if a.center == b.center && !a.net.is_empty() && a.net == b.net {
                f.push(
                    finding(
                        rule_id,
                        Warning,
                        format!(
                            "holes of {} and {} ({}) are drilled at the same point (duplicate drill)",
                            a.label, b.label, a.net
                        ),
                        vec![a.object_id.clone(), b.object_id.clone()],
                        Some(a.center),
                    )
                    .key(&format!("dup|{}|{}", a.label, b.label))
                    .fix(format!("Delete one of {} and {}.", a.label, b.label)),
                );
                continue;
            }
            let d = distance(&a.shape(), &b.shape());
            if d < min as f64 - 1.0 {
                // Different nets: drill wander can short them (error). Same net: no short, but
                // the web between the holes can break out during drilling (warning).
                let same_net = !a.net.is_empty() && a.net == b.net;
                let (severity, nets) = if same_net {
                    (Warning, format!("same net {}", a.net))
                } else {
                    (Error, format!("nets {} / {}", a.net, b.net))
                };
                f.push(
                    finding(
                        rule_id,
                        severity,
                        format!(
                            "holes of {} and {} ({nets}) are {} apart edge to edge (minimum {}, {basis})",
                            a.label,
                            b.label,
                            mm(d.max(0.0)),
                            mm(min as f64)
                        ),
                        vec![a.object_id.clone(), b.object_id.clone()],
                        Some(Point::new(
                            (a.center.x + b.center.x) / 2,
                            (a.center.y + b.center.y) / 2,
                        )),
                    )
                    .key(&format!("{}|{}", a.label, b.label))
                    .mm_min(d.max(0.0) / 1e6, to_mm(min))
                    .fix(format!(
                        "Move {} and {} apart so the drill edges are at least {} apart.",
                        a.label,
                        b.label,
                        mm(min as f64)
                    )),
                );
            }
        }
    }
    f
}

/// DRC-020: generated silkscreen legend closer than `min` to the board outline, or outside
/// it. One finding per side, at the worst stroke.
pub fn silk_to_edge(g: &BoardGeometry, min: Nm) -> Vec<Finding> {
    let o = &g.outline;
    if o.len() < 3 {
        return vec![];
    }
    let edges: Vec<Shape> = (0..o.len())
        .map(|i| Shape {
            core: Core::Segment(o[i], o[(i + 1) % o.len()]),
            radius: 0.0,
        })
        .collect();
    let mut f = Vec::new();
    for side in [Side::Top, Side::Bottom] {
        let mut worst: Option<(f64, Point)> = None;
        for s in g.legend(side) {
            let sh = s.shape();
            let d = if point_in_polygon(s.a, o) && point_in_polygon(s.b, o) {
                edges
                    .iter()
                    .map(|e| distance(&sh, e))
                    .fold(f64::INFINITY, f64::min)
            } else {
                0.0
            };
            let worse = match worst {
                None => true,
                Some((w, _)) => d < w,
            };
            if d < min as f64 - 1.0 && worse {
                worst = Some((d, s.a));
            }
        }
        if let Some((d, at)) = worst {
            f.push(
                finding(
                    "DRC-020",
                    Warning,
                    format!(
                        "{side:?} silkscreen comes {} from the board edge (minimum {})",
                        mm(d.max(0.0)),
                        mm(min as f64)
                    ),
                    vec![],
                    Some(at),
                )
                .key(&format!("{side:?}"))
                .mm_min(d.max(0.0) / 1e6, to_mm(min))
                .fix("Move the parts near the edge inward; legend this close to the edge is clipped or printed off the board."),
            );
        }
    }
    f
}
