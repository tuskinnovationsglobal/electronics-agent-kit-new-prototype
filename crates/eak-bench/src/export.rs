//! Neutral exports of a routed board, so a checker that shares no code with EAK can judge it.

use eak_core::{Point, Project, Rotation};
use eak_engineering::specctra;
use eak_library::kicad_project::export_kicad_pcb;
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

    let kicad = export_kicad_pcb(&with_pads_in_place(p));
    save("board.kicad_pcb", &kicad.text)?;
    let mut losses = kicad.losses;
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

/// A copy of `p` for the KiCad exporter, with every part at 0 degrees and its pads already
/// turned and mirrored to where they are on the board. The exporter writes EAK's angle with the
/// opposite sense to KiCad's, leaves pad shapes unturned and does not mirror bottom parts, so
/// KiCad would otherwise check pads that are not where EAK has them.
fn with_pads_in_place(p: &Project) -> Project {
    let mut out = p.clone();
    for fp in out.pcb.footprints.values_mut() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let mut def = def.clone();
        for pad in &mut def.footprint.pads {
            let at = p.pad_position(fp, pad);
            pad.position = Point::new(at.x - fp.position.x, at.y - fp.position.y);
            (pad.size_x, pad.size_y) = fp.rotation.apply_size(pad.size_x, pad.size_y);
        }
        fp.component_id = format!("{}_{}", fp.component_id, fp.refdes);
        fp.rotation = Rotation::R0;
        out.library.insert(fp.component_id.clone(), def);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{boards, script};

    #[test]
    fn pads_stay_where_they_are_on_the_board() {
        let board = boards::get("bga256_6l").unwrap();
        let engine = script::build(board.name, &board.script()).unwrap();
        let p = engine.project();
        let q = with_pads_in_place(p);
        for (id, fp) in &p.pcb.footprints {
            let flat = &q.pcb.footprints[id];
            let pads = &p.library[&fp.component_id].footprint.pads;
            let flat_pads = &q.library[&flat.component_id].footprint.pads;
            for (pad, flat_pad) in pads.iter().zip(flat_pads) {
                let at = flat.position.plus(flat_pad.position);
                assert_eq!(at, p.pad_position(fp, pad), "{} {}", fp.refdes, pad.number);
            }
        }
    }
}
