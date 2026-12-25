//! Eyes for agents (ADR-0073): render the schematic to files an agent can open, and measure how
//! readable it is. Neither tool changes the design.
//!
//! * `render_schematic` writes SVG and PDF files of one sheet or all sheets into
//!   `<project>/output/schematic-rev-N/` and returns the paths, page sizes and the bounding box
//!   of every symbol, label and bus.
//! * `schematic_readability` runs `eak_validation::readability` (SCH-001..SCH-015).
//!
//! There is no PNG output: no crate in the dependency tree rasterises SVG. There is no board
//! render either: the board is drawn only by the desktop canvas (TypeScript).

use crate::tools::{fail, props, str_schema, Category, ErrorCode, Fail, UNITS};
use eak_core::{Id, Project, Rect};
use eak_engineering::schematic_draw::{border, title_block, title_rows, Bounds};
use eak_manufacturing::schematic_doc::{self, Page, TitleBlock};
use eak_runtime::{store, Engine};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const RENDER: &str = "render_schematic";
pub const READABILITY: &str = "schematic_readability";

pub fn tool_specs() -> Vec<(&'static str, Category, &'static str, Value)> {
    let sheet = || str_schema("sheet id, name or 1-based number; default: every sheet");
    vec![
        (
            RENDER,
            Category::Read,
            "Draw the schematic as an engineer sees it (symbol graphics, pins with names and numbers, power ports, labels, buses, wires, border and title block) into SVG (one file per sheet) and PDF files under <project>/output/schematic-rev-N. Returns the file paths, each sheet's size, frame, title block and the bounding box of every symbol, label and bus, and which objects lie outside the page. Look at the result after each sheet. Does not change the design. No PNG and no board render.",
            props(
                json!({
                    "sheet": sheet(),
                    "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "pdf"]}, "description": "default: both"},
                }),
                &[],
            ),
        ),
        (
            READABILITY,
            Category::Validation,
            "Geometric neatness of the schematic: objects off the sheet, off-grid parts, overlapping bodies, wires through symbols, crossings, slanted wires, overprinted text, stacked labels, label-only connectivity, floating parts, distant decoupling, wrong-way power ports, crowded sheets. Typed findings SCH-001..SCH-015 with severity, objects, location and fix, metrics per sheet, a 0-100 score and `neat` (true only when every rule was evaluated and reported no warning or error). Says nothing about electrical correctness: run ERC for that. A run over every sheet is stored as evidence.",
            props(json!({"sheet": sheet()}), &[]),
        ),
    ]
}

/// The sheet the call names, `None` for all of them.
fn sheet_arg(p: &Project, args: &Value) -> Result<Option<Id>, Fail> {
    let want = match args.get("sheet") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => {
            let msg = "sheet must be a sheet id, name or 1-based number";
            return Err(fail(ErrorCode::InvalidArguments, msg));
        }
    };
    let sheets = p.sheets_in_order();
    if let Some(s) = sheets.iter().find(|s| s.id == want) {
        return Ok(Some(s.id.clone()));
    }
    let named: Vec<_> = sheets
        .iter()
        .filter(|s| s.name.trim().eq_ignore_ascii_case(&want))
        .collect();
    match named[..] {
        [s] => return Ok(Some(s.id.clone())),
        [] => {}
        _ => {
            let msg = format!("{} sheets are named '{want}'; use an id", named.len());
            return Err(fail(ErrorCode::InvalidArguments, msg));
        }
    }
    let number = want.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    match number.and_then(|i| sheets.get(i)) {
        Some(s) => Ok(Some(s.id.clone())),
        None => {
            let known: Vec<_> = sheets
                .iter()
                .enumerate()
                .map(|(i, s)| json!({"number": i + 1, "id": s.id, "name": s.name}))
                .collect();
            Err(Fail(
                ErrorCode::NotFound,
                format!("no sheet '{want}'"),
                json!({"sheets": known}),
            ))
        }
    }
}

/// `render_schematic`. `dir` is the project folder; `proposal` names the proposal whose copy of
/// the project `p` is, so its render never replaces the project's own.
pub(crate) fn render(
    p: &Project,
    dir: Option<&Path>,
    proposal: Option<&str>,
    args: &Value,
) -> Result<Value, Fail> {
    let dir = dir.ok_or_else(|| {
        let msg = "a render needs a saved project folder";
        fail(ErrorCode::Precondition, msg)
    })?;
    let only = sheet_arg(p, args)?;
    let (svg, pdf) = formats(args)?;
    let tb = TitleBlock {
        project: p.name.clone(),
        revision: p.revision,
        date: eak_manufacturing::bom_config::utc_date(store::now_ms() as u64 / 1000),
        status: "DRAFT - NOT FOR FABRICATION".into(),
        input_sha256: eak_validation::report::project_hash(p),
    };
    let mut pages = schematic_doc::pages(p, &tb);
    if let Some(id) = &only {
        pages.retain(|page| page.sheet_id == *id);
    }
    let mut folder = format!("schematic-rev-{}", p.revision);
    if let Some(id) = proposal {
        folder.push_str(&format!("-{id}"));
    }
    let out = dir.join("output").join(folder);
    let title = format!("{} schematic, revision {}", p.name, p.revision);
    let stem = eak_manufacturing::file_stem(p);
    let mut files: Vec<(Value, String, Vec<u8>)> = vec![];
    if svg {
        for page in &pages {
            let text = schematic_doc::svg(page, &format!("{title}, {}", page.sheet));
            let name = format!("{stem}-sheet-{}.svg", page.number);
            files.push((json!(page.sheet_id), name, text.into_bytes()));
        }
    }
    if pdf {
        let name = match &pages[..] {
            [page] if only.is_some() => format!("{stem}-sheet-{}.pdf", page.number),
            _ => format!("{stem}-schematic.pdf"),
        };
        files.push((json!(only), name, schematic_doc::pdf(&pages, &title)));
    }
    let storage = |e: std::io::Error| fail(ErrorCode::Storage, e.to_string());
    std::fs::create_dir_all(&out).map_err(storage)?;
    let mut written = vec![];
    for (sheet_id, name, bytes) in &files {
        let path = out.join(name);
        store::atomic_write(&path, bytes).map_err(storage)?;
        let format = if name.ends_with(".pdf") { "pdf" } else { "svg" };
        written.push(json!({
            "format": format, "path": path, "sheet_id": sheet_id, "bytes": bytes.len(),
        }));
    }
    let sheets: Vec<Value> = pages.iter().map(|page| describe(p, page)).collect();
    Ok(json!({
        "revision": p.revision,
        "out_dir": out,
        "files": written,
        "sheets": sheets,
        "units": UNITS,
        "axes": "x right, y up, origin at the sheet's lower-left corner; an SVG's y runs down (svg_y = height - y)",
        "not_available": {
            "png": "EAK has no SVG rasteriser; open the SVG or the PDF",
            "board": "the board is drawn only by the desktop app",
        },
        "next": "look at each sheet, then run schematic_readability and fix what it reports",
    }))
}

/// (svg, pdf) from the `formats` argument.
fn formats(args: &Value) -> Result<(bool, bool), Fail> {
    let list = match args.get("formats") {
        None | Some(Value::Null) => return Ok((true, true)),
        Some(Value::Array(a)) if !a.is_empty() => a,
        Some(_) => {
            let msg = "formats must be a non-empty list of svg and pdf";
            return Err(fail(ErrorCode::InvalidArguments, msg));
        }
    };
    if let Some(bad) = list.iter().find(|f| **f != "svg" && **f != "pdf") {
        let msg = format!("format must be svg or pdf, got {bad}");
        return Err(fail(ErrorCode::InvalidArguments, msg));
    }
    let has = |name: &str| list.iter().any(|f| *f == name);
    Ok((has("svg"), has("pdf")))
}

/// Size, frame and object bounding boxes of one rendered page (nanometres).
fn describe(p: &Project, page: &Page) -> Value {
    let sch = &p.schematic;
    let mut boxes: BTreeMap<&Id, Bounds> = BTreeMap::new();
    for d in &page.items {
        if let Some(id) = &d.object {
            let b = d.shape.bounds();
            boxes.entry(id).and_modify(|x| *x = x.union(b)).or_insert(b);
        }
    }
    let size = (page.width, page.height);
    let whole = Bounds::new(0.0, 0.0, size.0, size.1);
    let outside: Vec<&Id> = boxes
        .iter()
        .filter(|(_, b)| !b.inside(&whole))
        .map(|(id, _)| *id)
        .collect();
    let objects: Vec<Value> = boxes
        .iter()
        .filter_map(|(id, b)| {
            let (kind, name) = if let Some(s) = sch.symbols.get(*id) {
                ("symbol", &s.refdes)
            } else if let Some(l) = sch.labels.get(*id) {
                ("label", &l.name)
            } else {
                ("bus", &sch.buses.get(*id)?.name)
            };
            Some(json!({"id": id, "kind": kind, "name": name, "bbox": b.to_rect()}))
        })
        .collect();
    let format = sch
        .sheets
        .get(&page.sheet_id)
        .and_then(|s| s.format.as_ref());
    let (block, _) = title_block(size, title_rows(format).len());
    let content: Option<Rect> = boxes
        .values()
        .copied()
        .reduce(Bounds::union)
        .map(Bounds::to_rect);
    let page_rect = whole.to_rect();
    json!({
        "sheet_id": page.sheet_id,
        "name": page.sheet,
        "number": page.number,
        "count": page.count,
        "width": page_rect.max.x,
        "height": page_rect.max.y,
        "border": border(size).to_rect(),
        "title_block": block.to_rect(),
        "content_bbox": content,
        "objects": objects,
        "outside_page": outside,
    })
}

/// `schematic_readability`. A run over every sheet is saved as evidence (`sch-rNNNNNN.json`); a
/// single sheet is not, because it does not speak for the revision.
pub(crate) fn readability(engine: &mut Engine, args: &Value) -> Result<Value, Fail> {
    let only = sheet_arg(engine.project(), args)?;
    let r = eak_validation::readability::run(engine.project(), only.as_deref());
    let internal = |e: serde_json::Error| fail(ErrorCode::Internal, e.to_string());
    let mut path = None;
    if only.is_none() && engine.dir().is_some() {
        let text = serde_json::to_string_pretty(&r).map_err(internal)?;
        let saved = engine.save_evidence("SCH", &text).ok_or_else(|| {
            let msg = "the readability report ran but its evidence could not be saved";
            fail(ErrorCode::Storage, msg)
        })?;
        path = Some(saved);
    }
    let mut v = serde_json::to_value(&r).map_err(internal)?;
    if let Some(m) = v.as_object_mut() {
        m.remove("rules");
        m.insert("rules_evaluated".into(), json!(r.report.rules.len()));
        m.insert("evidence_path".into(), json!(path));
        m.insert("units".into(), json!(UNITS));
    }
    Ok(v)
}
