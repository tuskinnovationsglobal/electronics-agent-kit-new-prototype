//! The routing gate (ADR-0122): what holds the commands that lay copper by themselves (`AutoRoute`,
//! `RouteDiffPair`, `TuneLength`, `ApplyFanout`, `ReplicateLayout`), for which nets and where.
//!
//! Data the router cannot do without (an outline, a board that follows the schematic, planes,
//! voltages and currents) holds every net asked for. A placement finding (a part off the board, a
//! courtyard overlap) holds the nets with a pad on the parts it names, and the area it is about:
//! the rest of the board is routed around it. The gate as a whole stays closed until the finding
//! is gone, and DRC and the release gate report it as before.
//!
//! The gate reads the placement and the netlist only. It never runs a DRC, which fills every zone.

use crate::context::CallContext;
use crate::design::{append_jsonl, fingerprint, read_jsonl, FLOW_DIR};
use crate::flow::{self, Step};
use crate::stage::WAIVERS;
use crate::tools::{ErrorCode, Fail};
use eak_core::{CopperLayer, FootprintInstance, Id, LengthGroupRule, Project, Rect, Side};
use eak_engineering::netlist;
use eak_manufacturing::GateWaiver;
use eak_runtime::command::{HeldArea, RouteHold};
use eak_runtime::replicate::Replicate;
use eak_runtime::{store, Command};
use eak_validation::placement::{self, Enclosed};
use eak_validation::report::{finding_id, project_hash};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub(crate) const ROUTING: &str = "routing";
/// Findings quoted per group; the counts are always complete.
const FIRST: usize = 5;
/// Net names quoted in an answer.
const NETS: usize = 40;
/// Rule part of the id of a part that is off the board. The check belongs to the gate, not to DRC.
const OFF_BOARD: &str = "OFF-BOARD";
/// What this finding holds is grown by this much, so that an area is never empty.
const GROW: i64 = 10_000;
/// Decisions kept: an agent asks again and again about the same few revisions.
const KEPT: usize = 4;

/// Something that holds every net asked for.
struct Wide {
    kind: &'static str,
    count: usize,
    step: Step,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    OffBoard,
    Overlap,
    /// A part on the courtyard of another one whose library shape may be what is wrong.
    Enclosing,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::OffBoard, Kind::Overlap, Kind::Enclosing];

    fn name(self) -> &'static str {
        match self {
            Kind::OffBoard => "part_off_board",
            Kind::Overlap => "courtyard_overlap",
            Kind::Enclosing => "parts_inside_a_courtyard",
        }
    }
}

/// A placement finding: it holds the nets and the area it touches.
struct Defect {
    kind: Kind,
    id: String,
    message: String,
    parts: Vec<Id>,
    refs: Vec<String>,
    nets: BTreeSet<String>,
    area: Option<HeldArea>,
    /// The part to move, when moving is the answer.
    mover: Id,
    /// For [`Kind::Enclosing`]: the part whose courtyard holds the other one.
    enclosed: Option<Enclosed>,
    advice: String,
}

/// Everything that holds the router on one state of the project.
struct State {
    before: Vec<Wide>,
    defects: Vec<Defect>,
    after: Vec<Wide>,
    /// Pairs whose fit is not known for want of a height: not held, and not a pass either.
    unknown: Vec<String>,
}

/// Copper layers a part keeps busy: its own side, or all of them when it has holes.
fn layers(p: &Project, parts: &[&FootprintInstance]) -> Vec<CopperLayer> {
    let surface = |f: &&FootprintInstance| {
        let def = p.library.get(&f.component_id);
        def.is_some_and(|d| d.footprint.is_surface_mount())
    };
    match parts.first() {
        Some(f) if parts.iter().all(surface) => vec![match f.side {
            Side::Top => CopperLayer::Top,
            Side::Bottom => CopperLayer::Bottom,
        }],
        _ => vec![],
    }
}

fn area(p: &Project, finding: &str, r: &Rect, parts: &[&FootprintInstance]) -> HeldArea {
    let r = r.inflate(GROW);
    let corner = |x, y| eak_core::Point::new(x, y);
    HeldArea {
        finding: finding.into(),
        layers: layers(p, parts),
        outline: vec![
            r.min,
            corner(r.max.x, r.min.y),
            r.max,
            corner(r.min.x, r.max.y),
        ],
    }
}

fn nets_of(parts: &[&FootprintInstance]) -> BTreeSet<String> {
    let nets = parts.iter().flat_map(|f| f.pad_nets.values());
    nets.filter(|n| !n.is_empty()).cloned().collect()
}

/// Parts with no place on the board yet, by the one definition of ADR-0132: a connector that hangs
/// over the edge is placed. A locked part stands where a person put it.
fn off_board(p: &Project) -> Vec<Defect> {
    let waiting = p.unplaced();
    let parts = waiting.iter().filter_map(|id| p.pcb.footprints.get(id));
    let mut off: Vec<&FootprintInstance> = parts.filter(|f| !f.locked).collect();
    off.sort_by(|a, b| (&a.refdes, &a.id).cmp(&(&b.refdes, &b.id)));
    off.into_iter()
        .map(|f| {
            let parts = vec![f.id.clone()];
            let id = finding_id(OFF_BOARD, &parts, "");
            Defect {
                kind: Kind::OffBoard,
                message: format!("{} is not on the board", f.refdes),
                // Nothing of it touches the board.
                area: None,
                id,
                parts,
                refs: vec![f.refdes.clone()],
                nets: nets_of(&[f]),
                mover: f.id.clone(),
                enclosed: None,
                advice: String::new(),
            }
        })
        .collect()
}

fn overlaps(found: Vec<placement::Overlap>, p: &Project) -> Vec<Defect> {
    found
        .into_iter()
        .map(|o| {
            let parts: Vec<&FootprintInstance> = o
                .parts
                .iter()
                .filter_map(|id| p.pcb.footprints.get(id))
                .collect();
            Defect {
                kind: match o.enclosed {
                    Some(_) => Kind::Enclosing,
                    None => Kind::Overlap,
                },
                area: Some(area(p, &o.finding.id, &o.area, &parts)),
                refs: parts.iter().map(|f| f.refdes.clone()).collect(),
                nets: nets_of(&parts),
                parts: o.parts.to_vec(),
                mover: o.mover,
                advice: match &o.enclosed {
                    Some(e) => e.advice.clone(),
                    None => o.finding.suggested_fix.unwrap_or_default(),
                },
                enclosed: o.enclosed,
                message: o.finding.message,
                id: o.finding.id,
            }
        })
        .collect()
}

impl State {
    fn compute(p: &Project, only: Option<&[String]>) -> State {
        let (mut before, mut after) = (vec![], vec![]);
        let one = |kind, step| Wide {
            kind,
            count: 1,
            step,
        };
        let outlined = p.pcb.board.outline.len() >= 3;
        if !outlined {
            before.push(one("no_board_outline", flow::outline_step(p)));
        }
        if p.pcb.footprints.is_empty() {
            let why = "there is no part on the board";
            let step = Step::new("sync", "SyncSchematicToPcb", json!({}), why);
            before.push(one("no_parts", step));
        }
        let stale = placement::stale_pad_nets(p, &netlist::build(p));
        if let Some(f) = stale.first() {
            let why = format!("{} ({}); {} part(s) in all", f.message, f.id, stale.len());
            before.push(Wide {
                kind: "board_differs_from_schematic",
                count: stale.len(),
                step: Step::new("sync", "SyncSchematicToPcb", json!({}), why),
            });
        }
        let mut defects = off_board(p);
        let (found, unknown) = placement::overlaps(p);
        defects.extend(overlaps(found, p));
        if outlined {
            let step = flow::stackup_step(p);
            after.extend(step.map(|s| one("no_plane_layer", s)));
        }
        for step in flow::missing_data(p, only) {
            let batch = step.arguments["commands"].as_array().map(Vec::len);
            after.push(Wide {
                kind: match batch {
                    Some(_) => "net_data_missing",
                    None => "fast_pair_not_declared",
                },
                count: batch.unwrap_or(1),
                step,
            });
        }
        State {
            before,
            defects,
            after,
            unknown,
        }
    }

    /// The state of `p`, kept for the last few projects and net lists it was asked about.
    fn of(p: &Project, only: Option<&[String]>) -> Arc<State> {
        static LAST: Mutex<Vec<(String, Arc<State>)>> = Mutex::new(Vec::new());
        let key = format!("{} {}", project_hash(p), json!(only));
        if let Ok(last) = LAST.lock() {
            if let Some((_, state)) = last.iter().find(|(k, _)| *k == key) {
                return state.clone();
            }
        }
        let state = Arc::new(State::compute(p, only));
        if let Ok(mut last) = LAST.lock() {
            last.truncate(KEPT - 1);
            last.insert(0, (key, state.clone()));
        }
        state
    }
}

/// The routing waivers a person recorded for this project, oldest first.
fn recorded(dir: Option<&Path>, p: &Project) -> Vec<Value> {
    let Some(dir) = dir else { return vec![] };
    let mut all = read_jsonl(&dir.join(FLOW_DIR).join(WAIVERS));
    all.retain(|w| {
        let by = w["approved_by"].as_str().unwrap_or("");
        w["gate"] == json!(ROUTING) && w["project_id"] == json!(p.id) && by.starts_with("human:")
    });
    all
}

/// Identifies the parts of a finding as they stand: footprint, place, turn and side. A waiver
/// holds for exactly this.
fn geometry(p: &Project, d: &Defect) -> String {
    let parts: Vec<Value> = d
        .parts
        .iter()
        .filter_map(|id| p.pcb.footprints.get(id))
        .map(|f| {
            let def = p.library.get(&f.component_id).map(|d| &d.footprint);
            json!([f.id, f.position, f.rotation, f.side, def])
        })
        .collect();
    let board = (d.kind == Kind::OffBoard).then(|| p.pcb.board.outline_path());
    fingerprint(&json!([d.id, board, parts]))[..16].to_string()
}

/// The gate on one state of the project, with what a person waived.
pub(crate) struct Gate<'a> {
    p: &'a Project,
    state: Arc<State>,
    /// The waiver of each waived finding.
    waived: BTreeMap<String, Value>,
}

impl<'a> Gate<'a> {
    pub(crate) fn of(p: &'a Project, dir: Option<&Path>, only: Option<&[String]>) -> Gate<'a> {
        let state = State::of(p, only);
        let mut waived = BTreeMap::new();
        for w in recorded(dir, p) {
            let id = w["finding"].as_str().unwrap_or("");
            let Some(d) = state.defects.iter().find(|d| d.id == id) else {
                continue;
            };
            if w["geometry"] == json!(geometry(p, d)) {
                waived.insert(d.id.clone(), w);
            }
        }
        Gate { p, state, waived }
    }

    fn open(&self) -> Vec<&Defect> {
        let open = |d: &&Defect| !self.waived.contains_key(&d.id);
        self.state.defects.iter().filter(open).collect()
    }

    fn of_kind(&self, kind: Kind) -> Vec<&Defect> {
        let mut open = self.open();
        open.retain(|d| d.kind == kind);
        open
    }

    fn name(&self, id: &str) -> String {
        let part = self.p.pcb.footprints.get(id);
        part.map_or(id.to_string(), |f| f.refdes.clone())
    }

    /// The call that goes on from the open findings of one kind. `last`: the command before.
    fn defect_step(&self, kind: Kind, last: &str) -> Option<Step> {
        let open = self.of_kind(kind);
        let first = open.first()?;
        let id = &first.mover;
        let total = open.len();
        Some(match kind {
            Kind::OffBoard => {
                let names: Vec<String> = open.iter().flat_map(|d| d.refs.clone()).collect();
                let why = format!(
                    "{total} part(s) are not on the board: {}",
                    flow::listed(&names)
                );
                if total == self.p.pcb.footprints.len() {
                    Step::new("placement", "AutoPlace", json!({}), why)
                } else if last != "AutoPlace" {
                    let args = json!({"only_unplaced": true});
                    Step::new("placement", "AutoPlace", args, why)
                } else {
                    let why = format!("{why}. AutoPlace found no room for them: move {} yourself, enlarge the board with SetBoardOutline, or allow passives below with AutoPlace {{\"bottom_passives\":true}}", names[0]);
                    flow::move_step("placement", id, why)
                }
            }
            Kind::Overlap => {
                let why = format!(
                    "{} ({}); {total} overlap(s) in all. {}",
                    first.message, first.id, first.advice
                );
                flow::move_step("placement", id, why)
            }
            Kind::Enclosing => {
                let mut per: BTreeMap<&Id, usize> = BTreeMap::new();
                for e in open.iter().filter_map(|d| d.enclosed.as_ref()) {
                    *per.entry(&e.outer).or_default() += 1;
                }
                let (outer, _) = per.iter().max_by_key(|(_, n)| **n)?;
                let of = |d: &&&Defect| d.enclosed.as_ref().is_some_and(|e| e.outer == **outer);
                let shown = open.iter().find(of)?;
                let names: Vec<String> = per
                    .iter()
                    .map(|(id, n)| format!("{} with {n}", self.name(id)))
                    .collect();
                let why = format!(
                    "{} ({}); {total} part(s) stand inside the courtyard of another one ({}). {}",
                    shown.message,
                    shown.id,
                    flow::listed(&names),
                    shown.advice
                );
                flow::shape_step(self.p, "placement", shown.enclosed.as_ref()?, why)?
            }
        })
    }

    /// The first placement finding nobody waived, as the call that goes on from there.
    pub(crate) fn placement_step(&self, last: &str) -> Option<Step> {
        Kind::ALL.iter().find_map(|k| self.defect_step(*k, last))
    }

    fn wide(&self) -> Vec<&Wide> {
        let all = self.state.before.iter().chain(&self.state.after);
        all.collect()
    }

    /// One step for each kind of thing that holds the router, first thing first.
    pub(crate) fn steps(&self) -> Vec<Step> {
        let wide = |all: &[Wide]| all.iter().map(|w| w.step.clone()).collect::<Vec<_>>();
        let mut out = wide(&self.state.before);
        out.extend(Kind::ALL.iter().filter_map(|k| self.defect_step(*k, "")));
        out.extend(wide(&self.state.after));
        out
    }

    /// Everything that holds the router, grouped by kind, with counts and the first instances.
    fn blockers(&self) -> Vec<Value> {
        let mut out: Vec<Value> = vec![];
        for w in self.wide() {
            let same = out.iter_mut().find(|g| g["kind"] == json!(w.kind));
            if let Some(g) = same {
                g["count"] = json!(g["count"].as_u64().unwrap_or(0) + w.count as u64);
                if let Some(first) = g["first"].as_array_mut().filter(|a| a.len() < FIRST) {
                    first.push(json!({"message": w.step.why}));
                }
                continue;
            }
            out.push(json!({
                "kind": w.kind, "holds": "every net asked for", "count": w.count,
                "first": [{"message": w.step.why}], "fix": w.step.json(self.p),
            }));
        }
        for kind in Kind::ALL {
            let all: Vec<&Defect> = self
                .state
                .defects
                .iter()
                .filter(|d| d.kind == kind)
                .collect();
            if all.is_empty() {
                continue;
            }
            // Open ones first: a waived finding must not hide one that still holds.
            let (waived, open): (Vec<&Defect>, Vec<&Defect>) = all
                .iter()
                .copied()
                .partition(|d| self.waived.contains_key(&d.id));
            let nets: BTreeSet<&String> = open.iter().flat_map(|d| &d.nets).collect();
            let first: Vec<Value> = open
                .iter()
                .chain(&waived)
                .take(FIRST)
                .map(|d| {
                    json!({"id": d.id, "message": d.message, "parts": d.refs,
                           "waived_by": self.waived.get(&d.id).map(|w| w["approved_by"].clone())})
                })
                .collect();
            out.push(json!({
                "kind": kind.name(), "holds": "the nets on these parts, and the area",
                "count": all.len(), "waived_by_person": waived.len(), "nets_held": nets.len(),
                "first": first, "fix": self.defect_step(kind, "").map(|s| s.json(self.p)),
            }));
        }
        out
    }

    /// Nets and areas the open findings hold.
    fn hold(&self) -> RouteHold {
        let mut nets: BTreeSet<String> = BTreeSet::new();
        let mut areas = vec![];
        for d in self.open() {
            nets.extend(d.nets.iter().cloned());
            areas.extend(d.area.clone());
        }
        // A pair is routed as a pair or not at all.
        for pair in &self.p.constraints.diff_pairs {
            if nets.contains(&pair.positive) || nets.contains(&pair.negative) {
                nets.insert(pair.positive.clone());
                nets.insert(pair.negative.clone());
            }
        }
        RouteHold {
            nets: nets.into_iter().collect(),
            areas,
        }
    }

    /// How a person can accept an open finding.
    fn how_to_waive(&self) -> Option<String> {
        let open = self.open();
        let first = open.first()?;
        let outer = first.enclosed.as_ref().map(|e| &e.outer);
        let part = self.name(outer.unwrap_or(&first.mover));
        Some(format!(
            "a person can waive this with: eak gate waive {} \"<reason>\", or part:{part} for every placement finding of that part, typed in an interactive terminal. You cannot. A waiver lets the router go on; DRC and the release gate still report the finding, and it ends when one of the parts moves or changes",
            first.id
        ))
    }

    fn waivers_json(&self) -> Vec<Value> {
        self.waived
            .values()
            .map(|w| {
                json!({"finding": w["finding"], "message": w["message"], "reason": w["reason"],
                       "waived_by_person": w["approved_by"], "ts_ms": w["ts_ms"],
                       "revision": w["revision"]})
            })
            .collect()
    }

    /// The gate for the board as a whole, as `design_stage` shows it.
    pub(crate) fn json(&self) -> Value {
        let state = if !self.wide().is_empty() {
            "held"
        } else if !self.open().is_empty() {
            "held_in_part"
        } else if !self.waived.is_empty() {
            "waived_by_person"
        } else {
            "clear"
        };
        let steps: Vec<Value> = self.steps().iter().map(|s| s.json(self.p)).collect();
        let mut v = json!({
            "gate": ROUTING, "clear": state == "clear", "state": state, "blocked_by": steps,
            "blockers": self.blockers(), "waived_by_person": self.waivers_json(),
            "waiver": self.how_to_waive(),
        });
        if !self.state.unknown.is_empty() {
            let some: Vec<&String> = self.state.unknown.iter().take(FIRST).collect();
            v["not_judged"] = json!({"count": self.state.unknown.len(), "first": some});
        }
        if state == "held_in_part" {
            let hold = self.hold();
            v["nets_held"] = json!(hold.nets.iter().take(NETS).collect::<Vec<_>>());
            v["nets_held_total"] = json!(hold.nets.len());
            v["note"] = json!("AutoRoute routes the other nets and keeps out of the areas of these findings; name nets that are not held, or none");
        }
        v
    }

    fn refusal(&self, asked: &[String]) -> Fail {
        let steps = self.steps();
        let why: Vec<&str> = steps.iter().map(|s| s.why.as_str()).collect();
        let first = steps.first();
        let next = match first {
            Some(s) if s.tool == "describe_part" => "read the part with the call in `try` and correct its library courtyard as blocked_by says, or route nets that are not held",
            Some(s) if s.fill_in.is_empty() => "send the call in `try`, then route again",
            _ => "replace the values in <> in the call in `try`, send it, then route again",
        };
        let lead = match (self.wide().is_empty(), asked.is_empty()) {
            (false, _) => String::new(),
            (true, true) => "every net has a pad on a part with an open placement finding: ".into(),
            (true, false) => format!(
                "{} {} a pad on a part with an open placement finding: ",
                flow::listed(asked),
                if asked.len() == 1 { "has" } else { "have" }
            ),
        };
        let waiver = self.how_to_waive();
        let tail = waiver.as_ref().map_or("", |_| {
            "; a person can waive a placement finding (see details.waiver), you cannot"
        });
        Fail(
            ErrorCode::Precondition,
            format!("routing refused: {lead}{}{tail}", why.join("; ")),
            json!({"gate": ROUTING, "stage": "pcb", "blocked_by": why,
                   "blockers": self.blockers(), "next": next, "waiver": waiver,
                   "waived_by_person": self.waivers_json(),
                   "try": first.map(|s| s.call(self.p)),
                   "fill_in": first.map(|s| s.fill_in.clone())}),
        )
    }
}

/// What a command that lays copper asks of the gate.
struct Ask<'c> {
    /// The nets it lays copper for; `None` = every net.
    nets: Option<Vec<String>>,
    /// Where the command takes what is held back from it.
    slot: &'c mut Option<RouteHold>,
    dry: bool,
    /// All of it or nothing.
    whole: bool,
}

/// `None`: the command does not pass the gate. The test
/// `every_command_that_lays_copper_is_gated_or_exempt` holds the reason for each that lays copper.
fn ask<'c>(p: &Project, command: &'c mut Command) -> Option<Ask<'c>> {
    let ask = match command {
        Command::AutoRoute { nets, options } => Ask {
            nets: nets.clone().filter(|n| !n.is_empty()),
            whole: options.allow_partial == Some(false),
            dry: options.dry_run,
            slot: &mut options.hold,
        },
        Command::RouteDiffPair { pair, hold, .. } => Ask {
            nets: Some(vec![pair.clone()]),
            slot: hold,
            dry: false,
            whole: true,
        },
        // The members of a group get one common length: without one of them it is another length.
        Command::TuneLength {
            net, group, hold, ..
        } => {
            let named = |g: &&LengthGroupRule| Some(&g.name) == group.as_ref();
            let rule = p.constraints.length_groups.iter().find(named);
            let members = rule.into_iter().flat_map(|g| g.members());
            Ask {
                nets: Some(net.iter().chain(members).cloned().collect()),
                slot: hold,
                dry: false,
                whole: true,
            }
        }
        Command::ApplyFanout {
            footprint_id, hold, ..
        } => Ask {
            nets: Some(fanned_nets(p, footprint_id)),
            slot: hold,
            dry: false,
            whole: false,
        },
        _ => return None,
    };
    *ask.slot = None;
    // A part or group that does not exist: the command itself says so.
    let some = ask.nets.as_ref().is_none_or(|n| !n.is_empty());
    some.then_some(ask)
}

/// The nets a fan-out of this part lays copper for: those with another pad somewhere.
fn fanned_nets(p: &Project, part: &Id) -> Vec<String> {
    let Some(f) = p.pcb.footprints.get(part) else {
        return vec![];
    };
    let mut pads: BTreeMap<&String, usize> = BTreeMap::new();
    for net in p.pcb.footprints.values().flat_map(|f| f.pad_nets.values()) {
        *pads.entry(net).or_default() += 1;
    }
    let mut nets = nets_of(&[f]);
    nets.retain(|n| pads.get(n).is_some_and(|k| *k > 1));
    nets.into_iter().collect()
}

/// `ReplicateLayout` is judged where its parts will stand, and goes through whole or not at all.
fn admit_replica(p: &Project, dir: Option<&Path>, ask: &mut Replicate) -> Result<Value, Fail> {
    ask.hold = None;
    // No copper to lay, or something of its own is in the way: the command itself says so.
    let Some((placed, nets)) = eak_runtime::replicate::for_the_gate(p, ask) else {
        return Ok(Value::Null);
    };
    let gate = Gate::of(&placed, dir, Some(&nets));
    let hold = gate.hold();
    let all = !gate.wide().is_empty();
    let held: Vec<String> = nets
        .into_iter()
        .filter(|n| all || hold.nets.contains(n))
        .collect();
    if !held.is_empty() {
        return match ask.dry_run {
            true => Ok(json!({
                "a_run_now": "refused", "because": gate.blockers(), "waiver": gate.how_to_waive(),
                "note": "the routing gate would refuse to copy the copper until these are fixed; include [\"placement\"] alone is not held",
            })),
            false => Err(gate.refusal(&held)),
        };
    }
    let waived = !gate.waived.is_empty();
    let answer = match (gate.open().is_empty(), waived) {
        (true, false) => Value::Null,
        (true, true) => json!({"nets": [], "waived_by_person": gate.waivers_json()}),
        _ => json!({
            "nets": [], "areas_kept_clear": hold.areas.len(), "because": gate.blockers(),
            "waived_by_person": gate.waivers_json(), "waiver": gate.how_to_waive(),
        }),
    };
    if !hold.areas.is_empty() {
        ask.hold = Some(hold);
    }
    Ok(answer)
}

/// Let an automatic routing run through as far as the gate allows (also inside a batch): refuse
/// it when nothing it asks for may be routed, otherwise narrow the command to the rest of the
/// board. Returns what is held back, or null.
pub(crate) fn admit(p: &Project, dir: Option<&Path>, command: &mut Command) -> Result<Value, Fail> {
    if let Command::ReplicateLayout(ask) = command {
        return admit_replica(p, dir, ask);
    }
    if let Command::Batch { commands, .. } = command {
        let mut held = Value::Null;
        for c in commands {
            let h = admit(p, dir, c)?;
            if !h.is_null() {
                held = h;
            }
        }
        return Ok(held);
    }
    let Some(Ask {
        nets,
        slot,
        dry,
        whole,
    }) = ask(p, command)
    else {
        return Ok(Value::Null);
    };
    let only = nets.as_deref();
    // A pair is routed whole, whichever member the call names: the data of both is needed.
    let both = only.map(|nets| {
        let pairs = p.constraints.diff_pairs.iter();
        let named = pairs.filter(|d| nets.iter().any(|n| d.has(n)));
        let members = named.flat_map(|d| [d.positive.clone(), d.negative.clone()]);
        let mut all: Vec<String> = nets.iter().cloned().chain(members).collect();
        all.sort();
        all.dedup();
        all
    });
    let gate = Gate::of(p, dir, both.as_deref());
    // A dry run writes nothing, so it is answered in any case and says what a real one would meet.
    let stop = |asked: &[String]| match dry {
        true => Ok(json!({
            "a_run_now": "refused", "because": gate.blockers(), "waiver": gate.how_to_waive(),
            "note": "this dry run covers everything asked for; the routing gate would refuse the run itself until these are fixed",
        })),
        false => Err(gate.refusal(asked)),
    };
    if !gate.wide().is_empty() {
        return stop(only.unwrap_or_default());
    }
    if gate.open().is_empty() {
        return Ok(match gate.waived.is_empty() {
            true => Value::Null,
            false => json!({"nets": [], "waived_by_person": gate.waivers_json()}),
        });
    }
    let hold = gate.hold();
    let asked: BTreeSet<&String> = match only {
        Some(only) => only.iter().collect(),
        None => p
            .pcb
            .footprints
            .values()
            .flat_map(|f| f.pad_nets.values())
            .collect(),
    };
    let (held, left): (Vec<&String>, Vec<&String>) =
        asked.into_iter().partition(|n| hold.nets.contains(n));
    if left.is_empty() {
        return stop(only.unwrap_or_default());
    }
    // All or nothing was asked for, and a part of it is held.
    if whole && !held.is_empty() {
        let held: Vec<String> = held.into_iter().cloned().collect();
        return stop(&held);
    }
    let answer = json!({
        "nets": held.iter().take(NETS).collect::<Vec<_>>(),
        "nets_total": held.len(),
        "areas_kept_clear": hold.areas.len(),
        "because": gate.blockers(),
        "waived_by_person": gate.waivers_json(),
        "waiver": gate.how_to_waive(),
        "note": "these nets were not routed and no track or via was laid in the areas of these findings. The routing gate stays closed for them until the findings are fixed",
    });
    *slot = Some(hold);
    Ok(answer)
}

/// Every routing waiver a person recorded for this project, for gate reports and the release
/// manifest. A waiver whose finding is gone or whose parts changed is listed as not active.
pub(crate) fn waivers(dir: Option<&Path>, p: &Project) -> Vec<GateWaiver> {
    let all = recorded(dir, p);
    if all.is_empty() {
        return vec![];
    }
    let gate = Gate::of(p, dir, None);
    let text = |w: &Value, key: &str| w[key].as_str().unwrap_or("").to_string();
    all.iter()
        .map(|w| {
            let id = text(w, "finding");
            let now = gate.waived.get(&id);
            GateWaiver {
                gate: ROUTING.into(),
                active: now.is_some_and(|n| n["geometry"] == w["geometry"]),
                finding: id,
                message: text(w, "message"),
                reason: text(w, "reason"),
                waived_by_person: text(w, "approved_by"),
                ts_ms: w["ts_ms"].as_u64().unwrap_or(0),
                revision: w["revision"].as_u64().unwrap_or(0),
            }
        })
        .collect()
}

/// Whether the argument of `eak gate waive` names placement findings rather than a fingerprint.
pub(crate) fn names_findings(what: &str) -> bool {
    ["DRC-", OFF_BOARD, "part:"]
        .iter()
        .any(|k| what.starts_with(k))
}

/// The open findings `what` names: ids separated by commas, or `part:R1`.
fn chosen<'a>(gate: &'a Gate, what: &str) -> Result<Vec<&'a Defect>, String> {
    if let Some(part) = what.strip_prefix("part:") {
        let mut found = gate.open();
        found.retain(|d| d.refs.iter().any(|r| r == part));
        return match found.is_empty() {
            true => Err(format!("no open placement finding names {part}")),
            false => Ok(found),
        };
    }
    let open = gate.open();
    what.split(',')
        .map(|id| {
            let found = open.iter().find(|d| d.id == id.trim());
            found.copied().ok_or_else(|| {
                format!("{id} does not hold the routing gate now, or is waived already; run `eak stage` and look again")
            })
        })
        .collect()
}

/// Record a person's decision about the findings `what` names. One line for each finding, bound to
/// the geometry they have now.
fn waive(dir: &Path, p: &Project, what: &str, reason: &str, who: &str) -> Result<usize, String> {
    let gate = Gate::of(p, Some(dir), None);
    let found = chosen(&gate, what)?;
    for d in &found {
        let line = json!({
            "ts_ms": store::now_ms() as u64,
            "gate": ROUTING,
            "finding": d.id,
            "geometry": geometry(p, d),
            "message": d.message,
            "project_id": p.id,
            "revision": p.revision,
            "reason": reason,
            "approved_by": who,
            "via": "eak gate waive (interactive terminal)",
        });
        append_jsonl(&dir.join(FLOW_DIR).join(WAIVERS), &line).map_err(|Fail(_, m, _)| m)?;
    }
    Ok(found.len())
}

/// `eak gate waive <FINDING[,FINDING...]|part:REF> <REASON>`, after the terminal check of
/// [`crate::stage::waive_cli`]. It reads the last saved revision, so it also works while the app has
/// the project open. Returns the process exit code.
pub(crate) fn waive_cli(ctx: &CallContext, dir: &Path, what: &str, reason: &str) -> i32 {
    let fail = |m: String| {
        eprintln!("eak gate waive: {m}");
        1
    };
    let p = match store::read_project(dir) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if ctx.project.id.as_ref().is_some_and(|id| *id != p.id) {
        return fail("the folder holds another project".into());
    }
    let gate = Gate::of(&p, Some(dir), None);
    let found = match chosen(&gate, what) {
        Ok(found) => found,
        Err(e) => return fail(e),
    };
    println!("Placement findings at revision {}:", p.revision);
    for d in &found {
        println!("  {}: {}", d.id, d.message);
    }
    println!("This records YOUR decision that the router may go on in spite of them. DRC and the release gate still report them. The waiver ends when one of the parts moves or changes.");
    let who = match crate::person::confirmed("gate waive", &format!("waive {what}")) {
        Ok(who) => who,
        Err(code) => return code,
    };
    match waive(dir, &p, what, reason, &who) {
        Ok(n) => {
            println!("waived {n} finding(s)");
            0
        }
        Err(e) => fail(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proposal::ApplyMode;
    use crate::tools::handle;
    use eak_core::{BodyCavity, CourtyardLoop, CourtyardRegion, Point, Track, Zone};
    use eak_runtime::{Actor, CommandRequest, Engine};
    use std::io::Write;
    use std::time::Instant;

    const MM: i64 = 1_000_000;

    /// A two-pin part of the test board: designator, library part, place in mm, its two nets.
    type Part<'a> = (&'a str, &'a str, f64, f64, [&'a str; 2]);

    /// One resistor with both pins labelled, on the schematic and on a 60 x 40 mm board.
    fn seed() -> Project {
        let mut e = Engine::in_memory(Project::new("gate"));
        let mut run = |c: Value| {
            let command: Command = serde_json::from_value(c).unwrap();
            let r = e.execute(CommandRequest {
                expected_revision: e.project().revision,
                actor: Actor::human(),
                command,
                approval: None,
            });
            assert!(r.accepted, "{r:?}");
            r.created
        };
        let at = json!({"x": 101_600_000, "y": 101_600_000});
        let made = run(json!({"type": "PlaceSymbol", "component_id": "R_0603", "position": at}));
        for (pin, net) in [("1", "PIN1"), ("2", "PIN2")] {
            run(json!({"type": "LabelPin", "symbol_id": made[0], "pin": pin, "name": net}));
        }
        let (x, y) = (60 * MM, 40 * MM);
        run(json!({"type": "SetBoardOutline", "points": [
            {"x": 0, "y": 0}, {"x": x, "y": 0}, {"x": x, "y": y}, {"x": 0, "y": y}]}));
        run(json!({"type": "SyncSchematicToPcb"}));
        e.project().clone()
    }

    /// The seed board with these parts instead: every part is a copy of the seed resistor, with
    /// its wires and labels, so the board follows the schematic. `FRAME` is the same part with a
    /// 20 x 20 mm courtyard and its pads at the left and right wall.
    fn board(parts: &[Part]) -> Project {
        let mut p = seed();
        let sch = p.schematic.clone();
        let symbol = sch.symbols.values().next().unwrap().clone();
        let footprint = p.pcb.footprints.values().next().unwrap().clone();
        let mut frame = p.library["R_0603"].clone();
        frame.id = "FRAME".into();
        frame.footprint.courtyard_half_w = 10 * MM;
        frame.footprint.courtyard_half_h = 10 * MM;
        for pad in &mut frame.footprint.pads {
            pad.position.x = 9 * MM * pad.position.x.signum();
        }
        p.library.insert("FRAME".into(), frame);
        p.schematic.symbols.clear();
        p.schematic.labels.clear();
        p.schematic.wires.clear();
        p.pcb.footprints.clear();
        for (i, (refdes, component, x, y, nets)) in parts.iter().enumerate() {
            let by = Point::new((i as i64 % 40) * 25_400_000, (i as i64 / 40) * 25_400_000);
            let mut s = symbol.clone();
            s.id = format!("sym_{i}");
            s.refdes = refdes.to_string();
            s.component_id = component.to_string();
            s.position = s.position.plus(by);
            let symbol_id = s.id.clone();
            p.schematic.symbols.insert(s.id.clone(), s);
            let net = |name: &str| match name {
                "PIN1" => nets[0].to_string(),
                _ => nets[1].to_string(),
            };
            for (k, l) in sch.labels.values().enumerate() {
                let mut l = l.clone();
                l.id = format!("lbl_{i}_{k}");
                l.position = l.position.plus(by);
                l.name = net(&l.name);
                p.schematic.labels.insert(l.id.clone(), l);
            }
            for (k, w) in sch.wires.values().enumerate() {
                let mut w = w.clone();
                w.id = format!("wire_{i}_{k}");
                w.a = w.a.plus(by);
                w.b = w.b.plus(by);
                p.schematic.wires.insert(w.id.clone(), w);
            }
            let mut f = footprint.clone();
            f.id = format!("fp_{i}");
            f.symbol_id = symbol_id;
            f.refdes = refdes.to_string();
            f.component_id = component.to_string();
            f.position = Point::mm(*x, *y);
            for v in f.pad_nets.values_mut() {
                *v = net(v);
            }
            p.pcb.footprints.insert(f.id.clone(), f);
        }
        p
    }

    /// R1 and R2 overlap in one corner; R3 and R4 stand elsewhere and share the net FAR.
    fn overlap_in_a_corner() -> Project {
        board(&[
            ("R1", "R_0603", 8.0, 8.0, ["NEAR", "SA"]),
            ("R2", "R_0603", 8.5, 8.0, ["NEAR", "SB"]),
            ("R3", "R_0603", 35.0, 25.0, ["FAR", "SC"]),
            ("R4", "R_0603", 50.0, 25.0, ["SD", "FAR"]),
        ])
    }

    /// Four resistors inside a frame, and two outside.
    fn framed() -> Project {
        board(&[
            ("SH1", "FRAME", 15.0, 20.0, ["SHIELD", "SX"]),
            ("R1", "R_0603", 11.0, 16.0, ["IN1", "S1"]),
            ("R2", "R_0603", 19.0, 16.0, ["IN1", "S2"]),
            ("R3", "R_0603", 11.0, 24.0, ["IN2", "S3"]),
            ("R4", "R_0603", 19.0, 24.0, ["IN2", "S4"]),
            ("R5", "R_0603", 40.0, 20.0, ["FAR", "S5"]),
            ("R6", "R_0603", 52.0, 20.0, ["S6", "FAR"]),
        ])
    }

    fn call(e: &mut Engine, tool: &str, mut args: Value) -> Value {
        let mut ctx = CallContext::from_env();
        ctx.project = Default::default();
        ctx.apply_mode = ApplyMode::Apply;
        args["expected_revision"] = json!(e.project().revision);
        handle(e, &ctx, "direct", tool, &args)
    }

    fn routed(e: &Engine, net: &str) -> bool {
        e.project().pcb.tracks.values().any(|t| t.net == net)
    }

    /// Regression: one courtyard overlap refused every net of the board, whatever was asked for.
    #[test]
    fn an_overlap_in_one_corner_leaves_the_other_nets_routable() {
        let p = overlap_in_a_corner();
        let mut e = Engine::in_memory(p.clone());
        let r = call(&mut e, "AutoRoute", json!({"nets": ["FAR"]}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(routed(&e, "FAR"));
        // The answer names the defect, and holds none of the nets asked for.
        let held = &r["result"]["held"];
        assert_eq!(held["nets_total"], 0, "{held}");
        assert_eq!(held["because"][0]["kind"], "courtyard_overlap", "{held}");
        assert_eq!(held["because"][0]["first"][0]["parts"], json!(["R1", "R2"]));

        // Without a list the held nets stay open and are named.
        let mut e = Engine::in_memory(p);
        let r = call(&mut e, "AutoRoute", json!({}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(routed(&e, "FAR") && !routed(&e, "NEAR"));
        let nets = r["result"]["held"]["nets"].as_array().unwrap();
        assert!(nets.contains(&json!("NEAR")), "{nets:?}");
        // The board as a whole is not clear, and DRC reports the overlap as before.
        let gate = Gate::of(e.project(), None, None).json();
        assert_eq!(gate["clear"], false, "{gate}");
        assert_eq!(gate["state"], "held_in_part", "{gate}");
        let drc = eak_validation::drc::run(e.project());
        let found = drc.findings.iter().filter(|f| f.rule_id == "DRC-007");
        assert_eq!(found.count(), 1);
    }

    #[test]
    fn a_net_on_an_offending_part_is_held() {
        let mut e = Engine::in_memory(overlap_in_a_corner());
        let before = e.project().revision;
        let r = call(&mut e, "AutoRoute", json!({"nets": ["NEAR"]}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        let d = &r["error"]["details"];
        assert_eq!(d["gate"], "routing");
        assert_eq!(d["try"]["tool"], "MoveFootprint", "{d}");
        assert!(d["waiver"].as_str().unwrap().contains("You cannot"), "{d}");
        assert_eq!(e.project().revision, before);
        // All or nothing: one held net refuses the run, and is named.
        let whole = json!({"nets": ["NEAR", "FAR"], "allow_partial": false});
        let r = call(&mut e, "AutoRoute", whole);
        let m = r["error"]["message"].as_str().unwrap();
        assert!(m.contains("NEAR has a pad"), "{m}");
        assert_eq!(e.project().revision, before);
        // In a batch too, and a hold the caller sends along does not count.
        let batch = json!({"commands": [
            {"type": "AutoRoute", "nets": ["FAR"]}, {"type": "AutoRoute", "nets": ["NEAR"]}]});
        let r = call(&mut e, "Batch", batch);
        assert_eq!(r["error"]["details"]["gate"], "routing", "{r}");
        let r = call(
            &mut e,
            "AutoRoute",
            json!({"nets": ["FAR"], "hold": {"nets": [], "areas": []}}),
        );
        assert_eq!(r["error"]["code"], "invalid_arguments", "{r}");
    }

    /// Both members of a pair are held when one of them is.
    #[test]
    fn a_pair_is_held_as_a_whole() {
        let mut p = overlap_in_a_corner();
        let rule = json!({"positive": "SA", "negative": "SC"});
        let rule = serde_json::from_value(rule).unwrap();
        p.constraints.diff_pairs.push(rule);
        let hold = Gate::of(&p, None, None).hold();
        assert!(hold.nets.contains(&"SC".to_string()), "{:?}", hold.nets);
        assert!(!hold.nets.contains(&"FAR".to_string()));
        // The command that routes a pair waits too, whichever member it names. A pair elsewhere
        // goes on, with the area of the finding kept clear.
        let rule = json!({"positive": "FAR", "negative": "SD"});
        let rule = serde_json::from_value(rule).unwrap();
        p.constraints.diff_pairs.push(rule);
        let mut e = Engine::in_memory(p.clone());
        let r = call(&mut e, "RouteDiffPair", json!({"pair": "SC"}));
        assert_eq!(r["error"]["details"]["gate"], "routing", "{r}");
        let far = json!({"type": "RouteDiffPair", "pair": "FAR"});
        let mut far: Command = serde_json::from_value(far).unwrap();
        assert!(admit(&p, None, &mut far).is_ok());
        let Command::RouteDiffPair { hold, .. } = far else {
            unreachable!()
        };
        assert_eq!(hold.unwrap().areas.len(), 1);
        // A supply on one member without its data holds the call that names the other one.
        let mut p = board(&[
            ("R1", "R_0603", 8.0, 8.0, ["+5V", "SA"]),
            ("R2", "R_0603", 30.0, 8.0, ["+5V", "SA"]),
        ]);
        let rule = json!({"positive": "SA", "negative": "+5V"});
        let rule = serde_json::from_value(rule).unwrap();
        p.constraints.diff_pairs.push(rule);
        let kinds = |nets: &[&str]| {
            let c = json!({"type": "AutoRoute", "nets": nets});
            let mut c: Command = serde_json::from_value(c).unwrap();
            let Err(Fail(_, message, _)) = admit(&p, None, &mut c) else {
                return String::new();
            };
            message
        };
        assert!(kinds(&["SA"]).contains("+5V"), "{}", kinds(&["SA"]));
    }

    /// What a command does to the copper that connects pads.
    enum Copper {
        /// It passes the routing gate.
        Gated,
        /// It lays or reshapes copper and does not pass the gate, for this reason.
        Exempt(&'static str),
        /// It lays none; it may remove some.
        None,
    }

    /// Every command, without a wildcard: a new one does not compile until somebody decides.
    fn copper(c: &Command) -> Copper {
        use Command::*;
        const BY_HAND: &str = "one object at coordinates the caller gives. It is how a finding is \
            repaired and how a session file is imported, nothing is chosen for the caller, and \
            DRC and the release gate judge the result";
        const POUR: &str = "ADR-0122: planes and pours do not pass this gate; a pour is filled \
            again when a part moves";
        match c {
            AutoRoute { .. }
            | RouteDiffPair { .. }
            | TuneLength { .. }
            | ApplyFanout { .. }
            | ReplicateLayout(_) => Copper::Gated,
            AddTrack { .. }
            | AddVia { .. }
            | AddTracks { .. }
            | AddVias { .. }
            | MoveTrack { .. }
            | EditTrack { .. }
            | MoveVia { .. } => Copper::Exempt(BY_HAND),
            AddZone { .. } | EditZone { .. } | StitchZones { .. } => Copper::Exempt(POUR),
            Batch { .. } => Copper::Exempt("each command in it is judged by itself"),
            SetProjectName { .. }
            | AddRequirement { .. }
            | SetProjectProperty { .. }
            | SetRequirementField { .. }
            | ClearRequirementField { .. }
            | ResolveRequirementConflict { .. }
            | ClassifyDomain
            | UpsertRequirementItem { .. }
            | DeleteRequirementItem { .. }
            | ImportLibraryComponent { .. }
            | UpsertComponentDefinition { .. }
            | SetComponentProperties { .. }
            | AssignComponentFootprint { .. }
            | SetPadExpansion { .. }
            | AddSheet { .. }
            | RenameSheet { .. }
            | DeleteSheet { .. }
            | ReorderSheets { .. }
            | TidySheet { .. }
            | AddCircuitBlock { .. }
            | LayoutSchematic { .. }
            | PlaceSymbol { .. }
            | MoveSymbol { .. }
            | RotateSymbol { .. }
            | FlipSymbol { .. }
            | SetSymbolValue { .. }
            | SetPinUse { .. }
            | SetConverterOutput { .. }
            | SetRefdes { .. }
            | DeleteSymbol { .. }
            | AddWire { .. }
            | DeleteWire { .. }
            | MoveWire { .. }
            | ConnectPins { .. }
            | AddNetLabel { .. }
            | LabelPin { .. }
            | SetNetLabelScope { .. }
            | SetNetLabelKind { .. }
            | SetPowerPortStyle { .. }
            | SetFieldVisibility { .. }
            | SetNetLabelOrientation { .. }
            | SetFieldPlacement { .. }
            | SetServedPin { .. }
            | AddBus { .. }
            | MoveBus { .. }
            | DeleteBus { .. }
            | AddBusEntry { .. }
            | MoveBusEntry { .. }
            | DeleteBusEntry { .. }
            | AddSheetGraphic { .. }
            | MoveSheetGraphic { .. }
            | DeleteSheetGraphic { .. }
            | SetSheetFormat { .. }
            | SetSheetSize { .. }
            | DeleteNetLabel { .. }
            | MoveNetLabel { .. }
            | RenameNetLabel { .. }
            | Group { .. }
            | Ungroup { .. }
            | SetNoConnect { .. }
            | DeleteNoConnect { .. }
            | Annotate { .. }
            | SetBoardOutline { .. }
            | SetStackup { .. }
            | SetLayerCount { .. }
            | SyncSchematicToPcb
            | SyncSchematicToPcbSelected { .. }
            | MoveFootprint { .. }
            | MoveFootprints { .. }
            | SetFootprintLocked { .. }
            | DeleteTrack { .. }
            | DeleteVia { .. }
            | DeleteZone { .. }
            | DeleteFootprint { .. }
            | AddRegion { .. }
            | DeleteRegion { .. }
            | UpsertFloorZone { .. }
            | DeleteFloorZone { .. }
            | SetCourtyardFillLimit { .. }
            | AddPcbText { .. }
            | MovePcbText { .. }
            | EditPcbText { .. }
            | DeletePcbText { .. }
            | AddDimension { .. }
            | DeleteDimension { .. }
            | AddBoardCutout { .. }
            | DeleteBoardCutout { .. }
            | SetOutlineArc { .. }
            | AutoPlace { .. }
            | ClearRouting { .. }
            | SetDesignRules { .. }
            | UpsertNetClass { .. }
            | SetNetCurrent { .. }
            | SetPinCurrent { .. }
            | SetNetVoltage { .. }
            | SetRuleConfig { .. }
            | SetClearanceCell { .. }
            | SetNetPairClearance { .. }
            | SetIsolationDomain { .. }
            | SetIsolationBarrier { .. }
            | SetDiffPair { .. }
            | DeleteDiffPair { .. }
            | SetLengthGroup { .. }
            | DeleteLengthGroup { .. }
            | SetViaSpans { .. }
            | SetEngineeringInputs { .. }
            | SetManufacturing { .. }
            | SetRoutingOptions { .. } => Copper::None,
        }
    }

    /// Regression: `ApplyFanout` and `TuneLength` laid copper past the gate.
    #[test]
    fn every_command_that_lays_copper_is_gated_or_exempt() {
        // No outline: nothing that passes the gate goes through.
        let mut p = overlap_in_a_corner();
        p.pcb.board.outline.clear();
        let t = json!({"id": "t1", "layer": "top", "width": 250_000, "net": "NEAR",
            "a": {"x": 0, "y": 0}, "b": {"x": MM, "y": 0}});
        p.pcb
            .tracks
            .insert("t1".into(), serde_json::from_value(t).unwrap());
        let mut gated = vec![];
        for mut c in eak_intelligence::tools::commands::command_samples() {
            let name = c.name();
            match &mut c {
                Command::AutoRoute { options, .. } => options.dry_run = false,
                Command::ApplyFanout { footprint_id, .. } => *footprint_id = "fp_0".into(),
                // R3 like R1, where it stands; the track below is what there is to copy.
                Command::ReplicateLayout(ask) => {
                    let args = json!({"from": {"parts": ["R1"]}, "to": {"parts": ["R3"]},
                        "anchor": {"part": "R3"}});
                    **ask = serde_json::from_value(args).unwrap();
                }
                _ => {}
            }
            let refused = admit(&p, None, &mut c).is_err();
            match copper(&c) {
                Copper::Gated => {
                    assert!(refused, "{name} lays copper and does not pass the gate");
                    gated.push(name);
                }
                Copper::Exempt(why) => assert!(!refused && !why.is_empty(), "{name}"),
                Copper::None => assert!(!refused, "{name} lays no copper and is held"),
            }
        }
        assert_eq!(gated.len(), 5, "{gated:?}");
    }

    #[test]
    fn a_fan_out_and_a_length_are_held_like_a_route() {
        let mut p = board(&[
            ("R1", "R_0603", 8.0, 8.0, ["NEAR", "SA"]),
            ("R2", "R_0603", 8.5, 8.0, ["NEAR", "SB"]),
            ("R3", "R_0603", 35.0, 25.0, ["FAR", "SC"]),
            ("R4", "R_0603", 50.0, 25.0, ["SD", "FAR"]),
            ("R5", "R_0603", 35.0, 34.0, ["NEAR", "FAR"]),
        ]);
        let rule = json!({"name": "BUS", "nets": ["FAR", "NEAR"], "tolerance": 100_000});
        let rule = serde_json::from_value(rule).unwrap();
        p.constraints.length_groups.push(rule);
        let command = |c: Value| -> Command { serde_json::from_value(c).unwrap() };
        let fan = |part: &str| command(json!({"type": "ApplyFanout", "footprint_id": part}));
        let tune = |net: &str| {
            let to = json!({"type": "TuneLength", "net": net, "target": 30 * MM, "tolerance": MM});
            command(to)
        };
        let group = || command(json!({"type": "TuneLength", "group": "BUS"}));

        // The nets of the overlapping parts wait, and a group waits for its held member.
        for mut c in [fan("fp_0"), tune("NEAR"), group()] {
            let Err(Fail(_, why, details)) = admit(&p, None, &mut c) else {
                panic!("{c:?} went through");
            };
            assert!(why.contains("NEAR has a pad"), "{why}");
            assert!(details["waiver"].is_string(), "{details}");
        }
        // Copper elsewhere goes on, and keeps out of the area.
        for mut c in [fan("fp_2"), tune("FAR")] {
            let Ok(held) = admit(&p, None, &mut c) else {
                panic!("{c:?} was refused");
            };
            assert_eq!(held["nets_total"], 0, "{held}");
            assert_eq!(held["areas_kept_clear"], 1, "{held}");
            let sent = serde_json::to_value(&c).unwrap();
            assert_eq!(sent["hold"]["areas"].as_array().unwrap().len(), 1, "{sent}");
        }
        // A part with both kinds of nets is fanned out in part, and the answer names the rest.
        let mut c = fan("fp_4");
        let held = admit(&p, None, &mut c).unwrap_or(Value::Null);
        assert_eq!(held["nets"], json!(["NEAR"]), "{held}");
        // In a batch too, and a hold the caller sends along is thrown away.
        let mut forged = serde_json::to_value(tune("NEAR")).unwrap();
        forged["hold"] = json!({"nets": [], "areas": []});
        let mut batch = command(json!({"type": "Batch", "commands": [forged]}));
        assert!(admit(&p, None, &mut batch).is_err());
        // Something that does not exist is for the command to refuse.
        for mut c in [
            fan("nothing"),
            command(json!({"type": "TuneLength", "group": "X"})),
        ] {
            assert!(matches!(admit(&p, None, &mut c), Ok(Value::Null)));
        }

        // A person's waiver counts here as well.
        let dir = std::env::temp_dir().join(format!("eak-gate-{}", uuid::Uuid::new_v4().simple()));
        assert_eq!(waive(&dir, &p, "part:R1", "seen", "human:reviewer"), Ok(1));
        for mut c in [fan("fp_0"), tune("NEAR"), group()] {
            let held = admit(&p, Some(&dir), &mut c).unwrap_or(Value::Null);
            let by = &held["waived_by_person"][0]["waived_by_person"];
            assert_eq!(by, "human:reviewer", "{held}");
        }
        let _ = std::fs::remove_dir_all(&dir);

        // Through the tool: what was held is in the answer.
        let mut e = Engine::in_memory(overlap_in_a_corner());
        let r = call(&mut e, "AutoRoute", json!({"nets": ["FAR"]}));
        assert_eq!(r["ok"], true, "{r}");
        let longer = json!({"net": "FAR", "target": 25 * MM, "tolerance": MM});
        let r = call(&mut e, "TuneLength", longer);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["held"]["areas_kept_clear"], 1, "{r}");
        let longer = json!({"net": "NEAR", "target": 20 * MM, "tolerance": MM});
        let r = call(&mut e, "TuneLength", longer);
        assert_eq!(r["error"]["details"]["gate"], "routing", "{r}");
    }

    /// A copied channel is judged where its parts will stand, whole or not at all (ADR-0135).
    #[test]
    fn a_replicated_channel_passes_the_gate_whole_or_not_at_all() {
        let mut p = board(&[
            ("R1", "R_0603", 8.0, 8.0, ["NEAR", "SA"]),
            ("R2", "R_0603", 8.5, 8.0, ["NEAR", "SB"]),
            ("R3", "R_0603", 35.0, 25.0, ["FAR", "SC"]),
            ("R4", "R_0603", 50.0, 25.0, ["SD", "FAR"]),
            ("R5", "R_0603", 20.0, 30.0, ["NEAR", "SE"]),
            ("R6", "R_0603", 20.0, 35.0, ["OTHER", "SF"]),
        ]);
        let y = 25 * MM;
        let t = json!({"id": "t1", "layer": "top", "width": 250_000, "net": "FAR",
            "a": {"x": 34 * MM, "y": y}, "b": {"x": 30 * MM, "y": y}});
        p.pcb
            .tracks
            .insert("t1".into(), serde_json::from_value(t).unwrap());
        let copy = |to: &str, include: Value, dry: bool| -> Command {
            let c = json!({"type": "ReplicateLayout", "from": {"parts": ["R3"]},
                "to": {"parts": [to]}, "anchor": {"part": to}, "include": include, "dry_run": dry});
            serde_json::from_value(c).unwrap()
        };
        // R5 stands clear, but its net has a pad on an overlapping part.
        let Err(Fail(_, why, _)) = admit(&p, None, &mut copy("R5", Value::Null, false)) else {
            panic!("copper on a held net");
        };
        assert!(why.contains("NEAR has a pad"), "{why}");
        let held = admit(&p, None, &mut copy("R5", Value::Null, true)).unwrap_or(Value::Null);
        assert_eq!(held["a_run_now"], "refused", "{held}");
        // The parts alone are not held.
        let mut parts = copy("R5", json!(["placement"]), false);
        assert!(matches!(admit(&p, None, &mut parts), Ok(Value::Null)));
        // Another net goes through and keeps out of the area of the finding.
        let mut free = copy("R6", Value::Null, false);
        let held = admit(&p, None, &mut free).unwrap_or(Value::Null);
        assert_eq!(held["areas_kept_clear"], 1, "{held}");
        let sent = serde_json::to_value(&free).unwrap();
        assert_eq!(sent["hold"]["areas"].as_array().unwrap().len(), 1, "{sent}");

        // Through the tools: the plan, the dry run of its call, and the edit.
        let mut e = Engine::in_memory(p);
        let to = json!({"x": 25 * MM, "y": 35 * MM});
        let ask = json!({"from": {"parts": ["R3"]}, "to": {"parts": ["R6"]},
            "anchor": {"part": "R6", "position": to}});
        let plan = call(&mut e, "plan_replication", ask);
        assert_eq!(plan["result"]["mapping"], json!({"R3": "R6"}), "{plan}");
        assert_eq!(plan["result"]["ready"], true, "{plan}");
        let mut args = plan["result"]["call"]["arguments"].clone();
        args["dry_run"] = json!(true);
        let before = e.project().clone();
        let r = call(&mut e, "ReplicateLayout", args.clone());
        assert_eq!(r["result"]["replication"]["ready"], true, "{r}");
        assert_eq!(e.project(), &before);
        args["dry_run"] = json!(false);
        let r = call(&mut e, "ReplicateLayout", args);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["held"]["areas_kept_clear"], 1, "{r}");
        let mut parts = e.project().pcb.footprints.values();
        let at = parts.find(|f| f.refdes == "R6").unwrap().position;
        assert_eq!(at, Point::new(25 * MM, 35 * MM));
    }

    /// A net that has nothing to do with the overlap is routed around it, not through it.
    #[test]
    fn no_track_enters_the_area_of_a_finding() {
        let mut parts = vec![
            ("R1", "R_0603", 20.0, 20.0, ["SA", "SB"]),
            ("R2", "R_0603", 20.0, 21.2, ["SC", "SD"]),
            ("R3", "R_0603", 5.0, 20.6, ["SE", "FAR"]),
            ("R4", "R_0603", 40.0, 20.6, ["FAR", "SF"]),
        ];
        let mut e = Engine::in_memory(board(&parts));
        let gate = Gate::of(e.project(), None, None);
        let area = gate.hold().areas;
        assert_eq!(area.len(), 1);
        let area = Rect::from_points(&area[0].outline).unwrap();
        let r = call(
            &mut e,
            "AutoRoute",
            json!({"nets": ["FAR"], "layers": ["top"]}),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert!(routed(&e, "FAR"));
        for t in e.project().pcb.tracks.values() {
            for i in 0..=1000 {
                let at = |a: i64, b: i64| a + (b - a) * i / 1000;
                let q = Point::new(at(t.a.x, t.b.x), at(t.a.y, t.b.y));
                assert!(!area.contains(q), "{t:?} enters {area:?}");
            }
        }
        // Parts that no longer overlap hold nothing.
        parts[1].3 = 25.0;
        let p = board(&parts);
        assert!(Gate::of(&p, None, None).open().is_empty());
    }

    /// Regression: the part off the board hid the overlaps behind it.
    #[test]
    fn a_refusal_lists_every_blocker() {
        let mut parts = vec![
            ("J1", "R_0603", 200.0, 8.0, ["+5V", "SJ"]),
            ("R1", "R_0603", 8.0, 8.0, ["NEAR", "+5V"]),
            ("R2", "R_0603", 8.5, 8.0, ["NEAR", "SB"]),
            ("R3", "R_0603", 8.0, 8.5, ["SR", "SQ"]),
        ];
        let mut e = Engine::in_memory(board(&parts));
        let r = call(&mut e, "AutoRoute", json!({}));
        let d = &r["error"]["details"];
        let of = |kind: &str| {
            let all = d["blockers"].as_array().unwrap();
            let found = all.iter().find(|b| b["kind"] == json!(kind));
            found.unwrap_or_else(|| panic!("{kind} in {r}")).clone()
        };
        assert_eq!(of("part_off_board")["count"], 1);
        assert_eq!(of("part_off_board")["first"][0]["parts"], json!(["J1"]));
        assert_eq!(of("courtyard_overlap")["count"], 3);
        assert_eq!(of("net_data_missing")["holds"], "every net asked for");
        assert_eq!(d["blocked_by"].as_array().unwrap().len(), 3, "{d}");
        // The part off the board alone: only its nets wait.
        parts[2].2 = 20.0;
        parts[3].2 = 30.0;
        for part in &mut parts {
            part.4 = part.4.map(|n| if n == "+5V" { "SIG" } else { n });
        }
        let mut e = Engine::in_memory(board(&parts));
        let r = call(&mut e, "AutoRoute", json!({"nets": ["NEAR"]}));
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&mut e, "AutoRoute", json!({"nets": ["SIG"]}));
        assert_eq!(r["error"]["details"]["try"]["tool"], "AutoPlace", "{r}");
    }

    /// The call of a DRC-008 finding declares every open load of the net: with what the library
    /// knows filled in, the rest left open, and once filled in it settles the finding (ADR-0127).
    #[test]
    fn the_call_of_a_current_finding_declares_every_open_load() {
        let nets = ["+5V", "GND"];
        let mut p = board(&[
            ("J1", "SRC", 10.0, 20.0, nets),
            ("U1", "KNOWN", 40.0, 10.0, nets),
            ("U2", "OPEN", 40.0, 30.0, nets),
        ]);
        for (id, category) in [
            ("SRC", "Connector"),
            ("KNOWN", "Module"),
            ("OPEN", "Module"),
        ] {
            let mut def = p.library["R_0603"].clone();
            def.id = id.into();
            def.category = category.into();
            def.default_value = id.into();
            def.ratings.clear();
            if category == "Module" {
                def.symbol.pins[0].electrical_type = eak_core::PinType::PowerIn;
            }
            if id == "KNOWN" {
                def.ratings.push(eak_core::Rating {
                    name: "supply_current_max".into(),
                    value: 0.5,
                    unit: "A".into(),
                    source: "synthetic".into(),
                    verified: false,
                });
            }
            p.library.insert(id.into(), def);
        }
        let pad = |fp: &str| {
            let fp = &p.pcb.footprints[fp];
            p.pad_position(fp, &p.library[&fp.component_id].footprint.pads[0])
        };
        // 0.6 mm carries about 1.6 A: enough for each load, not for the whole net.
        let ways = [("t1", "fp_1"), ("t2", "fp_2")].map(|(id, to)| Track {
            id: id.into(),
            layer: CopperLayer::Top,
            width: 600_000,
            a: pad("fp_0"),
            b: pad(to),
            net: "+5V".into(),
            arc_deg: None,
        });
        for t in ways {
            p.pcb.tracks.insert(t.id.clone(), t);
        }
        p.constraints.temp_rise_c = 10.0;
        p.constraints.net_currents_a.insert("+5V".into(), 2.0);
        let weak = |p: &Project| {
            let mut f = eak_validation::drc::run(p).findings;
            f.retain(|f| f.rule_id == "DRC-008");
            f
        };
        let f = weak(&p);
        assert_eq!(f.len(), 1, "{f:?}");
        let call = flow::fix(&p, &f[0]).unwrap();
        assert_eq!(call["tool"], "Batch", "{call}");
        let mut batch = json!({"commands": call["arguments"]["commands"]});
        let steps = batch["commands"].as_array_mut().unwrap();
        let brief = |s: &Value| (s["symbol_id"].clone(), s["amps"].clone(), s["flow"].clone());
        let want = [
            ("sym_0", json!("<amps>"), "<sink or source>"),
            ("sym_1", json!(0.5), "sink"),
            ("sym_2", json!("<amps>"), "sink"),
        ];
        let want = want.map(|(id, amps, flow)| (json!(id), amps, json!(flow)));
        assert_eq!(steps.iter().map(brief).collect::<Vec<_>>(), want);
        assert!(steps.iter().all(|s| s["type"] == "SetPinCurrent"));
        (steps[0]["amps"], steps[0]["flow"]) = (json!(2.0), json!("source"));
        steps[2]["amps"] = json!(1.5);
        let mut e = Engine::in_memory(p);
        let r = call_ok(&mut e, "Batch", batch);
        assert_eq!(e.project().constraints.pin_currents.len(), 3, "{r}");
        assert!(weak(e.project()).is_empty(), "{:?}", weak(e.project()));
    }

    fn call_ok(e: &mut Engine, tool: &str, args: Value) -> Value {
        let r = call(e, tool, args);
        assert_eq!(r["ok"], true, "{r}");
        r
    }

    /// Regression: a connector with its centre past the board edge had its nets held, although DRC
    /// treats it as placed (ADR-0132).
    #[test]
    fn a_connector_over_the_board_edge_holds_nothing() {
        // The board ends at x = 60 mm; the part is about 3 mm wide.
        let edge = |x: f64| {
            board(&[
                ("J1", "R_0603", x, 20.0, ["SIG", "SJ"]),
                ("R1", "R_0603", 30.0, 20.0, ["SIG", "SR"]),
            ])
        };
        let p = edge(60.4);
        assert!(p.unplaced().is_empty());
        let gate = Gate::of(&p, None, None).json();
        assert!(gate["blockers"].as_array().unwrap().is_empty(), "{gate}");
        // And the placement of the rest leaves it where it is.
        let at = p.pcb.footprints["fp_0"].position;
        let mut e = Engine::in_memory(p);
        call(&mut e, "AutoPlace", json!({"only_unplaced": true}));
        assert_eq!(e.project().pcb.footprints["fp_0"].position, at);
        // Wholly beside the board it is not placed, and its nets wait.
        let p = edge(80.0);
        let gate = Gate::of(&p, None, None);
        assert_eq!(gate.of_kind(Kind::OffBoard).len(), 1, "{}", gate.json());
        assert!(gate.hold().nets.contains(&"SIG".to_string()));
    }

    /// Regression: the hint was to move a part out of the shield it belongs in.
    #[test]
    fn a_part_inside_a_frame_is_never_told_to_move_out() {
        let p = framed();
        let mut e = Engine::in_memory(p.clone());
        let r = call(&mut e, "AutoRoute", json!({"nets": ["IN1"]}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        assert!(!r.to_string().contains("MoveFootprint"), "{r}");
        let d = &r["error"]["details"];
        assert_eq!(d["blockers"][0]["kind"], "parts_inside_a_courtyard");
        assert_eq!(d["blockers"][0]["count"], 4);
        assert_eq!(d["try"]["tool"], "UpsertComponentDefinition");
        assert_eq!(d["try"]["arguments"]["definition"]["id"], "FRAME");
        let why = d["blocked_by"][0].as_str().unwrap();
        assert!(why.contains("shield frame whose courtyard is drawn filled"));
        // A dry run is answered, and says that the run itself would be refused.
        let dry = json!({"nets": ["IN1"], "dry_run": true});
        let r = call(&mut e, "AutoRoute", dry);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["held"]["a_run_now"], "refused", "{r}");
        assert!(!routed(&e, "IN1"));
        // Nets outside the frame are routed.
        let r = call(&mut e, "AutoRoute", json!({"nets": ["FAR"]}));
        assert_eq!(r["ok"], true, "{r}");
        // The finding itself carries the same advice.
        let drc = eak_validation::drc::run(&p);
        let f = drc.findings.iter().find(|f| f.rule_id == "DRC-007");
        let call = flow::fix(&p, f.unwrap()).unwrap();
        assert_eq!(call["tool"], "UpsertComponentDefinition", "{call}");
        // Two parts inside: too few to tell, so the library part is read before anything moves.
        let mut two = p.clone();
        two.pcb
            .footprints
            .retain(|id, _| id != "fp_3" && id != "fp_4");
        let step = Gate::of(&two, None, None).placement_step("").unwrap();
        assert_eq!(step.tool, "describe_part");
        assert!(step.why.contains("If SH1 is a frame"), "{}", step.why);
        // With its real shape and enough room the parts inside hold nothing, and one that is too
        // tall is the only one to move.
        let mut ring = p;
        let def = ring.library.get_mut("FRAME").unwrap();
        let half = |h: i64| CourtyardLoop::rect(Rect::centered(Point::new(0, 0), h, h));
        def.footprint.courtyard = vec![CourtyardRegion {
            outline: half(20 * MM),
            holes: vec![half(16 * MM)],
        }];
        def.footprint.body_cavity = Some(BodyCavity {
            clear_height: Some(3 * MM),
            ..Default::default()
        });
        let low = ring.library.get_mut("R_0603").unwrap();
        low.footprint.body_height = Some(MM);
        assert!(Gate::of(&ring, None, None).open().is_empty());
        ring.library
            .get_mut("R_0603")
            .unwrap()
            .footprint
            .body_height = Some(4 * MM);
        let gate = Gate::of(&ring, None, None);
        assert_eq!(gate.of_kind(Kind::Overlap).len(), 4);
        let step = gate.placement_step("").unwrap();
        assert_eq!(step.arguments["footprint_id"], "fp_1", "{}", step.why);
        // An unknown height holds nothing here, and is said.
        ring.library
            .get_mut("R_0603")
            .unwrap()
            .footprint
            .body_height = None;
        let gate = Gate::of(&ring, None, None);
        assert!(gate.open().is_empty());
        assert_eq!(gate.json()["not_judged"]["count"], 4);
    }

    #[test]
    fn a_waiver_is_a_persons_and_ends_when_the_geometry_changes() {
        let dir = std::env::temp_dir().join(format!("eak-gate-{}", uuid::Uuid::new_v4().simple()));
        let mut p = framed();
        let route = |nets: &[&str]| -> Command {
            serde_json::from_value(json!({"type": "AutoRoute", "nets": nets})).unwrap()
        };
        let blocked = |p: &Project| admit(p, Some(&dir), &mut route(&["IN1"])).is_err();
        assert!(blocked(&p));
        // An agent's line in the file is not a waiver.
        assert_eq!(waive(&dir, &p, "part:SH1", "mine", "agent:x"), Ok(4));
        assert!(blocked(&p));
        // One finding: the others still hold their nets.
        let id = Gate::of(&p, Some(&dir), None).open()[0].id.clone();
        assert_eq!(waive(&dir, &p, &id, "real ring", "human:reviewer"), Ok(1));
        assert!(blocked(&p), "R2 is still open");
        assert!(waive(&dir, &p, &id, "again", "human:reviewer").is_err());
        assert_eq!(
            waive(&dir, &p, "part:SH1", "real ring", "human:reviewer"),
            Ok(3)
        );
        let held = admit(&p, Some(&dir), &mut route(&["IN1"])).unwrap_or(Value::Null);
        let by = &held["waived_by_person"][0];
        assert_eq!(by["waived_by_person"], "human:reviewer", "{held}");
        assert_eq!(by["reason"], "real ring");
        // The gate says who, and is not called clear; DRC still reports all four.
        let gate = Gate::of(&p, Some(&dir), None).json();
        assert_eq!(gate["state"], "waived_by_person", "{gate}");
        assert_eq!(gate["clear"], false);
        let overlaps = |p: &Project| {
            let r = eak_validation::drc::run(p);
            r.findings.iter().filter(|f| f.rule_id == "DRC-007").count()
        };
        assert_eq!(overlaps(&p), 4);
        let active = |p: &Project| {
            let all = waivers(Some(&dir), p);
            assert_eq!(all.len(), 4, "every decision stays on record");
            all.iter().filter(|w| w.active).count()
        };
        assert_eq!(active(&p), 4);
        // Another project does not inherit it.
        let mut other = p.clone();
        other.id = "another".into();
        assert!(blocked(&other));
        // One part moves inside the frame: its waiver is void, the others stand.
        p.pcb.footprints.get_mut("fp_1").unwrap().position.x += 100_000;
        assert_eq!(overlaps(&p), 4);
        assert!(blocked(&p));
        assert_eq!(active(&p), 3);
        // The frame changes: all are void.
        p.library
            .get_mut("FRAME")
            .unwrap()
            .footprint
            .courtyard_half_w -= 100_000;
        assert_eq!(active(&p), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_tool_records_a_waiver() {
        let tools = crate::tools::tool_specs();
        assert!(!tools
            .iter()
            .any(|t| t.name.to_lowercase().contains("waive")));
        assert!(names_findings("DRC-007-0123456789ab") && names_findings("part:SH1"));
        assert!(!names_findings("0123456789abcdef"));
    }

    /// Regression: saying no took over a minute, because the gate ran every check first.
    /// 650 parts, six layers, 100 zones; with and without 3000 tracks.
    #[test]
    fn a_refusal_on_a_large_board_is_immediate() {
        let names: Vec<(String, [String; 2])> = (0..650)
            .map(|i| {
                (
                    format!("R{i}"),
                    [format!("SIG{}", i / 2), format!("END{i}")],
                )
            })
            .collect();
        let parts: Vec<Part> = names
            .iter()
            .enumerate()
            .map(|(i, (refdes, nets))| {
                let (x, y) = (3.0 + (i % 26) as f64 * 3.6, 3.0 + (i / 26) as f64 * 2.8);
                // The second part stands on the first.
                let x = if i == 1 { 3.4 } else { x };
                (refdes.as_str(), "R_0603", x, y, [&*nets[0], &*nets[1]])
            })
            .collect();
        let mut p = board(&parts);
        let corner = |x, y| Point::new(x * MM, y * MM);
        p.pcb.board.outline = vec![corner(0, 0), corner(100, 0), corner(100, 75), corner(0, 75)];
        p.pcb.board.stackup = eak_core::Stackup::template(6, 1_600_000, "FR-4", 4.5);
        for i in 0..100 {
            let (x, y) = ((i % 10) * 10, (i / 10) * 7);
            let zone = Zone {
                id: format!("zone_{i}"),
                layer: CopperLayer::Inner(1 + (i % 4) as u8),
                net: format!("SIG{i}"),
                outline: vec![
                    corner(x, y),
                    corner(x + 9, y),
                    corner(x + 9, y + 6),
                    corner(x, y + 6),
                ],
                clearance: 200_000,
            };
            p.pcb.zones.insert(zone.id.clone(), zone);
        }
        let bare = p.clone();
        for i in 0..3000_i64 {
            let a = Point::new(MM + (i % 60) * 1_600_000, MM + (i / 60) * 1_400_000);
            let track = Track {
                id: format!("track_{i}"),
                layer: CopperLayer::Bottom,
                width: 150_000,
                a,
                b: a.plus(Point::new(MM, 0)),
                net: format!("SIG{}", i % 325),
                arc_deg: None,
            };
            p.pcb.tracks.insert(track.id.clone(), track);
        }
        for (what, p) in [("no tracks", bare), ("3000 tracks", p)] {
            let mut e = Engine::in_memory(p);
            for turn in ["first", "again"] {
                let start = Instant::now();
                let r = call(&mut e, "AutoRoute", json!({"nets": ["SIG0"]}));
                let took = start.elapsed();
                assert_eq!(r["error"]["details"]["gate"], "routing", "{r}");
                // Past the test harness's capture, so that the CI log has the figure.
                let _ = writeln!(
                    std::io::stderr(),
                    "TIMING routing gate refusal, 650 parts, {what}, {turn}: {} ms",
                    took.as_millis()
                );
                assert!(took.as_millis() < 1000, "{what}, {turn}: {took:?}");
            }
        }
    }
}
