//! Two high-current boards as an agent with default arguments builds them: schematic, outline,
//! `AutoPlace`, ground pours, `AutoRoute`, `StitchZones`, DRC. They are not scored. The pictures
//! and the list of findings are there to be looked at, because "does this look like a power
//! board" has no number.

use crate::script::{build, execute, Script};
use eak_core::{geom::to_mm, CopperLayer, Project};
use eak_engineering::board::BoardGeometry;
use eak_engineering::placement_intel;
use eak_manufacturing::board_render::{render, Options, View};
use eak_manufacturing::picture;
use eak_runtime::{Command, Engine};
use eak_validation::drc;
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::path::Path;

/// 12 V to 5 V, 3 A: a converter IC with integrated switches.
pub fn buck() -> Vec<Value> {
    let mut s = Script::new("Power: 12 V to 5 V converter", 60.0, 45.0, 2);
    s.parts(
        "J1 TERM_1x02_P5.08 12V_IN 1 1 0
         D1 SMAJ24A_SMA SMAJ24A 2 1 0
         C1 CP_Elec_8x10.2 100u 3 1 0
         C2 C_1210 10u 4 1 0
         C3 C_0603 100n 5 1 0
         U1 LMR33630_HSOIC-8 LMR33630 6 1 0
         C4 C_0603 100n 7 1 0
         C5 C_0603 1u 8 1 0
         L1 L_SRP1038A 10u 9 1 0
         C6 C_1210 22u 10 1 0
         C7 C_1210 22u 11 1 0
         C8 CP_Elec_8x10.2 100u 12 1 0
         R1 R_0603 100k 13 1 0
         R2 R_0603 24.9k 14 1 0
         R3 R_0603 100k 15 1 0
         R4 R_0603 1k 16 1 0
         D2 LED_0603 GREEN 17 1 0
         J2 TERM_1x02_P5.08 5V_OUT 18 1 0
         H1 MountingHole_M3 M3 19 1 0
         H2 MountingHole_M3 M3 20 1 0
         H3 MountingHole_M3 M3 21 1 0
         H4 MountingHole_M3 M3 22 1 0",
    );
    s.nets(
        "VIN J1.1 D1.1 C1.1 C2.1 C3.1 U1.2 R3.1
         EN R3.2 U1.3
         SW U1.8 L1.1 C4.2
         BOOT U1.7 C4.1
         VCC U1.6 C5.1
         +5V L1.2 C6.1 C7.1 C8.1 R1.1 J2.1 R4.1
         FB R1.2 R2.1 U1.5
         LED R4.2 D2.2
         GND J1.2 D1.2 C1.2 C2.2 C3.2 U1.1 U1.9 C5.2 C6.2 C7.2 C8.2 R2.2 D2.1 J2.2
         GND H1.1 H2.1 H3.1 H4.1",
    );
    s.finish()
}

/// 24 V, 20 A half bridge with a low-side shunt, its amplifier and a controller.
pub fn half_bridge() -> Vec<Value> {
    let mut s = Script::new("Power: 24 V half bridge", 80.0, 60.0, 2);
    s.parts(
        "J1 TERM_1x02_P5.08 24V_20A 1 1 0
         J2 TERM_1x02_P5.08 LOAD 2 1 0
         D1 SMAJ24A_SMA SMAJ24A 3 1 0
         C1 CP_Elec_10x10.2 220u 4 1 0
         C2 CP_Elec_10x10.2 220u 5 1 0
         C3 C_1210 10u 6 1 0
         C4 C_1210 10u 7 1 0
         Q1 AO4406A_SO-8 AO4406A 8 1 0
         Q2 AO4406A_SO-8 AO4406A 9 1 0
         R1 R_0603 10 10 1 0
         R2 R_0603 10 11 1 0
         R3 R_0603 10k 12 1 0
         R4 R_0603 10k 13 1 0
         R5 R_1210 1m 14 1 0
         U1 ATTINY85_SOIC-8 ATtiny85 15 1 0
         C5 C_0603 100n 16 1 0
         U2 LMV321_SOT-23-5 LMV321 17 1 0
         C6 C_0603 100n 18 1 0
         R6 R_0603 1k 19 1 0
         R7 R_0603 49.9k 20 1 0
         R8 R_0603 1k 21 1 0
         U3 AMS1117-5.0_SOT-223 AMS1117-5.0 22 1 0
         C7 C_0805 10u 23 1 0
         C8 C_0805 10u 24 1 0
         J3 CONN_1x04_P2.54 CTRL 25 1 0
         H1 MountingHole_M3 M3 26 1 0
         H2 MountingHole_M3 M3 27 1 0
         H3 MountingHole_M3 M3 28 1 0
         H4 MountingHole_M3 M3 29 1 0",
    );
    s.nets(
        "VBAT J1.1 D1.1 C1.1 C2.1 C3.1 C4.1 Q1.5 U3.3 C7.1
         SW Q1.1 Q2.5 J2.1
         GH R1.2 Q1.4 R3.1
         GL R2.2 Q2.4 R4.1
         PWMH U1.5 R1.1
         PWML U1.6 R2.1
         SHUNT Q2.1 R5.1 R6.1
         ISP R6.2 U2.1
         ISN U2.3 R7.1 R8.1
         ISENSE R7.2 U2.4 U1.7
         +5V U3.2 C8.1 U1.8 C5.1 C6.1 U2.5 J3.1
         IO0 U1.2 J3.2
         IO1 U1.3 J3.3
         GND J1.2 J2.2 D1.2 C1.2 C2.2 C3.2 C4.2 R4.2 R5.2 R3.2 U1.4 C5.2 C6.2 R8.2
         GND U3.1 C7.2 C8.2 J3.4 U2.2 H1.1 H2.1 H3.1 H4.1",
    );
    s.finish()
}

pub fn all() -> [(&'static str, Vec<Value>); 2] {
    [("buck", buck()), ("half_bridge", half_bridge())]
}

fn run(e: &mut Engine, log: &mut String, command: Value) -> Result<(), String> {
    let name = command["type"].as_str().unwrap_or("?").to_string();
    let command: Command = serde_json::from_value(command).map_err(|x| format!("{name}: {x}"))?;
    let r = execute(e, command);
    let state = if r.accepted { "accepted" } else { "refused" };
    let _ = writeln!(log, "== {name}: {state}");
    for w in &r.warnings {
        let _ = writeln!(log, "   {w}");
    }
    if let Some(error) = &r.error {
        let _ = writeln!(log, "   {error:?}");
    }
    Ok(())
}

fn picture(dir: &Path, name: &str, p: &Project, view: View) -> Result<(), String> {
    let geo = BoardGeometry::build(p);
    let options = Options {
        ratsnest: true,
        ..Options::default()
    };
    let drawn = render(p, &geo, &geo.connectivity(), view, &options)?;
    let png = picture::png(&drawn.picture, 1600)?;
    let path = dir.join(format!("{name}.png"));
    std::fs::write(&path, png.bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Build, place and route both boards into `dir`: pictures, a log and the project file.
pub fn write(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, script) in all() {
        let mut e = build(name, &script)?;
        let mut log = String::new();
        run(&mut e, &mut log, json!({"type": "AutoPlace"}))?;
        picture(dir, &format!("{name}-placed"), e.project(), View::Top)?;
        let a = placement_intel::analyze(e.project());
        for s in &a.snaps {
            let _ = writeln!(
                log,
                "   {} -> {} {:.2} mm",
                s.refdes, s.anchor, s.distance_mm
            );
        }
        for layer in [CopperLayer::Top, CopperLayer::Bottom] {
            let outline = &e.project().pcb.board.outline;
            let pour = json!({
                "type": "AddZone", "layer": layer, "net": "GND", "outline": outline
            });
            run(&mut e, &mut log, pour)?;
        }
        run(&mut e, &mut log, json!({"type": "AutoRoute"}))?;
        run(&mut e, &mut log, json!({"type": "StitchZones"}))?;
        let p = e.project();
        for (tag, view) in [("top", View::Top), ("bottom", View::Bottom)] {
            picture(dir, &format!("{name}-{tag}"), p, view)?;
        }
        let _ = writeln!(log, "== DRC");
        for f in &drc::run(p).findings {
            let _ = writeln!(log, "   {:?} {} {}", f.severity, f.rule_id, f.message);
        }
        let mut widths: Vec<(&str, i64)> = vec![];
        for t in p.pcb.tracks.values() {
            widths.push((t.net.as_str(), t.width));
        }
        widths.sort_unstable();
        widths.dedup();
        let _ = writeln!(log, "== track widths, zones");
        for (net, w) in widths {
            let _ = writeln!(log, "   {net} {:.2} mm", to_mm(w));
        }
        for z in p.pcb.zones.values() {
            let _ = writeln!(log, "   zone {} {}", z.net, z.layer.name());
        }
        let path = dir.join(format!("{name}.txt"));
        std::fs::write(&path, &log).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = serde_json::to_string(p).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}
