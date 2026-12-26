//! Long calls as jobs, and an MCP client whose short calls do not wait for its long ones
//! (ADR-0124).

use eak_harness::{handle, CallContext};
use eak_runtime::Engine;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const ID: &str = "job_0123456789abcdef";

fn project(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("eak-{name}-{}", uuid::Uuid::new_v4().simple()));
    let dir = root.join("p.eak");
    drop(Engine::create(&dir, "Jobs").unwrap());
    (root, dir)
}

fn call(project: &Path, tool: &str, args: Value) -> (i32, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_eak"))
        .args(["--json", "--project"])
        .arg(project)
        .args(["call", tool, &args.to_string()])
        .env_remove("EAK_PROJECT_ID")
        .env_remove("EAK_PROJECT_DIR")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let v = serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{e}: {text}"));
    (out.status.code().unwrap_or(-1), v)
}

fn jobs(project: &Path) -> PathBuf {
    let id = Engine::snapshot(project).unwrap().project().id.clone();
    let d = eak_harness::cache::home(&id).unwrap().join("jobs");
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn one_blocking_call_is_enough_and_a_job_can_be_asked_about() {
    let (root, dir) = project("job");
    // Time enough: the answer is the tool's own, no job to follow.
    let (_, v) = call(&dir, "run_check", json!({"check": "all", "wait_s": 120}));
    assert_eq!(v["result"]["reports"].as_array().unwrap().len(), 4, "{v}");
    // No time at all: a job, which is not a result.
    let (code, v) = call(&dir, "run_check", json!({"check": "all", "wait_s": 0}));
    assert_eq!(code, 5, "{v}");
    let r = &v["result"];
    assert_eq!(
        (&r["state"], &r["errors"]),
        (&json!("running"), &Value::Null)
    );
    let id = r["job_id"].as_str().unwrap();
    let (code, v) = call(&dir, "job_status", json!({"job_id": id, "wait_s": 120}));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["result"]["state"], "done", "{v}");
    let reports = &v["result"]["answer"]["result"]["reports"];
    assert_eq!(reports.as_array().unwrap().len(), 4, "{v}");
    // Cancelling what has ended changes nothing.
    let (_, v) = call(&dir, "job_cancel", json!({ "job_id": id }));
    assert_eq!(v["result"]["state"], "done", "{v}");
    let (_, v) = call(&dir, "job_status", json!({}));
    assert_eq!(v["result"]["jobs"].as_array().unwrap().len(), 2, "{v}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_cancelled_job_stops_and_is_no_pass() {
    let (root, dir) = project("cancel");
    let files = jobs(&dir);
    std::fs::write(files.join(format!("{ID}.cancel")), "true").unwrap();
    let mut ctx = CallContext::from_env();
    ctx.project = Default::default();
    ctx.job = Some(ID.into());
    let mut e = Engine::snapshot(&dir).unwrap();
    for (tool, args) in [
        ("run_check", json!({"check": "all"})),
        ("render_schematic", json!({})),
        ("thermal_analysis", json!({})),
    ] {
        let v = handle(&mut e, &ctx, "direct", tool, &args);
        let r = &v["result"];
        assert_eq!(r["stopped_by"], "cancelled", "{v}");
        assert_eq!((&r["partial"], &r["errors"]), (&json!(true), &Value::Null));
        assert_eq!(r["complete"], false, "{v}");
    }
    let _ = std::fs::remove_dir_all(root);
}

/// The caller reads the answer from a pipe; the job must not hold that pipe open.
#[test]
fn the_answer_does_not_wait_for_the_job() {
    let (root, dir) = project("pipe");
    // While this holds the project, the job's edit waits for it.
    let holder = Engine::open(&dir, false).unwrap();
    let args = json!({"expected_revision": 0, "wait_s": 0});
    let (code, v) = call(&dir, "AutoRoute", args);
    assert_eq!(code, 5, "{v}");
    let id = v["result"]["job_id"].as_str().unwrap();
    let (_, now) = call(&dir, "job_status", json!({ "job_id": id }));
    assert_eq!(now["result"]["state"], "running", "{now}");
    let (_, v) = call(&dir, "job_status", json!({"job_id": id, "wait_s": 60}));
    assert_eq!(v["result"]["state"], "failed", "{v}");
    assert_eq!(
        v["result"]["answer"]["error"]["code"], "project_locked",
        "{v}"
    );
    drop(holder);
    let _ = std::fs::remove_dir_all(root);
}

fn record(dir: &Path, tool: &str, pid: u32) {
    let record = json!({"id": ID, "tool": tool, "args": {}, "context": CallContext::from_env(),
        "pid": pid, "started_ms": 1});
    std::fs::write(jobs(dir).join(format!("{ID}.json")), record.to_string()).unwrap();
}

#[test]
fn a_job_whose_process_died_is_lost_and_an_edit_is_not_cancelled() {
    let (root, dir) = project("lost");
    record(&dir, "run_check", 4_000_000_000);
    let (_, v) = call(&dir, "job_status", json!({"job_id": ID, "wait_s": 60}));
    assert_eq!(v["result"]["state"], "lost", "{v}");
    record(&dir, "AutoRoute", std::process::id());
    let (_, v) = call(&dir, "job_status", json!({ "job_id": ID }));
    assert_eq!(v["result"]["state"], "running", "{v}");
    let (_, v) = call(&dir, "job_cancel", json!({ "job_id": ID }));
    assert_eq!(v["error"]["code"], "precondition", "{v}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_id_that_is_no_job_id_is_refused() {
    let (root, dir) = project("id");
    for id in ["../../project", "job_0", "job_0123456789abcdeg", ""] {
        let (_, v) = call(&dir, "job_status", json!({ "job_id": id }));
        assert_eq!(v["error"]["code"], "not_found", "{id}: {v}");
    }
    let (_, v) = call(
        &dir,
        "run_check",
        json!({"check": "erc", "wait_s": 100_000}),
    );
    assert_eq!(v["error"]["code"], "invalid_arguments", "{v}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_mcp_client_can_ask_again_before_a_long_call_is_answered() {
    let (root, dir) = project("mcp");
    let mut child = Command::new(env!("CARGO_BIN_EXE_eak-mcp"))
        .env("EAK_PROJECT_DIR", &dir)
        .env_remove("EAK_PROJECT_ID")
        .env_remove("EAK_AGENT_TOOL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let request = |id: u32, name: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    };
    let calls = [
        request(1, "run_check", json!({"check": "all"})),
        request(2, "run_check", json!({"check": "all", "wait_s": 60})),
        request(3, "project_info", json!({})),
    ];
    for c in &calls {
        writeln!(stdin, "{c}").unwrap();
    }
    // The end of the input does not lose the answers still being worked on.
    drop(stdin);
    let mut seen = std::collections::BTreeSet::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(v["result"]["isError"], false, "{v}");
        seen.insert(v["id"].as_u64().unwrap());
    }
    assert_eq!(seen, [1, 2, 3].into());
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(root);
}
