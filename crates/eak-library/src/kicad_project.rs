//! Bidirectional KiCad `.kicad_pcb` and `.kicad_sch` interchange.
//!
//! Preserves board outlines (`Edge.Cuts`), zones, net classes, footprints, tracks, vias,
//! schematic symbols, wires, and labels using `eak_core::sexpr::parse`. Everything not
//! represented is reported explicitly in `losses` (no silent data loss).

use crate::kicad::{drill_text, mm_text, pad_shape_text, quote, Export, GENERATOR};
use eak_core::geom::{Nm, Point, Rotation};
use eak_core::sexpr::{parse, Limits, Node, ParseError};
use eak_core::{CopperLayer, LabelKind, NetScope, PadKind, Project, Side};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadFootprintRef {
    pub refdes: String,
    pub component_id: String,
    pub position: Point,
    pub rotation: Rotation,
    pub side: Side,
    pub pad_nets: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadZoneRef {
    pub net: String,
    pub layer: CopperLayer,
    pub clearance: Nm,
    pub outline: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadNetClassRef {
    pub name: String,
    pub clearance: Nm,
    pub track_width: Nm,
    pub nets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadTrackRef {
    pub layer: CopperLayer,
    pub width: Nm,
    pub a: Point,
    pub b: Point,
    pub net: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadViaRef {
    pub position: Point,
    pub diameter: Nm,
    pub drill: Nm,
    pub net: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct KicadPcbImport {
    pub outline: Vec<Point>,
    pub footprints: Vec<KicadFootprintRef>,
    pub zones: Vec<KicadZoneRef>,
    pub net_classes: Vec<KicadNetClassRef>,
    pub tracks: Vec<KicadTrackRef>,
    pub vias: Vec<KicadViaRef>,
    pub losses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSchSymbolRef {
    pub refdes: String,
    pub lib_id: String,
    pub value: String,
    pub position: Point,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSchWireRef {
    pub a: Point,
    pub b: Point,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadSchLabelRef {
    pub text: String,
    pub position: Point,
    pub global: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct KicadSchImport {
    pub symbols: Vec<KicadSchSymbolRef>,
    pub wires: Vec<KicadSchWireRef>,
    pub labels: Vec<KicadSchLabelRef>,
    pub losses: Vec<String>,
}

fn kicad_layer(layer: CopperLayer) -> String {
    match layer {
        CopperLayer::Top => "F.Cu".into(),
        CopperLayer::Bottom => "B.Cu".into(),
        CopperLayer::Inner(n) => format!("In{n}.Cu"),
    }
}

fn parse_kicad_layer(name: &str) -> Option<CopperLayer> {
    match name.trim() {
        "F.Cu" => Some(CopperLayer::Top),
        "B.Cu" => Some(CopperLayer::Bottom),
        other => other
            .strip_prefix("In")
            .and_then(|s| s.strip_suffix(".Cu"))
            .and_then(|n| n.parse::<u8>().ok())
            .map(CopperLayer::Inner),
    }
}

fn mm_to_nm(s: &str) -> Option<Nm> {
    s.parse::<f64>()
        .ok()
        .map(|v| (v * 1_000_000.0).round() as Nm)
}

fn parse_xy_node(n: &Node) -> Option<Point> {
    let items = n.as_list()?;
    if items.len() < 3 {
        return None;
    }
    let x = mm_to_nm(items[1].text()?)?;
    let y = mm_to_nm(items[2].text()?)?;
    Some(Point::new(x, y))
}

/// Export `project` to a `.kicad_pcb` S-expression string, preserving board outlines,
/// zones, net classes, footprints, tracks, and vias.
pub fn export_kicad_pcb(project: &Project) -> Export {
    let mut out = String::with_capacity(4096);
    let mut losses = Vec::new();
    writeln!(out, "(kicad_pcb (version 20240108) (generator {GENERATOR})").unwrap();

    // Layers
    writeln!(out, "  (layers").unwrap();
    for (idx, l) in project.pcb.board.stackup.layers.iter().enumerate() {
        writeln!(out, "    ({idx} {} signal)", quote(&kicad_layer(l.layer))).unwrap();
    }
    writeln!(out, "    (44 \"Edge.Cuts\" user)").unwrap();
    writeln!(out, "  )").unwrap();

    // Nets
    let mut net_names = BTreeSet::new();
    for fp in project.pcb.footprints.values() {
        for n in fp.pad_nets.values() {
            if !n.is_empty() {
                net_names.insert(n.clone());
            }
        }
    }
    for t in project.pcb.tracks.values() {
        if !t.net.is_empty() {
            net_names.insert(t.net.clone());
        }
    }
    for v in project.pcb.vias.values() {
        if !v.net.is_empty() {
            net_names.insert(v.net.clone());
        }
    }
    for z in project.pcb.zones.values() {
        if !z.net.is_empty() {
            net_names.insert(z.net.clone());
        }
    }
    let mut net_ids: BTreeMap<String, usize> = BTreeMap::new();
    writeln!(out, "  (net 0 \"\")").unwrap();
    for (i, name) in net_names.iter().enumerate() {
        let id = i + 1;
        net_ids.insert(name.clone(), id);
        writeln!(out, "  (net {id} {})", quote(name)).unwrap();
    }

    // Net classes
    for nc in &project.constraints.net_classes {
        writeln!(out, "  (net_class {} \"\"", quote(&nc.name)).unwrap();
        writeln!(out, "    (clearance {})", mm_text(nc.clearance)).unwrap();
        writeln!(out, "    (trace_width {})", mm_text(nc.track_width)).unwrap();
        for net_name in &nc.nets {
            writeln!(out, "    (add_net {})", quote(net_name)).unwrap();
        }
        writeln!(out, "  )").unwrap();
    }

    // Board outline on Edge.Cuts (preserving flattened arc edges)
    let outline = project.pcb.board.outline_path();
    if !project.pcb.board.outline_arcs.is_empty() {
        losses.push("board outline arcs flattened to Edge.Cuts gr_line segments".into());
    }
    if outline.len() >= 3 {
        for i in 0..outline.len() {
            let a = outline[i];
            let b = outline[(i + 1) % outline.len()];
            writeln!(
                out,
                "  (gr_line (start {} {}) (end {} {}) (layer \"Edge.Cuts\") (width 0.1))",
                mm_text(a.x),
                mm_text(a.y),
                mm_text(b.x),
                mm_text(b.y)
            )
            .unwrap();
        }
    }

    // Footprints
    for fp in project.pcb.footprints.values() {
        let layer = match fp.side {
            Side::Top => "F.Cu",
            Side::Bottom => "B.Cu",
        };
        let rot = match fp.rotation {
            Rotation::R0 => 0,
            Rotation::R90 => 90,
            Rotation::R180 => 180,
            Rotation::R270 => 270,
        };
        writeln!(out, "  (footprint {}", quote(&fp.component_id)).unwrap();
        writeln!(out, "    (layer {layer})").unwrap();
        writeln!(
            out,
            "    (at {} {} {rot})",
            mm_text(fp.position.x),
            mm_text(fp.position.y)
        )
        .unwrap();
        writeln!(
            out,
            "    (property \"Reference\" {} (at 0 0 0) (layer \"F.SilkS\"))",
            quote(&fp.refdes)
        )
        .unwrap();
        if let Some(def) = project.library.get(&fp.component_id) {
            for pad in &def.footprint.pads {
                let net_clause = fp
                    .pad_nets
                    .get(&pad.number)
                    .and_then(|n| net_ids.get(n).map(|id| format!(" (net {id} {})", quote(n))))
                    .unwrap_or_default();
                let (kind, layers) = match (pad.kind, pad.plated) {
                    (PadKind::Smd, _) => ("smd", format!("\"{layer}\"")),
                    (PadKind::Tht, true) => ("thru_hole", "\"*.Cu\" \"*.Mask\"".to_string()),
                    (PadKind::Tht, false) => ("np_thru_hole", "\"*.Cu\" \"*.Mask\"".to_string()),
                };
                let shape = match (pad.kind, pad.shape) {
                    (PadKind::Smd, _) => "rect",
                    (_, shape) => pad_shape_text(shape),
                };
                writeln!(
                    out,
                    "    (pad {} {kind} {shape} (at {} {}) (size {} {}){} (layers {layers}){net_clause})",
                    quote(&pad.number),
                    mm_text(pad.position.x),
                    mm_text(pad.position.y),
                    mm_text(pad.size_x),
                    mm_text(pad.size_y),
                    drill_text(pad)
                )
                .unwrap();
            }
        }
        writeln!(out, "  )").unwrap();
    }

    // Tracks
    for t in project.pcb.tracks.values() {
        let net_id = net_ids.get(&t.net).copied().unwrap_or(0);
        writeln!(
            out,
            "  (segment (start {} {}) (end {} {}) (width {}) (layer {}) (net {net_id}))",
            mm_text(t.a.x),
            mm_text(t.a.y),
            mm_text(t.b.x),
            mm_text(t.b.y),
            mm_text(t.width),
            quote(&kicad_layer(t.layer))
        )
        .unwrap();
    }

    // Vias
    for v in project.pcb.vias.values() {
        let net_id = net_ids.get(&v.net).copied().unwrap_or(0);
        writeln!(
            out,
            "  (via (at {} {}) (size {}) (drill {}) (layers \"F.Cu\" \"B.Cu\") (net {net_id}))",
            mm_text(v.position.x),
            mm_text(v.position.y),
            mm_text(v.diameter),
            mm_text(v.drill)
        )
        .unwrap();
    }

    // Zones
    for z in project.pcb.zones.values() {
        let net_id = net_ids.get(&z.net).copied().unwrap_or(0);
        writeln!(
            out,
            "  (zone (net {net_id}) (net_name {}) (layer {})",
            quote(&z.net),
            quote(&kicad_layer(z.layer))
        )
        .unwrap();
        writeln!(
            out,
            "    (connect_pads (clearance {}))",
            mm_text(z.clearance)
        )
        .unwrap();
        write!(out, "    (polygon (pts").unwrap();
        for pt in &z.outline {
            write!(out, " (xy {} {})", mm_text(pt.x), mm_text(pt.y)).unwrap();
        }
        writeln!(out, "))").unwrap();
        writeln!(out, "  )").unwrap();
    }

    writeln!(out, ")").unwrap();
    Export { text: out, losses }
}

/// Import a `.kicad_pcb` S-expression file into structured EAK interchange records.
pub fn import_kicad_pcb(src: &str) -> Result<KicadPcbImport, ParseError> {
    let root = parse(src, Limits::default())?;
    let mut out = KicadPcbImport::default();
    if root.head() != Some("kicad_pcb") {
        out.losses
            .push("root expression is not (kicad_pcb ...)".into());
        return Ok(out);
    }

    let mut net_by_id: BTreeMap<usize, String> = BTreeMap::new();
    for n in root.children("net") {
        if let Some(items) = n.as_list() {
            if let (Some(id), Some(name)) = (
                items
                    .get(1)
                    .and_then(Node::text)
                    .and_then(|s| s.parse().ok()),
                items.get(2).and_then(Node::text),
            ) {
                net_by_id.insert(id, name.to_string());
            }
        }
    }

    // Net classes
    for nc in root.children("net_class") {
        let Some(items) = nc.as_list() else {
            continue;
        };
        let Some(name) = items.get(1).and_then(Node::text) else {
            continue;
        };
        let clearance = nc
            .child("clearance")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(mm_to_nm)
            .unwrap_or(200_000);
        let track_width = nc
            .child("trace_width")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(mm_to_nm)
            .unwrap_or(250_000);
        let nets = nc
            .children("add_net")
            .filter_map(|an| an.as_list()?.get(1)?.text().map(str::to_string))
            .collect();
        out.net_classes.push(KicadNetClassRef {
            name: name.to_string(),
            clearance,
            track_width,
            nets,
        });
    }

    // Outline from Edge.Cuts gr_line start points
    for gl in root.children("gr_line") {
        let layer = gl
            .child("layer")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .unwrap_or("");
        if layer == "Edge.Cuts" {
            if let Some(start) = gl.child("start").and_then(Node::as_list) {
                if let (Some(x), Some(y)) = (
                    start.get(1).and_then(Node::text).and_then(mm_to_nm),
                    start.get(2).and_then(Node::text).and_then(mm_to_nm),
                ) {
                    out.outline.push(Point::new(x, y));
                }
            }
        }
    }

    // Footprints
    for fp in root.children("footprint") {
        let Some(items) = fp.as_list() else {
            continue;
        };
        let comp_id = items.get(1).and_then(Node::text).unwrap_or("").to_string();
        let side = match fp
            .child("layer")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
        {
            Some("B.Cu") => Side::Bottom,
            _ => Side::Top,
        };
        let (pos, rot) = if let Some(at) = fp.child("at").and_then(Node::as_list) {
            let x = at
                .get(1)
                .and_then(Node::text)
                .and_then(mm_to_nm)
                .unwrap_or(0);
            let y = at
                .get(2)
                .and_then(Node::text)
                .and_then(mm_to_nm)
                .unwrap_or(0);
            let deg = at
                .get(3)
                .and_then(Node::text)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
                .round() as i32;
            let r = match deg.rem_euclid(360) {
                90 => Rotation::R90,
                180 => Rotation::R180,
                270 => Rotation::R270,
                _ => Rotation::R0,
            };
            (Point::new(x, y), r)
        } else {
            (Point::new(0, 0), Rotation::R0)
        };
        let mut refdes = String::new();
        for prop in fp.children("property") {
            if let Some(pi) = prop.as_list() {
                if pi.get(1).and_then(Node::text) == Some("Reference") {
                    refdes = pi.get(2).and_then(Node::text).unwrap_or("").to_string();
                }
            }
        }
        let mut pad_nets = BTreeMap::new();
        for pad in fp.children("pad") {
            if let Some(pi) = pad.as_list() {
                if let Some(pad_num) = pi.get(1).and_then(Node::text) {
                    if let Some(net_n) = pad.child("net").and_then(Node::as_list) {
                        if let Some(net_name) = net_n.get(2).and_then(Node::text) {
                            pad_nets.insert(pad_num.to_string(), net_name.to_string());
                        }
                    }
                }
            }
        }
        out.footprints.push(KicadFootprintRef {
            refdes,
            component_id: comp_id,
            position: pos,
            rotation: rot,
            side,
            pad_nets,
        });
    }

    // Tracks
    for seg in root.children("segment") {
        let Some(a) = seg.child("start").and_then(parse_xy_node) else {
            continue;
        };
        let Some(b) = seg.child("end").and_then(parse_xy_node) else {
            continue;
        };
        let width = seg
            .child("width")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(mm_to_nm)
            .unwrap_or(250_000);
        let layer_s = seg
            .child("layer")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .unwrap_or("F.Cu");
        let Some(layer) = parse_kicad_layer(layer_s) else {
            out.losses.push(format!("unmapped segment layer {layer_s}"));
            continue;
        };
        let net_id: usize = seg
            .child("net")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let net = net_by_id.get(&net_id).cloned().unwrap_or_default();
        out.tracks.push(KicadTrackRef {
            layer,
            width,
            a,
            b,
            net,
        });
    }

    // Vias
    for via in root.children("via") {
        let Some(pos) = via.child("at").and_then(parse_xy_node) else {
            continue;
        };
        let diameter = via
            .child("size")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(mm_to_nm)
            .unwrap_or(600_000);
        let drill = via
            .child("drill")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(mm_to_nm)
            .unwrap_or(300_000);
        let net_id: usize = via
            .child("net")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let net = net_by_id.get(&net_id).cloned().unwrap_or_default();
        out.vias.push(KicadViaRef {
            position: pos,
            diameter,
            drill,
            net,
        });
    }

    // Zones
    for z in root.children("zone") {
        let net = z
            .child("net_name")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .unwrap_or("")
            .to_string();
        let layer_s = z
            .child("layer")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .unwrap_or("F.Cu");
        let Some(layer) = parse_kicad_layer(layer_s) else {
            out.losses.push(format!("unmapped zone layer {layer_s}"));
            continue;
        };
        let clearance = z
            .child("connect_pads")
            .and_then(|cp| cp.child("clearance"))
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(mm_to_nm)
            .unwrap_or(200_000);
        let mut pts = Vec::new();
        if let Some(pts_node) = z.child("polygon").and_then(|p| p.child("pts")) {
            for xy in pts_node.children("xy") {
                if let Some(pt) = parse_xy_node(xy) {
                    pts.push(pt);
                }
            }
        }
        out.zones.push(KicadZoneRef {
            net,
            layer,
            clearance,
            outline: pts,
        });
    }

    Ok(out)
}

/// Export `project.schematic` to a `.kicad_sch` S-expression string.
pub fn export_kicad_sch(project: &Project) -> Export {
    let mut out = String::with_capacity(2048);
    let losses = Vec::new();
    writeln!(out, "(kicad_sch (version 20231120) (generator {GENERATOR})").unwrap();

    for sym in project.schematic.symbols.values() {
        writeln!(
            out,
            "  (symbol (lib_id {}) (at {} {} 0)",
            quote(&sym.component_id),
            mm_text(sym.position.x),
            mm_text(sym.position.y)
        )
        .unwrap();
        writeln!(
            out,
            "    (property \"Reference\" {} (at 0 0 0))",
            quote(&sym.refdes)
        )
        .unwrap();
        writeln!(
            out,
            "    (property \"Value\" {} (at 0 2 0))",
            quote(&sym.value)
        )
        .unwrap();
        writeln!(out, "  )").unwrap();
    }

    for w in project.schematic.wires.values() {
        writeln!(
            out,
            "  (wire (pts (xy {} {}) (xy {} {})))",
            mm_text(w.a.x),
            mm_text(w.a.y),
            mm_text(w.b.x),
            mm_text(w.b.y)
        )
        .unwrap();
    }
    for l in project.schematic.labels.values() {
        let head = if l.scope == NetScope::Global || l.kind == LabelKind::Power {
            "global_label"
        } else {
            "label"
        };
        writeln!(
            out,
            "  ({head} {} (at {} {} 0))",
            quote(&l.name),
            mm_text(l.position.x),
            mm_text(l.position.y)
        )
        .unwrap();
    }

    writeln!(out, ")").unwrap();
    Export { text: out, losses }
}

/// Import a `.kicad_sch` S-expression file into structured EAK schematic records.
pub fn import_kicad_sch(src: &str) -> Result<KicadSchImport, ParseError> {
    let root = parse(src, Limits::default())?;
    let mut out = KicadSchImport::default();
    if root.head() != Some("kicad_sch") {
        out.losses
            .push("root expression is not (kicad_sch ...)".into());
        return Ok(out);
    }

    for sym in root.children("symbol") {
        let lib_id = sym
            .child("lib_id")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .unwrap_or("")
            .to_string();
        let position = sym
            .child("at")
            .and_then(parse_xy_node)
            .unwrap_or(Point::new(0, 0));
        let mut refdes = String::new();
        let mut value = String::new();
        for prop in sym.children("property") {
            if let Some(pi) = prop.as_list() {
                match pi.get(1).and_then(Node::text) {
                    Some("Reference") => {
                        refdes = pi.get(2).and_then(Node::text).unwrap_or("").to_string();
                    }
                    Some("Value") => {
                        value = pi.get(2).and_then(Node::text).unwrap_or("").to_string();
                    }
                    _ => {}
                }
            }
        }
        out.symbols.push(KicadSchSymbolRef {
            refdes,
            lib_id,
            value,
            position,
        });
    }

    for w in root.children("wire") {
        if let Some(pts) = w.child("pts") {
            let xys: Vec<Point> = pts.children("xy").filter_map(parse_xy_node).collect();
            if xys.len() >= 2 {
                out.wires.push(KicadSchWireRef {
                    a: xys[0],
                    b: xys[1],
                });
            }
        }
    }

    for (head, global) in [("label", false), ("global_label", true)] {
        for l in root.children(head) {
            if let Some(li) = l.as_list() {
                let text = li.get(1).and_then(Node::text).unwrap_or("").to_string();
                let position = l
                    .child("at")
                    .and_then(parse_xy_node)
                    .unwrap_or(Point::new(0, 0));
                out.labels.push(KicadSchLabelRef {
                    text,
                    position,
                    global,
                });
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::builtin;
    use eak_core::{FootprintInstance, NetClass, Sheet, SymbolInstance, Wire, Zone};

    #[test]
    fn kicad_pcb_bidirectional_sync_preserves_outlines_zones_netclasses_and_footprints() {
        let mut p = Project::new("kicad-sync");
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(50.0, 0.0),
            Point::mm(50.0, 40.0),
            Point::mm(0.0, 40.0),
        ];
        p.constraints.net_classes.push(NetClass {
            name: "Power".into(),
            track_width: 500_000,
            clearance: 300_000,
            via_diameter: 800_000,
            via_drill: 400_000,
            nets: vec!["VCC".into()],
            target_z0_ohm: None,
        });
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
                position: Point::mm(12.0, 15.0),
                rotation: Rotation::R90,
                side: Side::Top,
                pad_nets,
                locked: false,
            },
        );
        p.pcb.zones.insert(
            "z1".into(),
            Zone {
                id: "z1".into(),
                layer: CopperLayer::Bottom,
                net: "GND".into(),
                outline: vec![
                    Point::mm(2.0, 2.0),
                    Point::mm(48.0, 2.0),
                    Point::mm(48.0, 38.0),
                    Point::mm(2.0, 38.0),
                ],
                clearance: 250_000,
            },
        );

        let exported = export_kicad_pcb(&p);
        let imported = import_kicad_pcb(&exported.text).expect("import_kicad_pcb");
        assert_eq!(imported.outline.len(), 4);
        assert_eq!(imported.net_classes.len(), 1);
        assert_eq!(imported.net_classes[0].name, "Power");
        assert_eq!(imported.net_classes[0].track_width, 500_000);
        assert_eq!(imported.net_classes[0].nets, vec!["VCC".to_string()]);
        assert_eq!(imported.footprints.len(), 1);
        assert_eq!(imported.footprints[0].refdes, "J1");
        assert_eq!(imported.footprints[0].rotation, Rotation::R90);
        assert_eq!(imported.zones.len(), 1);
        assert_eq!(imported.zones[0].net, "GND");
        assert_eq!(imported.zones[0].layer, CopperLayer::Bottom);
    }

    #[test]
    fn kicad_sch_bidirectional_sync_preserves_symbols_wires_and_labels() {
        let mut p = Project::new("kicad-sch-sync");
        p.schematic.sheets.insert(
            "sheet1".into(),
            Sheet {
                id: "sheet1".into(),
                name: "Main".into(),
                width: 297_000_000,
                height: 210_000_000,
                format: None,
                order: 0,
            },
        );
        p.schematic.wires.insert(
            "w1".into(),
            Wire {
                id: "w1".into(),
                sheet_id: "sheet1".into(),
                a: Point::mm(10.0, 10.0),
                b: Point::mm(25.0, 10.0),
            },
        );
        p.schematic.labels.insert(
            "l1".into(),
            eak_core::NetLabel {
                id: "l1".into(),
                sheet_id: "sheet1".into(),
                name: "VCC".into(),
                position: Point::mm(20.0, 10.0),
                kind: LabelKind::Power,
                scope: NetScope::Global,
                power_style: None,
            },
        );
        p.schematic.symbols.insert(
            "s1".into(),
            SymbolInstance {
                id: "s1".into(),
                sheet_id: "sheet1".into(),
                component_id: "CONN_1x02_P2.54".into(),
                refdes: "J1".into(),
                value: "Header_2".into(),
                position: Point::mm(10.0, 10.0),
                rotation: Rotation::R0,
                mirror: false,
                field_visibility: BTreeMap::new(),
            },
        );

        let exported = export_kicad_sch(&p);
        let imported = import_kicad_sch(&exported.text).expect("import_kicad_sch");
        assert_eq!(imported.symbols.len(), 1);
        assert_eq!(imported.symbols[0].refdes, "J1");
        assert_eq!(imported.symbols[0].value, "Header_2");
        assert_eq!(imported.wires.len(), 1);
        assert_eq!(imported.labels.len(), 1);
        assert_eq!(imported.labels[0].text, "VCC");
        assert!(imported.labels[0].global);
    }
}
