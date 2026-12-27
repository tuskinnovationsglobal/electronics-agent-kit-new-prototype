//! End-to-end: drive a fresh project through the real `eak` binary (separate processes, real
//! files), then the MCP stdio server, then routing through an app-style endpoint.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "eak-harness-{tag}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn eak(project: &Path, args: &[&str]) -> (i32, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_eak"))
        .args(["--json", "--project"])
        .arg(project)
        .args(["--session", "test-session", "--agent", "e2e-agent"])
        .args(args)
        .env_remove("EAK_PROJECT_ID")
        .env_remove("EAK_PROJECT_DIR")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).unwrap_or_else(|e| {
        panic!(
            "not JSON ({e}): {text} / {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code().unwrap_or(-1), v)
}

fn exec(project: &Path, rev: u64, cmd: Value) -> Value {
    let (code, v) = eak(project, &["exec", &rev.to_string(), &cmd.to_string()]);
    assert_eq!(code, 0, "{cmd} failed: {v}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["category"], "design");
    assert_eq!(v["result"]["revision_before"], rev);
    v
}

fn rev(v: &Value) -> u64 {
    v["project"]["revision"].as_u64().unwrap()
}

#[test]
fn cli_drives_a_fresh_project_from_create_to_checks() {
    let root = temp_dir("cli");
    let dir = root.join("board.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Harness E2E"]);
    assert_eq!(code, 0, "{v}");
    let pid = v["project"]["id"].as_str().unwrap().to_string();
    assert_eq!(rev(&v), 0);
    // A coding agent started in the folder is told that `eak` is its interface.
    let notes = std::fs::read_to_string(dir.join("AGENTS.md")).unwrap();
    assert!(notes.contains("`eak guide`"), "{notes}");
    let claude = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(claude.starts_with("@AGENTS.md"), "{claude}");

    // Discovery and context echo.
    let (_, tools) = eak(&dir, &["tools"]);
    let cats = &tools["result"]["by_category"];
    for c in [
        "read",
        "design",
        "simulation",
        "validation",
        "manufacturing",
    ] {
        assert!(
            cats[c].as_array().is_some_and(|a| !a.is_empty()),
            "no {c} tools"
        );
    }
    let (_, info) = eak(&dir, &["info"]);
    assert_eq!(info["project"]["id"], pid.as_str());
    assert_eq!(info["route"], "direct");

    // Place two parts and connect them.
    let r = exec(
        &dir,
        0,
        json!({"type": "PlaceSymbol", "component_id": "CONN_1x02_P2.54", "position": {"x": 20000000, "y": 40000000}}),
    );
    let j1 = r["result"]["created"][0].as_str().unwrap().to_string();
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "PlaceSymbol", "component_id": "C_0805", "position": {"x": 60000000, "y": 40000000}, "value": "100n"}),
    );
    let c1 = r["result"]["created"][0].as_str().unwrap().to_string();
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "LabelPin", "symbol_id": j1, "pin": "1", "name": "VIN"}),
    );
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "LabelPin", "symbol_id": c1, "pin": "1", "name": "VIN"}),
    );
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "LabelPin", "symbol_id": j1, "pin": "2", "name": "GND", "kind": "power"}),
    );
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "LabelPin", "symbol_id": c1, "pin": "2", "name": "GND", "kind": "power"}),
    );

    // Read back the schematic: pins carry nets.
    let (_, syms) = eak(&dir, &["call", "list_symbols"]);
    let nets: Vec<&str> = syms["result"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| {
            s["pins"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|p| p["net"].as_str())
        })
        .collect();
    assert!(nets.contains(&"VIN") && nets.contains(&"GND"), "{syms}");

    // Regression: the reads an agent starts with name the sheets by id.
    let (_, info) = eak(&dir, &["info"]);
    for v in [&syms, &info] {
        let sheet = &v["result"]["sheets"][0];
        assert!(sheet["id"].is_string() && sheet["name"].is_string(), "{v}");
        assert_eq!(sheet["id"], syms["result"]["symbols"][0]["sheet_id"]);
    }

    // Stale revision is rejected with a structured error and exit code 4; nothing changes.
    let stale = rev(&r) - 1;
    let (code, v) = eak(
        &dir,
        &["exec", &stale.to_string(), r#"{"type":"Annotate"}"#],
    );
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "stale_revision");
    assert_eq!(v["error"]["details"]["current_revision"], rev(&r));
    assert_eq!(rev(&v), rev(&r));
    // Missing expected_revision and a wrong project id are refused too.
    let (_, v) = eak(&dir, &["call", "Annotate", "{}"]);
    assert_eq!(v["error"]["code"], "missing_expected_revision");
    let (_, v) = eak(&dir, &["--project-id", "prj_other", "info"]);
    assert_eq!(v["error"]["code"], "project_mismatch");
    // Deleting what somebody else drew needs a person (ADR-0104).
    let (_, v) = eak(
        &dir,
        &[
            "--session",
            "other",
            "exec",
            &rev(&r).to_string(),
            &json!({"type": "DeleteSymbol", "symbol_id": c1}).to_string(),
        ],
    );
    assert_eq!(v["error"]["code"], "approval_required", "{v}");
    let refused = v;
    let (_, v) = eak(
        &dir,
        &[
            "exec",
            &rev(&r).to_string(),
            r#"{"type":"DeleteZone","zone_id":"zon_none"}"#,
        ],
    );
    // Nobody is asked about an object that does not exist.
    assert_eq!(v["error"]["code"], "not_found", "{v}");
    // The request is on file, and no command an agent can run approves it (ADR-0131).
    let apr = refused["error"]["details"]["request"]["id"]
        .as_str()
        .unwrap();
    let cli = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_eak"))
            .arg("--project")
            .arg(&dir)
            .args(["approvals"])
            .args(args)
            .env_remove("EAK_PROJECT_ID")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out.status.success(), text)
    };
    let (ok, text) = cli(&["list"]);
    assert!(ok && text.contains(apr), "{text}");
    assert!(!cli(&["approve", apr]).0);
    assert!(!cli(&["deny", apr]).0, "no interactive terminal");
    // Waiting ends with the answer or with the time, and holds no lock.
    let args = json!({"id": apr, "wait_s": 1}).to_string();
    let (_, v) = eak(
        &dir,
        &["--session", "other", "call", "approval_status", &args],
    );
    assert_eq!(v["result"]["state"], "pending", "{v}");
    let (_, v) = eak(&dir, &["call", "approval_decide", "{}"]);
    assert_eq!(v["error"]["code"], "unknown_tool", "{v}");

    // PCB: outline, sync, place, route.
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "SetBoardOutline", "points": [
        {"x": 0, "y": 0}, {"x": 40000000, "y": 0}, {"x": 40000000, "y": 30000000}, {"x": 0, "y": 30000000}]}),
    );
    // Gate (ADR-0036, ADR-0083): PCB synchronisation is refused until ERC has run on the schematic.
    let (code, v) = eak(
        &dir,
        &[
            "exec",
            &rev(&r).to_string(),
            r#"{"type":"SyncSchematicToPcb"}"#,
        ],
    );
    assert_ne!(code, 0, "{v}");
    assert_eq!(v["error"]["code"], "precondition", "{v}");
    assert_eq!(v["error"]["details"]["gate"], "pcb_sync", "{v}");
    assert_eq!(
        rev(&v),
        rev(&r),
        "a refused gate must not move the revision"
    );
    let (_, task) = eak(&dir, &["call", "agent_task_status"]);
    assert_eq!(task["result"]["session_task"]["phase"], "blocked", "{task}");
    // A waiver is a person's step: refused without an interactive terminal.
    // So is one for a placement finding that holds the router (ADR-0122).
    for what in ["0123456789abcdef", "DRC-007-0123456789ab", "part:R1"] {
        let refused = Command::new(env!("CARGO_BIN_EXE_eak"))
            .args(["--project", dir.to_str().unwrap()])
            .args(["gate", "waive", what, "good enough"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(1));
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(said.contains("interactive terminal"), "{said}");
    }
    // ERC evidence is revision-bound; the outline change before it is not a schematic change.
    let (_, erc) = eak(&dir, &["check", "erc"]);
    assert_eq!(erc["category"], "validation", "{erc}");
    let r = exec(&dir, rev(&r), json!({"type": "SyncSchematicToPcb"}));
    let (_, task) = eak(&dir, &["call", "agent_task_status"]);
    assert_eq!(
        task["result"]["session_task"]["phase"], "syncing_pcb",
        "{task}"
    );
    assert!(task["result"]["session_task"]["starting_revision"].is_u64());
    let r = exec(&dir, rev(&r), json!({"type": "AutoPlace"}));
    // The router waits until the supplies are declared (ADR-0102).
    let (_, v) = eak(
        &dir,
        &["exec", &rev(&r).to_string(), r#"{"type":"AutoRoute"}"#],
    );
    assert_eq!(v["error"]["details"]["gate"], "routing", "{v}");
    let supply = json!({"type": "Batch", "commands": [
        {"type": "SetNetVoltage", "net": "VIN", "volts": 5.0},
        {"type": "SetNetCurrent", "net": "VIN", "amps": 0.1}]});
    let r = exec(&dir, rev(&r), supply);
    let r = exec(&dir, rev(&r), json!({"type": "AutoRoute"}));
    assert!(r["result"]["rerun_checks"]
        .as_array()
        .unwrap()
        .contains(&json!("DRC")));
    let (_, fps) = eak(&dir, &["call", "list_footprints"]);
    assert_eq!(fps["result"]["footprints"].as_array().unwrap().len(), 2);
    assert!(
        fps["result"]["footprints"][0]["pads"][0]["net"].is_string(),
        "{fps}"
    );
    let (_, board) = eak(&dir, &["call", "get_board"]);
    assert_eq!(board["result"]["outline"].as_array().unwrap().len(), 4);
    let axes = board["result"]["axes"].as_str().unwrap();
    assert!(axes.contains("y points up"), "{axes}");
    assert!(
        !board["result"]["tracks"].as_array().unwrap().is_empty(),
        "AutoRoute laid no track"
    );

    // Validation: structured findings, not_implemented and evidence.
    let (code, v) = eak(&dir, &["check", "all"]);
    assert!(code == 0 || code == 3, "{v}");
    assert_eq!(v["category"], "validation");
    let reports = v["result"]["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 4);
    for rep in reports {
        assert!(rep["not_implemented"].is_array() && rep["limitations"].is_array());
        assert_eq!(rep["revision"], rev(&r));
        assert!(Path::new(rep["evidence_path"].as_str().unwrap()).exists());
        for f in rep["findings"].as_array().unwrap() {
            assert!(f["rule_id"].is_string() && f["severity"].is_string());
        }
    }

    // Regression: the guide's bare `run_gates` was refused for want of `fab_profile`.
    let (_, v) = eak(&dir, &["call", "run_gates"]);
    assert_eq!(v["ok"], true, "{v}");
    assert!(v["result"]["gates"].is_array(), "{v}");

    // Provenance: journal actor carries agent + session; calls are logged.
    let (_, h) = eak(&dir, &["history"]);
    let actors: Vec<&str> = h["result"]["journal"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["actor"].as_str().unwrap())
        .collect();
    assert!(!actors.is_empty());
    assert!(
        actors.iter().all(|a| *a == "agent:e2e-agent@test-session"),
        "{actors:?}"
    );
    assert!(h["result"]["tool_calls"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["error"] == "stale_revision"));
    assert!(!h["result"]["evidence"].as_array().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

/// An agent draws the schematic, looks at the files and measures it (ADR-0073); neither call
/// moves the revision.
#[test]
fn cli_renders_the_schematic_and_reports_its_readability() {
    let root = temp_dir("eyes");
    let dir = root.join("eyes.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Eyes"]);
    assert_eq!(code, 0, "{v}");
    let r = exec(
        &dir,
        0,
        json!({"type": "PlaceSymbol", "component_id": "C_0805", "position": {"x": 101600000, "y": 101600000}}),
    );
    let c1 = r["result"]["created"][0].as_str().unwrap().to_string();
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "LabelPin", "symbol_id": c1, "pin": "2", "name": "GND", "kind": "power"}),
    );
    // A part cannot be placed off the A4 sheet, only moved there afterwards.
    let off = json!({"type": "PlaceSymbol", "component_id": "R_0603", "position": {"x": 508000000, "y": 101600000}});
    let (code, v) = eak(&dir, &["exec", &rev(&r).to_string(), &off.to_string()]);
    assert_ne!(code, 0, "{v}");
    assert!(v.to_string().contains("is outside sheet"), "{v}");
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "PlaceSymbol", "component_id": "R_0603", "position": {"x": 203200000, "y": 101600000}}),
    );
    let r1 = r["result"]["created"][0].as_str().unwrap().to_string();
    let r = exec(
        &dir,
        rev(&r),
        json!({"type": "MoveSymbol", "symbol_id": r1, "position": {"x": 508000000, "y": 101600000}}),
    );

    let (code, v) = eak(&dir, &["render"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(rev(&v), rev(&r));
    let files = v["result"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{v}");
    for f in files {
        let path = Path::new(f["path"].as_str().unwrap());
        assert!(path.starts_with(dir.join("output")), "{f}");
        let head = std::fs::read(path).unwrap();
        let magic: &[u8] = if f["format"] == "pdf" {
            b"%PDF-"
        } else {
            b"<?xml"
        };
        assert!(head.starts_with(magic), "{f}");
    }
    let sheet = &v["result"]["sheets"][0];
    assert_eq!(sheet["width"], 297000000);
    assert_eq!(sheet["outside_page"], json!([r1]));
    let objects = sheet["objects"].as_array().unwrap();
    let cap = objects.iter().find(|o| o["id"] == c1.as_str()).unwrap();
    assert!(cap["bbox"]["min"]["x"].as_i64().unwrap() < 101600000);

    // One sheet by number or name; an unknown one is refused with the list of sheets.
    let (code, v) = eak(&dir, &["render", "1"]);
    assert_eq!(code, 0, "{v}");
    let args = r#"{"sheet": "sheet 1", "formats": ["svg"]}"#;
    let (_, v) = eak(&dir, &["call", "render_schematic", args]);
    assert_eq!(v["result"]["files"].as_array().unwrap().len(), 1, "{v}");
    let (_, v) = eak(&dir, &["render", "Power"]);
    assert_eq!(v["error"]["code"], "not_found", "{v}");
    assert_eq!(v["error"]["details"]["sheets"][0]["number"], 1);

    // The KiCad copy of the same revision: board, schematic and rules, and what they leave out.
    let (code, v) = eak(&dir, &["export-kicad"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(rev(&v), rev(&r));
    let files = v["result"]["files"].as_array().unwrap();
    for (f, head) in files.iter().zip(["(kicad_pcb ", "(kicad_sch "]) {
        let path = Path::new(f["path"].as_str().unwrap());
        assert!(path.starts_with(dir.join("output")), "{f}");
        assert!(std::fs::read_to_string(path).unwrap().starts_with(head));
    }
    assert_eq!(files.len(), 4, "{v}");
    assert_eq!(files[1]["losses"], json!([]), "{v}");
    let r = exec(&dir, rev(&r), json!({"type": "AddSheet", "name": "Power"}));
    let (_, v) = eak(&dir, &["export-kicad"]);
    assert_eq!(rev(&v), rev(&r));
    let kinds: Vec<&str> = v["result"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap())
        .collect();
    let want = ["board", "schematic", "sheet", "sheet", "project", "rules"];
    assert_eq!(kinds, want, "{v}");

    // The off-sheet part is an error: exit code 3, not neat, stored as evidence.
    let (code, v) = eak(&dir, &["readability"]);
    assert_eq!(code, 3, "{v}");
    let rep = &v["result"];
    assert_eq!(rep["neat"], false);
    assert!(rep["score"].is_number() && rep["not_implemented"].is_array());
    let off = rep["findings"].as_array().unwrap();
    assert!(off
        .iter()
        .any(|f| f["rule_id"] == "SCH-001" && f["objects"] == json!([r1])));
    assert_eq!(rep["sheets"][0]["symbols"], 2);
    assert!(Path::new(rep["evidence_path"].as_str().unwrap()).exists());
    let (_, v) = eak(&dir, &["readability", "1"]);
    assert!(v["result"]["evidence_path"].is_null(), "{v}");
    let _ = std::fs::remove_dir_all(root);
}

/// `eak converter-output` from the command line: its arguments are read, and without a person at a
/// terminal nothing is recorded (ADR-0130).
#[test]
fn cli_converter_output_reads_its_arguments_and_needs_a_person() {
    let root = temp_dir("converter-output");
    let dir = root.join("c.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Converter"]);
    assert_eq!(code, 0, "{v}");
    let place = json!({"type": "PlaceSymbol", "component_id": "LMR33630_HSOIC-8", "position": {"x": 101600000, "y": 101600000}});
    let revision = rev(&exec(&dir, 0, place));
    let run = |args: &[&str]| {
        // No standard input, as for a program that calls it.
        let out = Command::new(env!("CARGO_BIN_EXE_eak"))
            .arg("--project")
            .arg(&dir)
            .arg("converter-output")
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        let shown = String::from_utf8_lossy(&out.stdout).to_string();
        (out.status.code().unwrap_or(-1), said, shown)
    };
    for few in [&[][..], &["U1"][..]] {
        let (code, said, shown) = run(few);
        assert_ne!(code, 0);
        assert!(
            format!("{said}{shown}").contains("<REFDES> <NET|none>"),
            "{said}{shown}"
        );
    }
    let (code, said, _) = run(&["U9", "VOUT"]);
    assert_eq!(code, 1);
    assert!(said.contains("there is no part U9"), "{said}");
    for (net, what) in [
        ("VOUT", "VOUT is the output of U1"),
        ("none", "forgets the declared output of U1"),
    ] {
        let (code, said, shown) = run(&["U1", net]);
        assert_eq!(code, 1, "{said}");
        assert!(shown.contains(what), "{shown}");
        assert!(said.contains("needs an interactive terminal"), "{said}");
    }
    let (_, v) = eak(&dir, &["info"]);
    assert_eq!(rev(&v), revision, "{v}");
    let _ = std::fs::remove_dir_all(root);
}

/// An agent draws the board and gets pictures it can open (ADR-0085); the design stays as it is.
#[test]
fn cli_renders_the_board_and_the_schematic_as_png() {
    let root = temp_dir("board-eyes");
    let dir = root.join("board.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Board"]);
    assert_eq!(code, 0, "{v}");
    // Nothing to draw yet.
    let (_, v) = eak(&dir, &["render-board"]);
    assert_eq!(v["error"]["code"], "precondition", "{v}");
    let mut last = 0;
    for x in [50800000, 76200000] {
        let place = json!({"type": "PlaceSymbol", "component_id": "R_0603", "position": {"x": x, "y": 101600000}});
        let r = exec(&dir, last, place);
        let id = r["result"]["created"][0].as_str().unwrap().to_string();
        last = rev(&r);
        for (pin, net) in [("1", "SIG"), ("2", "RET")] {
            let label = json!({"type": "LabelPin", "symbol_id": id, "pin": pin, "name": net});
            last = rev(&exec(&dir, last, label));
        }
    }
    // Synchronisation is refused until ERC has run on this schematic.
    let (_, erc) = eak(&dir, &["check", "erc"]);
    assert_eq!(erc["category"], "validation", "{erc}");
    let r = exec(&dir, last, json!({"type": "SyncSchematicToPcb"}));
    let corners = [(0, 0), (30000000, 0), (30000000, 20000000), (0, 20000000)];
    let points: Vec<Value> = corners.map(|(x, y)| json!({"x": x, "y": y})).into();
    let outline = json!({"type": "SetBoardOutline", "points": points});
    let r = exec(&dir, rev(&r), outline);

    let args = r#"{"view": "top", "png_size": 400, "show_drc": true, "highlight_nets": ["SIG"]}"#;
    let (code, v) = eak(&dir, &["call", "render_board", args]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(rev(&v), rev(&r));
    let result = &v["result"];
    assert_eq!(result["board_bbox"]["max"]["x"], 30000000);
    assert!(result["drc"]["marked"].is_array(), "{v}");
    let view = &result["views"][0];
    assert_eq!(view["stats"]["unrouted"], 2, "{v}");
    assert_eq!(view["stats"]["tracks"], 0);
    let files = view["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    for f in files {
        let path = Path::new(f["path"].as_str().unwrap());
        assert!(path.starts_with(dir.join("output")), "{f}");
        let head = std::fs::read(path).unwrap();
        let png = f["format"] == "png";
        let magic: &[u8] = if png { b"\x89PNG" } else { b"<?xml" };
        assert!(head.starts_with(magic), "{f}");
    }
    let (_, v) = eak(&dir, &["render-board", "layer:In5.Cu"]);
    assert_eq!(v["error"]["code"], "not_found", "{v}");
    let args = r#"{"highlight_nets": ["NOPE"]}"#;
    let (_, v) = eak(&dir, &["call", "render_board", args]);
    assert_eq!(v["error"]["code"], "not_found", "{v}");
    // Close up: two layers, part of the board.
    let args = r#"{"view": "layer:F.Cu, layer:B.Cu", "region": [0, 0, 9000000, 9000000]}"#;
    let (code, v) = eak(&dir, &["call", "render_board", args]);
    assert_eq!(code, 0, "{v}");
    let result = &v["result"];
    assert_eq!(result["views"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(result["drawn_bbox"]["max"]["x"], 9000000);
    assert!(result["unplaced"]["count"].is_u64(), "{v}");
    let args = r#"{"view": "top", "region": {"min": {"x": 0, "y": 0}, "max": {"x": 9000000, "y": 9000000}}}"#;
    let (code, v) = eak(&dir, &["call", "render_board", args]);
    assert_eq!(code, 0, "{v}");
    let (_, v) = eak(&dir, &["call", "render_board", r#"{"region": [0, 0, 9]}"#]);
    assert_eq!(v["error"]["code"], "invalid_arguments", "{v}");
    let (_, v) = eak(&dir, &["call", "render_board", r#"{"png_size": 9}"#]);
    assert_eq!(v["error"]["code"], "invalid_arguments", "{v}");

    let args = r#"{"formats": ["png"], "png_size": 500}"#;
    let (code, v) = eak(&dir, &["call", "render_schematic", args]);
    assert_eq!(code, 0, "{v}");
    let files = v["result"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{v}");
    let bytes = std::fs::read(files[0]["path"].as_str().unwrap()).unwrap();
    // Width and height in the PNG header: an A4 sheet, 500 pixels wide.
    assert_eq!(bytes[16..24], [0, 0, 1, 244, 0, 0, 1, 98]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn mcp_stdio_round_trip() {
    let root = temp_dir("mcp");
    let dir = root.join("m.eak");
    let mut child = Command::new(env!("CARGO_BIN_EXE_eak-mcp"))
        .env("EAK_PROJECT_DIR", &dir)
        .env("EAK_SESSION_ID", "mcp-session")
        .env("EAK_AGENT_NAME", "mcp-agent")
        .env_remove("EAK_PROJECT_ID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut rpc = |msg: Value| -> Value {
        writeln!(stdin, "{msg}").unwrap();
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let init = rpc(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "eak-harness");
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("## Decision tree"));
    let list = rpc(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let tools = list["result"]["tools"].as_array().unwrap();
    let place = tools.iter().find(|t| t["name"] == "PlaceSymbol").unwrap();
    assert!(place["inputSchema"]["required"]
        .as_array()
        .unwrap()
        .contains(&json!("expected_revision")));
    let call = |name: &str, args: Value| json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let created = rpc(call("create_project", json!({"dir": dir, "name": "MCP"})));
    assert_eq!(created["result"]["isError"], false, "{created}");
    let placed = rpc(call(
        "PlaceSymbol",
        json!({"expected_revision": 0, "component_id": "C_0805", "position": {"x": 0, "y": 0}}),
    ));
    let env = &placed["result"]["structuredContent"];
    assert_eq!(env["ok"], true, "{placed}");
    assert_eq!(env["project"]["revision"], 1);
    let stale = rpc(call(
        "PlaceSymbol",
        json!({"expected_revision": 0, "component_id": "C_0805", "position": {"x": 0, "y": 0}}),
    ));
    assert_eq!(stale["result"]["isError"], true);
    assert_eq!(
        stale["result"]["structuredContent"]["error"]["code"],
        "stale_revision"
    );
    let erc = rpc(call("run_check", json!({"check": "erc"})));
    assert_eq!(
        erc["result"]["structuredContent"]["result"]["reports"][0]["check"],
        "ERC"
    );
    // A tool outside the core set runs through call_tool under its own name.
    let args =
        json!({"tool": "AddRequirement", "arguments": {"expected_revision": 1, "text": "5 V in"}});
    let wrapped = rpc(call("call_tool", args));
    let env = &wrapped["result"]["structuredContent"];
    assert_eq!(env["ok"], true, "{wrapped}");
    assert_eq!(env["tool"], "AddRequirement");
    assert_eq!(env["project"]["revision"], 2);
    // Describing one adds it to the listing, which the server announces after the reply.
    let described = rpc(call("describe_tool", json!({"tool": "SetViaSpans"})));
    let shape = &described["result"]["structuredContent"]["result"]["input_schema"];
    assert!(shape["properties"].is_object(), "{described}");
    let next = rpc(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}));
    assert_eq!(next["method"], "notifications/tools/list_changed");
    let list = rpc(json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "SetViaSpans"));
    drop(stdin);
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(root);
}

/// The app holds the project lock and serves an endpoint: the CLI must route through it (one
/// writer), and the app's engine sees the change.
#[test]
fn cli_routes_through_the_app_endpoint_when_the_project_is_open() {
    let root = temp_dir("app");
    let dir = root.join("a.eak");
    let engine = Arc::new(Mutex::new(
        eak_runtime::Engine::create(&dir, "App").unwrap(),
    ));
    let e2 = engine.clone();
    let handler: eak_harness::endpoint::Handler =
        Arc::new(move |req: &eak_harness::endpoint::Request| {
            let mut e = e2.lock().unwrap();
            eak_harness::handle(&mut e, &req.context, "app", &req.tool, &req.args)
        });
    let state = root.join("state");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut servers =
        vec![eak_harness::endpoint::Server::start_tcp_in(&state, handler.clone()).unwrap()];
    #[cfg(unix)]
    servers.push(eak_harness::endpoint::Server::start(&state, handler).unwrap());
    let pid = engine.lock().unwrap().project().id.clone();
    for (i, server) in servers.iter().enumerate() {
        server.write_record(&dir, &pid).unwrap();
        let (code, v) = eak(
            &dir,
            &[
                "exec",
                &i.to_string(),
                r#"{"type":"AddRequirement","text":"via app"}"#,
            ],
        );
        assert_eq!(code, 0, "{v}");
        assert_eq!(v["route"], "app", "{}: {v}", server.endpoint);
        assert_eq!(engine.lock().unwrap().project().revision, i as u64 + 1);
    }
    // A wrong token is refused.
    let rec = eak_harness::endpoint::read_record(&dir).unwrap();
    let bad = root.join("bad-token");
    std::fs::write(&bad, "nope").unwrap();
    let ctx = eak_harness::CallContext::from_env();
    let v =
        eak_harness::endpoint::call(&rec.endpoint, &bad, "project_info", &json!({}), &ctx).unwrap();
    assert_eq!(v["error"]["code"], "auth_failed");
    // App gone + lock still held by the app's engine: the CLI reports the lock, never opens a second writer.
    drop(servers);
    let edit = r#"{"type":"AddRequirement","text":"direct"}"#;
    let (code, v) = eak(&dir, &["exec", "2", edit]);
    assert_eq!(code, 1);
    assert_eq!(v["error"]["code"], "project_locked", "{v}");
    // Reading needs no lock (ADR-0104).
    let (code, v) = eak(&dir, &["info"]);
    assert_eq!(code, 0, "{v}");
    assert!(v["busy"].is_string(), "{v}");
    let _ = std::fs::remove_dir_all(root);
}

/// Regression (stress test p07): AutoRoute was killed, and every later call answered
/// `project_locked` because the lock named a process that no longer existed.
#[test]
fn the_lock_of_a_killed_process_is_taken_over() {
    let root = temp_dir("killed");
    let dir = root.join("k.eak");
    drop(eak_runtime::Engine::create(&dir, "Killed").unwrap());
    std::fs::write(dir.join(".lock"), "4000000000").unwrap();
    // Reading works at once; the first call that needs the lock takes it over.
    let (code, v) = eak(&dir, &["info"]);
    assert_eq!(code, 0, "{v}");
    assert!(
        dir.join(".lock").exists(),
        "a read tool leaves the lock alone"
    );
    let edit = r#"{"type":"AddRequirement","text":"5 V in"}"#;
    let (_, v) = eak(&dir, &["exec", "0", edit]);
    assert_eq!(v["ok"], true, "{v}");
    let said = v["recovered"]["message"].as_str().unwrap();
    assert!(said.contains("saved nothing"), "{v}");
    assert!(!dir.join(".lock").exists());
    let (_, v) = eak(&dir, &["exec", "1", edit]);
    assert!(v["recovered"].is_null(), "{v}");
    let _ = std::fs::remove_dir_all(root);
}

/// Regression: an app-endpoint client (MCP, any forwarder) that sends its project context must
/// still get the discovery tools, not "does not run against an open project".
#[test]
fn discovery_tools_answer_while_a_project_is_open() {
    let root = temp_dir("discovery");
    let mut engine = eak_runtime::Engine::create(&root.join("d.eak"), "Disc").unwrap();
    let ctx = eak_harness::CallContext::from_env();
    for tool in ["list_tools", "guide", "design_spec_schema"] {
        let v = eak_harness::handle(&mut engine, &ctx, "app", tool, &json!({}));
        assert_eq!(v["ok"], true, "{tool}: {v}");
    }
}

/// Schema v9 (ADR-0057) through the real CLI: `eak requirements` reads the record and its
/// evaluation, an agent records a working value with `exec`, and the engine refuses the agent's
/// attempt to confirm it.
#[test]
fn cli_records_requirements_and_an_agent_never_confirms_them() {
    let root = temp_dir("req");
    let dir = root.join("req.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Requirements"]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = eak(&dir, &["requirements"]);
    assert_eq!(code, 0, "{r}");
    let c = &r["result"]["report"]["completeness"];
    assert_eq!(c["unknown"], c["total"], "nothing recorded is all UNKNOWN");

    let set = |status: &str| {
        json!({
            "type": "SetRequirementField",
            "path": "supply.input_voltage",
            "status": status,
            "value": {"kind": "range", "min": 4.5, "nom": 5.0, "max": 5.5, "unit": "V"},
            "source": {"kind": "client", "reference": "kick-off call"},
            "owner": "Client PM",
            "risk_if_wrong": "the input protection is re-selected",
        })
    };
    exec(&dir, 0, set("NEEDS_CONFIRMATION"));
    let (code, v) = eak(&dir, &["exec", "1", &set("CONFIRMED").to_string()]);
    assert_ne!(code, 0, "{v}");
    assert_eq!(v["error"]["code"], "precondition", "{v}");

    let (_, r) = eak(&dir, &["requirements"]);
    assert_eq!(r["result"]["revision"], 1);
    let fields = r["result"]["report"]["fields"].as_array().unwrap();
    let f = fields
        .iter()
        .find(|f| f["path"] == "supply.input_voltage")
        .unwrap();
    assert_eq!(f["status"], "NEEDS_CONFIRMATION");
    assert_eq!(f["level"], "provisional");
    assert_eq!(f["value"]["unit"], "V");

    // Schema v11 (ADR-0060): `eak requirement set` records a different value beside the old one
    // as a conflict, and `eak requirement classify` runs the domain classifier.
    let mut other = set("NEEDS_CONFIRMATION");
    other["value"] = json!({"kind": "range", "min": 10.8, "nom": 12.0, "max": 13.2, "unit": "V"});
    other.as_object_mut().unwrap().remove("type");
    let (code, v) = eak(&dir, &["requirement", "set", "1", &other.to_string()]);
    assert_eq!(code, 0, "{v}");
    let warned = v["result"]["warnings"].to_string();
    assert!(warned.contains("conflict"), "{v}");
    let (_, r) = eak(&dir, &["requirements"]);
    let fields = r["result"]["report"]["fields"].as_array().unwrap();
    let f = fields
        .iter()
        .find(|f| f["path"] == "supply.input_voltage")
        .unwrap();
    assert_eq!(f["level"], "missing", "a value in conflict is missing");
    assert_eq!(f["conflicts"].as_array().unwrap().len(), 1);
    let usb = json!({
        "path": "supply.sources",
        "status": "NEEDS_CONFIRMATION",
        "value": {"kind": "text", "text": "USB-C 5 V"},
        "source": {"kind": "client", "reference": "kick-off call"},
        "owner": "Client PM",
        "risk_if_wrong": "the input stage is re-designed",
    });
    let (code, v) = eak(&dir, &["requirement", "set", "2", &usb.to_string()]);
    assert_eq!(code, 0, "{v}");
    let (_, r) = eak(&dir, &["requirements"]);
    assert_eq!(r["result"]["recorded_up_to_date"], false, "{r}");
    let (code, v) = eak(&dir, &["requirement", "classify", "3"]);
    assert_eq!(code, 0, "{v}");
    let (_, r) = eak(&dir, &["requirements"]);
    assert_eq!(r["result"]["recorded_up_to_date"], true, "{r}");
    let usb = &r["result"]["record"]["fields"]["domain.usb_interface"];
    assert_eq!(usb["status"], "NEEDS_CONFIRMATION", "{r}");
    assert_eq!(usb["source"]["kind"], "calculation", "{r}");
    let _ = std::fs::remove_dir_all(root);
}

/// ADR-0090 (M8.2) through the real CLI: the spacing tables come with per-cell provenance, every
/// cell is PROVISIONAL, the loader finds no problem and nothing is a compliance claim.
#[test]
fn cli_reads_spacing_tables_with_per_cell_provenance() {
    let root = temp_dir("tables");
    let dir = root.join("tables.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Tables"]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = eak(&dir, &["call", "spacing_tables"]);
    assert_eq!(code, 0, "{r}");
    let t = &r["result"];
    assert_eq!(t["loader_problems"], json!([]), "{r}");
    assert_eq!(t["compliance_claim"], false);
    let sets = t["datasets"].as_array().unwrap();
    assert_eq!(sets.len(), 3);
    for d in sets {
        assert!(d["cells"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["status"] == "PROVISIONAL"));
        assert_eq!(d["content_sha256"].as_str().unwrap().len(), 64);
    }
    let _ = std::fs::remove_dir_all(root);
}

/// ADR-0091 (M8.4) through the real CLI: the thermal report states its allowed rise, what it does
/// not model and the junction-temperature state; an empty board evaluates no track.
#[test]
fn cli_reads_the_thermal_analysis_with_its_limits() {
    let root = temp_dir("thermal");
    let dir = root.join("thermal.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Thermal"]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = eak(&dir, &["call", "thermal_analysis"]);
    assert_eq!(code, 0, "{r}");
    let t = &r["result"];
    assert_eq!(t["tracks"], json!([]), "{r}");
    assert!(t["allowed_rise_c"].as_f64().unwrap() > 0.0);
    assert!(!t["not_implemented"].as_array().unwrap().is_empty());
    assert!(t["junction_state"].is_string());
    let _ = std::fs::remove_dir_all(root);
}

/// ADR-0093 (M8.7) through the real CLI: the fabrication profile is readable with its hash, is
/// unverified, and has no loader problems.
#[test]
fn cli_reads_the_fabrication_profile_with_its_hash() {
    let root = temp_dir("fabprofile");
    let dir = root.join("fab.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Fab"]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = eak(&dir, &["call", "fab_profile"]);
    assert_eq!(code, 0, "{r}");
    let f = &r["result"];
    assert_eq!(f["problems"], json!([]), "{r}");
    assert_eq!(f["verified"], false);
    assert_eq!(f["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(f["profile"]["id"], "fabricator-standard-2layer");
    let _ = std::fs::remove_dir_all(root);
}

/// ADR-0094 (M9.1) through the real CLI: the simulation status carries the documented model
/// scope, and its results are never verification evidence. Runs without ngspice.
#[test]
fn cli_reports_the_simulation_model_scope() {
    let root = temp_dir("simscope");
    let dir = root.join("sim.eak");
    let (code, v) = eak(&dir, &["new", dir.to_str().unwrap(), "Sim"]);
    assert_eq!(code, 0, "{v}");
    let (code, r) = eak(&dir, &["call", "simulation_status"]);
    assert_eq!(code, 0, "{r}");
    let s = &r["result"]["scope"];
    assert_eq!(s["elements"].as_array().unwrap().len(), 7, "{r}");
    assert!(s["evidence_status"]
        .as_str()
        .unwrap()
        .contains("never verification evidence"));
    assert!(!s["not_supported"].as_array().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(root);
}
