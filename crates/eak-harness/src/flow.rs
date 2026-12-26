//! What to do next, and what an edit changed (ADR-0102). `step` walks the design in the order a
//! senior engineer works and returns the first thing that is not done, as one call with its
//! arguments. [`crate::routing_gate`] holds the router until placement and the engineering data are
//! there.
//! `release` is the exporter's own verdict: the harness has no second opinion about what a DRAFT
//! is. `Watch` compares the checks before and after an edit.
//!
//! No figure is ever made up here: a value only the designer knows is sent as `<...>` and named
//! in `fill_in`; the argument check refuses it until it is replaced.

use crate::design::{fingerprint, stored_spec};
use crate::routing_gate::Gate;
use crate::tools::{find_spec, Category};
use eak_core::budget::{self, Budget};
use eak_core::geom::{point_in_polygon, to_mm};
use eak_core::pcb_objects::RegionObject;
use eak_core::{CopperLayer, CourtyardLoop, LayerKind, Point, Project};
use eak_engineering::area_budget::Fit;
use eak_engineering::board::BoardGeometry;
use eak_engineering::courtyards;
use eak_engineering::placement_intel::{antenna_keepout, is_ground, is_power};
use eak_engineering::{netlist, power, power_path, routing_intel, sinks};
use eak_runtime::{store, Engine};
use eak_validation::placement;
use eak_validation::report::project_hash;
use eak_validation::{
    dfm, drc, erc, gates, readability, suggested_current, CheckState, Finding, GateState, Report,
    Severity,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MM: i64 = 1_000_000;
/// New findings quoted after an edit; the counts are always complete.
const QUOTED: usize = 5;
/// Reasons quoted in a refusal.
const REASONS: usize = 6;
/// [`board_size`] up to which every check is repeated after every edit; above, the fast DRC tier near
/// what changed (ADR-0123).
const SMALL_BOARD: usize = 1_200;
/// What a part and a zone count in it, in tracks: a part brings its pads, courtyard and legend, and a
/// zone is filled again cell by cell.
const PART_SIZE: usize = 4;
const ZONE_SIZE: usize = 20;
/// Time all checks around one edit may take, before and after it. An unoptimised build, as the tests
/// are, is several times slower.
const EDIT_LIMIT: Duration = Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 5 });
/// Share of the board area the courtyards may take in a suggested outline.
const FILL: f64 = 0.35;

/// The checks an edit is judged by, at their default severities.
pub(crate) struct Facts {
    erc: Report,
    readability: Report,
    /// `None` until there is a board with parts.
    drc: Option<Report>,
}

impl Facts {
    fn compute(p: &Project) -> Facts {
        let mut q = p.clone();
        q.constraints.rules.clear();
        let board = !q.pcb.footprints.is_empty() && q.pcb.board.outline.len() >= 3;
        Facts {
            erc: erc::run(&q),
            readability: readability::run(&q, None).report,
            drc: board.then(|| drc::run(&q)),
        }
    }

    /// The facts of `p`, reused while the project is the same: a session that edits step by step
    /// checks each state once.
    pub(crate) fn of(p: &Project) -> Arc<Facts> {
        static LAST: Mutex<Option<(String, Arc<Facts>)>> = Mutex::new(None);
        let key = project_hash(p);
        if let Ok(last) = LAST.lock() {
            if let Some((k, facts)) = last.as_ref() {
                if *k == key {
                    return facts.clone();
                }
            }
        }
        let facts = Arc::new(Facts::compute(p));
        if let Ok(mut last) = LAST.lock() {
            *last = Some((key, facts.clone()));
        }
        facts
    }

    fn reports(&self) -> impl Iterator<Item = &Report> {
        [&self.erc, &self.readability].into_iter().chain(&self.drc)
    }

    /// Errors and warnings by finding id.
    fn findings(&self) -> BTreeMap<&str, &Finding> {
        self.reports()
            .flat_map(|r| &r.findings)
            .filter(|f| matches!(f.severity, Severity::Error | Severity::Warning))
            .map(|f| (f.id.as_str(), f))
            .collect()
    }

    fn board_findings(&self, rule: &str) -> Vec<&Finding> {
        let drc = self.drc.iter().flat_map(|r| &r.findings);
        drc.filter(|f| f.rule_id == rule).collect()
    }
}

/// Rules of `r` that could not be evaluated, with the reason.
pub(crate) fn not_checked(r: &Report) -> Vec<Value> {
    let unknown = r
        .rule_results
        .iter()
        .filter(|x| x.state == CheckState::Unknown || x.default_state == Some(CheckState::Unknown));
    unknown
        .map(|x| json!({"rule_id": x.rule_id, "reason": x.reason}))
        .collect()
}

/// "2 errors, 5 warnings, 3 rules NOT CHECKED": the unknown part belongs in the headline.
pub(crate) fn headline(errors: usize, warnings: usize, unchecked: usize) -> String {
    let tail = match unchecked {
        0 => "every rule was evaluated".to_string(),
        n => format!("{n} rule(s) NOT CHECKED for want of data: not a pass"),
    };
    format!("{errors} error(s), {warnings} warning(s), {tail}")
}

/// One call to make, with its arguments.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub(crate) name: &'static str,
    pub(crate) tool: String,
    pub(crate) arguments: Value,
    pub(crate) why: String,
    pub(crate) fill_in: Vec<&'static str>,
}

impl Step {
    pub(crate) fn new(
        name: &'static str,
        tool: &str,
        arguments: Value,
        why: impl Into<String>,
    ) -> Step {
        Step {
            name,
            tool: tool.into(),
            arguments,
            why: why.into(),
            fill_in: vec![],
        }
    }

    fn fill(mut self, what: &[&'static str]) -> Step {
        self.fill_in = what.to_vec();
        self
    }

    /// The call, with the revision a design tool needs.
    pub(crate) fn call(&self, p: &Project) -> Value {
        let mut args = self.arguments.clone();
        let design = find_spec(&self.tool).is_some_and(|s| s.category == Category::Design);
        if design {
            args["expected_revision"] = json!(p.revision);
        }
        json!({"tool": self.tool, "arguments": args})
    }

    pub(crate) fn json(&self, p: &Project) -> Value {
        let mut v = self.call(p);
        v["step"] = json!(self.name);
        v["why"] = json!(self.why);
        if !self.fill_in.is_empty() {
            v["fill_in"] = json!(self.fill_in);
        }
        v
    }
}

pub(crate) fn listed(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(12).map(String::as_str).collect();
    match names.len() - shown.len() {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// The command of the last journal entry.
fn last_command(engine: &Engine) -> String {
    let journal = engine.dir().map(store::read_journal).unwrap_or_default();
    journal.last().map_or(String::new(), |e| e.command.clone())
}

/// The call that deals with a finding, when one call does.
pub(crate) fn fix(p: &Project, f: &Finding) -> Option<Value> {
    if let Some(run) = &f.trace.run {
        let tool = run["tool"].as_str().unwrap_or_default();
        return Some(Step::new("fix", tool, run["arguments"].clone(), "").call(p));
    }
    let object = f.objects.first().cloned().unwrap_or_default();
    let step = |tool: &str, args: Value| Some(Step::new("fix", tool, args, ""));
    let s = match f.rule_id.as_str() {
        "ERC-001" => step(
            "LabelPin",
            json!({"symbol_id": object, "pin": "<pin>", "name": "<net>"}),
        ),
        "ERC-006" | "ERC-007" => step("Annotate", json!({})),
        "ERC-014" if f.severity == Severity::Warning => step(
            "SetPinUse",
            json!({"symbol_id": object, "pin": "<pin>", "use": "<input|output>"}),
        ),
        "DRC-004" => step("AutoRoute", json!({})),
        "DRC-007" => overlap_step(p, f),
        "DRC-010" | "DRC-011" => step("SyncSchematicToPcb", json!({})),
        "DRC-013" => step("StitchZones", json!({})),
        "DRC-008" | "DRC-027" => pin_currents(p, &object).and_then(|a| step("Batch", a)),
        "ERC-033" | "ERC-036" => suggested_current(p, f).and_then(|(net, amps)| {
            let amps = amps.map_or(json!("<amps>"), |a| json!(a));
            step("SetNetCurrent", json!({"net": net, "amps": amps}))
        }),
        rule if rule.starts_with("SCH-") => step("LayoutSchematic", json!({})),
        _ => None,
    }?;
    Some(s.call(p))
}

/// The loads of the net of a track, via or pour whose current nobody declared, as one batch. A
/// figure is filled in only where the library knows what the part draws.
fn pin_currents(p: &Project, object: &str) -> Option<Value> {
    let track = p.pcb.tracks.get(object).map(|t| &t.net);
    let via = p.pcb.vias.get(object).map(|v| &v.net);
    let zone = p.pcb.zones.get(object).map(|z| &z.net);
    let net = track.or(via).or(zone)?;
    let path = power_path::of_board(p);
    let open = sinks::ends(p, &path, net).into_iter();
    let open = open.filter(|e| e.amps.is_none() && e.feeds != sinks::Feeds::Surely);
    let commands: Vec<Value> = open
        .map(|e| {
            let load = e.feeds == sinks::Feeds::Never;
            let each = e.limit_a.filter(|_| load);
            let each = each.map(|a| a / e.pins.len().max(1) as f64);
            json!({"type": "SetPinCurrent", "symbol_id": e.symbol_id, "pins": e.pins,
                   "amps": each.map_or(json!("<amps>"), |a| json!(a)),
                   "flow": if load { "sink" } else { "<sink or source>" }})
        })
        .collect();
    let label = format!("Currents of the pins on {net}");
    (!commands.is_empty()).then(|| json!({"commands": commands, "label": label}))
}

/// A finding with its call. The edit behind a short is looked up here, after any fingerprint was
/// taken, so a waiver stays bound to what the rule itself says.
fn finding_json(engine: &Engine, f: &Finding) -> Value {
    let mut f = f.clone();
    crate::provenance::explain(engine, &mut f);
    let (p, f) = (engine.project(), &f);
    json!({"id": f.id, "rule_id": f.rule_id, "severity": f.severity, "message": f.message,
           "suggested_fix": f.suggested_fix, "fix": fix(p, f)})
}

/// Every named net with a pin on it.
fn nets(p: &Project) -> BTreeSet<String> {
    let built = netlist::build(p);
    let used = built.nets.values().filter(|n| !n.pins.is_empty());
    used.map(|n| n.name.clone()).collect()
}

fn declare(what: &str, field: &str, value: &str, nets: &[String]) -> Vec<Value> {
    nets.iter()
        .map(|n| json!({"type": what, "net": n, field: value}))
        .collect()
}

/// Buses whose pairs need an impedance, by a word in the net name, with the figure their
/// interface standard asks for.
const FAST: [(&str, f64); 9] = [
    ("USB", 90.0),
    ("ETH", 100.0),
    ("MDI", 100.0),
    ("LVDS", 100.0),
    ("HDMI", 100.0),
    ("TMDS", 100.0),
    ("DSI", 100.0),
    ("CSI", 100.0),
    ("PCIE", 85.0),
];

/// Words in a part's id, name or category that say it stands in a load path.
const LOAD_PARTS: [&str; 11] = [
    "RELAY", "SHUNT", "FUSE", "TERMINAL", "SCREW", "BARREL", "BATTERY", "MOTOR", "XT30", "XT60",
    "INDUCTOR",
];
/// A transistor rated below this (A) switches signals.
const SIGNAL_TRANSISTOR_A: f64 = 1.0;

/// Nets that may carry a load or a dangerous voltage: the supplies, and what terminals, relays,
/// fuses, shunts, inductors and power transistors connect to. Each needs an answer, even if it is
/// "a signal": nobody else in the flow can know.
fn loaded_nets(p: &Project) -> Vec<String> {
    let mut out: BTreeSet<String> = gates::power_nets(p).into_iter().collect();
    let built = netlist::build(p);
    for n in built
        .nets
        .values()
        .filter(|n| !power::is_reference_net(&n.name))
    {
        if n.pins.len() < 2 && n.label_ids.is_empty() {
            continue; // a pin that is connected to nothing
        }
        let loaded = n.pins.iter().any(|pin| {
            let part = p.schematic.symbols.get(&pin.symbol_id);
            let Some(def) = part.and_then(|s| p.library.get(&s.component_id)) else {
                return false;
            };
            let text = format!("{} {} {}", def.id, def.name, def.category).to_ascii_uppercase();
            if text.contains("TRANSISTOR") || text.contains("MOSFET") {
                let amps = def
                    .ratings
                    .iter()
                    .filter(|r| r.unit == "A")
                    .map(|r| r.value)
                    .fold(f64::NAN, f64::max);
                let main = pin.pin_name.to_ascii_uppercase();
                let main = ["D", "S", "C", "E"].iter().any(|m| main.starts_with(m));
                return main && (amps.is_nan() || amps >= SIGNAL_TRANSISTOR_A);
            }
            LOAD_PARTS.iter().any(|w| text.contains(w))
        });
        if (loaded || is_power(&n.name)) && !n.pins.is_empty() {
            out.insert(n.name.clone());
        }
    }
    out.into_iter().collect()
}

/// Data the router cannot do without: voltage and current of the power nets, impedance of the
/// fast pairs. With `only`, for those nets alone.
pub(crate) fn missing_data(p: &Project, only: Option<&[String]>) -> Vec<Step> {
    let c = &p.constraints;
    let wanted = |n: &String| only.is_none_or(|o| o.contains(n));
    let supply: Vec<String> = loaded_nets(p).into_iter().filter(wanted).collect();
    let mut out = vec![];
    let volts: Vec<String> = supply
        .iter()
        .filter(|n| power::net_voltage(c, n).is_none())
        .cloned()
        .collect();
    let amps: Vec<String> = supply
        .iter()
        .filter(|n| !c.net_currents_a.contains_key(*n))
        .cloned()
        .collect();
    let mut steps = declare("SetNetVoltage", "volts", "<volts>", &volts);
    steps.extend(declare("SetNetCurrent", "amps", "<amps>", &amps));
    if !steps.is_empty() {
        let mut lacks = vec![];
        if !volts.is_empty() {
            lacks.push(format!("no voltage is declared for {}", listed(&volts)));
        }
        if !amps.is_empty() {
            lacks.push(format!("no current is declared for {}", listed(&amps)));
        }
        let why = format!("{}. Track width, clearance and rating checks need both; take them from the requirements and the datasheets, worst case (above 50 V and above 1 A they decide safety). For a net that only carries a signal declare its signal level and a small current such as 0.01; if you do not know a value, ask", lacks.join("; "));
        let args = json!({"commands": steps, "label": "Declare supplies"});
        out.push(Step::new("engineering_data", "Batch", args, why).fill(&["volts", "amps"]));
    }
    for (positive, negative) in routing_intel::diff_pairs(&nets(p)) {
        let up = positive.to_ascii_uppercase();
        let known = FAST.iter().find(|(word, _)| up.contains(word));
        let declared = c
            .diff_pairs
            .iter()
            .any(|r| r.has(&positive) || r.has(&negative));
        let Some((_, ohm)) = known.filter(|_| !declared) else {
            continue;
        };
        if !(wanted(&positive) || wanted(&negative)) {
            continue;
        }
        let why = format!("{positive} and {negative} are a fast pair that nobody declared, so they would be routed as two single tracks. {ohm} ohm is the usual figure for this interface; check it against the datasheet");
        let rule = json!({"positive": positive, "negative": negative, "target_zdiff_ohm": ohm});
        let args = json!({"rule": rule});
        out.push(Step::new("engineering_data", "SetDiffPair", args, why));
    }
    out
}

/// Courtyard area of every part on the schematic, in mm2, and the longest courtyard side in mm.
fn parts_area(p: &Project) -> (f64, f64) {
    let mut area = 0.0;
    let mut longest: f64 = 0.0;
    for s in p.schematic.symbols.values() {
        if let Some(def) = p.library.get(&s.component_id) {
            let w = to_mm(def.footprint.courtyard_half_w * 2);
            let h = to_mm(def.footprint.courtyard_half_h * 2);
            area += courtyards::land_mm2(&def.footprint);
            longest = longest.max(w).max(h);
        }
    }
    (area, longest)
}

pub(crate) fn outline_step(p: &Project) -> Step {
    let (area, longest) = parts_area(p);
    let up5 = |v: f64| ((v / 5.0).ceil() * 5.0).max(20.0);
    // 4:3, and never narrower than the longest part with room beside it.
    let w = up5((area / FILL * 4.0 / 3.0).sqrt().max(longest + 4.0));
    let h = up5((area / FILL / w).max(longest.min(w) * 0.5));
    let (x, y) = (w as i64 * MM, h as i64 * MM);
    let points = json!([{"x": 0, "y": 0}, {"x": x, "y": 0}, {"x": x, "y": y}, {"x": 0, "y": y}]);
    let why = format!("the board has no outline. The parts' courtyards take {area:.0} mm2; this {w:.0} x {h:.0} mm rectangle would be {:.0} % full on one side. Use the size in the requirements if they give one; above about 60 % plan parts on both sides or a larger board", area / (w * h) * 100.0);
    Step::new("outline", "SetBoardOutline", json!({"points": points}), why)
}

pub(crate) fn move_step(name: &'static str, id: &str, why: String) -> Step {
    let args = json!({"footprint_id": id, "position": {"x": "<nm>", "y": "<nm>"}});
    Step::new(name, "MoveFootprint", args, why).fill(&["position"])
}

/// The call that deals with a courtyard conflict, for the `fix` of its finding.
fn overlap_step(p: &Project, f: &Finding) -> Option<Step> {
    let (found, _) = placement::overlaps(p);
    let o = found.into_iter().find(|o| o.finding.id == f.id)?;
    Some(match &o.enclosed {
        Some(e) => shape_step(p, "fix", e, e.advice.clone())?,
        None => move_step("fix", &o.mover, String::new()),
    })
}

/// The call for a part whose courtyard holds others: give a frame that its library draws filled its
/// real shape (ADR-0121). With too few parts inside to tell, read the library part first: a part is
/// never told to leave a frame it may belong in (ADR-0122).
pub(crate) fn shape_step(
    p: &Project,
    name: &'static str,
    e: &placement::Enclosed,
    why: String,
) -> Option<Step> {
    let component = &p.pcb.footprints.get(&e.outer)?.component_id;
    if !e.frame {
        let args = json!({"component_id": component});
        return Some(Step::new(name, "describe_part", args, why));
    }
    let def = p.library.get(component)?;
    let mut definition = json!(def);
    let outline = CourtyardLoop::rect(def.footprint.courtyard_box());
    definition["footprint"]["courtyard"] = json!([{
        "outline": outline,
        "holes": [{"points": "<corners of the inner edge of the wall, nm>"}],
    }]);
    definition["footprint"]["body_cavity"] = json!({"clear_height": "<nm, from the datasheet>"});
    let args = json!({"definition": definition});
    let step = Step::new(name, "UpsertComponentDefinition", args, why);
    Some(step.fill(&["footprint.courtyard.holes", "footprint.body_cavity"]))
}

/// The ground net with the most pins.
fn ground(p: &Project) -> Option<String> {
    let built = netlist::build(p);
    let grounds = built.nets.values().filter(|n| is_ground(&n.name));
    let best = grounds.max_by_key(|n| n.pins.len())?;
    Some(best.name.clone())
}

/// A keep-out for the first module antenna that has none.
fn antenna_step(p: &Project) -> Option<Step> {
    let board = &p.pcb.board.outline;
    let (x0, x1) = (
        board.iter().map(|q| q.x).min()?,
        board.iter().map(|q| q.x).max()?,
    );
    let (y0, y1) = (
        board.iter().map(|q| q.y).min()?,
        board.iter().map(|q| q.y).max()?,
    );
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let Some(r) = antenna_keepout(def, fp.position, fp.rotation, fp.side, 0) else {
            continue;
        };
        let (a, b) = (
            Point::new(r.min.x.max(x0), r.min.y.max(y0)),
            Point::new(r.max.x.min(x1), r.max.y.min(y1)),
        );
        if a.x >= b.x || a.y >= b.y {
            continue; // the antenna hangs over the edge
        }
        let centre = Point::new((a.x + b.x) / 2, (a.y + b.y) / 2);
        let kept = p.pcb.regions.values().any(|g| {
            g.forbid.contains(&RegionObject::Zones) && point_in_polygon(centre, &g.outline)
        });
        if kept {
            continue;
        }
        let outline = json!([{"x": a.x, "y": a.y}, {"x": b.x, "y": a.y}, {"x": b.x, "y": b.y}, {"x": a.x, "y": b.y}]);
        let args = json!({"name": format!("antenna {}", fp.refdes), "outline": outline,
                          "layers": [], "forbid": ["tracks", "vias", "zones"]});
        let why = format!("{} has an antenna here and copper under it detunes it: keep every copper layer clear before anything is poured. Compare the area with the module's datasheet", fp.refdes);
        return Some(Step::new("planes", "AddRegion", args, why));
    }
    None
}

fn pour(p: &Project, layers: &[CopperLayer], net: &str, stitch: bool) -> Value {
    let outline = json!(p.pcb.board.outline_path());
    let mut commands: Vec<Value> = layers
        .iter()
        .map(|l| json!({"type": "AddZone", "layer": l, "net": net, "outline": outline}))
        .collect();
    if stitch {
        commands.push(json!({"type": "StitchZones"}));
    }
    json!({"commands": commands, "label": format!("Pour {net}")})
}

/// Copper that has to be there before the router runs: antenna keep-outs, then the planes.
fn planes(p: &Project) -> Option<Step> {
    if let Some(s) = antenna_step(p) {
        return Some(s);
    }
    let has_zone = |l: CopperLayer| p.pcb.zones.values().any(|z| z.layer == l);
    let stack = p.pcb.board.stackup.layers.iter();
    let empty: Vec<CopperLayer> = stack
        .filter(|l| l.kind == LayerKind::Plane && !has_zone(l.layer))
        .map(|l| l.layer)
        .collect();
    if empty.is_empty() {
        return None;
    }
    let net = ground(p)?;
    let why = format!("{} plane layer(s) have no copper. Pour them before routing: the router then drops a via to the plane instead of drawing ground tracks. Give a layer meant for a supply that net instead of {net}", empty.len());
    let args = pour(p, &empty, &net, false);
    Some(Step::new("planes", "Batch", args, why))
}

/// Ground on the outer layers, once the signals are routed.
fn outer_pour(p: &Project) -> Option<Step> {
    let net = ground(p)?;
    let poured = |l: CopperLayer| {
        p.pcb
            .zones
            .values()
            .any(|z| z.layer == l && is_ground(&z.net))
    };
    let open: Vec<CopperLayer> = CopperLayer::OUTER
        .into_iter()
        .filter(|l| !poured(*l))
        .collect();
    if open.is_empty() {
        return None;
    }
    let why = format!("{net} is not poured on {} outer layer(s): it is the return path of every signal. The pour keeps out of keep-out regions and is stitched in the same step", open.len());
    let args = pour(p, &open, &net, true);
    Some(Step::new("pour", "Batch", args, why))
}

/// A multilayer board in which no layer is a plane: every signal lacks its return path.
pub(crate) fn stackup_step(p: &Project) -> Option<Step> {
    let layers = &p.pcb.board.stackup.layers;
    if layers.len() < 4 || layers.iter().any(|l| l.kind == LayerKind::Plane) {
        return None;
    }
    let args = json!({"count": layers.len(), "reset": true});
    let why = format!("all {} copper layers are signal layers: no signal has a return path beside it. This takes EAK's stack-up for {} layers, with planes; use SetStackup for one of your own", layers.len(), layers.len());
    Some(Step::new("engineering_data", "SetLayerCount", args, why))
}

/// The fabrication profile the project declares, when EAK has data for it.
pub(crate) fn declared_profile(p: &Project) -> Option<dfm::FabProfile> {
    known_profile(&p.manufacturing.fabricator_profile)
}

/// The built-in profile with this name or id.
pub(crate) fn known_profile(id: &str) -> Option<dfm::FabProfile> {
    [
        ("fabricator_standard", dfm::fabricator_standard()),
        ("eak_multilayer", dfm::eak_multilayer()),
    ]
    .into_iter()
    .find_map(|(name, fab)| (id == name || id == fab.id).then_some(fab))
}

/// The profile DFM checks against: the declared one, else the one for the layer count.
pub(crate) fn profile(p: &Project) -> dfm::FabProfile {
    declared_profile(p).unwrap_or_else(|| dfm::default_profile(p))
}

fn profile_step(p: &Project) -> Option<Step> {
    if declared_profile(p).is_some() {
        return None;
    }
    let id = match p.pcb.board.stackup.layers.len() {
        0..=2 => "fabricator_standard",
        _ => "eak_multilayer",
    };
    let mut config = serde_json::to_value(&p.manufacturing).unwrap_or_default();
    config["fabricator_profile"] = json!(id);
    let why = format!("the project names no fabrication profile EAK has limits for ({:?}). Track, gap, drill and ring are held to it, so choose it before routing", p.manufacturing.fabricator_profile);
    let args = json!({"config": config});
    Some(Step::new("engineering_data", "SetManufacturing", args, why))
}

/// The data that would let the checks behind the release run: one call for each group of UNKNOWNs.
pub(crate) fn release_data(p: &Project) -> Vec<Step> {
    let mut out = vec![];
    let c = &p.constraints;
    let all: Vec<String> = nets(p).into_iter().collect();
    let volts: Vec<String> = all
        .iter()
        .filter(|n| power::net_voltage(c, n).is_none())
        .cloned()
        .collect();
    let amps: Vec<String> = all
        .iter()
        .filter(|n| !c.net_currents_a.contains_key(*n))
        .cloned()
        .collect();
    let mut commands = declare("SetNetVoltage", "volts", "<volts>", &volts);
    commands.extend(declare("SetNetCurrent", "amps", "<amps>", &amps));
    if !commands.is_empty() {
        let args = json!({"commands": commands, "label": "Declare nets"});
        let why = format!("clearance, rating and current checks are UNKNOWN for want of a voltage on {} net(s) and a current on {} net(s). Give the highest value each net sees; if you do not know one, ask, and export a draft meanwhile", volts.len(), amps.len());
        out.push(Step::new("release_data", "Batch", args, why).fill(&["volts", "amps"]));
    }
    let undropped: Vec<String> = gates::power_nets(p)
        .into_iter()
        .filter(|n| !c.net_max_drop_v.contains_key(n))
        .collect();
    if !undropped.is_empty() {
        let mut drop = json!(c.net_max_drop_v);
        for n in &undropped {
            drop[n] = json!("<volts>");
        }
        let args = json!({"ambient_temp_c": c.ambient_temp_c, "via_plating_um": c.via_plating_um,
                          "net_max_drop_v": drop, "part_dissipation_w": c.part_dissipation_w,
                          "insulation": c.insulation, "enclosure": c.enclosure});
        let why = format!("DRC-028 cannot judge the voltage drop: no allowed drop for {}. The call replaces every engineering input, so it repeats the present ones", listed(&undropped));
        let step = Step::new("release_data", "SetEngineeringInputs", args, why);
        out.push(step.fill(&["net_max_drop_v"]));
    }
    if c.max_component_height.is_none() {
        let args = json!({"max_component_height": "<nm>"});
        let why =
            "no height limit is declared, so mechanical fit is UNKNOWN; take it from the enclosure";
        let step = Step::new("release_data", "SetDesignRules", args, why);
        out.push(step.fill(&["max_component_height"]));
    }
    out
}

/// Warnings that hold the PCB gate (ADR-0105).
fn holds_like_an_error(f: &Finding) -> bool {
    eak_intelligence::stage::HOLDING.contains(&f.rule_id.as_str())
}

/// The first error of `r` with the call that fixes it, or the check that shows it.
fn error_step(engine: &Engine, name: &'static str, r: &Report, last: &str) -> Option<Step> {
    let p = engine.project();
    let error = r.findings.iter().find(|f| f.severity == Severity::Error);
    let first = error.or_else(|| r.findings.iter().find(|f| holds_like_an_error(f)))?;
    let mut f = first.clone();
    crate::provenance::explain(engine, &mut f);
    let f = &f;
    let advice = f.suggested_fix.as_deref().unwrap_or("");
    let why = format!(
        "{} error(s) in {}; first to fix {}: {}. {advice}",
        r.errors, r.check, f.id, f.message
    );
    if let Some(call) = fix(p, f) {
        let tool = call["tool"].as_str().unwrap_or_default().to_string();
        // The same repair twice in a row changes nothing: show the findings instead.
        if tool != last {
            let mut args = call["arguments"].clone();
            if let Some(m) = args.as_object_mut() {
                m.remove("expected_revision");
            }
            let open = args.to_string().contains('<');
            let step = Step::new(name, &tool, args, why);
            return Some(if open {
                step.fill(&["the values in <>"])
            } else {
                step
            });
        }
    }
    let (tool, args) = match r.check.as_str() {
        "ERC" => ("run_check", json!({"check": "erc"})),
        "DRC" => ("run_check", json!({"check": "drc"})),
        _ => ("schematic_readability", json!({})),
    };
    Some(Step::new(name, tool, args, why))
}

/// Every missing connection by the pads it should join: "SDA from U3.5 to J2.1".
fn open_ends(p: &Project) -> Vec<String> {
    let conn = BoardGeometry::build(p).connectivity();
    let pad_at = |net: &String, at: Point| {
        let pads = p.pcb.footprints.values().flat_map(|fp| {
            let def = p.library.get(&fp.component_id);
            let pads = def.into_iter().flat_map(|d| &d.footprint.pads);
            pads.filter(move |pad| fp.pad_nets.get(&pad.number) == Some(net))
                .map(move |pad| {
                    let name = format!("{}.{}", fp.refdes, pad.number);
                    (p.pad_position(fp, pad), name)
                })
        });
        let near = pads.min_by_key(|(q, _)| (q.x - at.x).pow(2) + (q.y - at.y).pow(2));
        near.map_or("?".to_string(), |(_, name)| name)
    };
    conn.ratsnest
        .iter()
        .map(|(net, a, b)| format!("{net} from {} to {}", pad_at(net, *a), pad_at(net, *b)))
        .collect()
}

/// The next call. `verified`: the schematic gate is open (or a person waived it).
pub(crate) fn step(engine: &Engine, facts: &Facts, verified: bool, clear: bool) -> Step {
    let p = engine.project();
    let last = last_command(engine);
    if p.schematic.symbols.is_empty() {
        let set = &p.requirement_set;
        let spec = engine.dir().and_then(|d| stored_spec(d).ok().flatten());
        let none = p.requirements.is_empty() && set.fields.is_empty() && set.items.is_empty();
        if none && spec.is_none() {
            let text = "<supplies and currents, interfaces, board size, layers, environment>";
            let why = "nothing is written down yet; every later check is judged against it. Use SetRequirementField or design_spec_set for structured values";
            let step = Step::new("requirements", "AddRequirement", json!({"text": text}), why);
            return step.fill(&["text"]);
        }
        let why = "the schematic is empty: draw it block by block, starting from ready circuits (add_circuit_block), one function per sheet";
        return Step::new("schematic", "list_circuit_blocks", json!({}), why);
    }
    if !verified {
        for r in [&facts.erc, &facts.readability] {
            if let Some(s) = error_step(engine, "schematic", r, &last) {
                return s;
            }
        }
        let why = "no error now, but ERC has not been run on this schematic: the PCB gate needs that record. Draw the blocks that are still missing first";
        return Step::new("schematic", "run_check", json!({"check": "erc"}), why);
    }
    if p.pcb.board.outline.len() < 3 {
        return outline_step(p);
    }
    let data = missing_data(p, None).into_iter().next();
    if let Some(s) = stackup_step(p).or(data).or_else(|| profile_step(p)) {
        return s;
    }
    let absent = facts.board_findings("DRC-011").len();
    let differ = facts.board_findings("DRC-010").len();
    if p.pcb.footprints.is_empty() || (last != "SyncSchematicToPcb" && absent + differ > 0) {
        let mut why = format!("the schematic is verified and the board does not follow it yet ({absent} part(s) missing, {differ} with other nets)");
        let budget = eak_engineering::area_budget::budget(p);
        if budget.fit == Fit::TooSmall {
            why = format!("{why}. Settle the board size first: {}", budget.warnings[0]);
        }
        return Step::new("sync", "SyncSchematicToPcb", json!({}), why);
    }
    let gate = Gate::of(p, engine.dir(), None);
    if let Some(s) = gate.placement_step(&last).or_else(|| planes(p)) {
        return s;
    }
    let open = facts.board_findings("DRC-004");
    if let Some(first) = open.first() {
        if last != "AutoRoute" {
            let why = format!("{} net(s) are not completely routed", open.len());
            return Step::new("routing", "AutoRoute", json!({}), why);
        }
        let ends = open_ends(p);
        let why = format!("AutoRoute left {} net(s) open. Its answer says why for each. The connections that are missing: {}. Look at the picture, give the parts named here room (MoveFootprint: the one that is boxed in, or what stands in front of it), then route again; the first finding is {}", open.len(), listed(&ends), first.id);
        return Step::new("routing", "render_board", json!({}), why);
    }
    if let Some(s) = outer_pour(p) {
        return s;
    }
    if let Some(s) = facts
        .drc
        .as_ref()
        .and_then(|r| error_step(engine, "verify", r, &last))
    {
        return s;
    }
    if !clear {
        if let Some(s) = release_data(p).into_iter().next() {
            return s;
        }
    }
    let output = |name: String| {
        engine
            .dir()
            .is_some_and(|d| d.join("output").join(name).is_dir())
    };
    if !output(format!("board-rev-{}", p.revision)) {
        let why = "no check sees everything: look at the finished board as a reviewer would";
        return Step::new("verify", "render_board", json!({}), why);
    }
    let packaged = |clear: bool| output(crate::tools::package_folder(p.revision, clear));
    if !packaged(true) && !packaged(false) {
        let why = match clear {
            true => "nothing holds the release",
            false => {
                "the release is held (see gates.release); a draft shows a person what is still open"
            }
        };
        return Step::new(
            "outputs",
            "export_manufacturing",
            json!({"draft": !clear}),
            why,
        );
    }
    let why = "the outputs of this revision are written: report what was exported, what is unverified and what needs a person";
    Step::new("report", "run_gates", json!({}), why)
}

/// The release verdict: what the exporter would write on the package.
pub(crate) struct Release {
    /// Nothing holds it. Then, and only then, the package is not a DRAFT.
    pub(crate) clear: bool,
    /// A check fails, as opposed to a check that could not run. Never waivable.
    pub(crate) failing: bool,
    pub(crate) reasons: Vec<String>,
    pub(crate) errors: Vec<Finding>,
    pub(crate) gates: Vec<gates::Gate>,
    pub(crate) fingerprint: String,
}

/// Nets whose declared current or voltage somebody took away again. A check that used the figure
/// failed or passed because of it, so its silence afterwards says nothing (ADR-0104).
pub(crate) fn withdrawn(engine: &Engine) -> Vec<String> {
    let Some(dir) = engine.dir() else {
        return vec![];
    };
    let p = engine.project();
    let journal = store::read_journal(dir);
    let done: BTreeSet<&str> = journal
        .iter()
        .filter(|e| e.state == store::EntryState::Committed)
        .map(|e| e.op_id.as_str())
        .collect();
    let edits = journal.iter().filter(|e| {
        e.state == store::EntryState::Pending
            && e.kind == store::EntryKind::Do
            && done.contains(e.op_id.as_str())
    });
    let here = nets(p);
    let mut out = BTreeSet::new();
    for c in edits.flat_map(|e| &e.changes) {
        let (Some(before), Some(after)) = (&c.before, &c.after) else {
            continue;
        };
        for (field, what, now) in [
            ("net_currents_a", "current", &p.constraints.net_currents_a),
            ("net_voltages_v", "voltage", &p.constraints.net_voltages_v),
        ] {
            for net in before[field].as_object().into_iter().flat_map(|m| m.keys()) {
                let gone = after[field].get(net).is_none();
                if gone && here.contains(net) && !now.contains_key(net) {
                    out.insert(format!(
                        "the {what} of {net} was declared and then removed: declare it again, the checks that use it cannot judge the net without it"
                    ));
                }
            }
        }
    }
    out.into_iter().collect()
}

pub(crate) fn release(engine: &Engine) -> Release {
    let p = engine.project();
    let reports = crate::tools::all_reports(p);
    let refs: Vec<&Report> = reports.iter().collect();
    let (_, mut reasons, gate_report) = eak_manufacturing::release_gates_with_report(p, &refs);
    reasons.extend(withdrawn(engine));
    let failed = |s: GateState| matches!(s, GateState::Fail | GateState::NotRun);
    let failing = reports.iter().any(|r| {
        r.errors > 0
            || r.rule_results.iter().any(|x| {
                x.state == CheckState::Disabled || x.default_state == Some(CheckState::Fail)
            })
    }) || gate_report
        .gates
        .iter()
        .any(|g| g.required && failed(g.state));
    let errors: Vec<Finding> = reports
        .iter()
        .flat_map(|r| &r.findings)
        .filter(|f| f.severity == Severity::Error)
        .cloned()
        .collect();
    let ids: Vec<&str> = errors.iter().map(|f| f.id.as_str()).collect();
    // The texts shortened for reading count whole: a waiver accepts one list, not its length.
    let lists: Vec<&str> = reports
        .iter()
        .flat_map(|r| &r.full_lists)
        .map(|t| t.text.as_str())
        .collect();
    let print = match lists.is_empty() {
        true => fingerprint(&json!(["release", p.id, reasons, ids])),
        false => fingerprint(&json!(["release", p.id, reasons, ids, lists])),
    };
    Release {
        clear: reasons.is_empty(),
        failing,
        fingerprint: print[..16].to_string(),
        reasons,
        errors,
        gates: gate_report.gates,
    }
}

impl Release {
    /// `all`: every reason and every finding instead of the first 20. The rows of `gates` are
    /// always complete, so a failing gate is never behind the cut.
    pub(crate) fn json(&self, engine: &Engine, all: bool) -> Value {
        let p = engine.project();
        let limit = if all { usize::MAX } else { 20 };
        let first = self.errors.iter().take(limit);
        let (passed, open): (Vec<_>, Vec<_>) =
            self.gates.iter().partition(|g| g.state == GateState::Pass);
        let rows: Vec<Value> = open
            .iter()
            .map(|g| {
                json!({"gate": g.id, "state": g.state, "required": g.required,
                       "reasons": g.reasons.len(), "first": g.reasons.first()})
            })
            .collect();
        json!({
            "gate": "release",
            "clear": self.clear,
            "revision": p.revision,
            "failing": self.failing,
            "blocked_by": self.reasons.iter().take(limit).collect::<Vec<_>>(),
            "blocked_by_total": self.reasons.len(),
            "gates": rows,
            "gates_passed": passed.iter().map(|g| &g.id).collect::<Vec<_>>(),
            "supply": release_data(p).iter().map(|s| s.json(p)).collect::<Vec<_>>(),
            "findings": first.map(|f| finding_json(engine, f)).collect::<Vec<_>>(),
            "findings_total": self.errors.len(),
            "fingerprint": self.fingerprint,
        })
    }

    pub(crate) fn message(&self) -> String {
        let shown: Vec<&str> = self
            .reasons
            .iter()
            .take(REASONS)
            .map(String::as_str)
            .collect();
        format!(
            "{} thing(s) hold the release: {}",
            self.reasons.len(),
            shown.join("; ")
        )
    }
}

/// The checks before an edit, to compare with after it.
pub(crate) struct Watch {
    /// Every check, on a small board.
    before: Option<Arc<Facts>>,
    project: Project,
    rules: Vec<String>,
    /// Sets of names that were on one net already.
    joined: BTreeSet<Vec<String>>,
    /// What is left of [`EDIT_LIMIT`] after the edit.
    left: Duration,
}

/// The nets that carry more than one name.
fn joined(built: &netlist::Netlist) -> BTreeSet<Vec<String>> {
    let nets = built.nets.values().filter(|n| n.label_names.len() > 1);
    nets.map(|n| n.label_names.clone()).collect()
}

/// What the schematic symbols `ids` touch without a wire of their own: a placed part that lands
/// on another one is connected to it.
fn touching(p: &Project, built: &netlist::Netlist, ids: &[String]) -> Vec<String> {
    let mut out = vec![];
    for id in ids {
        let Some(s) = p.schematic.symbols.get(id) else {
            continue;
        };
        for n in built.nets.values() {
            let (own, others): (Vec<_>, Vec<_>) = n.pins.iter().partition(|q| q.symbol_id == *id);
            if let (Some(own), Some(other)) = (own.first(), others.first()) {
                out.push(format!(
                    "{}.{} is on net {} now, with {}.{}",
                    s.refdes, own.pin, n.name, other.refdes, other.pin
                ));
            }
        }
    }
    out
}

/// Where the project's own design rules are below the fabrication profile.
fn rules_below_profile(p: &Project) -> Vec<String> {
    let mut bare = p.clone();
    // Only the rule values: the drawn copper is judged by run_check with dfm.
    bare.pcb.tracks.clear();
    bare.pcb.vias.clear();
    bare.pcb.zones.clear();
    bare.pcb.footprints.clear();
    let fab = profile(p);
    let found = dfm::run(&bare, &fab).findings.into_iter();
    let mut below: Vec<String> = found
        .map(|f| f.message)
        .filter(|m| m.contains("below the fabricator minimum"))
        .collect();
    // DFM measures the drawn tracks, not the rule they will be drawn with.
    let width = to_mm(p.constraints.min_track_width);
    if width + 1e-9 < fab.min_track_width_mm {
        below.push(format!(
            "project minimum track width {width:.3} mm is below the fabricator minimum {:.3} mm",
            fab.min_track_width_mm
        ));
    }
    below
}

/// The findings an edit brought and those it removed.
fn changes_json(engine: &Engine, brought: &[&Finding], gone: &[&Finding]) -> Value {
    let count = |all: &[&Finding]| {
        let mut by_rule: BTreeMap<String, usize> = BTreeMap::new();
        for f in all {
            *by_rule.entry(f.rule_id.clone()).or_default() += 1;
        }
        json!(by_rule)
    };
    let mut worst = brought.to_vec();
    worst.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.id.cmp(&b.id)));
    let first: Vec<Value> = worst
        .iter()
        .take(QUOTED)
        .map(|f| finding_json(engine, f))
        .collect();
    json!({
        "new": {"count": brought.len(), "by_rule": count(brought), "first": first},
        "fixed": {"count": gone.len(), "by_rule": count(gone)},
    })
}

/// How much there is on the board for the checks, in tracks.
fn board_size(p: &Project) -> usize {
    let b = &p.pcb;
    let copper = b.tracks.len() + b.vias.len() + ZONE_SIZE * b.zones.len();
    copper + PART_SIZE * b.footprints.len()
}

fn small(p: &Project) -> bool {
    board_size(p) <= SMALL_BOARD
}

/// Every check on a small board, in half of the time `left`: when that is not enough, the other half
/// is for the fast tier.
fn facts_in_time(p: &Project, left: Duration) -> Option<Arc<Facts>> {
    let budget = Budget::new(Some(left / 2));
    let all = || {
        budget::checkpoint();
        Facts::of(p)
    };
    match small(p) {
        true => budget::run(&budget, all).ok(),
        false => None,
    }
}

impl Watch {
    pub(crate) fn new(p: &Project) -> Watch {
        Watch::within(p, EDIT_LIMIT)
    }

    fn within(p: &Project, limit: Duration) -> Watch {
        let start = Instant::now();
        let (rules, joined) = (rules_below_profile(p), joined(&netlist::build(p)));
        Watch {
            before: facts_in_time(p, limit.saturating_sub(start.elapsed())),
            project: p.clone(),
            rules,
            joined,
            left: limit.saturating_sub(start.elapsed()),
        }
    }

    /// Connections the edit made that nobody may have meant. Cheap, so also on a large board.
    pub(crate) fn connections(
        &self,
        engine: &Engine,
        tool: &str,
        created: &[String],
    ) -> Vec<String> {
        let p = engine.project();
        let built = netlist::build(p);
        let mut out: Vec<String> = joined(&built)
            .difference(&self.joined)
            .map(|names| {
                format!(
                    "this joined nets {}: they are one net now. Undo it unless you meant that",
                    names.join(" and ")
                )
            })
            .collect();
        if tool == "PlaceSymbol" {
            out.extend(touching(p, &built, created));
        }
        out
    }

    /// Findings the edit brought and removed, the state of the checks, and the next call.
    pub(crate) fn delta(&self, engine: &Engine) -> Value {
        let start = Instant::now();
        let p = engine.project();
        let whole = self.before.as_ref();
        let whole = whole.and_then(|before| Some((before, facts_in_time(p, self.left)?)));
        let mut v = match whole {
            None => {
                let left = self.left.saturating_sub(start.elapsed());
                let d = crate::quick::delta(&self.project, p, left);
                let (new, fixed): (Vec<_>, Vec<_>) =
                    (d.new.iter().collect(), d.fixed.iter().collect());
                let mut v = changes_json(engine, &new, &fixed);
                for (k, x) in d.rest.as_object().into_iter().flatten() {
                    v[k] = x.clone();
                }
                v
            }
            Some((before, after)) => {
                let (old, new) = (before.findings(), after.findings());
                let only = |a: &BTreeMap<&str, &Finding>, b: &BTreeMap<&str, &Finding>| {
                    let left = a.iter().filter(|(id, _)| !b.contains_key(*id));
                    left.map(|(id, _)| id.to_string()).collect::<Vec<_>>()
                };
                let of = |all: &BTreeMap<&str, &Finding>, ids: Vec<String>| -> Vec<Finding> {
                    ids.iter().map(|id| all[id.as_str()].clone()).collect()
                };
                let brought = of(&new, only(&new, &old));
                let gone = of(&old, only(&old, &new));
                let (brought, gone): (Vec<_>, Vec<_>) =
                    (brought.iter().collect(), gone.iter().collect());
                let mut v = changes_json(engine, &brought, &gone);
                let now: BTreeMap<String, String> = after
                    .reports()
                    .map(|r| {
                        let line = headline(r.errors, r.warnings, not_checked(r).len());
                        (r.check.to_lowercase(), line)
                    })
                    .collect();
                v["now"] = json!(now);
                v
            }
        };
        let mut below = rules_below_profile(p);
        below.retain(|m| !self.rules.contains(m));
        if !below.is_empty() {
            v["below_fabrication_profile"] = json!({"profile": profile(p).id, "rules": below,
                "note": "the board cannot be released against this profile with these rules"});
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::CallContext;
    use crate::proposal::ApplyMode;
    use crate::tools::handle;

    struct Bench {
        root: std::path::PathBuf,
        e: Engine,
        ctx: CallContext,
    }

    impl Bench {
        fn new() -> Bench {
            let id = uuid::Uuid::new_v4().simple();
            let root = std::env::temp_dir().join(format!("eak-flow-{id}"));
            let e = Engine::create(&root.join("f.eak"), "Flow").unwrap();
            let mut ctx = CallContext::from_env();
            ctx.project = Default::default();
            ctx.agent = "weak".into();
            ctx.apply_mode = ApplyMode::Apply;
            Bench { root, e, ctx }
        }

        fn call(&mut self, tool: &str, mut args: Value) -> Value {
            if find_spec(tool).is_some_and(|s| s.category == Category::Design) {
                args["expected_revision"] = json!(self.e.project().revision);
            }
            handle(&mut self.e, &self.ctx, "direct", tool, &args)
        }

        fn ok(&mut self, tool: &str, args: Value) -> Value {
            let r = self.call(tool, args);
            assert_eq!(r["ok"], true, "{tool}: {r}");
            r["result"].clone()
        }

        fn next(&mut self) -> Value {
            self.ok("design_stage", json!({}))["next"].clone()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Fill the open values of a suggested call the way a designer would.
    fn filled(v: &Value) -> Value {
        match v {
            Value::String(s) if s == "<volts>" => json!(5.0),
            Value::String(s) if s == "<amps>" => json!(0.1),
            Value::String(s) if s == "<nm>" => json!(10 * MM),
            Value::String(s) if s.starts_with('<') => json!("5 V, 100 mA, 20 x 20 mm"),
            Value::Array(a) => Value::Array(a.iter().map(filled).collect()),
            Value::Object(m) => {
                Value::Object(m.iter().map(|(k, v)| (k.clone(), filled(v))).collect())
            }
            other => other.clone(),
        }
    }

    /// A decoupled resistor load on VIN: every pin is on a net.
    fn draw(b: &mut Bench) {
        for (part, x) in [("R_0603", 101_600_000_i64), ("C_0603", 127_000_000)] {
            let at = json!({"x": x, "y": 101_600_000});
            let r = b.ok("PlaceSymbol", json!({"component_id": part, "position": at}));
            let id = r["created"][0].clone();
            for (pin, net) in [("1", "VIN"), ("2", "GND")] {
                b.ok(
                    "LabelPin",
                    json!({"symbol_id": id, "pin": pin, "name": net, "kind": "power"}),
                );
            }
        }
    }

    /// The whole point: an agent that only ever sends `next` gets from nothing to an exported
    /// draft, every suggested call is accepted, and no step is suggested for ever.
    #[test]
    fn following_next_leads_from_an_empty_project_to_a_draft() {
        let mut b = Bench::new();
        let mut steps: Vec<String> = vec![];
        for _ in 0..40 {
            let next = b.next();
            let name = next["step"].as_str().unwrap().to_string();
            let tool = next["tool"].as_str().unwrap().to_string();
            assert!(!next["why"].as_str().unwrap().is_empty(), "{next}");
            if steps.last() != Some(&name) {
                steps.push(name.clone());
            }
            if name == "report" {
                break;
            }
            if tool == "list_circuit_blocks" {
                draw(&mut b);
                continue;
            }
            let r = handle(
                &mut b.e,
                &b.ctx,
                "direct",
                &tool,
                &filled(&next["arguments"]),
            );
            assert_eq!(r["ok"], true, "{next} answered {r}");
        }
        assert_eq!(
            steps.last().map(String::as_str),
            Some("report"),
            "{steps:?}"
        );
        let at = |s: &str| steps.iter().position(|x| x == s);
        for pair in [
            ("requirements", "schematic"),
            ("schematic", "outline"),
            ("outline", "engineering_data"),
            ("engineering_data", "sync"),
            ("sync", "placement"),
            ("placement", "pour"),
            ("pour", "outputs"),
        ] {
            assert!(
                at(pair.0).is_some() && at(pair.0) < at(pair.1),
                "{pair:?} in {steps:?}"
            );
        }
    }

    /// Regression: the next step moved the parts out of a shield frame whose library courtyard is
    /// drawn filled, one by one.
    #[test]
    fn a_filled_frame_is_corrected_instead_of_the_parts_inside() {
        let mut p = Project::new("frame");
        let at = Point::mm;
        p.pcb.board.outline = vec![at(0.0, 0.0), at(50.0, 0.0), at(50.0, 40.0), at(0.0, 40.0)];
        let part = eak_core::builtin::get("R_0603").unwrap();
        let mut frame = part.clone();
        frame.id = "FRAME".into();
        frame.footprint.courtyard_half_w = 12 * MM;
        frame.footprint.courtyard_half_h = 8 * MM;
        for (k, x) in [0.0, -6.0, 0.0, 6.0].into_iter().enumerate() {
            let def = if k == 0 { &frame } else { &part };
            p.library.insert(def.id.clone(), def.clone());
            let id = format!("fp{k}");
            let fp = eak_core::FootprintInstance {
                id: id.clone(),
                symbol_id: format!("sym{k}"),
                component_id: def.id.clone(),
                refdes: if k == 0 {
                    "SH1".into()
                } else {
                    format!("R{k}")
                },
                position: at(25.0 + x, 20.0),
                rotation: Default::default(),
                side: eak_core::Side::Top,
                locked: false,
                pad_nets: Default::default(),
            };
            p.pcb.footprints.insert(id, fp);
        }
        let next = |p: &Project| Gate::of(p, None, None).placement_step("");
        let s = next(&p).expect("a step").json(&p);
        assert_eq!(s["tool"], "UpsertComponentDefinition", "{s}");
        let f = &s["arguments"]["definition"]["footprint"];
        assert!(f["courtyard"][0]["holes"][0]["points"].is_string(), "{f}");
        assert!(s["why"].as_str().unwrap().contains("drawn filled"), "{s}");
        // Fewer parts inside: it may be a solid part, so the library part is read first.
        let mut two = p.clone();
        two.pcb.footprints.remove("fp2");
        let s = next(&two).expect("a step").json(&two);
        assert_eq!(s["tool"], "describe_part", "{s}");
        assert_eq!(s["arguments"]["component_id"], "FRAME", "{s}");
        // One that stands on the pads of the large part has to move, not the large part.
        for id in ["fp1", "fp3"] {
            p.pcb.footprints.remove(id);
        }
        let s = next(&p).expect("a step").json(&p);
        assert_eq!(s["tool"], "MoveFootprint", "{s}");
        assert_eq!(s["arguments"]["footprint_id"], "fp2", "{s}");
    }

    #[test]
    fn an_empty_project_has_no_open_gate() {
        let mut b = Bench::new();
        let s = b.ok("design_stage", json!({}));
        assert_eq!(s["stage"], "requirements");
        for gate in ["pcb_sync", "routing", "release"] {
            assert_eq!(s["gates"][gate]["clear"], false, "{gate}: {s}");
        }
    }

    #[test]
    fn the_router_waits_for_parts_and_currents() {
        let mut b = Bench::new();
        draw(&mut b);
        b.ok("run_check", json!({"check": "erc"}));
        let r = b.call("AutoRoute", json!({}));
        assert_eq!(r["error"]["details"]["gate"], "routing", "{r}");
        assert_eq!(r["error"]["details"]["try"]["tool"], "SetBoardOutline");
        let outline = r["error"]["details"]["try"]["arguments"].clone();
        b.ok("SetBoardOutline", outline);
        b.ok("SyncSchematicToPcb", json!({}));
        b.ok("AutoPlace", json!({}));
        let before = b.e.project().revision;
        let r = b.call("AutoRoute", json!({}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        let m = r["error"]["message"].as_str().unwrap();
        assert!(m.contains("no current is declared for VIN"), "{m}");
        let batch = json!({"commands": [{"type": "AutoRoute"}]});
        assert_eq!(
            b.call("Batch", batch)["error"]["details"]["gate"],
            "routing"
        );
        let pair = b.call("RouteDiffPair", json!({"pair": "VIN"}));
        assert_eq!(pair["error"]["details"]["gate"], "routing", "{pair}");
        // Asking what a run would do, or why nets are open, needs no open gate and writes nothing.
        let dry = b.ok("AutoRoute", json!({"dry_run": true}));
        assert_eq!(dry["route"]["dry_run"], true, "{dry}");
        assert!(dry["route"]["routed_connections"].as_u64().unwrap() > 0);
        let why = b.ok("analyze_unrouted", json!({}));
        assert!(why["open_connections"].as_u64().unwrap() > 0, "{why}");
        assert_eq!(b.e.project().revision, before);
        // The call it offers is refused as long as the designer has not filled it in.
        let offered = r["error"]["details"]["try"]["arguments"].clone();
        let raw = b.call("Batch", offered.clone());
        assert_eq!(raw["error"]["code"], "invalid_arguments", "{raw}");
        b.ok("Batch", filled(&offered));
        b.ok("AutoRoute", json!({}));
    }

    /// ADR-0126: a stitching dry run is a question. It takes no lock and leaves no revision.
    #[test]
    fn a_stitching_dry_run_asks_and_a_region_limits_the_run() {
        let mut p = Project::new("stitch");
        let rect = |x0: f64, x1: f64| {
            [(x0, 1.0), (x1, 1.0), (x1, 19.0), (x0, 19.0)]
                .map(|(x, y)| Point::mm(x, y))
                .to_vec()
        };
        p.pcb.board.outline = [(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (0.0, 20.0)]
            .map(|(x, y)| Point::mm(x, y))
            .to_vec();
        // Three pours on top over one plane; a via joins the first to it.
        for (id, layer, x0, x1) in [
            ("a", "top", 1.0, 11.0),
            ("b", "top", 14.0, 24.0),
            ("c", "top", 27.0, 39.0),
            ("plane", "bottom", 1.0, 39.0),
        ] {
            let zone = json!({"id": id, "layer": layer, "net": "GND", "outline": rect(x0, x1),
                              "clearance": 300_000});
            let zone = serde_json::from_value(zone).unwrap();
            p.pcb.zones.insert(id.into(), zone);
        }
        let via = json!({"id": "v", "position": Point::mm(5.0, 10.0), "drill": 300_000,
                         "diameter": 600_000, "net": "GND", "from": "top", "to": "bottom"});
        let via = serde_json::from_value(via).unwrap();
        p.pcb.vias.insert("v".into(), via);
        let mut b = Bench::new();
        b.e = Engine::in_memory(p);
        let before = b.e.project().clone();
        let region = json!({"rect": {"min": Point::mm(28.0, 3.0), "max": Point::mm(38.0, 17.0)}});
        let ask = json!({"region": region, "dry_run": true});
        let spec = crate::tools::find_spec("StitchZones").unwrap();
        assert!(crate::tools::lock_free(&spec, &ask));
        assert!(!crate::tools::lock_free(&spec, &json!({"region": region})));
        let dry = b.ok("StitchZones", ask);
        assert!(
            dry["warnings"]
                .to_string()
                .contains("nothing was written: 1 via(s)"),
            "{dry}"
        );
        assert!(dry["delta"].is_null(), "{dry}");
        assert_eq!(b.e.project(), &before);
        let done = b.ok("StitchZones", json!({"region": region}));
        assert_eq!(done["created"].as_array().unwrap().len(), 1, "{done}");
        let wrong = json!({"region": region, "dryrun": true});
        let r = b.call("StitchZones", wrong);
        assert_eq!(r["error"]["code"], "invalid_arguments", "{r}");
    }

    /// Regression: a 16-layer stack of signal layers was accepted and no check said a word.
    #[test]
    fn a_multilayer_board_needs_a_plane() {
        let mut p = Project::new("planes");
        p.pcb.board.stackup = eak_core::Stackup::template(4, 1_600_000, "FR-4", 4.5);
        assert!(stackup_step(&p).is_none());
        for l in &mut p.pcb.board.stackup.layers {
            l.kind = LayerKind::Signal;
        }
        let s = stackup_step(&p).unwrap();
        assert_eq!(s.call(&p)["arguments"]["count"], 4);
    }

    /// What a tester's board did not ask: a terminal, a relay and a power transistor carry a load
    /// whatever their nets are called; a pull-up does not.
    #[test]
    fn nets_on_load_parts_need_an_answer() {
        let mut b = Bench::new();
        for (part, x, net) in [
            ("CONN_1x02_P2.54", 101_600_000_i64, "SIG"),
            ("R_0603", 127_000_000, "SIG"),
        ] {
            let at = json!({"x": x, "y": 101_600_000});
            let r = b.ok("PlaceSymbol", json!({"component_id": part, "position": at}));
            let id = r["created"][0].clone();
            b.ok(
                "LabelPin",
                json!({"symbol_id": id, "pin": "1", "name": net}),
            );
        }
        let mut p = b.e.project().clone();
        assert!(loaded_nets(&p).is_empty(), "a pin header carries a signal");
        p.library.get_mut("CONN_1x02_P2.54").unwrap().name = "Screw terminal 2 way".into();
        assert_eq!(loaded_nets(&p), ["SIG"]);
        assert_eq!(missing_data(&p, None)[0].tool, "Batch");
        assert!(missing_data(&p, Some(&["OTHER".to_string()])).is_empty());
    }

    #[test]
    fn an_edit_reports_what_it_broke_and_what_it_fixed() {
        let mut b = Bench::new();
        let at = json!({"x": 101_600_000, "y": 101_600_000});
        let r = b.ok(
            "PlaceSymbol",
            json!({"component_id": "R_0603", "position": at}),
        );
        assert_eq!(r["delta"]["new"]["by_rule"]["ERC-001"], 2, "{r}");
        let first = &r["delta"]["new"]["first"][0];
        assert_eq!(first["fix"]["tool"], "LabelPin", "{r}");
        let id = r["created"][0].clone();
        let r = b.ok("SetNoConnect", json!({"symbol_id": id, "pin": "1"}));
        assert_eq!(r["delta"]["fixed"]["by_rule"]["ERC-001"], 1, "{r}");
        assert!(r["delta"]["now"]["erc"]
            .as_str()
            .unwrap()
            .starts_with("1 error(s)"));
    }

    #[test]
    fn rules_below_the_fabrication_profile_are_named_when_they_are_set() {
        let mut b = Bench::new();
        let r = b.ok("SetDesignRules", json!({"min_track_width": 50_000}));
        let below = &r["delta"]["below_fabrication_profile"];
        assert_eq!(below["profile"], dfm::fabricator_standard().id, "{r}");
        assert!(!below["rules"].as_array().unwrap().is_empty());
        let r = b.ok("SetDesignRules", json!({"min_track_width": 200_000}));
        assert!(r["delta"]["below_fabrication_profile"].is_null(), "{r}");
    }

    /// Regression: `design_stage` showed the release clear while `run_gates` failed, and an
    /// export with DFM errors or rules nobody could check was accepted as final.
    #[test]
    fn the_release_gate_is_the_exporters_own_verdict() {
        let mut b = Bench::new();
        draw(&mut b);
        let p = b.e.project().clone();
        let rel = release(&b.e);
        let reports = crate::tools::all_reports(&p);
        let refs: Vec<&Report> = reports.iter().collect();
        assert_eq!(rel.reasons, eak_manufacturing::release_gates(&p, &refs).1);
        assert!(!rel.clear);
        assert!(
            rel.reasons.iter().any(|r| r.contains("UNKNOWN")),
            "{:?}",
            rel.reasons
        );
        let s = b.ok("design_stage", json!({}));
        let total = s["gates"]["release"]["blocked_by_total"].as_u64().unwrap();
        assert_eq!(total as usize, rel.reasons.len());
    }

    /// Regression (stress test p06): a wire from 5V to GND was accepted without a word, and ERC
    /// called the short a warning.
    #[test]
    fn a_wire_between_two_supplies_is_named_at_once_and_is_an_error() {
        let mut b = Bench::new();
        let mut at = vec![];
        for (y, net) in [(76_200_000_i64, "5V"), (127_000_000, "GND")] {
            let place = json!({"component_id": "R_0603", "position": {"x": 101_600_000, "y": y}});
            let r = b.ok("PlaceSymbol", place);
            let id = r["created"][0].clone();
            b.ok(
                "LabelPin",
                json!({"symbol_id": id, "pin": "1", "name": net}),
            );
            let s = &b.e.project().schematic.symbols[id.as_str().unwrap()];
            at.push(b.e.project().pin_position(s, "1").unwrap());
        }
        let r = b.ok("AddWire", json!({"a": at[0], "b": at[1]}));
        let said = r["warnings"].to_string();
        assert!(said.contains("this joined nets 5V and GND"), "{r}");
        let wire = r["created"][0].as_str().unwrap().to_string();
        let found = erc::run(b.e.project()).findings;
        let short = found.iter().find(|f| f.rule_id == "ERC-005").unwrap();
        assert_eq!(short.severity, Severity::Error);
        assert!(short.message.contains(&wire), "{}", short.message);
    }

    /// Regression (stress test p07): taking the currents away turned 204 errors into none and the
    /// release export went through.
    #[test]
    fn a_declaration_that_is_taken_away_again_keeps_the_release_held() {
        let mut b = Bench::new();
        draw(&mut b);
        let mut set = |amps: Value| b.ok("SetNetCurrent", json!({"net": "VIN", "amps": amps}));
        set(json!(2.0));
        set(Value::Null);
        let about = |r: Release| {
            r.reasons
                .iter()
                .any(|w| w.contains("current of VIN was declared"))
        };
        assert!(about(release(&b.e)));
        b.ok("SetNetCurrent", json!({"net": "VIN", "amps": 2.0}));
        assert!(!about(release(&b.e)));
    }

    /// Regression: "give the boxed-in part room" named no part.
    #[test]
    fn an_open_connection_is_told_by_its_pads() {
        let mut p = Project::new("open");
        let def = eak_core::builtin::get("R_0603").unwrap();
        p.library.insert(def.id.clone(), def.clone());
        p.pcb.board.outline = [(0, 0), (40, 0), (40, 20), (0, 20)]
            .map(|(x, y)| Point {
                x: x * MM,
                y: y * MM,
            })
            .to_vec();
        for (i, x) in [(1, 10), (2, 30)] {
            let part = eak_core::FootprintInstance {
                id: format!("f{i}"),
                symbol_id: format!("s{i}"),
                component_id: def.id.clone(),
                refdes: format!("R{i}"),
                position: Point {
                    x: x * MM,
                    y: 10 * MM,
                },
                rotation: eak_core::Rotation::R0,
                side: eak_core::Side::Top,
                pad_nets: [("1".to_string(), "SDA".to_string())].into(),
                locked: false,
            };
            p.pcb.footprints.insert(part.id.clone(), part);
        }
        let ends = open_ends(&p);
        assert_eq!(ends.len(), 1, "{ends:?}");
        assert!(ends[0].starts_with("SDA from R"), "{ends:?}");
        assert!(
            ends[0].contains("R1.1") && ends[0].contains("R2.1"),
            "{ends:?}"
        );
    }

    #[test]
    fn a_check_says_in_its_headline_how_much_it_did_not_check() {
        let mut b = Bench::new();
        draw(&mut b);
        let r = b.ok("run_check", json!({"check": "all"}));
        let n = r["not_checked"].as_array().unwrap().len();
        assert!(n > 0);
        let s = r["summary"].as_str().unwrap();
        assert!(s.contains(&format!("{n} rule(s) NOT CHECKED")), "{s}");
    }

    /// Regression: above 1,200 tracks and vias every edit answered `not_computed`, and an agent
    /// routed shorts for hours without a word.
    #[test]
    fn an_edit_on_a_large_board_says_what_it_broke() {
        let mut b = Bench::new();
        b.e = Engine::in_memory(eak_bench::big_board::build(0));
        assert!(!small(b.e.project()));
        let t = b.e.project().pcb.tracks.values().next().unwrap().clone();
        let net = if t.net == "GND" { "+3V3" } else { "GND" };
        // Across the middle of a track of another net.
        let (x, y) = ((t.a.x + t.b.x) / 2, (t.a.y + t.b.y) / 2);
        let (dx, dy) = match (t.b.x - t.a.x).abs() > (t.b.y - t.a.y).abs() {
            true => (0, 500_000),
            false => (500_000, 0),
        };
        let from = json!({"x": x - dx, "y": y - dy});
        let to = json!({"x": x + dx, "y": y + dy});
        let short = json!({"layer": t.layer, "a": from, "b": to, "net": net});
        let r = b.ok("AddTrack", short.clone());
        let d = &r["delta"];
        assert!(d["not_computed"].is_null(), "{d}");
        assert!(d["new"]["by_rule"]["DRC-003"].as_u64() > Some(0), "{d}");
        assert_eq!(d["coverage"]["tier"], "fast");
        // Every rule of the tier ran or is named as left out for time.
        let named = |k: &str| d["coverage"][k].as_array().map_or(0, Vec::len);
        let all = named("rules_run") + named("rules_not_run_for_time");
        assert_eq!(all, eak_validation::fast::RULES.len(), "{d}");
        assert!(d["coverage"]["not_run"]
            .as_str()
            .unwrap()
            .contains("run_check"));
        let r = b.ok("DeleteTrack", json!({"track_id": r["created"][0]}));
        assert!(
            r["delta"]["fixed"]["by_rule"]["DRC-003"].as_u64() > Some(0),
            "{r}"
        );

        // The same track in a batch that may not bring a short is refused, and nothing changes.
        let revision = b.e.project().revision;
        let mut step = short;
        step["type"] = json!("AddTrack");
        let batch = json!({"commands": [step], "reject_if_new": ["DRC-002", "DRC-003"]});
        let r = b.call("Batch", batch);
        assert_eq!(r["error"]["details"]["gate"], "reject_if_new", "{r}");
        let first = &r["error"]["details"]["findings"][0];
        assert!(
            first["nets"].as_array().unwrap().contains(&json!(net)),
            "{r}"
        );
        assert_eq!(b.e.project().revision, revision);
        let offered = r["error"]["details"]["try"]["arguments"].clone();
        let r = b.ok("run_check", offered);
        assert_eq!(r["partial"], true, "{r}");
        let part = &r["reports"][0];
        assert_eq!(part["check"], "DRC-PARTIAL");
        // It starts with its causes too, and names a rule that did not run only in the coverage.
        let causes = part["causes"].as_array().unwrap();
        assert!(causes.iter().all(|c| c["findings"] != 0), "{part}");
        for f in part["findings"].as_array().unwrap() {
            assert!(causes.iter().any(|c| c["id"] == f["cause"]), "{f}");
        }
        assert!(!part["coverage"]["rules_not_run"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(r["summary"].as_str().unwrap().contains("NOT RUN"), "{r}");
    }

    /// A board with many parts and pours and almost no track.
    fn poured() -> Project {
        let mut p = eak_bench::big_board::build(0);
        p.pcb.vias.clear();
        while p.pcb.tracks.len() > 20 {
            p.pcb.tracks.pop_last();
        }
        assert!(p.pcb.footprints.len() > 600 && p.pcb.zones.len() > 90);
        p
    }

    /// Regression: the size of a board was the number of its tracks and vias, so every edit on a
    /// placed and poured board without routing ran every check twice, for minutes.
    #[test]
    fn a_board_of_parts_and_pours_is_not_a_small_one() {
        let mut b = Bench::new();
        b.e = Engine::in_memory(poured());
        assert!(!small(b.e.project()));
        let zone = b.e.project().pcb.zones.values().next().unwrap().clone();
        let at = |x: i64, y: i64| json!({"x": x * MM, "y": y * MM});
        let track = json!({"layer": zone.layer, "a": at(20, 20), "b": at(40, 20), "net": "+5V"});
        let r = b.ok("AddTrack", track);
        let d = &r["delta"];
        assert!(d["now"].is_null(), "{d}");
        assert_eq!(d["coverage"]["tier"], "fast", "{d}");
        assert!(d["coverage"]["not_run"].as_str().unwrap().contains("DFM"));
    }

    /// The limit covers the state before, the state after and the comparison, and holds in the
    /// middle of each. The rest of the bound is for a busy runner with an unoptimised build.
    #[test]
    fn the_checks_of_an_edit_end_when_their_time_is_up() {
        use std::io::Write;
        let p = poured();
        let t = p.pcb.tracks.values().next().unwrap().clone();
        let mut e = Engine::in_memory(p);
        let start = Instant::now();
        let watch = Watch::within(e.project(), Duration::from_secs(1));
        let mut spent = start.elapsed();
        let (x, y) = (t.a.x, t.a.y);
        let track = json!({"type": "AddTrack", "layer": t.layer, "net": t.net,
                           "a": {"x": x, "y": y}, "b": {"x": x + MM, "y": y}});
        let r = e.execute(eak_runtime::CommandRequest {
            expected_revision: e.project().revision,
            actor: eak_runtime::Actor::human(),
            command: serde_json::from_value(track).unwrap(),
            approval: None,
        });
        assert!(r.accepted, "{:?}", r.error);
        let start = Instant::now();
        let d = watch.delta(&e);
        spent += start.elapsed();
        writeln!(std::io::stderr(), "edit checks limited to 1 s: {spent:?}").ok();
        assert!(spent < Duration::from_secs(10), "{spent:?}");
        let named = |k: &str| d["coverage"][k].as_array().map_or(0, Vec::len);
        let (ran, left_out) = (named("rules_run"), named("rules_not_run_for_time"));
        assert_eq!(ran + left_out, eak_validation::fast::RULES.len(), "{d}");
        assert_eq!(d["partial"] == true, left_out > 0, "{d}");
    }

    /// Whatever the board, no time gives no verdict: the answer names every rule and says so.
    #[test]
    fn an_edit_without_time_for_checks_is_incomplete_and_not_clean() {
        for p in [poured(), Project::new("small")] {
            let watch = Watch::within(&p, Duration::ZERO);
            assert!(watch.before.is_none());
            let mut e = Engine::in_memory(p);
            let sheet = json!({"type": "AddSheet", "name": "More"});
            let r = e.execute(eak_runtime::CommandRequest {
                expected_revision: e.project().revision,
                actor: eak_runtime::Actor::human(),
                command: serde_json::from_value(sheet).unwrap(),
                approval: None,
            });
            assert!(r.accepted, "{:?}", r.error);
            let d = watch.delta(&e);
            assert_eq!(d["partial"], true, "{d}");
            assert!(d["summary"].as_str().unwrap().starts_with("INCOMPLETE"));
            assert_eq!(d["coverage"]["rules_run"], json!([]), "{d}");
            let left_out = d["coverage"]["rules_not_run_for_time"].as_array().unwrap();
            // The schematic changed, so ERC was due as well.
            assert_eq!(left_out.len(), eak_validation::fast::RULES.len() + 1, "{d}");
            assert!(left_out.contains(&json!("ERC")), "{d}");
        }
    }

    #[test]
    fn a_partial_check_is_no_evidence_and_refuses_what_it_does_not_know() {
        let mut b = Bench::new();
        let before = b.e.project().revision;
        b.ok("SetProjectName", json!({"name": "Other"}));
        let since = json!({"check": "drc", "tier": "fast", "since_revision": before});
        b.ok("run_check", since);
        let stored = b.root.join("f.eak").join("evidence");
        let any = std::fs::read_dir(stored).is_ok_and(|d| d.count() > 0);
        assert!(!any, "a partial run was stored as evidence");
        for wrong in [
            json!({"check": "erc", "tier": "fast"}),
            json!({"check": "drc", "tier": "quick"}),
            json!({"check": "drc", "rules": ["DRC-999"]}),
            json!({"check": "drc", "nets": ["NOPE"]}),
            json!({"check": "drc", "since_revision": 99}),
            json!({"check": "drc", "speed": "fast"}),
        ] {
            let r = b.call("run_check", wrong.clone());
            assert_eq!(r["error"]["code"], "invalid_arguments", "{wrong}: {r}");
        }
    }
}
