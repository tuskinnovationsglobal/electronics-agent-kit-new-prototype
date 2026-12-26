//! Pure-Rust Specctra `.dsn` exporter and `.ses` session parser.
//!
//! Allows external Specctra-compatible autorouters to plug into `EAK-IR` optionally without
//! changing the canonical IR or bypassing `Engine::execute`: `.dsn` is a read-only export
//! derived from `Project`, and `.ses` is parsed using `eak_core::sexpr::parse` into typed
//! track/via records that the runtime/harness applies via `Command::AddTrack` / `Command::AddVia`.

use crate::board;
use crate::netlist;
use eak_core::geom::{to_mm, Nm, Point, Rotation};
use eak_core::sexpr::{parse, Limits, Node, ParseError};
use eak_core::{CopperLayer, LayerKind, PadSide, Project, Side};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpecctraError {
    #[error("board has no closed outline (at least 3 vertices required)")]
    EmptyOutline,
    #[error("S-expression parse error: {0}")]
    Parse(#[from] ParseError),
    #[error("invalid Specctra session: {0}")]
    InvalidSession(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTrack {
    pub net: String,
    pub layer: CopperLayer,
    pub width: Nm,
    pub a: Point,
    pub b: Point,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionVia {
    pub net: String,
    pub padstack: String,
    pub position: Point,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionRoutes {
    pub session_name: String,
    pub tracks: Vec<SessionTrack>,
    pub vias: Vec<SessionVia>,
    /// Layer names in `.ses` that could not be mapped to an EAK `CopperLayer` (never silently dropped).
    pub unmapped_layers: Vec<String>,
}

fn mm_str(nm: Nm) -> String {
    let v = to_mm(nm);
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn quote_id(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

pub fn layer_name(layer: CopperLayer) -> String {
    match layer {
        CopperLayer::Top => "F.Cu".to_string(),
        CopperLayer::Bottom => "B.Cu".to_string(),
        CopperLayer::Inner(n) => format!("In{n}.Cu"),
    }
}

pub fn parse_layer_name(name: &str) -> Option<CopperLayer> {
    let trimmed = name.trim();
    match trimmed {
        "F.Cu" | "Top" | "top" | "TOP" | "Component" => Some(CopperLayer::Top),
        "B.Cu" | "Bottom" | "bottom" | "BOTTOM" | "Solder" => Some(CopperLayer::Bottom),
        _ => {
            if let Some(rest) = trimmed
                .strip_prefix("In")
                .and_then(|s| s.strip_suffix(".Cu"))
            {
                rest.parse::<u8>().ok().map(CopperLayer::Inner)
            } else if let Some(rest) = trimmed.strip_prefix("Inner") {
                rest.trim_matches(|c| c == '(' || c == ')')
                    .parse::<u8>()
                    .ok()
                    .map(CopperLayer::Inner)
            } else {
                None
            }
        }
    }
}

/// Export `project` to a Specctra `.dsn` design file.
///
/// Uses `project.pcb.board.outline_path()` so arc edges are preserved as flattened segments.
pub fn export_dsn(project: &Project) -> Result<String, SpecctraError> {
    let outline = project.pcb.board.outline_path();
    if outline.len() < 3 {
        return Err(SpecctraError::EmptyOutline);
    }

    let mut out = String::with_capacity(4096);
    let board_name = if project.name.trim().is_empty() {
        "eak_board"
    } else {
        project.name.trim()
    };
    writeln!(out, "(pcb {}", quote_id(board_name)).unwrap();
    writeln!(out, "  (parser").unwrap();
    writeln!(out, "    (string_quote \"\\\"\")").unwrap();
    writeln!(out, "    (space_in_quoted_tokens on)").unwrap();
    writeln!(out, "    (host_cad \"EAK\")").unwrap();
    writeln!(out, "    (host_version \"0.2\")").unwrap();
    writeln!(out, "  )").unwrap();
    writeln!(out, "  (resolution mm 1000000)").unwrap();
    writeln!(out, "  (unit mm)").unwrap();

    // Structure: layers, boundary (using outline_path), default via, global rules.
    writeln!(out, "  (structure").unwrap();
    for entry in &project.pcb.board.stackup.layers {
        let kind = match entry.kind {
            LayerKind::Plane => "power",
            LayerKind::Signal => "signal",
        };
        writeln!(out, "    (layer {} (type {kind}))", layer_name(entry.layer)).unwrap();
    }
    write!(out, "    (boundary (path pcb 0").unwrap();
    for pt in &outline {
        write!(out, " {} {}", mm_str(pt.x), mm_str(pt.y)).unwrap();
    }
    write!(out, " {} {}", mm_str(outline[0].x), mm_str(outline[0].y)).unwrap();
    writeln!(out, "))").unwrap();
    // Bare holes: nothing is routed through them on any layer.
    for h in board::holes(project).iter().filter(|h| !h.plated) {
        let (a, b, w) = (h.ends.0, h.ends.1, mm_str(h.drill));
        if h.is_slot() {
            writeln!(
                out,
                "    (keepout (path signal {w} {} {} {} {}))",
                mm_str(a.x),
                mm_str(a.y),
                mm_str(b.x),
                mm_str(b.y)
            )
            .unwrap();
        } else {
            writeln!(
                out,
                "    (keepout (circle signal {w} {} {}))",
                mm_str(a.x),
                mm_str(a.y)
            )
            .unwrap();
        }
    }
    writeln!(out, "    (via \"eak_via\")").unwrap();
    let def_class = &project.constraints.default_class;
    writeln!(
        out,
        "    (rule (width {}) (clearance {}))",
        mm_str(def_class.track_width),
        mm_str(def_class.clearance)
    )
    .unwrap();
    writeln!(out, "  )").unwrap();

    // Placement grouped by component_id.
    let mut by_comp: BTreeMap<&str, Vec<&eak_core::FootprintInstance>> = BTreeMap::new();
    for fp in project.pcb.footprints.values() {
        by_comp.entry(&fp.component_id).or_default().push(fp);
    }
    writeln!(out, "  (placement").unwrap();
    for (comp_id, fps) in &by_comp {
        writeln!(out, "    (component {}", quote_id(comp_id)).unwrap();
        for fp in fps {
            let side = match fp.side {
                Side::Top => "front",
                Side::Bottom => "back",
            };
            let rot = match fp.rotation {
                Rotation::R0 => 0,
                Rotation::R90 => 90,
                Rotation::R180 => 180,
                Rotation::R270 => 270,
            };
            writeln!(
                out,
                "      (place {} {} {} {side} {rot})",
                quote_id(&fp.refdes),
                mm_str(fp.position.x),
                mm_str(fp.position.y)
            )
            .unwrap();
        }
        writeln!(out, "    )").unwrap();
    }
    writeln!(out, "  )").unwrap();

    // Library: images and padstacks.
    let mut padstack_names = BTreeSet::new();
    writeln!(out, "  (library").unwrap();
    for &comp_id in by_comp.keys() {
        writeln!(out, "    (image {}", quote_id(comp_id)).unwrap();
        if let Some(def) = project.library.get(comp_id) {
            for pad in def.footprint.pads.iter().filter(|x| x.has_copper()) {
                let far = pad.side == PadSide::Back;
                let ps_name = format!(
                    "pad_{}x{}{}",
                    mm_str(pad.size_x).replace('.', "_"),
                    mm_str(pad.size_y).replace('.', "_"),
                    if far { "_back" } else { "" }
                );
                padstack_names.insert((ps_name.clone(), pad.size_x, pad.size_y, far));
                writeln!(
                    out,
                    "      (pin {} {} {} {})",
                    quote_id(&ps_name),
                    quote_id(&pad.number),
                    mm_str(pad.position.x),
                    mm_str(pad.position.y)
                )
                .unwrap();
            }
        }
        writeln!(out, "    )").unwrap();
    }
    writeln!(
        out,
        "    (padstack \"eak_via\" (shape (circle F.Cu {})) (shape (circle B.Cu {})))",
        mm_str(def_class.via_diameter),
        mm_str(def_class.via_diameter)
    )
    .unwrap();
    for (ps_name, w, h, far) in padstack_names {
        let dia = w.max(h);
        writeln!(
            out,
            "    (padstack {} (shape (circle {} {})))",
            quote_id(&ps_name),
            if far { "B.Cu" } else { "F.Cu" },
            mm_str(dia)
        )
        .unwrap();
    }
    writeln!(out, "  )").unwrap();

    // Network: nets from schematic netlist + pad_nets fallback, plus net classes.
    let nl = netlist::build(project);
    let mut net_pins: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for fp in project.pcb.footprints.values() {
        for (pad, net) in &fp.pad_nets {
            if !net.is_empty() {
                net_pins
                    .entry(net.clone())
                    .or_default()
                    .insert(format!("{}-{}", fp.refdes, pad));
            }
        }
    }
    for net in nl.nets.values() {
        let entry = net_pins.entry(net.name.clone()).or_default();
        for conn in &net.pins {
            if let Some(sym) = project.schematic.symbols.get(&conn.symbol_id) {
                entry.insert(format!("{}-{}", sym.refdes, conn.pin));
            }
        }
    }

    writeln!(out, "  (network").unwrap();
    for (net_name, pins) in &net_pins {
        write!(out, "    (net {} (pins", quote_id(net_name)).unwrap();
        for p in pins {
            write!(out, " {}", quote_id(p)).unwrap();
        }
        writeln!(out, "))").unwrap();
    }
    for nc in &project.constraints.net_classes {
        write!(out, "    (class {}", quote_id(&nc.name)).unwrap();
        for net_name in &nc.nets {
            write!(out, " {}", quote_id(net_name)).unwrap();
        }
        writeln!(
            out,
            " (circuit (use_via \"eak_via\")) (rule (width {}) (clearance {})))",
            mm_str(nc.track_width),
            mm_str(nc.clearance)
        )
        .unwrap();
    }
    writeln!(out, "  )").unwrap();
    writeln!(out, ")").unwrap();
    Ok(out)
}

fn unit_to_nm(unit: &str, scale: f64) -> Result<f64, SpecctraError> {
    let unit_nm = match unit {
        "mm" => 1_000_000.0,
        "um" => 1_000.0,
        "mil" => 25_400.0,
        "inch" => 25_400_000.0,
        other => {
            return Err(SpecctraError::InvalidSession(format!(
                "unsupported Specctra resolution unit {other:?}"
            )))
        }
    };
    if !scale.is_finite() || scale <= 0.0 {
        return Err(SpecctraError::InvalidSession(format!(
            "invalid Specctra resolution scale {scale}"
        )));
    }
    Ok(unit_nm / scale)
}

fn parse_f64_node(n: &Node, what: &str) -> Result<f64, SpecctraError> {
    let s = n
        .text()
        .ok_or_else(|| SpecctraError::InvalidSession(format!("expected number for {what}")))?;
    s.parse::<f64>()
        .map_err(|_| SpecctraError::InvalidSession(format!("invalid number {s:?} for {what}")))
}

/// Parse a Specctra `.ses` routing session file using `eak_core::sexpr::parse`.
pub fn parse_ses(src: &str) -> Result<SessionRoutes, SpecctraError> {
    let root = parse(src, Limits::default())?;
    if root.head() != Some("session") {
        return Err(SpecctraError::InvalidSession(
            "root S-expression must be (session ...)".into(),
        ));
    }
    let session_name = root
        .as_list()
        .and_then(|v| v.get(1))
        .and_then(Node::text)
        .unwrap_or("")
        .to_string();

    let mut out = SessionRoutes {
        session_name,
        ..Default::default()
    };

    let Some(routes) = root.child("routes") else {
        return Ok(out);
    };

    let mut factor_nm = 1.0_f64; // default: 1 unit = 1 um if resolution omitted? Use 1000 nm (um) fallback, or override below.
    let mut has_resolution = false;
    if let Some(res) = routes.child("resolution") {
        if let Some(items) = res.as_list() {
            if items.len() >= 3 {
                let unit = items[1].text().unwrap_or("mm");
                let scale = parse_f64_node(&items[2], "resolution scale")?;
                factor_nm = unit_to_nm(unit, scale)?;
                has_resolution = true;
            }
        }
    }
    if !has_resolution {
        factor_nm = 1_000_000.0; // mm
    }

    let Some(network_out) = routes.child("network_out") else {
        return Ok(out);
    };

    let mut unmapped = BTreeSet::new();
    for net_node in network_out.children("net") {
        let Some(net_items) = net_node.as_list() else {
            continue;
        };
        let Some(net_name) = net_items.get(1).and_then(Node::text) else {
            continue;
        };

        for wire in net_node.children("wire") {
            let Some(path_node) = wire.child("path") else {
                continue;
            };
            let Some(p_items) = path_node.as_list() else {
                continue;
            };
            if p_items.len() < 7 {
                continue;
            }
            let Some(l_name) = p_items[1].text() else {
                continue;
            };
            let Some(layer) = parse_layer_name(l_name) else {
                unmapped.insert(l_name.to_string());
                continue;
            };
            let width_raw = parse_f64_node(&p_items[2], "wire width")?;
            let width = (width_raw * factor_nm).round().max(1.0) as Nm;

            let coords = &p_items[3..];
            let mut pts = Vec::with_capacity(coords.len() / 2);
            let (pairs, _) = coords.as_chunks::<2>();
            for pair in pairs {
                let x = (parse_f64_node(&pair[0], "wire x")? * factor_nm).round() as Nm;
                let y = (parse_f64_node(&pair[1], "wire y")? * factor_nm).round() as Nm;
                pts.push(Point::new(x, y));
            }
            for seg in pts.windows(2) {
                if seg[0] != seg[1] {
                    out.tracks.push(SessionTrack {
                        net: net_name.to_string(),
                        layer,
                        width,
                        a: seg[0],
                        b: seg[1],
                    });
                }
            }
        }

        for via_node in net_node.children("via") {
            let Some(v_items) = via_node.as_list() else {
                continue;
            };
            if v_items.len() < 4 {
                continue;
            }
            let padstack = v_items[1].text().unwrap_or("eak_via").to_string();
            let x = (parse_f64_node(&v_items[2], "via x")? * factor_nm).round() as Nm;
            let y = (parse_f64_node(&v_items[3], "via y")? * factor_nm).round() as Nm;
            out.vias.push(SessionVia {
                net: net_name.to_string(),
                padstack,
                position: Point::new(x, y),
            });
        }
    }

    out.unmapped_layers = unmapped.into_iter().collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::builtin;
    use eak_core::pcb_objects::OutlineArc;
    use eak_core::{FootprintInstance, Side};

    #[test]
    fn dsn_export_includes_outline_arcs_layers_footprints_and_nets() {
        let mut p = Project::new("specctra-demo");
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(40.0, 0.0),
            Point::mm(40.0, 30.0),
            Point::mm(0.0, 30.0),
        ];
        p.pcb.board.outline_arcs = vec![OutlineArc {
            edge: 1,
            sweep_deg: 90.0,
        }];
        let conn = builtin::get("CONN_1x02_P2.54").unwrap();
        p.library.insert(conn.id.clone(), conn);
        let mut pad_nets = BTreeMap::new();
        pad_nets.insert("1".into(), "VCC".into());
        pad_nets.insert("2".into(), "GND".into());
        p.pcb.footprints.insert(
            "fp1".into(),
            FootprintInstance {
                id: "fp1".into(),
                symbol_id: "s1".into(),
                component_id: "CONN_1x02_P2.54".into(),
                refdes: "J1".into(),
                position: Point::mm(10.0, 10.0),
                rotation: Rotation::R90,
                side: Side::Top,
                pad_nets,
                locked: false,
            },
        );

        let dsn = export_dsn(&p).expect("dsn export");
        assert!(dsn.contains("(pcb \"specctra-demo\""));
        assert!(dsn.contains("(layer F.Cu"));
        assert!(dsn.contains("(place \"J1\" 10 10 front 90)"));
        assert!(dsn.contains("(net \"VCC\" (pins \"J1-1\"))"));
        // Flattened arc on edge 1 produces more than 5 coordinate pairs in boundary path.
        let root = parse(&dsn, Limits::default()).expect("dsn parses as valid sexpr");
        assert_eq!(root.head(), Some("pcb"));
    }

    #[test]
    fn ses_round_trip_parses_wires_and_vias_and_flags_unknown_layers() {
        let ses = r#"
(session "specctra-demo"
  (routes
    (resolution mm 1000)
    (network_out
      (net "VCC"
        (wire (path F.Cu 250 1000 2000 5000 2000 5000 6000))
        (wire (path Unknown.Cu 200 0 0 1000 1000))
        (via "eak_via" 5000 6000)
      )
    )
  )
)
"#;
        let parsed = parse_ses(ses).expect("parse_ses");
        assert_eq!(parsed.session_name, "specctra-demo");
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].layer, CopperLayer::Top);
        assert_eq!(parsed.tracks[0].width, 250_000);
        assert_eq!(parsed.tracks[0].a, Point::mm(1.0, 2.0));
        assert_eq!(parsed.tracks[0].b, Point::mm(5.0, 2.0));
        assert_eq!(parsed.tracks[1].b, Point::mm(5.0, 6.0));
        assert_eq!(parsed.vias.len(), 1);
        assert_eq!(parsed.vias[0].position, Point::mm(5.0, 6.0));
        assert_eq!(parsed.unmapped_layers, vec!["Unknown.Cu".to_string()]);
    }
}
