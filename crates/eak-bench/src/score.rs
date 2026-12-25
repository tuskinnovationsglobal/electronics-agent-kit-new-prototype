//! One benchmark case: build a board, place it, route it and measure the committed copper.

use crate::boards::{Board, MatchGroup, Set};
use crate::script::{build, execute};
use eak_core::geom::point_segment_distance;
use eak_core::{CopperLayer, DiffPairRule, Id, Point, Project, Rect, Track, ViaKind};
use eak_engineering::copper::{self, ItemKind};
use eak_engineering::router::RouterOptions;
use eak_runtime::{Command, Engine};
use eak_validation::{drc, CheckState, Report, Severity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Instant;

/// Rules the router checks exactly before it accepts a segment or via (module docs of
/// `eak_engineering::router`). A new error of one of these after `AutoRoute` means the router's
/// exact check and the DRC disagree.
const ROUTER_RULES: [&str; 8] = [
    "DRC-002", "DRC-003", "DRC-005", "DRC-018", "DRC-019", "DRC-021", "DRC-022", "DRC-033",
];
/// Nets whose reference length is below this have no detour ratio (a 0.5 mm hop round a pad
/// would dominate the worst case).
const MIN_DETOUR_REFERENCE_MM: f64 = 2.0;
/// Two members count as coupled where their edge gap is at most this many times the declared gap.
const COUPLED_GAP_FACTOR: f64 = 1.5;

/// How the parts are placed before routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The placement in the board's script.
    Given,
    /// `AutoPlace` from that starting point.
    Autoplace,
}

impl Mode {
    pub const BOTH: [Mode; 2] = [Mode::Given, Mode::Autoplace];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Given => "given",
            Mode::Autoplace => "autoplace",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Ok,
    /// The case ran out of its time budget: a result, not a failure of the benchmark.
    Timeout,
    /// The process panicked or was killed.
    Crash,
    /// The board's own script was refused: a mistake in the benchmark or a changed command.
    BuildFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Detour {
    pub net: String,
    pub ratio: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairScore {
    pub positive: String,
    pub negative: String,
    pub fully_routed: bool,
    /// Share of the pair's track length that runs beside the other member (0..=1).
    pub coupled_fraction: f64,
    /// Length difference; only meaningful when `fully_routed`.
    pub skew_mm: f64,
    pub max_skew_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupScore {
    pub name: String,
    pub fully_routed: bool,
    /// Longest minus shortest net; only meaningful when `fully_routed`.
    pub spread_mm: f64,
    pub max_spread_mm: f64,
}

/// The router's search grid, from its default options and the board size (the engine does not
/// report it).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GridSize {
    pub pitch_mm: f64,
    pub columns: u64,
    pub rows: u64,
    pub layers: u64,
    pub cells: u64,
}

/// What `AutoRoute` said about itself, read back from its response text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RouterClaim {
    pub routed: Option<usize>,
    pub failed: Option<usize>,
    pub rip_ups: Option<usize>,
    /// Refusal text when the command changed nothing.
    pub refused: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseResult {
    pub board: String,
    pub set: Set,
    pub mode: Mode,
    pub level: u8,
    pub status: Status,
    /// Why the status is not OK.
    #[serde(default)]
    pub detail: String,
    pub copper_layers: usize,
    pub parts: usize,
    pub nets: usize,
    /// Pad-to-pad connections open before routing.
    pub connections: usize,
    pub routed: usize,
    pub unrouted: usize,
    pub completion_pct: f64,
    /// Parts `AutoPlace` could not place.
    pub unplaced: usize,
    /// DRC errors after routing, all rules (DRC-004 counts one per open net).
    pub drc_errors: usize,
    /// The same without DRC-004.
    pub drc_errors_excluding_unrouted: usize,
    pub drc_errors_by_rule: BTreeMap<String, usize>,
    /// Errors the placed board already had, DRC-004 left out.
    pub drc_errors_before_routing: BTreeMap<String, usize>,
    /// Rules the DRC could not evaluate (never counted as passing).
    pub drc_unknown_rules: Vec<String>,
    pub track_mm: f64,
    /// Sum over all open nets of the straight-line spanning tree of their pads.
    pub reference_mm: f64,
    pub half_perimeter_mm: f64,
    /// Track length over reference length, completely routed nets only.
    pub length_ratio: Option<f64>,
    pub worst_detour: Option<Detour>,
    pub vias: usize,
    pub vias_by_kind: BTreeMap<String, usize>,
    pub layer_mm: BTreeMap<String, f64>,
    pub pairs: Vec<PairScore>,
    pub groups: Vec<GroupScore>,
    pub grid: GridSize,
    pub router: RouterClaim,
    pub place_s: f64,
    pub route_s: f64,
    /// Hash of the routed layout; equal hashes mean identical copper.
    pub fingerprint: String,
    /// Disagreements between the router, the connectivity analysis and the DRC.
    pub inconsistencies: Vec<String>,
    /// The router's reasons for open connections. Left out for held-out boards.
    pub failures: Vec<String>,
}

impl CaseResult {
    /// A result with no measurements yet.
    pub fn empty(board: &Board, mode: Mode, status: Status, detail: &str) -> CaseResult {
        CaseResult {
            board: board.name.into(),
            set: board.set,
            mode,
            level: board.level,
            status,
            detail: detail.into(),
            copper_layers: 0,
            parts: 0,
            nets: 0,
            connections: 0,
            routed: 0,
            unrouted: 0,
            completion_pct: 0.0,
            unplaced: 0,
            drc_errors: 0,
            drc_errors_excluding_unrouted: 0,
            drc_errors_by_rule: BTreeMap::new(),
            drc_errors_before_routing: BTreeMap::new(),
            drc_unknown_rules: vec![],
            track_mm: 0.0,
            reference_mm: 0.0,
            half_perimeter_mm: 0.0,
            length_ratio: None,
            worst_detour: None,
            vias: 0,
            vias_by_kind: BTreeMap::new(),
            layer_mm: BTreeMap::new(),
            pairs: vec![],
            groups: vec![],
            grid: GridSize::default(),
            router: RouterClaim::default(),
            place_s: 0.0,
            route_s: 0.0,
            fingerprint: String::new(),
            inconsistencies: vec![],
            failures: vec![],
        }
    }
}

/// The command as a caller that sets no option sends it, so a new option needs no change here.
fn with_defaults(command: &str) -> Command {
    serde_json::from_value(serde_json::json!({ "type": command }))
        .expect("every option of the command has a default")
}

fn round3(v: f64) -> f64 {
    (v * 1e3).round() / 1e3
}

/// Run one case. `before_routing` receives the result as known when routing starts, so a case
/// killed on its time budget still reports the size of the problem. Returns the routed board
/// with the result.
pub fn run_case(
    board: &Board,
    mode: Mode,
    before_routing: impl FnMut(&CaseResult),
) -> (CaseResult, Option<Project>) {
    // Fixed object ids: the same code gives the same board, bit for bit, on every run.
    let ids: Vec<Id> = [
        "prj", "sht", "sym", "lbl", "nc", "fp", "zon", "rgn", "cut", "trk", "via",
    ]
    .iter()
    .flat_map(|prefix| (0..20_000).map(move |i| format!("{prefix}_{i:016x}")))
    .collect();
    eak_core::with_id_script(&ids, || case(board, mode, before_routing)).0
}

fn case(
    board: &Board,
    mode: Mode,
    mut before_routing: impl FnMut(&CaseResult),
) -> (CaseResult, Option<Project>) {
    let mut engine = match build(board.name, &board.script()) {
        Ok(e) => e,
        Err(why) => {
            let r = CaseResult::empty(board, mode, Status::BuildFailed, &why);
            return (r, None);
        }
    };
    let mut r = CaseResult::empty(board, mode, Status::Timeout, "time budget used up");
    if mode == Mode::Autoplace {
        let t = Instant::now();
        let placed = execute(&mut engine, with_defaults("AutoPlace"));
        r.place_s = round3(t.elapsed().as_secs_f64());
        if !placed.accepted {
            r.status = Status::BuildFailed;
            r.detail = format!("AutoPlace refused: {:?}", placed.error);
            return (r, None);
        }
        let lost = |w: &&String| w.starts_with("could not place ");
        r.unplaced = placed.warnings.iter().filter(lost).count();
    }

    let p = engine.project();
    let open = copper::analyse(p).ratsnest;
    let mut reference: BTreeMap<String, f64> = BTreeMap::new();
    for (net, a, b) in &open {
        *reference.entry(net.clone()).or_default() += a.dist(*b) / 1e6;
    }
    r.copper_layers = p.pcb.board.stackup.copper_layers();
    r.parts = p.pcb.footprints.len();
    r.nets = reference.len();
    r.connections = open.len();
    r.unrouted = open.len();
    r.reference_mm = round3(reference.values().sum());
    r.half_perimeter_mm = round3(half_perimeter(p, &reference));
    r.grid = grid_size(p);
    r.drc_errors_before_routing = errors_by_rule(&drc::run(p));
    r.drc_errors_before_routing.remove("DRC-004");
    before_routing(&r);

    let t = Instant::now();
    let response = execute(&mut engine, with_defaults("AutoRoute"));
    r.route_s = round3(t.elapsed().as_secs_f64());
    r.router = claim(&response.warnings);
    r.router.refused = response.error.map(|e| e.to_string());
    if board.set == Set::Tuning {
        let open = |w: &String| w.starts_with("unrouted ");
        r.failures = response.warnings.into_iter().filter(open).collect();
    } else if r.router.refused.is_some() {
        r.router.refused = Some("refused (reason withheld: held-out board)".into());
    }
    r.status = Status::Ok;
    r.detail.clear();
    measure(&engine, board.groups, &reference, &mut r);
    if let Some(d) = r
        .worst_detour
        .as_mut()
        .filter(|_| board.set == Set::HeldOut)
    {
        d.net = "withheld".into();
    }
    (r, Some(engine.project().clone()))
}

/// Score the copper on the board.
fn measure(
    engine: &Engine,
    groups: &[MatchGroup],
    reference: &BTreeMap<String, f64>,
    r: &mut CaseResult,
) {
    let p = engine.project();
    let conn = copper::analyse(p);
    let complete = |net: &str| conn.net_groups.get(net) == Some(&1);
    r.unrouted = conn.ratsnest.len();
    r.routed = r.connections.saturating_sub(r.unrouted);
    if r.connections > 0 {
        r.completion_pct = round3(100.0 * r.routed as f64 / r.connections as f64);
    }

    let mut length: BTreeMap<&str, f64> = BTreeMap::new();
    for t in p.pcb.tracks.values() {
        let mm = t.length() / 1e6;
        *length.entry(&t.net).or_default() += mm;
        *r.layer_mm.entry(t.layer.name()).or_default() += mm;
    }
    r.layer_mm.values_mut().for_each(|v| *v = round3(*v));
    r.track_mm = round3(length.values().sum());
    let of = |net: &str| length.get(net).copied().unwrap_or(0.0);
    let (mut done_track, mut done_reference) = (0.0, 0.0);
    for (net, shortest) in reference.iter().filter(|(net, _)| complete(net)) {
        done_track += of(net);
        done_reference += shortest;
        let ratio = round3(of(net) / shortest);
        let worse = r.worst_detour.as_ref().is_none_or(|w| ratio > w.ratio);
        if *shortest >= MIN_DETOUR_REFERENCE_MM && worse {
            r.worst_detour = Some(Detour {
                net: net.clone(),
                ratio,
            });
        }
    }
    r.length_ratio = (done_reference > 0.0).then(|| round3(done_track / done_reference));

    r.vias = p.pcb.vias.len();
    for v in p.pcb.vias.values() {
        let kind = match v.kind() {
            ViaKind::Through => "through",
            ViaKind::Blind => "blind",
            ViaKind::Buried => "buried",
        };
        *r.vias_by_kind.entry(kind.into()).or_default() += 1;
    }
    for rule in &p.constraints.diff_pairs {
        let done = complete(&rule.positive) && complete(&rule.negative);
        r.pairs.push(PairScore {
            positive: rule.positive.clone(),
            negative: rule.negative.clone(),
            fully_routed: done,
            coupled_fraction: round3(coupled_fraction(p, rule)),
            skew_mm: round3((of(&rule.positive) - of(&rule.negative)).abs()),
            max_skew_mm: rule.max_skew.map(|s| s as f64 / 1e6),
        });
    }
    for g in groups {
        let lengths = g.nets.iter().map(|n| of(n));
        let longest = lengths.clone().fold(0.0, f64::max);
        let shortest = lengths.fold(f64::INFINITY, f64::min);
        r.groups.push(GroupScore {
            name: g.name.into(),
            fully_routed: g.nets.iter().all(|n| complete(n)),
            spread_mm: round3(longest - shortest),
            max_spread_mm: g.max_spread_mm,
        });
    }
    r.fingerprint = fingerprint(p);

    let report = drc::run(p);
    r.drc_errors_by_rule = errors_by_rule(&report);
    r.drc_errors = report.errors;
    let open_nets = r.drc_errors_by_rule.get("DRC-004").copied().unwrap_or(0);
    r.drc_errors_excluding_unrouted = report.errors - open_nets;
    r.drc_unknown_rules = report
        .rule_results
        .iter()
        .filter(|x| x.state == CheckState::Unknown)
        .map(|x| x.rule_id.clone())
        .collect();
    recheck(p, &report, &conn, r);
}

/// Compare the router's claim, the connectivity analysis and the DRC with each other.
fn recheck(p: &Project, report: &Report, conn: &copper::Connectivity, r: &mut CaseResult) {
    let mut out = vec![];
    if let Some(failed) = r.router.failed.filter(|f| *f < r.unrouted) {
        out.push(format!(
            "CLAIM: the router reports {failed} open connection(s), the copper has {}",
            r.unrouted
        ));
    }
    for rule in ROUTER_RULES {
        let count = |m: &BTreeMap<String, usize>| m.get(rule).copied().unwrap_or(0);
        let before = count(&r.drc_errors_before_routing);
        let after = count(&r.drc_errors_by_rule);
        if after > before {
            let example = report
                .findings
                .iter()
                .find(|f| f.rule_id == rule && f.severity == Severity::Error)
                .map_or("", |f| f.message.as_str());
            out.push(format!(
                "{rule}: {before} error(s) before routing, {after} after, for example: {example}"
            ));
        }
    }
    let open = |n: &usize| *n > 1;
    let open_nets = conn.net_groups.values().filter(|n| open(n)).count();
    let flagged = r.drc_errors_by_rule.get("DRC-004").copied().unwrap_or(0);
    if open_nets != flagged {
        out.push(format!(
            "DRC-004: {flagged} net(s) flagged, connectivity finds {open_nets} open"
        ));
    }
    // The saved file must give the same verdict as the board in memory.
    let reread = serde_json::to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str::<Project>(&s).ok());
    match reread.map(|q| drc::run(&q)) {
        Some(again) if again.findings == report.findings => {}
        Some(again) => out.push(format!(
            "REPEAT: {} finding(s), {} after saving and reloading the board",
            report.findings.len(),
            again.findings.len()
        )),
        None => out.push("REPEAT: the board does not survive saving and reloading".into()),
    }
    r.inconsistencies = out;
}

fn errors_by_rule(report: &Report) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for f in &report.findings {
        if f.severity == Severity::Error {
            *out.entry(f.rule_id.clone()).or_default() += 1;
        }
    }
    out
}

/// Half-perimeter wire length of the open nets (mm).
fn half_perimeter(p: &Project, open: &BTreeMap<String, f64>) -> f64 {
    let mut pads: BTreeMap<String, Vec<Point>> = BTreeMap::new();
    for it in copper::items(p) {
        if it.kind == ItemKind::Pad && open.contains_key(&it.net) {
            let center = it.shape.bbox().center();
            pads.entry(it.net).or_default().push(center);
        }
    }
    pads.values()
        .filter_map(|pts| Rect::from_points(pts))
        .map(|b| (b.width() + b.height()) as f64 / 1e6)
        .sum()
}

fn grid_size(p: &Project) -> GridSize {
    let pitch = RouterOptions::default().pitch;
    let Some(bb) = Rect::from_points(&p.pcb.board.outline_path()) else {
        return GridSize::default();
    };
    let columns = (bb.width() / pitch) as u64 + 1;
    let rows = (bb.height() / pitch) as u64 + 1;
    let layers = p.pcb.board.stackup.copper_layers() as u64;
    GridSize {
        pitch_mm: pitch as f64 / 1e6,
        columns,
        rows,
        layers,
        cells: columns * rows * layers,
    }
}

/// Share of both members' track length that has the other member beside it on the same layer.
fn coupled_fraction(p: &Project, rule: &DiffPairRule) -> f64 {
    const STEP_NM: f64 = 100_000.0;
    let Some(gap) = rule.gap else {
        return 0.0;
    };
    let limit = gap as f64 * COUPLED_GAP_FACTOR;
    let of = |net: &str| -> Vec<&Track> {
        let all = p.pcb.tracks.values();
        all.filter(|t| t.net == net).collect()
    };
    let (a, b) = (of(&rule.positive), of(&rule.negative));
    let (mut total, mut coupled) = (0usize, 0usize);
    for (own, other) in [(&a, &b), (&b, &a)] {
        for t in own {
            let n = (t.length() / STEP_NM).ceil().max(1.0) as usize;
            for i in 0..n {
                let f = (i as f64 + 0.5) / n as f64;
                let at = Point::new(
                    t.a.x + ((t.b.x - t.a.x) as f64 * f) as i64,
                    t.a.y + ((t.b.y - t.a.y) as f64 * f) as i64,
                );
                total += 1;
                let beside = other.iter().filter(|o| o.layer == t.layer).any(|o| {
                    let edges = (t.width + o.width) as f64 / 2.0;
                    point_segment_distance(at, o.a, o.b) - edges <= limit
                });
                coupled += usize::from(beside);
            }
        }
    }
    if total == 0 {
        return 0.0;
    }
    coupled as f64 / total as f64
}

/// Read the counts out of `AutoRoute`'s response text (the command returns no structured result).
fn claim(warnings: &[String]) -> RouterClaim {
    let number = |s: &str| s.trim().parse::<usize>().ok();
    let mut out = RouterClaim::default();
    for w in warnings.iter().filter_map(|w| w.strip_prefix("router: ")) {
        if let Some((routed, rest)) = w.split_once(" connection(s) routed, ") {
            out.routed = number(routed);
            out.failed = rest.strip_suffix(" failed").and_then(number);
        }
        if let Some((_, rest)) = w.split_once(" pass(es), ") {
            out.rip_ups = rest.split(' ').next().and_then(number);
        }
    }
    out
}

/// FNV-1a over the sorted placement, track and via rows, object ids left out.
fn fingerprint(p: &Project) -> String {
    let layer = |l: CopperLayer| l.name();
    let fps = p.pcb.footprints.values().map(|f| {
        format!(
            "F {} {:?} {:?} {:?}",
            f.refdes, f.position, f.rotation, f.side
        )
    });
    let tracks = p.pcb.tracks.values().map(|t| {
        let (a, b) = if t.a <= t.b { (t.a, t.b) } else { (t.b, t.a) };
        format!("T {} {a:?} {b:?} {} {}", layer(t.layer), t.width, t.net)
    });
    let vias = p.pcb.vias.values().map(|v| {
        let span = format!("{} {}", layer(v.from), layer(v.to));
        format!(
            "V {:?} {} {} {span} {}",
            v.position, v.drill, v.diameter, v.net
        )
    });
    let mut rows: Vec<String> = fps.chain(tracks).chain(vias).collect();
    rows.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rows.join("\n").bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_router_claim_is_read_from_its_own_words() {
        let w = [
            "router: 81 connection(s) routed, 20 failed".to_string(),
            "router: 3 pass(es), 7 rip-up(s) of lower-priority routes".to_string(),
            "unrouted GND (1.00,2.00)".to_string(),
        ];
        let c = claim(&w);
        assert_eq!((c.routed, c.failed), (Some(81), Some(20)));
        assert_eq!(c.rip_ups, Some(7));
    }

    #[test]
    fn the_measured_commands_need_no_option() {
        with_defaults("AutoPlace");
        with_defaults("AutoRoute");
    }

    #[test]
    fn coupling_counts_only_length_beside_the_other_member() {
        let mut p = Project::new("pair");
        let mut add = |id: &str, net: &str, x0: f64, x1: f64, y: f64| {
            let t = Track {
                id: id.into(),
                layer: CopperLayer::Top,
                width: 200_000,
                a: Point::mm(x0, y),
                b: Point::mm(x1, y),
                net: net.into(),
                arc_deg: None,
            };
            p.pcb.tracks.insert(id.into(), t);
        };
        // 10 mm side by side at a 0.2 mm gap, then P alone for another 10 mm.
        add("t1", "P", 0.0, 20.0, 0.0);
        add("t2", "N", 0.0, 10.0, 0.4);
        let rule = DiffPairRule {
            positive: "P".into(),
            negative: "N".into(),
            width: Some(200_000),
            gap: Some(200_000),
            target_zdiff_ohm: None,
            zdiff_tolerance_pct: None,
            max_skew: None,
        };
        let f = coupled_fraction(&p, &rule);
        assert!((f - 2.0 / 3.0).abs() < 0.02, "{f}");
    }
}
