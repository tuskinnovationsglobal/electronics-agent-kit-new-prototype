//! `render_board` (ADR-0085): draw the board to SVG and PNG files an agent can open, in
//! `<project>/output/board-rev-N/`. Does not change the design. The pictures come from
//! `eak_manufacturing::board_render`, which draws the geometry DRC checks.

use crate::eyes::{formats, output_dir, png_size, png_size_schema, storage};
use crate::tools::{fail, props, Category, ErrorCode, Fail, UNITS};
use eak_core::{Id, Point, Project, Rect};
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
        "Draw the board as pictures you can look at (PNG, SVG) under <project>/output/board-rev-N: copper, zone fills (a zone without copper as a dashed outline, listed in unfilled_zones), pads with numbers, vias, holes, silkscreen, part names, keep-outs, board edge, unrouted connections, rulers in board mm, scale bar and colour key. Open the PNG after placement (overlaps, long or crossing unrouted lines) and after routing (unrouted, detours, broken pours). Parts not placed yet are left out and listed in unplaced, by sheet. Returns the file paths, the board's bounding box and per view the track, via, zone, hole and unrouted counts. Bottom views are mirrored: seen from below. Not a check: run DRC as well.",
        props(
            json!({
                "view": {"type": "string", "description": "top, bottom, all (every copper layer through the board), layers (one picture per layer), or layer:NAME with F.Cu, In1.Cu, B.Cu, F.Silkscreen, B.Silkscreen, F.Mask, B.Mask, drills or outline. Several: separate with commas. Default: top, bottom and all"},
                "region": {"type": ["array", "object"], "items": {"type": "integer"}, "description": "crop to [x0, y0, x1, y1] in nm, y up"},
                "nets": {"type": "array", "items": {"type": "string"}, "description": "crop to these nets and highlight them"},
                "include_unplaced": {"type": "boolean", "description": "show the parts parked beside the board too"},
                "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "png"]}, "description": "default: both"},
                "highlight_nets": {"type": "array", "items": {"type": "string"}, "description": "nets drawn in magenta, all other copper faded"},
                "show_ratsnest": {"type": "boolean", "description": "unrouted connections as dashed yellow lines (default true)"},
                "show_drc": {"type": "boolean", "description": "run DRC and mark its findings with number and rule (default false)"},
                "png_size": png_size_schema(),
            }),
            &[],
        ),
    )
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
    let names = match args.get("view") {
        None | Some(Value::Null) => return Ok(vec![View::Top, View::Bottom, View::All]),
        Some(Value::String(s)) => s,
        Some(_) => return Err(invalid("view must be a string")),
    };
    let mut out: Vec<View> = vec![];
    for name in names.split(',') {
        for view in views_named(p, name.trim())? {
            if !out.contains(&view) {
                out.push(view);
            }
        }
    }
    Ok(out)
}

fn views_named(p: &Project, name: &str) -> Result<Vec<View>, Fail> {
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
        // The corners as four numbers, or as `min` and `max` like the region of `run_check`.
        let four = serde_json::from_value::<[i64; 4]>(v.clone()).ok();
        let four = four.map(|[x0, y0, x1, y1]| [Point::new(x0, y0), Point::new(x1, y1)]);
        let named = || serde_json::from_value::<Rect>(v.clone()).ok();
        return match four.or_else(|| named().map(|r| [r.min, r.max])) {
            Some([a, b]) if a.x != b.x && a.y != b.y => Ok(Rect::from_points(&[a, b])),
            _ => Err(invalid(
                "region is [x0, y0, x1, y1]: opposite corners in nm",
            )),
        };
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

/// The zones that are declared and have no copper.
fn unfilled_json(p: &Project, geo: &BoardGeometry) -> Vec<Value> {
    let rows = board_render::unfilled(p, geo).into_iter();
    rows.map(|(z, why)| json!({"zone_id": z.id, "net": z.net, "layer": z.layer.name(), "why": why}))
        .collect()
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
        "unfilled_zones": unfilled_json(p, &geo),
        "drc": drc_result,
        "units": UNITS,
        "axes": "board x right, y up; a mirrored view is seen from below, so its x runs left; the rulers show board millimetres",
        "next": "open the pictures and look: parts off the board or overlapping, crossing or long unrouted lines, detours; then fix, render again and run_check drc",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::CallContext;
    use crate::tools::handle;
    use eak_core::{CopperLayer, FootprintInstance, Rotation, Side, Zone};
    use eak_runtime::Engine;

    /// A saved project: two resistors on a 40 x 20 mm board and one beside it.
    struct Bench {
        root: std::path::PathBuf,
        e: Engine,
        ctx: CallContext,
    }

    impl Bench {
        fn new(edit: impl FnOnce(&mut Project)) -> Bench {
            let id = uuid::Uuid::new_v4().simple();
            let root = std::env::temp_dir().join(format!("eak-board-eyes-{id}"));
            let dir = root.join("b.eak");
            let mut p = Engine::create(&dir, "Eyes").unwrap().project().clone();
            let corners = [(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (0.0, 20.0)];
            p.pcb.board.outline = corners.map(|(x, y)| Point::mm(x, y)).to_vec();
            let sheet = p.schematic.sheets.keys().next().unwrap().clone();
            let def = eak_core::builtin::get("R_0603").unwrap();
            p.library.insert(def.id.clone(), def.clone());
            for (refdes, x, net) in [
                ("R1", 8.0, "NEAR"),
                ("R2", 32.0, "FAR"),
                ("R3", -30.0, "OFF"),
            ] {
                let part = FootprintInstance {
                    id: refdes.into(),
                    symbol_id: format!("sym-{refdes}"),
                    component_id: def.id.clone(),
                    refdes: refdes.into(),
                    position: Point::mm(x, 10.0),
                    rotation: Rotation::R0,
                    side: Side::Top,
                    pad_nets: [("1".to_string(), net.to_string())].into(),
                    locked: false,
                };
                let symbol = json!({"id": part.symbol_id, "sheet_id": sheet, "component_id": def.id,
                                    "refdes": refdes, "value": "", "rotation": "R0", "mirror": false,
                                    "position": Point::mm(100.0 + x, 100.0)});
                let symbol = serde_json::from_value(symbol).unwrap();
                p.schematic.symbols.insert(part.symbol_id.clone(), symbol);
                p.pcb.footprints.insert(part.id.clone(), part);
            }
            edit(&mut p);
            store::write_project(&dir, &p).unwrap();
            let mut ctx = CallContext::from_env();
            ctx.project = Default::default();
            let e = Engine::open(&dir, true).unwrap();
            Bench { root, e, ctx }
        }

        /// The answer to a call as an agent sends it.
        fn call(&mut self, args: Value) -> Value {
            handle(&mut self.e, &self.ctx, "direct", RENDER, &args)
        }

        /// The result and the SVG of its first view.
        fn draw(&mut self, mut args: Value) -> (Value, String) {
            args["view"] = json!("top");
            args["formats"] = json!(["svg"]);
            let r = self.call(args);
            assert_eq!(r["ok"], true, "{r}");
            let path = r["result"]["views"][0]["files"][0]["path"]
                .as_str()
                .unwrap();
            (r["result"].clone(), std::fs::read_to_string(path).unwrap())
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn draws(svg: &str, id: &str) -> bool {
        svg.contains(&format!("data-id=\"{id}\""))
    }

    fn box_mm(v: &Value) -> [i64; 4] {
        [
            &v["min"]["x"],
            &v["min"]["y"],
            &v["max"]["x"],
            &v["max"]["y"],
        ]
        .map(|x| x.as_i64().unwrap() / 1_000_000)
    }

    #[test]
    fn the_region_argument_crops_the_picture() {
        let mut b = Bench::new(|_| {});
        let (whole, svg) = b.draw(json!({}));
        assert_eq!(box_mm(&whole["drawn_bbox"]), [0, 0, 40, 20]);
        assert!(draws(&svg, "R1") && draws(&svg, "R2"));
        let four = json!([2_000_000, 4_000_000, 14_000_000, 16_000_000]);
        let corners = json!({"min": {"x": 2_000_000, "y": 4_000_000},
                             "max": {"x": 14_000_000, "y": 16_000_000}});
        for region in [four, corners] {
            let (r, svg) = b.draw(json!({"region": region}));
            assert_eq!(box_mm(&r["drawn_bbox"]), [2, 4, 14, 16], "{r}");
            assert!(draws(&svg, "R1") && !draws(&svg, "R2"), "{r}");
            let path = r["views"][0]["files"][0]["path"].as_str().unwrap();
            assert!(
                path.contains("-detail"),
                "the whole board keeps its file: {path}"
            );
        }
        for wrong in [
            json!([0, 0, 0, 5]),
            json!({"min": {"x": 0, "y": 0}}),
            json!([1, 2]),
        ] {
            let r = b.call(json!({"region": wrong}));
            assert_eq!(r["error"]["code"], "invalid_arguments", "{r}");
        }
    }

    #[test]
    fn the_nets_argument_crops_to_the_nets() {
        let mut b = Bench::new(|_| {});
        let (r, svg) = b.draw(json!({"nets": ["FAR"]}));
        let [x0, _, x1, _] = box_mm(&r["drawn_bbox"]);
        assert!(x0 > 20 && x1 < 40, "{r}");
        assert!(draws(&svg, "R2") && !draws(&svg, "R1"));
        // A region wins over the crop, and the nets stay highlighted.
        let (r, _) = b.draw(json!({"nets": ["FAR"], "region": [0, 0, 40_000_000, 20_000_000]}));
        assert_eq!(box_mm(&r["drawn_bbox"]), [0, 0, 40, 20]);
        let r = b.call(json!({"nets": ["NOPE"]}));
        assert_eq!(r["error"]["code"], "not_found", "{r}");
        // Its only pad waits beside the board.
        let r = b.call(json!({"nets": ["OFF"]}));
        assert_eq!(r["error"]["code"], "precondition", "{r}");
    }

    #[test]
    fn include_unplaced_shows_the_parts_beside_the_board() {
        let mut b = Bench::new(|_| {});
        let (r, svg) = b.draw(json!({"include_unplaced": false}));
        assert!(!draws(&svg, "R3"));
        assert_eq!(r["unplaced"]["count"], 1, "{r}");
        let (r, svg) = b.draw(json!({"include_unplaced": true}));
        assert!(draws(&svg, "R3"));
        assert!(box_mm(&r["drawn_bbox"])[0] <= -30, "{r}");
        // It is still not placed.
        assert_eq!(r["unplaced"]["count"], 1, "{r}");
        let r = b.call(json!({"include_unplaced": "yes"}));
        assert_eq!(r["error"]["code"], "invalid_arguments", "{r}");
    }

    /// Regression: a zone without copper was missing from the picture, and nothing said so.
    #[test]
    fn a_zone_without_copper_is_drawn_as_an_outline_and_listed() {
        let mut b = Bench::new(|p| {
            for (id, net, x0) in [("filled", "NEAR", 2.0), ("empty", "NOWHERE", 20.0)] {
                let corners = [(x0, 2.0), (x0 + 14.0, 2.0), (x0 + 14.0, 18.0), (x0, 18.0)];
                let zone = Zone {
                    id: id.into(),
                    layer: CopperLayer::Top,
                    net: net.into(),
                    outline: corners.map(|(x, y)| Point::mm(x, y)).to_vec(),
                    clearance: 200_000,
                };
                p.pcb.zones.insert(id.into(), zone);
            }
        });
        let (r, svg) = b.draw(json!({}));
        assert!(draws(&svg, "filled") && draws(&svg, "empty"));
        assert_eq!(svg.matches("zone-unfilled").count(), 1);
        let listed = r["unfilled_zones"].as_array().unwrap();
        assert_eq!(listed.len(), 1, "{r}");
        assert_eq!(
            (&listed[0]["zone_id"], &listed[0]["net"]),
            (&json!("empty"), &json!("NOWHERE"))
        );
        assert!(
            listed[0]["why"].as_str().unwrap().contains("its net"),
            "{r}"
        );
    }
}
