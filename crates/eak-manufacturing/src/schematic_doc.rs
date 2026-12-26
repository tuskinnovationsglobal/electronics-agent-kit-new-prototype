//! Schematic documents (gap #41): every sheet drawn once as a list of vector shapes, written as
//! SVG (one file per sheet) and as one PDF with a page per sheet. This is the SVG export
//! backend of AD-4: the on-screen editor uses the Canvas2D renderer, documents use this.
//!
//! The sheet's objects come from `eak_engineering::schematic_draw` (library symbol graphics, pin
//! names and numbers, power ports, off-page labels, buses, sheet graphics; ADR-0073), which the
//! readability report measures too. This module adds the page: the border, reference zones and
//! title block of the sheet's drawing format, and the SVG and PDF writers.
//!
//! Each page carries a title block with the project name, sheet, revision, date, package
//! status (DRAFT unless the release gate passed) and the EAK-IR hash it was drawn from; the
//! fields a sheet's own format declares come first. In the SVG every element has its role as
//! `class` and the EAK-IR id of its object as `data-id`. Pages are black on white. The PDF uses
//! the standard Helvetica fonts (not embedded) and needs no dependency; characters outside
//! Latin-1 have no glyph there and print as `?` (an ohm sign prints as `Ohm`).

use eak_core::{LineStyle, Project, Sheet};
use eak_engineering::schematic_draw as draw;
pub use eak_engineering::schematic_draw::{Anchor, Bounds, Drawn, Pen, Role, Shape};

/// Title-block fields shared by every page of one export.
#[derive(Debug, Clone, PartialEq)]
pub struct TitleBlock {
    pub project: String,
    pub revision: u64,
    /// `YYYY-MM-DD` (UTC).
    pub date: String,
    /// Status label, for example "DRAFT - NOT FOR FABRICATION".
    pub status: String,
    pub input_sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// EAK-IR id of the sheet; empty for the single page of a project without sheets.
    pub sheet_id: String,
    pub sheet: String,
    /// 1-based position in the sheet order, and the number of sheets.
    pub number: usize,
    pub count: usize,
    pub width: f64,
    pub height: f64,
    /// Everything on the page in drawing order: the sheet's objects, then the frame.
    pub items: Vec<Drawn>,
}

impl Page {
    /// Every text string drawn on the page (used by tests and checks).
    pub fn texts(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|d| match &d.shape {
                Shape::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// One page per schematic sheet (a single A4 page when the project has no sheet).
pub fn pages(p: &Project, tb: &TitleBlock) -> Vec<Page> {
    let sheets = p.sheets_in_order();
    if sheets.is_empty() {
        return vec![page(p, None, tb, 1, 1)];
    }
    let count = sheets.len();
    sheets
        .into_iter()
        .enumerate()
        .map(|(i, s)| page(p, Some(s), tb, i + 1, count))
        .collect()
}

fn page(p: &Project, sheet: Option<&Sheet>, tb: &TitleBlock, number: usize, count: usize) -> Page {
    eak_core::budget::checkpoint();
    let size = sheet.map_or((297.0, 210.0), draw::page_size);
    let mut page = Page {
        sheet_id: sheet.map(|s| s.id.clone()).unwrap_or_default(),
        sheet: sheet.map_or("Sheet 1".into(), |s| s.name.clone()),
        number,
        count,
        width: size.0,
        height: size.1,
        items: draw::draw_sheet(p, sheet.map(|s| s.id.as_str())),
    };
    let mut frame = vec![];
    border(sheet, size, &mut frame);
    title_block(p, sheet, &page, tb, &mut frame);
    page.items.extend(frame.into_iter().map(|shape| Drawn {
        object: None,
        role: Role::Frame,
        shape,
    }));
    page
}

/// Border, reference zones and title block of one sheet, as its page draws them. The desktop canvas
/// draws the same shapes (ADR-0084).
pub fn frame(p: &Project, sheet: &Sheet, tb: &TitleBlock) -> Vec<Shape> {
    let (width, height) = draw::page_size(sheet);
    let order = p.sheets_in_order();
    let number = order.iter().position(|s| s.id == sheet.id);
    let page = Page {
        sheet_id: sheet.id.clone(),
        sheet: sheet.name.clone(),
        number: number.unwrap_or_default() + 1,
        count: order.len(),
        width,
        height,
        items: vec![],
    };
    let mut out = vec![];
    border(Some(sheet), (width, height), &mut out);
    title_block(p, Some(sheet), &page, tb, &mut out);
    out
}

/// Border and reference zones of the sheet's format (a plain border when it has none).
fn border(sheet: Option<&Sheet>, size: (f64, f64), out: &mut Vec<Shape>) {
    let format = sheet.and_then(|s| s.format.as_ref());
    if format.is_some_and(|f| !f.border) {
        return;
    }
    let b = draw::border(size);
    out.push(Shape::frame(b, 0.35));
    let Some(f) = format else { return };
    // Columns are numbered from the left, rows lettered from the top, in the margin.
    let gap = draw::BORDER_MARGIN / 2.0;
    let (cols, rows) = (usize::from(f.zone_columns), usize::from(f.zone_rows));
    for i in 0..cols {
        let step = (b.x1 - b.x0) / cols as f64;
        let x = b.x0 + step * i as f64;
        let text = (i + 1).to_string();
        for (edge, side) in [(b.y0, -1.0), (b.y1, 1.0)] {
            if i > 0 {
                out.push(Shape::line((x, edge), (x, edge + side * gap), 0.2));
            }
            let at = (x + step / 2.0, edge + side * gap - 0.7);
            out.push(Shape::text(at, 2.0, &text, Anchor::Middle, false));
        }
    }
    for i in 0..rows {
        let step = (b.y1 - b.y0) / rows as f64;
        let y = b.y1 - step * i as f64;
        let text = char::from(b'A' + (i % 26) as u8).to_string();
        for (edge, side) in [(b.x0, -1.0), (b.x1, 1.0)] {
            if i > 0 {
                out.push(Shape::line((edge, y), (edge + side * gap, y), 0.2));
            }
            let at = (edge + side * gap, y - step / 2.0 - 0.7);
            out.push(Shape::text(at, 2.0, &text, Anchor::Middle, false));
        }
    }
}

/// Title block in the lower-right corner.
fn title_block(
    p: &Project,
    sheet: Option<&Sheet>,
    page: &Page,
    tb: &TitleBlock,
    out: &mut Vec<Shape>,
) {
    let format = sheet.and_then(|s| s.format.as_ref());
    let rows = draw::title_rows(format);
    let (block, pitch) = draw::title_block((page.width, page.height), rows.len());
    out.push(Shape::frame(block, 0.35));
    let scale = pitch / 4.6;
    let mut y = block.y1 - 4.5 * scale;
    for (i, row) in rows.into_iter().enumerate() {
        let (text, size) = match row {
            draw::TitleRow::Field(n) => match (sheet, format.and_then(|f| f.title_block.get(n))) {
                (Some(s), Some(f)) => {
                    let value = p.title_block_value(s, &f.value);
                    (format!("{}: {value}", f.label), 2.0)
                }
                _ => continue,
            },
            draw::TitleRow::Project => (format!("Project: {}", tb.project), 2.6),
            draw::TitleRow::Sheet => {
                let of = format!("({} of {})", page.number, page.count);
                (format!("Sheet: {} {of}", page.sheet), 2.0)
            }
            draw::TitleRow::Revision => {
                let text = format!("Revision: {}    Date: {}", tb.revision, tb.date);
                (text, 2.0)
            }
            draw::TitleRow::Date => (format!("Date: {}", tb.date), 2.0),
            draw::TitleRow::Status => (format!("Status: {}", tb.status), 2.0),
            draw::TitleRow::Hash => {
                let sha: String = tb.input_sha256.chars().take(16).collect();
                (format!("EAK-IR sha256: {sha}"), 1.6)
            }
            draw::TitleRow::Tool => {
                let version = env!("CARGO_PKG_VERSION");
                (format!("eak-manufacturing {version}"), 1.6)
            }
        };
        let bold = i == 0 || row == draw::TitleRow::Status;
        if i > 0 {
            let above = y + 3.2 * scale;
            out.push(Shape::line((block.x0, above), (block.x1, above), 0.15));
        }
        // A long name is set smaller rather than run out of the block.
        let room = block.x1 - block.x0 - 4.0;
        let wide = draw::text_width(&text, size * scale, bold);
        let size = size * scale * (room / wide.max(room));
        let at = (block.x0 + 2.0, y);
        out.push(Shape::text(at, size, text, Anchor::Start, bold));
        y -= pitch;
    }
}

/// A coordinate with at most three decimals and no trailing zeros.
pub(crate) fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s.into()
    }
}

/// Dash pattern as space-separated millimetres; empty for a solid pen.
fn dashes(pen: &Pen) -> String {
    let parts: Vec<String> = pen.dash().into_iter().map(num).collect();
    parts.join(" ")
}

/// Stroke and fill attributes of an SVG shape (the document's defaults are a black stroke and no
/// fill).
fn svg_style(pen: &Pen, filled: bool) -> String {
    let mut s = if pen.width > 0.0 {
        format!(" stroke-width=\"{}\"", num(pen.width))
    } else {
        " stroke=\"none\"".to_string()
    };
    if pen.style != LineStyle::Solid {
        s.push_str(&format!(" stroke-dasharray=\"{}\"", dashes(pen)));
    }
    if filled {
        s.push_str(" fill=\"#000000\"");
    }
    s
}

/// SVG document of one page (millimetre units, Y down as SVG requires).
pub fn svg(page: &Page, title: &str) -> String {
    let (w, h) = (page.width, page.height);
    let fy = |y: f64| num(h - y);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}mm\" height=\"{}mm\" viewBox=\"0 0 {} {}\">\n<title>{}</title>\n<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"#ffffff\"/>\n<g fill=\"none\" stroke=\"#000000\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n",
        num(w),
        num(h),
        num(w),
        num(h),
        crate::xlsx::xml_text(title),
        num(w),
        num(h)
    );
    for d in &page.items {
        let mut tag = format!(" class=\"{}\"", d.role.name());
        if let Some(id) = &d.object {
            tag.push_str(&format!(" data-id=\"{}\"", crate::xlsx::xml_text(id)));
        }
        let element = match &d.shape {
            Shape::Line { a, b, pen } => format!(
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"{}{tag}/>",
                num(a.0),
                fy(a.1),
                num(b.0),
                fy(b.1),
                svg_style(pen, false)
            ),
            Shape::Path {
                points,
                closed,
                filled,
                pen,
            } => {
                let list: Vec<String> = points
                    .iter()
                    .map(|q| format!("{},{}", num(q.0), fy(q.1)))
                    .collect();
                format!(
                    "<{} points=\"{}\"{}{tag}/>",
                    if *closed { "polygon" } else { "polyline" },
                    list.join(" "),
                    svg_style(pen, *filled)
                )
            }
            Shape::Rect {
                at,
                w,
                h,
                filled,
                pen,
            } => format!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{}{tag}/>",
                num(at.0),
                fy(at.1 + h),
                num(*w),
                num(*h),
                svg_style(pen, *filled)
            ),
            Shape::Circle { at, r, filled, pen } => format!(
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"{}{tag}/>",
                num(at.0),
                fy(at.1),
                num(*r),
                svg_style(pen, *filled)
            ),
            Shape::Text {
                at,
                size,
                text,
                anchor,
                bold,
                italic,
                rotation,
            } => {
                let (x, y) = (num(at.0), fy(at.1));
                let mut style = String::new();
                if *bold {
                    style.push_str(" font-weight=\"bold\"");
                }
                if *italic {
                    style.push_str(" font-style=\"italic\"");
                }
                let deg = rotation.degrees();
                if deg != 0 {
                    // SVG turns clockwise.
                    style.push_str(&format!(" transform=\"rotate(-{deg} {x} {y})\""));
                }
                let anchor = match anchor {
                    Anchor::Start => "start",
                    Anchor::Middle => "middle",
                    Anchor::End => "end",
                };
                format!(
                    "<text x=\"{x}\" y=\"{y}\" font-family=\"Helvetica, Arial, sans-serif\" font-size=\"{}\" text-anchor=\"{anchor}\"{style} fill=\"#000000\" stroke=\"none\"{tag}>{}</text>",
                    num(*size),
                    crate::xlsx::xml_text(text)
                )
            }
        };
        out.push_str(&element);
        out.push('\n');
    }
    out.push_str("</g>\n</svg>\n");
    out
}

/// Problems of an SVG written by [`svg`] (empty when well formed).
pub fn validate_svg(text: &str) -> Vec<String> {
    let mut out = vec![];
    if !text.starts_with("<?xml") || !text.contains("<svg ") {
        out.push("not an SVG document".into());
    }
    if !text.trim_end().ends_with("</svg>") {
        out.push("SVG document is truncated".into());
    }
    out
}

/// Text in the PDF's WinAnsi range: Latin-1, with an ohm sign written out, a Greek mu as the
/// micro sign, and anything else as `?`.
fn pdf_chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ' '..='~' | '\u{a0}'..='\u{ff}' => out.push(c),
            '\u{3a9}' | '\u{2126}' => out.push_str("Ohm"),
            '\u{3bc}' => out.push('\u{b5}'),
            _ => out.push('?'),
        }
    }
    out
}

/// A PDF literal string body: `pdf_chars` text with `\`, `(` and `)` escaped and everything
/// above ASCII as an octal escape, so the file stays ASCII.
fn pdf_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in pdf_chars(s).chars() {
        match c {
            '\\' | '(' | ')' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii() => out.push(c),
            c => out.push_str(&format!("\\{:03o}", c as u32)),
        }
    }
    out
}

/// The path of a circle as four Bezier curves (PDF has no circle operator).
fn circle(x: f64, y: f64, r: f64) -> String {
    let k = 0.552_284_75 * r;
    let pts = [
        (x + r, y),
        (x + r, y + k),
        (x + k, y + r),
        (x, y + r),
        (x - k, y + r),
        (x - r, y + k),
        (x - r, y),
        (x - r, y - k),
        (x - k, y - r),
        (x, y - r),
        (x + k, y - r),
        (x + r, y - k),
        (x + r, y),
    ];
    let p = |i: usize| format!("{} {}", num(pts[i].0), num(pts[i].1));
    let mut s = format!("{} m", p(0));
    for c in 0..4 {
        let i = 1 + 3 * c;
        s.push_str(&format!(" {} {} {} c", p(i), p(i + 1), p(i + 2)));
    }
    s
}

fn content(page: &Page) -> String {
    // Work in millimetres: scale the page's point space once.
    let mut s = String::from("2.834646 0 0 2.834646 0 0 cm 1 J 1 j 0 0 0 RG 0 0 0 rg\n");
    for d in &page.items {
        match &d.shape {
            Shape::Line { a, b, pen } => {
                let path = format!("{} {} m {} {} l", num(a.0), num(a.1), num(b.0), num(b.1));
                s.push_str(&pdf_path(&path, pen, false));
            }
            Shape::Path {
                points,
                closed,
                filled,
                pen,
            } => {
                let mut path: Vec<String> = points
                    .iter()
                    .enumerate()
                    .map(|(i, q)| {
                        let op = if i == 0 { "m" } else { "l" };
                        format!("{} {} {op}", num(q.0), num(q.1))
                    })
                    .collect();
                if *closed {
                    path.push("h".into());
                }
                s.push_str(&pdf_path(&path.join(" "), pen, *filled));
            }
            Shape::Rect {
                at,
                w,
                h,
                filled,
                pen,
            } => {
                let path = format!("{} {} {} {} re", num(at.0), num(at.1), num(*w), num(*h));
                s.push_str(&pdf_path(&path, pen, *filled));
            }
            Shape::Circle { at, r, filled, pen } => {
                s.push_str(&pdf_path(&circle(at.0, at.1, *r), pen, *filled));
            }
            Shape::Text {
                at,
                size,
                text,
                anchor,
                bold,
                italic,
                rotation,
            } => {
                let width = draw::text_width(&pdf_chars(text), *size, *bold);
                let back = match anchor {
                    Anchor::Start => 0.0,
                    Anchor::Middle => width / 2.0,
                    Anchor::End => width,
                };
                let (cos, sin) = match rotation.degrees() {
                    90 => (0.0, 1.0),
                    180 => (-1.0, 0.0),
                    270 => (0.0, -1.0),
                    _ => (1.0, 0.0),
                };
                // Italic (a sheet-local label) is a 12 degree slant of the upright font.
                let slant = if *italic { 0.21 } else { 0.0 };
                s.push_str(&format!(
                    "BT /{} {} Tf {} {} {} {} {} {} Tm ({}) Tj ET\n",
                    if *bold { "F2" } else { "F1" },
                    num(*size),
                    num(cos),
                    num(sin),
                    num(slant * cos - sin),
                    num(slant * sin + cos),
                    num(at.0 - back * cos),
                    num(at.1 - back * sin),
                    pdf_string(text)
                ));
            }
        }
    }
    s
}

/// A path painted with a pen: stroked, filled, or both.
fn pdf_path(path: &str, pen: &Pen, filled: bool) -> String {
    let paint = match (pen.width > 0.0, filled) {
        (true, true) => "B",
        (false, true) => "f",
        _ => "S",
    };
    let width = num(pen.width);
    if pen.style == LineStyle::Solid {
        return format!("{width} w {path} {paint}\n");
    }
    let dash = dashes(pen);
    format!("{width} w [{dash}] 0 d {path} {paint} [] 0 d\n")
}

/// PDF document with one page per [`Page`]. Everything in the file is ASCII.
pub fn pdf(pages: &[Page], title: &str) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    let mut offsets: Vec<usize> = vec![];
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            (0..pages.len())
                .map(|i| format!("{} 0 R", 6 + 2 * i))
                .collect::<Vec<_>>()
                .join(" "),
            pages.len()
        )
        .into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
        format!(
            "<< /Title ({}) /Producer (eak-manufacturing {}) >>",
            pdf_string(title),
            env!("CARGO_PKG_VERSION")
        )
        .into_bytes(),
    ];
    for (i, page) in pages.iter().enumerate() {
        eak_core::budget::checkpoint();
        let (w, h) = (page.width * 72.0 / 25.4, page.height * 72.0 / 25.4);
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
                num(w),
                num(h),
                7 + 2 * i
            )
            .into_bytes(),
        );
        let data = content(page);
        objects
            .push(format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()).into_bytes());
    }
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Problems of a PDF written by [`pdf`]: header, trailer, and a cross-reference table where
/// every object offset points at that object.
pub fn validate_pdf(bytes: &[u8]) -> Vec<String> {
    let mut out = vec![];
    if !bytes.starts_with(b"%PDF-") {
        out.push("no %PDF header".to_string());
    }
    let text = String::from_utf8_lossy(bytes);
    if !text.trim_end().ends_with("%%EOF") {
        out.push("no %%EOF trailer".to_string());
        return out;
    }
    let Some(start) = text
        .rfind("startxref")
        .and_then(|i| text[i + 9..].split_whitespace().next())
        .and_then(|n| n.parse::<usize>().ok())
    else {
        out.push("no startxref offset".into());
        return out;
    };
    let Some(table) = bytes.get(start..) else {
        out.push("startxref points past the end of the file".into());
        return out;
    };
    if !table.starts_with(b"xref") {
        out.push("startxref does not point at the cross-reference table".into());
        return out;
    }
    let table = String::from_utf8_lossy(table);
    for (n, line) in table.lines().skip(3).enumerate() {
        if !line.ends_with(" n ") || line.len() < 10 {
            break;
        }
        let at: usize = line[..10].parse().unwrap_or(usize::MAX);
        let want = format!("{} 0 obj", n + 1);
        if bytes.get(at..at.saturating_add(want.len())) != Some(want.as_bytes()) {
            out.push(format!(
                "object {} is not at its cross-reference offset",
                n + 1
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{LabelKind, Point, Rotation};

    fn tb() -> TitleBlock {
        TitleBlock {
            project: "Doc (test)".into(),
            revision: 7,
            date: "2026-11-23".into(),
            status: "DRAFT - NOT FOR FABRICATION".into(),
            input_sha256: "0123456789abcdef0123".into(),
        }
    }

    #[test]
    fn pages_draw_symbols_and_the_title_block_fields() {
        let p = crate::bom_config::tests::project();
        let pages = pages(&p, &tb());
        assert_eq!(pages.len(), 1);
        let texts = pages[0].texts();
        for want in [
            "Project: Doc (test)",
            "Sheet: Sheet 1 (1 of 1)",
            "Revision: 7    Date: 2026-11-23",
            "Status: DRAFT - NOT FOR FABRICATION",
            "EAK-IR sha256: 0123456789abcdef",
            "R10",
            "100n",
        ] {
            assert!(texts.contains(&want), "missing {want:?} in {texts:?}");
        }
        assert_eq!(pages[0].width, 297.0);
        assert_eq!((pages[0].number, pages[0].count), (1, 1));
    }

    /// A sheet with a resistor, a capacitor, an IC, a ground port and a net label.
    fn small_sheet() -> Project {
        let mut p = Project::new("Small");
        let sheet_id = p.first_sheet_id().cloned().expect("a sheet");
        for (i, (refdes, comp, value)) in [
            ("R1", "R_0603", "10k"),
            ("C1", "C_0603", "100n"),
            ("U1", "LMR33630_HSOIC-8", "LMR33630"),
        ]
        .into_iter()
        .enumerate()
        {
            let def = eak_core::builtin::get(comp).expect("built-in part");
            p.library.insert(comp.into(), def);
            let id = refdes.to_lowercase();
            p.schematic.symbols.insert(
                id.clone(),
                eak_core::SymbolInstance {
                    id,
                    sheet_id: sheet_id.clone(),
                    component_id: comp.into(),
                    refdes: refdes.into(),
                    value: value.into(),
                    position: Point::mm(50.8 + 50.8 * i as f64, 101.6),
                    rotation: Rotation::R0,
                    mirror: false,
                    field_visibility: Default::default(),
                    field_placement: Default::default(),
                    tolerance_pct: None,
                    pin_uses: Default::default(),
                    converter_output: None,
                },
            );
        }
        for (id, name, x, kind) in [
            ("gnd", "GND", 106.68, LabelKind::Power),
            ("sig", "SDA", 45.72, LabelKind::Net),
        ] {
            let label = eak_core::NetLabel {
                id: id.into(),
                sheet_id: sheet_id.clone(),
                name: name.into(),
                position: Point::mm(x, 101.6),
                kind,
                scope: Default::default(),
                power_style: None,
                orientation: None,
            };
            p.schematic.labels.insert(id.into(), label);
        }
        p
    }

    #[test]
    fn symbols_are_drawn_from_the_library_graphics() {
        let p = small_sheet();
        let page = &pages(&p, &tb())[0];
        let count = |id: &str, role: Role| {
            let is = |d: &&Drawn| d.object.as_deref() == Some(id) && d.role == role;
            page.items.iter().filter(is).count()
        };
        assert_eq!(count("r1", Role::Body), 1, "resistor rectangle");
        assert_eq!(count("c1", Role::Body), 2, "capacitor plates");
        assert_eq!(count("u1", Role::Body), 1, "IC box");
        assert_eq!(count("u1", Role::Pin), 9);
        assert_eq!(count("u1", Role::PinNumber), 9);
        assert_eq!(count("u1", Role::PinName), 9);
        assert_eq!(count("gnd", Role::PowerPort), 4, "ground glyph");
        assert_eq!(count("sig", Role::LabelText), 1);
        let texts = page.texts();
        for want in ["R1", "C1", "100n", "U1", "LMR33630", "FB", "GND", "SDA"] {
            assert!(texts.contains(&want), "missing {want:?} in {texts:?}");
        }
        let s = svg(page, "t");
        assert!(validate_svg(&s).is_empty());
        assert!(s.contains("class=\"power-port\" data-id=\"gnd\"/>"), "{s}");
        let doc = pdf(std::slice::from_ref(page), "t");
        assert!(validate_pdf(&doc).is_empty(), "{:?}", validate_pdf(&doc));
    }

    #[test]
    fn a_drawing_format_adds_zones_and_its_own_fields() {
        let mut p = small_sheet();
        for s in p.schematic.sheets.values_mut() {
            s.format = Some(eak_core::DrawingFormat::standard());
        }
        let page = &pages(&p, &tb())[0];
        let texts = page.texts();
        for want in [
            "Title: Small",
            "Sheet: Sheet 1",
            "Sheet no.: 1",
            "Sheets: 1",
            "Revision: 0",
            "Date: 2026-11-23",
            "Status: DRAFT - NOT FOR FABRICATION",
            "6",
            "D",
        ] {
            assert!(texts.contains(&want), "missing {want:?} in {texts:?}");
        }
        // The canvas gets exactly the shapes of the page.
        let shown = p.sheets_in_order()[0].clone();
        let of_page = page.items.iter().filter(|d| d.role == Role::Frame);
        let of_page: Vec<Shape> = of_page.map(|d| d.shape.clone()).collect();
        assert_eq!(frame(&p, &shown, &tb()), of_page);
        // Everything of the frame stays on the page.
        let sheet = Bounds::new(0.0, 0.0, page.width, page.height);
        for d in page.items.iter().filter(|d| d.role == Role::Frame) {
            assert!(d.shape.bounds().inside(&sheet), "{d:?}");
        }
    }

    #[test]
    fn pdf_text_keeps_latin_1_and_stays_ascii() {
        assert_eq!(pdf_string("10\u{b5}F (x)"), "10\\265F \\(x\\)");
        assert_eq!(pdf_string("4k7 \u{3a9} \u{4e2d}"), "4k7 Ohm ?");
    }

    #[test]
    fn pdf_has_a_valid_cross_reference_and_the_title_block_text() {
        let p = crate::bom_config::tests::project();
        let mut pages = pages(&p, &tb());
        pages.push(pages[0].clone());
        let doc = pdf(&pages, "Doc (test) schematic");
        assert!(validate_pdf(&doc).is_empty(), "{:?}", validate_pdf(&doc));
        let text = String::from_utf8(doc.clone()).expect("ASCII PDF");
        assert!(text.contains("/Count 2"));
        assert!(text.contains("(Status: DRAFT - NOT FOR FABRICATION) Tj"));
        assert!(text.contains("(Project: Doc \\(test\\)) Tj"));
        let mut broken = doc.clone();
        let at = text.find("2 0 obj").unwrap();
        broken[at] = b'9';
        assert!(!validate_pdf(&broken).is_empty());
        assert!(!validate_pdf(b"%PDF-1.4\n").is_empty());
    }

    #[test]
    fn svg_flips_y_and_escapes_text() {
        let page = Page {
            sheet_id: "s".into(),
            sheet: "S".into(),
            number: 1,
            count: 1,
            width: 100.0,
            height: 60.0,
            items: [
                Shape::line((0.0, 0.0), (10.0, 10.0), 0.25),
                Shape::text((5.0, 50.0), 2.0, "A<B>&", Anchor::Middle, true),
            ]
            .into_iter()
            .map(|shape| Drawn {
                object: Some("a\"b".into()),
                role: Role::Drawing,
                shape,
            })
            .collect(),
        };
        let s = svg(&page, "t");
        assert!(validate_svg(&s).is_empty());
        assert!(s.contains("<line x1=\"0\" y1=\"60\" x2=\"10\" y2=\"50\""));
        assert!(s.contains(">A&lt;B&gt;&amp;</text>"));
        assert!(s.contains("y=\"10\""));
        assert!(s.contains("data-id=\"a&quot;b\""));
        assert!(!validate_svg("<svg").is_empty());
    }
}
