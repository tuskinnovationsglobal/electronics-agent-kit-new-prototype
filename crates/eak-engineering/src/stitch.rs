//! Zone stitching for the `StitchZones` command: the DESK `tools/stitch_orphans.py` method
//! (MIT, `third_party/licenses/DESK/`), re-implemented in Rust over the one EAK-IR.
//!
//! DESK pours the ground net on every copper layer, then:
//! 1. gives every SMD pad of the zone net that its own layer's fill does not reach an escape
//!    via found by a ring search (0.6-3.0 mm, 24 angles) plus a pad-to-via track, so the pad
//!    joins the pour on another layer (`stitch_orphans.py:79-90`);
//! 2. gives every fill island with no via of the net one stitching via at its deepest point
//!    (`stitch_orphans.py:55-61`, "pole of inaccessibility");
//! 3. (EAK, not DESK) puts vias in exposed pads of power parts, and beside the pads their current leaves
//!    through, as many as the current needs;
//! 4. (EAK, not DESK) gives every other SMD pad that copper joins to a far via only one of its own,
//!    also where the net is poured on a single layer, a plane (DRC-042);
//! 5. refills, dropping islands no copper of the net touches (`copper::fill_zone`).
//!
//! EAK differences, all toward safety: a via is only placed where it lands in a fill island of
//! the same net on another layer (a via into nothing would only keep dead copper alive), a
//! stitching via must land in an island that already touches the net's copper, every via and
//! track is checked with exact geometry against the rules the route tool keeps (`route_rules`:
//! other-net copper, holes, board edge, cut-outs, keep-outs), vias never touch pads
//! (no via-in-pad), and DESK's 10 mm bottom-layer link tracks are not drawn (the refilled pour
//! joins the via). The result is a proposal applied as one typed command; connectivity is then judged by `eak-validation` (DRC-004/013), never here.

use crate::copper::{core_center, distance, CopperItem, Core, ItemKind, Shape, ZoneFill};
use crate::current::solid_pads;
use crate::fill::Filler;
use crate::ipc;
use crate::pad_via;
use crate::route_rules::{BoardRules, Obstacles};
use crate::router::{ring_holds, RouteRegion, RoutedTrack, RoutedVia};
use crate::routing_intel::net_spec;
use crate::via_in_pad::{smd_pads, PadUse};
use eak_core::{CopperLayer, Point, Project, Rect};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Ring search for a pad's escape via (DESK `stitch_orphans.py`: 0.6-3.0 mm, 24 angles).
pub const RING_MIN_MM: f64 = 0.6;
pub const RING_MAX_MM: f64 = 3.0;
pub const RING_STEP_MM: f64 = 0.2;
pub const RING_ANGLES: usize = 24;
/// Deepest cells of an island tried as stitching-via positions.
const ISLAND_CANDIDATES: usize = 400;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StitchPlan {
    pub vias: Vec<RoutedVia>,
    pub tracks: Vec<RoutedTrack>,
    /// SMD pads that got an escape via and a pad-to-via track.
    pub pads_stitched: usize,
    /// Fill islands that got a stitching via.
    pub islands_stitched: usize,
    /// Vias in exposed pads and beside pads the load current leaves through.
    #[serde(default)]
    pub power_vias: usize,
    /// What could not be stitched and why (those islands are removed as dead copper on refill).
    pub notes: Vec<String>,
}

/// New copper this plan has placed: `(net, layer, shape)`, layer `None` for a through via.
type Placed = (String, Option<CopperLayer>, Shape);

struct Ctx<'a> {
    /// The board with everything this plan has placed so far.
    board: BoardRules<'a>,
    placed: Vec<Placed>,
    /// The pours of the board as they are with the vias placed so far.
    pours: Vec<ZoneFill>,
    /// Nets that carry the load: no via of another net goes through their pours at all.
    strong: BTreeSet<String>,
    /// New copper stays in this polygon.
    ring: Option<Vec<Point>>,
    /// The layers new tracks may use.
    layers: Option<Vec<CopperLayer>>,
}

impl Ctx<'_> {
    /// Whether copper of `radius` along `a`-`b` stays in the region.
    fn inside(&self, a: Point, b: Point, radius: f64) -> bool {
        let ring = self.ring.as_ref();
        ring.is_none_or(|r| ring_holds(r, (a, b), radius))
    }

    /// Whether the middle of `pad` is in the region; only such pads are looked at.
    fn has_pad(&self, pad: &CopperItem) -> bool {
        let c = core_center(&pad.shape.core);
        self.inside(c, c, 0.0)
    }

    /// Whether a track of `pad` may lie on its layer.
    fn may_track(&self, pad: &CopperItem) -> bool {
        let layers = self.layers.as_ref();
        layers.is_none_or(|l| l.contains(&pad.layer))
    }

    /// Whether a via of `net` at `c` leaves the pours of the other nets in one piece. `radius`
    /// reaches from the middle of the via to the pour round it.
    fn keeps_pours_whole(&self, net: &str, c: Point, radius: f64) -> bool {
        let mut others = self.pours.iter().filter(|f| f.net != net);
        others.all(|f| {
            if self.strong.contains(&f.net) {
                return cell_value(f, c) == 0;
            }
            hole_keeps_pour_whole(f, c, radius)
        })
    }

    /// Take the copper round a new via of `net` out of the pours of the other nets.
    fn cut_pours(&mut self, net: &str, c: Point, radius: f64) {
        for f in self.pours.iter_mut().filter(|f| f.net != net) {
            for i in cells_near(f, c, radius) {
                f.cells[i] = 0;
            }
        }
    }

    /// A through via of `net` with radius `r` at `c`: `rules` (its obstacles) keep it clear, and
    /// it stays `cl` away from the pads and vias of its own net. Same-net tracks may touch it.
    fn via_ok(&self, rules: &Obstacles, net: &str, c: Point, r: f64, cl: f64) -> bool {
        let s = Shape {
            core: Core::Segment(c, c),
            radius: r,
        };
        self.board.outline.len() >= 3
            && self.inside(c, c, r)
            && rules.clear(c, c, 0.0)
            && self.keeps_pours_whole(net, c, r + cl)
            && self
                .board
                .copper
                .iter()
                .filter(|it| it.net == net && it.kind != ItemKind::Track)
                .all(|it| distance(&s, &it.shape) >= cl)
    }
}

fn cell_value(f: &ZoneFill, pt: Point) -> u32 {
    if pt.x < f.origin.x || pt.y < f.origin.y {
        return 0;
    }
    let c = ((pt.x - f.origin.x) / f.pitch) as usize;
    let r = ((pt.y - f.origin.y) / f.pitch) as usize;
    if c >= f.cols || r >= f.rows {
        return 0;
    }
    f.cells[r * f.cols + c]
}

/// Cells from each filled cell to the nearest empty cell or grid border (4-connected BFS).
/// Islands are never 4-adjacent, so one pass gives each island's own depth map.
fn depth(f: &ZoneFill) -> Vec<u32> {
    let n = f.cells.len();
    let mut d = vec![u32::MAX; n];
    let mut q = VecDeque::new();
    for (i, &k) in f.cells.iter().enumerate() {
        let (r, c) = (i / f.cols, i % f.cols);
        if k == 0 {
            d[i] = 0;
            q.push_back(i);
        } else if r == 0 || c == 0 || r + 1 == f.rows || c + 1 == f.cols {
            d[i] = 1;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let (r, c) = (i / f.cols, i % f.cols);
        let next = d[i] + 1;
        let mut visit = |j: usize| {
            if d[j] == u32::MAX {
                d[j] = next;
                q.push_back(j);
            }
        };
        if c > 0 {
            visit(i - 1);
        }
        if c + 1 < f.cols {
            visit(i + 1);
        }
        if r > 0 {
            visit(i - f.cols);
        }
        if r + 1 < f.rows {
            visit(i + f.cols);
        }
    }
    d
}

/// Islands of `f` touched by copper of the fill's net on its layer (original or placed).
fn live_islands(f: &ZoneFill, copper: &[CopperItem], placed: &[Placed]) -> BTreeSet<u32> {
    let mut live = BTreeSet::new();
    for it in copper
        .iter()
        .filter(|it| it.layer == f.layer && it.net == f.net)
    {
        live.extend(f.islands_touching(&it.shape));
    }
    for (n, l, s) in placed {
        if *n == f.net && l.is_none_or(|l| l == f.layer) {
            live.extend(f.islands_touching(s));
        }
    }
    live
}

/// Size (cells) of the island of `f` at `pt`; 0 when `pt` is not in fill.
fn island_size_at(f: &ZoneFill, sizes: &[usize], pt: Point) -> usize {
    match cell_value(f, pt) {
        0 => 0,
        k => sizes[k as usize],
    }
}

/// True when a same-net track already joins `pad` to a same-net via (an earlier escape).
fn escaped(copper: &[CopperItem], pad: &CopperItem) -> bool {
    let via_at = |pt: Point| {
        copper.iter().any(|v| {
            v.kind == ItemKind::Via
                && v.net == pad.net
                && v.layer == pad.layer
                && v.shape.contains(pt)
        })
    };
    copper.iter().any(|t| {
        if t.kind != ItemKind::Track || t.net != pad.net || t.layer != pad.layer {
            return false;
        }
        let Core::Segment(a, b) = &t.shape.core else {
            return false;
        };
        (pad.shape.contains(*a) && via_at(*b)) || (pad.shape.contains(*b) && via_at(*a))
    })
}

/// Farthest a pad may be from a via before it gets one of its own (DRC-042 warns above it).
const PAD_REACH_NM: f64 = 1_500_000.0;

/// Whether a via of its net, or a pad through the board, is joined to `pad` within
/// [`PAD_REACH_NM`]: by tracks or by a pour on its layer. `through` tells such pads.
fn tapped(
    copper: &[CopperItem],
    fills: &[ZoneFill],
    pad: &CopperItem,
    through: impl Fn(&CopperItem) -> bool,
) -> bool {
    let near: Vec<&CopperItem> = copper
        .iter()
        .filter(|i| i.net == pad.net && i.layer == pad.layer)
        .filter(|i| distance(&i.shape, &pad.shape) <= PAD_REACH_NM)
        .collect();
    let mut joined: Vec<&Shape> = vec![&pad.shape];
    let tracks = near.iter().copied();
    let mut tracks: Vec<&CopperItem> = tracks.filter(|i| i.kind == ItemKind::Track).collect();
    loop {
        let touches = |t: &&CopperItem| joined.iter().any(|s| distance(s, &t.shape) <= 0.0);
        let (new, rest): (Vec<&CopperItem>, Vec<&CopperItem>) =
            tracks.into_iter().partition(touches);
        if new.is_empty() {
            break;
        }
        for t in new {
            joined.push(&t.shape);
        }
        tracks = rest;
    }
    let mut taps = near
        .iter()
        .filter(|i| i.kind == ItemKind::Via || (i.kind == ItemKind::Pad && through(i)));
    let pours: Vec<&ZoneFill> = fills.iter().filter(|f| f.layer == pad.layer).collect();
    taps.any(|tap| {
        joined.iter().any(|s| distance(s, &tap.shape) <= 0.0)
            || pours.iter().any(|f| {
                let own = f.islands_touching(&pad.shape);
                let there = f.islands_touching(&tap.shape);
                own.iter().any(|k| there.contains(k))
            })
    })
}

/// Spacing of the vias in an exposed pad, and the most vias one pad gets.
const ARRAY_PITCH_MM: f64 = 1.2;
const MAX_POWER_VIAS: u32 = 16;
/// Furthest a via that carries the current of a pad stands from the pad's edge.
const CURRENT_REACH_MM: f64 = 3.0;

/// Nets known to carry a strong current on an outer pour, ground left out.
fn strong_nets(p: &Project) -> BTreeSet<String> {
    let path = crate::power_path::of_board(p);
    let currents = crate::current::net_currents(p, &path);
    let plane = |net: &str| {
        let mut zones = p.pcb.zones.values().filter(|z| z.net == net);
        zones.any(|z| !z.layer.is_outer())
    };
    let strong = currents.into_iter().filter(|(net, c)| {
        c.amps >= crate::current::SOLID_FROM_A
            && !crate::power::is_reference_net(net)
            && !plane(net)
    });
    strong.map(|(net, _)| net).collect()
}

/// Cells of `f` whose middle is within `radius` of `c`.
fn cells_near(f: &ZoneFill, c: Point, radius: f64) -> Vec<usize> {
    let reach = (radius / f.pitch as f64).ceil() as i64;
    let (col, row) = (
        (c.x - f.origin.x).div_euclid(f.pitch),
        (c.y - f.origin.y).div_euclid(f.pitch),
    );
    let mut out = vec![];
    for r in (row - reach).max(0)..=(row + reach).min(f.rows as i64 - 1) {
        for k in (col - reach).max(0)..=(col + reach).min(f.cols as i64 - 1) {
            if f.cell_center(k as usize, r as usize).dist(c) <= radius {
                out.push(r as usize * f.cols + k as usize);
            }
        }
    }
    out
}

/// Whether the copper round a hole of `radius` at `c` stays connected within a few millimetres of
/// it. A longer way round may exist, but then the pour is a thin loop there.
fn hole_keeps_pour_whole(f: &ZoneFill, c: Point, radius: f64) -> bool {
    let gone: BTreeSet<usize> = cells_near(f, c, radius + f.pitch as f64)
        .into_iter()
        .collect();
    if gone.iter().all(|i| f.cells[*i] == 0) {
        return true;
    }
    let window = cells_near(f, c, radius + 2e6);
    let left: BTreeSet<usize> = window
        .into_iter()
        .filter(|i| f.cells[*i] != 0 && !gone.contains(i))
        .collect();
    // The copper that touched the hole must be one piece without it.
    let next = |i: usize| {
        let (k, r) = (i % f.cols, i / f.cols);
        let mut v = vec![];
        if k > 0 {
            v.push(i - 1);
        }
        if k + 1 < f.cols {
            v.push(i + 1);
        }
        if r > 0 {
            v.push(i - f.cols);
        }
        if r + 1 < f.rows {
            v.push(i + f.cols);
        }
        v
    };
    let filled = gone.iter().filter(|i| f.cells[**i] != 0);
    let rim: BTreeSet<usize> = filled
        .flat_map(|i| next(*i))
        .filter(|j| left.contains(j))
        .collect();
    let Some(first) = rim.first() else {
        // The hole would take a whole piece of copper away.
        return false;
    };
    let mut seen = BTreeSet::from([*first]);
    let mut queue = VecDeque::from([*first]);
    while let Some(i) = queue.pop_front() {
        for j in next(i) {
            if left.contains(&j) && seen.insert(j) {
                queue.push_back(j);
            }
        }
    }
    rim.is_subset(&seen)
}

/// Points on a `step` grid around the middle of `area`, nearest to the middle first.
fn lattice(area: &Rect, step: i64) -> Vec<Point> {
    let c = area.center();
    // As many rows and columns as fit, the whole grid centred on the area.
    let (nx, ny) = (area.width().max(0) / step, area.height().max(0) / step);
    let from = Point::new(c.x - nx * step / 2, c.y - ny * step / 2);
    let mut out = vec![];
    for x in 0..=nx {
        for y in 0..=ny {
            out.push(Point::new(from.x + x * step, from.y + y * step));
        }
    }
    out.sort_by_key(|p| (p.dist(c) as i64, p.x, p.y));
    out
}

/// Plan escape and stitching vias for the zones of `net` (every zoned net when `None`).
pub fn plan(p: &Project, net: Option<&str>) -> StitchPlan {
    plan_in(p, net, None).unwrap_or_default()
}

/// [`plan`] in one part of the board (ADR-0126): only pads whose middle is in `region` get a via, and
/// new vias and tracks lie wholly inside, tracks on its layers only. Says what is wrong with the region.
pub fn plan_in(
    p: &Project,
    net: Option<&str>,
    region: Option<&RouteRegion>,
) -> Result<StitchPlan, String> {
    let ring = region.map(RouteRegion::ring).transpose()?;
    let place = region.map_or("", |_| " inside the region");
    let rules = crate::isolation::effective_project(p);
    let p = rules.as_ref();
    let copper = crate::copper::obstacles(p);
    let mut out = StitchPlan::default();
    let nets: BTreeSet<String> = p
        .pcb
        .zones
        .values()
        .filter(|z| net.is_none_or(|n| z.net == n))
        .map(|z| z.net.clone())
        .collect();
    // Pads that exist on more than one layer (THT) already join every layer's pour.
    let mut pad_layers: BTreeMap<(String, String), usize> = BTreeMap::new();
    for it in copper.iter().filter(|it| it.kind == ItemKind::Pad) {
        *pad_layers
            .entry((it.object_id.clone(), it.sub.clone()))
            .or_default() += 1;
    }
    let layers_of = |it: &CopperItem| {
        pad_layers
            .get(&(it.object_id.clone(), it.sub.clone()))
            .copied()
            .unwrap_or(1)
    };
    let filler = Filler::new(p, &copper);
    let mut ctx = Ctx {
        board: BoardRules::new(p),
        placed: vec![],
        pours: p.pcb.zones.keys().filter_map(|id| filler.raw(id)).collect(),
        strong: strong_nets(p),
        ring,
        layers: region.and_then(|r| r.layers.clone()),
    };
    let power = solid_pads(p);
    let surface = smd_pads(p, &copper);
    for net in &nets {
        let fills: Vec<ZoneFill> = p
            .pcb
            .zones
            .values()
            .filter(|z| &z.net == net)
            .filter_map(|z| filler.raw(&z.id))
            .collect();
        let layers: BTreeSet<CopperLayer> = fills.iter().map(|f| f.layer).collect();
        let spec = net_spec(p, net);
        let cl = spec.clearance.max(p.constraints.min_clearance) as f64;
        let r = spec.via_diameter as f64 / 2.0;
        let w = spec.track_width as f64;
        let sizes: Vec<Vec<usize>> = fills
            .iter()
            .map(|f| {
                let mut s = vec![0usize; f.islands as usize + 1];
                for &k in &f.cells {
                    s[k as usize] += 1;
                }
                s
            })
            .collect();
        let via_at = |ctx: &mut Ctx, out: &mut StitchPlan, c: Point| {
            let board = &mut ctx.board;
            board.add_via(net, c, spec.via_drill, spec.via_diameter);
            ctx.cut_pours(net, c, r + cl);
            ctx.placed.push((
                net.clone(),
                None,
                Shape {
                    core: Core::Segment(c, c),
                    radius: r,
                },
            ));
            out.vias.push(RoutedVia {
                position: c,
                drill: spec.via_drill,
                diameter: spec.via_diameter,
                net: net.clone(),
                from: CopperLayer::Top,
                to: CopperLayer::Bottom,
            });
        };

        // A via of its own for each SMD pad that has none near by. `skip`: pads that just got one.
        let near_pads = |ctx: &mut Ctx, out: &mut StitchPlan, skip: &BTreeSet<(String, String)>| {
            let mut lands: Vec<(&ZoneFill, BTreeSet<u32>)> = vec![];
            for (f, s) in fills.iter().zip(&sizes) {
                let mut islands = live_islands(f, &copper, &ctx.placed);
                islands.extend((1..=f.islands).max_by_key(|&k| s[k as usize]));
                lands.push((f, islands));
            }
            for pad in surface.iter().map(|s| s.item).filter(|i| i.net == *net) {
                let key = (pad.object_id.clone(), pad.sub.clone());
                let through = |i: &CopperItem| layers_of(i) > 1;
                if layers_of(pad) > 1
                    || !ctx.has_pad(pad)
                    || !ctx.may_track(pad)
                    || skip.contains(&key)
                    || lands.iter().all(|(f, _)| f.layer == pad.layer)
                    || tapped(&ctx.board.copper, &fills, pad, through)
                {
                    continue;
                }
                let middle = core_center(&pad.shape.core);
                let widest = w.max(p.constraints.min_track_width as f64);
                let found = pad_via::place(p, &ctx.board, &ctx.board.copper, pad, |c| {
                    let mut others = lands.iter().filter(|(f, _)| f.layer != pad.layer);
                    ctx.inside(c, c, r)
                        && ctx.inside(middle, c, widest / 2.0)
                        && others.any(|(f, live)| live.contains(&cell_value(f, c)))
                        && ctx.keeps_pours_whole(net, c, r + cl)
                });
                // Without room the pad stays as it is, and DRC-042 says so.
                let Some(v) = found else {
                    continue;
                };
                ctx.board.add_track(net, pad.layer, (v.from, v.at), v.width);
                ctx.placed.push((
                    net.clone(),
                    Some(pad.layer),
                    Shape {
                        core: Core::Segment(v.from, v.at),
                        radius: v.width as f64 / 2.0,
                    },
                ));
                out.tracks.push(RoutedTrack {
                    layer: pad.layer,
                    a: v.from,
                    b: v.at,
                    width: v.width,
                    net: net.clone(),
                });
                via_at(ctx, out, v.at);
                out.pads_stitched += 1;
            }
        };
        if layers.len() < 2 {
            let before = out.pads_stitched;
            near_pads(&mut ctx, &mut out, &BTreeSet::new());
            if out.pads_stitched == before {
                out.notes.push(format!(
                    "{net} is poured on {} layer(s) only: escape and stitching vias need a {net} zone on another layer to land in (DESK pours ground on every copper layer; add one with AddZone)",
                    layers.len()
                ));
            }
            continue;
        }

        // 1. Escape vias for SMD pads the fill of their own layer does not reach.
        let mut stitched: BTreeSet<(String, String)> = BTreeSet::new();
        let pads: Vec<&CopperItem> = copper
            .iter()
            .filter(|it| &it.net == net && it.kind == ItemKind::Pad && layers_of(it) == 1)
            .collect();
        let rings = ((RING_MAX_MM - RING_MIN_MM) / RING_STEP_MM).round() as usize;
        for pad in pads {
            let reached = fills
                .iter()
                .filter(|f| f.layer == pad.layer)
                .any(|f| !f.islands_touching(&pad.shape).is_empty());
            if reached || !ctx.has_pad(pad) || escaped(&copper, pad) {
                continue;
            }
            if !ctx.may_track(pad) {
                out.notes.push(format!(
                    "{net} pad {}.{}: it needs a track on {}, which is not among the layers of the region",
                    pad.object_id,
                    pad.sub,
                    pad.layer.name()
                ));
                continue;
            }
            let c0 = core_center(&pad.shape.core);
            let via = ctx.board.via(net, spec.via_drill, spec.via_diameter);
            let track = ctx.board.track(net, pad.layer, spec.track_width);
            // Smallest ring with a legal position; on that ring, the largest landing island.
            let mut found: Option<(usize, Point)> = None;
            for ring in 0..=rings {
                let rad = (RING_MIN_MM + ring as f64 * RING_STEP_MM) * 1e6;
                for a in 0..RING_ANGLES {
                    let t = a as f64 * std::f64::consts::TAU / RING_ANGLES as f64;
                    let c = Point::new(
                        c0.x + (rad * t.cos()).round() as i64,
                        c0.y + (rad * t.sin()).round() as i64,
                    );
                    let land = fills
                        .iter()
                        .zip(&sizes)
                        .filter(|(f, _)| f.layer != pad.layer)
                        .map(|(f, s)| island_size_at(f, s, c))
                        .max()
                        .unwrap_or(0);
                    if land == 0 || found.is_some_and(|(best, _)| best >= land) {
                        continue;
                    }
                    if ctx.via_ok(&via, net, c, r, cl)
                        && ctx.inside(c0, c, w / 2.0)
                        && track.clear(c0, c, 0.0)
                    {
                        found = Some((land, c));
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            match found {
                Some((_, c)) => {
                    let board = &mut ctx.board;
                    board.add_track(net, pad.layer, (c0, c), spec.track_width);
                    ctx.placed.push((
                        net.clone(),
                        Some(pad.layer),
                        Shape {
                            core: Core::Segment(c0, c),
                            radius: w / 2.0,
                        },
                    ));
                    out.tracks.push(RoutedTrack {
                        layer: pad.layer,
                        a: c0,
                        b: c,
                        width: spec.track_width,
                        net: net.clone(),
                    });
                    via_at(&mut ctx, &mut out, c);
                    stitched.insert((pad.object_id.clone(), pad.sub.clone()));
                    out.pads_stitched += 1;
                }
                None => out.notes.push(format!(
                    "{net} pad {}.{}: no escape via within {RING_MAX_MM} mm{place} lands in {net} fill on another layer with {:.2} mm clearance; route it with a track",
                    pad.object_id,
                    pad.sub,
                    cl / 1e6
                )),
            }
        }

        // 2. Heat and current at the pads of power parts. Before the islands: these vias join some.
        for pad in surface.iter().filter(|s| s.item.net == *net) {
            if !ctx.has_pad(pad.item) {
                continue;
            }
            let key = (pad.item.object_id.clone(), pad.item.sub.clone());
            let Some(&amps) = power.get(&key) else {
                continue;
            };
            // Asked again after every via, which is an obstacle for the next.
            let fits = |ctx: &Ctx, c: Point, on_pad: bool| {
                let via = ctx.board.via(net, spec.via_drill, spec.via_diameter);
                if on_pad {
                    ctx.inside(c, c, r)
                        && via.clear(c, c, 0.0)
                        && ctx.keeps_pours_whole(net, c, r + cl)
                } else {
                    ctx.via_ok(&via, net, c, r, cl)
                }
            };
            let mil = spec.via_drill as f64 / 1e6 * ipc::MIL_PER_MM;
            let plating = p.constraints.via_plating_um.unwrap_or(25.0) / 25.4;
            let want = ipc::vias_required(amps, mil, plating, p.constraints.temp_rise_c, 0.8)
                .unwrap_or(1)
                .min(MAX_POWER_VIAS) as usize;
            let bb = pad.shape().bbox();
            let own = |f: &&ZoneFill| f.layer == pad.item.layer;
            let away = |pt: Point| {
                fills
                    .iter()
                    .filter(|f| !own(f))
                    .any(|f| cell_value(f, pt) != 0)
            };
            let mut spots: Vec<Point> = vec![];
            let step = (ARRAY_PITCH_MM * 1e6) as i64;
            if pad.usage == PadUse::Thermal {
                let margin = spec.via_diameter / 2;
                let inside = bb.inflate(-margin);
                spots.extend(lattice(&inside, step).into_iter().filter(|c| away(*c)));
            }
            // Beside the pad, in the pour both layers share.
            let near = bb.inflate((CURRENT_REACH_MM * 1e6) as i64);
            let beside = lattice(&near, step * 3 / 4)
                .into_iter()
                .filter(|c| away(*c) && fills.iter().filter(own).any(|f| cell_value(f, *c) != 0));
            let beside: Vec<Point> = beside.collect();
            let have = |ctx: &Ctx| {
                let old = copper.iter().filter(|i| {
                    i.kind == ItemKind::Via && i.net == *net && i.layer == pad.item.layer
                });
                let old = old.map(|i| core_center(&i.shape.core));
                let new = ctx
                    .placed
                    .iter()
                    .filter(|(n, l, _)| n == net && l.is_none());
                let new = new.map(|(_, _, s)| core_center(&s.core));
                old.chain(new).collect::<Vec<Point>>()
            };
            let apart = |ctx: &Ctx, c: Point| have(ctx).iter().all(|v| v.dist(c) >= 2.0 * r + cl);
            let within = |ctx: &Ctx| have(ctx).iter().filter(|v| near.contains(**v)).count();
            for c in spots {
                if within(&ctx) < MAX_POWER_VIAS as usize && fits(&ctx, c, true) && apart(&ctx, c) {
                    via_at(&mut ctx, &mut out, c);
                    out.power_vias += 1;
                }
            }
            for c in beside {
                if within(&ctx) >= want {
                    break;
                }
                if fits(&ctx, c, false) && apart(&ctx, c) {
                    via_at(&mut ctx, &mut out, c);
                    out.power_vias += 1;
                }
            }
            let got = within(&ctx);
            if got < want {
                out.notes.push(format!(
                    "{net} pad {}.{}: {got} of the {want} vias for {amps:.1} A fit beside it{place}; give it more room, a larger via drill (UpsertNetClass) or heavier copper",
                    pad.item.object_id, pad.item.sub
                ));
            }
        }

        // 3. The other pads whose way to a via is long.
        near_pads(&mut ctx, &mut out, &stitched);

        // 4. Stitching vias for islands with no cross-layer conductor of the net.
        for (fi, f) in fills.iter().enumerate() {
            let mut anchored = BTreeSet::new();
            for it in copper.iter().filter(|it| {
                &it.net == net
                    && it.layer == f.layer
                    && (it.kind == ItemKind::Via || (it.kind == ItemKind::Pad && layers_of(it) > 1))
            }) {
                anchored.extend(f.islands_touching(&it.shape));
            }
            for (n, l, s) in &ctx.placed {
                if n == net && l.is_none() {
                    anchored.extend(f.islands_touching(s));
                }
            }
            let d = depth(f);
            let mut by_island: Vec<Vec<usize>> = vec![vec![]; f.islands as usize + 1];
            for (i, &k) in f.cells.iter().enumerate() {
                if k != 0 {
                    by_island[k as usize].push(i);
                }
            }
            for k in 1..=f.islands {
                if anchored.contains(&k) {
                    continue;
                }
                // Recomputed per island: a via placed for one island makes the island it
                // lands in live for the next.
                let live_other: Vec<(&ZoneFill, BTreeSet<u32>)> = fills
                    .iter()
                    .enumerate()
                    .filter(|(j, g)| *j != fi && g.layer != f.layer)
                    .map(|(_, g)| (g, live_islands(g, &copper, &ctx.placed)))
                    .collect();
                let via = ctx.board.via(net, spec.via_drill, spec.via_diameter);
                let cells = &mut by_island[k as usize];
                let middle = |i: usize| f.cell_center(i % f.cols, i / f.cols);
                if !cells.iter().any(|&i| ctx.inside(middle(i), middle(i), 0.0)) {
                    continue;
                }
                cells.retain(|&i| ctx.inside(middle(i), middle(i), r));
                cells.sort_by_key(|&i| std::cmp::Reverse(d[i]));
                let found = cells
                    .iter()
                    .take(ISLAND_CANDIDATES)
                    .map(|&i| middle(i))
                    .find(|&c| {
                        live_other
                            .iter()
                            .any(|(g, live)| live.contains(&cell_value(g, c)))
                            && ctx.via_ok(&via, net, c, r, cl)
                    });
                match found {
                    Some(c) => {
                        via_at(&mut ctx, &mut out, c);
                        out.islands_stitched += 1;
                    }
                    None => out.notes.push(format!(
                        "{net} island {k} of zone {} on {}: no via position{place} lands in connected {net} fill on another layer with {:.2} mm clearance; it is removed as dead copper on refill",
                        f.zone_id,
                        f.layer.name(),
                        cl / 1e6
                    )),
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    //! Unrun: written while builds are frozen (code-reviewed only).
    use super::*;
    use crate::copper::analyse;
    use eak_core::{ClearanceCell, Cutout, FootprintInstance, ObjectClass, Region, RegionObject};
    use eak_core::{Rotation, Side, Track, Via, Zone};

    /// 30 x 20 mm two-layer board. GND is poured over the whole bottom layer and over
    /// x = 12..29 mm on top, where a top SIG track at x = 20 mm splits it into two islands.
    /// R1 (0603, both pads GND) sits on top at x = 8 mm, outside the top pour.
    fn board() -> Project {
        let mut p = Project::new("stitch");
        let def = eak_core::builtin::get("R_0603").expect("builtin 0603 resistor");
        p.library.insert(def.id.clone(), def.clone());
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(30.0, 0.0),
            Point::mm(30.0, 20.0),
            Point::mm(0.0, 20.0),
        ];
        p.pcb.footprints.insert(
            "r1".into(),
            FootprintInstance {
                id: "r1".into(),
                symbol_id: "s1".into(),
                component_id: def.id.clone(),
                refdes: "R1".into(),
                position: Point::mm(8.0, 10.0),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: def
                    .footprint
                    .pads
                    .iter()
                    .map(|pd| (pd.number.clone(), "GND".to_string()))
                    .collect(),
                locked: false,
            },
        );
        let rect = |x0: f64, x1: f64| {
            vec![
                Point::mm(x0, 1.0),
                Point::mm(x1, 1.0),
                Point::mm(x1, 19.0),
                Point::mm(x0, 19.0),
            ]
        };
        for (id, layer, outline) in [
            ("zt", CopperLayer::Top, rect(12.0, 29.0)),
            ("zb", CopperLayer::Bottom, rect(1.0, 29.0)),
        ] {
            p.pcb.zones.insert(
                id.into(),
                Zone {
                    id: id.into(),
                    layer,
                    net: "GND".into(),
                    outline,
                    clearance: 300_000,
                },
            );
        }
        p.pcb.tracks.insert(
            "split".into(),
            Track {
                id: "split".into(),
                layer: CopperLayer::Top,
                width: 250_000,
                a: Point::mm(20.0, 0.5),
                b: Point::mm(20.0, 19.5),
                net: "SIG".into(),
                arc_deg: None,
            },
        );
        p
    }

    fn apply(p: &Project, plan: &StitchPlan) -> Project {
        let mut q = p.clone();
        for (i, v) in plan.vias.iter().enumerate() {
            q.pcb.vias.insert(
                format!("v{i}"),
                Via {
                    id: format!("v{i}"),
                    position: v.position,
                    drill: v.drill,
                    diameter: v.diameter,
                    net: v.net.clone(),
                    from: CopperLayer::Top,
                    to: CopperLayer::Bottom,
                },
            );
        }
        for (i, t) in plan.tracks.iter().enumerate() {
            q.pcb.tracks.insert(
                format!("t{i}"),
                Track {
                    id: format!("t{i}"),
                    layer: t.layer,
                    width: t.width,
                    a: t.a,
                    b: t.b,
                    net: t.net.clone(),
                    arc_deg: None,
                },
            );
        }
        q
    }

    /// A top pour that reaches both pads of R1 is no reason to leave them without a via, nor is a
    /// plane on one layer only; a second run adds nothing.
    #[test]
    fn a_pad_far_from_any_via_gets_one_of_its_own() {
        for plane_only in [false, true] {
            let mut p = board();
            p.pcb.tracks.clear();
            match plane_only {
                true => drop(p.pcb.zones.remove("zt")),
                false => {
                    let all = rect(Point::mm(1.0, 1.0), Point::mm(29.0, 19.0));
                    p.pcb.zones.get_mut("zt").unwrap().outline = all;
                }
            }
            let first = plan(&p, None);
            // In one pour the pads may share a via that is near both.
            let least = if plane_only { 2 } else { 1 };
            let notes = &first.notes;
            assert!(first.pads_stitched >= least, "{plane_only}: {notes:?}");
            let done = apply(&p, &first);
            assert!(analyse(&done).shorts.is_empty());
            let copper = crate::copper::obstacles(&done);
            let zones = done.pcb.zones.keys();
            let fills: Vec<ZoneFill> = zones
                .filter_map(|id| crate::copper::fill_zone_raw(&done, id, &copper))
                .collect();
            for pad in copper.iter().filter(|i| i.kind == ItemKind::Pad) {
                assert!(tapped(&copper, &fills, pad, |_| false), "{}", pad.sub);
            }
            assert!(plan(&done, None).vias.is_empty(), "{plane_only}");
        }
    }

    /// The via would go through the pour of a net that carries the load: it is not placed.
    #[test]
    fn a_pad_via_does_not_cut_a_strong_pour() {
        let mut p = board();
        p.pcb.tracks.clear();
        p.pcb.zones.remove("zt");
        let load = Zone {
            id: "load".into(),
            layer: CopperLayer::Inner(1),
            net: "VBAT".into(),
            outline: rect(Point::mm(1.0, 1.0), Point::mm(29.0, 19.0)),
            clearance: 300_000,
        };
        p.pcb.board.stackup =
            eak_core::Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", eak_core::FR4_ER);
        p.pcb.zones.insert("load".into(), load);
        assert_eq!(plan(&p, Some("GND")).pads_stitched, 2);
        p.pcb.zones.get_mut("load").unwrap().layer = CopperLayer::Top;
        p.constraints.net_currents_a.insert("VBAT".into(), 20.0);
        assert_eq!(plan(&p, Some("GND")).pads_stitched, 0);
    }

    /// ADR-0126: a region limits which pads and islands are looked at and where new copper goes.
    #[test]
    fn a_region_keeps_the_stitching_inside() {
        let area = |x0: f64, x1: f64, layers: Option<Vec<CopperLayer>>| RouteRegion {
            rect: Some(Rect {
                min: Point::mm(x0, 6.0),
                max: Point::mm(x1, 14.0),
            }),
            outline: None,
            layers,
        };
        let within = |plan: &StitchPlan, r: &RouteRegion| {
            let ring = r.ring().unwrap();
            for v in &plan.vias {
                assert!(r.holds(v.position, v.diameter as f64 / 2.0), "{v:?}");
            }
            for t in &plan.tracks {
                assert!(ring_holds(&ring, (t.a, t.b), t.width as f64 / 2.0), "{t:?}");
            }
        };
        let p = board();
        assert_eq!(plan(&p, None).vias.len(), 4);
        // Round R1 there are its two pads and no island.
        let left = area(4.0, 11.5, None);
        let first = plan_in(&p, None, Some(&left)).unwrap();
        assert_eq!((first.pads_stitched, first.islands_stitched), (2, 0));
        within(&first, &left);
        // The same place, but no track may lie on the layer of the pads.
        let bottom = area(4.0, 11.5, Some(vec![CopperLayer::Bottom]));
        let none = plan_in(&p, None, Some(&bottom)).unwrap();
        assert!(none.vias.is_empty() && none.tracks.is_empty(), "{none:?}");
        assert!(none.notes[0].contains("layers of the region"), "{none:?}");
        // One of the two islands lies right of x = 20 mm; the deepest place of it is outside.
        let p = apply(&p, &first);
        let right = area(21.0, 23.0, None);
        let second = plan_in(&p, None, Some(&right)).unwrap();
        assert_eq!((second.pads_stitched, second.islands_stitched), (0, 1));
        within(&second, &right);
        // Too narrow for a via: said, and nothing is placed outside instead.
        let narrow = plan_in(&p, None, Some(&area(24.0, 24.4, None))).unwrap();
        assert!(narrow.vias.is_empty(), "{narrow:?}");
        assert!(narrow.notes[0].contains("inside the region"), "{narrow:?}");
        // What is no region is refused, never read as the whole board.
        assert!(plan_in(&p, None, Some(&RouteRegion::default())).is_err());
    }

    fn rect(a: Point, b: Point) -> Vec<Point> {
        vec![a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)]
    }

    fn keep_out(p: &mut Project, id: &str, what: RegionObject, outline: Vec<Point>) {
        let region = Region {
            id: id.into(),
            name: String::new(),
            outline,
            layers: vec![],
            forbid: [what].into(),
            min_track_width: None,
            max_track_width: None,
        };
        p.pcb.regions.insert(id.into(), region);
    }

    #[test]
    fn stitching_stays_out_of_keep_outs() {
        let mut p = board();
        let before = plan(&p, Some("GND"));
        assert_eq!(before.vias.len(), 4, "{:?}", before.notes);
        for (i, v) in before.vias.iter().enumerate() {
            let (c, h) = (v.position, 500_000);
            let square = rect(Point::new(c.x - h, c.y - h), Point::new(c.x + h, c.y + h));
            keep_out(&mut p, &format!("v{i}"), RegionObject::Vias, square);
        }
        let above = rect(Point::mm(6.0, 10.6), Point::mm(10.0, 13.0));
        keep_out(&mut p, "t", RegionObject::Tracks, above);
        let after = plan(&p, Some("GND"));
        assert_eq!(after.pads_stitched, 2, "{:?}", after.notes);
        assert_eq!(after.islands_stitched, 2, "{:?}", after.notes);
        for r in p.pcb.regions.values() {
            let area = Shape {
                core: Core::Polygon(r.outline.clone()),
                radius: 0.0,
            };
            let gap = |a: Point, b: Point, width: i64| {
                let s = Shape {
                    core: Core::Segment(a, b),
                    radius: width as f64 / 2.0,
                };
                distance(&s, &area)
            };
            if r.forbids(RegionObject::Tracks) {
                assert!(after.tracks.iter().all(|t| gap(t.a, t.b, t.width) > 0.0));
            } else {
                let clear = |v: &RoutedVia| gap(v.position, v.position, v.diameter) > 0.0;
                assert!(after.vias.iter().all(clear), "{}", r.id);
            }
        }
    }

    #[test]
    fn stitching_keeps_the_hole_spacing_and_stays_out_of_cut_outs() {
        let mut p = board();
        let first = plan(&p, Some("GND"));
        // A cut-out where an island got its via, and a 3 mm hole spacing rule.
        let c = first.vias[3].position;
        let cut = Cutout {
            id: "c".into(),
            outline: rect(
                Point::new(c.x - 500_000, c.y - 500_000),
                Point::new(c.x + 500_000, c.y + 500_000),
            ),
        };
        p.pcb.cutouts.insert("c".into(), cut.clone());
        p.constraints.clearance_matrix.push(ClearanceCell {
            a: ObjectClass::Hole,
            b: ObjectClass::Hole,
            clearance: 3_000_000,
        });
        let plan = plan(&p, Some("GND"));
        assert_eq!(plan.pads_stitched, 2, "{:?}", plan.notes);
        assert_eq!(plan.islands_stitched, 2, "{:?}", plan.notes);
        let area = Shape {
            core: Core::Polygon(cut.outline),
            radius: 0.0,
        };
        for (i, v) in plan.vias.iter().enumerate() {
            let pad = Shape {
                core: Core::Segment(v.position, v.position),
                radius: v.diameter as f64 / 2.0,
            };
            let edge = p.constraints.board_edge_clearance as f64;
            assert!(distance(&pad, &area) >= edge - 1.0, "{v:?}");
            for o in &plan.vias[..i] {
                let gap = v.position.dist(o.position) - v.drill as f64;
                assert!(gap >= 3_000_000.0 - 1.0, "{gap}");
            }
        }
    }

    #[test]
    fn single_layer_pour_is_reported_not_stitched() {
        let mut p = board();
        p.pcb.zones.remove("zb");
        let plan = plan(&p, Some("GND"));
        assert!(plan.vias.is_empty());
        assert!(
            plan.notes[0].contains("1 layer(s) only"),
            "{:?}",
            plan.notes
        );
    }

    /// Regression for dev-board run B (GND unrouted, 43 pour islands): orphan SMD pads get
    /// escape vias into the bottom pour, both top islands get stitching vias, and the net ends
    /// as one copper group with no short and no via on the SIG track.
    #[test]
    fn stitching_joins_orphan_pads_and_split_pour() {
        let p = board();
        assert_eq!(analyse(&p).net_groups["GND"], 2);
        let plan = plan(&p, Some("GND"));
        assert_eq!(plan.pads_stitched, 2, "{:?}", plan.notes);
        assert_eq!(plan.islands_stitched, 2, "{:?}", plan.notes);
        let q = apply(&p, &plan);
        let c = analyse(&q);
        assert_eq!(c.net_groups["GND"], 1, "{:?}", plan.notes);
        assert!(c.shorts.is_empty(), "{:?}", c.shorts);
        for v in &plan.vias {
            assert!((v.position.x - Point::mm(20.0, 0.0).x).abs() > 300_000);
        }
        // No via on an SMD pad (DRC-036).
        let copper = crate::copper::obstacles(&q);
        for pad in crate::via_in_pad::smd_pads(&q, &copper) {
            for v in &plan.vias {
                let at = (v.position, v.diameter);
                assert!(!pad.under(&q.pcb.board.stackup, at, (v.from, v.to)));
            }
        }
        // Nothing left to do on a second run.
        let again = super::plan(&q, Some("GND"));
        assert!(again.vias.is_empty(), "{:?}", again.vias);
    }

    /// Regression: ground vias cut two power planes, and the call only spoke about ground.
    #[test]
    fn a_hole_that_cuts_a_pour_is_refused() {
        let fill = |cells: Vec<u32>, cols: usize| ZoneFill {
            zone_id: "z".into(),
            net: "1V8".into(),
            layer: CopperLayer::Inner(2),
            pitch: 100_000,
            origin: Point::new(0, 0),
            rows: cells.len() / cols,
            cols,
            cells,
            islands: 1,
            removed_islands: 0,
            reliefs: vec![],
            pieces: Default::default(),
            edges: Default::default(),
            bridges: Default::default(),
        };
        // 8 x 8 mm of copper: a hole of 0.5 mm radius leaves it whole.
        let c = Point::mm(4.0, 4.0);
        assert!(hole_keeps_pour_whole(
            &fill(vec![1; 6400], 80),
            c,
            500_000.0
        ));
        // The same place in a 0.8 mm wide strip cuts it.
        let strip = (0..6400)
            .map(|i| u32::from((36..44).contains(&(i / 80))))
            .collect();
        assert!(!hole_keeps_pour_whole(&fill(strip, 80), c, 500_000.0));
    }
}
