//! Bidirectional KiCad `.kicad_pcb` and `.kicad_sch` interchange.
//!
//! Preserves board outlines (`Edge.Cuts`), zones, footprints, tracks, vias,
//! schematic symbols, wires, and labels using `eak_core::sexpr::parse`. Everything not
//! represented is reported explicitly in `losses` (no silent data loss).
//!
//! The schematic is written by `crate::kicad_schematic`, one file per sheet.
//!
//! Both files measure Y downwards and EAK upwards. Every point is written with
//! `crate::kicad::xy_down` and read with `parse_xy_node`, which are inverses.

use crate::kicad::{
    courtyard_text, drill_text, mm_text, pad_shape_text, quote, xy_down, Export, GENERATOR,
};
use eak_core::geom::{Nm, Point, Rotation};
use eak_core::pcb_objects::arc_mid;
use eak_core::sexpr::{parse, Limits, Node, ParseError};
use eak_core::{CopperLayer, PadKind, Pcb, Project, Side, Via, ViaKind, Zone};
use eak_engineering::copper::zone_outranks;
use eak_engineering::current;
use eak_engineering::silk;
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
    /// Where zones overlap, the higher number keeps its copper (0 when the file names none).
    pub priority: u32,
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
    /// A point halfway along an arc track; `None` for a straight one.
    pub mid: Option<Point>,
    pub net: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KicadViaRef {
    pub position: Point,
    pub diameter: Nm,
    pub drill: Nm,
    pub from: CopperLayer,
    pub to: CopperLayer,
    pub net: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct KicadPcbImport {
    pub outline: Vec<Point>,
    /// Closed polygons on the board edge layer: holes milled through the board.
    pub cutouts: Vec<Vec<Point>>,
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

/// Non-copper layers the board file uses, with their numbers in format 20240108.
const TECH_LAYERS: [(u8, &str); 11] = [
    (34, "B.Paste"),
    (35, "F.Paste"),
    (36, "B.SilkS"),
    (37, "F.SilkS"),
    (38, "B.Mask"),
    (39, "F.Mask"),
    (44, "Edge.Cuts"),
    (46, "B.CrtYd"),
    (47, "F.CrtYd"),
    (48, "B.Fab"),
    (49, "F.Fab"),
];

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

/// The EAK point (Y up) of an `(at x y)`, `(xy x y)`, `(start x y)` ... node (Y down).
fn parse_xy_node(n: &Node) -> Option<Point> {
    let items = n.as_list()?;
    if items.len() < 3 {
        return None;
    }
    let x = mm_to_nm(items[1].text()?)?;
    let y = mm_to_nm(items[2].text()?)?;
    Some(Point::new(x, -y))
}

/// Layer number of a copper layer in the board file (format 20240108).
fn layer_number(layer: CopperLayer) -> u8 {
    match layer {
        CopperLayer::Top => 0,
        CopperLayer::Inner(n) => n,
        CopperLayer::Bottom => 31,
    }
}

/// Type word and layer pair of a via, upper layer first. The format has one word for blind and
/// buried vias; the layer pair tells them apart.
fn via_span(v: &Via) -> (&'static str, CopperLayer, CopperLayer) {
    if v.kind() == ViaKind::Through {
        return ("", CopperLayer::Top, CopperLayer::Bottom);
    }
    let (a, b) = (v.from, v.to);
    if layer_number(a) <= layer_number(b) {
        (" blind", a, b)
    } else {
        (" blind", b, a)
    }
}

/// Zone priority for the file, where the higher number keeps its copper: how many zones of the
/// same layer `z` outranks under EAK's fill rule (ADR-0070).
fn zone_priority(pcb: &Pcb, z: &Zone) -> usize {
    pcb.zones
        .values()
        .filter(|o| o.layer == z.layer && zone_outranks(z, o))
        .count()
}

/// Record how many of `count` objects are left out of the file.
pub(crate) fn lose(losses: &mut Vec<String>, count: usize, what: &str) {
    if count > 0 {
        losses.push(format!("{count} {what} not written"));
    }
}

/// The nets with an object on the board.
pub(crate) fn board_nets(project: &Project) -> BTreeSet<String> {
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
    net_names
}

/// Export `project` to a `.kicad_pcb` S-expression string, preserving board outlines, zones,
/// footprints, tracks, and vias. The design rules are in `crate::kicad_rules`.
pub fn export_kicad_pcb(project: &Project) -> Export {
    let mut out = String::with_capacity(4096);
    let mut losses = Vec::new();
    writeln!(out, "(kicad_pcb (version 20240108) (generator {GENERATOR})").unwrap();

    // Layers
    writeln!(out, "  (layers").unwrap();
    for l in &project.pcb.board.stackup.layers {
        let (number, name) = (layer_number(l.layer), quote(&kicad_layer(l.layer)));
        writeln!(out, "    ({number} {name} signal)").unwrap();
    }
    for (number, name) in TECH_LAYERS {
        writeln!(out, "    ({number} \"{name}\" user)").unwrap();
    }
    writeln!(out, "  )").unwrap();
    let mask = mm_text(project.manufacturing.mask_expansion);
    writeln!(out, "  (setup (pad_to_mask_clearance {mask}))").unwrap();

    // Nets
    let net_names = board_nets(project);
    let mut net_ids: BTreeMap<String, usize> = BTreeMap::new();
    writeln!(out, "  (net 0 \"\")").unwrap();
    for (i, name) in net_names.iter().enumerate() {
        let id = i + 1;
        net_ids.insert(name.clone(), id);
        writeln!(out, "  (net {id} {})", quote(name)).unwrap();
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
                "  (gr_line (start {}) (end {}) (layer \"Edge.Cuts\") (width 0.1))",
                xy_down(a),
                xy_down(b)
            )
            .unwrap();
        }
    }
    for c in project.pcb.cutouts.values() {
        write!(out, "  (gr_poly (pts").unwrap();
        for pt in &c.outline {
            write!(out, " (xy {})", xy_down(*pt)).unwrap();
        }
        writeln!(out, ") (layer \"Edge.Cuts\") (width 0.1) (fill none))").unwrap();
    }

    // Footprints. The file stores a pad's offset in the footprint's own unrotated frame, already
    // mirrored for the bottom side, and a pad's angle as the angle on the board.
    let labels: BTreeMap<_, _> = [Side::Top, Side::Bottom]
        .iter()
        .flat_map(|side| silk::labels(project, *side).placed)
        .map(|l| (l.footprint_id.clone(), l))
        .collect();
    let solid_pads = current::solid_pads(project);
    let dots: BTreeMap<_, _> = [Side::Top, Side::Bottom]
        .iter()
        .flat_map(|side| silk::pin1_dots(project, *side))
        .collect();
    let mut outlines: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for side in [Side::Top, Side::Bottom] {
        for (id, stroke) in silk::printed_outlines(project, side) {
            outlines.entry(id).or_default().push(stroke);
        }
    }
    for fp in project.pcb.footprints.values() {
        let (side, mirror) = match fp.side {
            Side::Top => ("F", ""),
            Side::Bottom => ("B", " (justify mirror)"),
        };
        let rot = fp.rotation.degrees();
        writeln!(out, "  (footprint {}", quote(&fp.component_id)).unwrap();
        writeln!(out, "    (layer \"{side}.Cu\")").unwrap();
        writeln!(out, "    (at {} {rot})", xy_down(fp.position)).unwrap();
        // The designator where the legend prints it, its middle in the footprint's frame like a
        // pad; hidden where the legend has no room for it.
        let label = labels.get(&fp.id);
        let at = label.map_or(Point::default(), |l| {
            let off = l.center().minus(fp.position);
            fp.rotation.inverse().apply(off)
        });
        let size = mm_text(label.map_or(silk::TEXT_HEIGHT, |l| l.height));
        writeln!(
            out,
            "    (property \"Reference\" {} (at {} {}) (layer \"{side}.SilkS\"){} (effects (font (size {size} {size}) (thickness 0.15)){mirror}))",
            quote(&fp.refdes),
            xy_down(at),
            label.map_or(0, |l| l.rotation.degrees()),
            if label.is_some() { "" } else { " (hide yes)" }
        )
        .unwrap();
        for s in outlines.get(&fp.id).into_iter().flatten() {
            let local = |q: Point| {
                let off = q.minus(fp.position);
                xy_down(fp.rotation.inverse().apply(off))
            };
            writeln!(
                out,
                "    (fp_line (start {}) (end {}) (stroke (width {}) (type solid)) (layer \"{side}.SilkS\"))",
                local(s.a),
                local(s.b),
                mm_text(s.width)
            )
            .unwrap();
        }
        if let Some(dot) = dots.get(&fp.id) {
            let off = dot.a.minus(fp.position);
            let c = fp.rotation.inverse().apply(off);
            let rim = Point::new(c.x + dot.width / 2, c.y);
            writeln!(
                out,
                "    (fp_circle (center {}) (end {}) (stroke (width 0) (type solid)) (fill solid) (layer \"{side}.SilkS\"))",
                xy_down(c),
                xy_down(rim)
            )
            .unwrap();
        }
        if let Some(def) = project.library.get(&fp.component_id) {
            // The body outline is known only as the rectangle around the courtyard.
            let f = &def.footprint;
            let shape = courtyard_text(f, &format!("{side}.CrtYd"), fp.side == Side::Bottom);
            let plain = shape.is_none();
            out.push_str(&shape.unwrap_or_default());
            lose(
                &mut losses,
                f.keepouts.len(),
                &format!("keep-outs in the footprint of {}", fp.refdes),
            );
            let (w, h) = (f.courtyard_half_w, f.courtyard_half_h);
            let (a, b) = (xy_down(Point::new(-w, h)), xy_down(Point::new(w, -h)));
            for (layer, width) in [("CrtYd", "0.05"), ("Fab", "0.1")] {
                if layer == "CrtYd" && !plain {
                    continue;
                }
                writeln!(
                    out,
                    "    (fp_rect (start {a}) (end {b}) (stroke (width {width}) (type solid)) (fill none) (layer \"{side}.{layer}\"))"
                )
                .unwrap();
            }
            let (numbers, _) = crate::kicad_schematic::kicad_pads(def);
            for pad in &def.footprint.pads {
                let net_clause = fp
                    .pad_nets
                    .get(&pad.number)
                    .and_then(|n| net_ids.get(n).map(|id| format!(" (net {id} {})", quote(n))))
                    .unwrap_or_default();
                let on = match pad.side_on(fp.side) {
                    Side::Top => "F",
                    Side::Bottom => "B",
                };
                let (kind, layers) = match (pad.kind, pad.plated) {
                    (PadKind::Smd, _) => {
                        ("smd", format!("\"{on}.Cu\" \"{on}.Paste\" \"{on}.Mask\""))
                    }
                    (PadKind::Tht, true) => ("thru_hole", "\"*.Cu\" \"*.Mask\"".to_string()),
                    (PadKind::Tht, false) => ("np_thru_hole", "\"*.Cu\" \"*.Mask\"".to_string()),
                };
                let drill = drill_text(pad);
                if pad.mask_expansion.is_some() || pad.paste_expansion.is_some() {
                    losses.push(format!(
                        "{}: pad {} mask/paste expansion is not written",
                        fp.refdes, pad.number
                    ));
                }
                let mut at = pad.position;
                if fp.side == Side::Bottom {
                    at.x = -at.x;
                }
                // As EAK fills it: pads that carry the load join their pour without spokes.
                let key = (fp.id.clone(), pad.number.clone());
                let solid = if solid_pads.contains_key(&key) {
                    " (zone_connect 2)"
                } else {
                    ""
                };
                writeln!(
                    out,
                    "    (pad {} {kind} {} (at {} {rot}) (size {} {}){drill} (layers {layers}){net_clause}{solid})",
                    quote(&numbers[&pad.number]),
                    pad_shape_text(pad.shape),
                    xy_down(at),
                    mm_text(pad.size_x),
                    mm_text(pad.size_y)
                )
                .unwrap();
            }
        } else {
            losses.push(format!(
                "{}: component {} is not in the project library; written without pads",
                fp.refdes, fp.component_id
            ));
        }
        writeln!(out, "  )").unwrap();
    }

    // Tracks
    for t in project.pcb.tracks.values() {
        let net_id = net_ids.get(&t.net).copied().unwrap_or(0);
        let (head, mid) = match t.arc_deg {
            Some(sweep) => {
                let mid = xy_down(arc_mid(t.a, t.b, sweep));
                ("arc", format!(" (mid {mid})"))
            }
            None => ("segment", String::new()),
        };
        writeln!(
            out,
            "  ({head} (start {}){mid} (end {}) (width {}) (layer {}) (net {net_id}))",
            xy_down(t.a),
            xy_down(t.b),
            mm_text(t.width),
            quote(&kicad_layer(t.layer))
        )
        .unwrap();
    }

    // Vias
    for v in project.pcb.vias.values() {
        let net_id = net_ids.get(&v.net).copied().unwrap_or(0);
        let (kind, from, to) = via_span(v);
        writeln!(
            out,
            "  (via{kind} (at {}) (size {}) (drill {}) (layers {} {}) (net {net_id}))",
            xy_down(v.position),
            mm_text(v.diameter),
            mm_text(v.drill),
            quote(&kicad_layer(from)),
            quote(&kicad_layer(to))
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
        writeln!(out, "    (priority {})", zone_priority(&project.pcb, z)).unwrap();
        writeln!(
            out,
            "    (connect_pads (clearance {}))",
            mm_text(z.clearance)
        )
        .unwrap();
        write!(out, "    (polygon (pts").unwrap();
        for pt in &z.outline {
            write!(out, " (xy {})", xy_down(*pt)).unwrap();
        }
        writeln!(out, "))").unwrap();
        writeln!(out, "  )").unwrap();
    }
    if !project.pcb.zones.is_empty() {
        losses.push("zone fills are not written; refill the zones after opening".into());
    }
    let pcb = &project.pcb;
    lose(&mut losses, pcb.regions.len(), "rule regions");
    lose(&mut losses, pcb.texts.len(), "board texts");
    lose(&mut losses, pcb.dimensions.len(), "dimensions");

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
            if let Some(start) = gl.child("start").and_then(parse_xy_node) {
                out.outline.push(start);
            }
        }
    }
    for poly in root.children("gr_poly") {
        let layer = poly
            .child("layer")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text);
        if layer == Some("Edge.Cuts") {
            if let Some(pts) = poly.child("pts") {
                let points = pts.children("xy").filter_map(parse_xy_node);
                out.cutouts.push(points.collect());
            }
        }
    }
    if out.outline.is_empty() && !out.cutouts.is_empty() {
        out.losses
            .push("board edge polygons read as cut-outs; no outline lines found".into());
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
        let pos = fp.child("at").and_then(parse_xy_node);
        let pos = pos.unwrap_or(Point::new(0, 0));
        let rot = if let Some(at) = fp.child("at").and_then(Node::as_list) {
            let deg = at
                .get(3)
                .and_then(Node::text)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
                .round() as i32;
            match deg.rem_euclid(360) {
                90 => Rotation::R90,
                180 => Rotation::R180,
                270 => Rotation::R270,
                _ => Rotation::R0,
            }
        } else {
            Rotation::R0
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
    for seg in root.children("segment").chain(root.children("arc")) {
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
            mid: seg.child("mid").and_then(parse_xy_node),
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
        let layers = via.child("layers").and_then(Node::as_list);
        let layer = |i: usize| {
            let name = layers.and_then(|v| v.get(i)).and_then(Node::text);
            name.and_then(parse_kicad_layer)
        };
        out.vias.push(KicadViaRef {
            position: pos,
            diameter,
            drill,
            from: layer(1).unwrap_or(CopperLayer::Top),
            to: layer(2).unwrap_or(CopperLayer::Bottom),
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
        let priority = z
            .child("priority")
            .and_then(Node::as_list)
            .and_then(|v| v.get(1))
            .and_then(Node::text)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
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
            priority,
            outline: pts,
        });
    }

    Ok(out)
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
    let sheets = root.children("sheet").count();
    if sheets > 0 {
        out.losses
            .push(format!("{sheets} sheets are in files of their own"));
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
    use eak_core::{
        FootprintInstance, LabelKind, NetClass, NetScope, Sheet, SymbolInstance, Wire, Zone,
    };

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
        // KiCad keeps net classes in the project file; an old board file still has them.
        assert!(imported.net_classes.is_empty());
        let old = "(kicad_pcb (net_class \"Power\" \"\" (clearance 0.3) (trace_width 0.5) (add_net \"VCC\")))";
        let imported_classes = import_kicad_pcb(old).unwrap().net_classes;
        assert_eq!(imported_classes.len(), 1);
        assert_eq!(imported_classes[0].name, "Power");
        assert_eq!(imported_classes[0].track_width, 500_000);
        assert_eq!(imported_classes[0].nets, vec!["VCC".to_string()]);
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
        p.schematic.sheets.clear();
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
                orientation: None,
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
                field_placement: Default::default(),
                tolerance_pct: None,
                pin_uses: Default::default(),
                converter_output: None,
            },
        );

        let exported = crate::kicad_schematic::export_kicad_sch(&p, "sync");
        assert_eq!(exported.len(), 1);
        let text = &exported[0].text;
        let imported = import_kicad_sch(text).expect("import_kicad_sch");
        assert_eq!(imported.symbols.len(), 1);
        assert_eq!(imported.symbols[0].refdes, "J1");
        assert_eq!(imported.symbols[0].value, "Header_2");
        assert_eq!(imported.wires.len(), 1);
        assert_eq!(imported.labels.len(), 1);
        assert_eq!(imported.labels[0].text, "VCC");
        assert!(imported.labels[0].global);
    }
}
