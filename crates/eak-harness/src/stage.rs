//! Stage gates for agents and the human waiver (ADR-0083, ADR-0102). The PCB gate is computed by
//! `eak_intelligence::stage`, the routing and release gates and the next call by [`crate::flow`];
//! this module holds them in front of the harness tools, tells an agent where the design stands,
//! and records a person's decision to go ahead in spite of a gate.
//!
//! No tool records a waiver: `eak gate waive` needs an interactive terminal and a typed phrase,
//! like `eak design approve`. A waiver names the exact findings it accepts, so a new error is
//! never covered by an old one.

use crate::context::CallContext;
use crate::design::{append_jsonl, read_jsonl, FLOW_DIR};
use crate::flow::{self, Facts, Release};
use crate::proposal::ApplyMode;
use crate::tools::{ErrorCode, Fail};
use eak_core::Project;
use eak_intelligence::stage::{
    carries_pcb_sync, pcb_sync, unchecked_edit_before_sync, Gate, PCB_SYNC,
};
use eak_manufacturing::GateWaiver;
use eak_runtime::{store, Command, Engine};
use serde_json::{json, Value};
use std::path::Path;

/// The harness tool that reports the stage.
pub const TOOL: &str = "design_stage";
const RELEASE: &str = "release";
/// Waivers, one JSON object per line, in the project's `design-flow` folder.
pub(crate) const WAIVERS: &str = "stage-waivers.jsonl";
/// Findings quoted in a refusal or a status; the total is always given.
const SHOWN: usize = 20;

fn refused(message: String, mut details: Value) -> Fail {
    details["gate"] = json!(PCB_SYNC);
    details["stage"] = json!("schematic");
    Fail(ErrorCode::Precondition, message, details)
}

fn gate_json(engine: &Engine, g: &Gate, all: bool) -> Value {
    let mut findings = g.findings.clone();
    findings.truncate(if all { usize::MAX } else { SHOWN });
    for f in &mut findings {
        crate::provenance::explain(engine, f);
    }
    json!({
        "gate": g.gate,
        "clear": g.clear,
        "revision": g.revision,
        "checks": g.checks,
        "findings": findings,
        "findings_total": g.findings.len(),
        "fingerprint": g.fingerprint,
    })
}

/// A person's recorded decision to pass exactly this gate, if there is one.
fn waiver(dir: Option<&Path>, gate: &str, fingerprint: &str) -> Option<Value> {
    read_jsonl(&dir?.join(FLOW_DIR).join(WAIVERS))
        .into_iter()
        .rev()
        .find(|w| {
            w["gate"] == json!(gate)
                && w["fingerprint"] == json!(fingerprint)
                && w["approved_by"]
                    .as_str()
                    .is_some_and(|by| by.starts_with("human:"))
        })
}

/// Hold a PCB synchronisation until the schematic is verified: ERC evidence for the schematic as
/// it stands (ADR-0036) and no ERC or readability error now, unless a person waived them.
/// An automatic routing run is narrowed to what the routing gate lets through (ADR-0122); the
/// answer says what is held back, or is null.
pub(crate) fn guard(
    engine: &Engine,
    ctx: &CallContext,
    command: &mut Command,
) -> Result<Value, Fail> {
    let held = crate::routing_gate::admit(engine.project(), engine.dir(), command)?;
    sync_guard(engine, ctx, command)?;
    Ok(held)
}

fn sync_guard(engine: &Engine, ctx: &CallContext, command: &Command) -> Result<(), Fail> {
    if !carries_pcb_sync(command) {
        return Ok(());
    }
    crate::agent_task::pcb_sync_gate(engine).map_err(|why| {
        let needs = [
            "committed schematic symbols",
            "ERC run since the last schematic change",
        ];
        refused(why, json!({"needs": needs}))
    })?;
    if let Some(edit) = unchecked_edit_before_sync(command) {
        return Err(refused(
            format!("PCB synchronisation refused: {edit} comes before it in the same batch and has not been checked; apply the schematic edits first, run `run_check` with check=erc and `schematic_readability`, then synchronise"),
            json!({"needs": ["schematic edits applied and checked first"]}),
        ));
    }
    let p = engine.project();
    if ctx.apply_mode == ApplyMode::Propose {
        if let Some((view, id)) = crate::proposal::session_view(engine, ctx) {
            let q = view.project();
            if q.schematic != p.schematic || q.library != p.library {
                return Err(refused(
                    format!("PCB synchronisation refused: proposal {id} holds schematic changes that no one has applied; call `proposal_submit`, and synchronise once a person has applied them and `run_check` with check=erc is clean"),
                    json!({"proposal_id": id, "needs": ["the proposal applied by a person"]}),
                ));
            }
        }
    }
    let g = pcb_sync(p);
    if g.clear || waiver(engine.dir(), PCB_SYNC, &g.fingerprint).is_some() {
        return Ok(());
    }
    let mut details = gate_json(engine, &g, false);
    details["waiver"] = json!(format!(
        "only a person can waive this, in an interactive terminal: eak gate waive {} \"<reason>\"",
        g.fingerprint
    ));
    Err(refused(
        format!("PCB synchronisation refused: {}", g.message()),
        details,
    ))
}

/// A person accepted the checks that could not run. An error is never covered.
fn release_waiver(dir: Option<&Path>, r: &Release) -> Option<Value> {
    if r.failing {
        return None;
    }
    waiver(dir, RELEASE, &r.fingerprint)
}

/// Hold a manufacturing export that is not a draft while the exporter would mark it DRAFT: a check
/// fails, or could not run. A person can accept the second kind, never the first.
pub(crate) fn release_guard(engine: &Engine) -> Result<(), Fail> {
    let r = flow::release(engine);
    if r.clear || release_waiver(engine.dir(), &r).is_some() {
        return Ok(());
    }
    let mut details = r.json(engine, false);
    details["stage"] = json!("pcb");
    details["next"] =
        json!("design_stage {}, or export a draft: export_manufacturing {\"draft\":true}");
    if !r.failing {
        details["waiver"] = json!(format!(
            "no check fails, but some could not run. Only a person can accept that, in an interactive terminal: eak gate waive {} \"<reason>\"",
            r.fingerprint
        ));
    }
    Err(Fail(
        ErrorCode::Precondition,
        format!(
            "export refused: {}. Fix them, or export with draft true",
            r.message()
        ),
        details,
    ))
}

/// A call this long outlives many clients: the next `design_stage` repeats how it ended.
const LONG_CALL_MS: u64 = 60_000;

/// The last call of the project if it was a long one, for a caller that stopped waiting for it.
fn long_call(engine: &Engine) -> Value {
    let Some(dir) = engine.dir() else {
        return Value::Null;
    };
    let calls = read_jsonl(&dir.join(crate::tools::CALL_LOG));
    let last = calls.iter().rev().find(|c| c["tool"] != json!(TOOL));
    let Some(c) = last.filter(|c| c["ms"].as_u64().is_some_and(|ms| ms >= LONG_CALL_MS)) else {
        return Value::Null;
    };
    json!({
        "tool": c["tool"],
        "seconds": c["ms"].as_u64().unwrap_or(0) / 1000,
        "ok": c["ok"],
        "error": c["error"],
        "revision": c["revision"],
        "note": "this call ran to its end, also if the program that sent it stopped waiting; do not send it again without a reason",
    })
}

/// Declared controlled impedances and the signal layers whose stack-up gives none: known before a
/// track is laid. Null when no impedance is declared.
fn impedance_layers(p: &eak_core::Project) -> Value {
    use eak_engineering::impedance::unmodelled;
    let c = &p.constraints;
    let pairs = c.diff_pairs.iter().filter_map(|d| {
        let ohm = d.target_zdiff_ohm?;
        Some((format!("{}/{}", d.positive, d.negative), ohm, true))
    });
    let classes = c.net_classes.iter().filter(|n| !n.nets.is_empty());
    let classes = classes.filter_map(|n| Some((n.name.clone(), n.target_z0_ohm?, false)));
    let targets: Vec<(String, f64, bool)> = pairs.chain(classes).collect();
    if targets.is_empty() {
        return Value::Null;
    }
    let layers = |pair: bool| -> Vec<Value> {
        if !targets.iter().any(|t| t.2 == pair) {
            return vec![];
        }
        let found = unmodelled(&p.pcb.board.stackup, pair);
        found
            .iter()
            .map(|(l, missing)| json!({"layer": l.name(), "needs": missing}))
            .collect()
    };
    json!({
        "targets": targets.iter().map(|(name, ohm, pair)| json!({
            "name": name, "ohm": ohm, "kind": if *pair { "differential" } else { "single_ended" },
        })).collect::<Vec<_>>(),
        "layers_without_a_differential_model": layers(true),
        "layers_without_a_single_ended_model": layers(false),
        "next": "calc_impedance gives width and gap for a target on each layer; keep a net off a layer listed here, or its impedance check stays UNKNOWN",
    })
}

/// `design_stage`: the furthest stage the project's own state supports, what holds each gate, and
/// the one call to make next. `full` prints everything that holds a gate.
pub(crate) fn status(engine: &Engine, full: bool) -> Value {
    let p = engine.project();
    let (sync, rel) = (pcb_sync(p), flow::release(engine));
    let evidence = crate::agent_task::pcb_sync_gate(engine).err();
    let waived = waiver(engine.dir(), PCB_SYNC, &sync.fingerprint);
    let accepted = release_waiver(engine.dir(), &rel);
    let verified = evidence.is_none() && (sync.clear || waived.is_some());
    let released = rel.clear || accepted.is_some();
    let folder = crate::tools::package_folder(p.revision, rel.clear);
    let exported = engine
        .dir()
        .is_some_and(|d| d.join("output").join(folder).is_dir());
    let stage = if p.schematic.symbols.is_empty() {
        "requirements"
    } else if !verified {
        "schematic"
    } else if p.pcb.footprints.is_empty() {
        "schematic_verified"
    } else if !released {
        "pcb"
    } else if exported {
        "outputs"
    } else {
        "pcb_verified"
    };
    let next = flow::step(engine, &Facts::of(p), verified, released);
    let routing = crate::routing_gate::Gate::of(p, engine.dir(), None).json();
    let mut sync = gate_json(engine, &sync, full);
    sync["clear"] = json!(sync["clear"] == json!(true) && evidence.is_none());
    sync["evidence_missing"] = json!(evidence);
    sync["waiver"] = json!(waived);
    let mut release = rel.json(engine, full);
    release["waiver"] = json!(accepted);
    release["routing_waivers"] = json!(routing_waivers(engine.dir(), p));
    // A budget is for planning: once every part stands on the board, the placement answers it.
    let planning = !p.schematic.symbols.is_empty()
        && (p.pcb.footprints.is_empty() || !p.unplaced().is_empty());
    let budget = planning.then(|| eak_engineering::area_budget::budget(p));
    let warnings = budget.as_ref().map_or(vec![], |b| b.warnings.clone());
    json!({
        "revision": p.revision,
        "stage": stage,
        "warnings": warnings,
        "area_budget": budget,
        "last_long_call": long_call(engine),
        "next": next.json(p),
        "controlled_impedance": impedance_layers(p),
        "gates": {
            "pcb_sync": sync,
            "routing": routing,
            "release": release,
        },
        "note": "a gate is clear only when every check behind it ran and none failed; clear is not engineering sign-off",
    })
}

/// What a person waived at the routing gate, for gate reports and the release manifest (ADR-0122).
/// It changes no verdict: DRC and the release gate still judge the finding.
pub fn routing_waivers(dir: Option<&Path>, p: &Project) -> Vec<GateWaiver> {
    crate::routing_gate::waivers(dir, p)
}

/// `eak gate waive <FINGERPRINT> <REASON>`: a person accepts the findings that hold the PCB gate,
/// or the checks behind the release gate that could not run. With finding ids or `part:REF` in place of
/// the fingerprint: the placement findings that hold the routing gate (ADR-0122).
/// Refused unless stdin is an interactive terminal and the typed phrase matches. Returns the
/// process exit code.
pub fn waive_cli(ctx: &CallContext, fp: &str, reason: &str) -> i32 {
    use std::io::IsTerminal;
    let Some(dir) = ctx.project.dir.as_ref() else {
        eprintln!("eak gate waive: no project (pass --project)");
        return 2;
    };
    if !std::io::stdin().is_terminal() {
        eprintln!("eak gate waive: needs an interactive terminal; a waiver is a human step and is not available to agents, MCP or `eak call`");
        return 1;
    }
    if crate::routing_gate::names_findings(fp) {
        return crate::routing_gate::waive_cli(ctx, dir, fp, reason);
    }
    let env = crate::route::invoke(ctx, TOOL, &json!({"full": true}));
    let gates = &env["result"]["gates"];
    let name = [PCB_SYNC, RELEASE]
        .into_iter()
        .find(|g| gates[*g]["fingerprint"].as_str() == Some(fp));
    let gate = &gates[name.unwrap_or(PCB_SYNC)];
    if env["ok"] != json!(true) {
        eprintln!("eak gate waive: {}", env["error"]["message"]);
        return 1;
    }
    let Some(name) = name.filter(|_| gate["clear"] != json!(true)) else {
        eprintln!("eak gate waive: {fp} is not what holds the gate now; run `eak stage` and review the findings again");
        return 1;
    };
    if gate["failing"] == json!(true) {
        eprintln!("eak gate waive: checks behind the release fail; errors are fixed or exported as a draft, never waived");
        return 1;
    }
    if name == PCB_SYNC && gate["findings_total"] == json!(0) {
        eprintln!("eak gate waive: there is no finding to waive; run `eak check erc`");
        return 1;
    }
    println!(
        "The {name} gate is held at revision {} by:",
        gate["revision"]
    );
    for row in gate["gates"].as_array().into_iter().flatten() {
        println!(
            "  [{}] {}: {} reason(s)",
            row["state"].as_str().unwrap_or("?"),
            row["gate"].as_str().unwrap_or("?"),
            row["reasons"]
        );
    }
    for why in gate["blocked_by"].as_array().into_iter().flatten() {
        println!("  {}", why.as_str().unwrap_or(""));
    }
    for f in gate["findings"].as_array().into_iter().flatten() {
        let rule = f["rule_id"].as_str().unwrap_or("?");
        let message = f["message"].as_str().unwrap_or("");
        println!("  {rule}: {message}");
    }
    println!("This records YOUR decision to go on in spite of this. It fixes and checks nothing.");
    let who = match crate::approval::confirmed("gate waive", &format!("waive {fp}")) {
        Ok(who) => who,
        Err(code) => return code,
    };
    let entry = json!({
        "ts_ms": store::now_ms() as u64,
        "gate": name,
        "fingerprint": fp,
        "project_id": env["project"]["id"],
        "revision": gate["revision"],
        "reason": reason,
        "approved_by": who,
        "via": "eak gate waive (interactive terminal)",
    });
    match append_jsonl(&dir.join(FLOW_DIR).join(WAIVERS), &entry) {
        Ok(()) => {
            println!("waived; a new or changed error needs a new decision");
            0
        }
        Err(Fail(_, m, _)) => {
            eprintln!("eak gate waive: {m}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::handle;

    fn call(e: &mut Engine, ctx: &CallContext, tool: &str, mut args: Value) -> Value {
        args["expected_revision"] = json!(e.project().revision);
        handle(e, ctx, "direct", tool, &args)
    }

    fn run_erc(e: &mut Engine, ctx: &CallContext) {
        let r = handle(e, ctx, "direct", "run_check", &json!({"check": "erc"}));
        assert_eq!(r["ok"], true, "{r}");
    }

    /// A project with one unconnected resistor and stored ERC evidence.
    fn blocked(name: &str) -> (std::path::PathBuf, Engine, CallContext, String) {
        let root = std::env::temp_dir().join(format!("eak-stage-{name}-{}", store::now_ms()));
        let mut e = Engine::create(&root.join("s.eak"), "Stage").unwrap();
        let mut ctx = CallContext::from_env();
        ctx.project = Default::default();
        ctx.apply_mode = ApplyMode::Apply;
        let at = json!({"x": 101_600_000, "y": 101_600_000});
        let args = json!({"component_id": "R_0603", "position": at});
        let r = call(&mut e, &ctx, "PlaceSymbol", args);
        let id = r["result"]["created"][0].as_str().unwrap().to_string();
        run_erc(&mut e, &ctx);
        (root, e, ctx, id)
    }

    #[test]
    fn errors_hold_the_sync_until_they_are_fixed() {
        let (root, mut e, ctx, id) = blocked("fix");
        let r = call(&mut e, &ctx, "SyncSchematicToPcb", json!({}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        let d = &r["error"]["details"];
        assert_eq!(d["gate"], "pcb_sync");
        assert_eq!(d["checks"][0]["check"], "erc");
        assert_eq!(d["checks"][0]["errors"], 2);
        let run = d["checks"][0]["run"].as_str().unwrap();
        assert!(run.contains("run_check"), "{run}");
        assert!(d["waiver"].as_str().unwrap().contains("eak gate waive"));
        for pin in ["1", "2"] {
            let args = json!({"symbol_id": id, "pin": pin});
            let r = call(&mut e, &ctx, "SetNoConnect", args);
            assert_eq!(r["ok"], true, "{r}");
        }
        assert_eq!(
            status(&e, false)["stage"],
            "schematic",
            "ERC has not run again"
        );
        run_erc(&mut e, &ctx);
        assert_eq!(status(&e, false)["stage"], "schematic_verified");
        let r = call(&mut e, &ctx, "SyncSchematicToPcb", json!({}));
        assert_eq!(r["ok"], true, "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_layer_without_an_impedance_model_is_named_before_routing() {
        let (root, mut e, ctx, _) = blocked("impedance");
        assert_eq!(status(&e, false)["controlled_impedance"], Value::Null);
        let args = json!({"count": 4, "reset": true});
        let r = call(&mut e, &ctx, "SetLayerCount", args);
        assert_eq!(r["ok"], true, "{r}");
        let pair = json!({"positive": "N_R1_1", "negative": "N_R1_2", "target_zdiff_ohm": 100.0});
        let r = call(&mut e, &ctx, "SetDiffPair", json!({"rule": pair}));
        assert_eq!(r["ok"], true, "{r}");
        let v = status(&e, false)["controlled_impedance"].clone();
        assert_eq!(v["targets"][0]["ohm"], 100.0, "{v}");
        let bare = &v["layers_without_a_differential_model"];
        assert_eq!(bare, &json!([]), "{v}");
        // Two signal layers and no plane: nothing to refer an impedance to.
        let args = json!({"count": 2, "reset": true});
        let r = call(&mut e, &ctx, "SetLayerCount", args);
        assert_eq!(r["ok"], true, "{r}");
        let v = status(&e, false)["controlled_impedance"].clone();
        let bare = &v["layers_without_a_differential_model"];
        assert_eq!(bare[0]["layer"], "F.Cu", "{v}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_waiver_passes_exactly_the_findings_a_person_saw() {
        let (root, mut e, ctx, _) = blocked("waive");
        let g = pcb_sync(e.project());
        let file = e.dir().unwrap().join(FLOW_DIR).join(WAIVERS);
        let mut line =
            json!({"gate": PCB_SYNC, "fingerprint": g.fingerprint, "approved_by": "agent:x"});
        assert!(append_jsonl(&file, &line).is_ok());
        let mut sync = Command::SyncSchematicToPcb;
        assert!(guard(&e, &ctx, &mut sync).is_err(), "an agent cannot waive");
        line["approved_by"] = json!("human:reviewer");
        assert!(append_jsonl(&file, &line).is_ok());
        assert!(guard(&e, &ctx, &mut sync).is_ok());
        assert_eq!(status(&e, false)["stage"], "schematic_verified");
        // One more unconnected part: new findings, so the old decision no longer covers them.
        let at = json!({"x": 152_400_000, "y": 101_600_000});
        let args = json!({"component_id": "R_0603", "position": at});
        call(&mut e, &ctx, "PlaceSymbol", args);
        run_erc(&mut e, &ctx);
        assert!(guard(&e, &ctx, &mut sync).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn proposed_schematic_edits_are_applied_before_the_board() {
        let (root, mut e, mut ctx, id) = blocked("propose");
        ctx.apply_mode = ApplyMode::Propose;
        let args = json!({"symbol_id": id, "pin": "1"});
        let r = call(&mut e, &ctx, "SetNoConnect", args);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&mut e, &ctx, "SyncSchematicToPcb", json!({}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        assert!(r["error"]["details"]["proposal_id"].is_string(), "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Regression: a board too small for its parts was found out after the synchronisation.
    #[test]
    fn the_stage_says_before_the_synchronisation_that_the_parts_do_not_fit() {
        let stage = |w: f64, h: f64| {
            let p = eak_runtime::fixtures::parts_on_sheets(60, 3, w, h);
            status(&Engine::in_memory(p), false)
        };
        let s = stage(20.0, 15.0);
        let b = &s["area_budget"];
        assert_eq!(b["fit"], "too_small", "{b}");
        assert_eq!(b["sheets"].as_array().unwrap().len(), 3);
        assert!(b["sheets"][0]["total_mm2"].as_f64().unwrap() > 0.0, "{b}");
        let warning = s["warnings"][0].as_str().unwrap();
        assert!(
            warning.contains("enlarge the board to at least"),
            "{warning}"
        );
        let size = &b["smallest_board_top_only_mm"];
        let (w, h) = (size[0].as_f64().unwrap(), size[1].as_f64().unwrap());
        let s = stage(w, h);
        assert_eq!(s["area_budget"]["fit"], "fits", "{s}");
        assert_eq!(s["warnings"], json!([]));
    }

    #[test]
    fn a_failing_design_gets_no_package_not_even_a_draft() {
        let (root, mut e, ctx, _) = blocked("export");
        let mut export = |args| call(&mut e, &ctx, "export_manufacturing", args);
        let r = export(json!({"draft": false}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        assert_eq!(r["error"]["details"]["gate"], "release");
        let r = export(json!({"draft": true}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        assert!(
            r["error"]["message"]
                .as_str()
                .unwrap()
                .contains("ERC 2 error(s)"),
            "{r}"
        );
        let r = export(json!({"draft": "no"}));
        assert_eq!(r["error"]["code"], "invalid_arguments", "{r}");
        let dir = e.dir().unwrap().join("output");
        assert!(!dir.exists(), "a refused export writes nothing");
        let _ = std::fs::remove_dir_all(root);
    }
}
