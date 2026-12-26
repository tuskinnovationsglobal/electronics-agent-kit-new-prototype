//! Calls that arrive while the engine is busy (ADR-0124).

use super::*;
use serde_json::{json, Value};
use std::time::Duration;

fn call(s: &Session, dir: &Path, tool: &str, args: Value) -> Value {
    let mut context = eak_harness::CallContext::from_env();
    context.project.dir = Some(dir.to_path_buf());
    context.project.id = None;
    context.agent = "agent-a".into();
    let req = eak_harness::endpoint::Request {
        token: String::new(),
        tool: tool.into(),
        args,
        context,
    };
    harness_call(s, &req, &|_| {})
}

/// Regression (field report): while one call ran, no other call of any agent was answered.
#[test]
fn reads_answer_while_the_engine_is_busy_and_an_edit_says_what_it_waited_for() {
    let dir = std::env::temp_dir().join(format!("eak-turn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let s = Session::new(Index::in_memory());
    create_project(&s, &dir.display().to_string(), "Turn").unwrap();
    std::thread::scope(|scope| {
        let (busy, _) = s.turn("AutoRoute by agent-b".into()).unwrap();
        for (tool, args) in [
            ("project_info", json!({})),
            ("run_check", json!({"check": "erc"})),
            ("design_stage", json!({})),
        ] {
            // On this thread the engine lock is held: waiting for it would never end.
            let v = call(&s, &dir, tool, args);
            assert_eq!(v["ok"], true, "{v}");
            assert_eq!(v["timing"]["queued_ms"], 0, "{v}");
        }
        let edit = scope.spawn(|| {
            let args = json!({"expected_revision": 0, "text": "5 V in"});
            call(&s, &dir, "AddRequirement", args)
        });
        std::thread::sleep(Duration::from_millis(300));
        drop(busy);
        let v = edit.join().unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["timing"]["blocked_by"], "AutoRoute by agent-b", "{v}");
        assert_eq!(v["timing"]["queue_depth"], 1, "{v}");
        assert!(v["timing"]["queued_ms"].as_u64().unwrap() > 0, "{v}");
    });
    // The next read sees the edit, and a closed project is no longer read.
    let v = call(&s, &dir, "project_info", json!({}));
    assert_eq!(v["result"]["revision"], 1, "{v}");
    close_project(&s).unwrap();
    let v = call(&s, &dir, "project_info", json!({}));
    assert_eq!(v["error"]["code"], "no_project", "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}
