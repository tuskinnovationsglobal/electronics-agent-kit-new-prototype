//! `export_kicad`: the board and the schematic as KiCad files, with everything the files leave
//! out. Never changes the design; writes only `<project>/output/kicad-rev-N/`.

use crate::tools::{fail, props, Category, ErrorCode, Fail};
use eak_core::Project;
use eak_library::kicad_project::export_kicad_pcb;
use eak_library::kicad_rules::{export_kicad_dru, export_kicad_pro};
use eak_library::kicad_schematic::export_kicad_sch;
use eak_runtime::store;
use serde_json::{json, Value};
use std::path::Path;

pub const EXPORT: &str = "export_kicad";

pub fn tool_spec() -> (&'static str, Category, &'static str, Value) {
    (
        EXPORT,
        Category::Read,
        "Write the current revision as a KiCad board (.kicad_pcb), schematic (.kicad_sch) and design rules (.kicad_pro, .kicad_dru; keep them beside the board) under <project>/output/kicad-rev-N. A design with several sheets gets one file per sheet and a root file that refers to them; open the root. Returns the paths and, per file, `losses`: what the file does not hold. An interchange copy that EAK has not checked in KiCad: refill the zones and run KiCad's own DRC there. Not fabrication output; use export_manufacturing for that. Does not change the design.",
        props(json!({}), &[]),
    )
}

/// `dir` is the project folder; `proposal` names the proposal whose copy of the project `p` is,
/// so its files never replace the project's own.
pub(crate) fn export(
    p: &Project,
    dir: Option<&Path>,
    proposal: Option<&str>,
) -> Result<Value, Fail> {
    let dir = dir.ok_or_else(|| {
        let msg = "a KiCad export needs a saved project folder";
        fail(ErrorCode::Precondition, msg)
    })?;
    let mut folder = format!("kicad-rev-{}", p.revision);
    if let Some(id) = proposal {
        folder.push_str(&format!("-{id}"));
    }
    let out = dir.join("output").join(folder);
    let storage = |e: std::io::Error| fail(ErrorCode::Storage, e.to_string());
    std::fs::create_dir_all(&out).map_err(storage)?;
    let stem = eak_manufacturing::file_stem(p);
    let board = export_kicad_pcb(p);
    let mut written = vec![(
        json!({"kind": "board", "losses": board.losses}),
        format!("{stem}.kicad_pcb"),
        board.text,
    )];
    for (i, f) in export_kicad_sch(p, &stem).into_iter().enumerate() {
        // The first file is the one to open: the root, or the only sheet.
        let kind = if i == 0 { "schematic" } else { "sheet" };
        let about = json!({"kind": kind, "sheet_id": f.sheet_id, "losses": f.losses});
        written.push((about, f.file_name, f.text));
    }
    // KiCad judges the board by the rules it finds in these two, under the board's own name.
    let (project, rules) = (export_kicad_pro(p, &stem), export_kicad_dru(p));
    for (kind, ext, file) in [
        ("project", "kicad_pro", project),
        ("rules", "kicad_dru", rules),
    ] {
        let about = json!({"kind": kind, "losses": file.losses});
        written.push((about, format!("{stem}.{ext}"), file.text));
    }
    let mut files = vec![];
    for (mut about, name, text) in written {
        let path = out.join(name);
        store::atomic_write(&path, text.as_bytes()).map_err(storage)?;
        about["path"] = json!(path);
        about["bytes"] = json!(text.len());
        files.push(about);
    }
    Ok(json!({
        "revision": p.revision,
        "out_dir": out,
        "files": files,
        "checked_in_kicad": false,
        "next": "open the files in KiCad, refill the zones and run its checks",
    }))
}
