//! Stage gates for agents and the human waiver (ADR-0083). The gates themselves are computed by
//! `eak_intelligence::stage`; this module holds them in front of the harness tools, tells an agent
//! where the design stands, and records a person's decision to go ahead in spite of a gate.
//!
//! No tool records a waiver: `eak gate waive` needs an interactive terminal and a typed phrase,
//! like `eak design approve`. A waiver names the exact findings it accepts, so a new error is
//! never covered by an old one.

use crate::context::CallContext;
use crate::design::{append_jsonl, read_jsonl, FLOW_DIR};
use crate::proposal::ApplyMode;
use crate::tools::{ErrorCode, Fail};
use eak_core::Project;
use eak_intelligence::stage::{
    carries_pcb_sync, pcb_sync, release, unchecked_edit_before_sync, Gate, PCB_SYNC,
};
use eak_runtime::{store, Command, Engine};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

/// The harness tool that reports the stage.
pub const TOOL: &str = "design_stage";
/// Waivers, one JSON object per line, in the project's `design-flow` folder.
const WAIVERS: &str = "stage-waivers.jsonl";
/// Findings quoted in a refusal or a status; the total is always given.
const SHOWN: usize = 20;

fn refused(message: String, mut details: Value) -> Fail {
    details["gate"] = json!(PCB_SYNC);
    details["stage"] = json!("schematic");
    Fail(ErrorCode::Precondition, message, details)
}

fn gate_json(g: &Gate) -> Value {
    json!({
        "gate": g.gate,
        "clear": g.clear,
        "revision": g.revision,
        "checks": g.checks,
        "findings": g.findings.iter().take(SHOWN).collect::<Vec<_>>(),
        "findings_total": g.findings.len(),
        "fingerprint": g.fingerprint,
    })
}

/// A person's recorded decision to pass exactly this gate, if there is one.
fn waiver(dir: Option<&Path>, g: &Gate) -> Option<Value> {
    read_jsonl(&dir?.join(FLOW_DIR).join(WAIVERS))
        .into_iter()
        .rev()
        .find(|w| {
            w["gate"] == json!(g.gate)
                && w["fingerprint"] == json!(g.fingerprint)
                && w["approved_by"]
                    .as_str()
                    .is_some_and(|by| by.starts_with("human:"))
        })
}

/// Hold a PCB synchronisation until the schematic is verified: ERC evidence for the schematic as
/// it stands (ADR-0036) and no ERC or readability error now, unless a person waived them.
pub(crate) fn guard(engine: &Engine, ctx: &CallContext, command: &Command) -> Result<(), Fail> {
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
    if g.clear || waiver(engine.dir(), &g).is_some() {
        return Ok(());
    }
    let mut details = gate_json(&g);
    details["waiver"] = json!(format!(
        "only a person can waive this, in an interactive terminal: eak gate waive {} \"<reason>\"",
        g.fingerprint
    ));
    Err(refused(
        format!("PCB synchronisation refused: {}", g.message()),
        details,
    ))
}

/// Hold a manufacturing export that is not a draft until ERC and DRC have no error. There is no
/// waiver: an export with known errors is a draft.
pub(crate) fn release_guard(p: &Project) -> Result<(), Fail> {
    let g = release(p);
    if g.clear {
        return Ok(());
    }
    let mut details = gate_json(&g);
    details["stage"] = json!("pcb");
    Err(Fail(
        ErrorCode::Precondition,
        format!(
            "export refused: {}. Fix the findings, or export with draft true",
            g.message()
        ),
        details,
    ))
}

fn next_step(stage: &str) -> &'static str {
    match stage {
        "requirements" => "record requirements and a block diagram, then draw the first block",
        "schematic" => "run_check with erc and schematic_readability; fix what they report",
        "schematic_verified" => "set the board outline, then SyncSchematicToPcb",
        "pcb" => "place and route, then run_check with drc; fix what it reports",
        "pcb_verified" => "run_check with all, run_gates, then export_manufacturing",
        _ => "report what was exported and what is still unverified",
    }
}

/// `design_stage`: the furthest stage the project's own state supports, and what comes next.
pub(crate) fn status(engine: &Engine) -> Value {
    let p = engine.project();
    let (sync, rel) = (pcb_sync(p), release(p));
    let evidence = crate::agent_task::pcb_sync_gate(engine).err();
    let waived = waiver(engine.dir(), &sync);
    let verified = evidence.is_none() && (sync.clear || waived.is_some());
    let exported = engine
        .dir()
        .is_some_and(|d| d.join(format!("output/rev-{}", p.revision)).is_dir());
    let stage = if p.schematic.symbols.is_empty() {
        "requirements"
    } else if !verified {
        "schematic"
    } else if p.pcb.footprints.is_empty() {
        "schematic_verified"
    } else if !rel.clear {
        "pcb"
    } else if exported {
        "outputs"
    } else {
        "pcb_verified"
    };
    let mut sync = gate_json(&sync);
    sync["evidence_missing"] = json!(evidence);
    sync["waiver"] = json!(waived);
    json!({
        "revision": p.revision,
        "stage": stage,
        "next": next_step(stage),
        "gates": {"pcb_sync": sync, "release": gate_json(&rel)},
        "note": "verified means only that the checks named here report no error at this revision; it is not engineering sign-off",
    })
}

/// `eak gate waive <FINGERPRINT> <REASON>`: a person accepts the findings that hold the PCB gate.
/// Refused unless stdin is an interactive terminal and the typed phrase matches. Returns the
/// process exit code.
pub fn waive_cli(ctx: &CallContext, fp: &str, reason: &str) -> i32 {
    use std::io::{BufRead, IsTerminal};
    let Some(dir) = ctx.project.dir.as_ref() else {
        eprintln!("eak gate waive: no project (pass --project)");
        return 2;
    };
    if !std::io::stdin().is_terminal() {
        eprintln!("eak gate waive: needs an interactive terminal; a waiver is a human step and is not available to agents, MCP or `eak call`");
        return 1;
    }
    let env = crate::route::invoke(ctx, TOOL, &json!({}));
    let gate = &env["result"]["gates"][PCB_SYNC];
    if env["ok"] != json!(true) {
        eprintln!("eak gate waive: {}", env["error"]["message"]);
        return 1;
    }
    if gate["clear"] == json!(true) || gate["fingerprint"].as_str() != Some(fp) {
        eprintln!("eak gate waive: {fp} is not what holds the gate now; run `eak stage` and review the findings again");
        return 1;
    }
    println!(
        "{} error(s) hold the {PCB_SYNC} gate at revision {}:",
        gate["findings_total"], gate["revision"]
    );
    for f in gate["findings"].as_array().into_iter().flatten() {
        let rule = f["rule_id"].as_str().unwrap_or("?");
        let message = f["message"].as_str().unwrap_or("");
        println!("  {rule}: {message}");
    }
    println!("This records YOUR decision to take the schematic to the PCB with these errors. It does not fix them.");
    let phrase = format!("waive {fp}");
    print!("Type '{phrase}' to go ahead: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() || line.trim() != phrase {
        eprintln!("not waived");
        return 1;
    }
    let who = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let entry = json!({
        "ts_ms": store::now_ms() as u64,
        "gate": PCB_SYNC,
        "fingerprint": fp,
        "project_id": env["project"]["id"],
        "revision": gate["revision"],
        "reason": reason,
        "approved_by": format!("human:{who}"),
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
        assert_eq!(status(&e)["stage"], "schematic", "ERC has not run again");
        run_erc(&mut e, &ctx);
        assert_eq!(status(&e)["stage"], "schematic_verified");
        let r = call(&mut e, &ctx, "SyncSchematicToPcb", json!({}));
        assert_eq!(r["ok"], true, "{r}");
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
        let sync = Command::SyncSchematicToPcb;
        assert!(guard(&e, &ctx, &sync).is_err(), "an agent cannot waive");
        line["approved_by"] = json!("human:reviewer");
        assert!(append_jsonl(&file, &line).is_ok());
        assert!(guard(&e, &ctx, &sync).is_ok());
        assert_eq!(status(&e)["stage"], "schematic_verified");
        // One more unconnected part: new findings, so the old decision no longer covers them.
        let at = json!({"x": 152_400_000, "y": 101_600_000});
        let args = json!({"component_id": "R_0603", "position": at});
        call(&mut e, &ctx, "PlaceSymbol", args);
        run_erc(&mut e, &ctx);
        assert!(guard(&e, &ctx, &sync).is_err());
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

    #[test]
    fn a_release_export_needs_clean_checks_and_a_draft_does_not() {
        let (root, mut e, ctx, _) = blocked("export");
        let mut export = |args| call(&mut e, &ctx, "export_manufacturing", args);
        let r = export(json!({"draft": false}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
        assert_eq!(r["error"]["details"]["gate"], "release");
        let r = export(json!({"draft": "no"}));
        assert_eq!(r["error"]["code"], "invalid_arguments", "{r}");
        let dir = e.dir().unwrap().join("output");
        assert!(!dir.exists(), "a refused export writes nothing");
        let _ = std::fs::remove_dir_all(root);
    }
}
