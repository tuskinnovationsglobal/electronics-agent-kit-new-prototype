//! IPC contract tests: the desktop command layer exercised as plain Rust functions
//! (no window, no WebView), so they run headless on every CI OS.

use eak_core::{Point, Project, Rotation, SymbolField};
use eak_desktop::*;
use eak_runtime::command::Command as C;
use eak_runtime::index::Index;
use eak_runtime::store::{self, EntryKind, EntryState, JournalEntry};
use eak_runtime::{fixtures, CommandError, Engine};
use std::path::PathBuf;

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("eak-desktop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn session() -> Session {
    Session::new(Index::in_memory())
}

/// Save a prepared export as the window does, with `chosen` as the answer of the dialog.
fn save<T>(s: &Session, ready: exports::Prepared<T>, chosen: PathBuf) -> export_save::Saved<T> {
    let done = export_save::ExportState::load(None)
        .save(&ready.package, None, |_| Ok(Some(chosen)))
        .unwrap()
        .unwrap();
    exports::record(s, ready, done)
}

fn path(d: &std::path::Path) -> String {
    d.display().to_string()
}

fn outline() -> C {
    C::SetBoardOutline {
        points: vec![
            Point::mm(0.0, 0.0),
            Point::mm(30.0, 0.0),
            Point::mm(30.0, 20.0),
            Point::mm(0.0, 20.0),
        ],
    }
}

#[test]
fn execute_undo_redo_go_through_the_engine_as_human_with_revision_checks() {
    let d = tmpdir("exec");
    let s = session();
    let snap = create_project(&s, &path(&d), "Shell test").unwrap();
    assert_eq!(snap.project.revision, 0);
    assert!(!snap.can_undo);

    let r = execute_command(&s, 0, outline()).unwrap();
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(r.revision_after, 1);

    // A request built from a stale render is rejected, never applied.
    let stale = execute_command(&s, 0, C::SetProjectName { name: "x".into() }).unwrap();
    assert!(!stale.accepted);
    assert!(matches!(
        stale.error,
        Some(CommandError::StaleRevision {
            expected: 0,
            actual: 1
        })
    ));
    assert!(
        !undo(&s, 0).unwrap().accepted,
        "stale undo must be rejected"
    );

    let u = undo(&s, 1).unwrap();
    assert!(u.accepted, "{:?}", u.error);
    assert!(current_project(&s)
        .unwrap()
        .project
        .pcb
        .board
        .outline
        .is_empty());
    let r2 = redo(&s, 2).unwrap();
    assert!(r2.accepted, "{:?}", r2.error);
    let snap = current_project(&s).unwrap();
    assert_eq!(snap.project.revision, 3);
    assert_eq!(snap.project.pcb.board.outline.len(), 4);

    let events = events_since(&s, 0).unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    for k in [
        "project_created",
        "command_applied",
        "command_rejected",
        "undo",
        "redo",
    ] {
        assert!(kinds.contains(&k), "missing event {k}: {kinds:?}");
    }
    let applied = events.iter().find(|e| e.kind == "command_applied").unwrap();
    assert_eq!(applied.actor, "human:user");
    let last = events.last().unwrap().seq;
    assert!(events_since(&s, last).unwrap().is_empty());

    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn reopen_restores_state_history_and_recent_index() {
    let d = tmpdir("reopen");
    let s = session();
    create_project(&s, &path(&d), "Reopen").unwrap();
    assert!(execute_command(&s, 0, outline()).unwrap().accepted);
    close_project(&s).unwrap();
    assert_eq!(
        current_project(&s).unwrap_err(),
        "no project is open",
        "closed session has no engine"
    );

    let snap = open_project(&s, &path(&d), false).unwrap();
    assert_eq!(snap.project.revision, 1);
    assert!(snap.can_undo, "undo history is rebuilt from the journal");
    // Re-opening the folder that is already open releases our own lock first.
    let again = open_project(&s, &path(&d), false).unwrap();
    assert_eq!(again.project.id, snap.project.id);

    let recent = recent_projects(&s, 10).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path, path(&d));
    assert_eq!(recent[0].name, "Reopen");
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn invalid_requests_fail_safely() {
    let s = session();
    assert!(create_project(&s, "relative/dir", "x")
        .unwrap_err()
        .contains("absolute"));
    assert!(open_project(&s, "  ", false).is_err());
    assert_eq!(
        execute_command(&s, 0, outline()).unwrap_err(),
        "no project is open"
    );
    assert!(run_check(&s, Check::Erc).is_err());

    let d = tmpdir("dup");
    create_project(&s, &path(&d), "One").unwrap();
    close_project(&s).unwrap();
    assert!(create_project(&s, &path(&d), "Two")
        .unwrap_err()
        .contains("already contains"));
    assert!(create_project(&s, &path(&d), " ").is_err());

    // A missing index disables the recent list without blocking project work.
    let no_index = Session::new(Err("disk full".into()));
    assert!(recent_projects(&no_index, 5)
        .unwrap_err()
        .contains("disk full"));
    assert!(open_project(&no_index, &path(&d), false).is_ok());
    close_project(&no_index).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// Regression: Windows Explorer "Copy as path" wraps the folder in double quotes
/// (`"C:\test of eak"`); the quotes and surrounding blanks must not make it "not absolute".
#[test]
fn quoted_project_paths_are_accepted() {
    let d = tmpdir("quoted path");
    let s = session();
    let snap = create_project(&s, &format!("  \"{}\" ", path(&d)), "Quoted").unwrap();
    assert_eq!(snap.dir.as_deref(), Some(path(&d).as_str()));
    close_project(&s).unwrap();

    let again = open_project(&s, &format!("'{}'", path(&d)), false).unwrap();
    assert_eq!(again.project.id, snap.project.id);
    close_project(&s).unwrap();

    // Stripping quotes never turns a relative or empty path into a valid one.
    assert!(create_project(&s, "\"relative/dir\"", "x")
        .unwrap_err()
        .contains("absolute"));
    assert!(open_project(&s, "\"\"", false).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn locked_project_needs_explicit_take_over() {
    let d = tmpdir("lock");
    let holder = Engine::create(&d, "Held").unwrap();
    let s = session();
    assert!(open_project(&s, &path(&d), false)
        .unwrap_err()
        .contains("locked"));
    // The holder is this live process: takeover is refused, never forced (ADR-0029).
    assert!(open_project(&s, &path(&d), true)
        .unwrap_err()
        .contains("locked"));
    drop(holder);
    // A lock left by a process that is gone is an interrupted session: takeover recovers it.
    std::fs::write(d.join(".lock"), "4000000000").unwrap();
    assert!(open_project(&s, &path(&d), false)
        .unwrap_err()
        .contains("interrupted"));
    let snap = open_project(&s, &path(&d), true).unwrap();
    assert_eq!(snap.project.name, "Held");
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn unknown_outcome_blocks_writes_until_acknowledged() {
    let d = tmpdir("recover");
    drop(Engine::create(&d, "Crash").unwrap());
    // A pending operation whose revisions match neither side of the on-disk project.
    store::append_journal(
        &d,
        &JournalEntry {
            op_id: "op_lost".into(),
            state: EntryState::Pending,
            kind: EntryKind::Do,
            target_op: None,
            revision_before: 5,
            revision_after: 6,
            actor: "human:user".into(),
            command: "SetProjectName".into(),
            commands: vec![],
            changes: vec![],
            timestamp_ms: 0,
        },
    )
    .unwrap();
    let s = session();
    let snap = open_project(&s, &path(&d), false).unwrap();
    assert!(snap.blocked.is_some());
    assert_eq!(snap.recovery.reconciled.len(), 1);
    let r = execute_command(&s, 0, outline()).unwrap();
    assert!(matches!(r.error, Some(CommandError::Precondition(_))));
    let snap = acknowledge_recovery(&s).unwrap();
    assert!(snap.blocked.is_none());
    assert!(execute_command(&s, 0, outline()).unwrap().accepted);
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn checks_are_revision_bound_and_saved_as_evidence() {
    let d = tmpdir("checks");
    let s = session();
    create_project(&s, &path(&d), "Checks").unwrap();
    let r = execute_command(
        &s,
        0,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: "R_0603".into(),
            position: Point::mm(50.0, 50.0),
            rotation: Rotation::R0,
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        },
    )
    .unwrap();
    assert!(r.accepted, "{:?}", r.error);
    let rev = current_project(&s).unwrap().project.revision;

    let erc = run_check(&s, Check::Erc).unwrap();
    assert_eq!(erc.report.check, "ERC");
    assert_eq!(erc.report.revision, rev);
    assert!(
        erc.report.errors > 0,
        "unconnected resistor must be flagged"
    );
    assert!(erc
        .report
        .findings
        .iter()
        .any(|f| f.objects.contains(&r.created[0])));
    let ev = PathBuf::from(erc.evidence_path.unwrap());
    assert!(ev.starts_with(&d) && ev.exists());

    let drc = run_check(&s, Check::Drc).unwrap();
    assert_eq!(drc.report.check, "DRC");
    assert_eq!(drc.report.revision, rev);
    assert!(!drc.report.not_implemented.is_empty());
    assert!(PathBuf::from(drc.evidence_path.unwrap()).exists());
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn geometry_is_derived_from_eak_ir_with_cross_probe_ids() {
    let mut e = Engine::in_memory(Project::new("geom"));
    fixtures::build_schematic(&mut e).unwrap();
    fixtures::build_pcb(&mut e).unwrap();
    let p = e.project();
    let g = geometry(p);
    assert_eq!(g.symbols.len(), p.schematic.symbols.len());
    assert_eq!(g.footprints.len(), p.pcb.footprints.len());
    assert!(!g.footprints.is_empty());
    for f in &g.footprints {
        assert!(
            g.symbols.iter().any(|s| s.id == f.symbol_id),
            "footprint {} must cross-probe to a symbol",
            f.refdes
        );
        let inst = &p.pcb.footprints[&f.id];
        let def = &p.library[&inst.component_id];
        assert_eq!(f.pads.len(), def.footprint.pads.len());
        for (pad, pd) in f.pads.iter().zip(&def.footprint.pads) {
            assert_eq!(pad.position, p.pad_position(inst, pd));
        }
        assert!(
            f.pads.iter().any(|pad| pad.net.is_some()),
            "pad nets synced"
        );
    }
    for s in &g.symbols {
        let inst = &p.schematic.symbols[&s.id];
        for pin in &s.pins {
            assert_eq!(Some(pin.position), p.pin_position(inst, &pin.number));
        }
    }

    // The canvas gets every field and label text, and each sheet's frame, from the shared drawing.
    let of = |id: &str, field: Option<SymbolField>| {
        g.texts
            .iter()
            .find(|t| t.object == id && t.field == field)
            .unwrap_or_else(|| panic!("no {field:?} text for {id}"))
    };
    for s in p.schematic.symbols.values() {
        assert_eq!(of(&s.id, Some(SymbolField::Refdes)).text, s.refdes);
        if !s.value.is_empty() {
            assert_eq!(of(&s.id, Some(SymbolField::Value)).text, s.value);
        }
    }
    for l in p.schematic.labels.values() {
        assert_eq!(of(&l.id, None).text, l.name);
    }
    assert_eq!(g.frames.len(), 1);
    assert!(g.frames[0].lines.len() > 8);
    let title = format!("Title: {}", p.name);
    assert!(g.frames[0].texts.iter().any(|t| t.text == title));

    // Quarter turns swap the drawn extents.
    let sym = g.symbols[0].clone();
    let rev = p.revision;
    let r = e.execute(eak_runtime::CommandRequest {
        expected_revision: rev,
        actor: eak_runtime::Actor::human(),
        command: C::RotateSymbol {
            symbol_id: sym.id.clone(),
            rotation: Rotation::R90,
        },
        approval: None,
    });
    assert!(r.accepted, "{:?}", r.error);
    let turned = geometry(e.project())
        .symbols
        .into_iter()
        .find(|s| s.id == sym.id)
        .unwrap();
    assert_eq!((turned.half_w, turned.half_h), (sym.half_h, sym.half_w));

    // Wire shape consumed by src/types.ts.
    let v = serde_json::to_value(snapshot(&e)).unwrap();
    for key in [
        "project", "dir", "can_undo", "can_redo", "blocked", "recovery", "geometry",
    ] {
        assert!(v.get(key).is_some(), "snapshot key {key}");
    }
    let fp = &v["geometry"]["footprints"][0];
    for key in [
        "id",
        "symbol_id",
        "refdes",
        "side",
        "position",
        "half_w",
        "pads",
    ] {
        assert!(fp.get(key).is_some(), "footprint key {key}");
    }
}

#[test]
fn frontend_invokes_exactly_the_registered_commands() {
    let api = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/api.ts"),
    )
    .unwrap();
    let names = |decl: &str| -> Vec<String> {
        let start = api
            .find(decl)
            .unwrap_or_else(|| panic!("api.ts declares {decl}"));
        let list = &api[start..api[start..].find(']').unwrap() + start];
        list.split('"')
            .skip(1)
            .step_by(2)
            .map(String::from)
            .collect()
    };
    let mut ts = names("IPC_COMMANDS = [");
    ts.extend(names("TERMINAL_IPC = ["));
    ts.extend(names("AGENT_IPC = ["));
    ts.sort();
    let mut rust: Vec<String> = IPC_COMMANDS.iter().map(|s| s.to_string()).collect();
    rust.extend(
        eak_desktop::terminal::TERMINAL_COMMANDS
            .iter()
            .map(|s| s.to_string()),
    );
    rust.extend(
        eak_desktop::agents::AGENT_COMMANDS
            .iter()
            .map(|s| s.to_string()),
    );
    rust.sort();
    assert_eq!(ts, rust);
}

#[test]
fn library_lists_builtin_parts_with_pins() {
    let lib = library_components();
    assert!(lib.len() >= 4);
    let r = lib.iter().find(|c| c.id == "R_0603").expect("R_0603");
    assert_eq!(r.refdes_prefix, "R");
    assert_eq!(r.pins.len(), 2);
}

/// The editor flow the UI drives: place, wire, outline, sync, route, check, export, reopen.
#[test]
fn editor_flow_places_wires_routes_and_exports_gerbers() {
    let d = tmpdir("editor");
    let s = session();
    create_project(&s, &path(&d), "Editor flow").unwrap();
    let mut rev = 0;
    let mut run = |c: C| {
        let r = execute_command(&s, rev, c).unwrap();
        assert!(r.accepted, "{:?}", r.error);
        rev = r.revision_after;
        r
    };
    let place = |x: f64| C::PlaceSymbol {
        sheet_id: None,
        component_id: "R_0603".into(),
        position: Point::mm(x, 50.0),
        rotation: Rotation::default(),
        refdes: None,
        value: None,
        mirror: false,
        no_connects: vec![],
    };
    let a = run(place(40.0)).created[0].clone();
    let b = run(place(80.0)).created[0].clone();
    run(C::ConnectPins {
        a_symbol: a,
        a_pin: "2".into(),
        b_symbol: b,
        b_pin: "1".into(),
    });
    run(outline());
    run(C::SyncSchematicToPcb);
    run(C::AutoPlace {
        grid: None,
        only_unplaced: false,
        bottom_passives: false,
    });
    run(C::AutoRoute {
        nets: None,
        options: Default::default(),
    });
    let snap = current_project(&s).unwrap();
    assert_eq!(snap.geometry.footprints.len(), 2);

    let erc = run_check(&s, Check::Erc).unwrap();
    let drc = run_check(&s, Check::Drc).unwrap();
    assert_eq!(erc.report.revision, snap.project.revision);
    assert_eq!(drc.report.revision, snap.project.revision);
    let dfm = run_check(&s, Check::Dfm).unwrap();
    assert_eq!(dfm.report.check, "DFM");
    assert_eq!(dfm.report.revision, snap.project.revision);
    assert!(dfm.evidence_path.is_some());

    // The outer pin of each resistor is open, an ERC error: no fabrication file, and no dialog,
    // because a refused export has nothing to save. The reports are kept for the person to read.
    assert!(erc.report.errors > 0);
    let refused = exports::fabrication(&s).err().unwrap();
    assert!(refused.contains("ERC"), "{refused}");
    assert!(refused.contains("not even as a draft"), "{refused}");
    assert!(!d.join("output").exists());
    assert_eq!(saved_checks(&s).unwrap().len(), 3);

    close_project(&s).unwrap();
    let again = open_project(&s, &path(&d), false).unwrap();
    assert_eq!(again.project.revision, snap.project.revision);
    assert_eq!(again.project.pcb.footprints.len(), 2);
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// ADR-0120: the package goes to a new folder where the person chose, says DRAFT in its name, and the
/// project keeps the same files. Cancelling leaves the project as it was.
#[test]
fn a_fabrication_export_goes_where_the_person_chose_and_the_project_keeps_a_copy() {
    let d = tmpdir("fabrication");
    {
        let mut e = Engine::create(&d, "Routed").unwrap();
        fixtures::build_schematic(&mut e).unwrap();
        fixtures::build_pcb(&mut e).unwrap();
    }
    let s = session();
    let snap = open_project(&s, &path(&d), false).unwrap();
    let ready = exports::fabrication(&s).unwrap();
    let cancelled = export_save::ExportState::load(None)
        .save(&ready.package, None, |_| Ok(None))
        .unwrap();
    assert!(cancelled.is_none());
    assert!(!d.join("output").exists() && saved_checks(&s).unwrap().is_empty());

    let away = tmpdir("fabrication-away");
    std::fs::create_dir_all(&away).unwrap();
    let out = save(&s, ready, away.clone());
    assert_eq!(out.note, None);
    let made = PathBuf::from(&out.path);
    let rev = snap.project.revision;
    assert_eq!(
        made,
        away.join(format!(
            "{}-gerbers-rev{rev}-DRAFT-not-for-fabrication",
            export_save::safe_name(&snap.project.name)
        ))
    );
    let manifest = &out.result.manifest;
    let names: Vec<&str> = manifest.files.iter().map(|f| f.name.as_str()).collect();
    for ext in [
        ".gtl",
        ".gbl",
        ".gm1",
        ".drl",
        "fab-pack.zip",
        "fab-README.txt",
        "BOM.csv",
        "CPL.csv",
    ] {
        assert!(names.iter().any(|n| n.ends_with(ext)), "missing {ext}");
    }
    let checks: Vec<&str> = out
        .result
        .reports
        .iter()
        .map(|r| r.check.as_str())
        .collect();
    assert_eq!(checks, ["ERC", "DRC", "MECH", "DFM"]);
    assert!(manifest.gates.iter().any(|g| g.check == "DFM"));
    let copy = d.join("output").join(format!("rev-{rev}"));
    assert_eq!(out.record_dir, Some(path(&copy)));
    for dir in [&made, &copy] {
        assert!(eak_manufacturing::verify_package(dir).unwrap().is_empty());
    }
    assert_eq!(saved_checks(&s).unwrap().len(), 3);

    // The project moves on while the dialog is open: the file is saved, the note says what is not.
    let ready = exports::findings(
        &s,
        Check::Erc,
        eak_manufacturing::findings_export::FindingsFormat::Csv,
    )
    .unwrap();
    let r = execute_command(&s, rev, C::SetProjectName { name: "v2".into() }).unwrap();
    assert!(r.accepted, "{:?}", r.error);
    let late = save(&s, ready, away.join("erc.csv"));
    assert!(away.join("erc.csv").is_file());
    assert!(late.note.unwrap().contains("the project changed"));

    assert!(exports::view_image(&s, b"MZ".to_vec()).is_err());
    let png = exports::view_image(&s, b"\x89PNG\r\n\x1a\nrest".to_vec()).unwrap();
    assert_eq!(png.package.files[0].0, PathBuf::from("v2-board-3d.png"));
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&away);
}

/// D3: the BOM dialog's preview and export, and the schematic/netlist documents, each in its
/// own revision folder with a manifest that lists every file and stays DRAFT here (no outline).
#[test]
fn bom_and_document_exports_are_revision_bound_and_draft() {
    use eak_manufacturing::bom_config::{BomColumn, BomConfig, BomField, Grouping, SortDir};
    use eak_manufacturing::outputs::{BomFormat, BomRequest, OutputRequest};
    let s = session();
    assert!(
        bom_table(&s, &BomConfig::default()).is_err(),
        "no project open"
    );
    let d = tmpdir("outputs");
    create_project(&s, &path(&d), "Outputs").unwrap();
    for (rev, x) in [(0, 40.0), (1, 80.0)] {
        let r = execute_command(
            &s,
            rev,
            C::PlaceSymbol {
                sheet_id: None,
                component_id: "R_0603".into(),
                position: Point::mm(x, 50.0),
                rotation: Rotation::default(),
                refdes: None,
                value: None,
                mirror: false,
                no_connects: vec![],
            },
        )
        .unwrap();
        assert!(r.accepted, "{:?}", r.error);
    }
    let config = BomConfig {
        columns: vec![
            BomColumn {
                field: BomField::Designator,
                header: Some("Ref".into()),
                sort: SortDir::Desc,
            },
            BomColumn::new(BomField::Quantity),
        ],
        grouping: Grouping::Designator,
        ..BomConfig::default()
    };
    let preview = bom_table(&s, &config).unwrap();
    assert_eq!(preview.headers, ["Ref", "Quantity"]);
    assert_eq!(preview.rows.len(), 2);

    let away = tmpdir("outputs-away");
    std::fs::create_dir_all(&away).unwrap();
    let ready = exports::bom(
        &s,
        BomRequest {
            config: config.clone(),
            format: BomFormat::Xlsx,
        },
    )
    .unwrap();
    assert_eq!(
        ready.package.target,
        export_save::Target::File {
            name: "Outputs-BOM.xlsx".into(),
            ext: "xlsx".into()
        }
    );
    let saved = save(&s, ready, away.join("parts.xlsx"));
    assert!(std::fs::read(away.join("parts.xlsx"))
        .unwrap()
        .starts_with(b"PK"));
    let bom = saved.result;
    assert!(bom.out_dir.ends_with("bom"), "{}", bom.out_dir);
    assert_eq!(bom.manifest.revision, 2);
    assert_eq!(bom.manifest.status, eak_manufacturing::PackageStatus::Draft);
    let kinds: Vec<&str> = bom.manifest.files.iter().map(|f| f.kind.as_str()).collect();
    assert_eq!(kinds, ["bom-xlsx", "bom-config"]);
    let dir = std::path::Path::new(&bom.out_dir);
    assert!(eak_manufacturing::verify_package(dir).unwrap().is_empty());
    // The saved configuration loads back as the same configuration.
    let saved = bom
        .manifest
        .files
        .iter()
        .find(|f| f.kind == "bom-config")
        .unwrap();
    let json = std::fs::read_to_string(dir.join(&saved.name)).unwrap();
    assert_eq!(BomConfig::from_json(&json).unwrap(), config);

    // One document is one file, with its own type; the start of the file says it is that type.
    let one = |pdf, svg, png| OutputRequest {
        schematic_pdf: pdf,
        schematic_svg: svg,
        schematic_png: png,
        ..OutputRequest::default()
    };
    for (request, ext, magic) in [
        (one(true, false, false), "pdf", &b"%PDF"[..]),
        (one(false, true, false), "svg", &b"<"[..]),
        (one(false, false, true), "png", &b"\x89PNG\r\n\x1a\n"[..]),
    ] {
        let ready = exports::documents(&s, request).unwrap();
        let export_save::Target::File { name, ext: filter } = &ready.package.target else {
            panic!("{ext}: not a single file");
        };
        assert_eq!(filter, ext);
        assert!(
            name.starts_with("Outputs-") && name.ends_with(ext),
            "{name}"
        );
        let file = away.join(format!("mine.{ext}"));
        save(&s, ready, file.clone());
        let bytes = std::fs::read(&file).unwrap();
        assert!(bytes.starts_with(magic), "{ext}");
        assert!(ext != "svg" || String::from_utf8_lossy(&bytes).contains("<svg"));
    }
    let ready = exports::documents(
        &s,
        OutputRequest {
            schematic_pdf: true,
            schematic_svg: true,
            schematic_png: true,
            ipc_d_356: true,
            netlist_json: true,
            ..OutputRequest::default()
        },
    )
    .unwrap();
    let docs = save(&s, ready, away.clone()).result;
    assert!(away
        .join("Outputs-documents-rev2")
        .join("manifest.json")
        .is_file());
    let _ = std::fs::remove_dir_all(&away);
    assert!(docs.out_dir.ends_with("documents"), "{}", docs.out_dir);
    let kinds: Vec<&str> = docs
        .manifest
        .files
        .iter()
        .map(|f| f.kind.as_str())
        .collect();
    assert_eq!(kinds, ["pdf", "svg", "png", "ipc-d-356", "netlist-json"]);
    assert!(docs
        .manifest
        .blocking_reasons
        .iter()
        .any(|b| b.contains("no outline")));
    let checks: Vec<&str> = docs.reports.iter().map(|r| r.check.as_str()).collect();
    assert_eq!(checks, ["ERC", "DRC", "MECH", "DFM"]);
    assert!(
        eak_manufacturing::verify_package(std::path::Path::new(&docs.out_dir))
            .unwrap()
            .is_empty()
    );
    assert!(exports::documents(&s, OutputRequest::default()).is_err());
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn export_without_outline_or_project_fails_loudly() {
    let s = session();
    assert!(exports::fabrication(&s).is_err());
    let d = tmpdir("noexport");
    create_project(&s, &path(&d), "No outline").unwrap();
    let e = exports::fabrication(&s).err().unwrap();
    assert!(e.contains("outline"), "{e}");
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// M4.2/M4.3 (ADR-0060): the Requirements panel's read is the record, its evaluation and the
/// live classification; an edit through `execute_command` shows on the next read, and a different
/// value is a conflict, never an overwrite.
#[test]
fn requirements_report_reads_the_record_and_its_classification() {
    use eak_core::requirements::{ReqSource, ReqStatus, ReqValue, SourceKind};
    let s = session();
    assert!(requirements_report(&s).is_err(), "no project open");
    let d = tmpdir("requirements");
    create_project(&s, &path(&d), "Requirements panel").unwrap();
    let before = requirements_report(&s).unwrap();
    assert_eq!(before.revision, 0);
    assert!(before.classification.classes.is_empty());
    assert!(before.recorded_up_to_date);
    assert!(!before.catalogue.fields.is_empty());
    assert!(!before.catalogue.units.is_empty());
    let set = |text: &str, rev: u64| {
        execute_command(
            &s,
            rev,
            C::SetRequirementField {
                path: "supply.sources".into(),
                status: ReqStatus::Confirmed,
                value: Some(ReqValue::Text { text: text.into() }),
                source: Some(ReqSource {
                    kind: SourceKind::Client,
                    reference: "kick-off call".into(),
                }),
                derived_from: vec![],
                owner: Some("Client PM".into()),
                risk_if_wrong: None,
                note: None,
                supersede: false,
            },
        )
        .unwrap()
    };
    assert!(set("USB-C 5 V", 0).accepted);
    let after = requirements_report(&s).unwrap();
    assert_eq!(after.revision, 1);
    let usb = after
        .classification
        .classes
        .iter()
        .find(|c| c.id == "usb_interface");
    assert!(usb.is_some(), "a confirmed USB source is evidence");
    assert!(!after.recorded_up_to_date, "not classified yet");
    // A different value is kept beside the confirmed one.
    let r = set("12 V adapter", 1);
    assert!(r.accepted);
    let view = requirements_report(&s).unwrap();
    assert_eq!(view.record.fields["supply.sources"].conflicts.len(), 1);
    let r = execute_command(&s, 2, C::ClassifyDomain).unwrap();
    assert!(r.accepted, "{:?}", r.error);
    assert!(requirements_report(&s).unwrap().recorded_up_to_date);
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn domain_classification_is_revision_bound_and_needs_no_model() {
    let s = session();
    assert!(domain_classification(&s).is_err(), "no project open");
    let d = tmpdir("domain");
    create_project(&s, &path(&d), "ESP32 dashboard").unwrap();
    let before = domain_classification(&s).unwrap();
    assert_eq!(before.revision, 0);
    let r = execute_command(
        &s,
        0,
        C::AddRequirement {
            text: "ESP32-S3 with Wi-Fi and BLE, USB-C powered, 3.3 V logic".into(),
        },
    )
    .unwrap();
    assert!(r.accepted);
    let after = domain_classification(&s).unwrap();
    assert_eq!(after.revision, 1);
    assert_eq!(
        after.classification.primary.as_deref(),
        Some("esp32_dev_board")
    );
    assert_eq!(after.classification.registry_classes, 100);
    assert!(!after.classification.not_implemented.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn connectivity_reports_the_ratsnest_for_the_current_revision() {
    let s = session();
    assert!(connectivity(&s).is_err(), "no project open");
    let d = tmpdir("connectivity");
    create_project(&s, &path(&d), "Ratsnest").unwrap();
    let mut rev = 0;
    let mut run = |c: C| {
        let r = execute_command(&s, rev, c).unwrap();
        assert!(r.accepted, "{:?}", r.error);
        rev = r.revision_after;
        r
    };
    let place = |x: f64| C::PlaceSymbol {
        sheet_id: None,
        component_id: "R_0603".into(),
        position: Point::mm(x, 50.0),
        rotation: Rotation::default(),
        refdes: None,
        value: None,
        mirror: false,
        no_connects: vec![],
    };
    let a = run(place(40.0)).created[0].clone();
    let b = run(place(80.0)).created[0].clone();
    run(C::ConnectPins {
        a_symbol: a,
        a_pin: "2".into(),
        b_symbol: b,
        b_pin: "1".into(),
    });
    run(outline());
    run(C::SyncSchematicToPcb);
    run(C::AutoPlace {
        grid: None,
        only_unplaced: false,
        bottom_passives: false,
    });
    let before = connectivity(&s).unwrap();
    assert_eq!(
        before.revision,
        current_project(&s).unwrap().project.revision
    );
    assert!(
        !before.connectivity.ratsnest.is_empty(),
        "placed but unrouted: the connection is an airwire"
    );
    run(C::AutoRoute {
        nets: None,
        options: Default::default(),
    });
    let after = connectivity(&s).unwrap();
    assert_eq!(
        after.revision,
        current_project(&s).unwrap().project.revision
    );
    assert!(after.revision > before.revision);
    assert!(
        after.connectivity.ratsnest.is_empty(),
        "routed: no airwires"
    );
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn library_search_merges_builtin_and_project_and_keeps_provenance() {
    let d = tmpdir("libsearch");
    let s = session();
    create_project(&s, &path(&d), "Lib").unwrap();
    let all = library_search(&s, "", "", "all").unwrap();
    // Nothing is in the project yet. (The headless library store is shared by every test
    // process, so personal or imported parts may also be listed beside the built-ins.)
    assert!(all.iter().all(|p| p.source != "project" && !p.in_project));
    assert!(all.iter().any(|p| p.source == "builtin"));
    // Search is AND-over-terms across fields and filterable by category / source.
    let r = library_search(&s, "resistor 0603", "", "all").unwrap();
    assert!(r.iter().any(|p| p.id == "R_0603"));
    assert!(library_search(&s, "resistor", "LED", "all")
        .unwrap()
        .is_empty());
    assert!(library_search(&s, "", "", "project").unwrap().is_empty());
    // Place + edit through typed commands; the project copy shadows the built-in and the
    // original provenance text is preserved.
    let builtin_prov = eak_core::builtin::get("R_0603").unwrap().provenance;
    let r = execute_command(
        &s,
        0,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: "R_0603".into(),
            position: Point::mm(0.0, 0.0),
            rotation: Rotation::default(),
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        },
    )
    .unwrap();
    assert!(r.accepted, "{:?}", r.error);
    let r = execute_command(
        &s,
        r.revision_after,
        C::SetComponentProperties {
            component_id: "R_0603".into(),
            manufacturer: Some("Yageo".into()),
            mpn: Some("RC0603FR-0710KL".into()),
            distributor: Some("C25804".into()),
            datasheet: None,
        },
    )
    .unwrap();
    assert!(r.accepted, "{:?}", r.error);
    let hit = library_search(&s, "C25804", "", "all").unwrap();
    assert_eq!(hit.len(), 1);
    assert_eq!(hit[0].source, "project");
    assert!(hit[0].in_project);
    assert_eq!(hit[0].def.provenance, builtin_prov);
    assert_eq!(hit[0].def.mpn.as_deref(), Some("RC0603FR-0710KL"));
}

#[test]
fn footprint_candidates_only_offer_assignable_footprints() {
    let d = tmpdir("fpcand");
    let s = session();
    create_project(&s, &path(&d), "Lib").unwrap();
    let c = footprint_candidates(&s, "R_0603").unwrap();
    let target = eak_core::builtin::get("R_0603").unwrap();
    for cand in &c {
        assert_ne!(cand.footprint.name, target.footprint.name);
        let mut t = target.clone();
        t.footprint = cand.footprint.clone();
        t.pin_map = cand.pin_map.clone();
        assert!(t.validate().is_empty(), "{}: {:?}", cand.name, t.validate());
    }
    assert!(footprint_candidates(&s, "NOPE").is_err());
}

/// Interactive routing end to end: `route_step` proposes a legal path for an airwire, the tool
/// commits it as one `Batch`, DRC finds no clearance or short violation, and one undo removes
/// the whole route.
#[test]
fn route_step_result_commits_as_one_batch_and_undoes_in_one_step() {
    use eak_engineering::interactive::{BendMode, RouteStepRequest};
    let s = session();
    let req = |net: &str, from: Point, to: Point| RouteStepRequest {
        net: net.into(),
        layer: eak_core::CopperLayer::Top,
        from,
        to,
        mode: BendMode::Diagonal45,
        width: None,
        via_at_start: false,
        conflict: Default::default(),
        via: None,
        pending: Default::default(),
    };
    assert!(route_step(&s, &req("N", Point::default(), Point::mm(1.0, 0.0))).is_err());
    let d = tmpdir("route-step");
    create_project(&s, &path(&d), "Route step").unwrap();
    let mut rev = 0;
    let mut run = |c: C| {
        let r = execute_command(&s, rev, c).unwrap();
        assert!(r.accepted, "{:?}", r.error);
        rev = r.revision_after;
        r
    };
    let place = |x: f64| C::PlaceSymbol {
        sheet_id: None,
        component_id: "R_0603".into(),
        position: Point::mm(x, 50.0),
        rotation: Rotation::default(),
        refdes: None,
        value: None,
        mirror: false,
        no_connects: vec![],
    };
    let a = run(place(40.0)).created[0].clone();
    let b = run(place(80.0)).created[0].clone();
    run(C::ConnectPins {
        a_symbol: a,
        a_pin: "2".into(),
        b_symbol: b,
        b_pin: "1".into(),
    });
    run(outline());
    run(C::SyncSchematicToPcb);
    run(C::AutoPlace {
        grid: None,
        only_unplaced: false,
        bottom_passives: false,
    });
    let before = connectivity(&s).unwrap();
    let (net, from, to) = before.connectivity.ratsnest[0].clone();

    let step = route_step(&s, &req(&net, from, to)).unwrap();
    assert_eq!(step.revision, before.revision);
    assert!(step.step.reached, "{:?}", step.step);
    assert!(!step.step.segments.is_empty());
    let commands: Vec<C> = step
        .step
        .segments
        .iter()
        .map(|sg| C::AddTrack {
            layer: step.step.layer,
            a: sg.a,
            b: sg.b,
            width: Some(step.step.width),
            net: net.clone(),
            arc_deg: None,
        })
        .collect();
    let n = commands.len();
    let r = run(C::Batch {
        commands,
        label: Some(format!("Route {net}")),
        reject_if_new: vec![],
    });
    assert_eq!(r.revision_after, before.revision + 1, "one revision");
    assert_eq!(current_project(&s).unwrap().project.pcb.tracks.len(), n);
    assert!(connectivity(&s).unwrap().connectivity.ratsnest.is_empty());
    let drc = run_check(&s, Check::Drc).unwrap();
    assert!(
        !drc.report
            .findings
            .iter()
            .any(|f| f.rule_id == "DRC-002" || f.rule_id == "DRC-003"),
        "route step produced a clearance violation: {:?}",
        drc.report.findings
    );

    let u = undo(&s, r.revision_after).unwrap();
    assert!(u.accepted);
    assert!(current_project(&s).unwrap().project.pcb.tracks.is_empty());
    assert!(!connectivity(&s).unwrap().connectivity.ratsnest.is_empty());
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn model_file_read_is_limited_to_absolute_model_files() {
    let d = tmpdir("model_read");
    std::fs::create_dir_all(&d).unwrap();
    let step = d.join("r.step");
    std::fs::write(&step, b"ISO-10303-21;").unwrap();
    assert_eq!(read_model_file(&path(&step)).unwrap(), b"ISO-10303-21;");
    let txt = d.join("secret.txt");
    std::fs::write(&txt, b"x").unwrap();
    assert!(read_model_file(&path(&txt)).is_err());
    assert!(read_model_file("r.step").is_err());
    assert!(read_model_file(&path(&d.join("missing.step"))).is_err());
}

/// Slice E5: the zone fills the PCB editor draws come with the connectivity of the same revision
/// and are the engine's fill (`fill_view`, the DRC raster); an edited stack-up survives a save and
/// reopen unchanged (stack-up round trip).
#[test]
fn zone_fills_follow_the_revision_and_the_stackup_round_trips() {
    let s = session();
    let d = tmpdir("planes");
    create_project(&s, &path(&d), "Planes").unwrap();
    let mut rev = 0;
    let mut run = |c: C| {
        let r = execute_command(&s, rev, c).unwrap();
        assert!(r.accepted, "{:?}", r.error);
        rev = r.revision_after;
    };
    run(outline());
    run(C::AddVia {
        position: Point::mm(15.0, 10.0),
        net: "GND".into(),
        drill: None,
        diameter: None,
        from: None,
        to: None,
    });
    run(C::AddZone {
        layer: eak_core::CopperLayer::Bottom,
        net: "GND".into(),
        outline: vec![
            Point::mm(1.0, 1.0),
            Point::mm(29.0, 1.0),
            Point::mm(29.0, 19.0),
            Point::mm(1.0, 19.0),
        ],
        clearance: None,
    });
    let r = connectivity(&s).unwrap();
    let p = current_project(&s).unwrap().project;
    assert_eq!(r.revision, p.revision);
    assert_eq!(r.zone_fills, eak_engineering::fill_view::fill_views(&p));
    // E1 (ADR-0052): the 2D/3D payload carries the very fills connectivity and DRC read.
    let g = board_geometry(&s).unwrap();
    assert_eq!(g.geometry.revision, p.revision);
    assert_eq!(g.geometry.fill_views, r.zone_fills);
    let wire = serde_json::to_value(&g).unwrap();
    for key in [
        "outline",
        "copper",
        "fill_views",
        "holes",
        "silk",
        "bodies",
        "thickness_mm",
    ] {
        assert!(wire.get(key).is_some(), "board_geometry payload has {key}");
    }
    assert!(wire.get("fills").is_none(), "raw raster cells stay in Rust");
    assert_eq!(r.zone_fills.len(), 1);
    let f = &r.zone_fills[0];
    assert_eq!((f.islands, f.removed_islands), (1, 0));
    assert!(!f.rects.is_empty());

    let mut st = p.pcb.board.stackup.clone();
    st.layers[0].copper_oz = 2.0;
    st.layers[0].er = 3.8;
    st.dielectric = "FR-4 TG170".into();
    run(C::SetStackup {
        stackup: st.clone(),
    });
    // ADR-0082: the Layer Stack dialog's impedances. This 2-layer board has no plane layer, so
    // each layer says what is missing instead of giving a number.
    let query = eak_engineering::impedance::ImpedanceQuery {
        width: 250_000,
        gap: None,
        target_z0_ohm: Some(50.0),
        target_zdiff_ohm: None,
    };
    let z = stackup_impedance(&s, &query).unwrap();
    assert_eq!(z.layers.len(), 2);
    let wire = serde_json::to_value(&z).unwrap();
    assert_eq!(wire["layers"][0]["z0"]["state"], "unknown");
    assert_eq!(wire["layers"][0]["width_for_target"]["state"], "unknown");
    close_project(&s).unwrap();
    open_project(&s, &path(&d), false).unwrap();
    assert_eq!(current_project(&s).unwrap().project.pcb.board.stackup, st);
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn findings_export_writes_the_engine_report_for_the_current_revision() {
    use eak_manufacturing::findings_export::FindingsFormat;
    let d = tmpdir("findings-export");
    let s = session();
    create_project(&s, &path(&d), "Findings export").unwrap();
    let r = execute_command(
        &s,
        0,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: "R_0603".into(),
            position: Point::mm(50.0, 50.0),
            rotation: Rotation::R0,
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        },
    )
    .unwrap();
    assert!(r.accepted, "{:?}", r.error);
    let rev = current_project(&s).unwrap().project.revision;

    let findings = d.join("output").join(format!("rev-{rev}")).join("findings");
    let ready = exports::findings(&s, Check::Erc, FindingsFormat::Csv).unwrap();
    assert!(!findings.exists());
    let csv_path = d.join("mine.csv");
    let csv = save(&s, ready, csv_path.clone());
    assert_eq!(csv.result.report.revision, rev);
    assert!(findings.join("erc-findings.csv").is_file());
    let text = std::fs::read_to_string(&csv_path).unwrap();
    assert_eq!(text.lines().count(), csv.result.report.findings.len() + 1);
    assert!(
        text.contains("\"ERC-001\""),
        "unconnected pins are exported"
    );
    // The export is a check run: its evidence is recorded too.
    assert!(PathBuf::from(csv.result.evidence_path.unwrap()).exists());

    let ready = exports::findings(&s, Check::Drc, FindingsFormat::Json).unwrap();
    let json = save(&s, ready, d.join("mine.json"));
    let back: eak_validation::Report =
        serde_json::from_str(&std::fs::read_to_string(&json.path).unwrap()).unwrap();
    assert_eq!(back.check, "DRC");
    assert_eq!(back.revision, rev);
    assert!(!back.not_implemented.is_empty());
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// E7: the release check only reads. A check without a report saved for exactly this revision
/// is NOT_RUN and blocks the release; fabricator capability is shown but not counted (the DFM
/// report covers it); running the checks saves the four reports; a new revision makes them
/// NOT_RUN again; the status stays DRAFT while any required gate is not PASS.
#[test]
fn release_check_reads_saved_reports_and_never_releases_with_a_not_run_gate() {
    use eak_manufacturing::PackageStatus;
    let s = session();
    assert!(release_check(&s).is_err(), "no project open");
    assert!(run_release_checks(&s).is_err(), "no project open");
    let d = tmpdir("release");
    create_project(&s, &path(&d), "Release").unwrap();
    let state = |c: &ReleaseCheck, id: &str| -> String {
        let g = c.gates.iter().find(|g| g.id == id);
        g.unwrap_or_else(|| panic!("gate {id}")).state.clone()
    };
    let saved = |check: &str, rev: u64| {
        d.join("evidence")
            .join(format!("{check}-r{rev:06}.json"))
            .exists()
    };
    const CHECKS: [&str; 4] = ["erc", "drc", "mech", "dfm"];

    let before = release_check(&s).unwrap();
    assert_eq!(before.revision, 0);
    for id in CHECKS {
        assert_eq!(state(&before, id), "NOT_RUN", "{id}");
        assert!(!saved(id, 0), "reading must not save {id} evidence");
    }
    let blocking = &before.blocking;
    assert!(blocking.iter().any(|b| b == "ERC report not supplied"));
    assert_eq!(before.status, PackageStatus::Draft);
    assert_eq!(state(&before, "board_outline"), "FAIL");
    let fab = before
        .gates
        .iter()
        .find(|g| g.id == "fabricator_capability")
        .unwrap();
    assert_eq!(fab.state, "DISABLED");
    assert!(!fab.required);
    // Every engineering gate of gates.rs is listed after the four reports.
    let p = current_project(&s).unwrap().project;
    let gates = eak_validation::gates::evaluate(&p, None);
    assert_eq!(before.gates.len(), CHECKS.len() + gates.gates.len());

    let after = run_release_checks(&s).unwrap();
    for id in CHECKS {
        assert_ne!(state(&after, id), "NOT_RUN", "{id}");
        assert!(saved(id, 0), "{id} evidence saved");
    }
    assert_eq!(
        after.status,
        PackageStatus::Draft,
        "no outline: still DRAFT"
    );
    let reread = release_check(&s).unwrap();
    for id in CHECKS {
        assert_eq!(state(&reread, id), state(&after, id), "{id}");
    }
    let text = serde_json::to_string(&after).unwrap().to_lowercase();
    assert!(!text.contains("manufacturing-ready"));

    let r = execute_command(&s, 0, outline()).unwrap();
    assert!(r.accepted, "{:?}", r.error);
    let next = release_check(&s).unwrap();
    assert_eq!(next.revision, 1);
    for id in CHECKS {
        assert_eq!(state(&next, id), "NOT_RUN", "{id}: revision 0 evidence");
    }
    assert_eq!(next.status, PackageStatus::Draft);
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// F1 / S1 regression (ADR-0048): a saved DRC report with 0 errors but DRC-002 UNKNOWN (nets
/// whose voltage is neither declared nor bounded by a declared supply) is shown UNKNOWN, never PASS; its UNKNOWN rule is a blocking
/// reason naming DRC-002, the clearances gate is UNKNOWN, and the status stays DRAFT.
#[test]
fn release_check_shows_a_report_with_an_unknown_rule_as_unknown_and_blocks() {
    use eak_manufacturing::PackageStatus;
    use eak_validation::CheckState;
    let d = tmpdir("release-unknown");
    {
        let mut e = Engine::create(&d, "Release Unknown").unwrap();
        fixtures::build_schematic(&mut e).unwrap();
        fixtures::build_pcb(&mut e).unwrap();
    }
    let s = session();
    open_project(&s, &path(&d), false).unwrap();
    // Without the voltage of the logic supply, nothing bounds the signal nets (ADR-0110).
    let supply = C::SetNetVoltage {
        net: "+3V3".into(),
        volts: None,
    };
    let revision = current_project(&s).unwrap().project.revision;
    assert!(execute_command(&s, revision, supply).unwrap().accepted);
    let p = current_project(&s).unwrap().project;
    let drc_r = eak_validation::drc::run(&p);
    assert_eq!(drc_r.errors, 0, "{:?}", drc_r.findings);
    assert_eq!(drc_r.state_of("DRC-002"), CheckState::Unknown);

    let c = run_release_checks(&s).unwrap();
    let row = |id: &str| c.gates.iter().find(|g| g.id == id).unwrap().clone();
    let drc_row = row("drc");
    assert_eq!(drc_row.state, "UNKNOWN", "{drc_row:?}");
    assert!(
        drc_row.reasons.iter().any(|r| r.contains("DRC-002")),
        "{drc_row:?}"
    );
    assert!(
        c.blocking
            .iter()
            .any(|b| b.starts_with("DRC: DRC-002 is UNKNOWN")),
        "{:?}",
        c.blocking
    );
    assert_eq!(row("clearances").state, "UNKNOWN");
    assert_eq!(c.status, PackageStatus::Draft);
    // Reading again gives the same verdict from the saved report.
    let states =
        |c: &ReleaseCheck| -> Vec<String> { c.gates.iter().map(|g| g.state.clone()).collect() };
    assert_eq!(states(&release_check(&s).unwrap()), states(&c));
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn conversational_orchestration_persists_proposes_applies_and_isolates_projects() {
    use eak_desktop::ai::{ai_accept, AiState};
    use eak_desktop::conversations::{send_message_with_provider, ChatEventKind, ChatState};
    use eak_intelligence::mock::{ScriptedProvider, Step};
    use eak_intelligence::{AgentMode, ChatResponse, ToolCall};
    use serde_json::json;

    let d = tmpdir("conv-orch");
    let conv_dir = tmpdir("conv-store");
    let s = session();
    create_project(&s, &path(&d), "Conv Test").unwrap();
    let ai = AiState::default();
    let chat = ChatState::system(Some(conv_dir.clone())).unwrap();

    let conv = chat
        .store
        .create(
            None,
            Some(current_project(&s).unwrap().project.id),
            Some("Conv Test".into()),
            Some(path(&d)),
            Some("mock".into()),
            Some("mock-model".into()),
        )
        .unwrap();

    let provider = ScriptedProvider::new(vec![
        Step::Respond(ChatResponse::tool_calls(
            "Inspecting design summary first.",
            vec![ToolCall {
                id: "tc_1".into(),
                name: "get_design_summary".into(),
                arguments: json!({}),
            }],
        )),
        Step::Respond(ChatResponse::tool_calls(
            "Proposing project rename.",
            vec![ToolCall {
                id: "tc_2".into(),
                name: "SetProjectName".into(),
                arguments: json!({"name": "Conv Test Renamed"}),
            }],
        )),
        Step::Respond(ChatResponse::text("Proposal ready for review.")),
    ]);

    let mut events = vec![];
    let res = send_message_with_provider(
        &s,
        &ai,
        &chat,
        &conv.summary.id,
        "Inspect the project and rename it to Conv Test Renamed",
        Box::new(provider),
        Some("mock".into()),
        Some("mock-model".into()),
        AgentMode::Manual,
        |ev| events.push(ev),
    )
    .unwrap();

    assert!(events
        .iter()
        .any(|e| matches!(e.event, ChatEventKind::ToolExecuted { ref name, is_error: false, .. } if name == "get_design_summary")));
    assert!(events
        .iter()
        .any(|e| matches!(e.event, ChatEventKind::ProposalCreated { .. })));
    let prop = res.proposal.expect("proposal created");
    assert_eq!(prop.steps.len(), 1);
    assert_eq!(current_project(&s).unwrap().project.revision, 0);

    let applied = ai_accept(&s, &ai, prop.steps[0].id).unwrap();
    assert!(applied.accepted);
    assert_eq!(applied.revision_after, 1);
    assert_eq!(
        current_project(&s).unwrap().project.name,
        "Conv Test Renamed"
    );

    // Reopen store from disk -> conversation and messages survive restart
    let restored = ChatState::system(Some(conv_dir.clone())).unwrap();
    let loaded = restored.store.get(&conv.summary.id).unwrap();
    assert_eq!(loaded.messages.len(), 2);
    assert_eq!(loaded.runs.len(), 1);

    // Cross-project isolation
    let other_list = restored.store.list(Some("other_prj"), None).unwrap();
    assert!(other_list.is_empty());

    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&conv_dir);
}

#[test]
fn autonomous_mode_applies_non_destructive_commands_to_live_engine() {
    use eak_desktop::ai::AiState;
    use eak_desktop::conversations::{send_message_with_provider, ChatState};
    use eak_intelligence::mock::{ScriptedProvider, Step};
    use eak_intelligence::{AgentMode, ChatResponse, ToolCall};
    use serde_json::json;

    let d = tmpdir("conv-auto");
    let s = session();
    create_project(&s, &path(&d), "Auto Test").unwrap();
    let ai = AiState::default();
    let chat = ChatState::in_memory();

    let conv = chat
        .store
        .create(
            None,
            Some(current_project(&s).unwrap().project.id),
            Some("Auto Test".into()),
            Some(path(&d)),
            Some("mock".into()),
            Some("mock-model".into()),
        )
        .unwrap();

    let provider = ScriptedProvider::new(vec![
        Step::Respond(ChatResponse::tool_calls(
            "Adding sheet and renaming project.",
            vec![
                ToolCall {
                    id: "tc_1".into(),
                    name: "AddSheet".into(),
                    arguments: json!({"name": "Power"}),
                },
                ToolCall {
                    id: "tc_2".into(),
                    name: "SetProjectName".into(),
                    arguments: json!({"name": "Auto Board"}),
                },
            ],
        )),
        Step::Respond(ChatResponse::text("Done.")),
    ]);

    let res = send_message_with_provider(
        &s,
        &ai,
        &chat,
        &conv.summary.id,
        "Add a Power sheet and rename project to Auto Board",
        Box::new(provider),
        Some("mock".into()),
        Some("mock-model".into()),
        AgentMode::Autonomous,
        |_| {},
    )
    .unwrap();

    assert!(res.proposal.is_none());
    let p = current_project(&s).unwrap().project;
    assert_eq!(p.revision, 2);
    assert_eq!(p.name, "Auto Board");
    assert_eq!(p.schematic.sheets.len(), 2);

    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn chat_autonomous_emits_live_revision_events_and_preserves_partial_progress_on_failure() {
    use eak_desktop::ai::AiState;
    use eak_desktop::conversations::{send_message_with_provider, ChatEventKind, ChatState};
    use eak_intelligence::mock::{ScriptedProvider, Step};
    use eak_intelligence::provider::ProviderError;
    use eak_intelligence::{AgentMode, ChatMessage, ChatResponse, ToolCall};
    use serde_json::json;

    let d = tmpdir("chat-partial-progress");
    let s = session();
    create_project(&s, &path(&d), "STM32").unwrap();
    let ai = AiState::default();
    let chat = ChatState::in_memory();

    let conv = chat
        .store
        .create(
            None,
            Some(current_project(&s).unwrap().project.id),
            Some("Partial".into()),
            Some(path(&d)),
            Some("mock".into()),
            Some("mock-model".into()),
        )
        .unwrap();

    let provider = ScriptedProvider::new(vec![
        Step::Respond(ChatResponse::tool_calls(
            "",
            vec![ToolCall {
                id: "tc_1".into(),
                name: "AddSheet".into(),
                arguments: json!({"name": "Power"}),
            }],
        )),
        Step::Fail(ProviderError::Server {
            status: 503,
            message: "high demand".into(),
        }),
    ]);

    let mut live_revs = Vec::new();
    let res = send_message_with_provider(
        &s,
        &ai,
        &chat,
        &conv.summary.id,
        "Design STM32 Nucleo power sheet",
        Box::new(provider),
        Some("mock".into()),
        Some("mock-model".into()),
        AgentMode::Autonomous,
        |ev| {
            if let ChatEventKind::RevisionApplied {
                revision_before,
                revision_after,
            } = ev.event
            {
                live_revs.push((revision_before, revision_after));
            }
        },
    )
    .unwrap();

    // Live RevisionApplied event emitted mid-run before the second provider call failed.
    assert_eq!(live_revs, vec![(0, 1)]);
    assert_eq!(
        res.run.status,
        eak_harness::conversation::TaskRunStatus::Failed
    );
    // Partial progress is preserved in transcript so switching providers retains context.
    assert!(
        res.conversation.transcript.len() >= 2,
        "expected user prompt + interrupted tool summary in transcript"
    );
    match &res.conversation.transcript[1] {
        ChatMessage::Assistant { text, .. } => {
            assert!(text.contains("AddSheet"), "missing tool name in {text}");
            assert!(
                text.contains("r0 -> r1"),
                "missing revision delta in {text}"
            );
        }
        other => panic!("expected assistant summary, got {other:?}"),
    }
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// A coding agent started in the project folder reads AGENTS.md: it is there from the start, comes
/// back when it is missing, and the user's own text is never changed.
#[test]
fn a_project_folder_tells_agents_about_eak() {
    let d = tmpdir("agent-notes");
    let s = session();
    create_project(&s, &path(&d), "Notes").unwrap();
    let notes = d.join("AGENTS.md");
    assert!(std::fs::read_to_string(&notes)
        .unwrap()
        .contains("`eak guide`"));
    assert!(d.join("CLAUDE.md").is_file());
    close_project(&s).unwrap();

    std::fs::remove_file(&notes).unwrap();
    std::fs::write(d.join("CLAUDE.md"), "my own rules\n").unwrap();
    open_project(&s, &path(&d), false).unwrap();
    assert!(notes.is_file());
    let own = std::fs::read_to_string(d.join("CLAUDE.md")).unwrap();
    assert_eq!(own, "my own rules\n");
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}
