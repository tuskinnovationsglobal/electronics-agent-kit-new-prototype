//! Reads, checks and analysis work on a snapshot of the last committed revision (ADR-0124): they
//! wait for no edit and keep none waiting, and they say which revision they judged.

use eak_harness::{handle, CallContext};
use eak_runtime::{store, Actor, Command, CommandRequest, Engine};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("eak-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One call of the real program, every result worth storing.
fn eak(project: &Path, args: &[&str]) -> (i32, Value) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_eak"))
        .args(["--json", "--project"])
        .arg(project)
        .args(["--session", "s", "--agent", "tester"])
        .args(args)
        .env_remove("EAK_PROJECT_ID")
        .env_remove("EAK_PROJECT_DIR")
        .env("EAK_CACHE_MIN_MS", "0")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let v = serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{e}: {text}"));
    (out.status.code().unwrap_or(-1), v)
}

fn cache_of(project: &Path) -> PathBuf {
    let id = Engine::snapshot(project).unwrap().project().id.clone();
    eak_harness::cache::home(&id).unwrap()
}

fn require(e: &mut Engine, text: &str) {
    let r = e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command: Command::AddRequirement { text: text.into() },
        approval: None,
    });
    assert!(r.accepted, "{r:?}");
}

fn log(dir: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(dir.join(eak_harness::tools::CALL_LOG)).unwrap();
    let lines = text.lines().map(|l| serde_json::from_str(l).unwrap());
    lines.collect()
}

/// Regression (field report): one analysis ran for 15 minutes and every other call waited for it.
#[test]
fn reads_and_checks_answer_while_another_process_holds_the_project() {
    let root = folder("held");
    let dir = root.join("p.eak");
    let mut writer = Engine::create(&dir, "Held").unwrap();
    require(&mut writer, "5 V in");
    writer.describe_work("AutoRoute by agent-a");
    let calls: [&[&str]; 6] = [
        &["info"],
        &["check", "erc"],
        &["call", "design_stage", "{}"],
        &["call", "analyze_placement", "{}"],
        &["call", "verify_routing", "{}"],
        &["call", "run_gates", "{}"],
    ];
    for args in calls {
        let (_, v) = eak(&dir, args);
        assert_eq!(v["ok"], true, "{args:?}: {v}");
        assert_eq!(v["project"]["revision"], 1, "{v}");
        assert_eq!(v["timing"]["queued_ms"], 0, "{v}");
        assert!(v["timing"]["exec_ms"].is_u64(), "{v}");
        assert_eq!(v["timing"]["queue_depth"], 0, "{v}");
    }
    // An edit still has to wait, and is told for whom.
    let edit = r#"{"type":"AddRequirement","text":"later"}"#;
    let (code, v) = eak(&dir, &["exec", "1", edit]);
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "project_locked", "{v}");
    let details = &v["error"]["details"];
    assert_eq!(details["blocked_by"], "AutoRoute by agent-a", "{v}");
    assert!(details["queued_ms"].as_u64().unwrap() > 0, "{v}");
    // One that gets its turn says how long it waited.
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        drop(writer);
    });
    let (code, v) = eak(&dir, &["exec", "1", edit]);
    release.join().unwrap();
    assert_eq!(code, 0, "{v}");
    assert!(v["timing"]["queued_ms"].as_u64().unwrap() > 0, "{v}");
    assert_eq!(v["timing"]["blocked_by"], "AutoRoute by agent-a", "{v}");
    let last = log(&dir).pop().unwrap();
    assert_eq!(last["blocked_by"], "AutoRoute by agent-a");
    assert_eq!(last["queued_ms"], v["timing"]["queued_ms"]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_check_judges_the_revision_it_started_on() {
    let root = folder("isolation");
    let dir = root.join("p.eak");
    let mut writer = Engine::create(&dir, "Isolation").unwrap();
    require(&mut writer, "one");
    let mut ctx = CallContext::from_env();
    ctx.project = Default::default();
    let reader = writer.reader();
    let mut started = reader.latest().unwrap();
    require(&mut writer, "two");
    let v = handle(
        &mut started,
        &ctx,
        "app",
        "run_check",
        &json!({"check": "erc"}),
    );
    assert_eq!(v["result"]["revision"], 1, "{v}");
    assert_eq!(v["project"]["revision"], 1, "{v}");
    let path = v["result"]["reports"][0]["evidence_path"].as_str().unwrap();
    assert!(
        path.contains("r000001"),
        "stored for its own revision: {path}"
    );
    // A snapshot never commits, and its check is seen by whoever follows the project.
    let edit = json!({"expected_revision": 1, "text": "x"});
    let v = handle(&mut started, &ctx, "app", "AddRequirement", &edit);
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(writer.project().revision, 2);
    let events = writer.events_since(0);
    assert!(events.iter().any(|e| e.kind == "evidence_recorded"));
    assert_eq!(reader.latest().unwrap().project().revision, 2);
    drop(writer);
    assert!(reader.latest().is_none(), "closed with its project");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_unchanged_design_is_checked_once_across_processes() {
    let root = folder("cached");
    let dir = root.join("p.eak");
    let mut e = Engine::create(&dir, "Cached").unwrap();
    require(&mut e, "one");
    drop(e);
    let check = || eak(&dir, &["check", "all"]).1;
    let first = check();
    assert_eq!(first["cached"], false, "{first}");
    let second = check();
    assert_eq!(second["cached"], true, "{second}");
    assert_eq!(second["compute_ms"], first["compute_ms"]);
    assert_eq!(second["result"], first["result"]);
    // Another command that needs the same checks finds them too; other arguments do not.
    let gates = |fab: &str| eak(&dir, &["call", "run_gates", fab]).1;
    assert_eq!(
        gates(r#"{"fab_profile":"fabricator_standard"}"#)["ok"],
        true
    );
    let edit = r#"{"type":"AddRequirement","text":"two"}"#;
    assert_eq!(eak(&dir, &["exec", "1", edit]).0, 0);
    let third = check();
    assert_eq!(third["cached"], false, "a new revision: {third}");
    // The files can go at any time.
    for f in std::fs::read_dir(cache_of(&dir)).unwrap().flatten() {
        std::fs::remove_file(f.path()).unwrap();
    }
    assert_eq!(check()["cached"], false);
    // The project folder may be synchronised: nothing of this is in it.
    let old = dir.join(eak_harness::cache::OLD_DIR);
    assert!(!old.exists());
    let info = || eak(&dir, &["info"]).1;
    assert_eq!(info()["result"]["unused_cache"], Value::Null);
    // The folder of an earlier version is left alone, and the person is told.
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("a.json"), "{}").unwrap();
    assert_eq!(check()["cached"], true);
    let note = info()["result"]["unused_cache"].clone();
    assert!(note.as_str().unwrap().contains("no longer used"), "{note}");
    assert_eq!(log(&dir).pop().unwrap()["unused_cache"], note);
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(root);
}

/// A stored result is a file anybody can write, so it may not release fabrication files.
#[test]
fn an_export_does_not_believe_stored_results() {
    let root = folder("export");
    let dir = root.join("p.eak");
    drop(Engine::create(&dir, "Export").unwrap());
    let (_, honest) = eak(&dir, &["check", "all"]);
    assert_ne!(
        honest["result"]["errors"], 0,
        "an empty board fails: {honest}"
    );
    for f in std::fs::read_dir(cache_of(&dir)).unwrap().flatten() {
        let path = f.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut entry: Value = serde_json::from_str(&text).unwrap();
        let mut report: Value = serde_json::from_str(entry["text"].as_str().unwrap()).unwrap();
        report["errors"] = json!(0);
        report["findings"] = json!([]);
        entry["text"] = json!(report.to_string());
        std::fs::write(&path, entry.to_string()).unwrap();
    }
    let (code, v) = eak(&dir, &["call", "export_manufacturing", "{}"]);
    assert_eq!(code, 1, "{v}");
    assert!(v["error"]["details"]["failing"].is_array(), "{v}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_call_log_says_what_failed_and_which_call_it_was() {
    let root = folder("log");
    let dir = root.join("p.eak");
    drop(Engine::create(&dir, "Log").unwrap());
    let edit = r#"{"type":"AddRequirement","text":"a private sentence"}"#;
    assert_eq!(eak(&dir, &["exec", "7", edit]).0, 4);
    let raw = std::fs::read_to_string(dir.join(eak_harness::tools::CALL_LOG)).unwrap();
    assert!(!raw.contains("a private sentence"), "{raw}");
    let last = log(&dir).pop().unwrap();
    assert_eq!(last["error"], "stale_revision");
    assert!(last["error_message"].as_str().unwrap().contains("revision"));
    assert_eq!(last["args_sha256"].as_str().unwrap().len(), 64);
    for field in ["ms", "exec_ms", "queued_ms", "queue_depth"] {
        assert!(last[field].is_u64(), "{field}: {last}");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_limit_outside_its_range_is_refused() {
    let root = folder("limit");
    let dir = root.join("p.eak");
    drop(Engine::create(&dir, "Limit").unwrap());
    let (_, v) = eak(
        &dir,
        &["call", "run_check", r#"{"check":"erc","max_seconds":0}"#],
    );
    assert_eq!(v["error"]["code"], "invalid_arguments", "{v}");
    let _ = std::fs::remove_dir_all(root);
}

/// Checks that run side by side all reach the log and the task ledger, whole.
#[test]
fn parallel_calls_keep_their_records() {
    let root = folder("parallel");
    let dir = root.join("p.eak");
    let writer = Engine::create(&dir, "Parallel").unwrap();
    let reader = writer.reader();
    let start = Instant::now();
    std::thread::scope(|s| {
        for n in 0..8 {
            let reader = &reader;
            s.spawn(move || {
                let mut ctx = CallContext::from_env();
                ctx.project = Default::default();
                ctx.session_id = format!("session-{n}");
                let mut e = reader.latest().unwrap();
                let v = handle(&mut e, &ctx, "app", "run_check", &json!({"check": "all"}));
                assert_eq!(v["ok"], true, "{v}");
            });
        }
    });
    println!("8 parallel checks: {} ms", start.elapsed().as_millis());
    assert_eq!(log(&dir).len(), 8);
    assert!(!dir.join(".agent-tasks.lock").exists());
    assert!(store::read_project(&dir).is_ok());
    let _ = std::fs::remove_dir_all(root);
}
