//! Eyes for agents (ADR-0073): render the schematic to files an agent can open, and measure how
//! readable it is. Neither tool changes the design.
//!
//! * `render_schematic` writes SVG, PDF and PNG files of one sheet or all sheets into
//!   `<project>/output/schematic-rev-N/` and returns the paths, page sizes and the bounding box
//!   of every symbol, label and bus.
//! * `schematic_readability` runs `eak_validation::readability` (SCH-001..SCH-021).
//!
//! The board has its own tool in `board_eyes` (ADR-0085).

use crate::tools::{fail, props, str_schema, Category, ErrorCode, Fail, UNITS};
use eak_core::budget::{self, Stopped};
use eak_core::{Id, Project, Rect};
use eak_engineering::schematic_draw::{border, title_block, title_rows, Bounds};
use eak_manufacturing::picture;
use eak_manufacturing::schematic_doc::{self, Page, TitleBlock};
use eak_runtime::{store, Engine};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const RENDER: &str = "render_schematic";
pub const READABILITY: &str = "schematic_readability";

/// Whether `tool` draws the design into files.
pub(crate) fn draws(tool: &str) -> bool {
    tool == RENDER || tool == crate::board_eyes::RENDER
}

/// Run a drawing tool. `dir` is the project folder; `proposal` names the proposal whose copy of
/// the project `p` is, so its render never replaces the project's own.
pub(crate) fn draw(
    tool: &str,
    p: &Project,
    dir: Option<&Path>,
    proposal: Option<&str>,
    args: &Value,
) -> Result<Value, Fail> {
    if tool == RENDER {
        render(p, dir, proposal, args)
    } else {
        crate::board_eyes::render(p, dir, proposal, args)
    }
}

pub fn tool_specs() -> Vec<(&'static str, Category, &'static str, Value)> {
    let sheet = || str_schema("sheet id, name or 1-based number; default: every sheet");
    vec![
        (
            RENDER,
            Category::Read,
            "Draw the schematic as an engineer sees it (symbol graphics, pins with names and numbers, power ports, labels, buses, wires, border and title block) into SVG and PNG (one file per sheet) and PDF files under <project>/output/schematic-rev-N. Returns the file paths, each sheet's size, frame, title block and the bounding box of every symbol, label and bus, and which objects lie outside the page. Look at the result after each sheet: ask for \"png\" if you read images. Does not change the design. For the board use render_board.",
            props(
                json!({
                    "sheet": sheet(),
                    "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "pdf", "png"]}, "description": "default: svg and pdf"},
                    "png_size": png_size_schema(),
                }),
                &[],
            ),
        ),
        (
            READABILITY,
            Category::Validation,
            "Geometric neatness of the schematic: objects off the sheet, off-grid parts, overlapping bodies, wires through symbols, crossings, slanted wires, overprinted text, stacked labels, label-only connectivity, floating parts, distant decoupling, wrong-way power ports, crowded, lopsided or untitled sheets, ragged rows, detours, pins or ports touching another net. Typed findings SCH-001..SCH-021 with severity, objects, location and fix, metrics per sheet, a 0-100 score and `neat` (true only when every rule was evaluated and reported no warning or error). Says nothing about electrical correctness: run ERC for that. A run over every sheet is stored as evidence.",
            props(json!({"sheet": sheet()}), &[]),
        ),
        crate::board_eyes::tool_spec(),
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

/// `<project>/output/<what>-rev-N`, with the proposal's id added for a proposal's copy.
pub(crate) fn output_dir(
    p: &Project,
    dir: Option<&Path>,
    what: &str,
    proposal: Option<&str>,
) -> Result<PathBuf, Fail> {
    let dir = dir.ok_or_else(|| {
        let msg = "a render needs a saved project folder";
        fail(ErrorCode::Precondition, msg)
    })?;
    let mut folder = format!("{what}-rev-{}", p.revision);
    if let Some(id) = proposal {
        folder.push_str(&format!("-{id}"));
    }
    Ok(dir.join("output").join(folder))
}

pub(crate) fn storage(e: std::io::Error) -> Fail {
    fail(ErrorCode::Storage, e.to_string())
}

pub(crate) fn png_size_schema() -> Value {
    let (min, max) = picture::LONG_SIDE_RANGE.into_inner();
    let default = picture::DEFAULT_LONG_SIDE;
    json!({
        "type": "integer", "minimum": min, "maximum": max,
        "description": format!("pixels on the long side of a PNG, {min} to {max}; default {default}"),
    })
}

/// The `png_size` argument.
pub(crate) fn png_size(args: &Value) -> Result<u32, Fail> {
    let v = match args.get("png_size") {
        None | Some(Value::Null) => return Ok(picture::DEFAULT_LONG_SIDE),
        Some(v) => v,
    };
    let size = v.as_u64().and_then(|n| u32::try_from(n).ok());
    match size.filter(|n| picture::LONG_SIDE_RANGE.contains(n)) {
        Some(n) => Ok(n),
        None => {
            let (min, max) = picture::LONG_SIDE_RANGE.into_inner();
            let msg = format!("png_size must be a whole number from {min} to {max}, got {v}");
            Err(fail(ErrorCode::InvalidArguments, msg))
        }
    }
}

/// `render_schematic`.
fn render(
    p: &Project,
    dir: Option<&Path>,
    proposal: Option<&str>,
    args: &Value,
) -> Result<Value, Fail> {
    let out = output_dir(p, dir, "schematic", proposal)?;
    let only = sheet_arg(p, args)?;
    let formats = formats(args, &["svg", "pdf", "png"], &["svg", "pdf"])?;
    let size = png_size(args)?;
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
    let title = format!("{} schematic, revision {}", p.name, p.revision);
    let stem = eak_manufacturing::file_stem(p);
    let (pages, title) = (&pages[..], title.as_str());
    let mut files: Vec<Drawing> = vec![];
    if formats.contains(&"svg") {
        for page in pages {
            let named = move || format!("{title}, {}", page.sheet);
            files.push(Drawing {
                sheet_id: json!(page.sheet_id),
                name: format!("{stem}-sheet-{}.svg", page.number),
                make: Box::new(move || Ok(schematic_doc::svg(page, &named()).into_bytes())),
            });
        }
    }
    if formats.contains(&"png") {
        for page in pages {
            let png = move || picture::png(&picture::of_page(page), size);
            files.push(Drawing {
                sheet_id: json!(page.sheet_id),
                name: format!("{stem}-sheet-{}.png", page.number),
                make: Box::new(move || png().map(|p| p.bytes)),
            });
        }
    }
    if formats.contains(&"pdf") {
        let name = match pages {
            [page] if only.is_some() => format!("{stem}-sheet-{}.pdf", page.number),
            _ => format!("{stem}-schematic.pdf"),
        };
        files.push(Drawing {
            sheet_id: json!(only),
            name,
            make: Box::new(move || Ok(schematic_doc::pdf(pages, title))),
        });
    }
    let (written, cut) = write(&out, files)?;
    let sheets: Vec<Value> = pages.iter().map(|page| describe(p, page)).collect();
    let mut v = json!({
        "revision": p.revision,
        "out_dir": out,
        "files": written,
        "sheets": sheets,
        "units": UNITS,
        "axes": "x right, y up, origin at the sheet's lower-left corner; an SVG's y runs down (svg_y = height - y)",
        "next": "look at each sheet, then run schematic_readability and fix what it reports",
    });
    if let Some((why, missing)) = cut {
        let covered: Vec<&Value> = written.iter().map(|f| &f["path"]).collect();
        let limit = json!({
            "partial": true,
            "complete": false,
            "errors": null,
            "summary": format!("INCOMPLETE: {} of the files were not drawn", missing.len()),
            "stopped_by": crate::tools::stopped_by(why),
            "covered": covered,
            "not_covered": missing,
            "next": "call it again with a larger max_seconds, or for one sheet or format at a time",
        });
        crate::tools::add_fields(&mut v, limit);
    }
    Ok(v)
}

/// One file of a render, drawn when its turn comes.
struct Drawing<'a> {
    sheet_id: Value,
    name: String,
    make: Box<dyn Fn() -> Result<Vec<u8>, String> + 'a>,
}

/// Draw and write the files. At the time limit the finished ones stay, the one being drawn is not
/// written, and the answer has the reason with the names of all that are missing.
#[allow(clippy::type_complexity)]
fn write(
    out: &Path,
    files: Vec<Drawing>,
) -> Result<(Vec<Value>, Option<(Stopped, Vec<String>)>), Fail> {
    std::fs::create_dir_all(out).map_err(storage)?;
    let mut written = vec![];
    let mut cut: Option<(Stopped, Vec<String>)> = None;
    for Drawing {
        sheet_id,
        name,
        make,
    } in files
    {
        let made = budget::part(|| {
            budget::phase(&name);
            make()
        });
        let bytes = match made {
            Ok(bytes) => bytes.map_err(|e| fail(ErrorCode::Internal, e))?,
            Err(why) => {
                cut.get_or_insert((why, vec![])).1.push(name);
                continue;
            }
        };
        let path = out.join(&name);
        store::atomic_write(&path, &bytes).map_err(storage)?;
        let format = &name[name.len() - 3..];
        written.push(json!({
            "format": format, "path": path, "sheet_id": sheet_id, "bytes": bytes.len(),
        }));
    }
    Ok((written, cut))
}

/// The `formats` argument: some of the `known` ones, each once and in that order.
pub(crate) fn formats(
    args: &Value,
    known: &[&'static str],
    default: &[&'static str],
) -> Result<Vec<&'static str>, Fail> {
    let list = match args.get("formats") {
        None | Some(Value::Null) => return Ok(default.to_vec()),
        Some(Value::Array(a)) if !a.is_empty() => a,
        Some(_) => {
            let msg = format!("formats must be a non-empty list of {}", known.join(", "));
            return Err(fail(ErrorCode::InvalidArguments, msg));
        }
    };
    let is_known = |f: &Value| f.as_str().is_some_and(|f| known.contains(&f));
    if let Some(bad) = list.iter().find(|f| !is_known(f)) {
        let msg = format!("format must be one of {}, got {bad}", known.join(", "));
        return Err(fail(ErrorCode::InvalidArguments, msg));
    }
    let asked = |name: &&&'static str| list.iter().any(|f| f == **name);
    Ok(known.iter().filter(asked).copied().collect())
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

/// The call that comes next for a weak agent: lay out what no layout drew yet, else the fix of the
/// worst finding.
fn next_call(p: &Project, r: &eak_validation::readability::Readability) -> String {
    use eak_validation::{readability, Severity};
    if r.neat {
        return "neat: run render_schematic and look at the picture, then run_check {\"check\":\"erc\"}"
            .into();
    }
    let laid_out = |sheet: &Id| {
        let mut own = p.schematic.graphics.values();
        own.any(|g| g.sheet_id == *sheet && g.id.starts_with("frt_"))
    };
    let mut sheets = r.sheets.iter().map(|m| &m.sheet_id);
    let raw = sheets.find(|id| !laid_out(id) && !readability::run(p, Some(id)).neat);
    if let Some(id) = raw {
        return format!(
            "not neat: call LayoutSchematic {{\"sheet_id\":\"{id}\"}}, then schematic_readability again"
        );
    }
    let of = |s: Severity| r.report.findings.iter().find(move |f| f.severity == s);
    match of(Severity::Error).or(of(Severity::Warning)) {
        Some(f) => format!(
            "not neat: {} {}. {}",
            f.rule_id,
            f.message,
            f.suggested_fix.as_deref().unwrap_or_default()
        ),
        None => "nothing to judge yet: place and connect the parts first".into(),
    }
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
        m.insert("next".into(), json!(next_call(engine.project(), &r)));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR-0124: what was drawn before the stop stays, and the rest is named, never left out.
    #[test]
    fn a_render_that_is_stopped_keeps_its_finished_files_and_names_the_others() {
        let out = std::env::temp_dir().join(format!("eak-cut-{}", uuid::Uuid::new_v4().simple()));
        let limit = budget::Budget::new(None);
        let stop = &limit;
        let file = |name: &str, stops: bool| Drawing {
            sheet_id: json!("s1"),
            name: name.into(),
            make: Box::new(move || {
                if stops {
                    stop.cancel();
                    budget::checkpoint();
                }
                Ok(b"drawing".to_vec())
            }),
        };
        let files = vec![
            file("a.svg", false),
            file("b.svg", true),
            file("c.png", false),
        ];
        let r = budget::run(&limit, || write(&out, files));
        let Ok(Ok((written, Some((why, missing))))) = r else {
            panic!("the stop was not reported");
        };
        assert_eq!((written.len(), &written[0]["format"]), (1, &json!("svg")));
        assert_eq!(
            (why, missing),
            (Stopped::Cancelled, vec!["b.svg".into(), "c.png".into()])
        );
        assert!(out.join("a.svg").exists() && !out.join("b.svg").exists());
        let _ = std::fs::remove_dir_all(&out);
    }
}
