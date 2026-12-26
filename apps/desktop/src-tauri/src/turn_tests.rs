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

/// Regression (field report): a normal close of the window left every project's `.lock` behind, and
/// the next start called it an interrupted session.
#[test]
fn a_normal_end_of_the_app_releases_every_project() {
    let root = std::env::temp_dir().join(format!("eak-end-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dirs = ["a", "b"].map(|n| root.join(n));
    let s = Session::new(Index::in_memory());
    for d in &dirs {
        create_project(&s, &d.display().to_string(), "End").unwrap();
        assert!(d.join(".lock").exists());
    }
    let terminals = eak_terminal::Manager::new(Arc::new(|_| {}));
    end_session(&s, Some(&terminals));
    // The state is still alive here, as it is when the process exits.
    let next = Session::new(Index::in_memory());
    for d in &dirs {
        let path = d.display().to_string();
        assert_eq!(project_lock_state(&path).unwrap(), LockState::Unlocked);
        open_project(&next, &path, false).unwrap();
    }
    end_session(&next, None);
    let _ = std::fs::remove_dir_all(&root);
}

/// An edit that is still running when the app ends is an interruption: the lock stays for recovery,
/// and the app does not wait for ever.
#[test]
fn an_edit_that_outlives_the_app_keeps_the_lock() {
    let dir = std::env::temp_dir().join(format!("eak-end-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let s = Session::new(Index::in_memory());
    create_project(&s, &dir.display().to_string(), "Busy").unwrap();
    let (busy, _) = s.turn("AutoRoute by agent-b".into()).unwrap();
    let e = close_all_projects(&s, Duration::from_millis(100)).unwrap_err();
    assert!(e.contains("still running"), "{e}");
    assert!(dir.join(".lock").exists());
    drop(busy);
    close_all_projects(&s, Duration::from_millis(100)).unwrap();
    assert!(!dir.join(".lock").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
