//! Bad calls and the exact answers they get (ADR-0101): what a weak agent sends, through the real
//! `eak` binary, and the same call over MCP.

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn eak(project: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_eak"));
    c.args(["--json", "--project"])
        .arg(project)
        .args(["--session", "weak-1", "--agent", "weak"])
        .env_remove("EAK_PROJECT_ID")
        .env_remove("EAK_PROJECT_DIR");
    c
}

fn call(project: &Path, tool: &str, args: &Value) -> Value {
    let text = args.to_string();
    let out = eak(project).args(["call", tool, &text]).output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("{e}: {}", String::from_utf8_lossy(&out.stderr));
    })
}

fn over_mcp(project: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = eak(project)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for (i, (tool, args)) in calls.iter().enumerate() {
        let params = json!({"name": tool, "arguments": args});
        let msg = json!({"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": params});
        writeln!(stdin, "{msg}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let mut answers: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // A long read is answered when it is done (ADR-0124): the id says which call it answers.
    answers.sort_by_key(|a| a["id"].as_u64());
    let ids: Vec<_> = answers.iter().map(|a| a["id"].as_u64()).collect();
    let sent: Vec<_> = (0..calls.len() as u64).map(Some).collect();
    assert_eq!(ids, sent, "one answer for each call");
    answers
        .iter()
        .map(|a| a["result"]["structuredContent"].clone())
        .collect()
}

fn project() -> (PathBuf, PathBuf) {
    let id = uuid::Uuid::new_v4().simple();
    let root = std::env::temp_dir().join(format!("eak-bad-calls-{id}"));
    let dir = root.join("p.eak");
    std::fs::create_dir_all(&root).unwrap();
    let made = eak(&dir)
        .args(["new", dir.to_str().unwrap(), "Bad calls"])
        .output()
        .unwrap();
    assert!(made.status.success());
    for x in [50_800_000, 101_600_000] {
        let at = json!({"x": x, "y": 101_600_000});
        let rev = if x == 50_800_000 { 0 } else { 1 };
        let args = json!({"expected_revision": rev, "component_id": "R_0603", "position": at});
        assert_eq!(call(&dir, "PlaceSymbol", &args)["ok"], true);
    }
    (root, dir)
}

#[test]
fn a_bad_call_changes_nothing_and_gets_the_same_exact_answer_on_the_cli_and_mcp() {
    let (root, dir) = project();
    let at = json!({"x": 101_600_000, "y": 101_600_000});
    let cases: Vec<(&str, Value, &str, &str)> = vec![
        (
            "PlaceSymbol",
            json!({"expected_revision": 2, "component_id": "R_0603", "position": at, "valu": "1k"}),
            "invalid_arguments",
            "unknown field \"valu\"; did you mean \"value\"?",
        ),
        (
            "PlaceSymbol",
            json!({"expected_revision": 2, "component_id": "R_0603"}),
            "invalid_arguments",
            "invalid arguments for PlaceSymbol: missing required field \"position\" (symbol origin)",
        ),
        (
            "PlaceSymbol",
            json!({"expected_revision": 2, "component_id": "R_0603", "position": {"x": 100, "y": 80}}),
            "invalid_arguments",
            "position: (100, 80) is not a position in integer nanometres (1 mm = 1000000); if you meant millimetres send {\"x\":100000000,\"y\":80000000}",
        ),
        (
            "PlaceSymbol",
            json!({"component_id": "R_0603", "position": at}),
            "missing_expected_revision",
            "PlaceSymbol needs expected_revision: the project is at revision 2, so send \"expected_revision\": 2 with the same arguments",
        ),
        (
            "SetSymbolValue",
            json!({"expected_revision": 1, "symbol_id": "R1", "value": "1k"}),
            "stale_revision",
            "stale revision: you sent expected_revision 1, the project is at 2; only you changed it since; send the same call with expected_revision 2 and planned_at_revision 1",
        ),
        (
            "SetSymbolValue",
            json!({"expected_revision": 2, "symbol_id": "R9", "value": "1k"}),
            "not_found",
            "not found: symbol_id: no symbol \"R9\"",
        ),
        (
            "PlaceSymbol",
            json!({"expected_revision": 2, "component_id": "R_0603", "position": at, "refdes": "R1"}),
            "precondition",
            "reference designator R1 already used",
        ),
        (
            "AutoPlace",
            json!({"expected_revision": 2, "nets": ["A"]}),
            "invalid_arguments",
            "unknown field \"nets\" Valid fields:",
        ),
        ("run_check", json!({"check": "netlist"}), "invalid_arguments", "check: must be one of erc, drc, mech, dfm, all; got \"netlist\""),
        ("search_parts", json!({"q": "usb"}), "invalid_arguments", "unknown field \"q\"; did you mean \"query\"?"),
        ("run_chek", json!({}), "unknown_tool", "no tool named run_chek; did you mean run_check?"),
        (
            "call_tool",
            json!({"tool": "Annotate", "expected_revision": 2}),
            "invalid_arguments",
            "call_tool takes the inner tool's arguments inside \"arguments\"; expected_revision belong there",
        ),
    ];
    let sent: Vec<(&str, Value)> = cases.iter().map(|c| (c.0, c.1.clone())).collect();
    let mcp = over_mcp(&dir, &sent);
    assert_eq!(mcp.len(), cases.len());
    for ((tool, args, code, text), mcp) in cases.iter().zip(&mcp) {
        let cli = call(&dir, tool, args);
        assert_eq!(cli["error"]["code"], *code, "{cli}");
        let message = cli["error"]["message"].as_str().unwrap();
        assert!(message.contains(text), "{tool}: {message}");
        assert!(cli["error"]["details"]["next"].is_string(), "{cli}");
        // The engine numbers each refused operation.
        let same = |v: &Value| {
            let mut e = v["error"].clone();
            if let Some(d) = e["details"].as_object_mut() {
                d.remove("op_id");
            }
            e
        };
        assert_eq!(same(&cli), same(mcp), "{tool}");
    }
    let info = call(&dir, "project_info", &json!({}));
    assert_eq!(
        info["project"]["revision"], 2,
        "a refused call changes nothing"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_call_offered_in_a_refusal_works_as_it_is() {
    let (root, dir) = project();
    let args = json!({"component": "C_0603", "position": {"x_mm": 150, "y_mm": 100}, "rotation": 90, "value": "100n"});
    let r = call(&dir, "PlaceSymbol", &args);
    let again = &r["error"]["details"]["try"];
    let tool = again["tool"].as_str().unwrap();
    let r = call(&dir, tool, &again["arguments"]);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["project"]["revision"], 3);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_command_line_answers_a_slip_in_a_line_or_two() {
    let (root, dir) = project();
    let said = |args: &[&str]| {
        let out = eak(&dir).args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.code(), text)
    };
    let (code, text) = said(&["stag"]);
    assert_eq!(code, Some(2));
    assert!(
        text.contains("unknown command stag; did you mean `eak stage`?"),
        "{text}"
    );
    let (code, text) = said(&["call", "PlaceSymbol", "{component_id: 1}"]);
    assert_eq!(code, Some(2));
    assert!(
        text.contains("write the JSON to a file and pass its path"),
        "{text}"
    );
    assert!(text.lines().count() < 4, "{text}");
    // A file holds the arguments, and the word `call` may be left out.
    let file = root.join("args.json");
    std::fs::write(
        &file,
        "{\"symbol_id\": \"R1\", \"value\": \"1k\", \"expected_revision\": 2}",
    )
    .unwrap();
    let out = eak(&dir)
        .args(["SetSymbolValue", file.to_str().unwrap()])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["result"]["resolved"][0]["sent"], "R1");
    let _ = std::fs::remove_dir_all(root);
}
