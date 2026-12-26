//! One pair or a few nets at a time, outside a routing run (ADR-0126): a declared pair routed
//! coupled on a layer the caller names, and nets that are routed already given a length.

use super::*;

/// How `route_pair` steers the pair router.
#[derive(Debug, Clone, Default)]
pub struct PairPath {
    /// Layer the coupled part runs on; with `via_points` every second stretch.
    pub(super) layer: Option<CopperLayer>,
    /// Where the pair changes layer, in order from the first end.
    pub(super) via_points: Vec<Point>,
    /// Length to add to both members with coupled bumps, in nm.
    pub(super) extra: f64,
}

/// What `route_pair` is asked for.
#[derive(Debug, Clone, Default)]
pub struct PairAsk {
    /// Either net of a declared pair.
    pub net: String,
    pub layer: Option<CopperLayer>,
    pub via_points: Vec<Point>,
    /// Length the longer member should have, and how far off it may be.
    pub target: Option<(Nm, Nm)>,
    pub max_seconds: Option<u64>,
}

/// Route a declared pair coupled, or say why it cannot be: it is never routed as two single nets.
/// Limits it misses are in `pair_outcomes` and `notes`.
pub fn route_pair(p: &Project, ask: &PairAsk) -> Result<RouteResult, String> {
    let mut pairs = p.constraints.diff_pairs.iter();
    let Some(rule) = pairs.find(|d| d.has(&ask.net)) else {
        return Err(format!(
            "{} is in no declared pair: declare it with SetDiffPair first",
            ask.net
        ));
    };
    let (pos, neg) = (&rule.positive, &rule.negative);
    let open = per_net(&crate::copper::analyse(p).ratsnest);
    if let Some(done) = [pos, neg].into_iter().find(|n| !open.contains_key(*n)) {
        return Err(format!(
            "{done} has no open connection: take out both nets with ClearRouting, then route the pair"
        ));
    }
    let run = |extra: f64| {
        let opts = RouterOptions {
            nets: Some(vec![pos.clone(), neg.clone()]),
            max_seconds: ask.max_seconds,
            pair: Some(PairPath {
                layer: ask.layer,
                via_points: ask.via_points.clone(),
                extra,
            }),
            ..Default::default()
        };
        route(p, &opts)
    };
    let mut res = run(0.0);
    coupled(&res, pos)?;
    let Some((target, tolerance)) = ask.target else {
        return Ok(explained(res, pos));
    };
    let length = |res: &RouteResult| -> Option<f64> {
        let after = with_routes(p, res);
        let copper = crate::copper::items(&after);
        let both = netlen::pair_lengths(&after, &copper, pos, neg)?;
        Some(both[0].nm.max(both[1].nm))
    };
    let Some(mut have) = length(&res) else {
        res.notes.insert(
            0,
            format!("{pos} / {neg}: length UNKNOWN, so nothing was matched"),
        );
        return Ok(explained(res, pos));
    };
    let (target, tolerance) = (target as f64, tolerance as f64);
    if target - have > tolerance {
        let longer = run(target - have);
        let now = length(&longer).filter(|_| coupled(&longer, pos).is_ok());
        if let Some(now) = now.filter(|now| (target - now).abs() < (target - have).abs()) {
            (res, have) = (longer, now);
        }
    }
    let off = have - target;
    let verdict = if off.abs() <= tolerance {
        "within"
    } else if off > 0.0 {
        "NOT within: a longer route cannot be shortened, so lengthen the other nets instead"
    } else {
        "NOT within: no coupled bumps that long fit beside the pair; give it more room or a longer way"
    };
    res.notes.insert(
        0,
        format!(
            "{pos} / {neg}: {:.3} mm long, {:.3} mm from the {:.3} mm asked for, {verdict} the {:.3} mm tolerance",
            have / 1e6,
            off.abs() / 1e6,
            target / 1e6,
            tolerance / 1e6
        ),
    );
    Ok(explained(res, pos))
}

/// `res` with the report of the pair of `pos` among its notes: how it was routed, its skew, and why
/// a limit was missed.
fn explained(mut res: RouteResult, pos: &str) -> RouteResult {
    if let Some(r) = res.pairs.iter().find(|r| r.positive == pos) {
        let note = format!("{} / {}: {}", r.positive, r.negative, r.note);
        res.notes.insert(0, note);
    }
    res
}

/// Whether the pair of `pos` was routed whole and coupled; if not, why.
fn coupled(res: &RouteResult, pos: &str) -> Result<(), String> {
    let Some(r) = res.pairs.iter().find(|r| r.positive == pos) else {
        return Err("there is no open connection of the pair to route".into());
    };
    if r.not_coupled.is_some() || r.coupled_fraction <= 0.0 {
        return Err(r.note.clone());
    }
    let open: Vec<String> = res
        .failed_connections
        .iter()
        .map(|f| format!("{}: {}", f.0, f.3))
        .collect();
    match open.is_empty() {
        true => Ok(()),
        false => Err(open.join("; ")),
    }
}

/// What `tune` is asked for.
#[derive(Debug, Clone, Default)]
pub struct TuneAsk {
    pub nets: Vec<String>,
    /// Unset: the length of the longest of them.
    pub target: Option<Nm>,
    pub tolerance: Nm,
}

/// What became of one net of `tune`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TunedNet {
    pub net: String,
    /// From driver to receiver, as DRC-040 measures it; none while the net is not whole.
    pub before_mm: Option<f64>,
    pub after_mm: Option<f64>,
    pub target_mm: f64,
    pub within: bool,
    /// Why it is not within the tolerance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// Give nets that are routed already a length by adding bumps to their tracks. `tracks` replace
/// `replaced_tracks`; `tuned` has the lengths. Nothing is ever shortened.
pub fn tune(p: &Project, ask: &TuneAsk) -> RouteResult {
    let board = crate::isolation::effective_project(p).into_owned();
    let opts = RouterOptions {
        nets: Some(ask.nets.clone()),
        tune: Some(ask.clone()),
        ..Default::default()
    };
    route_once(&board, &opts, false, &BTreeSet::new()).result
}

/// The tracks of `ask.nets` that change, and what became of each net.
pub(super) fn lengthen_nets(env: &Env, ask: &TuneAsk) -> (Vec<Placed>, Vec<TunedNet>) {
    let stack = &env.p.pcb.board.stackup;
    let nl = env.layers.len();
    let mut placed: Vec<Placed> = vec![];
    for t in env.p.pcb.tracks.values() {
        let straight = t.arc_deg.is_none() && ask.nets.contains(&t.net);
        let layer = stack.index_of(t.layer).filter(|_| straight);
        let (Some(l), Some(&id)) = (layer, env.net_ids.get(&t.net)) else {
            continue;
        };
        let mut pl = Placed {
            conn: usize::MAX,
            net: t.net.clone(),
            id,
            widths: vec![t.width; nl],
            via_drill: 0,
            via_diameter: 0,
            segs: vec![(l, t.a, t.b)],
            necks: vec![],
            vias: vec![],
            blind: vec![],
            shapes: vec![],
            pair: false,
            moved: Some(t.id.clone()),
        };
        pl.shapes = placed_shapes(&pl, nl);
        placed.push(pl);
    }
    let nets: Vec<&str> = ask.nets.iter().map(String::as_str).collect();
    let length = |way: &Way| way.0.as_ref().map(|x| x.nm);
    let before = ways(env, &placed, &nets);
    let longest = before.iter().filter_map(length).fold(0.0, f64::max);
    let target = ask.target.map_or(longest, |t| t as f64);
    let tolerance = (ask.tolerance as f64).max(1.0);
    let mut problems: BTreeMap<&str, String> = BTreeMap::new();
    for (&net, way) in nets.iter().zip(&before) {
        let Some(have) = length(way) else {
            problems.insert(net, "it is not completely routed".into());
            continue;
        };
        let short = target - have;
        if short.abs() <= tolerance {
            continue;
        }
        if short < 0.0 {
            let why = format!(
                "it is {:.3} mm too long, and only a shorter route helps: ClearRouting it and route it first, or raise the target",
                -short / 1e6
            );
            problems.insert(net, why);
            continue;
        }
        // One member alone would leave its pair.
        if env.p.constraints.diff_pairs.iter().any(|d| d.has(net)) {
            let why = format!(
                "it is {:.3} mm short and in a differential pair, whose members only grow together: ClearRouting both, then RouteDiffPair with match_to",
                short / 1e6
            );
            problems.insert(net, why);
            continue;
        }
        let gap = env.specs.get(net).map_or(0, |s| s.track_width);
        let ask = (net, way);
        if diffpair::lengthen(env, &mut placed, ask, gap, short, tolerance).is_some() {
            continue;
        }
        let fits = (1..8).rev().map(|k| short * f64::from(k) / 8.0).find(|x| {
            let mut trial = placed.clone();
            diffpair::lengthen(env, &mut trial, ask, gap, *x, 1.0).is_some()
        });
        let why = format!(
            "it is {:.3} mm short and there is room for about {:.3} mm of bumps beside its tracks: move other copper away, or route it on a longer way",
            short / 1e6,
            fits.unwrap_or(0.0) / 1e6
        );
        problems.insert(net, why);
    }
    // Measured again: a bump that touches its own net elsewhere is a short cut, not length.
    let after = ways(env, &placed, &nets);
    let mut out = vec![];
    let mut undo: Vec<&str> = vec![];
    for ((&net, was), is) in nets.iter().zip(&before).zip(&after) {
        let (was, mut is) = (length(was), length(is));
        let off = |x: Option<f64>| x.map_or(f64::INFINITY, |x| (target - x).abs());
        if off(is) >= off(was) {
            undo.push(net);
            is = was;
        }
        let within = off(is) <= tolerance + 1.0;
        let mm = |x: f64| (x / 1e3).round() / 1e3;
        let problem = problems.remove(net).filter(|_| !within);
        out.push(TunedNet {
            net: net.to_string(),
            before_mm: was.map(mm),
            after_mm: is.map(mm),
            target_mm: mm(target),
            within,
            problem: problem.or_else(|| {
                (!within).then(|| "the bumps that fit touch the net's own copper".into())
            }),
        });
    }
    placed.retain(|pl| pl.segs.len() > 1 && !undo.contains(&pl.net.as_str()));
    (placed, out)
}
