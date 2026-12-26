//! `render_board` (ADR-0085): draw the board to SVG and PNG files an agent can open, in
//! `<project>/output/board-rev-N/`. Does not change the design. The pictures come from
//! `eak_manufacturing::board_render`, which draws the geometry DRC checks.

use crate::eyes::{formats, output_dir, png_size, png_size_schema, storage};
use crate::tools::{fail, props, Category, ErrorCode, Fail, UNITS};
use eak_core::{Id, Project, Rect};
use eak_engineering::board::BoardGeometry;
use eak_manufacturing::board_render::{self, Marker, Options, View};
use eak_manufacturing::picture;
use eak_runtime::store;
use eak_validation::report::Severity;
use eak_validation::{drc, memo};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

pub const RENDER: &str = "render_board";

pub fn tool_spec() -> (&'static str, Category, &'static str, Value) {
    (
        RENDER,
        Category::Read,
        "Draw the board as pictures you can look at (PNG, SVG) under <project>/output/board-rev-N: copper, zone fills, pads with numbers, vias, holes, silkscreen, part names, keep-outs, board edge, unrouted connections, rulers in board mm, scale bar and colour key. Open the PNG after placement (parts off the board, overlaps, long or crossing unrouted lines) and again after routing (what is still unrouted, detours, broken pours). The picture shows the board; parts that are not placed yet are listed in unplaced, by sheet. Use region, nets or layers to look closer. Returns the file paths, the board's bounding box and per view the track, via, zone, hole and unrouted counts. Bottom views are mirrored: seen from below. Does not change the design and is not a check: run DRC as well.",
        props(
            json!({
                "view": {"type": "string", "description": "top, bottom, all (every copper layer through the board), layers (one picture per layer), or one layer: layer:F.Cu, layer:In1.Cu, layer:B.Cu, layer:F.Silkscreen, layer:B.Silkscreen, layer:F.Mask, layer:B.Mask, layer:drills, layer:outline. Default: top, bottom and all"},
                "layers": {"type": "array", "items": {"type": "string"}, "description": "instead of view: one picture for each of these layers, by name, such as F.Cu, In2.Cu, B.Cu"},
                "region": region_schema(),
                "nets": {"type": "array", "items": {"type": "string"}, "description": "crop to the copper of these nets and highlight them"},
                "include_unplaced": {"type": "boolean", "description": "widen the picture to the parts parked beside the board (default false)"},
                "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "png"]}, "description": "default: both"},
                "highlight_nets": {"type": "array", "items": {"type": "string"}, "description": "net names to draw in magenta with all other copper faded"},
                "show_ratsnest": {"type": "boolean", "description": "draw unrouted connections as dashed yellow lines (default true)"},
                "show_drc": {"type": "boolean", "description": "run DRC and mark each finding that has a location with its number and rule (default false)"},
                "png_size": png_size_schema(),
            }),
            &[],
        ),
    )
}

fn region_schema() -> Value {
    let corner = json!({
        "type": "object",
        "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}},
        "required": ["x", "y"],
        "additionalProperties": false,
    });
    json!({
        "type": "object",
        "properties": {"min": corner, "max": corner},
        "required": ["min", "max"],
        "additionalProperties": false,
        "description": "crop to this part of the board: its lower left (min) and upper right (max) corner in nm, y up",
    })
}

fn invalid(msg: impl Into<String>) -> Fail {
    fail(ErrorCode::InvalidArguments, msg)
}

fn flag(args: &Value, name: &str, default: bool) -> Result<bool, Fail> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(invalid(format!("{name} must be true or false"))),
    }
}

fn views(p: &Project, args: &Value) -> Result<Vec<View>, Fail> {
    if let Some(list) = args.get("layers").filter(|v| !v.is_null()) {
        let list = list.as_array().filter(|l| !l.is_empty());
        let list = list.ok_or_else(|| invalid("layers must be a list of layer names"))?;
        if args.get("view").is_some_and(|v| !v.is_null()) {
            return Err(invalid("give view or layers, not both"));
        }
        let mut out = vec![];
        for name in list {
            let name = name
                .as_str()
                .ok_or_else(|| invalid("layers must be a list of layer names"))?;
            let name = name.trim_start_matches("layer:");
            out.extend(views(p, &json!({"view": format!("layer:{name}")}))?);
        }
        return Ok(out);
    }
    let name = match args.get("view") {
        None | Some(Value::Null) => return Ok(vec![View::Top, View::Bottom, View::All]),
        Some(Value::String(s)) => s,
        Some(_) => return Err(invalid("view must be a string")),
    };
    let stackup = &p.pcb.board.stackup;
    let layers = View::layers(stackup);
    if name.trim().eq_ignore_ascii_case("layers") {
        return Ok(layers);
    }
    match View::parse(name, stackup) {
        Some(v) => Ok(vec![v]),
        None => {
            let mut known = vec!["top".to_string(), "bottom".into(), "all".into()];
            known.push("layers".into());
            known.extend(layers.into_iter().map(View::name));
            Err(Fail(
                ErrorCode::NotFound,
                format!("this board has no view '{name}'"),
                json!({"views": known}),
            ))
        }
    }
}

/// The nets named in `field`; an unknown name is refused rather than silently not shown.
fn net_list(p: &Project, args: &Value, field: &str) -> Result<BTreeSet<String>, Fail> {
    let list = match args.get(field) {
        None | Some(Value::Null) => return Ok(BTreeSet::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(invalid(format!("{field} must be a list of net names"))),
    };
    let pcb = &p.pcb;
    let mut known: BTreeSet<&str> = BTreeSet::new();
    for fp in pcb.footprints.values() {
        known.extend(fp.pad_nets.values().map(String::as_str));
    }
    known.extend(pcb.tracks.values().map(|t| t.net.as_str()));
    known.extend(pcb.vias.values().map(|v| v.net.as_str()));
    known.extend(pcb.zones.values().map(|z| z.net.as_str()));
    known.remove("");
    let mut out = BTreeSet::new();
    for net in list {
        let Some(net) = net.as_str() else {
            return Err(invalid(format!("{field} must be a list of net names")));
        };
        if !known.contains(net) {
            return Err(Fail(
                ErrorCode::NotFound,
                format!("no net '{net}' on the board"),
                json!({"nets": known}),
            ));
        }
        out.insert(net.to_string());
    }
    Ok(out)
}

/// Margin around the copper of the nets a picture is cropped to.
const AROUND_NETS: i64 = 2_000_000;

/// The part of the board to draw, when the caller asks for one.
fn region(
    args: &Value,
    geo: &BoardGeometry,
    nets: &BTreeSet<String>,
    waiting: &BTreeSet<Id>,
) -> Result<Option<Rect>, Fail> {
    if let Some(v) = args.get("region").filter(|v| !v.is_null()) {
        let r: Rect = serde_json::from_value(v.clone())
            .map_err(|e| invalid(format!("region needs min and max with x and y in nm: {e}")))?;
        if r.min.x >= r.max.x || r.min.y >= r.max.y {
            return Err(invalid(
                "region: min is the lower left corner and max the upper right one, y up",
            ));
        }
        return Ok(Some(r));
    }
    if nets.is_empty() {
        return Ok(None);
    }
    let own = geo.copper.iter().filter(|i| nets.contains(&i.net));
    let own = own.filter(|i| !waiting.contains(&i.object_id));
    let around = own.map(|i| i.shape.bbox()).reduce(|a, b| a.union(&b));
    match around {
        Some(r) => Ok(Some(r.inflate(AROUND_NETS))),
        None => Err(fail(
            ErrorCode::Precondition,
            "none of these nets has a pad or copper on the board yet: place their parts first",
        )),
    }
}

/// The parts that are not on the board yet, by sheet.
pub(crate) fn unplaced_json(p: &Project) -> Value {
    let sheets = p.unplaced_by_sheet();
    let count: usize = sheets.iter().map(|(_, parts)| parts.len()).sum();
    let rows: Vec<Value> = sheets
        .iter()
        .map(|(sheet, parts)| json!({"sheet": sheet, "count": parts.len(), "parts": parts}))
        .collect();
    json!({"count": count, "by_sheet": rows})
}

/// `render_board`. `dir` and `proposal` are as for `eyes::render`.
pub(crate) fn render(
    p: &Project,
    dir: Option<&Path>,
    proposal: Option<&str>,
    args: &Value,
) -> Result<Value, Fail> {
    let out = output_dir(p, dir, "board", proposal)?;
    let views = views(p, args)?;
    let formats = formats(args, &["svg", "png"], &["svg", "png"])?;
    let size = png_size(args)?;
    let geo = BoardGeometry::build(p);
    let rats = geo.connectivity();
    let nets = net_list(p, args, "nets")?;
    let mut lit = net_list(p, args, "highlight_nets")?;
    lit.extend(nets.iter().cloned());
    let mut options = Options {
        highlight: lit,
        ratsnest: flag(args, "show_ratsnest", true)?,
        markers: vec![],
        region: region(args, &geo, &nets, &p.unplaced())?,
        include_unplaced: flag(args, "include_unplaced", false)?,
    };
    let mut drc_result = Value::Null;
    if flag(args, "show_drc", false)? {
        let report = memo::result("drc", "", p, || drc::run_with(p, &geo));
        let mut listed = vec![];
        let mut unplaced = vec![];
        for f in &report.findings {
            let mut entry = json!({
                "id": f.id, "rule_id": f.rule_id, "severity": f.severity,
                "message": f.message, "location": f.location,
            });
            let Some(at) = f.location else {
                unplaced.push(entry);
                continue;
            };
            let number = options.markers.len() + 1;
            entry["marker"] = json!(number);
            listed.push(entry);
            options.markers.push(Marker {
                id: f.id.clone(),
                label: format!("{number} {}", f.rule_id),
                at,
                error: f.severity == Severity::Error,
            });
        }
        drc_result = json!({
            "marked": listed,
            "without_location": unplaced,
            "not_implemented": report.not_implemented,
            "note": "drawn for orientation, not stored as evidence: run_check drc is the check",
        });
    }
    let mut files: Vec<(std::path::PathBuf, Vec<u8>)> = vec![];
    let mut shown = vec![];
    let stem = eak_manufacturing::file_stem(p);
    for view in views {
        let drawn = board_render::render(p, &geo, &rats, view, &options)
            .map_err(|e| fail(ErrorCode::Precondition, e))?;
        let name = view.name();
        // A detail does not replace the picture of the whole board.
        let detail = if options.region.is_some() {
            "-detail"
        } else {
            ""
        };
        let part = name.replace([':', '.'], "-") + detail;
        let mut written = vec![];
        for format in &formats {
            let path = out.join(format!("{stem}-{part}.{format}"));
            let mut entry = json!({"format": format, "path": path});
            let bytes = if *format == "png" {
                let png =
                    picture::png(&drawn.picture, size).map_err(|e| fail(ErrorCode::Internal, e))?;
                entry["width_px"] = json!(png.width);
                entry["height_px"] = json!(png.height);
                entry["pad_numbers_too_small"] = json!(png.omitted_text);
                png.bytes
            } else {
                let title = format!("{} board, revision {}, {name}", p.name, p.revision);
                picture::svg(&drawn.picture, &title).into_bytes()
            };
            entry["bytes"] = json!(bytes.len());
            written.push(entry);
            files.push((path, bytes));
        }
        shown.push(json!({
            "view": name,
            "mirrored": view.mirrored(),
            "stats": drawn.stats,
            "files": written,
        }));
    }
    std::fs::create_dir_all(&out).map_err(storage)?;
    for (path, bytes) in &files {
        store::atomic_write(path, bytes).map_err(storage)?;
    }
    Ok(json!({
        "revision": p.revision,
        "out_dir": out,
        "views": shown,
        "board_bbox": Rect::from_points(&geo.outline),
        "drawn_bbox": board_render::frame(p, &geo, &options),
        "unplaced": unplaced_json(p),
        "drc": drc_result,
        "units": UNITS,
        "axes": "board x right, y up; a mirrored view is seen from below, so its x runs left; the rulers show board millimetres",
        "next": "open the pictures and look: parts off the board or overlapping, crossing or long unrouted lines, detours; then fix, render again and run_check drc",
    }))
}
