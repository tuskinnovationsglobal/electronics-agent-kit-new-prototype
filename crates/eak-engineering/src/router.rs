//! Native multilayer grid router (EAK-owned; no Freerouting dependency).
//!
//! Order of work in one run (ADR-0080):
//!
//! 1. every differential pair declared with a known gap is routed coupled (`diffpair`: one
//!    centreline, members offset at the gap, spread vias);
//! 2. every other net is routed by negotiated congestion (`negotiate`): nets may cross at a price
//!    that rises from pass to pass, so routes give way to each other instead of the first one
//!    winning; what still conflicts is ripped up and routed around, and each net is finally
//!    routed again alone to take out detours;
//! 3. a connection that is still open may push pre-existing tracks of lower-priority nets aside
//!    (`shove`);
//! 4. the board with the new copper is analysed (`copper::analyse`), and that analysis, not the
//!    search, decides which connections are reported as open. A pour the new routes cut apart is
//!    joined again where possible.
//!
//! Obstacles come from the one board geometry (`board::BoardGeometry`, ADR-0052): pads, tracks and
//! vias on every layer, the flattened outline and the cut-outs (board edge clearance), keep-out
//! regions (tracks per layer, vias), and drilled holes (hole-to-hole spacing for new vias).
//!
//! Layers and vias:
//!
//! * routing runs on every *signal* layer of the stack-up (or the layers the caller allows), with
//!   preferred directions as a small extra cost; plane layers are never routed on, but pads of a
//!   plane's net are joined to its pour with a via;
//! * a layer change is a through via of the net's class size, drill and annular ring raised to
//!   the board minimums (`routing_intel::net_spec`), or a blind or buried via of a span
//!   `Constraints::via_spans` allows; a via must clear every layer it spans.
//!
//! Track width comes from the net class and declared current (IPC-2221, external on the outer
//! layers, internal on inner layers), or from the class's target impedance. Where that width does
//! not fit out of a pad the track leaves it narrower (`NetSpec::neck_width`), for the shortest way to
//! where the full width fits, and never below its current-sized width. A pair found by name only is routed as two
//! nets, and the report says spacing and length are not controlled.
//!
//! Every segment and via is checked with exact geometry before it is returned (`violation`),
//! by the DRC's own rules: `clearance::required` (DRC-002, with the declared insulation spacing),
//! the clearance matrix, board edge (DRC-005), copper-to-hole (DRC-018), hole-to-hole (DRC-019),
//! keep-outs (DRC-021) and constraint-region track widths (DRC-022). The router is still a
//! heuristic: whether the resulting board is electrically or manufacturing correct is decided
//! afterwards by `eak-validation` (DRC, connectivity), never here.

use crate::board::{BoardGeometry, Hole};
use crate::clearance;
use crate::copper::{distance, hole_obstacles, CopperItem, Core, ItemKind, Shape};
use crate::netlen;
use crate::pair_rules;
use crate::protected::{self, Guard};
use crate::route_rules::FanOut;
use crate::routing_intel::{
    self as intel, undeclared_pairs, CongestionMap, Hotspot, NetSpec, PassRecord, Stagnation,
};
use crate::via_in_pad::{smd_pads, PadUse, SmdPad};
use eak_core::geom::{point_in_polygon, point_segment_distance, segment_segment_distance};
use eak_core::{
    Constraints, CopperLayer, LayerKind, Nm, ObjectClass, Point, Project, Rect, RegionObject,
    Track, Via,
};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::sync::OnceLock;
use std::time::Instant;

mod diffpair;
mod negotiate;
mod scope;
mod single;

pub(crate) use scope::holds as ring_holds;
pub use scope::{hooks, with_hooks, Checkpoint, Clock, Hooks, RouteRegion};
pub use single::{route_pair, tune, PairAsk, PairPath, TuneAsk, TunedNet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutedTrack {
    pub layer: CopperLayer,
    pub a: Point,
    pub b: Point,
    pub width: Nm,
    pub net: String,
}

/// A via the router or the stitcher places: a through via (top to bottom), or a blind or buried
/// via of an allowed `Constraints::via_spans` span where a through via does not fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutedVia {
    pub position: Point,
    pub drill: Nm,
    pub diameter: Nm,
    pub net: String,
    #[serde(default = "top_layer")]
    pub from: CopperLayer,
    #[serde(default = "bottom_layer")]
    pub to: CopperLayer,
}

fn top_layer() -> CopperLayer {
    CopperLayer::Top
}
fn bottom_layer() -> CopperLayer {
    CopperLayer::Bottom
}

/// An allowed blind/buried via span on the grid: stack-up planes `lo..=hi` (not the full stack)
/// and its size, raised to the board minimum drill and annular ring.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SpanRule {
    lo: usize,
    hi: usize,
    drill: Nm,
    diameter: Nm,
}

/// What one routing pass achieved.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PassSummary {
    pub pass: usize,
    pub routed: usize,
    pub unrouted: usize,
    /// Routes ripped up (and re-routed or restored) during the pass.
    pub ripups: usize,
    pub vias: usize,
    pub wire_length_mm: f64,
    /// Nets whose routes still ran into another net's after the pass.
    #[serde(default)]
    pub conflicts: usize,
}

/// Why a connection stayed open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailReason {
    /// Fixed copper, drills, keep-outs or the board edge close every path.
    NoPath,
    /// Other routes of this run, or tracks and vias that were there before, close the path
    /// (`RouteFailure::blocked_by`).
    BlockedByRoutes,
    /// No track of the net's width can leave the pad.
    PadNotEscapable,
    /// The pad is on no layer the run may route on.
    LayerNotAllowed,
    /// The search limit was reached first.
    BudgetExhausted,
    /// The net's pour joined the pads until other routes cut it apart.
    PourSplit,
    /// The declared current needs more copper than a track from the pad can carry
    /// (`RouteFailure::pour`).
    PourNeeded,
}

impl FailReason {
    /// The name it has in JSON.
    pub fn name(self) -> &'static str {
        match self {
            FailReason::NoPath => "no_path",
            FailReason::BlockedByRoutes => "blocked_by_routes",
            FailReason::PadNotEscapable => "pad_not_escapable",
            FailReason::LayerNotAllowed => "layer_not_allowed",
            FailReason::BudgetExhausted => "budget_exhausted",
            FailReason::PourSplit => "pour_split",
            FailReason::PourNeeded => "pour_needed",
        }
    }
}

/// Copper area that carries a net no track can: the arguments of `AddZone`, and the vias.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PourRequest {
    pub net: String,
    pub layer: CopperLayer,
    /// Rectangle around the net's pads, inside the board: a start, to be shaped around other nets.
    pub outline: Vec<Point>,
    pub amps: f64,
    /// Width of copper the current needs on that layer.
    pub width: Nm,
    /// Parallel vias where the current changes layer.
    pub vias: u32,
}

/// One open connection after routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteFailure {
    pub from: Point,
    pub to: Point,
    pub reason: FailReason,
    /// Nets whose new routes are in the way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    /// Where the path is first blocked, when known.
    #[serde(default)]
    pub at: Option<Point>,
    #[serde(default)]
    pub layer: Option<CopperLayer>,
    /// The copper area to add, for `FailReason::PourNeeded`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pour: Option<PourRequest>,
    pub detail: String,
}

/// What the run did for one net.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetOutcome {
    pub net: String,
    /// Every connection that was open is now joined by copper.
    pub routed: bool,
    /// Connections that were open before the run.
    pub connections: usize,
    /// Track length and vias placed for the net.
    pub length_mm: f64,
    pub vias: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<RouteFailure>,
}

/// Preferred track direction of a layer: leaving it costs a little more, it is never forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Horizontal,
    Vertical,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerDirection {
    pub layer: CopperLayer,
    pub direction: Direction,
}

/// The routing result as `AutoRoute` returns it (ADR-0080): totals and one outcome per net.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteReport {
    pub routed_connections: usize,
    pub failed_connections: usize,
    pub outcomes: Vec<NetOutcome>,
    pub length_mm: f64,
    pub vias: usize,
    pub passes: usize,
    pub ripups: usize,
    pub stagnated: bool,
    pub effort_exhausted: bool,
    pub grid_pitch: Nm,
    pub routing_layers: Vec<CopperLayer>,
    /// Every declared pair, also one this run had nothing to route for.
    #[serde(default)]
    pub pairs: Vec<PairOutcome>,
    /// Nets with pads on both sides of `RouterOptions::region`: only what lies inside was routed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crossing_region: Vec<String>,
    /// Nets taken over from a run that was stopped before it could write them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resumed: Vec<String>,
    /// Nothing was written: this is what the run would do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    #[serde(default)]
    pub timing: RouteTiming,
}

/// Where the time of a run went, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteTiming {
    /// `max_seconds`, or what the board got without it.
    pub limit_ms: u64,
    /// From the start to the end of the last search.
    pub search_ms: u64,
    /// Kept back for the analysis of the finished board, from the time one took at the start.
    pub reserved_ms: u64,
    /// What that analysis took.
    pub closing_ms: u64,
}

/// Why each open connection is open, one net at a time on the board as it is: `diagnose`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteDiagnosis {
    pub open_connections: usize,
    /// Connections that find a way when their net is routed alone.
    pub routable_connections: usize,
    /// How many of the others are open for each reason.
    pub blocked_by_reason: BTreeMap<String, usize>,
    /// Per net: `routed` = every connection finds a way alone, with the length and vias it takes.
    pub nets: Vec<NetOutcome>,
    /// Nets there was no time for: UNKNOWN, not blocked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_evaluated: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crossing_region: Vec<String>,
    pub grid_pitch: Nm,
    pub routing_layers: Vec<CopperLayer>,
}

/// What became of one declared pair, over all its copper on the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairOutcome {
    pub positive: String,
    pub negative: String,
    pub fully_routed: bool,
    /// Share of both members' length that has the other one beside it, 0 to 1.
    pub coupled_fraction: f64,
    pub skew_mm: f64,
    pub max_skew_mm: Option<f64>,
    /// Layers with tracks of the pair.
    pub layers: Vec<CopperLayer>,
    /// The estimate farthest from the declared target.
    pub worst_zdiff_ohm: Option<f64>,
    /// Limits the pair misses, as DRC-024, DRC-026 (errors) and DRC-037 (a warning) judge them.
    pub unmet: Vec<PairUnmet>,
    /// Limits that could not be judged, wholly or for some tracks: UNKNOWN, never met.
    #[serde(default)]
    pub not_evaluated: Vec<PairUnmet>,
    /// Why (part of) it was routed as two single nets.
    pub not_coupled: Option<PairFail>,
}

/// Least share of a declared pair's length that runs coupled, in percent (DRC-037).
pub const MIN_COUPLED_PCT: f64 = 90.0;

/// A limit of a declared pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairUnmet {
    /// The members differ in length by more than `max_skew`.
    Skew,
    /// A coupled track is outside the impedance tolerance.
    Impedance,
    /// Less than [`MIN_COUPLED_PCT`] of the length runs coupled.
    Coupling,
}

/// Why a declared pair with a known gap was not routed coupled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairFail {
    /// No layer the run may route on gives the declared impedance at the pair's width and gap.
    NoLayerInBand,
    /// No corridor wide enough for both members over a useful length.
    NoCorridor,
    /// The members cannot both get from their pads to a common coupled part.
    NoEscape,
    /// Coupled it left more connections open than routed as two nets.
    CostsConnections,
    /// The time for pairs was used up first.
    TimeLimit,
}

/// Routed state of one differential pair: a declared one (`Constraints::diff_pairs`, routed
/// coupled by `diffpair`) or one detected by name (`routing_intel`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairReport {
    pub positive: String,
    pub negative: String,
    pub length_positive_mm: f64,
    pub length_negative_mm: f64,
    pub skew_mm: f64,
    pub vias_positive: usize,
    pub vias_negative: usize,
    pub fully_routed: bool,
    pub note: String,
    /// Declared in the project (only declared pairs are routed coupled).
    #[serde(default)]
    pub declared: bool,
    /// Every connection of both members was routed coupled at `gap_mm`.
    #[serde(default)]
    pub coupled: bool,
    /// Share of both members' length that runs beside the partner at the pair gap.
    #[serde(default)]
    pub coupled_fraction: f64,
    /// Why (part of) the pair was routed as two single nets.
    #[serde(default)]
    pub not_coupled: Option<PairFail>,
    #[serde(default)]
    pub width_mm: Option<f64>,
    #[serde(default)]
    pub gap_mm: Option<f64>,
    #[serde(default)]
    pub max_skew_mm: Option<f64>,
    /// `None` when no skew limit is declared or the pair is not fully routed (UNKNOWN).
    #[serde(default)]
    pub skew_within_tolerance: Option<bool>,
    /// Differential impedance estimate per layer the pair uses (IPC-2141A, or UNKNOWN).
    #[serde(default)]
    pub impedance: Vec<LayerImpedance>,
    /// `None` when the target or tolerance is undeclared or an estimate is UNKNOWN.
    #[serde(default)]
    pub impedance_within_tolerance: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerImpedance {
    pub layer: String,
    pub zdiff: crate::impedance::Estimate,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RouteResult {
    pub tracks: Vec<RoutedTrack>,
    pub vias: Vec<RoutedVia>,
    pub routed_connections: usize,
    pub failed_connections: Vec<(String, Point, Point, String)>,
    pub grid_pitch: Nm,
    #[serde(default)]
    pub passes: Vec<PassSummary>,
    /// True when passes stopped because more passes would not have changed anything.
    #[serde(default)]
    pub stagnated: bool,
    /// Routes ripped up over all passes (of the winning and discarded passes).
    #[serde(default)]
    pub ripups: usize,
    /// Most utilised coarse cells of the final result (router-grid blockage, heuristic).
    #[serde(default)]
    pub congestion: Vec<Hotspot>,
    #[serde(default)]
    pub pairs: Vec<PairReport>,
    /// The declared pairs, measured on the board with the result on it.
    #[serde(default)]
    pub pair_outcomes: Vec<PairOutcome>,
    /// Declarations of routed pairs, completed with the width, gap and limits the run worked out
    /// for their target impedance (`pair_rules`): the tracks above are laid to them.
    #[serde(default)]
    pub sized_pairs: Vec<eak_core::DiffPairRule>,
    /// Width / via / layer decisions that differ from the plain net class.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Copper layers routed on (the signal layers of the stack-up), top to bottom.
    #[serde(default)]
    pub routing_layers: Vec<CopperLayer>,
    /// Pre-existing tracks pushed aside (push-and-shove): delete these ids; their new
    /// polylines are among `tracks`.
    #[serde(default)]
    pub replaced_tracks: Vec<String>,
    /// One entry per attempted net, by name: joined or not, and why not.
    #[serde(default)]
    pub outcomes: Vec<NetOutcome>,
    /// The search effort limit ended the negotiation early.
    #[serde(default)]
    pub effort_exhausted: bool,
    /// The time limit ended the search with connections open.
    #[serde(default)]
    pub time_limited: bool,
    /// See `RouteReport`.
    #[serde(default)]
    pub crossing_region: Vec<String>,
    #[serde(default)]
    pub resumed: Vec<String>,
    #[serde(default)]
    pub timing: RouteTiming,
    /// Nets `diagnose` had no time for.
    #[serde(default)]
    pub not_evaluated: Vec<String>,
    /// What `tune` did to each net.
    #[serde(default)]
    pub tuned: Vec<TunedNet>,
}

impl RouteResult {
    pub fn report(&self) -> RouteReport {
        let length: f64 = self.tracks.iter().map(|t| t.a.dist(t.b)).sum();
        RouteReport {
            routed_connections: self.routed_connections,
            failed_connections: self.failed_connections.len(),
            outcomes: self.outcomes.clone(),
            length_mm: (length / 1e3).round() / 1e3,
            vias: self.vias.len(),
            passes: self.passes.len(),
            ripups: self.ripups,
            stagnated: self.stagnated,
            effort_exhausted: self.effort_exhausted,
            grid_pitch: self.grid_pitch,
            routing_layers: self.routing_layers.clone(),
            pairs: self.pair_outcomes.clone(),
            crossing_region: self.crossing_region.clone(),
            resumed: self.resumed.clone(),
            dry_run: false,
            timing: self.timing,
        }
    }
}

const FREE: u32 = 0;
const MULTI: u32 = u32::MAX;

#[derive(Clone)]
struct Grid {
    origin: Point,
    pitch: Nm,
    cols: usize,
    rows: usize,
    /// One plane per stack-up layer, top to bottom.
    owner: Vec<Vec<u32>>,
    /// Cells where no via may be drilled (all-layer keep-outs, hole-to-hole spacing).
    no_via: Vec<bool>,
    /// Per plane: cells a via may not touch there (keep-outs limited to some layers), so a
    /// blind/buried via that does not reach those layers may still sit there.
    no_via_on: Vec<Vec<bool>>,
    /// Allowed blind/buried spans, shortest first (empty = through vias only).
    spans: Vec<SpanRule>,
    /// Cell radius around a via center checked by `via_ok_on`.
    via_cell_radius: i64,
}

impl Grid {
    fn idx(&self, c: usize, r: usize) -> usize {
        r * self.cols + c
    }
    fn center(&self, c: usize, r: usize) -> Point {
        Point::new(
            self.origin.x + c as Nm * self.pitch,
            self.origin.y + r as Nm * self.pitch,
        )
    }
    fn cell_of(&self, p: Point) -> (usize, usize) {
        let c = ((p.x - self.origin.x) as f64 / self.pitch as f64)
            .round()
            .clamp(0.0, (self.cols - 1) as f64) as usize;
        let r = ((p.y - self.origin.y) as f64 / self.pitch as f64)
            .round()
            .clamp(0.0, (self.rows - 1) as f64) as usize;
        (c, r)
    }
    /// Cells whose centre lies in `shape` grown by at least `0.5 * sqrt(2) * pitch` so thin
    /// diagonal tracks/keep-outs cannot slip between cell centres.
    fn cells(&self, shape: &Shape, inflate: f64) -> Vec<usize> {
        let half_diag = self.pitch as f64 * std::f64::consts::FRAC_1_SQRT_2;
        let s = Shape {
            core: shape.core.clone(),
            radius: shape.radius + inflate.max(half_diag),
        };
        let bb = s.bbox();
        let c0 = ((bb.min.x - self.origin.x) / self.pitch - 1).max(0) as usize;
        let r0 = ((bb.min.y - self.origin.y) / self.pitch - 1).max(0) as usize;
        let c1 = (((bb.max.x - self.origin.x) / self.pitch + 2).max(0) as usize).min(self.cols);
        let r1 = (((bb.max.y - self.origin.y) / self.pitch + 2).max(0) as usize).min(self.rows);
        let mut out = vec![];
        for r in r0..r1 {
            for c in c0..c1 {
                if s.contains(self.center(c, r)) {
                    out.push(self.idx(c, r));
                }
            }
        }
        out
    }
    fn mark(&mut self, layer: usize, shape: &Shape, inflate: f64, net: u32) {
        for i in self.cells(shape, inflate) {
            let o = &mut self.owner[layer][i];
            *o = if *o == FREE || *o == net { net } else { MULTI };
        }
    }
    fn forbid_via(&mut self, shape: &Shape, inflate: f64) {
        for i in self.cells(shape, inflate) {
            self.no_via[i] = true;
        }
    }
    fn passable(&self, layer: usize, i: usize, net: u32) -> bool {
        let o = self.owner[layer][i];
        o == FREE || o == net
    }
    /// A through via of `net` may sit at cell (c, r): drilling allowed and every layer free
    /// here and around (a via is larger than a track).
    fn via_ok(&self, c: usize, r: usize, net: u32) -> bool {
        self.via_ok_on(c, r, net, 0, self.owner.len() - 1)
    }
    /// As `via_ok`, for a via that only spans planes `lo..=hi`.
    fn via_ok_on(&self, c: usize, r: usize, net: u32, lo: usize, hi: usize) -> bool {
        let i = self.idx(c, r);
        let rad = self.via_cell_radius.max(1);
        !self.no_via[i]
            && (lo..=hi).all(|l| !self.no_via_on[l][i])
            && (-rad..=rad).all(|dr| {
                (-rad..=rad).all(|dc| {
                    let (x, y) = (c as i64 + dc, r as i64 + dr);
                    x >= 0 && y >= 0 && x < self.cols as i64 && y < self.rows as i64 && {
                        let j = self.idx(x as usize, y as usize);
                        (lo..=hi).all(|l| self.passable(l, j, net))
                    }
                })
            })
    }
    /// The shortest allowed blind/buried span joining planes `a` and `b` that fits at (c, r).
    fn span_fits(&self, c: usize, r: usize, net: u32, a: usize, b: usize) -> Option<SpanRule> {
        let (lo, hi) = (a.min(b), a.max(b));
        self.spans
            .iter()
            .find(|s| s.lo <= lo && hi <= s.hi && self.via_ok_on(c, r, net, s.lo, s.hi))
            .copied()
    }
}

#[derive(Debug, Clone)]
pub struct RouterOptions {
    /// Pitch of the coarse grid of the pair router, push-and-shove and the congestion report.
    pub pitch: Nm,
    /// Pitch of the routing grid (`None`: 0.05 to 0.25 mm, chosen by board size and layers).
    pub grid: Option<Nm>,
    /// Only route these nets (None = all nets with unrouted connections).
    pub nets: Option<Vec<String>>,
    /// Only route on these layers (None = every signal layer). Plane layers are never routed on.
    pub layers: Option<Vec<CopperLayer>>,
    /// Preferred directions; layers not named alternate horizontal and vertical from the top.
    pub directions: Vec<LayerDirection>,
    /// Price of a via, in tenths of a 0.25 mm step (40 = as much as 1 mm of track).
    pub via_cost: u64,
    /// Step limit of one search on the coarse grid.
    pub max_expansions: usize,
    /// Upper bound on routing passes.
    pub max_passes: usize,
    /// Consecutive unchanged passes that count as stagnation (at least 2).
    pub patience: usize,
    /// Work limit in millions of grid steps. Counted, not timed, so results do not depend on
    /// the speed of the machine.
    pub effort: u64,
    /// Vias may stand on SMD pads, at a price: only for boards whose vias are filled and capped, and
    /// always when the project declares that (`ManufacturingConfig::vias_filled_capped`).
    pub vias_in_pads: bool,
    /// Seconds after which the run returns with what is routed, the analysis of the result
    /// included. Boards that need less route the same on every machine. Unset: 120, or 0.4 for each
    /// pad with a net if that is more.
    pub max_seconds: Option<u64>,
    /// Polygon new copper stays inside. Only connections between pads whose centres are inside are
    /// routed; of a net that crosses the boundary that is the part inside.
    pub region: Option<Vec<Point>>,
    /// Never move copper that is already there. Otherwise tracks of less important nets may be
    /// pushed aside for a connection that finds no other way.
    pub keep_existing: bool,
    /// When the caller began: its own work before the run counts too. Unset: when `route` is called.
    #[doc(hidden)]
    pub begun: Option<Instant>,
    /// When `max_seconds` are over; set by `route`.
    #[doc(hidden)]
    pub clock: Clock,
    /// Set by `route` from `with_hooks`.
    #[doc(hidden)]
    pub hooks: Hooks,
    /// Set by `diagnose`.
    #[doc(hidden)]
    pub diagnose: bool,
    /// Set by `route_pair`.
    #[doc(hidden)]
    pub pair: Option<PairPath>,
    /// Set by `tune`.
    #[doc(hidden)]
    pub tune: Option<TuneAsk>,
}

impl RouterOptions {
    fn late(&self) -> bool {
        self.clock.late()
    }

    fn inside(&self, at: Point) -> bool {
        let region = self.region.as_ref();
        region.is_none_or(|r| point_in_polygon(at, r))
    }
}

static PROGRESS: OnceLock<fn(&str)> = OnceLock::new();

/// Have `tell` called with a line of text after each pass of every later run in this process.
pub fn on_progress(tell: fn(&str)) {
    let _ = PROGRESS.set(tell);
}

fn progress(line: impl FnOnce() -> String) {
    if let Some(tell) = PROGRESS.get() {
        tell(&line());
    }
}

impl Default for RouterOptions {
    fn default() -> Self {
        RouterOptions {
            pitch: 250_000,
            grid: None,
            nets: None,
            layers: None,
            directions: vec![],
            via_cost: 40,
            max_expansions: 2_000_000,
            max_passes: 30,
            patience: 4,
            effort: 400,
            vias_in_pads: false,
            max_seconds: None,
            region: None,
            keep_existing: true,
            begun: None,
            clock: Clock::default(),
            hooks: Hooks::default(),
            diagnose: false,
            pair: None,
            tune: None,
        }
    }
}

/// One unrouted pad-to-pad connection.
#[derive(Clone)]
struct Conn {
    net: String,
    a: Point,
    b: Point,
}

/// Copper this run has placed: a member of a pair connection, one leg of a net or a moved track.
#[derive(Clone)]
struct Placed {
    /// The pair connection it belongs to, `usize::MAX` for anything else.
    conn: usize,
    net: String,
    id: u32,
    /// Track width per stack-up layer.
    widths: Vec<Nm>,
    via_drill: Nm,
    via_diameter: Nm,
    segs: Vec<(usize, Point, Point)>,
    /// Narrower tracks that leave a pad the full width does not fit out of.
    necks: Vec<(usize, Point, Point, Nm)>,
    vias: Vec<Point>,
    /// Blind/buried vias (where a through via did not fit) and their span.
    blind: Vec<(Point, SpanRule)>,
    shapes: Vec<(usize, Shape)>,
    /// Placed by the coupled pair router.
    pair: bool,
    /// The pre-existing track this copper replaces (moved aside by a shove).
    moved: Option<String>,
}

impl Placed {
    /// Every track with its width.
    fn tracks(&self) -> impl Iterator<Item = (usize, Point, Point, Nm)> + '_ {
        let full = self.segs.iter();
        let full = full.map(move |&(l, a, b)| (l, a, b, self.widths[l]));
        full.chain(self.necks.iter().copied())
    }

    /// Track length in nm.
    fn length(&self) -> f64 {
        self.tracks().map(|(_, a, b, _)| a.dist(b)).sum()
    }
}

/// A region polygon some objects may not touch.
struct KeepOut {
    label: String,
    shape: Shape,
    /// Per stack-up layer: does the region apply there.
    layers: Vec<bool>,
}

/// Everything a connection attempt needs that does not change during a run.
struct Env<'a> {
    p: &'a Project,
    opts: &'a RouterOptions,
    geo: &'a BoardGeometry,
    /// Stack-up layers, top to bottom; grid plane `l` is `layers[l]`.
    layers: &'a [CopperLayer],
    /// Grid planes that carry routing (signal layers).
    routable: &'a [usize],
    /// Clearance-matrix class of each `geo.copper` item.
    classes: &'a [ObjectClass],
    /// Bounding box of each `geo.copper` item.
    boxes: &'a [Rect],
    /// Spacing between any two nets.
    rules: &'a negotiate::Rules,
    /// No spacing rule asks for more than this.
    max_clear: f64,
    net_ids: &'a BTreeMap<String, u32>,
    specs: &'a BTreeMap<String, NetSpec>,
    /// Declared pairs by positive net: routable coupled, or why not.
    coupled: &'a BTreeMap<String, Result<diffpair::Coupled, String>>,
    /// Routing priority of every net (`priority::net_priority`); a shove moves only
    /// pre-existing tracks of lower-priority nets.
    priority: &'a BTreeMap<String, u32>,
    base: &'a Grid,
    /// Cells outside the board or inside the edge keep-out (not "congestion").
    outside: &'a [bool],
    /// Board edge as segments: the outline and every cut-out.
    edges: &'a [(Point, Point)],
    /// `RouterOptions::region`.
    region: Option<&'a [Point]>,
    track_keepouts: &'a [KeepOut],
    via_keepouts: &'a [KeepOut],
    /// Areas tracks of other nets keep out of (DRC-041).
    guards: &'a [Guard],
    /// SMD pads vias keep off, with their plane: with `RouterOptions::vias_in_pads` only the ones
    /// narrower than a via.
    no_via_pads: &'a [(usize, Shape)],
    /// Centres of the balls of ball grids.
    balls: &'a [Point],
    /// Grid inflation per plane: largest clearance + half the widest track on that layer + margin.
    inflate: Vec<f64>,
    /// Minimum drill-edge to drill-edge spacing (DRC-019).
    hole_min: f64,
    /// Grid inflation of a drill so another via drill keeps `hole_min`.
    via_hole_inflate: f64,
}

impl Env<'_> {
    /// Track width of `net` on every plane.
    fn widths(&self, net: &str) -> Vec<Nm> {
        let spec = &self.specs[net];
        self.layers.iter().map(|l| spec.width_on(*l)).collect()
    }
}

/// Per-cell extra step costs for one attempt.
struct Costs<'a> {
    congestion: &'a [Vec<u8>],
}

impl Costs<'_> {
    fn extra(&self, layer: usize, i: usize) -> u64 {
        u64::from(self.congestion[layer][i])
    }
}

fn ring_segments(ring: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
}

/// Times a pour that the finished routes cut apart is joined again.
const POUR_REPAIRS: usize = 2;

/// Route the open connections of `p`: declared pairs coupled (`diffpair`), every other net by
/// negotiated congestion (`negotiate`), then push-and-shove against pre-existing tracks for what
/// is left. The board with the result on it is then analysed, so `failed_connections` and
/// `outcomes` say what the copper connects, not what the router believes.
///
/// No via goes on an SMD pad. Only when connections stay open that way, the board is routed again
/// with such vias allowed, first for the nets left open and then for all, and a run that leaves
/// fewer connections open is kept.
///
/// The figures a declared pair leaves out are worked out first (`pair_rules`); `sized_pairs` has
/// the declarations to store with the tracks.
pub fn route(p: &Project, opts: &RouterOptions) -> RouteResult {
    let declared = &p.constraints.diff_pairs;
    let sized: Vec<pair_rules::Completed> = declared
        .iter()
        .map(|d| pair_rules::complete(p, d))
        .collect();
    let mut board = crate::isolation::effective_project(p).into_owned();
    board.constraints.diff_pairs = sized.iter().map(|s| s.rule.clone()).collect();
    let mut opts = opts.clone();
    opts.hooks = hooks();
    let mut res = route_board(&board, &opts);
    for (d, s) in declared.iter().zip(sized) {
        let how = s.notes.join("; ");
        let mut reports = res.pairs.iter_mut();
        let report = reports.find(|r| r.positive == d.positive && r.negative == d.negative);
        if let Some(r) = report.filter(|_| !how.is_empty()) {
            r.note = format!("{how}; {}", r.note);
        }
        let mine = |net: &String| res.outcomes.iter().any(|o| &o.net == net);
        if !(mine(&d.positive) && mine(&d.negative)) {
            continue;
        }
        let name = format!("{} / {}", d.positive, d.negative);
        if let Some(why) = &s.unreachable {
            let try_this = pair_rules::suggestion(p, d)
                .map_or(String::new(), |x| format!("; {x} would meet it"));
            res.notes.insert(
                0,
                format!("{name}: the target impedance cannot be met: {why}{try_this} [DRC-026]"),
            );
        } else if !how.is_empty() {
            res.notes.push(format!("{name}: {how}"));
        }
        if s.derived && s.rule != *d {
            res.sized_pairs.push(s.rule);
        }
    }
    res
}

/// Why connections are open, without routing: every net is tried alone on the board as it is, so
/// nets that only get in each other's way count as routable. Declared pairs are tried as two nets.
pub fn diagnose(p: &Project, opts: &RouterOptions) -> RouteDiagnosis {
    let board = crate::isolation::effective_project(p).into_owned();
    let opts = RouterOptions {
        diagnose: true,
        vias_in_pads: opts.vias_in_pads || p.manufacturing.vias_filled_capped,
        clock: Clock::new(
            Instant::now(),
            opts.max_seconds.unwrap_or(DIAGNOSE_SECONDS),
            Default::default(),
            hooks().stop,
        ),
        ..opts.clone()
    };
    let run = route_once(&board, &opts, false, &BTreeSet::new());
    let nets = run.result.outcomes;
    let mut blocked_by_reason: BTreeMap<String, usize> = BTreeMap::new();
    for f in nets.iter().flat_map(|o| &o.failures) {
        let name = f.reason.name().to_string();
        *blocked_by_reason.entry(name).or_default() += 1;
    }
    let tried: usize = nets.iter().map(|o| o.connections).sum();
    let blocked: usize = blocked_by_reason.values().sum();
    RouteDiagnosis {
        open_connections: run.nets.values().sum(),
        routable_connections: tried.saturating_sub(blocked),
        blocked_by_reason,
        nets,
        not_evaluated: run.result.not_evaluated,
        crossing_region: run.result.crossing_region,
        grid_pitch: run.result.grid_pitch,
        routing_layers: run.result.routing_layers,
    }
}

/// Seconds `diagnose` takes at most, if the caller says nothing.
const DIAGNOSE_SECONDS: u64 = 30;

/// Runs with the nets that stayed open routed first, when the first run leaves some open.
const RETRIES: usize = 2;

/// Analyses of the whole board that follow the search, here and in the command that asked: what is
/// open, and the proof of connectivity; the declared pairs; what the routes did to the pours.
fn closing_analyses(p: &Project) -> u32 {
    2 + u32::from(!p.constraints.diff_pairs.is_empty()) + u32::from(!p.pcb.zones.is_empty())
}

fn route_board(p: &Project, opts: &RouterOptions) -> RouteResult {
    let mut opts = opts.clone();
    opts.vias_in_pads |= p.manufacturing.vias_filled_capped;
    let start = Instant::now();
    let geo = BoardGeometry::build(p);
    geo.connectivity();
    // Half as much again: the finished board has more copper than this one.
    let reserve = start.elapsed() * closing_analyses(p) * 3 / 2;
    let seconds = opts.max_seconds.unwrap_or_else(|| {
        let joined = |c: &&CopperItem| c.kind == ItemKind::Pad && !c.net.is_empty();
        (geo.copper.iter().filter(joined).count() as u64 * 2 / 5).max(120)
    });
    let stop = opts.hooks.stop.clone();
    opts.clock = Clock::new(opts.begun.unwrap_or(start), seconds, reserve, stop);
    let mut first: BTreeSet<String> = BTreeSet::new();
    let begun = Instant::now();
    let (mut run, mut open) = settle(p, &opts, &first);
    let took = begun.elapsed();
    let mut searched = run.result.timing.search_ms;
    // Another order is worth less than a second search of the same size.
    opts.effort = (opts.effort / 4).max(1);
    if run.nets.is_empty() {
        run.result.pair_outcomes = pair_outcomes(p, &run.result);
        return run.result;
    }
    let pads = smd_pads(p, &geo.copper);
    let mut last = open.clone();
    for _ in 0..RETRIES {
        let known = first.len();
        first.extend(last.iter().map(|(net, _)| net.clone()));
        // A run that would be cut short is no better, and makes the result depend on the machine.
        let end = Instant::now().checked_add(took);
        let short = opts.clock.soft.zip(end).is_some_and(|(d, end)| end > d);
        let spent = run.result.effort_exhausted || short;
        if open.is_empty() || spent || first.len() == known || first.len() == run.nets.len() {
            break;
        }
        progress(|| {
            let (left, took) = (open.len(), took.as_secs_f64());
            format!(
                "AutoRoute: {left} connection(s) open after {took:.1} s, their nets go first now"
            )
        });
        let (next, left) = settle(p, &opts, &first);
        searched = next.result.timing.search_ms;
        if left.len() < open.len() {
            (run, open) = (next, left.clone());
        }
        last = left;
    }
    run.result.time_limited = !open.is_empty() && opts.late();
    if opts.vias_in_pads {
        note_vias_on_pads(p, &pads, &mut run.result);
    } else if !open.is_empty() && guarded(p, &pads).contains(&true) {
        run.result.notes.push(
            "vias were kept off SMD pads. If the fabricator fills and caps them, declare it with SetManufacturing (vias_filled_capped): AutoRoute may then close more connections"
                .into(),
        );
    }

    let mut res = run.result;
    let total: usize = run.nets.values().sum();
    res.routed_connections = total.saturating_sub(open.len());
    res.outcomes = run
        .nets
        .iter()
        .map(|(net, &connections)| {
            let failures: Vec<RouteFailure> = open
                .iter()
                .filter(|(n, _)| n == net)
                .map(|(_, f)| f.clone())
                .collect();
            let length: f64 = res
                .tracks
                .iter()
                .filter(|t| &t.net == net)
                .map(|t| t.a.dist(t.b))
                .sum();
            NetOutcome {
                net: net.clone(),
                routed: failures.is_empty(),
                connections,
                length_mm: (length / 1e3).round() / 1e3,
                vias: res.vias.iter().filter(|v| &v.net == net).count(),
                failures,
            }
        })
        .collect();
    res.failed_connections = open
        .into_iter()
        .map(|(net, f)| (net, f.from, f.to, f.detail))
        .collect();
    res.pair_outcomes = pair_outcomes(&with_routes(p, &res), &res);
    // First, and the ones that miss a limit before the others: `AutoRoute` passes on ten notes.
    let touched = |net: &String| run.nets.contains_key(net);
    let mut told: Vec<&PairOutcome> = res.pair_outcomes.iter().collect();
    told.retain(|o| touched(&o.positive) || touched(&o.negative));
    told.sort_by_key(|o| o.unmet.is_empty());
    let mut notes: Vec<String> = undeclared_pairs(p)
        .into_iter()
        .filter(|(a, b, _)| touched(a) || touched(b))
        .map(|(a, b, ohm)| {
            format!(
                "{a} / {b} look like a fast differential pair and are not declared: routed as two single nets. Declare them with SetDiffPair and target_zdiff_ohm (usually {ohm}), clear both and route again [DRC-037]"
            )
        })
        .collect();
    let after = with_routes(p, &res);
    let cuts = protected::cuts(&after, &crate::copper::items(&after));
    notes.extend(cuts.iter().map(|c| {
        format!(
            "NOT DONE: the {} pour on {} is cut into {} pieces by tracks or vias of {} [DRC-041]",
            c.net,
            c.layer.name(),
            c.pieces,
            c.by.join(", ")
        )
    }));
    notes.extend(told.into_iter().map(pair_note));
    notes.append(&mut res.notes);
    res.notes = notes;
    res.timing = RouteTiming {
        limit_ms: seconds.saturating_mul(1000),
        search_ms: searched,
        reserved_ms: reserve.as_millis() as u64,
        closing_ms: opts.clock.spent_ms().saturating_sub(searched),
    };
    res
}

/// Measure the declared pairs on `after`, the way DRC-024, 026 and 037 do.
fn pair_outcomes(after: &Project, res: &RouteResult) -> Vec<PairOutcome> {
    let rules = &after.constraints.diff_pairs;
    if rules.is_empty() {
        return vec![];
    }
    let open = per_net(&crate::copper::analyse(after).ratsnest);
    let copper = crate::copper::items(after);
    let fan_out = FanOut::new(&copper);
    rules
        .iter()
        .map(|d| {
            let mut reports = res.pairs.iter();
            let r = reports.find(|r| r.positive == d.positive && r.negative == d.negative);
            let of = |net: &str| -> Vec<&Track> {
                let all = after.pcb.tracks.values();
                all.filter(|t| t.net == net).collect()
            };
            let (pos, neg) = (of(&d.positive), of(&d.negative));
            let length = |ts: &[&Track]| ts.iter().map(|t| t.length()).sum::<f64>();
            let measured = netlen::pair_skew(after, &copper, &d.positive, &d.negative);
            let skew = measured.unwrap_or((length(&pos) - length(&neg)).abs());
            let gap = d.gap;
            let run = gap.map_or((0.0, 0.0), |g| fan_out.coupled_beyond(&pos, &neg, g));
            let share = run.0;
            let layers: BTreeSet<CopperLayer> = pos.iter().chain(&neg).map(|t| t.layer).collect();
            let stack = &after.pcb.board.stackup;
            let mut worst: Option<f64> = None;
            let controlled: Vec<&Track> =
                pos.iter().copied().filter(|t| !fan_out.holds(t)).collect();
            let tracks = crate::impedance::coupled_tracks(stack, d.gap, &controlled, &neg);
            let mut judged = !tracks.is_empty() && d.zdiff_tolerance_pct.is_some();
            for (_, _, est) in tracks {
                let (Ok(ohm), Some(target)) = (est, d.target_zdiff_ohm) else {
                    judged = false;
                    continue;
                };
                if worst.is_none_or(|w| (ohm - target).abs() > (w - target).abs()) {
                    worst = Some(ohm);
                }
            }
            let both = !pos.is_empty() && !neg.is_empty();
            let (mut unmet, mut not_evaluated) = (vec![], vec![]);
            match d.max_skew {
                Some(_) if !both || measured.is_none() => not_evaluated.push(PairUnmet::Skew),
                Some(m) if skew > m as f64 => unmet.push(PairUnmet::Skew),
                _ => {}
            }
            if d.target_zdiff_ohm.is_some() && !judged {
                not_evaluated.push(PairUnmet::Impedance);
            }
            if let (Some(w), Some(t), Some(tol)) =
                (worst, d.target_zdiff_ohm, d.zdiff_tolerance_pct)
            {
                if (w - t).abs() > t * tol / 100.0 {
                    unmet.push(PairUnmet::Impedance);
                }
            }
            if !both || gap.is_none() {
                not_evaluated.push(PairUnmet::Coupling);
            } else if pair_rules::apart(d, run).is_some() {
                unmet.push(PairUnmet::Coupling);
            }
            PairOutcome {
                positive: d.positive.clone(),
                negative: d.negative.clone(),
                fully_routed: both
                    && !open.contains_key(&d.positive)
                    && !open.contains_key(&d.negative),
                coupled_fraction: (share * 1e3).round() / 1e3,
                skew_mm: (skew / 1e3).round() / 1e3,
                max_skew_mm: d.max_skew.map(|m| m as f64 / 1e6),
                layers: layers.into_iter().collect(),
                worst_zdiff_ohm: worst.map(|w| (w * 10.0).round() / 10.0),
                unmet,
                not_evaluated,
                not_coupled: r.and_then(|r| r.not_coupled),
            }
        })
        .collect()
}

fn pair_note(o: &PairOutcome) -> String {
    let mut s = format!(
        "pair {} / {}: {:.0} % of its length coupled, skew {:.3} mm",
        o.positive,
        o.negative,
        o.coupled_fraction * 100.0,
        o.skew_mm
    );
    for u in &o.unmet {
        s.push_str(match u {
            PairUnmet::Skew => "; FAILED TO MEET its skew limit [DRC-024]",
            PairUnmet::Impedance => "; FAILED TO MEET its impedance tolerance [DRC-026]",
            PairUnmet::Coupling => "; FAILED TO RUN COUPLED over enough of its length [DRC-037]",
        });
    }
    for u in &o.not_evaluated {
        s.push_str(match u {
            PairUnmet::Skew => "; skew UNKNOWN",
            PairUnmet::Impedance => "; impedance UNKNOWN",
            PairUnmet::Coupling => "; coupling UNKNOWN",
        });
    }
    if !o.fully_routed {
        s.push_str("; NOT fully routed");
    }
    s
}

/// `p` without the outer pours of nets that have a plane: every surface-mount pad of such a net then
/// gets a via to the plane. A pour on its own side joins the pad too, but the way to the plane may
/// be far, and the pour is cut up by whatever is routed there.
fn on_planes(p: &Project) -> Project {
    let mut out = p.clone();
    let stack = &p.pcb.board.stackup;
    let plane = |l: CopperLayer| stack.kind_of(l) == Some(LayerKind::Plane);
    let zones = p.pcb.zones.values().filter(|z| plane(z.layer));
    let nets: BTreeSet<&String> = zones.map(|z| &z.net).collect();
    out.pcb
        .zones
        .retain(|_, z| plane(z.layer) || !nets.contains(&z.net));
    out
}

/// One run with its split pours repaired, and the connections it leaves open. The nets `first` are
/// routed before the others.
fn settle(
    p: &Project,
    opts: &RouterOptions,
    first: &BTreeSet<String>,
) -> (Run, Vec<(String, RouteFailure)>) {
    let mut run = route_once(&on_planes(p), opts, true, first);
    if run.nets.is_empty() {
        return (run, vec![]);
    }
    run.result.timing.search_ms = opts.clock.spent_ms();
    let mut after = with_routes(p, &run.result);
    let mut open = open_connections(&after, opts, &mut run);
    // A thin track is no repair for a pour that carries a load: that connection stays failed.
    let guards = protected::guards(p, &crate::copper::items(p));
    let load = |net: &String| guards.iter().any(|g| g.pour && g.nets.contains(net));
    for _ in 0..POUR_REPAIRS {
        let split: BTreeSet<String> = open
            .iter()
            .filter(|(net, f)| f.reason == FailReason::PourSplit && !load(net))
            .map(|(net, _)| net.clone())
            .collect();
        if split.is_empty() || opts.late() {
            break;
        }
        let again = RouterOptions {
            nets: Some(split.into_iter().collect()),
            ..opts.clone()
        };
        let more = route_once(&after, &again, false, first).result;
        if more.tracks.is_empty() && more.vias.is_empty() {
            break;
        }
        run.result.tracks.extend(more.tracks);
        run.result.vias.extend(more.vias);
        run.result.timing.search_ms = opts.clock.spent_ms();
        after = with_routes(p, &run.result);
        open = open_connections(&after, opts, &mut run);
    }
    (run, open)
}

/// Which of `pads` vias keep off as long as no connection stays open for it: ordinary pads, and the
/// balls of a grid that has room for a via between four of them (dog-bone fan-out). A finer grid has
/// no other way out than a via in the ball, and thermal pads need their vias.
fn guarded(p: &Project, pads: &[SmdPad]) -> Vec<bool> {
    let center = |x: &SmdPad| x.shape().bbox().center();
    let dog_bone = |x: &SmdPad| -> bool {
        let same = |o: &&SmdPad| {
            o.usage == PadUse::Ball && o.footprint() == x.footprint() && o.item.sub != x.item.sub
        };
        let others = pads.iter().filter(same).map(|o| center(o).dist(center(x)));
        let pitch = others.fold(f64::INFINITY, f64::min);
        let spec = intel::net_spec(p, &x.item.net);
        let ball = x.shape().bbox().width() as f64 / 2.0;
        let need = ball + spec.via_diameter as f64 / 2.0 + spec.clearance as f64;
        pitch.is_finite() && pitch * std::f64::consts::FRAC_1_SQRT_2 >= need
    };
    pads.iter()
        .map(|x| match x.usage {
            PadUse::Ordinary => true,
            PadUse::Ball => dog_bone(x),
            PadUse::Thermal => false,
        })
        .collect()
}

/// Say in the notes which nets got a via on an SMD pad.
fn note_vias_on_pads(p: &Project, pads: &[SmdPad], result: &mut RouteResult) {
    let guard = guarded(p, pads);
    let stack = &p.pcb.board.stackup;
    let on_pad = |v: &&RoutedVia| {
        let mut own = pads.iter().zip(&guard).filter(|x| *x.1).map(|x| x.0);
        own.any(|x| x.under(stack, (v.position, v.diameter), (v.from, v.to)))
    };
    let nets: BTreeSet<String> = result
        .vias
        .iter()
        .filter(on_pad)
        .map(|v| v.net.clone())
        .collect();
    for net in nets {
        result.notes.push(format!(
            "{net}: a via is on an SMD pad: order filled and capped vias [DRC-036]"
        ));
    }
}

/// `p` with a route result on it, for analysis only.
fn with_routes(p: &Project, res: &RouteResult) -> Project {
    let mut out = p.clone();
    for id in &res.replaced_tracks {
        out.pcb.tracks.remove(id);
    }
    for (k, t) in res.tracks.iter().enumerate() {
        let id = format!("routed_{k}");
        let track = Track {
            id: id.clone(),
            layer: t.layer,
            width: t.width,
            a: t.a,
            b: t.b,
            net: t.net.clone(),
            arc_deg: None,
        };
        out.pcb.tracks.insert(id, track);
    }
    for (k, v) in res.vias.iter().enumerate() {
        let id = format!("routed_{k}");
        let via = Via {
            id: id.clone(),
            position: v.position,
            drill: v.drill,
            diameter: v.diameter,
            net: v.net.clone(),
            from: v.from,
            to: v.to,
        };
        out.pcb.vias.insert(id, via);
    }
    out
}

/// The connections of the run's nets that the copper of `after` leaves open, each with the
/// router's reason for the open connection nearest to it. A net that was whole before the run and
/// is not any more, because new routes cut its pour, becomes one of the run's nets.
fn open_connections(
    after: &Project,
    opts: &RouterOptions,
    run: &mut Run,
) -> Vec<(String, RouteFailure)> {
    let (mut ratsnest, within) = airwires(&BoardGeometry::build(after), opts);
    let mut opened: BTreeSet<String> = BTreeSet::new();
    for (net, n) in per_net(&ratsnest) {
        // Whole before the run, or in fewer pieces: the run opened it.
        if run.before.get(&net).is_none_or(|was| n > *was) && !run.nets.contains_key(&net) {
            opened.insert(net.clone());
            run.nets.insert(net, n);
        }
    }
    if let Some(within) = within {
        ratsnest.retain(|(net, _, _)| opened.contains(net));
        ratsnest.extend(within.into_iter().filter(|x| !opened.contains(&x.0)));
    }
    let run = &*run;
    let apart = |f: &RouteFailure, a: Point, b: Point| {
        (f.from.dist(a) + f.to.dist(b)).min(f.from.dist(b) + f.to.dist(a))
    };
    ratsnest
        .into_iter()
        .filter(|(net, _, _)| run.nets.contains_key(net))
        .map(|(net, a, b)| {
            let known = run
                .open
                .iter()
                .filter(|o| o.net == net)
                .min_by(|x, y| apart(&x.failure, a, b).total_cmp(&apart(&y.failure, a, b)));
            let failure = match known {
                Some(o) => RouteFailure {
                    from: a,
                    to: b,
                    ..o.failure.clone()
                },
                None => RouteFailure {
                    from: a,
                    to: b,
                    reason: FailReason::PourSplit,
                    blocked_by: vec![],
                    at: Some(a),
                    layer: None,
                    pour: None,
                    detail: format!(
                        "POUR_SPLIT: the pour of {net} no longer joins these pads once the other routes are in place"
                    ),
                },
            };
            (net, failure)
        })
        .collect()
}

/// Open connections: from pad to pad, net and ends.
type Airwires = Vec<(String, Point, Point)>;

/// Every open connection of the board, and with a region those between pads inside it.
fn airwires(geo: &BoardGeometry, opts: &RouterOptions) -> (Airwires, Option<Airwires>) {
    let all = geo.connectivity().ratsnest;
    let within = opts.region.as_ref().map(|_| {
        let inside = |at: Point| opts.inside(at);
        crate::copper::analyse_among(&geo.copper, &geo.fills, &inside).ratsnest
    });
    (all, within)
}

/// The copper area net `net` needs, if its declared current asks for more than its class width.
fn pour_request(env: &Env, net: &str, l: usize) -> Option<PourRequest> {
    let spec = env.specs.get(net)?;
    let class = env.p.constraints.class_for(net);
    let width = env.widths(net)[l];
    let amps = spec.current_a.filter(|_| width > class.track_width)?;
    let own = env.geo.copper.iter().filter(|it| it.net == net);
    let corners: Vec<Point> = own
        .map(|it| it.shape.bbox())
        .flat_map(|b| [b.min, b.max])
        .collect();
    let board = Rect::from_points(&env.geo.outline)?;
    let board = board.inflate(-env.p.constraints.board_edge_clearance);
    let area = Rect::from_points(&corners)?.inflate(1_000_000);
    let (x0, y0) = (area.min.x.max(board.min.x), area.min.y.max(board.min.y));
    let (x1, y1) = (area.max.x.min(board.max.x), area.max.y.min(board.max.y));
    Some(PourRequest {
        net: net.to_string(),
        layer: env.layers[l],
        outline: vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ],
        amps,
        width,
        vias: spec.vias_needed,
    })
}

/// One routing run before its result is analysed.
struct Run {
    result: RouteResult,
    /// Nets attempted, with their open connections before the run.
    nets: BTreeMap<String, usize>,
    /// Nets with open connections before the run, also those it was not asked to route.
    before: BTreeMap<String, usize>,
    open: Vec<negotiate::Open>,
}

/// One run over the open connections of `p`. `may_shove`: pre-existing tracks may be moved aside;
/// `first`: nets routed before the others, which then go around them.
fn route_once(p: &Project, opts: &RouterOptions, may_shove: bool, first: &BTreeSet<String>) -> Run {
    let mut result = RouteResult {
        grid_pitch: opts.pitch,
        ..Default::default()
    };
    let mut geo = BoardGeometry::build(p);
    let (all, within) = airwires(&geo, opts);
    let before = per_net(&all);
    let airwires = within.unwrap_or(all);
    // From here on the copper is what routes keep clear of: bare holes block every layer
    // (ADR-0079). They join nothing, so connectivity is taken first.
    geo.copper.extend(hole_obstacles(p));
    let outline = &geo.outline;
    let Some(bb) = Rect::from_points(outline).filter(|_| outline.len() >= 3) else {
        result.failed_connections.push((
            String::new(),
            Point::default(),
            Point::default(),
            "board outline missing".into(),
        ));
        return Run {
            result,
            nets: BTreeMap::new(),
            before,
            open: vec![],
        };
    };
    let c = &p.constraints;
    let stack = &p.pcb.board.stackup;
    let layers = stack.layer_ids();
    let nl = layers.len();
    let routable: Vec<usize> = (0..nl)
        .filter(|&l| stack.kind_of(layers[l]) != Some(LayerKind::Plane))
        .filter(|&l| {
            let allowed = opts.layers.as_ref();
            allowed.is_none_or(|a| a.contains(&layers[l]))
        })
        .collect();
    result.routing_layers = routable.iter().map(|&l| layers[l]).collect();
    let pitch = opts.pitch;
    let cols = (bb.width() / pitch) as usize + 1;
    let rows = (bb.height() / pitch) as usize + 1;
    let n = cols * rows;
    let spans = span_rules(c, &layers);
    let via_reach_nm =
        c.default_class.via_diameter / 2 + c.default_class.clearance.max(c.min_clearance);
    let via_cell_radius = ((via_reach_nm as f64) / (pitch as f64)).ceil().max(1.0) as i64;
    let mut base = Grid {
        origin: bb.min,
        pitch,
        cols,
        rows,
        owner: vec![vec![FREE; n]; nl],
        no_via: vec![false; n],
        no_via_on: vec![vec![false; n]; nl],
        spans: spans.clone(),
        via_cell_radius,
    };

    // Net ids.
    let copper = &geo.copper;
    let mut net_ids: BTreeMap<String, u32> = BTreeMap::new();
    for it in copper {
        if !it.net.is_empty() {
            let next = net_ids.len() as u32 + 1;
            net_ids.entry(it.net.clone()).or_insert(next);
        }
    }
    let terminals = crate::priority::terminal_counts(p);
    let fast = crate::priority::high_speed_nets(p);
    let priority: BTreeMap<String, u32> = net_ids
        .keys()
        .map(|net| {
            let n = terminals.get(net).copied().unwrap_or(2);
            let amps = p.constraints.net_currents_a.get(net).copied();
            (
                net.clone(),
                crate::priority::net_priority(net, n, amps, fast.contains(net)),
            )
        })
        .collect();
    // Per-net width / via from class and declared current.
    let specs: BTreeMap<String, NetSpec> = net_ids
        .keys()
        .map(|net| (net.clone(), intel::net_spec(p, net)))
        .collect();
    // Widest track on each plane (inner layers carry the IPC internal width).
    let width_on: Vec<f64> = layers
        .iter()
        .map(|l| {
            specs
                .values()
                .map(|s| s.width_on(*l))
                .chain(std::iter::once(c.default_class.track_width))
                .max()
                .unwrap_or(250_000) as f64
        })
        .collect();
    let max_via_d = specs
        .values()
        .map(|s| s.via_diameter)
        .chain(std::iter::once(c.default_class.via_diameter))
        .chain(spans.iter().map(|s| s.diameter))
        .max()
        .unwrap_or(600_000) as f64;
    let max_via_drill = specs
        .values()
        .map(|s| s.via_drill)
        .chain(std::iter::once(c.default_class.via_drill))
        .chain(spans.iter().map(|s| s.drill))
        .max()
        .unwrap_or(300_000) as f64;
    // Class, board-minimum and matrix rules: a floor under every net's spacing.
    let floor = specs
        .values()
        .map(|s| s.clearance)
        .chain([c.default_class.clearance, c.min_clearance])
        .chain(c.clearance_matrix.iter().map(|m| m.clearance))
        .max()
        .unwrap_or(200_000) as f64;
    // The largest spacing any two nets need (DRC-002 with voltages and insulation, matrix).
    let rules = negotiate::Rules::new(p, net_ids.keys());
    let max_clear = rules.largest().max(floor);
    let margin = pitch as f64 * 0.5;
    // This coarse grid serves the pair router, push-and-shove and the congestion report: one
    // inflation for the most demanding net. `negotiate` builds its own exact grids.
    let inflate: Vec<f64> = width_on
        .iter()
        .map(|w| max_clear + w / 2.0 + margin)
        .collect();
    // Board edge keep-out: outline and cut-outs.
    let mut edges: Vec<(Point, Point)> = ring_segments(outline).collect();
    for cut in &geo.cutouts {
        edges.extend(ring_segments(cut));
    }
    let edge_min = c.board_edge_clearance.max(
        c.matrix_cell(ObjectClass::Track, ObjectClass::Outline)
            .unwrap_or(0),
    ) as f64;
    // Outer width: an inner track nearer the edge than this is caught by the exact check.
    let edge = edge_min + width_on[0] / 2.0;
    let mut outside = vec![false; n];
    for r in 0..rows {
        for cc in 0..cols {
            let pt = base.center(cc, r);
            let near = edges
                .iter()
                .any(|&(a, b)| point_segment_distance(pt, a, b) < edge);
            let out = !point_in_polygon(pt, outline)
                || geo.cutouts.iter().any(|cut| point_in_polygon(pt, cut));
            let apart = !opts.inside(pt);
            if out || near || apart {
                let i = base.idx(cc, r);
                for plane in base.owner.iter_mut() {
                    plane[i] = MULTI;
                }
                outside[i] = true;
            }
        }
    }
    // Keep-out regions (DRC-021): tracks per layer, vias wherever the barrel would touch them.
    let mut track_keepouts = vec![];
    let mut via_keepouts = vec![];
    for reg in p.pcb.regions.values().filter(|r| r.outline.len() >= 3) {
        let ko = || KeepOut {
            label: reg.label(),
            shape: Shape {
                core: Core::Polygon(reg.outline.clone()),
                radius: 0.0,
            },
            layers: layers.iter().map(|&l| reg.applies_to(l)).collect(),
        };
        if reg.forbids(RegionObject::Tracks) {
            let k = ko();
            for (l, on) in k.layers.iter().enumerate() {
                if *on {
                    base.mark(l, &k.shape, width_on[l] / 2.0 + margin, MULTI);
                }
            }
            track_keepouts.push(k);
        }
        if reg.forbids(RegionObject::Vias) {
            let k = ko();
            let grow = max_via_d / 2.0 + margin;
            if k.layers.iter().all(|on| *on) {
                base.forbid_via(&k.shape, grow);
            } else {
                for (l, _) in k.layers.iter().enumerate().filter(|(_, on)| **on) {
                    for i in base.cells(&k.shape, grow) {
                        base.no_via_on[l][i] = true;
                    }
                }
            }
            via_keepouts.push(k);
        }
    }
    let guards = protected::guards(p, &geo.copper);
    // Vias keep off SMD pads (DRC-036).
    let pads = smd_pads(p, &geo.copper);
    let no_via_pads: Vec<(usize, Shape)> = pads
        .iter()
        .zip(guarded(p, &pads))
        .filter(|(pad, keep)| match opts.vias_in_pads {
            true => pad.too_small_for(intel::net_spec(p, &pad.item.net).via_diameter),
            false => *keep,
        })
        .filter_map(|(pad, _)| Some((stack.index_of(pad.item.layer)?, pad.shape().clone())))
        .collect();
    let ball = |x: &&SmdPad| x.usage == PadUse::Ball;
    let balls: Vec<Point> = pads
        .iter()
        .filter(ball)
        .map(|x| x.shape().bbox().center())
        .collect();
    for (_, s) in &no_via_pads {
        base.forbid_via(s, max_via_d / 2.0);
    }
    // Hole-to-hole spacing (DRC-019) around every drilled hole.
    let hole_min = c
        .matrix_cell(ObjectClass::Hole, ObjectClass::Hole)
        .map_or(clearance::HOLE_TO_HOLE_MIN, |m| {
            m.max(clearance::HOLE_TO_HOLE_MIN)
        }) as f64;
    let via_hole_inflate = hole_min + max_via_drill / 2.0 + margin;
    for h in &geo.holes {
        base.forbid_via(&h.shape(), via_hole_inflate);
    }
    // Existing copper on every layer. Unassigned-net pads block everyone.
    for it in copper {
        let id = net_ids.get(&it.net).copied().unwrap_or(MULTI);
        if let Some(l) = stack.index_of(it.layer) {
            base.mark(l, &it.shape, inflate[l], id);
        }
    }
    let classes: Vec<ObjectClass> = copper.iter().map(|it| class_of(it, &geo.holes)).collect();
    let boxes: Vec<Rect> = copper.iter().map(|it| it.shape.bbox()).collect();

    // Unrouted connections per net, most constrained first, pair partners back to back.
    let mut todo: Vec<(String, Point, Point)> = airwires;
    if let Some(only) = &opts.nets {
        todo.retain(|(n, _, _)| only.contains(n));
    }
    if opts.region.is_some() {
        // More open connections than the ones inside, or a pad outside that is joined already.
        let inside = per_net(&todo);
        let beyond = |net: &String| before.get(net) > inside.get(net);
        let mut pads = copper.iter().filter(|it| it.kind == ItemKind::Pad);
        let mut crossing: BTreeSet<String> = BTreeSet::new();
        let wanted = |net: &String| opts.nets.as_ref().is_none_or(|only| only.contains(net));
        pads.by_ref()
            .filter(|it| beyond(&it.net) && wanted(&it.net))
            .filter(|it| opts.inside(it.shape.bbox().center()))
            .for_each(|it| {
                crossing.insert(it.net.clone());
            });
        result.crossing_region = crossing.into_iter().collect();
    }
    crate::priority::order_connections(p, &mut todo);
    let todo_nets: BTreeSet<String> = todo.iter().map(|(n, _, _)| n.clone()).collect();
    // Declared pairs come first; name detection only pairs nets no declared pair names.
    let declared: Vec<&eak_core::DiffPairRule> = p
        .constraints
        .diff_pairs
        .iter()
        .filter(|d| todo_nets.contains(&d.positive) && todo_nets.contains(&d.negative))
        .collect();
    let undeclared: BTreeSet<String> = todo_nets
        .iter()
        .filter(|n| !p.constraints.diff_pairs.iter().any(|d| d.has(n)))
        .cloned()
        .collect();
    let mut pairs: Vec<(String, String)> = declared
        .iter()
        .map(|d| (d.positive.clone(), d.negative.clone()))
        .collect();
    pairs.extend(intel::diff_pairs(&undeclared));
    let coupled: BTreeMap<String, Result<diffpair::Coupled, String>> = declared
        .iter()
        .map(|d| (d.positive.clone(), diffpair::resolve(p, d)))
        .collect();
    let (conns, partners) = group_pairs(
        todo.into_iter()
            .map(|(net, a, b)| Conn { net, a, b })
            .collect(),
        &pairs,
    );
    if conns.is_empty() && opts.tune.is_none() {
        return Run {
            result,
            nets: BTreeMap::new(),
            before,
            open: vec![],
        };
    }
    // Only declared pairs with a known gap are routed coupled, and not their short hops, such as
    // between the two D+ pads of a USB-C receptacle.
    let coupled_ok = |ci: usize| {
        let ok = coupled.get(&conns[ci].net);
        ok.is_some_and(|r| r.is_ok())
    };
    let hops: Vec<bool> = (0..conns.len())
        .map(|ci| is_hop(&geo, &conns, ci))
        .collect();
    let mates: Vec<Option<usize>> = partners
        .iter()
        .enumerate()
        .map(|(ci, mate)| {
            let mate = mate.filter(|&cj| coupled_ok(ci) || coupled_ok(cj));
            mate.filter(|&cj| !hops[ci] && !hops[cj])
        })
        .collect();

    let env = Env {
        p,
        opts,
        geo: &geo,
        layers: &layers,
        routable: &routable,
        classes: &classes,
        boxes: &boxes,
        rules: &rules,
        max_clear,
        net_ids: &net_ids,
        specs: &specs,
        coupled: &coupled,
        priority: &priority,
        base: &base,
        outside: &outside,
        edges: &edges,
        region: opts.region.as_deref(),
        track_keepouts: &track_keepouts,
        via_keepouts: &via_keepouts,
        guards: &guards,
        no_via_pads: &no_via_pads,
        balls: &balls,
        inflate,
        hole_min,
        via_hole_inflate,
    };

    if let Some(ask) = &opts.tune {
        let (changed, tuned) = single::lengthen_nets(&env, ask);
        (result.tracks, _) = copper_of(changed.iter(), &layers);
        result.replaced_tracks = moved_ids(changed.iter()).into_iter().collect();
        result.tuned = tuned;
        return Run {
            result,
            nets: BTreeMap::new(),
            before,
            open: vec![],
        };
    }

    if opts.diagnose {
        let mut nets: BTreeMap<String, usize> = BTreeMap::new();
        for c in &conns {
            *nets.entry(c.net.clone()).or_insert(0) += 1;
        }
        let names: Vec<String> = nets.keys().cloned().collect();
        let found = negotiate::diagnose(&env, &names);
        result.outcomes = found.outcomes;
        result.not_evaluated = found.not_evaluated;
        result.grid_pitch = found.pitch;
        return Run {
            result,
            nets,
            before,
            open: vec![],
        };
    }

    // Nets a killed run had finished, then declared pairs, coupled, around the fixed copper.
    let mut placed: Vec<Placed> = seeded(&env, &todo_nets);
    let resumed: BTreeSet<String> = placed.iter().map(|pl| pl.net.clone()).collect();
    result.resumed = resumed.iter().cloned().collect();
    let pairs_until = opts.clock.pairs_until();
    let mut pair_notes: BTreeMap<usize, String> = BTreeMap::new();
    let mut pair_fails: BTreeMap<usize, PairFail> = BTreeMap::new();
    // Connections of pairs that needed the escape router: given up if they cost connections.
    let mut escaped: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cong = congestion_map(&env, &base).step_penalties();
    for (ci, mate) in mates.iter().enumerate() {
        let Some(cj) = mate.filter(|&cj| cj > ci) else {
            continue;
        };
        // The positive member is the one whose net keys the declared pair.
        let (ip, inn) = if coupled.contains_key(&conns[ci].net) {
            (ci, cj)
        } else {
            (cj, ci)
        };
        let Some(Ok(rule)) = coupled.get(&conns[ip].net) else {
            continue;
        };
        if resumed.contains(&conns[ip].net) || resumed.contains(&conns[inn].net) {
            continue;
        }
        if opts.late() || pairs_until.is_some_and(|t| Instant::now() >= t) {
            pair_fails.insert(ip, PairFail::TimeLimit);
            let why = "one connection routed as two single nets: TIME_LIMIT: the time for pairs was used up; route the pair alone, or give more max_seconds";
            pair_notes.insert(ip, why.into());
            continue;
        }
        let costs = Costs { congestion: &cong };
        let several = |net: &String| conns.iter().filter(|c| &c.net == net).count() > 1;
        let several = several(&conns[ip].net) || several(&conns[inn].net);
        match best_trunk(&env, rule, (&conns, &hops), [ip, inn], &placed, &costs) {
            Ok(pr) => {
                pair_notes.insert(ip, pr.note);
                if pr.escaped || several {
                    escaped.insert(ip, inn);
                }
                placed.extend(pr.placed);
                let grid = grid_with(&env, placed.iter());
                cong = congestion_map(&env, &grid).step_penalties();
            }
            Err((reason, why)) => {
                pair_fails.insert(ip, reason);
                pair_notes.insert(
                    ip,
                    format!("one connection routed as two single nets: {why}"),
                );
            }
        }
    }

    // Everything else, negotiated.
    let unplaced = |placed: &[Placed]| -> Vec<String> {
        let left = conns.iter().enumerate();
        let left = left.filter(|(ci, _)| !placed.iter().any(|pl| pl.conn == *ci));
        let nets: BTreeSet<&String> = left.map(|(_, c)| &c.net).collect();
        nets.into_iter().cloned().collect()
    };
    let mut nets = unplaced(&placed);
    let mut open: Vec<negotiate::Open> = vec![];
    // The positive net of a pair that got a serpentine, and the note about it.
    let mut matched: Vec<(String, String)> = vec![];
    // First what is left of the nets of coupled pairs, and their lengths, while there is room.
    let begun: BTreeSet<&str> = placed
        .iter()
        .map(|pl| pl.net.as_str())
        .filter(|net| !resumed.contains(*net))
        .collect();
    let rest: Vec<String> = nets
        .iter()
        .filter(|n| begun.contains(n.as_str()))
        .cloned()
        .collect();
    let mut finished: BTreeSet<String> = BTreeSet::new();
    if !rest.is_empty() {
        if let Some(out) = finish_pairs(&env, &rest, &placed) {
            placed.extend(out.placed);
            result.passes = out.passes;
            result.ripups = out.ripups;
            result.grid_pitch = out.pitch;
            finished = rest.into_iter().collect();
            nets.retain(|n| !finished.contains(n));
            for d in &declared {
                let whole = |n: &String| finished.contains(n) || !nets.contains(n);
                if whole(&d.positive) && whole(&d.negative) {
                    matched.extend(match_note(&env, d, &mut placed));
                }
            }
        }
    }
    let ahead: Vec<String> = nets
        .iter()
        .filter(|n| first.contains(*n))
        .cloned()
        .collect();
    if !ahead.is_empty() && ahead.len() < nets.len() {
        let out = negotiate::start(&env, &ahead, &placed).finish();
        // Nets that do not even fit alone take their turn with the others.
        let stuck: BTreeSet<&str> = out.open.iter().map(|o| o.net.as_str()).collect();
        nets.retain(|n| !first.contains(n) || stuck.contains(n.as_str()));
        let whole = |pl: &Placed| !stuck.contains(pl.net.as_str());
        placed.extend(out.placed.iter().filter(|pl| whole(pl)).cloned());
        result.ripups += out.ripups;
    }
    if !nets.is_empty() {
        let coupled_run = negotiate::start(&env, &nets, &placed);
        let left = coupled_run.open();
        let mut fuller = None;
        if left > 0 && !escaped.is_empty() && !env.opts.late() {
            // A coupled pair is never worth an open connection.
            let gone = |ci: usize| escaped.iter().any(|(p, n)| ci == *p || ci == *n);
            let extra = |x: &Placed| x.conn == usize::MAX && finished.contains(&x.net);
            let kept = placed.iter().filter(|x| !gone(x.conn) && !extra(x));
            let kept: Vec<Placed> = kept.cloned().collect();
            let alone = negotiate::start(&env, &unplaced(&kept), &kept);
            let alone_left = alone.open();
            if alone_left < left {
                for ci in escaped.keys() {
                    let why = format!(
                        "one connection routed as two single nets: COSTS_CONNECTIONS: with the pair coupled {left} connection(s) stay open, without {alone_left}"
                    );
                    pair_notes.insert(*ci, why);
                    pair_fails.insert(*ci, PairFail::CostsConnections);
                }
                fuller = Some((alone.finish(), kept));
            }
        }
        let dropped = fuller.is_some();
        let out = match fuller {
            Some((alone, kept)) => {
                drop(coupled_run);
                // Their serpentines went with them.
                let gone = |net: &String| escaped.keys().any(|&ip| &conns[ip].net == net);
                matched.retain(|(net, _)| !gone(net));
                placed = kept;
                alone
            }
            None => coupled_run.finish(),
        };
        placed.extend(out.placed);
        // Pairs given up for that try again in the room the finished board leaves: nothing else
        // moves, so this cannot open a connection.
        for (&ip, &inn) in escaped.iter().filter(|_| dropped) {
            let (a, b) = (&conns[ip].net, &conns[inn].net);
            let whole = |net: &String| {
                conns.iter().filter(|c| &c.net == net).count() == 1
                    && !out.open.iter().any(|o| &o.net == net)
            };
            let Some(Ok(rule)) = coupled.get(a).filter(|_| whole(a) && whole(b)) else {
                continue;
            };
            let member = |pl: &&Placed| &pl.net != a && &pl.net != b;
            let others: Vec<Placed> = placed.iter().filter(member).cloned().collect();
            let costs = Costs { congestion: &cong };
            let (pos, neg) = ((&conns[ip], ip), (&conns[inn], inn));
            if let Ok(pr) = diffpair::attempt(&env, rule, pos, neg, &others, &costs) {
                pair_notes.insert(ip, pr.note);
                pair_fails.remove(&ip);
                placed = others;
                placed.extend(pr.placed);
            }
        }
        result.passes.extend(out.passes);
        result.ripups += out.ripups;
        result.stagnated = out.stagnated;
        result.effort_exhausted = out.exhausted;
        result.grid_pitch = out.pitch;
        // Last resort: move lower-priority tracks that were there before the run aside.
        let grid = grid_with(&env, placed.iter());
        cong = congestion_map(&env, &grid).step_penalties();
        for o in out.open {
            let conn = Conn {
                net: o.net.clone(),
                a: o.failure.from,
                b: o.failure.to,
            };
            let costs = Costs { congestion: &cong };
            let pushed = (may_shove && !opts.keep_existing && !env.opts.late())
                .then(|| shove(&env, &conn, usize::MAX, &placed, &costs))
                .flatten()
                .filter(|(route, _)| via_on_pad(&env, route).is_none());
            match pushed {
                Some((route, moved)) => {
                    placed.push(route);
                    placed.extend(moved);
                }
                None => open.push(o),
            }
        }
    }
    let open_nets: BTreeSet<&str> = open.iter().map(|o| o.net.as_str()).collect();
    // Length matching of declared pairs over their whole nets, now that all copper is known.
    for d in &declared {
        if open_nets.contains(d.positive.as_str()) || open_nets.contains(d.negative.as_str()) {
            continue;
        }
        matched.extend(match_note(&env, d, &mut placed));
    }

    for g in &p.constraints.length_groups {
        matched.extend(match_group(&env, g, &open_nets, &mut placed));
    }

    let mut notes: BTreeSet<String> = matched.into_iter().map(|(_, n)| n).collect();
    (result.tracks, result.vias) = copper_of(placed.iter(), &layers);
    for pl in &placed {
        if let Some(s) = specs.get(&pl.net) {
            for note in &s.notes {
                if !note.starts_with("no declared current") {
                    notes.insert(format!("{}: {note}", pl.net));
                }
            }
        }
    }
    for &l in &layers {
        if stack.kind_of(l) == Some(LayerKind::Plane) {
            notes.insert(format!(
                "{} is a plane layer: not routed on (pads of its net are joined to the pour with a via)",
                l.name()
            ));
        }
    }
    if nl > 2 && !result.vias.is_empty() {
        notes.insert(if spans.is_empty() {
            "vias are through vias: the board allows no blind/buried span (SetViaSpans)".into()
        } else {
            "vias are through vias, or an allowed blind/buried span (SetViaSpans) where that is cheaper than going round".into()
        });
    }
    if result.effort_exhausted {
        notes.insert(
            "the search stopped at its effort or time limit: a larger `effort` and `max_seconds` may connect more".into(),
        );
    }
    result.replaced_tracks = moved_ids(placed.iter()).into_iter().collect();
    if !result.replaced_tracks.is_empty() {
        notes.insert(format!(
            "{} lower-priority track(s) pushed aside (push-and-shove: 45-degree bumps that keep their ends)",
            result.replaced_tracks.len()
        ));
    }
    result.notes = notes.into_iter().collect();
    result.pairs = pair_reports(
        &env,
        &pairs,
        &placed,
        &open_nets,
        &pair_notes,
        &pair_fails,
        &conns,
    );
    let final_grid = grid_with(&env, placed.iter());
    result.congestion = congestion_map(&env, &final_grid).hotspots(5, base.origin, opts.pitch);
    let mut nets: BTreeMap<String, usize> = BTreeMap::new();
    for c in &conns {
        *nets.entry(c.net.clone()).or_insert(0) += 1;
    }
    Run {
        result,
        nets,
        before,
        open,
    }
}

/// `placed` as tracks and vias of the board.
fn copper_of<'a>(
    placed: impl Iterator<Item = &'a Placed>,
    layers: &[CopperLayer],
) -> (Vec<RoutedTrack>, Vec<RoutedVia>) {
    let (mut tracks, mut vias) = (vec![], vec![]);
    for pl in placed {
        for (l, a, b, width) in pl.tracks() {
            tracks.push(RoutedTrack {
                layer: layers[l],
                a,
                b,
                width,
                net: pl.net.clone(),
            });
        }
        for v in &pl.vias {
            vias.push(RoutedVia {
                position: *v,
                drill: pl.via_drill,
                diameter: pl.via_diameter,
                net: pl.net.clone(),
                from: layers[0],
                to: layers[layers.len() - 1],
            });
        }
        for (v, s) in &pl.blind {
            vias.push(RoutedVia {
                position: *v,
                drill: s.drill,
                diameter: s.diameter,
                net: pl.net.clone(),
                from: layers[s.lo],
                to: layers[s.hi],
            });
        }
    }
    (tracks, vias)
}

/// The nets of `Hooks::seed` that this run is to route and whose copper still breaks no rule.
fn seeded(env: &Env, todo: &BTreeSet<String>) -> Vec<Placed> {
    let Some(seed) = &env.opts.hooks.seed else {
        return vec![];
    };
    let plane = |l: CopperLayer| env.layers.iter().position(|x| *x == l);
    let last = env.layers.len() - 1;
    let mut out: Vec<Placed> = vec![];
    for net in seed.nets.iter().filter(|n| todo.contains(*n)) {
        let (Some(&id), Some(spec)) = (env.net_ids.get(net), env.specs.get(net)) else {
            continue;
        };
        let mut pl = Placed {
            conn: usize::MAX,
            net: net.clone(),
            id,
            widths: env.widths(net),
            via_drill: spec.via_drill,
            via_diameter: spec.via_diameter,
            segs: vec![],
            necks: vec![],
            vias: vec![],
            blind: vec![],
            shapes: vec![],
            pair: false,
            moved: None,
        };
        let mut known = true;
        for t in seed.tracks.iter().filter(|t| &t.net == net) {
            match plane(t.layer).filter(|l| env.routable.contains(l)) {
                Some(l) if t.width == pl.widths[l] => pl.segs.push((l, t.a, t.b)),
                Some(l) => pl.necks.push((l, t.a, t.b, t.width)),
                None => known = false,
            }
        }
        for v in seed.vias.iter().filter(|v| &v.net == net) {
            let (drill, diameter) = (v.drill, v.diameter);
            match (plane(v.from), plane(v.to)) {
                (Some(0), Some(hi)) if hi == last && drill == spec.via_drill => {
                    known &= diameter == spec.via_diameter;
                    pl.vias.push(v.position);
                }
                (Some(lo), Some(hi)) => {
                    let span = SpanRule {
                        lo,
                        hi,
                        drill,
                        diameter,
                    };
                    known &= env.base.spans.contains(&span);
                    pl.blind.push((v.position, span));
                }
                _ => known = false,
            }
        }
        pl.shapes = placed_shapes(&pl, env.layers.len());
        if known && !pl.shapes.is_empty() && conflict(env, &pl, &out).is_none() {
            out.push(pl);
        }
    }
    out
}

/// How many of `connections` each net has.
fn per_net(connections: &[(String, Point, Point)]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (net, _, _) in connections {
        *out.entry(net.clone()).or_insert(0) += 1;
    }
    out
}

/// Clearance-matrix class of a copper item (a pad that owns a drilled hole is a TH pad).
fn class_of(it: &CopperItem, holes: &[Hole]) -> ObjectClass {
    match it.kind {
        ItemKind::Track => ObjectClass::Track,
        ItemKind::Via => ObjectClass::Via,
        ItemKind::Zone => ObjectClass::Zone,
        ItemKind::Pad if holes.iter().any(|h| h.is_owner(it)) => ObjectClass::ThPad,
        ItemKind::Pad => ObjectClass::SmdPad,
    }
}

/// The way of each of `nets` from driver to receiver (`netlen::lengths`) with the copper of this
/// run, and for each of its pieces the `placed[k].segs[i]` it is, if it is one.
type Way = (Option<netlen::Length>, Vec<Option<(usize, usize)>>);

fn ways(env: &Env, placed: &[Placed], nets: &[&str]) -> Vec<Way> {
    let moved = moved_ids(placed.iter());
    let stack = &env.p.pcb.board.stackup;
    let last = env.layers.len() - 1;
    let (mut paths, mut from) = (vec![], vec![]);
    for &net in nets {
        let (mut pieces, mut vias) = netlen::laid(env.p, net, |id| moved.contains(id));
        let mut origin = vec![None; pieces.len()];
        for (k, pl) in placed.iter().enumerate().filter(|(_, pl)| pl.net == net) {
            for (i, piece) in pl.tracks().enumerate() {
                pieces.push(piece);
                origin.push((i < pl.segs.len()).then_some((k, i)));
            }
            let through = pl.vias.iter();
            vias.extend(through.map(|&at| (at, pl.via_diameter, 0, last)));
            let blind = pl.blind.iter();
            vias.extend(blind.map(|(at, s)| (*at, s.diameter, s.lo, s.hi)));
        }
        let copper = &env.geo.copper;
        paths.push(netlen::NetPaths::new(stack, net, copper, &pieces, &vias));
        from.push(origin);
    }
    netlen::lengths(&paths).into_iter().zip(from).collect()
}

/// Lengthen the short nets of a length group; one note for each net that stays too short, and one
/// for what was added.
fn match_group(
    env: &Env,
    g: &eak_core::LengthGroupRule,
    open: &BTreeSet<&str>,
    placed: &mut [Placed],
) -> Vec<(String, String)> {
    let nets: Vec<&str> = g.members().into_iter().map(String::as_str).collect();
    let note = |text: String| (g.name.clone(), format!("length group {}: {text}", g.name));
    if !placed.iter().any(|pl| nets.contains(&pl.net.as_str())) {
        return vec![];
    }
    let all = ways(env, placed, &nets);
    let missing: Vec<&str> = (0..nets.len())
        .filter(|&k| all[k].0.is_none() || open.contains(nets[k]))
        .map(|k| nets[k])
        .collect();
    if !missing.is_empty() {
        let text = format!("not matched, as {} is not complete", missing.join(", "));
        return vec![note(text)];
    }
    let length = |way: &Way| way.0.as_ref().map_or(0.0, |x| x.nm);
    let longest = all.iter().map(length).fold(0.0, f64::max);
    let delay = |way: &Way| way.0.as_ref().map_or(0.0, |x| x.ps);
    let last = all.iter().map(delay).fold(0.0, f64::max);
    let first = all.iter().map(delay).fold(f64::INFINITY, f64::min);
    let Some(tolerance) = netlen::group_tolerance(env.p, g) else {
        return vec![note(format!(
            "about {:.0} ps between the slowest and the fastest net, not evaluated: no max_skew_ps is declared, so nothing was lengthened [DRC-040]",
            last - first
        ))];
    };
    let tolerance = tolerance as f64;
    let pairs = &env.p.constraints.diff_pairs;
    let (mut out, mut tuned) = (vec![], vec![]);
    for (net, way) in nets.iter().zip(&all) {
        let short = longest - length(way);
        if short <= tolerance {
            continue;
        }
        // One member alone would leave its pair.
        if pairs.iter().any(|d| d.has(net)) {
            out.push(note(format!(
                "{net} is {:.3} mm short and in a differential pair, which is not lengthened",
                short / 1e6
            )));
            continue;
        }
        let width = env.specs.get(*net).map_or(0, |s| s.track_width);
        let (extra, spare) = (short - tolerance / 2.0, tolerance / 2.0);
        match diffpair::lengthen(env, placed, (net, way), width, extra, spare) {
            Some(added) => tuned.push(format!("{net} +{:.3} mm", added / 1e6)),
            None => out.push(note(format!(
                "{net} is {:.3} mm short and no serpentine fits [DRC-040]",
                short / 1e6
            ))),
        }
    }
    if !tuned.is_empty() {
        out.push(note(format!("serpentines added: {}", tuned.join(", "))));
    }
    out
}

/// Match the lengths of a declared pair; the note says what was added.
fn match_note(
    env: &Env,
    d: &eak_core::DiffPairRule,
    placed: &mut [Placed],
) -> Option<(String, String)> {
    let added = diffpair::match_lengths(env, d, placed)?;
    let note = format!(
        "{} / {}: {:.3} mm of serpentine added to the shorter net to match lengths",
        d.positive,
        d.negative,
        added / 1e6
    );
    Some((d.positive.clone(), note))
}

/// Complete the nets `rest` of coupled pairs around `placed`: all at once, or one member after the
/// other, whichever gives the fewest vias on a single net. `None` if connections stay open.
fn finish_pairs(env: &Env, rest: &[String], placed: &[Placed]) -> Option<negotiate::Outcome> {
    let (first, second): (Vec<String>, Vec<String>) = rest
        .iter()
        .cloned()
        .partition(|n| env.coupled.contains_key(n));
    let orders = [
        vec![rest.to_vec()],
        vec![first.clone(), second.clone()],
        vec![second, first],
    ];
    let mut best: Option<((usize, usize), negotiate::Outcome)> = None;
    for order in orders {
        if best.is_some() && env.opts.late() {
            break;
        }
        let mut all = placed.to_vec();
        let mut last: Option<negotiate::Outcome> = None;
        for nets in order.iter().filter(|nets| !nets.is_empty()) {
            let mut out = negotiate::start(env, nets, &all).finish();
            all.extend(out.placed.iter().cloned());
            if let Some(before) = last {
                out.placed.extend(before.placed);
                out.open.extend(before.open);
                out.ripups += before.ripups;
                let mut passes = before.passes;
                passes.append(&mut out.passes);
                out.passes = passes;
            }
            last = Some(out);
        }
        let Some(out) = last.filter(|out| out.open.is_empty()) else {
            continue;
        };
        let vias = |net: &String| -> usize {
            let own = all.iter().filter(|pl| &pl.net == net);
            own.map(|pl| pl.vias.len() + pl.blind.len()).sum()
        };
        let most = rest.iter().map(vias).max().unwrap_or(0);
        let price: (usize, usize) = (most, rest.iter().map(vias).sum());
        if best.as_ref().is_none_or(|(p, _)| price < *p) {
            best = Some((price, out));
        }
    }
    best.map(|(_, out)| out)
}

/// A connection shorter than this, of a net that also goes farther, is a hop.
const HOP_NM: f64 = 2_000_000.0;
/// End pads tried at each end of a coupled connection.
const MAX_ENDS: usize = 3;

/// Whether connection `ci` is a hop: between two pads of one part, or very short, while another
/// connection of its net is neither.
fn is_hop(geo: &BoardGeometry, conns: &[Conn], ci: usize) -> bool {
    let part = |net: &str, p: Point| {
        let mut pads = geo.copper.iter().filter(|it| it.kind == ItemKind::Pad);
        pads.find(|it| it.net == net && it.shape.contains(p))
            .map(|it| &it.object_id)
    };
    let short = |c: &Conn| {
        let (a, b) = (part(&c.net, c.a), part(&c.net, c.b));
        c.a.dist(c.b) < HOP_NM || (a.is_some() && a == b)
    };
    let mut same = conns.iter().filter(|c| c.net == conns[ci].net);
    short(&conns[ci]) && same.any(|c| !short(c))
}

/// Pads of the net of connection `ci` that hops join to its end `at`, that one first: a track may
/// end on any of them.
fn joined_pads(env: &Env, (conns, hops): (&[Conn], &[bool]), ci: usize, at: Point) -> Vec<Point> {
    let net = &conns[ci].net;
    let pads = env.geo.copper.iter();
    let pads: Vec<&CopperItem> = pads
        .filter(|it| &it.net == net && it.kind == ItemKind::Pad)
        .collect();
    let pad_at = |p: Point| pads.iter().position(|it| it.shape.contains(p));
    let Some(first) = pad_at(at) else {
        return vec![at];
    };
    let mut found = vec![first];
    let mut k = 0;
    while k < found.len() {
        for (i, c) in conns.iter().enumerate() {
            if &c.net != net || !hops[i] {
                continue;
            }
            let (Some(a), Some(b)) = (pad_at(c.a), pad_at(c.b)) else {
                continue;
            };
            for (x, y) in [(a, b), (b, a)] {
                if x == found[k] && !found.contains(&y) {
                    found.push(y);
                }
            }
        }
        k += 1;
    }
    let others = found[1..].iter().map(|&i| pads[i].shape.bbox().center());
    std::iter::once(at).chain(others).collect()
}

/// Route the matched connections `[positive, negative]` coupled between the end pads that give the
/// shortest pair with the fewest vias. Pads that hops join are as good as the ones the
/// connections name, and with some of them the members need not cross.
fn best_trunk(
    env: &Env,
    rule: &diffpair::Coupled,
    (conns, hops): (&[Conn], &[bool]),
    [ip, inn]: [usize; 2],
    placed: &[Placed],
    costs: &Costs,
) -> Result<diffpair::PairRoute, (PairFail, String)> {
    let (cp, cn) = (&conns[ip], &conns[inn]);
    let (na, nb) = diffpair::partner_ends(cp, cn);
    let ends = |p: Point, n: Point| -> Vec<(Point, Point)> {
        let ns = joined_pads(env, (conns, hops), inn, n);
        let ps = joined_pads(env, (conns, hops), ip, p);
        let mut all: Vec<(Point, Point)> = ps
            .iter()
            .flat_map(|&x| ns.iter().map(move |&y| (x, y)))
            .collect();
        all.sort_by(|x, y| x.0.dist(x.1).total_cmp(&y.0.dist(y.1)));
        all.truncate(MAX_ENDS);
        all
    };
    let mut best: Option<(f64, diffpair::PairRoute)> = None;
    let mut why = None;
    let far = ends(cp.b, nb);
    for (pa, qa) in ends(cp.a, na) {
        for &(pb, qb) in &far {
            if env.opts.late() && (best.is_some() || why.is_some()) {
                break;
            }
            let conn = |c: &Conn, a: Point, b: Point| Conn {
                net: c.net.clone(),
                a,
                b,
            };
            let (p, n) = (conn(cp, pa, pb), conn(cn, qa, qb));
            match diffpair::attempt(env, rule, (&p, ip), (&n, inn), placed, costs) {
                Ok(pr) => {
                    let price = trunk_price(rule, &pr.placed);
                    if best.as_ref().is_none_or(|(b, _)| price < *b) {
                        best = Some((price, pr));
                    }
                }
                Err(e) => {
                    why.get_or_insert(e);
                }
            }
        }
    }
    match (best, why) {
        (Some((_, pr)), _) => Ok(pr),
        (None, Some(e)) => Err(e),
        (None, None) => Err((PairFail::NoCorridor, "NO_NET: no end pads".into())),
    }
}

/// Length in nm, with uncoupled length and skew counted twice and a via as three millimetres.
fn trunk_price(rule: &diffpair::Coupled, members: &[Placed]) -> f64 {
    let length = |net: &str| -> f64 {
        let own = members.iter().filter(|pl| pl.net == net);
        own.map(Placed::length).sum()
    };
    let (p, n) = (length(&rule.positive), length(&rule.negative));
    let vias: usize = members.iter().map(|pl| pl.vias.len()).sum();
    let share = beside(members, &rule.positive, &rule.negative, rule.gap).0;
    (p + n) * (2.0 - share) + (p - n).abs() + 3e6 * vias as f64
}

/// Put each pair partner's connection right after the matching connection of its mate, and say
/// which connections are mates. Two connections match when none of the first one's net is nearer
/// to the second.
fn group_pairs(conns: Vec<Conn>, pairs: &[(String, String)]) -> (Vec<Conn>, Vec<Option<usize>>) {
    let gap = |x: &Conn, y: &Conn| -> f64 {
        (x.a.dist(y.a) + x.b.dist(y.b)).min(x.a.dist(y.b) + x.b.dist(y.a))
    };
    let mut taken = vec![false; conns.len()];
    let mut out = Vec::with_capacity(conns.len());
    let mut mates = vec![None; conns.len()];
    for i in 0..conns.len() {
        if taken[i] {
            continue;
        }
        taken[i] = true;
        out.push(conns[i].clone());
        if let Some(partner) = intel::partner_of(&conns[i].net, pairs) {
            let mate = (i + 1..conns.len())
                .filter(|&j| !taken[j] && conns[j].net == partner)
                .min_by(|&x, &y| gap(&conns[i], &conns[x]).total_cmp(&gap(&conns[i], &conns[y])));
            let nearer = |j: usize| {
                let mut rivals = (i + 1..conns.len()).filter(|&k| conns[k].net == conns[i].net);
                rivals.any(|k| !taken[k] && gap(&conns[k], &conns[j]) < gap(&conns[i], &conns[j]))
            };
            if let Some(j) = mate.filter(|&j| !nearer(j)) {
                taken[j] = true;
                mates[out.len() - 1] = Some(out.len());
                mates[out.len()] = Some(out.len() - 1);
                out.push(conns[j].clone());
            }
        }
    }
    (out, mates)
}

/// Share of the length of nets `a` and `b` that has the other one beside it (edge to edge at most
/// one and a half times `gap`), and the planes where that is so.
fn beside(placed: &[Placed], a: &str, b: &str, gap: Nm) -> (f64, BTreeSet<usize>) {
    let of = |net: &str| -> Vec<(usize, Point, Point, Nm)> {
        let own = placed.iter().filter(|pl| pl.net == net);
        own.flat_map(Placed::tracks).collect()
    };
    coupled_share(&of(a), &of(b), gap)
}

/// Share of the length of two members (layer, ends and width of each straight piece) that has the
/// other one beside it, edge to edge at most one and a half times `gap`, and the layers where that
/// is so.
pub fn coupled_share<L: Copy + Ord>(
    pa: &[(L, Point, Point, Nm)],
    pb: &[(L, Point, Point, Nm)],
    gap: Nm,
) -> (f64, BTreeSet<L>) {
    share_of(&[(pa, pb), (pb, pa)], gap)
}

/// [`coupled_share`] of the length of `own` alone.
pub(crate) fn coupled_along<L: Copy + Ord>(
    own: &[(L, Point, Point, Nm)],
    other: &[(L, Point, Point, Nm)],
    gap: Nm,
) -> (f64, BTreeSet<L>) {
    share_of(&[(own, other)], gap)
}

/// Straight pieces of track: layer, ends, width.
type Pieces<'a, L> = &'a [(L, Point, Point, Nm)];

fn share_of<L: Copy + Ord>(sides: &[(Pieces<L>, Pieces<L>)], gap: Nm) -> (f64, BTreeSet<L>) {
    const STEP: f64 = 100_000.0;
    let (mut all, mut near) = (0usize, 0usize);
    let mut planes = BTreeSet::new();
    for &(own, other) in sides {
        for &(l, s, e, w) in own {
            let n = (s.dist(e) / STEP).ceil().max(1.0) as usize;
            for i in 0..n {
                let f = (i as f64 + 0.5) / n as f64;
                let at = Point::new(
                    s.x + ((e.x - s.x) as f64 * f) as Nm,
                    s.y + ((e.y - s.y) as f64 * f) as Nm,
                );
                let hit = other.iter().any(|&(ol, x, y, ow)| {
                    let edges = (w + ow) as f64 / 2.0;
                    ol == l && point_segment_distance(at, x, y) - edges <= gap as f64 * 1.5
                });
                all += 1;
                if hit {
                    near += 1;
                    planes.insert(l);
                }
            }
        }
    }
    (near as f64 / all.max(1) as f64, planes)
}

fn pair_reports(
    env: &Env,
    pairs: &[(String, String)],
    placed: &[Placed],
    open: &BTreeSet<&str>,
    pair_notes: &BTreeMap<usize, String>,
    pair_fails: &BTreeMap<usize, PairFail>,
    conns: &[Conn],
) -> Vec<PairReport> {
    let length_nm = |net: &str| -> f64 {
        placed
            .iter()
            .filter(|pl| pl.net == net)
            .map(Placed::length)
            .sum::<f64>()
    };
    let length_mm = |net: &str| length_nm(net) / 1e6;
    let vias = |net: &str| -> usize {
        placed
            .iter()
            .filter(|pl| pl.net == net)
            .map(|pl| pl.vias.len() + pl.blind.len())
            .sum()
    };
    let complete =
        |net: &str| -> bool { conns.iter().any(|c| c.net == net) && !open.contains(net) };
    pairs
        .iter()
        .filter(|(a, b)| conns.iter().any(|c| &c.net == a || &c.net == b))
        .map(|(a, b)| {
            let (la, lb) = (length_mm(a), length_mm(b));
            let way = ways(env, placed, &[a.as_str(), b.as_str()]);
            let skew = match (&way[0].0, &way[1].0) {
                (Some(x), Some(y)) => (x.nm - y.nm).abs(),
                _ => (length_nm(a) - length_nm(b)).abs(),
            };
            let fully_routed = complete(a) && complete(b);
            let mut r = PairReport {
                positive: a.clone(),
                negative: b.clone(),
                length_positive_mm: (la * 1e3).round() / 1e3,
                length_negative_mm: (lb * 1e3).round() / 1e3,
                skew_mm: (skew / 1e3).round() / 1e3,
                vias_positive: vias(a),
                vias_negative: vias(b),
                fully_routed,
                note: "found by name only: routed as two independent nets; spacing, coupled impedance and length matching are NOT controlled or verified (declare the pair with SetDiffPair to route it coupled)".into(),
                declared: false,
                coupled: false,
                coupled_fraction: 0.0,
                not_coupled: None,
                width_mm: None,
                gap_mm: None,
                max_skew_mm: None,
                skew_within_tolerance: None,
                impedance: vec![],
                impedance_within_tolerance: None,
            };
            let Some(rule) = env.coupled.get(a) else {
                return r;
            };
            r.declared = true;
            let rule = match rule {
                Ok(rule) => rule,
                Err(why) => {
                    r.note = format!("declared pair NOT routed coupled: {why}; routed as two nets, so spacing, impedance and length matching are not controlled");
                    return r;
                }
            };
            let members: Vec<&Placed> =
                placed.iter().filter(|pl| &pl.net == a || &pl.net == b).collect();
            r.coupled = fully_routed && !members.is_empty() && members.iter().all(|pl| pl.pair);
            r.width_mm = Some(rule.width as f64 / 1e6);
            r.gap_mm = Some(rule.gap as f64 / 1e6);
            r.max_skew_mm = rule.max_skew.map(|s| s as f64 / 1e6);
            if fully_routed {
                r.skew_within_tolerance = rule.max_skew.map(|s| skew <= s as f64 + 1.0);
            }
            let (fraction, layers) = beside(placed, a, b, rule.gap);
            r.coupled_fraction = (fraction * 1e3).round() / 1e3;
            r.not_coupled = conns
                .iter()
                .enumerate()
                .filter(|(_, c)| &c.net == a)
                .find_map(|(ci, _)| pair_fails.get(&ci).copied());
            if r.coupled {
                let (est, ok) = diffpair::impedance_on(env, rule, &layers);
                r.impedance = est
                    .into_iter()
                    .map(|(layer, zdiff)| LayerImpedance { layer, zdiff })
                    .collect();
                r.impedance_within_tolerance = ok;
            }
            let mut notes: Vec<String> = conns
                .iter()
                .enumerate()
                .filter(|(_, c)| &c.net == a)
                .filter_map(|(ci, _)| pair_notes.get(&ci).cloned())
                .collect();
            if rule.max_skew.is_none() {
                notes.push("max_skew undeclared: length matching UNKNOWN".into());
            }
            if !r.coupled {
                notes.push("not every connection could be routed coupled: those parts are routed as single nets".into());
            }
            r.note = notes.join("; ");
            r
        })
        .collect()
}

/// Routable grid planes a pad at `pt` on `net` is available on (every routable plane when no
/// pad is found there, e.g. a via end of a partly routed net).
fn pad_layers(env: &Env, pt: Point, net: &str) -> Vec<usize> {
    let stack = &env.p.pcb.board.stackup;
    let mut ls: Vec<usize> = env
        .geo
        .copper
        .iter()
        .filter(|i| i.kind == ItemKind::Pad && i.net == net && i.shape.contains(pt))
        .filter_map(|i| stack.index_of(i.layer))
        .filter(|l| env.routable.contains(l))
        .collect();
    ls.sort();
    ls.dedup();
    if ls.is_empty() {
        env.routable.to_vec()
    } else {
        ls
    }
}

fn mark_placed(grid: &mut Grid, pl: &Placed, env: &Env) {
    for (l, s) in &pl.shapes {
        grid.mark(*l, s, env.inflate[*l], pl.id);
    }
    let blind = pl.blind.iter().map(|(v, s)| (*v, s.drill));
    for (v, d) in pl.vias.iter().map(|v| (*v, pl.via_drill)).chain(blind) {
        let drill = Shape {
            core: Core::Segment(v, v),
            radius: d as f64 / 2.0,
        };
        grid.forbid_via(&drill, env.via_hole_inflate);
    }
}

/// The board's allowed blind/buried spans as grid plane ranges, shortest first. A rule naming a
/// layer the stack-up does not have, or the whole stack (that is a through via), is skipped.
fn span_rules(c: &Constraints, layers: &[CopperLayer]) -> Vec<SpanRule> {
    let at = |l: CopperLayer| layers.iter().position(|x| *x == l);
    let mut out: Vec<SpanRule> = c
        .via_spans
        .iter()
        .filter_map(|s| {
            let (a, b) = (at(s.from)?, at(s.to)?);
            let (lo, hi) = (a.min(b), a.max(b));
            if lo == hi || (lo == 0 && hi + 1 == layers.len()) {
                return None;
            }
            let drill = s.drill.max(c.min_drill);
            Some(SpanRule {
                lo,
                hi,
                drill,
                diameter: s.diameter.max(drill + 2 * c.min_annular_ring),
            })
        })
        .collect();
    out.sort_by_key(|s| (s.hi - s.lo, s.lo));
    out
}

/// The base grid plus the given placed routes; the pre-existing tracks a shove moved are gone.
fn grid_with<'a>(env: &Env, placed: impl Iterator<Item = &'a Placed>) -> Grid {
    let placed: Vec<&Placed> = placed.collect();
    let mut g = env.base.clone();
    for pl in &placed {
        mark_placed(&mut g, pl, env);
    }
    let hidden = moved_ids(placed.iter().copied());
    if !hidden.is_empty() {
        unhide(&mut g, env, &hidden, &placed);
    }
    g
}

/// All copper of `pl`: tracks, through vias on every layer, blind and buried vias on theirs.
fn placed_shapes(pl: &Placed, nl: usize) -> Vec<(usize, Shape)> {
    let mut out = shapes_for(&pl.segs, &pl.vias, &pl.widths, pl.via_diameter, nl);
    out.extend(pl.necks.iter().map(|&(l, a, b, width)| {
        let track = Shape {
            core: Core::Segment(a, b),
            radius: width as f64 / 2.0,
        };
        (l, track)
    }));
    for (at, s) in &pl.blind {
        out.extend((s.lo..=s.hi).map(|l| {
            let pad = Shape {
                core: Core::Segment(*at, *at),
                radius: s.diameter as f64 / 2.0,
            };
            (l, pad)
        }));
    }
    out
}

/// The rule `pl` breaks against the fixed copper or `placed`, if any.
fn conflict(env: &Env, pl: &Placed, placed: &[Placed]) -> Option<String> {
    let hit = violation(env, &pl.shapes, &pl.vias, pl.via_drill, &pl.net, placed);
    let hit = hit.or_else(|| {
        let mut blind = pl.blind.iter();
        blind.find_map(|(at, s)| violation(env, &[], &[*at], s.drill, &pl.net, placed))
    });
    hit.or_else(|| via_on_pad(env, pl))
}

/// The first via of `pl` that touches an SMD pad it has to keep off (DRC-036).
fn via_on_pad(env: &Env, pl: &Placed) -> Option<String> {
    let through = pl.vias.iter();
    let through = through.map(|v| (*v, 0, env.layers.len() - 1, pl.via_diameter));
    let blind = pl.blind.iter().map(|(v, s)| (*v, s.lo, s.hi, s.diameter));
    through.chain(blind).find_map(|(at, lo, hi, diameter)| {
        let via = Shape {
            core: Core::Segment(at, at),
            radius: diameter as f64 / 2.0,
        };
        let mut pads = env.no_via_pads.iter();
        pads.any(|(l, s)| (lo..=hi).contains(l) && distance(&via, s) < -2.0)
            .then(|| format!("a via of {} would be on an SMD pad [DRC-036]", pl.net))
    })
}

/// Ids of the pre-existing tracks the given placed copper replaces.
fn moved_ids<'a>(placed: impl Iterator<Item = &'a Placed>) -> BTreeSet<String> {
    placed.filter_map(|pl| pl.moved.clone()).collect()
}

/// Whether copper item `it` is (part of) one of the `hidden` pre-existing tracks.
fn is_hidden(it: &CopperItem, hidden: &BTreeSet<String>) -> bool {
    it.kind == ItemKind::Track && hidden.contains(&it.object_id)
}

/// Re-derive the grid cells the `hidden` pre-existing tracks covered as if they were gone:
/// owned by whatever other copper or placed route still covers them, blocked by a track
/// keep-out, free otherwise (the exact check in `violation_hiding` decides legality).
///
/// One pass over the copper: asking every copper item at every cell takes minutes on a board whose
/// widest track is centimetres wide, as the tracks are inflated by half of that.
fn unhide(g: &mut Grid, env: &Env, hidden: &BTreeSet<String>, placed: &[&Placed]) {
    let stack = &env.p.pcb.board.stackup;
    let mut freed: BTreeMap<usize, Vec<bool>> = BTreeMap::new();
    for it in env.geo.copper.iter().filter(|it| is_hidden(it, hidden)) {
        let Some(l) = stack.index_of(it.layer) else {
            continue;
        };
        let mask = freed
            .entry(l)
            .or_insert_with(|| vec![false; env.outside.len()]);
        for i in g.cells(&it.shape, env.inflate[l]) {
            if !env.outside[i] {
                mask[i] = true;
                g.owner[l][i] = FREE;
            }
        }
    }
    for (l, mask) in freed {
        let copper = env.geo.copper.iter();
        let left = copper.filter(|o| stack.index_of(o.layer) == Some(l) && !is_hidden(o, hidden));
        let left = left.map(|o| (&o.shape, env.net_ids.get(&o.net).copied().unwrap_or(MULTI)));
        let new = placed.iter().flat_map(move |pl| {
            let own = pl.shapes.iter().filter(move |(sl, _)| *sl == l);
            own.map(move |(_, s)| (s, pl.id))
        });
        let shut = env.track_keepouts.iter().filter(|k| k.layers[l]);
        let shut = shut.map(|k| (&k.shape, MULTI));
        for (shape, id) in left.chain(new).chain(shut) {
            for i in g.cells(shape, env.inflate[l]) {
                if mask[i] {
                    let o = &mut g.owner[l][i];
                    *o = if *o == FREE || *o == id { id } else { MULTI };
                }
            }
        }
    }
}

/// Coarse congestion of `grid` (2 mm cells at the default pitch); board-edge keep-out is ignored.
fn congestion_map(env: &Env, grid: &Grid) -> CongestionMap {
    let occ: Vec<Vec<bool>> = grid
        .owner
        .iter()
        .map(|plane| {
            plane
                .iter()
                .zip(env.outside.iter())
                .map(|(&o, &out)| o != FREE && !out)
                .collect()
        })
        .collect();
    let refs: Vec<&[bool]> = occ.iter().map(|v| v.as_slice()).collect();
    CongestionMap::new(grid.cols, grid.rows, 8, &refs, env.layers)
}

/// Push-and-shove for a connection that found no path: route it as if the pre-existing tracks
/// of lower-priority nets (`Env::priority`; never a declared pair's) were not there, then move
/// each of those tracks the route crowds sideways with the route tool's 45-degree bump that
/// keeps both of its ends (`interactive::bump`); a moved track that crowds a further one pushes
/// it too, up to `MAX_SHOVE_LEVELS` levels and `MAX_SHOVED` tracks. Accepted only when the
/// route and every moved track pass the full exact check (`violation_hiding`: clearance, board
/// edge, holes, keep-outs) with the originals gone; the moved tracks come back as placed copper
/// that replaces them. `None` when nothing movable blocks, a track cannot be bumped or a check
/// fails.
fn shove(
    env: &Env,
    conn: &Conn,
    ci: usize,
    placed: &[Placed],
    costs: &Costs,
) -> Option<(Placed, Vec<Placed>)> {
    use crate::interactive::{bump, Pusher, ShovedTrack, MAX_SHOVED, MAX_SHOVE_LEVELS};
    let c = &env.p.constraints;
    let stack = &env.p.pcb.board.stackup;
    let score = |net: &str| env.priority.get(net).copied().unwrap_or(0);
    let mine = score(&conn.net);
    let already = moved_ids(placed.iter());
    let movable: BTreeSet<String> = env
        .geo
        .copper
        .iter()
        .filter(|i| {
            i.kind == ItemKind::Track
                && !i.net.is_empty()
                && i.net != conn.net
                && score(&i.net) < mine
                && stack
                    .index_of(i.layer)
                    .is_some_and(|l| env.routable.contains(&l))
                && !c.diff_pairs.iter().any(|d| d.has(&i.net))
                && !already.contains(&i.object_id)
        })
        .map(|i| i.object_id.clone())
        .collect();
    if movable.is_empty() {
        return None;
    }
    let id = *env.net_ids.get(&conn.net)?;
    let spec = &env.specs[&conn.net];
    let refs: Vec<&Placed> = placed.iter().collect();
    let mut ghost = grid_with(env, placed.iter());
    unhide(&mut ghost, env, &movable, &refs);
    let la = pad_layers(env, conn.a, &conn.net);
    let lb = pad_layers(env, conn.b, &conn.net);
    let path = astar(
        &ghost,
        id,
        (conn.a, &la),
        (conn.b, &lb),
        env.routable,
        env.opts,
        costs,
    )?;
    let (segs, vias) = path_to_segments(&ghost, &path, conn.a, conn.b);
    let widths = env.widths(&conn.net);
    let nl = env.layers.len();
    let shapes = shapes_for(&segs, &vias, &widths, spec.via_diameter, nl);
    let net = &conn.net;
    if violation_hiding(env, &shapes, &vias, spec.via_drill, net, placed, &movable).is_some() {
        return None;
    }

    // The route pushes; then each level's moved tracks push.
    let mut pushers: Vec<Pusher> = shapes
        .iter()
        .filter_map(|(l, s)| match s.core {
            Core::Segment(a, b) if a != b => Some(Pusher {
                a,
                b,
                half_width: s.radius,
                layer: env.layers[*l],
                net: conn.net.clone(),
            }),
            _ => None,
        })
        .collect();
    let crowded = |pushers: &[Pusher], done: &[ShovedTrack]| -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for it in env
            .geo
            .copper
            .iter()
            .filter(|i| movable.contains(&i.object_id))
        {
            if done.iter().any(|m| m.id == it.object_id) || out.contains(&it.object_id) {
                continue;
            }
            let hit = pushers.iter().any(|q| {
                let seg = Shape {
                    core: Core::Segment(q.a, q.b),
                    radius: q.half_width,
                };
                q.layer == it.layer
                    && q.net != it.net
                    && distance(&seg, &it.shape)
                        < clearance::required(c, &q.net, &it.net, it.layer) - 1.0
            });
            if hit {
                out.push(it.object_id.clone());
            }
        }
        out
    };
    let mut moved: Vec<ShovedTrack> = vec![];
    let mut next = crowded(&pushers, &moved);
    for _ in 0..MAX_SHOVE_LEVELS {
        if next.is_empty() {
            break;
        }
        let first = moved.len();
        for t in &next {
            moved.push(bump(env.p, c, &env.geo.copper, &pushers, t)?);
        }
        if moved.len() > MAX_SHOVED {
            return None;
        }
        let level: Vec<Pusher> = moved[first..]
            .iter()
            .flat_map(|s| {
                s.points
                    .windows(2)
                    .filter(|w| w[0] != w[1])
                    .map(|w| Pusher {
                        a: w[0],
                        b: w[1],
                        half_width: s.width as f64 / 2.0,
                        layer: s.layer,
                        net: s.net.clone(),
                    })
            })
            .collect();
        next = crowded(&level, &moved);
        pushers.extend(level);
    }
    if !next.is_empty() {
        return None; // more levels would be needed
    }

    let route = Placed {
        conn: ci,
        net: conn.net.clone(),
        id,
        widths,
        via_drill: spec.via_drill,
        via_diameter: spec.via_diameter,
        segs,
        necks: vec![],
        vias,
        blind: vec![],
        shapes,
        pair: false,
        moved: None,
    };
    let mut shoved: Vec<Placed> = vec![];
    for s in moved {
        let l = stack.index_of(s.layer)?;
        let segs: Vec<(usize, Point, Point)> = s
            .points
            .windows(2)
            .filter(|w| w[0] != w[1])
            .map(|w| (l, w[0], w[1]))
            .collect();
        let widths = vec![s.width; nl];
        shoved.push(Placed {
            conn: usize::MAX,
            net: s.net.clone(),
            id: env.net_ids.get(&s.net).copied().unwrap_or(MULTI),
            shapes: shapes_for(&segs, &[], &widths, 0, nl),
            widths,
            via_drill: 0,
            via_diameter: 0,
            segs,
            necks: vec![],
            vias: vec![],
            blind: vec![],
            pair: false,
            moved: Some(s.id),
        });
    }
    // Exact check of the route and of every moved track against everything, moved tracks at
    // their new places and the originals gone.
    let mut after: Vec<Placed> = placed.to_vec();
    after.extend(shoved.iter().cloned());
    if violation(
        env,
        &route.shapes,
        &route.vias,
        route.via_drill,
        net,
        &after,
    )
    .is_some()
    {
        return None;
    }
    after.push(route.clone());
    for m in &shoved {
        if violation(env, &m.shapes, &[], 0, &m.net, &after).is_some() {
            return None;
        }
    }
    Some((route, shoved))
}

fn at(env: &Env, l: usize, pt: Point) -> String {
    format!(
        "({:.2}, {:.2}) mm on {}",
        pt.x as f64 / 1e6,
        pt.y as f64 / 1e6,
        env.layers[l].name()
    )
}

/// The object that makes grid cell `pt` of plane `l` impassable for `net`.
fn blocker(env: &Env, l: usize, pt: Point, net: &str, placed: &[Placed]) -> String {
    let layer = env.layers[l];
    let dot = Shape {
        core: Core::Segment(pt, pt),
        radius: 0.0,
    };
    let near = env
        .geo
        .copper
        .iter()
        .filter(|it| it.layer == layer && (it.net != net || it.net.is_empty()))
        .map(|it| (distance(&dot, &it.shape), it))
        .filter(|(d, _)| *d <= env.inflate[l])
        .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, it)) = near {
        let net_name = if it.net.is_empty() { "no net" } else { &it.net };
        return format!(
            "{} ({net_name}): tracks keep {} from it [DRC-002]",
            it.label(),
            mm(clearance::required(&env.p.constraints, net, &it.net, layer))
        );
    }
    let regions: Vec<&str> = env
        .track_keepouts
        .iter()
        .filter(|k| k.layers[l] && distance(&dot, &k.shape) <= env.inflate[l])
        .map(|k| k.label.as_str())
        .collect();
    if !regions.is_empty() {
        return format!(
            "{}, which keep(s) tracks out of {} [DRC-021]",
            regions.join(" and "),
            layer.name()
        );
    }
    let guard = env.guards.iter().find(|g| {
        g.layer == layer && g.nets.iter().all(|n| n != net) && g.holds(pt, env.inflate[l])
    });
    if let Some(g) = guard {
        return g.label.clone();
    }
    if let Some(pl) = placed.iter().find(|pl| {
        pl.net != net
            && pl
                .shapes
                .iter()
                .any(|(sl, s)| *sl == l && distance(&dot, s) <= env.inflate[l])
    }) {
        return format!(
            "a route of {} placed earlier (higher priority) [DRC-002]",
            pl.net
        );
    }
    if env.region.is_some_and(|r| !scope::holds(r, (pt, pt), 0.0)) {
        return "the boundary of the region of this run".into();
    }
    "the board edge or a cut-out (edge clearance) [DRC-005]".into()
}

fn shapes_for(
    segs: &[(usize, Point, Point)],
    vias: &[Point],
    widths: &[Nm],
    via_diameter: Nm,
    nlayers: usize,
) -> Vec<(usize, Shape)> {
    segs.iter()
        .map(|(l, s, e)| {
            (
                *l,
                Shape {
                    core: Core::Segment(*s, *e),
                    radius: widths[*l] as f64 / 2.0,
                },
            )
        })
        .chain(vias.iter().flat_map(|v| {
            (0..nlayers).map(move |l| {
                (
                    l,
                    Shape {
                        core: Core::Segment(*v, *v),
                        radius: via_diameter as f64 / 2.0,
                    },
                )
            })
        }))
        .collect()
}

fn mm(v: f64) -> String {
    format!("{:.3} mm", v / 1e6)
}

/// Exact check of new shapes with the DRC's rules: clearance to other-net copper (DRC-002 incl.
/// voltage, net-pair and matrix rules), board edge and cut-outs (DRC-005), other-net holes
/// (DRC-018), hole-to-hole spacing of new vias (DRC-019) and keep-outs (DRC-021). Returns the
/// first problem: which object, which rule.
fn violation(
    env: &Env,
    shapes: &[(usize, Shape)],
    vias: &[Point],
    via_drill: Nm,
    net: &str,
    placed: &[Placed],
) -> Option<String> {
    violation_hiding(env, shapes, vias, via_drill, net, placed, &BTreeSet::new())
}

/// [`violation`], with the pre-existing tracks in `hidden` and those placed copper replaces
/// (moved aside by a shove) gone from the board.
fn violation_hiding(
    env: &Env,
    shapes: &[(usize, Shape)],
    vias: &[Point],
    via_drill: Nm,
    net: &str,
    placed: &[Placed],
    hidden: &BTreeSet<String>,
) -> Option<String> {
    let mut hidden = hidden.clone();
    hidden.extend(moved_ids(placed.iter()));
    let c = &env.p.constraints;
    // Router shapes: a zero-length core is a via pad, anything else a track.
    let class = |s: &Shape| match s.core {
        Core::Segment(a, b) if a == b => ObjectClass::Via,
        _ => ObjectClass::Track,
    };
    for (l, s) in shapes {
        let layer = env.layers[*l];
        let me = class(s);
        let rule = |other_net: &str, other: ObjectClass| -> f64 {
            let r = clearance::required(c, net, other_net, layer);
            c.matrix_cell(me, other).map_or(r, |m| r.max(m as f64))
        };
        // Nothing farther away than the largest rule can break one.
        let near = s.bbox().inflate(env.max_clear.ceil() as Nm + 1);
        let fixed = env.geo.copper.iter().zip(env.classes).zip(env.boxes);
        for ((it, oc), bb) in fixed {
            if it.layer != layer
                || !near.intersects(bb)
                || (it.net == net && !net.is_empty())
                || is_hidden(it, &hidden)
            {
                continue;
            }
            let d = distance(s, &it.shape);
            if d >= env.max_clear {
                continue;
            }
            let need = rule(&it.net, *oc);
            if d < need - 1.0 {
                return Some(format!(
                    "{} to {} ({}) on {} would be {}, below {} [DRC-002]",
                    me.label(),
                    it.label(),
                    it.net,
                    layer.name(),
                    mm(d.max(0.0)),
                    mm(need)
                ));
            }
        }
        for pl in placed.iter().filter(|pl| pl.net != net) {
            for (pl_l, ps) in &pl.shapes {
                if pl_l != l || !near.intersects(&ps.bbox()) {
                    continue;
                }
                let d = distance(s, ps);
                if d >= env.max_clear {
                    continue;
                }
                let need = rule(&pl.net, class(ps));
                if d < need - 1.0 {
                    return Some(format!(
                        "{} would come within {} of a new {} route on {} [DRC-002]",
                        me.label(),
                        mm(need),
                        pl.net,
                        layer.name()
                    ));
                }
            }
        }
        let edge = c
            .board_edge_clearance
            .max(c.matrix_cell(me, ObjectClass::Outline).unwrap_or(0)) as f64;
        let (a, b) = match s.core {
            Core::Segment(a, b) => (a, b),
            Core::Polygon(_) => continue,
        };
        let gap = env
            .edges
            .iter()
            .map(|&(e0, e1)| segment_segment_distance(a, b, e0, e1))
            .fold(f64::INFINITY, f64::min)
            - s.radius;
        let in_cutout = env
            .geo
            .cutouts
            .iter()
            .any(|cut| point_in_polygon(a, cut) || point_in_polygon(b, cut));
        if gap < edge - 1.0 || in_cutout || !point_in_polygon(a, &env.geo.outline) {
            return Some(format!(
                "{} on {} would be within {} of the board edge or a cut-out [DRC-005]",
                me.label(),
                layer.name(),
                mm(edge)
            ));
        }
        if env
            .region
            .is_some_and(|r| !scope::holds(r, (a, b), s.radius))
        {
            return Some(format!(
                "{} on {} would leave the region of this run",
                me.label(),
                layer.name()
            ));
        }
        for h in &env.geo.holes {
            if h.net == net && !net.is_empty() {
                continue;
            }
            let need = c
                .matrix_cell(ObjectClass::Hole, me)
                .map_or(c.min_clearance, |m| m.max(c.min_clearance)) as f64;
            if distance(s, &h.shape()) < need - 1.0 {
                return Some(format!(
                    "{} on {} would be within {} of the hole of {} [DRC-018]",
                    me.label(),
                    layer.name(),
                    mm(need),
                    h.label
                ));
            }
        }
        let keepouts = if me == ObjectClass::Via {
            env.via_keepouts
        } else {
            env.track_keepouts
        };
        for k in keepouts.iter().filter(|k| k.layers[*l]) {
            if distance(s, &k.shape) <= 0.0 {
                return Some(format!(
                    "{} on {} would enter {}, which keeps it out [DRC-021]",
                    me.label(),
                    layer.name(),
                    k.label
                ));
            }
        }
        if let (ObjectClass::Track, Core::Segment(a, b)) = (me, &s.core) {
            let on = env.guards.iter().filter(|g| g.layer == layer);
            if let Some(g) = on.clone().find(|g| g.crossed(net, (*a, *b), s.radius)) {
                return Some(format!(
                    "a track on {} would cross {}",
                    layer.name(),
                    g.label
                ));
            }
        }
        if me == ObjectClass::Track {
            let w = (s.radius * 2.0).round() as Nm;
            for reg in env.p.pcb.regions.values() {
                let narrow = reg.min_track_width.is_some_and(|m| w < m);
                let wide = reg.max_track_width.is_some_and(|m| w > m);
                if !(narrow || wide) || !reg.applies_to(layer) || reg.outline.len() < 3 {
                    continue;
                }
                let area = Shape {
                    core: Core::Polygon(reg.outline.clone()),
                    radius: 0.0,
                };
                if distance(s, &area) <= 0.0 {
                    return Some(format!(
                        "a {} track on {} would enter {}, outside its track width limits [DRC-022]",
                        mm(w as f64),
                        layer.name(),
                        reg.label()
                    ));
                }
            }
        }
    }
    // Hole-to-hole spacing of the new vias against every drill: existing, placed, and each other.
    let r_new = via_drill as f64 / 2.0;
    let round = |at: Point, radius: f64| Shape {
        core: Core::Segment(at, at),
        radius,
    };
    let mut drills: Vec<(Shape, String)> = env
        .geo
        .holes
        .iter()
        .map(|h| (h.shape(), h.label.clone()))
        .collect();
    for pl in placed {
        let blind = pl.blind.iter().map(|(v, s)| (*v, s.drill));
        for (v, d) in pl.vias.iter().map(|v| (*v, pl.via_drill)).chain(blind) {
            drills.push((round(v, d as f64 / 2.0), format!("a new {} via", pl.net)));
        }
    }
    for (k, v) in vias.iter().enumerate() {
        let mine = vias[..k]
            .iter()
            .map(|o| (round(*o, r_new), "another via of this route".to_string()));
        for (hole, label) in drills.iter().cloned().chain(mine) {
            let gap = distance(&round(*v, r_new), &hole);
            if gap < env.hole_min - 1.0 {
                return Some(format!(
                    "via drill would be {} from {label}, below the {} hole-to-hole spacing [DRC-019]",
                    mm(gap.max(0.0)),
                    mm(env.hole_min)
                ));
            }
        }
    }
    None
}

/// Grid path to segments: stubs from the pad centres, collinear merge, one via per layer change.
fn path_to_segments(
    grid: &Grid,
    path: &[(usize, usize, usize)],
    a: Point,
    b: Point,
) -> (Vec<(usize, Point, Point)>, Vec<Point>) {
    let mut segs: Vec<(usize, Point, Point)> = Vec::new();
    let mut vias: Vec<Point> = Vec::new();
    let mut pts: Vec<(usize, Point)> = path
        .iter()
        .map(|&(l, c, r)| (l, grid.center(c, r)))
        .collect();
    pts.insert(0, (pts[0].0, a));
    let last_l = pts.last().map(|x| x.0).unwrap_or(0);
    pts.push((last_l, b));
    let mut run_start = pts[0];
    for w in 1..pts.len() {
        let (prev, cur) = (pts[w - 1], pts[w]);
        if cur.0 != prev.0 {
            if run_start.1 != prev.1 {
                segs.push((prev.0, run_start.1, prev.1));
            }
            // A through via already joins every layer at this point.
            if vias.last() != Some(&prev.1) {
                vias.push(prev.1);
            }
            run_start = cur;
            continue;
        }
        let next = pts.get(w + 1);
        let collinear = next.is_some_and(|n| {
            n.0 == cur.0 && {
                let (d1x, d1y) = (cur.1.x - prev.1.x, cur.1.y - prev.1.y);
                let (d2x, d2y) = (n.1.x - cur.1.x, n.1.y - cur.1.y);
                d1x as i128 * d2y as i128 == d1y as i128 * d2x as i128
                    && (d1x.signum(), d1y.signum()) == (d2x.signum(), d2y.signum())
            }
        });
        if !collinear && run_start.1 != cur.1 {
            segs.push((cur.0, run_start.1, cur.1));
            run_start = cur;
        }
    }
    (segs, vias)
}

/// Cheapest grid path from `start` (point, allowed planes) to `goal` on the `routable` planes;
/// a layer change is one through via straight to any other routable plane.
fn astar(
    grid: &Grid,
    net: u32,
    start: (Point, &[usize]),
    goal: (Point, &[usize]),
    routable: &[usize],
    opts: &RouterOptions,
    costs: &Costs,
) -> Option<Vec<(usize, usize, usize)>> {
    let (sc, sr) = grid.cell_of(start.0);
    let (gc, gr) = grid.cell_of(goal.0);
    let n = grid.cols * grid.rows;
    // States exist only for the routable planes: slot k is plane routable[k].
    let mut slot = vec![usize::MAX; grid.owner.len()];
    for (k, &l) in routable.iter().enumerate() {
        slot[l] = k;
    }
    let state = |l: usize, i: usize| slot[l] * n + i;
    let mut g = vec![u64::MAX; routable.len() * n];
    let mut parent = vec![u32::MAX; routable.len() * n];
    let mut heap = BinaryHeap::new();
    let h = |c: usize, r: usize| -> u64 {
        let dx = (c as i64 - gc as i64).unsigned_abs();
        let dy = (r as i64 - gr as i64).unsigned_abs();
        let (mn, mx) = (dx.min(dy), dx.max(dy));
        mn * 14 + (mx - mn) * 10
    };
    for &l in start.1.iter().filter(|l| routable.contains(l)) {
        let i = grid.idx(sc, sr);
        if grid.passable(l, i, net) {
            g[state(l, i)] = 0;
            heap.push(Reverse((h(sc, sr), 0u64, state(l, i))));
        }
    }
    let goal_i = grid.idx(gc, gr);
    let mut expansions = 0;
    while let Some(Reverse((_, cost, s))) = heap.pop() {
        if cost > g[s] {
            continue;
        }
        let (l, i) = (routable[s / n], s % n);
        if i == goal_i && goal.1.contains(&l) {
            let mut path = vec![];
            let mut cur = s;
            loop {
                let (cl, ci) = (routable[cur / n], cur % n);
                path.push((cl, ci % grid.cols, ci / grid.cols));
                if parent[cur] == u32::MAX {
                    break;
                }
                cur = parent[cur] as usize;
            }
            path.reverse();
            return Some(path);
        }
        expansions += 1;
        if expansions > opts.max_expansions {
            return None;
        }
        let (c, r) = (i % grid.cols, i / grid.cols);
        let mut relax =
            |ns: usize, step: u64, heap: &mut BinaryHeap<Reverse<(u64, u64, usize)>>| {
                let nc = cost + step;
                if nc < g[ns] {
                    g[ns] = nc;
                    parent[ns] = s as u32;
                    let ni = ns % n;
                    heap.push(Reverse((nc + h(ni % grid.cols, ni / grid.cols), nc, ns)));
                }
            };
        for (dc, dr) in [
            (-1i64, 0i64),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (-1, 1),
            (1, -1),
            (1, 1),
        ] {
            let (nc_, nr_) = (c as i64 + dc, r as i64 + dr);
            if nc_ < 0 || nr_ < 0 || nc_ >= grid.cols as i64 || nr_ >= grid.rows as i64 {
                continue;
            }
            let ni = grid.idx(nc_ as usize, nr_ as usize);
            if !grid.passable(l, ni, net) {
                continue;
            }
            let diag = dc != 0 && dr != 0;
            if diag {
                // No corner cutting past blocked cells.
                let a1 = grid.idx(nc_ as usize, r);
                let a2 = grid.idx(c, nr_ as usize);
                if !grid.passable(l, a1, net) || !grid.passable(l, a2, net) {
                    continue;
                }
            }
            let base_step: u64 = if diag { 14 } else { 10 };
            let step = base_step + costs.extra(l, ni);
            relax(state(l, ni), step, &mut heap);
        }
        // Layer change to any other routing layer: a through via where it fits, else an allowed blind/buried span joining both planes.
        if routable.len() > 1 {
            let through = grid.via_ok(c, r, net);
            for &ol in routable.iter().filter(|&&ol| ol != l) {
                if through || grid.span_fits(c, r, net, l, ol).is_some() {
                    relax(state(ol, i), opts.via_cost + costs.extra(ol, i), &mut heap);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(net: &str, ax: Nm, bx: Nm) -> Conn {
        Conn {
            net: net.into(),
            a: Point::new(ax, 0),
            b: Point::new(bx, 0),
        }
    }

    fn grid(cols: usize, rows: usize, layers: usize) -> Grid {
        Grid {
            origin: Point::new(0, 0),
            pitch: 1_000,
            cols,
            rows,
            owner: vec![vec![FREE; cols * rows]; layers],
            no_via: vec![false; cols * rows],
            no_via_on: vec![vec![false; cols * rows]; layers],
            spans: vec![],
            via_cell_radius: 1,
        }
    }

    fn no_costs(layers: usize, cells: usize) -> Vec<Vec<u8>> {
        vec![vec![0u8; cells]; layers]
    }

    #[test]
    fn pair_partners_are_routed_back_to_back() {
        let pairs = vec![("USB_DP".to_string(), "USB_DN".to_string())];
        let conns = vec![
            conn("USB_DP", 0, 10_000),
            conn("SIG", 0, 5_000),
            conn("USB_DN", 100, 10_100),
        ];
        let out = group_pairs(conns, &pairs);
        let names: Vec<&str> = out.0.iter().map(|c| c.net.as_str()).collect();
        assert_eq!(names, ["USB_DP", "USB_DN", "SIG"]);
    }

    #[test]
    fn straight_path_becomes_one_segment() {
        let g = grid(4, 1, 2);
        let path = vec![(0, 0, 0), (0, 1, 0), (0, 2, 0), (0, 3, 0)];
        let (segs, vias) = path_to_segments(&g, &path, Point::new(0, 0), Point::new(3_000, 0));
        assert_eq!(segs.len(), 1);
        assert!(vias.is_empty());
    }

    #[test]
    fn a_layer_change_places_a_via() {
        let g = grid(4, 1, 2);
        let path = vec![(0, 0, 0), (0, 1, 0), (1, 1, 0), (1, 2, 0)];
        let (segs, vias) = path_to_segments(&g, &path, Point::new(0, 0), Point::new(2_000, 0));
        assert_eq!(vias, vec![Point::new(1_000, 0)]);
        assert_eq!(segs.len(), 2);
    }

    #[test]
    fn two_layer_changes_at_one_point_are_one_via() {
        let g = grid(4, 1, 4);
        let path = vec![(0, 0, 0), (0, 1, 0), (2, 1, 0), (3, 1, 0), (3, 2, 0)];
        let (segs, vias) = path_to_segments(&g, &path, Point::new(0, 0), Point::new(2_000, 0));
        assert_eq!(vias, vec![Point::new(1_000, 0)]);
        assert_eq!(segs.iter().map(|s| s.0).collect::<Vec<_>>(), vec![0, 3]);
    }

    #[test]
    fn astar_avoids_a_congested_cell_when_a_free_detour_exists() {
        let mut g = grid(5, 3, 2);
        g.owner[1] = vec![MULTI; 15];
        let mut pen = no_costs(2, 15);
        pen[0][g.idx(2, 1)] = 30; // the straight line passes through a congested cell
        let costs = Costs { congestion: &pen };
        let opts = RouterOptions::default();
        let path = astar(
            &g,
            1,
            (Point::new(0, 1_000), &[0]),
            (Point::new(4_000, 1_000), &[0]),
            &[0, 1],
            &opts,
            &costs,
        )
        .unwrap();
        assert!(path.iter().all(|&(_, c, r)| !(c == 2 && r == 1)));
    }

    #[test]
    fn astar_drops_to_an_inner_layer_past_an_outer_wall_and_skips_planes() {
        // Top (0) has a full-height wall at column 3; In1 (1) is a plane (not routable, free);
        // In2 (2) is free; Bottom (3) is blocked away from the via sites. The path must use
        // plane 2, never plane 1.
        let mut g = grid(9, 5, 4);
        for r in 0..5 {
            let i = g.idx(4, r);
            g.owner[0][i] = MULTI;
            g.owner[3][i] = MULTI;
        }
        let pen = no_costs(4, 45);
        let costs = Costs { congestion: &pen };
        let opts = RouterOptions::default();
        let path = astar(
            &g,
            1,
            (Point::new(0, 2_000), &[0]),
            (Point::new(8_000, 2_000), &[0]),
            &[0, 2],
            &opts,
            &costs,
        )
        .unwrap();
        assert!(path.iter().any(|&(l, _, _)| l == 2), "uses In2");
        assert!(
            path.iter().all(|&(l, _, _)| l != 1),
            "never routes on the plane"
        );
        let (_, vias) = path_to_segments(&g, &path, Point::new(0, 2_000), Point::new(8_000, 2_000));
        assert_eq!(vias.len(), 2, "down and back up");
    }

    #[test]
    fn a_blind_span_crosses_where_no_through_via_fits() {
        // Top (0) has a wall at column 4; Bottom (3) is taken by another net everywhere, so no
        // through via fits anywhere. Only a Top-In1 blind span lets the route cross on In1.
        let mut g = grid(9, 5, 4);
        for i in 0..g.cols * g.rows {
            g.owner[3][i] = MULTI;
        }
        for r in 0..5 {
            let i = g.idx(4, r);
            g.owner[0][i] = MULTI;
        }
        let pen = no_costs(4, 45);
        let costs = Costs { congestion: &pen };
        let opts = RouterOptions::default();
        let route = |g: &Grid| {
            astar(
                g,
                1,
                (Point::new(0, 2_000), &[0]),
                (Point::new(8_000, 2_000), &[0]),
                &[0, 1],
                &opts,
                &costs,
            )
        };
        assert!(route(&g).is_none(), "through vias only: no way across");
        let blind = SpanRule {
            lo: 0,
            hi: 1,
            drill: 200,
            diameter: 450,
        };
        g.spans = vec![blind];
        let path = route(&g).expect("the Top-In1 span crosses");
        assert!(path.iter().any(|&(l, _, _)| l == 1), "crosses on In1");
        let changes: Vec<_> = path.windows(2).filter(|w| w[0].0 != w[1].0).collect();
        assert_eq!(changes.len(), 2, "down and up again");
        for w in changes {
            let (_, c, r) = w[0];
            assert!(!g.via_ok(c, r, 1));
            assert_eq!(g.span_fits(c, r, 1, 0, 1), Some(blind));
            assert_eq!(
                g.span_fits(c, r, 1, 0, 2),
                None,
                "the span does not reach In2"
            );
        }
    }

    #[test]
    fn a_via_keepout_on_some_layers_only_blocks_vias_that_reach_them() {
        let mut g = grid(3, 3, 4);
        let i = g.idx(1, 1);
        g.no_via_on[3][i] = true;
        assert!(
            !g.via_ok(1, 1, 1),
            "a through via reaches the bottom keep-out"
        );
        assert!(g.via_ok_on(1, 1, 1, 0, 1), "a Top-In1 blind via does not");
        g.no_via[i] = true;
        assert!(
            !g.via_ok_on(1, 1, 1, 0, 1),
            "an all-layer keep-out blocks every via"
        );
    }

    #[test]
    fn span_rules_skip_through_and_unknown_layers_and_keep_board_minimums() {
        let mut c = Constraints::default();
        let rule = |from, to, drill, diameter| eak_core::ViaSpanRule {
            from,
            to,
            drill,
            diameter,
        };
        c.via_spans = vec![
            rule(CopperLayer::Inner(1), CopperLayer::Bottom, 300_000, 600_000),
            rule(CopperLayer::Top, CopperLayer::Bottom, 300_000, 600_000),
            rule(CopperLayer::Top, CopperLayer::Inner(1), 100_000, 200_000),
            rule(CopperLayer::Top, CopperLayer::Inner(5), 300_000, 600_000),
        ];
        let layers = [
            CopperLayer::Top,
            CopperLayer::Inner(1),
            CopperLayer::Inner(2),
            CopperLayer::Bottom,
        ];
        let s = span_rules(&c, &layers);
        assert_eq!(
            s.len(),
            2,
            "through and unknown-layer rules are skipped: {s:?}"
        );
        assert_eq!((s[0].lo, s[0].hi), (0, 1), "shortest first");
        assert_eq!(s[0].drill, c.min_drill.max(100_000));
        assert!(s[0].diameter >= s[0].drill + 2 * c.min_annular_ring);
        assert_eq!((s[1].lo, s[1].hi), (1, 3));
    }

    #[test]
    fn a_via_needs_every_layer_free_and_drilling_allowed() {
        let mut g = grid(9, 5, 4);
        for r in 0..5 {
            let i = g.idx(4, r);
            g.owner[0][i] = MULTI;
        }
        let pen = no_costs(4, 45);
        let costs = Costs { congestion: &pen };
        let opts = RouterOptions::default();
        let route = |g: &Grid| {
            astar(
                g,
                1,
                (Point::new(0, 2_000), &[0]),
                (Point::new(8_000, 2_000), &[0]),
                &[0, 2],
                &opts,
                &costs,
            )
        };
        assert!(route(&g).is_some());
        // Other-net copper on the (unroutable) plane layer everywhere: no via can be placed.
        let mut blocked = g.clone();
        blocked.owner[1] = vec![MULTI; 45];
        assert!(route(&blocked).is_none());
        // A drilling ban everywhere has the same effect.
        let mut no_drill = g.clone();
        no_drill.no_via = vec![true; 45];
        assert!(route(&no_drill).is_none());
    }

    #[test]
    fn diagonal_obstacle_does_not_slip_between_cells_and_via_radius_scales() {
        let mut g = grid(10, 10, 2);
        g.pitch = 200_000; // 0.2 mm
                           // Thin diagonal segment crossing between cell centers at (2,2)-(3,3).
        let diag = Shape {
            core: Core::Segment(Point::new(300_000, 500_000), Point::new(500_000, 300_000)),
            radius: 10_000.0,
        };
        let marked = g.cells(&diag, 0.0);
        assert!(
            !marked.is_empty(),
            "half-diagonal cell inflation must catch thin diagonal obstacles"
        );

        // Larger via_cell_radius rejects vias closer than the dynamic radius.
        g.via_cell_radius = 2;
        let blk = g.idx(5, 5);
        g.owner[0][blk] = MULTI;
        assert!(!g.via_ok_on(3, 5, 1, 0, 1));
        assert!(g.via_ok_on(2, 5, 1, 0, 1));
    }
}
