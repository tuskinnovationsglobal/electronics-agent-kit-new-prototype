//! The footprints the 3D viewer's coverage test runs over: every built-in part and one example of
//! every package family `package::generate` draws. The viewer is TypeScript and cannot call this
//! crate in its tests, so the list is committed as JSON and this test keeps it current.

use eak_core::geom::to_mm;
use eak_core::library::{FootprintDef, PadKind, PadShape};
use eak_core::package::{generate, PackageSpec, FAMILIES};
use serde_json::{json, Value};

const FILE: &str = "../../apps/desktop/src/viewer3d/fixtures/footprints.json";

fn mm(v: i64) -> Value {
    let v = (to_mm(v) * 1e4).round() / 1e4;
    if v.fract() == 0.0 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

/// `[number, x, y, size x, size y, round, drill or 0, plated]` per pad.
fn row(id: &str, name: &str, category: &str, prefix: &str, f: &FootprintDef) -> Value {
    let pads: Vec<Value> = f
        .pads
        .iter()
        .map(|p| {
            let drill = match p.kind {
                PadKind::Tht => mm(p.drill.unwrap_or(0)),
                PadKind::Smd => json!(0),
            };
            json!([
                p.number,
                mm(p.position.x),
                mm(p.position.y),
                mm(p.size_x),
                mm(p.size_y),
                u8::from(p.shape == PadShape::Circle),
                drill,
                u8::from(p.plated)
            ])
        })
        .collect();
    json!({
        "id": id, "name": name, "category": category, "prefix": prefix, "footprint": f.name,
        "height": f.body_height.map(mm), "hw": mm(f.courtyard_half_w), "hh": mm(f.courtyard_half_h),
        "pads": pads
    })
}

/// The examples of `FAMILIES`, with the dimensions that a name alone does not carry.
fn family_specs() -> Vec<(String, PackageSpec)> {
    let named = |name: &str| PackageSpec {
        name: name.into(),
        ..Default::default()
    };
    let mut out = vec![];
    for (family, examples) in FAMILIES {
        let list = examples.split(" (").next().unwrap_or("");
        let split: Vec<&str> = if list.starts_with("0201") {
            list.split(' ').collect()
        } else {
            list.split(", ").collect()
        };
        for name in split {
            let mut spec = named(name.split(" with ").next().unwrap_or(name));
            match spec.name.as_str() {
                "LGA-16 P0.5" => {
                    spec.rows = Some(4);
                    spec.columns = Some(4);
                    spec.pad_mm = Some(0.3);
                }
                "LGA-14 border 2.5x3 P0.5" => {
                    spec.rows = Some(4);
                    spec.columns = Some(3);
                }
                // The rest of a sentence about the example before it.
                n if n.starts_with("columns") || n.starts_with("pad_mm") => continue,
                _ => {}
            }
            out.push((family.to_string(), spec));
        }
    }
    // Forms the examples do not show and boards use often.
    for name in [
        "TSSOP-14",
        "HTSSOP-16 EP3x3",
        "TSOP-54 10.16x22.2 P0.8",
        "TQFP-32 7x7 P0.8",
        "LQFP-144 20x20 P0.5",
        "QFN-48 7x7 P0.5 EP5.6x5.6",
        "WLCSP-25 2.1x2.1 P0.4",
        "DIP-28",
        "HEADER-2x07 P2.0",
        "HEADER-1x06 P1.27",
        "HEADER-2x20 P2.54",
        "TERMINAL-1x03 P3.5",
        "TERMINAL-1x02 P10.16",
        "CAP-RADIAL-5",
        "CAP-RADIAL-16",
        "IND-12.5x12.5",
    ] {
        out.push(("common".into(), named(name)));
    }
    out
}

#[test]
fn the_viewer_footprint_list_is_current() {
    let mut rows = vec![];
    for c in eak_core::builtin::components() {
        rows.push(row(
            &c.id,
            &c.name,
            &c.category,
            &c.refdes_prefix,
            &c.footprint,
        ));
    }
    for (family, spec) in family_specs() {
        let made = generate(&spec).unwrap_or_else(|e| panic!("{}: {e}", spec.name));
        rows.push(row(
            &format!("package:{}", spec.name),
            &family,
            "",
            "",
            &made.footprint,
        ));
    }
    let lines: Vec<String> = rows.iter().map(Value::to_string).collect();
    let want = format!("[\n{}\n]\n", lines.join(",\n"));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    if have.replace("\r\n", "\n") == want {
        return;
    }
    if std::env::var_os("UPDATE_VIEWER_FOOTPRINTS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, want).unwrap();
        return;
    }
    panic!(
        "{FILE} does not match the built-in library: run this test with UPDATE_VIEWER_FOOTPRINTS=1 and commit the file"
    );
}
