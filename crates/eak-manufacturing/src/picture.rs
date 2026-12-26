//! A flat vector picture and its two writers, SVG and PNG (ADR-0085). The board renderer draws
//! into a [`Picture`]; a schematic page is converted to one to get its PNG, so an SVG and a PNG
//! of the same view always show the same shapes.
//!
//! PNG files are rasterised by `tiny-skia` (pure Rust, no system library). Text is drawn from the
//! outlines of the bundled JetBrains Mono NL font, never from a system font, so a picture has the
//! same pixels wherever it is drawn. Each string is squeezed to the Helvetica width the layout
//! was made for.
//!
//! Coordinates are millimetres with Y down, origin at the picture's upper-left corner.

use crate::schematic_doc::{num, Page};
use crate::xlsx::xml_text;
use eak_engineering::schematic_draw::{text_width, Anchor, Pen, Pos, Shape};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke,
    StrokeDash, Transform,
};
use ttf_parser::{Face, OutlineBuilder};

static FONT: &[u8] =
    include_bytes!("../../../apps/desktop/src/assets/fonts/JetBrainsMonoNL-Regular.ttf");

/// Pixels on the long side of a PNG when the caller does not say.
pub const DEFAULT_LONG_SIDE: u32 = 2000;
/// Accepted range of the long side.
pub const LONG_SIDE_RANGE: std::ops::RangeInclusive<u32> = 200..=4096;
/// A PNG leaves out [`Element::fine`] text that would be smaller than this many pixels.
pub const FINE_TEXT_MIN_PX: f64 = 8.0;

pub type Rgb = [u8; 3];

/// How a shape is painted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ink {
    pub fill: Option<Rgb>,
    /// Colour and width in millimetres.
    pub stroke: Option<(Rgb, f64)>,
    /// Dash pattern in millimetres (an even number of lengths); empty for a solid line.
    pub dash: Vec<f64>,
}

impl Ink {
    pub fn fill(colour: Rgb) -> Ink {
        Ink {
            fill: Some(colour),
            ..Ink::default()
        }
    }

    pub fn line(colour: Rgb, width: f64) -> Ink {
        Ink {
            stroke: Some((colour, width)),
            ..Ink::default()
        }
    }

    pub fn dashed(colour: Rgb, width: f64, dash: [f64; 2]) -> Ink {
        Ink {
            dash: dash.to_vec(),
            ..Ink::line(colour, width)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// Anchor point on the baseline.
    pub at: Pos,
    pub size: f64,
    pub text: String,
    pub anchor: Anchor,
    pub bold: bool,
    pub italic: bool,
    /// Degrees counter-clockwise as seen on the picture.
    pub turn: i32,
    pub colour: Rgb,
    /// Colour of an outline that separates the text from what lies under it.
    pub halo: Option<Rgb>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    /// One or more polylines or polygons painted as one shape (non-zero winding).
    Path {
        parts: Vec<Vec<Pos>>,
        closed: bool,
        ink: Ink,
    },
    Circle {
        at: Pos,
        r: f64,
        ink: Ink,
    },
    Text(Label),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// What it is; the SVG `class`.
    pub class: &'static str,
    /// EAK-IR id of the object it draws.
    pub id: Option<String>,
    pub net: Option<String>,
    /// Text a PNG leaves out when it would be too small to read.
    pub fine: bool,
    pub mark: Mark,
}

impl Element {
    pub fn new(class: &'static str, mark: Mark) -> Element {
        Element {
            class,
            id: None,
            net: None,
            fine: false,
            mark,
        }
    }

    pub fn of(mut self, id: &str, net: &str) -> Element {
        self.id = Some(id.to_string());
        self.net = (!net.is_empty()).then(|| net.to_string());
        self
    }
}

/// Elements blended onto the picture together: overlaps inside one group do not show.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub opacity: f64,
    pub elements: Vec<Element>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: f64,
    pub height: f64,
    pub background: Rgb,
    pub groups: Vec<Group>,
}

impl Picture {
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.groups.iter().flat_map(|g| &g.elements)
    }

    /// Number of elements of one class.
    pub fn count(&self, class: &str) -> usize {
        self.elements().filter(|e| e.class == class).count()
    }
}

fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn ink_attributes(ink: &Ink) -> String {
    let mut s = String::new();
    if let Some(c) = ink.fill {
        s.push_str(&format!(" fill=\"{}\"", hex(c)));
    }
    if let Some((c, w)) = ink.stroke {
        s.push_str(&format!(
            " stroke=\"{}\" stroke-width=\"{}\"",
            hex(c),
            num(w)
        ));
    }
    if !ink.dash.is_empty() {
        let dash: Vec<String> = ink.dash.iter().map(|d| num(*d)).collect();
        s.push_str(&format!(" stroke-dasharray=\"{}\"", dash.join(" ")));
    }
    s
}

fn svg_element(e: &Element) -> String {
    let mut tag = format!(" class=\"{}\"", e.class);
    if let Some(id) = &e.id {
        tag.push_str(&format!(" data-id=\"{}\"", xml_text(id)));
    }
    if let Some(net) = &e.net {
        tag.push_str(&format!(" data-net=\"{}\"", xml_text(net)));
    }
    match &e.mark {
        Mark::Path { parts, closed, ink } => {
            let mut d = String::new();
            for part in parts {
                for (i, q) in part.iter().enumerate() {
                    d.push(if i == 0 { 'M' } else { 'L' });
                    d.push_str(&format!("{} {}", num(q.0), num(q.1)));
                }
                if *closed {
                    d.push('Z');
                }
            }
            format!("<path d=\"{d}\"{}{tag}/>", ink_attributes(ink))
        }
        Mark::Circle { at, r, ink } => format!(
            "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"{}{tag}/>",
            num(at.0),
            num(at.1),
            num(*r),
            ink_attributes(ink)
        ),
        Mark::Text(l) => {
            let (x, y) = (num(l.at.0), num(l.at.1));
            let anchor = match l.anchor {
                Anchor::Start => "start",
                Anchor::Middle => "middle",
                Anchor::End => "end",
            };
            let mut style = String::new();
            if l.bold {
                style.push_str(" font-weight=\"bold\"");
            }
            if l.italic {
                style.push_str(" font-style=\"italic\"");
            }
            if l.turn != 0 {
                // SVG turns clockwise.
                style.push_str(&format!(" transform=\"rotate({} {x} {y})\"", -l.turn));
            }
            if let Some(c) = l.halo {
                style.push_str(&format!(
                    " stroke=\"{}\" stroke-width=\"{}\" paint-order=\"stroke\"",
                    hex(c),
                    num(l.size * HALO)
                ));
            }
            format!(
                "<text x=\"{x}\" y=\"{y}\" font-size=\"{}\" text-anchor=\"{anchor}\" fill=\"{}\"{style}{tag}>{}</text>",
                num(l.size),
                hex(l.colour),
                xml_text(&l.text)
            )
        }
    }
}

/// Width of a text halo as a part of the text size.
const HALO: f64 = 0.25;

/// SVG document of a picture (millimetre units).
pub fn svg(p: &Picture, title: &str) -> String {
    let (w, h) = (num(p.width), num(p.height));
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\">\n<title>{}</title>\n<rect x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" fill=\"{}\"/>\n<g fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\" font-family=\"Helvetica, Arial, sans-serif\">\n",
        xml_text(title),
        hex(p.background)
    );
    for g in &p.groups {
        out.push_str(&format!("<g data-group=\"{}\"", xml_text(&g.name)));
        if g.opacity < 1.0 {
            out.push_str(&format!(" opacity=\"{}\"", num(g.opacity)));
        }
        out.push_str(">\n");
        for e in &g.elements {
            out.push_str(&svg_element(e));
            out.push('\n');
        }
        out.push_str("</g>\n");
    }
    out.push_str("</g>\n</svg>\n");
    out
}

/// A finished PNG file.
#[derive(Debug, Clone, PartialEq)]
pub struct Png {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Fine texts (pad numbers) left out because they would be too small to read.
    pub omitted_text: usize,
}

fn solid([r, g, b]: Rgb) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    paint
}

fn pen(width: f64, dash: &[f64], scale: f64) -> Stroke {
    let dash: Vec<f32> = dash.iter().map(|d| (d * scale) as f32).collect();
    Stroke {
        width: (width * scale) as f32,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        dash: StrokeDash::new(dash, 0.0),
        ..Stroke::default()
    }
}

fn paint_path(to: &mut Pixmap, path: &tiny_skia::Path, ink: &Ink, scale: f64) {
    let same = Transform::identity();
    if let Some(c) = ink.fill {
        to.fill_path(path, &solid(c), FillRule::Winding, same, None);
    }
    if let Some((c, w)) = ink.stroke {
        to.stroke_path(path, &solid(c), &pen(w, &ink.dash, scale), same, None);
    }
}

/// Glyph outlines appended to a path through an affine map from font units to pixels.
struct Glyphs {
    path: PathBuilder,
    /// Pixel offset per font unit along the text and up from the baseline, and the origin.
    along: (f64, f64),
    up: (f64, f64),
    origin: (f64, f64),
}

impl Glyphs {
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (f64::from(x), f64::from(y));
        (
            (self.origin.0 + self.along.0 * x + self.up.0 * y) as f32,
            (self.origin.1 + self.along.1 * x + self.up.1 * y) as f32,
        )
    }
}

impl OutlineBuilder for Glyphs {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.map(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.map(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ((x1, y1), (x, y)) = (self.map(x1, y1), self.map(x, y));
        self.path.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let ((x1, y1), (x2, y2)) = (self.map(x1, y1), self.map(x2, y2));
        let (x, y) = self.map(x, y);
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

/// The outline of a label in pixels; `None` when it has no ink.
fn label_path(face: &Face, l: &Label, scale: f64) -> Option<tiny_skia::Path> {
    let glyphs: Vec<_> = l
        .text
        .chars()
        .map(|c| face.glyph_index(c).unwrap_or_default())
        .collect();
    let advance = |g| f64::from(face.glyph_hor_advance(g).unwrap_or(0));
    let natural: f64 = glyphs.iter().map(|g| advance(*g)).sum();
    if natural <= 0.0 {
        return None;
    }
    let width = text_width(&l.text, l.size, l.bold) * scale;
    let back = match l.anchor {
        Anchor::Start => 0.0,
        Anchor::Middle => width / 2.0,
        Anchor::End => width,
    };
    let (sin, cos) = f64::from(l.turn).to_radians().sin_cos();
    // Unit steps on the picture (Y down): along the text, and up from its baseline.
    let (along, up) = ((cos, -sin), (-sin, -cos));
    let (kx, ky) = (
        width / natural,
        l.size * scale / f64::from(face.units_per_em()),
    );
    let slant = if l.italic { 0.21 } else { 0.0 };
    let mut out = Glyphs {
        path: PathBuilder::new(),
        along: (along.0 * kx, along.1 * kx),
        up: ((up.0 + along.0 * slant) * ky, (up.1 + along.1 * slant) * ky),
        origin: (0.0, 0.0),
    };
    let mut pen = -back;
    for g in glyphs {
        out.origin = (
            l.at.0 * scale + along.0 * pen,
            l.at.1 * scale + along.1 * pen,
        );
        // A glyph without an outline (a space) adds nothing.
        let _ = face.outline_glyph(g, &mut out);
        pen += advance(g) * kx;
    }
    out.path.finish()
}

fn paint_label(to: &mut Pixmap, face: &Face, l: &Label, scale: f64) {
    let Some(path) = label_path(face, l, scale) else {
        return;
    };
    if let Some(c) = l.halo {
        paint_path(to, &path, &Ink::line(c, l.size * HALO), scale);
    }
    let ink = Ink {
        fill: Some(l.colour),
        // The bundled font has one weight: a thin stroke makes it bold.
        stroke: l.bold.then_some((l.colour, l.size * 0.05)),
        dash: vec![],
    };
    paint_path(to, &path, &ink, scale);
}

fn paint(to: &mut Pixmap, face: &Face, mark: &Mark, scale: f64) {
    let px = |q: Pos| ((q.0 * scale) as f32, (q.1 * scale) as f32);
    match mark {
        Mark::Path { parts, closed, ink } => {
            let mut b = PathBuilder::new();
            for part in parts {
                for (i, q) in part.iter().enumerate() {
                    let (x, y) = px(*q);
                    if i == 0 {
                        b.move_to(x, y);
                    } else {
                        b.line_to(x, y);
                    }
                }
                if *closed {
                    b.close();
                }
            }
            if let Some(path) = b.finish() {
                paint_path(to, &path, ink, scale);
            }
        }
        Mark::Circle { at, r, ink } => {
            let (x, y) = px(*at);
            if let Some(path) = PathBuilder::from_circle(x, y, (r * scale) as f32) {
                paint_path(to, &path, ink, scale);
            }
        }
        Mark::Text(l) => paint_label(to, face, l, scale),
    }
}

/// Draw a picture as a PNG with `long_side` pixels on its longer side.
pub fn png(p: &Picture, long_side: u32) -> Result<Png, String> {
    let long = p.width.max(p.height);
    if !(long > 0.0) || !long.is_finite() {
        return Err("the picture has no size".into());
    }
    let scale = f64::from(long_side) / long;
    let pixels = |mm: f64| ((mm * scale).round() as u32).max(1);
    let (width, height) = (pixels(p.width), pixels(p.height));
    let too_big = format!("cannot make a {width} x {height} pixel picture");
    let new = || Pixmap::new(width, height).ok_or(too_big.clone());
    let face = Face::parse(FONT, 0).map_err(|e| e.to_string())?;
    let mut base = new()?;
    let [r, g, b] = p.background;
    base.fill(Color::from_rgba8(r, g, b, 255));
    let mut omitted_text = 0;
    for g in &p.groups {
        let mut layer = if g.opacity < 1.0 { Some(new()?) } else { None };
        for e in &g.elements {
            eak_core::budget::checkpoint();
            if let (true, Mark::Text(l)) = (e.fine, &e.mark) {
                if l.size * scale < FINE_TEXT_MIN_PX {
                    omitted_text += 1;
                    continue;
                }
            }
            paint(layer.as_mut().unwrap_or(&mut base), &face, &e.mark, scale);
        }
        if let Some(layer) = layer {
            let blend = PixmapPaint {
                opacity: g.opacity as f32,
                ..PixmapPaint::default()
            };
            let same = Transform::identity();
            base.draw_pixmap(0, 0, layer.as_ref(), &blend, same, None);
        }
    }
    Ok(Png {
        bytes: base.encode_png().map_err(|e| e.to_string())?,
        width,
        height,
        omitted_text,
    })
}

/// The picture of one schematic page: the shapes `schematic_doc::svg` writes.
pub fn of_page(page: &Page) -> Picture {
    const BLACK: Rgb = [0, 0, 0];
    let at = |q: Pos| (q.0, page.height - q.1);
    let ink = |pen: &Pen, filled: bool| Ink {
        fill: filled.then_some(BLACK),
        stroke: (pen.width > 0.0).then_some((BLACK, pen.width)),
        dash: pen.dash(),
    };
    let elements = page
        .items
        .iter()
        .map(|d| {
            let mark = match &d.shape {
                Shape::Line { a, b, pen } => Mark::Path {
                    parts: vec![vec![at(*a), at(*b)]],
                    closed: false,
                    ink: ink(pen, false),
                },
                Shape::Path {
                    points,
                    closed,
                    filled,
                    pen,
                } => Mark::Path {
                    parts: vec![points.iter().map(|q| at(*q)).collect()],
                    closed: *closed,
                    ink: ink(pen, *filled),
                },
                Shape::Rect {
                    at: low,
                    w,
                    h,
                    filled,
                    pen,
                } => Mark::Path {
                    parts: vec![vec![
                        at(*low),
                        at((low.0 + w, low.1)),
                        at((low.0 + w, low.1 + h)),
                        at((low.0, low.1 + h)),
                    ]],
                    closed: true,
                    ink: ink(pen, *filled),
                },
                Shape::Circle {
                    at: c,
                    r,
                    filled,
                    pen,
                } => Mark::Circle {
                    at: at(*c),
                    r: *r,
                    ink: ink(pen, *filled),
                },
                Shape::Text {
                    at: base,
                    size,
                    text,
                    anchor,
                    bold,
                    italic,
                    rotation,
                } => Mark::Text(Label {
                    at: at(*base),
                    size: *size,
                    text: text.clone(),
                    anchor: *anchor,
                    bold: *bold,
                    italic: *italic,
                    turn: rotation.degrees() as i32,
                    colour: BLACK,
                    halo: None,
                }),
            };
            Element {
                id: d.object.clone(),
                ..Element::new(d.role.name(), mark)
            }
        })
        .collect();
    Picture {
        width: page.width,
        height: page.height,
        background: [255, 255, 255],
        groups: vec![Group {
            name: page.sheet.clone(),
            opacity: 1.0,
            elements,
        }],
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Part of the pixels of a PNG that differ from its upper-left pixel.
    pub(crate) fn inked(png: &Png) -> f64 {
        let map = Pixmap::decode_png(&png.bytes).expect("a PNG file");
        assert_eq!((map.width(), map.height()), (png.width, png.height));
        let pixels = map.pixels();
        let ink = pixels.iter().filter(|q| **q != pixels[0]).count();
        ink as f64 / pixels.len() as f64
    }

    fn picture(marks: Vec<Mark>, opacity: f64) -> Picture {
        Picture {
            width: 40.0,
            height: 20.0,
            background: [255, 255, 255],
            groups: vec![Group {
                name: "g".into(),
                opacity,
                elements: marks.into_iter().map(|m| Element::new("m", m)).collect(),
            }],
        }
    }

    fn label(text: &str, turn: i32) -> Label {
        Label {
            at: (20.0, 10.0),
            size: 6.0,
            text: text.into(),
            anchor: Anchor::Start,
            bold: false,
            italic: false,
            turn,
            colour: [0, 0, 0],
            halo: None,
        }
    }

    #[test]
    fn a_png_has_the_asked_size_and_the_painted_area() {
        let square = Mark::Path {
            parts: vec![vec![(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]],
            closed: true,
            ink: Ink::fill([255, 0, 0]),
        };
        let out = png(&picture(vec![square.clone()], 1.0), 400).unwrap();
        assert_eq!((out.width, out.height), (400, 200));
        let map = Pixmap::decode_png(&out.bytes).unwrap();
        let at = |x, y| {
            let c = map.pixel(x, y).unwrap();
            [c.red(), c.green(), c.blue(), c.alpha()]
        };
        assert_eq!(at(100, 100), [255, 0, 0, 255]);
        assert_eq!(at(300, 100), [255, 255, 255, 255]);
        // A half-transparent group lets the background through.
        let out = png(&picture(vec![square], 0.5), 400).unwrap();
        let map = Pixmap::decode_png(&out.bytes).unwrap();
        let c = map.pixel(100, 100).unwrap();
        assert!(c.red() > 250 && (120..136).contains(&c.green()), "{c:?}");
        let mut empty = picture(vec![], 1.0);
        (empty.width, empty.height) = (0.0, 0.0);
        assert!(png(&empty, 400).is_err());
    }

    #[test]
    fn text_is_drawn_from_the_bundled_font_in_its_direction() {
        let face = Face::parse(FONT, 0).unwrap();
        let size = |turn| {
            let path = label_path(&face, &label("R12", turn), 10.0).unwrap();
            let b = path.bounds();
            (b.left(), b.top(), b.right(), b.bottom())
        };
        // Upright: right of the anchor and above the baseline (Y down).
        let (l, t, r, b) = size(0);
        assert!(l > 195.0 && r > 260.0, "{l} {r}");
        assert!(t < 60.0 && b < 105.0, "{t} {b}");
        // A quarter turn counter-clockwise reads upwards.
        let (l, t, r, b) = size(90);
        assert!(r < 205.0 && l < 160.0, "{l} {r}");
        assert!(t < 40.0 && b < 105.0, "{t} {b}");
        assert!(label_path(&face, &label("", 0), 10.0).is_none());
        // A character the font lacks still leaves a mark.
        assert!(label_path(&face, &label("\u{4e2d}", 0), 10.0).is_some());
    }

    #[test]
    fn fine_text_is_left_out_only_when_unreadable() {
        let mut p = picture(vec![Mark::Text(label("1", 0))], 1.0);
        p.groups[0].elements[0].fine = true;
        assert_eq!(png(&p, 400).unwrap().omitted_text, 0);
        let small = png(&p, 40).unwrap();
        assert_eq!(small.omitted_text, 1);
        assert_eq!(inked(&small), 0.0);
        assert!(svg(&p, "t").contains(">1</text>"));
    }
}
