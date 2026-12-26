//! Approval requests through the app (ADR-0131): an agent's harness call opens a request, the
//! person decides it with the window's commands, and the agent's next calls see the answer. The
//! endpoint agents use cannot decide.

use eak_desktop::approvals::{approval_decide, approval_requests};
use eak_desktop::*;
use eak_harness::endpoint::Request;
use eak_harness::proposal::ApplyMode;
use eak_harness::CallContext;
use eak_runtime::index::Index;
use serde_json::{json, Value};
use std::path::Path;

fn call(s: &Session, dir: &Path, agent: &str, tool: &str, args: Value) -> Value {
    let mut context = CallContext::from_env();
    context.project.dir = Some(dir.to_path_buf());
    context.project.id = None;
    context.session_id = format!("{agent}-session");
    context.agent = agent.into();
    context.apply_mode = ApplyMode::Apply;
    let request = Request {
        token: String::new(),
        tool: tool.into(),
        args,
        context,
    };
    harness_call(s, &request, &|_| {})
}

#[test]
fn an_agent_asks_the_person_decides_and_the_agent_receives_it() {
    let dir = std::env::temp_dir().join(format!("eak-approvals-ipc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let s = Session::new(Index::in_memory());
    let snap = create_project(&s, &dir.display().to_string(), "Approvals IPC").expect("create");
    let project = snap.project.id;
    let part =
        json!({"expected_revision": 0, "component_id": "C_0805", "position": {"x": 0, "y": 0}});
    let r = call(&s, &dir, "drawer", "PlaceSymbol", part);
    let symbol = r["result"]["created"][0].as_str().expect("placed");

    let gone = json!({"expected_revision": 1, "symbol_id": symbol});
    let r = call(&s, &dir, "asker", "DeleteSymbol", gone.clone());
    assert_eq!(r["error"]["code"], "approval_required", "{r}");
    let all = approval_requests(&s).unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    let id = all[0]["id"].as_str().unwrap().to_string();
    assert_eq!(all[0]["state"], "pending");
    assert_eq!(all[0]["requested_by"], "agent:asker@asker-session");
    assert_eq!(all[0]["project_id"], json!(project));
    assert_eq!(all[0]["objects"][0]["owner"], "agent:drawer@drawer-session");
    assert!(all[0]["keys"].is_null(), "bookkeeping stays inside");

    // The agents' endpoint has no decision.
    for tool in ["approval_decide", "approval_approve", "approvals"] {
        let r = call(&s, &dir, "asker", tool, json!({"id": id, "approve": true}));
        assert_eq!(r["error"]["code"], "unknown_tool", "{r}");
    }
    assert!(approval_decide(&s, "prj_other", &id, true, "").is_err());
    let r = approval_decide(&s, &project, &id, true, "go ahead").unwrap();
    assert_eq!(r["state"], "approved", "{r}");
    assert_eq!(r["decided_by"], "human:user", "{r}");
    let r = call(&s, &dir, "asker", "approval_status", json!({"id": id}));
    assert_eq!(r["result"]["state"], "approved", "{r}");
    assert_eq!(r["result"]["request"]["note"], "go ahead", "{r}");
    let r = call(&s, &dir, "asker", "DeleteSymbol", gone);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(approval_requests(&s).unwrap()[0]["state"], "used");
    let kinds: Vec<String> = proposal::activity_timeline(&s)
        .unwrap()
        .into_iter()
        .filter(|i| i.source == "approval")
        .map(|i| i.kind)
        .collect();
    for kind in ["approval_requested", "approved", "approval_used"] {
        assert!(kinds.iter().any(|k| k == kind), "{kind}: {kinds:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
