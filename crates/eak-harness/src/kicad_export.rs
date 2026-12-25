//! `export_kicad`: the board and the schematic as KiCad files, with everything the files leave
//! out. Never changes the design; writes only `<project>/output/kicad-rev-N/`.

use crate::tools::{fail, props, Category, ErrorCode, Fail};
use eak_core::Project;
use eak_library::kicad_project::{export_kicad_pcb, export_kicad_sch};
use eak_runtime::store;
use serde_json::{json, Value};
use std::path::Path;

pub const EXPORT: &str = "export_kicad";

pub fn tool_spec() -> (&'static str, Category, &'static str, Value) {
    (
        EXPORT,
        Category::Read,
        "Write the current revision as a KiCad board (.kicad_pcb) and schematic (.kicad_sch) under <project>/output/kicad-rev-N. Returns the paths and, per file, `losses`: what the file does not hold. An interchange copy that EAK has not checked in KiCad: refill the zones and run KiCad's own DRC there. Not fabrication output; use export_manufacturing for that. Does not change the design.",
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
    let mut files = vec![];
    for (kind, extension, export) in [
        ("board", "kicad_pcb", export_kicad_pcb(p)),
        ("schematic", "kicad_sch", export_kicad_sch(p)),
    ] {
        let path = out.join(format!("{stem}.{extension}"));
        store::atomic_write(&path, export.text.as_bytes()).map_err(storage)?;
        files.push(json!({
            "kind": kind,
            "path": path,
            "bytes": export.text.len(),
            "losses": export.losses,
        }));
    }
    Ok(json!({
        "revision": p.revision,
        "out_dir": out,
        "files": files,
        "checked_in_kicad": false,
        "next": "open the files in KiCad, refill the zones and run its checks",
    }))
}
