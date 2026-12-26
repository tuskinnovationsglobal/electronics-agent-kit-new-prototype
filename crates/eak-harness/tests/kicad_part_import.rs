//! `import_kicad_part` with small files written for this test (ADR-0078).

use eak_core::{builtin, Project};
use eak_harness::{handle, CallContext};
use eak_runtime::Engine;
use serde_json::{json, Value};
use std::path::PathBuf;

const SYMBOL: &str = r#"(kicad_symbol_lib (version 20231120) (generator "eak-test")
  (symbol "EAK_REG" (in_bom yes) (on_board yes)
    (property "Reference" "U" (at 0 5 0))
    (property "Value" "REG33" (at 0 -5 0))
    (symbol "EAK_REG_1_1"
      (rectangle (start -5.08 5.08) (end 5.08 -5.08) (stroke (width 0) (type default)) (fill (type none)))
      (pin power_in line (at -7.62 2.54 0) (length 2.54) (name "VIN") (number "1"))
      (pin power_in line (at -7.62 -2.54 0) (length 2.54) (name "GND") (number "2"))
      (pin power_out line (at 7.62 2.54 180) (length 2.54) (name "VOUT") (number "3"))
    )
  )
)
"#;

/// Pad 1 is at the top left as seen in KiCad, where Y points down. The tab is pad "TAB".
const FOOTPRINT: &str = r#"(footprint "EAK_SOT" (version 20240108) (generator "eak-test") (layer "F.Cu")
  (attr smd)
  (pad "1" smd rect (at -1 -0.95) (size 1.2 0.6) (layers "F.Cu" "F.Paste" "F.Mask"))
  (pad "2" smd rect (at -1 0.95) (size 1.2 0.6) (layers "F.Cu" "F.Paste" "F.Mask"))
  (pad "TAB" smd rect (at 1 0) (size 1.2 0.6) (layers "F.Cu" "F.Paste" "F.Mask"))
)
"#;

struct Files(PathBuf);

impl Files {
    fn new(test: &str) -> Files {
        let name = format!("eak-kicad-part-{test}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("part.kicad_sym"), SYMBOL).unwrap();
        std::fs::write(dir.join("part.kicad_mod"), FOOTPRINT).unwrap();
        Files(dir)
    }

    fn args(&self, engine: &Engine, extra: Value) -> Value {
        let mut args = json!({
            "expected_revision": engine.project().revision,
            "symbol_path": self.0.join("part.kicad_sym"),
            "footprint_path": self.0.join("part.kicad_mod"),
            "licence": "own work",
            "source": "test fixture",
        });
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(engine: &mut Engine, tool: &str, args: &Value) -> Value {
    handle(engine, &CallContext::from_env(), "direct", tool, args)
}

#[test]
fn an_imported_part_lands_in_the_project_library_unverified_and_not_mirrored() {
    let files = Files::new("ok");
    let mut engine = Engine::in_memory(Project::new("t"));
    let args = files.args(&engine, json!({"pin_map": {"3": ["TAB"]}}));
    let v = call(&mut engine, "import_kicad_part", &args);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["result"]["import"]["component_id"], json!("EAK_REG"));

    let part = &engine.project().library["EAK_REG"];
    assert_eq!(part.default_value, "REG33");
    // "part.kicad_sym" and the letter U say nothing about the kind of part.
    assert_eq!(part.category, "Imported");
    let category = v["result"]["import"]["category"].as_str().unwrap();
    assert!(category.contains("UNKNOWN"), "{category}");
    assert!(part.provenance.starts_with("unverified"));
    assert!(part.provenance.contains("licence: own work"));
    // Top left in KiCad stays top left in EAK, where Y points up.
    let one = part.pad("1").unwrap().position;
    assert_eq!((one.x, one.y), (-1_000_000, 950_000));
    assert_eq!(part.pin_map["3"], ["TAB"]);

    let found = call(&mut engine, "search_parts", &json!({"query": "eak_reg"}));
    assert_eq!(found["result"]["parts"][0]["in_project"], json!(true));
    let args = json!({"component_id": "EAK_REG"});
    let shown = call(&mut engine, "describe_part", &args);
    assert_eq!(shown["result"]["pins"].as_array().unwrap().len(), 3);
}

#[test]
fn a_part_that_does_not_fit_or_already_exists_changes_nothing() {
    let files = Files::new("bad");
    let mut engine = Engine::in_memory(Project::new("t"));
    let revision = engine.project().revision;
    let taken = builtin::components()[0].id.clone();
    for (extra, expected) in [
        (json!({}), "pin_map"),
        (json!({"pin_map": {"3": ["9"]}}), "pin_map"),
        (json!({"component_id": taken}), "exists"),
        (json!({"component_id": "no spaces"}), "component_id"),
        (json!({"symbol_name": "OTHER"}), "EAK_REG"),
        (json!({"licence": ""}), "licence"),
        (json!({"source": "engineer-verified"}), "cannot be marked"),
        (json!({"symbol_path": "secrets.txt"}), "kicad_sym"),
    ] {
        let args = files.args(&engine, extra);
        let v = call(&mut engine, "import_kicad_part", &args);
        assert_eq!(v["ok"], json!(false), "{args}");
        assert!(v.to_string().contains(expected), "{expected}: {v}");
    }
    assert_eq!(engine.project().revision, revision);
    assert!(engine.project().library.is_empty());
}

#[test]
fn the_category_comes_from_the_library_file_and_a_refused_symbol_says_why() {
    let files = Files::new("category");
    let mut engine = Engine::in_memory(Project::new("t"));
    let regulators = files.0.join("Regulator_Linear.kicad_sym");
    let orphan = "(symbol \"ORPHAN\" (extends \"GONE\"))\n)";
    let text = SYMBOL.trim_end().strip_suffix(')').unwrap();
    std::fs::write(&regulators, format!("{text}{orphan}")).unwrap();
    let args = files.args(
        &engine,
        json!({"symbol_path": regulators, "pin_map": {"3": ["TAB"]}, "symbol_name": "EAK_REG"}),
    );
    let v = call(&mut engine, "import_kicad_part", &args);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(engine.project().library["EAK_REG"].category, "Power");

    let args = files.args(
        &engine,
        json!({"symbol_path": regulators, "symbol_name": "ORPHAN"}),
    );
    let v = call(&mut engine, "import_kicad_part", &args);
    assert!(v.to_string().contains("extends GONE"), "{v}");
}
