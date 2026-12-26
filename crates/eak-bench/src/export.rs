//! Neutral exports of a routed board, so a checker that shares no code with EAK can judge it.

use eak_core::Project;
use eak_engineering::specctra;
use eak_library::kicad_project::export_kicad_pcb;
use eak_library::kicad_rules::{export_kicad_dru, export_kicad_pro};
use eak_manufacturing::{drill, gerber, netlist_export};
use serde_json::Value;
use std::path::Path;

/// Write every neutral format EAK has for `p` into `dir`, plus the command script and the EAK
/// project it came from. `losses.txt` lists what the exporters themselves report as lost.
pub fn write(dir: &Path, p: &Project, script: &[Value]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let save = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    let json = |r: serde_json::Result<String>| r.map_err(|e| e.to_string());

    save("script.json", &json(serde_json::to_string_pretty(script))?)?;
    save("project.json", &json(serde_json::to_string(p))?)?;

    let kicad = export_kicad_pcb(p);
    save("board.kicad_pcb", &kicad.text)?;
    let mut losses = kicad.losses;
    let (project, rules) = (export_kicad_pro(p, "board"), export_kicad_dru(p));
    save("board.kicad_pro", &project.text)?;
    save("board.kicad_dru", &rules.text)?;
    losses.extend(project.losses.into_iter().chain(rules.losses));
    match specctra::export_dsn(p) {
        Ok(text) => save("board.dsn", &text)?,
        Err(e) => losses.push(format!("Specctra export refused: {e}")),
    }
    save("board.ipc", &netlist_export::ipc_d_356(p, "BENCHMARK"))?;

    for layer in p.pcb.board.stackup.layer_ids() {
        let name = format!("copper-{}.gbr", layer.name());
        save(&name, &gerber::copper_layer(p, layer))?;
    }
    save("outline.gbr", &gerber::outline(p))?;
    save("drill-through.drl", &drill::excellon(p))?;
    if !drill::npth_holes(p).is_empty() {
        save("drill-npth.drl", &drill::excellon_npth(p))?;
    }
    for (i, span) in drill::span_holes(p).into_keys().enumerate() {
        let name = format!("drill-span-{}.drl", i + 1);
        save(&name, &drill::excellon_span(p, span))?;
    }
    save("losses.txt", &losses.join("\n"))
}
