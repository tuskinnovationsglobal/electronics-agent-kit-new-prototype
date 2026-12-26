//! `AddTracks` and `AddVias` through the harness (ADR-0133): every entry passes the checks and the
//! ownership rules of a call of the single form.

use eak_harness::{handle, CallContext};
use eak_runtime::Engine;
use serde_json::{json, Value};

fn agent(name: &str, session: &str) -> CallContext {
    let mut ctx = CallContext::from_env();
    ctx.project = Default::default();
    ctx.agent = name.into();
    ctx.session_id = session.into();
    ctx
}

fn call(e: &mut Engine, ctx: &CallContext, tool: &str, mut args: Value) -> Value {
    args["expected_revision"] = json!(e.project().revision);
    handle(e, ctx, "direct", tool, &args)
}

fn mm(x: i64, y: i64) -> Value {
    json!({"x": x * 1_000_000, "y": y * 1_000_000})
}

#[test]
fn bulk_copper_is_checked_and_owned_like_single_copper() {
    let id = uuid::Uuid::new_v4().simple();
    let root = std::env::temp_dir().join(format!("eak-bulk-{id}"));
    let mut e = Engine::create(&root.join("p.eak"), "Bulk").unwrap();
    let (a, b) = (agent("a", "s1"), agent("b", "s2"));
    let at = json!({"x": 101_600_000, "y": 101_600_000});
    let part = json!({"component_id": "R_0603", "position": at});
    let r = call(&mut e, &a, "PlaceSymbol", part);
    let symbol = r["result"]["created"][0].clone();
    let label = json!({"symbol_id": symbol, "pin": "1", "name": "VBUS"});
    assert_eq!(call(&mut e, &a, "LabelPin", label)["ok"], true);
    let outline = json!({"points": [mm(0, 0), mm(60, 0), mm(60, 40), mm(0, 40)]});
    assert_eq!(call(&mut e, &a, "SetBoardOutline", outline)["ok"], true);

    let path = |net: &str, y: i64, x: i64| json!({"net": net, "layer": "top", "points": [mm(5, y), mm(20, y), mm(x, y)]});
    // An unknown net, copper off the board, a wrong unit: each names its entry.
    let r = call(
        &mut e,
        &a,
        "AddTracks",
        json!({"tracks": [path("VBUS", 5, 30), path("NOPE", 6, 30)]}),
    );
    let m = r["error"]["message"].as_str().unwrap();
    assert!(m.contains("tracks[1].net"), "{r}");
    let r = call(
        &mut e,
        &a,
        "AddTracks",
        json!({"tracks": [path("VBUS", 5, 900)]}),
    );
    let m = r["error"]["message"].as_str().unwrap();
    assert!(
        m.contains("tracks[0].points") && m.contains("off the board"),
        "{r}"
    );
    let far = json!({"net": "VBUS", "vias": [{"position": mm(5, 5)}, {"position": mm(5, 500)}]});
    let r = call(&mut e, &a, "AddVias", far);
    let m = r["error"]["message"].as_str().unwrap();
    assert!(
        m.contains("vias[1].position") && m.contains("off the board"),
        "{r}"
    );
    let small: Vec<Value> = (0..200)
        .map(|k| json!({"position": {"x": k, "y": 3}}))
        .collect();
    let r = call(&mut e, &a, "AddVias", json!({"net": "VBUS", "vias": small}));
    assert_eq!(r["error"]["details"]["problems_total"], 200, "{r}");
    assert_eq!(
        r["error"]["details"]["problems"].as_array().unwrap().len(),
        30
    );

    // In a batch, with the net's name in another case.
    let steps = json!([
        {"type": "AddTracks", "tracks": (0..10).map(|k| path("vbus", 5 + 2 * k, 30)).collect::<Vec<_>>()},
        {"type": "AddVias", "net": "VBUS", "vias": [{"position": mm(30, 5)}, {"position": mm(30, 7)}]}
    ]);
    let r = call(
        &mut e,
        &a,
        "Batch",
        json!({"commands": steps, "reject_if_new": ["DRC-002", "DRC-003"]}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["resolved"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(e.project().pcb.tracks.len(), 20);
    assert!(e.project().pcb.tracks.values().all(|t| t.net == "VBUS"));

    // They are the tracks of who laid them: another agent may not clear them away.
    let ids: Vec<String> = e.project().pcb.tracks.keys().cloned().collect();
    let delete: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type": "DeleteTrack", "track_id": id}))
        .collect();
    let r = call(&mut e, &b, "Batch", json!({"commands": delete.clone()}));
    assert_eq!(r["error"]["code"], "approval_required", "{r}");
    let r = call(&mut e, &a, "Batch", json!({ "commands": delete }));
    assert_eq!(r["ok"], true, "{r}");
    drop(e);
    let _ = std::fs::remove_dir_all(root);
}
