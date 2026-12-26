//! Fan-out plan of a ball grid (ADR-0126): where the via of each ball goes, on which layer it
//! leaves, and which balls cannot escape and why. Nothing is written; `ApplyFanout` lays the plan.
//!
//! Every via position is checked with exact geometry against what is on the board (`route_rules`),
//! so parts under the grid, existing tracks and the board edge count. The plain position is the
//! middle between four balls. Where it does not fit, the nearest one beside it that does is taken.
//! The layer of each ball is an estimate from the tracks that fit between the vias, not a route.

use crate::copper::{core_center, distance, CopperItem, ItemKind};
use crate::route_rules::BoardRules;
use crate::router::{RoutedTrack, RoutedVia};
use crate::routing_intel::{net_spec, NetSpec};
use crate::via_in_pad::{smd_pads, PadUse, SmdPad};
use eak_core::{CopperLayer, Id, LayerKind, Nm, Point, Project, Rect, Rotation};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Positions beside the plain one are tried in steps of this, up to a quarter of the pitch.
const SHIFT_STEP: Nm = 20_000;
/// Gap between two parts in a row under the grid.
const PART_GAP: Nm = 250_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViaSize {
    pub drill: Nm,
    pub diameter: Nm,
}

#[derive(Debug, Clone, Default)]
pub struct FanoutRequest {
    pub footprint: Id,
    /// Layers the balls may leave on; unset = every signal layer.
    pub layers: Option<Vec<CopperLayer>>,
    /// Unset = the via of each net's class.
    pub via: Option<ViaSize>,
    /// These get the first choice of positions and of layers.
    pub priority_nets: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Escape {
    /// A track on the layer of the ball, without a via.
    Surface,
    /// A short track to a via between the balls.
    DogBone,
    /// A filled and capped via in the ball.
    ViaInPad,
    /// A track or via is already joined to the ball.
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BallPlan {
    pub ball: String,
    pub net: String,
    /// 0 = outermost.
    pub ring: usize,
    pub escape: Escape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<RoutedVia>,
    /// The track from the ball to its via.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<RoutedTrack>,
    /// How far the via is from the middle between four balls.
    #[serde(default)]
    pub shift: Nm,
    /// Layer the ball leaves the grid on; none for a net with a plane or pour, which its via joins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<CopperLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanoutReason {
    /// No position for its via keeps every rule.
    NoViaPosition,
    /// The positions that would do are taken by other balls.
    PositionsTaken,
    /// The channels between the vias are full on every layer.
    NoChannel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockedBall {
    pub ball: String,
    pub net: String,
    pub ring: usize,
    pub reason: FanoutReason,
    /// Pads, vias, tracks and edges in the way at the four plain positions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerUse {
    pub layer: CopperLayer,
    /// Tracks that fit between two neighbouring vias (balls, on the layer of the balls).
    pub tracks_per_channel: usize,
    /// Tracks that can leave the grid on this layer, estimated.
    pub capacity: usize,
    pub used: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartMove {
    pub footprint_id: Id,
    pub refdes: String,
    pub position: Point,
    pub rotation: Rotation,
}

/// A placement of the parts under the grid that lets more balls escape: worked out, then planned
/// again with the parts there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanoutSuggestion {
    pub text: String,
    pub moves: Vec<PartMove>,
    /// Largest shift of a via in the plan made with the parts moved.
    pub via_shift: Nm,
    pub blocked_before: usize,
    pub blocked_after: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanoutPlan {
    pub footprint_id: Id,
    pub refdes: String,
    pub pitch: Nm,
    pub balls: usize,
    /// Balls whose net has another pad somewhere.
    pub connected: usize,
    /// Of the connected balls, how many get out at the same time if every via has to stand exactly in
    /// the middle between four balls. Balls that need no via count.
    pub fit_plain_grid: usize,
    /// Every ball that escapes, in the order to route them: by ring, outermost first, the priority
    /// nets first in each ring.
    pub plan: Vec<BallPlan>,
    pub blocked: Vec<BlockedBall>,
    pub layers: Vec<LayerUse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<FanoutSuggestion>,
    pub limitations: Vec<String>,
}

/// One ball that has to get out.
struct Ball<'a> {
    name: String,
    net: &'a str,
    at: Point,
    /// Column and row in the grid.
    cell: (usize, usize),
    ring: usize,
    first: bool,
    /// Its net has a plane or pour: the via is the escape.
    poured: bool,
}

/// The plan for one ball grid, with a better placement of the parts under it if one is found.
pub fn plan(p: &Project, ask: &FanoutRequest) -> Result<FanoutPlan, String> {
    eak_core::budget::checkpoint();
    let board = crate::isolation::effective_project(p);
    let p = board.as_ref();
    let mut out = plan_once(p, ask)?;
    if !out.blocked.is_empty() {
        out.suggestion = suggest(p, ask, &out)?;
    }
    Ok(out)
}

/// The different values among `coords`, in order; closer than 1 µm counts as the same.
fn lines(coords: impl Iterator<Item = Nm>) -> Vec<Nm> {
    let mut all: Vec<Nm> = coords.collect();
    all.sort_unstable();
    all.dedup_by(|a, b| *a - *b < 1_000);
    all
}

fn line_of(lines: &[Nm], v: Nm) -> usize {
    let near = |i: &usize| (lines[*i] - v).abs();
    (0..lines.len()).min_by_key(near).unwrap_or(0)
}

fn plan_once(p: &Project, ask: &FanoutRequest) -> Result<FanoutPlan, String> {
    let fp = p
        .pcb
        .footprints
        .get(&ask.footprint)
        .ok_or_else(|| format!("no footprint {}", ask.footprint))?;
    let mut rules = BoardRules::new(p);
    let copper: Vec<CopperItem> = rules.copper.clone();
    let pads = smd_pads(p, &copper);
    let own = |x: &&SmdPad| x.usage == PadUse::Ball && x.footprint() == &fp.id;
    let grid: Vec<&SmdPad> = pads.iter().filter(own).collect();
    if grid.is_empty() {
        return Err(format!(
            "{} is no ball grid: it has fewer than 9 round surface-mount pads",
            fp.refdes
        ));
    }
    let center = |x: &SmdPad| core_center(&x.shape().core);
    let xs = lines(grid.iter().map(|x| center(x).x));
    let ys = lines(grid.iter().map(|x| center(x).y));
    let step = |l: &[Nm]| l.windows(2).map(|w| w[1] - w[0]).min();
    let pitch = step(&xs).into_iter().chain(step(&ys)).min().unwrap_or(0);
    let size = grid.iter().map(|x| x.shape().bbox().width()).max();
    let size = size.unwrap_or(0);
    let ball_layer = grid[0].item.layer;
    let stack = &p.pcb.board.stackup;
    let layers = stack.layer_ids();
    let bounds = Rect::from_points(&grid.iter().map(|x| center(x)).collect::<Vec<_>>());
    let bounds = bounds.ok_or("the grid has no extent")?;
    rules.keep_near(&bounds.inflate(3 * pitch.max(1_000_000)));

    // Signal layers in the order the rings use them: the balls' own layer, then away from it.
    let mut signal: Vec<CopperLayer> = layers
        .iter()
        .copied()
        .filter(|l| stack.kind_of(*l) != Some(LayerKind::Plane))
        .filter(|l| ask.layers.as_ref().is_none_or(|a| a.contains(l)))
        .collect();
    if ball_layer == CopperLayer::Bottom {
        signal.reverse();
    }

    let mut pads_of: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
    for it in copper.iter().filter(|it| it.kind == ItemKind::Pad) {
        let key = (it.object_id.as_str(), it.sub.as_str());
        pads_of.entry(it.net.as_str()).or_default().insert(key);
    }
    let (cols, rows) = (xs.len(), ys.len());
    let mut balls: Vec<Ball> = vec![];
    for x in &grid {
        let net = x.item.net.as_str();
        if net.is_empty() || pads_of.get(net).map_or(0, BTreeSet::len) < 2 {
            continue;
        }
        let at = center(x);
        let cell = (line_of(&xs, at.x), line_of(&ys, at.y));
        balls.push(Ball {
            name: x.item.sub.clone(),
            net,
            at,
            cell,
            ring: cell
                .0
                .min(cell.1)
                .min(cols - 1 - cell.0)
                .min(rows - 1 - cell.1),
            first: ask.priority_nets.iter().any(|n| n == net),
            poured: p.pcb.zones.values().any(|z| z.net == net),
        });
    }
    let connected = balls.len();

    let nets = balls.iter().map(|b| b.net).chain([""]);
    let specs: BTreeMap<&str, NetSpec> = nets.map(|n| (n, net_spec(p, n))).collect();
    // What a typical signal net needs decides how many tracks pass between two pads or vias.
    let widest = |of: &dyn Fn(&str) -> Nm| {
        let signals = balls.iter().filter(|b| !b.poured);
        let mut all: Vec<Nm> = signals.map(|b| of(b.net)).collect();
        all.sort_unstable();
        all.get(all.len() / 2).copied().unwrap_or(of(""))
    };
    let gap = widest(&|n| specs[n].clearance);
    let via_of = |net: &str| {
        ask.via.unwrap_or(ViaSize {
            drill: specs[net].via_drill,
            diameter: specs[net].via_diameter,
        })
    };
    let via_width = widest(&|n| via_of(n).diameter);
    let track_on = |l: CopperLayer| widest(&|n| specs[n].width_on(l));
    let between = |thing: Nm, l: CopperLayer| -> usize {
        let room = pitch - thing - gap;
        (room / (track_on(l) + gap).max(1)).max(0) as usize
    };

    // The outer rings leave on their own layer, as many as tracks fit between two balls.
    let on_surface = signal.contains(&ball_layer);
    let surface_tracks = between(size, ball_layer);
    let surface = |b: &Ball| on_surface && !b.poured && b.ring <= surface_tracks;

    let joined = |b: &Ball| {
        let mut laid = copper.iter().filter(|it| {
            matches!(it.kind, ItemKind::Track | ItemKind::Via)
                && it.net == b.net
                && it.layer == ball_layer
        });
        let ball = grid.iter().find(|x| x.item.sub == b.name);
        ball.is_some_and(|x| laid.any(|it| distance(&it.shape, x.shape()) <= 0.0))
    };

    // Candidate positions: the four gaps round a ball.
    let sites = |b: &Ball| -> [(i64, i64); 4] {
        // Away from the middle of the grid first, which leaves the cross in the middle free.
        let dx = if 2 * b.cell.0 < cols { -1 } else { 1 };
        let dy = if 2 * b.cell.1 < rows { -1 } else { 1 };
        [(dx, dy), (dx, -dy), (-dx, dy), (-dx, -dy)]
    };
    let spot = |b: &Ball, (dx, dy): (i64, i64)| {
        Point::new(b.at.x + dx * pitch / 2, b.at.y + dy * pitch / 2)
    };
    let filled = p.manufacturing.vias_filled_capped;
    let ends = (layers[0], layers[layers.len() - 1]);
    let mut shifts: Vec<(Nm, Nm)> = vec![];
    let most = pitch / 4 / SHIFT_STEP;
    for i in -most..=most {
        for j in -most..=most {
            shifts.push((i * SHIFT_STEP, j * SHIFT_STEP));
        }
    }
    shifts.sort_by_key(|(x, y)| (x * x + y * y, *x, *y));

    // The first position beside `site` where the via and its track keep every rule.
    let fits = |rules: &BoardRules, b: &Ball, plain_only: bool| -> Vec<(usize, Point)> {
        eak_core::budget::checkpoint();
        let (via, spec) = (via_of(b.net), &specs[b.net]);
        let near = Rect::centered(b.at, 4 * pitch, 4 * pitch);
        let around = |x: &&SmdPad| x.shape().bbox().intersects(&near);
        let around: Vec<&SmdPad> = pads.iter().filter(around).collect();
        let round = rules.via(b.net, via.drill, via.diameter).near(&near);
        let track = rules.track(b.net, ball_layer, spec.neck_width).near(&near);
        let mut out = vec![];
        for (k, site) in sites(b).into_iter().enumerate() {
            let middle = spot(b, site);
            let tries = if plain_only { 1 } else { shifts.len() };
            let found = shifts[..tries].iter().find_map(|(x, y)| {
                let at = Point::new(middle.x + x, middle.y + y);
                let on_pad = |x: &&SmdPad| x.under(stack, (at, via.diameter), ends);
                let ok = round.clear(at, at, 0.0)
                    && track.clear(b.at, at, 0.0)
                    && !around.iter().any(on_pad);
                ok.then_some(at)
            });
            out.extend(found.map(|at| (k, at)));
        }
        out
    };

    // Which gap each ball takes: a matching, so that no ball is shut out by another's choice
    // when there is a way to serve both. Priority nets first, then from the inside out, because the
    // inner balls have no other way.
    let mut order: Vec<usize> = (0..balls.len()).collect();
    order.sort_by_key(|&i| {
        let b = &balls[i];
        (!b.first, std::cmp::Reverse(b.ring), b.cell)
    });
    let need: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&i| !surface(&balls[i]) && !joined(&balls[i]))
        .collect();
    let options = |plain_only: bool| -> BTreeMap<usize, Vec<(i64, i64)>> {
        let gaps = |&i: &usize| {
            let b = &balls[i];
            let all = sites(b);
            let gaps = fits(&rules, b, plain_only).into_iter().map(|(k, _)| {
                let (dx, dy) = all[k];
                (2 * b.cell.0 as i64 + dx, 2 * b.cell.1 as i64 + dy)
            });
            (i, gaps.collect())
        };
        need.iter().map(gaps).collect()
    };
    let shared = |options: &BTreeMap<usize, Vec<(i64, i64)>>| {
        let mut taken: BTreeMap<(i64, i64), usize> = BTreeMap::new();
        for &i in &need {
            assign(i, options, &mut taken, &mut BTreeSet::new());
        }
        taken
    };
    let fit_plain_grid = connected - need.len() + shared(&options(true)).len();
    let options = options(false);
    let taken = shared(&options);
    let gap_of: BTreeMap<usize, (i64, i64)> = taken.iter().map(|(g, i)| (*i, *g)).collect();

    let mut plan: Vec<BallPlan> = vec![];
    let mut blocked: Vec<BlockedBall> = vec![];
    let entry = |b: &Ball, escape| BallPlan {
        ball: b.name.clone(),
        net: b.net.into(),
        ring: b.ring,
        escape,
        via: None,
        track: None,
        shift: 0,
        layer: None,
    };
    for &i in &order {
        let b = &balls[i];
        if joined(b) {
            plan.push(entry(b, Escape::Done));
            continue;
        }
        if surface(b) {
            plan.push(entry(b, Escape::Surface));
            continue;
        }
        let (via, spec) = (via_of(b.net), &specs[b.net]);
        let through = |at: Point| RoutedVia {
            position: at,
            drill: via.drill,
            diameter: via.diameter,
            net: b.net.into(),
            from: ends.0,
            to: ends.1,
        };
        // Its own gap first, with the vias and tracks placed so far on the board.
        let mut found = fits(&rules, b, false);
        let mine = gap_of.get(&i).map(|g| {
            let d = (g.0 - 2 * b.cell.0 as i64, g.1 - 2 * b.cell.1 as i64);
            sites(b).iter().position(|s| *s == d)
        });
        let wanted = mine.flatten();
        found.sort_by_key(|(k, _)| Some(*k) != wanted);
        if let Some(&(k, at)) = found.first() {
            rules.add_via(b.net, at, via.drill, via.diameter);
            rules.add_track(b.net, ball_layer, (b.at, at), spec.neck_width);
            plan.push(BallPlan {
                via: Some(through(at)),
                track: Some(RoutedTrack {
                    layer: ball_layer,
                    a: b.at,
                    b: at,
                    width: spec.neck_width,
                    net: b.net.into(),
                }),
                shift: at.dist(spot(b, sites(b)[k])).round() as Nm,
                ..entry(b, Escape::DogBone)
            });
            continue;
        }
        let in_ball = rules.via(b.net, via.drill, via.diameter);
        if filled && in_ball.clear(b.at, b.at, 0.0) {
            rules.add_via(b.net, b.at, via.drill, via.diameter);
            plan.push(BallPlan {
                via: Some(through(b.at)),
                ..entry(b, Escape::ViaInPad)
            });
            continue;
        }
        let some = options.get(&i).is_some_and(|o| !o.is_empty());
        let (by, short) = in_the_way(p, &rules, b, (via, &sites(b).map(|s| spot(b, s))));
        let reason = match some {
            true => FanoutReason::PositionsTaken,
            false => FanoutReason::NoViaPosition,
        };
        let detail = format!(
            "no {:.2} mm via keeps every rule within {:.2} mm of the four middles between its neighbours: {}{}",
            via.diameter as f64 / 1e6,
            (most * SHIFT_STEP) as f64 / 1e6,
            by.join(", "),
            if filled { "; nor one in the ball" } else { "" }
        );
        let detail = match short {
            Some(s) => format!("{detail}; the nearest leaves {s:.3} mm too little"),
            None => detail,
        };
        blocked.push(BlockedBall {
            ball: b.name.clone(),
            net: b.net.into(),
            ring: b.ring,
            reason,
            by,
            detail,
        });
    }

    // Channels: tracks leave between the vias of the outermost ring that has any.
    let sides = 2 * (cols.saturating_sub(1) + rows.saturating_sub(1));
    let mut channels: Vec<LayerUse> = signal
        .iter()
        .map(|&layer| {
            let ball_side = layer == ball_layer;
            let tracks = between(if ball_side { size } else { via_width }, layer);
            let direct = if ball_side { sides } else { 0 };
            LayerUse {
                layer,
                tracks_per_channel: tracks,
                capacity: direct + sides * tracks,
                used: 0,
            }
        })
        .collect();
    plan.sort_by_key(|x| {
        let first = ask.priority_nets.contains(&x.net);
        (x.ring, !first, x.ball.clone())
    });
    let mut full: BTreeSet<String> = BTreeSet::new();
    let poured: BTreeSet<&str> = balls.iter().filter(|b| b.poured).map(|b| b.net).collect();
    for first in [true, false] {
        for x in plan.iter_mut() {
            if ask.priority_nets.contains(&x.net) != first {
                continue;
            }
            if x.escape == Escape::Done || poured.contains(x.net.as_str()) {
                continue;
            }
            let own = |c: &&mut LayerUse| {
                (c.layer == ball_layer) == (x.escape == Escape::Surface) && c.used < c.capacity
            };
            match channels.iter_mut().find(own) {
                Some(c) => {
                    c.used += 1;
                    x.layer = Some(c.layer);
                }
                None => {
                    full.insert(x.ball.clone());
                }
            }
        }
    }
    let (stuck, plan): (Vec<BallPlan>, Vec<BallPlan>) =
        plan.into_iter().partition(|x| full.contains(&x.ball));
    blocked.extend(stuck.into_iter().map(|x| BlockedBall {
        ball: x.ball,
        net: x.net,
        ring: x.ring,
        reason: FanoutReason::NoChannel,
        by: vec![],
        detail: "a via fits, but the tracks of the other balls fill the channels of every layer it may leave on: allow more layers, or thinner tracks and smaller vias (UpsertNetClass)".into(),
    }));
    blocked.sort_by(|a, b| (a.ring, &a.ball).cmp(&(b.ring, &b.ball)));
    Ok(FanoutPlan {
        footprint_id: fp.id.clone(),
        refdes: fp.refdes.clone(),
        pitch,
        balls: grid.len(),
        connected,
        fit_plain_grid,
        plan,
        blocked,
        layers: channels,
        suggestion: None,
        limitations: vec![
            "the layer of each ball is an estimate from the tracks that fit between neighbouring vias; only a routing run proves it".into(),
            "vias are through vias; blind and buried spans are not planned".into(),
            "a differential pair is planned as two nets".into(),
        ],
    })
}

/// Give ball `i` a gap, moving other balls to another of theirs if that makes room.
fn assign(
    i: usize,
    options: &BTreeMap<usize, Vec<(i64, i64)>>,
    taken: &mut BTreeMap<(i64, i64), usize>,
    seen: &mut BTreeSet<(i64, i64)>,
) -> bool {
    for &g in options.get(&i).into_iter().flatten() {
        if !seen.insert(g) {
            continue;
        }
        let holder = taken.get(&g).copied();
        if holder.is_none_or(|o| assign(o, options, taken, seen)) {
            taken.insert(g, i);
            return true;
        }
    }
    false
}

/// What stands in the way of a via of ball `b` at each of `spots`, named by designator, and by how
/// little (mm) the best of them misses.
fn in_the_way(
    p: &Project,
    rules: &BoardRules,
    b: &Ball,
    (via, spots): (ViaSize, &[Point; 4]),
) -> (Vec<String>, Option<f64>) {
    let round = rules.via(b.net, via.drill, via.diameter);
    let mut names: Vec<String> = vec![];
    let mut least: Option<f64> = None;
    for &at in spots {
        let mut worst: f64 = 0.0;
        for (o, d) in round.hits(at, at, 0.0) {
            worst = worst.max(o.required() - d);
            let name = match o.copper() {
                Some(it) if it.object_id.starts_with("~new") => {
                    format!("the via of {}", it.net)
                }
                Some(it) if it.kind == ItemKind::Pad => {
                    let fp = p.pcb.footprints.get(&it.object_id);
                    let part = fp.map_or(it.object_id.as_str(), |f| f.refdes.as_str());
                    format!("pad {part}.{} ({})", it.sub, it.layer.name())
                }
                Some(it) => format!("a {} track or via", it.net),
                None => continue,
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if let Some(e) = round.edge_violation(at, at, 0.0) {
            worst = worst.max(e.required as f64 - e.measured);
            if !names.contains(&e.object) {
                names.push(e.object);
            }
        }
        if worst > 0.0 {
            least = Some(least.map_or(worst, |l| l.min(worst)));
        }
    }
    if names.is_empty() {
        names.push("a pad of its own net or the track to the via".into());
    }
    names.truncate(6);
    (names, least.map(|l| l / 1e6))
}

/// Put the two-pad parts under the grid on every second row of balls, which leaves the vias two
/// rows of their own to move aside in, and plan again. The best of the four ways, if it helps.
fn suggest(
    p: &Project,
    ask: &FanoutRequest,
    now: &FanoutPlan,
) -> Result<Option<FanoutSuggestion>, String> {
    let Some(fp) = p.pcb.footprints.get(&ask.footprint) else {
        return Ok(None);
    };
    let centers = |id: &Id| -> Vec<Point> {
        let Some(f) = p.pcb.footprints.get(id) else {
            return vec![];
        };
        let def = p.library.get(&f.component_id);
        let pads = def.into_iter().flat_map(|d| &d.footprint.pads);
        pads.map(|x| p.pad_position(f, x)).collect()
    };
    let balls = centers(&fp.id);
    let Some(area) = Rect::from_points(&balls) else {
        return Ok(None);
    };
    let under: Vec<&Id> = p
        .pcb
        .footprints
        .values()
        .filter(|f| f.side != fp.side && !f.locked)
        .filter(|f| {
            let c = centers(&f.id);
            c.len() == 2 && c.iter().any(|x| area.contains(*x))
        })
        .map(|f| &f.id)
        .collect();
    if under.is_empty() {
        return Ok(None);
    }
    let xs = lines(balls.iter().map(|b| b.x));
    let ys = lines(balls.iter().map(|b| b.y));
    let mut best: Option<(FanoutPlan, Vec<PartMove>, bool)> = None;
    for (along_x, parity) in [(true, 0), (true, 1), (false, 0), (false, 1)] {
        let mut q = p.clone();
        let mut moves = vec![];
        let (rows, run) = if along_x { (&ys, &xs) } else { (&xs, &ys) };
        let mut used: Vec<(usize, Nm, Nm)> = vec![];
        for id in &under {
            let Some(f) = q.pcb.footprints.get(*id).cloned() else {
                continue;
            };
            let Some(place) = in_a_row(p, &f, (along_x, parity), (rows, run), now.pitch, &mut used)
            else {
                continue;
            };
            if let Some(f) = q.pcb.footprints.get_mut(*id) {
                (f.position, f.rotation) = (place.position, place.rotation);
            }
            moves.push(place);
        }
        if moves.len() < under.len() {
            continue;
        }
        let then = plan_once(&q, ask)?;
        let better =
            |(b, _, _): &(FanoutPlan, Vec<PartMove>, bool)| then.blocked.len() < b.blocked.len();
        if best.as_ref().is_none_or(better) {
            best = Some((then, moves, along_x));
        }
    }
    let Some((then, moves, along_x)) = best else {
        return Ok(None);
    };
    if then.blocked.len() >= now.blocked.len() {
        return Ok(None);
    }
    let via_shift = then.plan.iter().map(|x| x.shift).max().unwrap_or(0);
    let mm = |v: Nm| v as f64 / 1e6;
    let text = format!(
        "put the {} two-pad part(s) under {} on every second {} of balls, pads along it, and move the vias up to {:.2} mm away from them: {} ball(s) stay blocked instead of {}. Send `moves` as MoveFootprint steps, then plan again",
        moves.len(),
        now.refdes,
        if along_x { "row" } else { "column" },
        mm(via_shift),
        then.blocked.len(),
        now.blocked.len()
    );
    Ok(Some(FanoutSuggestion {
        text,
        moves,
        via_shift,
        blocked_before: now.blocked.len(),
        blocked_after: then.blocked.len(),
    }))
}

/// The free place nearest to part `f` on every second of `rows`, with its two pads along the row.
/// `used`: row and extent of the parts placed so far.
fn in_a_row(
    p: &Project,
    f: &eak_core::FootprintInstance,
    (along_x, parity): (bool, usize),
    (rows, run): (&[Nm], &[Nm]),
    pitch: Nm,
    used: &mut Vec<(usize, Nm, Nm)>,
) -> Option<PartMove> {
    let def = &p.library.get(&f.component_id)?.footprint;
    let places = |f: &eak_core::FootprintInstance| -> Vec<Point> {
        def.pads.iter().map(|x| p.pad_position(f, x)).collect()
    };
    let mut turned = f.clone();
    let mut half = 0;
    for rotation in [f.rotation, Rotation::R0, Rotation::R90] {
        turned.rotation = rotation;
        let at = places(&turned);
        let d = at[1].minus(at[0]);
        let (long, across) = if along_x { (d.x, d.y) } else { (d.y, d.x) };
        if long.abs() > across.abs() {
            let size = def.pads.iter().map(|x| x.size_x.max(x.size_y)).max()?;
            half = (long.abs() + size + PART_GAP) / 2;
            break;
        }
    }
    if half == 0 {
        return None;
    }
    let at = places(&turned);
    let middle = Point::new((at[0].x + at[1].x) / 2, (at[0].y + at[1].y) / 2);
    let (first, last) = (*run.first()?, *run.last()?);
    let mut best: Option<(i128, usize, Nm, Point)> = None;
    for (r, &row) in rows.iter().enumerate().filter(|(r, _)| r % 2 == parity) {
        let mut s = first;
        while s <= last {
            let free = !used
                .iter()
                .any(|&(o, a, b)| o == r && s - half < b && a < s + half);
            let to = if along_x {
                Point::new(s, row)
            } else {
                Point::new(row, s)
            };
            let d = to.minus(middle);
            let far = i128::from(d.x).pow(2) + i128::from(d.y).pow(2);
            if free && best.is_none_or(|b| far < b.0) {
                best = Some((far, r, s, to));
            }
            s += (pitch / 2).max(1);
        }
    }
    let (_, r, s, to) = best?;
    used.push((r, s - half, s + half));
    Some(PartMove {
        footprint_id: f.id.clone(),
        refdes: f.refdes.clone(),
        position: turned.position.plus(to.minus(middle)),
        rotation: turned.rotation,
    })
}
