//! The one derived drawing of a schematic sheet (ADR-0073): every object of a sheet as vector
//! shapes, each tagged with the EAK-IR object it belongs to and its role. The document exporter
//! (`eak-manufacturing::schematic_doc`) writes these shapes as SVG and PDF; the readability
//! report (`eak-validation::readability`) measures the same shapes, so what is measured is
//! what an agent sees in the export.
//!
//! Coordinates are millimetres, Y up, origin at the sheet's lower-left corner (the schematic's
//! own coordinates).
//!
//! Symbol bodies, pins, pin names and numbers come from the library symbol exactly as the IR
//! stores them (`SymbolDef::graphics`, ADR-0040). What the IR does not store is synthesised
//! here, and only here, by the rules of the desktop canvas (`render/symbolDraw.ts`,
//! `SchematicView.tsx`):
//! * a symbol without graphics is a rectangle of its body half-extents with pin stubs;
//! * a power port is a ground, chassis or rail glyph, by its style or else by its name;
//! * an off-page label is a pentagon around its name;
//! * junction dots are derived from the wires and pins that meet at a point;
//! * `~{RESET}` in a text (KiCad's mark for active low) is drawn as RESET with a bar over it;
//! * pins of one symbol at one point share one name and one list of numbers;
//! * a net label whose net goes on on other sheets is followed by their numbers, `[2,4]`, where
//!   nothing else is drawn, so the reference never needs room of its own.
//!
//! Text positions are decided here for the canvas too (ADR-0084): the desktop snapshot carries the
//! texts of [`draw_sheet`]. A symbol field sits where a person put it (`field_placement`), else
//! clear of its own symbol and the wires on its pins; a label's name grows in its `orientation`,
//! else away from the body or the wire it ends. One thing differs from the canvas on purpose: its
//! connection dots on every pin end are not drawn, because they would read as junctions.

use eak_core::geom::{point_segment_distance, to_mm};
use eak_core::{
    DrawingFormat, FieldSource, Graphic, Id, LabelKind, LabelOrientation, LineStyle, NetLabel,
    NetScope, Nm, PinOrientation, Point, PowerStyle, Project, Rect, Rotation, Sheet, Stroke,
    SymbolDef, SymbolField, SymbolInstance, ON_SEGMENT_TOL_NM,
};
use std::collections::BTreeMap;

/// A position in millimetres.
pub type Pos = (f64, f64);

/// Text anchor (alignment along the reading direction).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// Line width (mm) and style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pen {
    pub width: f64,
    pub style: LineStyle,
}

impl Pen {
    pub const fn solid(width: f64) -> Pen {
        Pen {
            width,
            style: LineStyle::Solid,
        }
    }

    fn of(s: &Stroke, default: f64) -> Pen {
        Pen {
            width: if s.width > 0 { to_mm(s.width) } else { default },
            style: s.style,
        }
    }

    /// Dash pattern in millimetres; empty for a solid line.
    pub fn dash(&self) -> Vec<f64> {
        let w = self.width;
        match self.style {
            LineStyle::Solid => vec![],
            LineStyle::Dashed => vec![w * 4.0, w * 2.0],
            LineStyle::Dotted => vec![w, w * 2.0],
            LineStyle::DashDot => vec![w * 4.0, w * 2.0, w, w * 2.0],
        }
    }
}

/// One drawing primitive.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Line {
        a: Pos,
        b: Pos,
        pen: Pen,
    },
    /// Open or closed path of straight segments.
    Path {
        points: Vec<Pos>,
        closed: bool,
        filled: bool,
        pen: Pen,
    },
    /// Rectangle with its lower-left corner at `at`.
    Rect {
        at: Pos,
        w: f64,
        h: f64,
        filled: bool,
        pen: Pen,
    },
    /// Circle; a filled circle with a pen width of 0 is a dot.
    Circle {
        at: Pos,
        r: f64,
        filled: bool,
        pen: Pen,
    },
    /// Text on its baseline, turned counter-clockwise by `rotation` about `at`.
    Text {
        at: Pos,
        size: f64,
        text: String,
        anchor: Anchor,
        bold: bool,
        italic: bool,
        rotation: Rotation,
    },
}

impl Shape {
    pub fn line(a: Pos, b: Pos, width: f64) -> Shape {
        let pen = Pen::solid(width);
        Shape::Line { a, b, pen }
    }

    pub fn dot(at: Pos, r: f64) -> Shape {
        Shape::Circle {
            at,
            r,
            filled: true,
            pen: Pen::solid(0.0),
        }
    }

    /// Outline rectangle.
    pub fn frame(b: Bounds, width: f64) -> Shape {
        Shape::Rect {
            at: (b.x0, b.y0),
            w: b.x1 - b.x0,
            h: b.y1 - b.y0,
            filled: false,
            pen: Pen::solid(width),
        }
    }

    /// Horizontal text.
    pub fn text(at: Pos, size: f64, text: impl Into<String>, anchor: Anchor, bold: bool) -> Shape {
        Shape::Text {
            at,
            size,
            text: text.into(),
            anchor,
            bold,
            italic: false,
            rotation: Rotation::R0,
        }
    }

    /// Bounding box of the ink (line widths ignored; text by its Helvetica metrics).
    pub fn bounds(&self) -> Bounds {
        match self {
            Shape::Line { a, b, .. } => Bounds::of(&[*a, *b]),
            Shape::Path { points, .. } => Bounds::of(points),
            Shape::Rect { at, w, h, .. } => Bounds::of(&[*at, (at.0 + w, at.1 + h)]),
            Shape::Circle { at, r, .. } => Bounds::of(&[*at]).inflate(*r),
            Shape::Text {
                at,
                size,
                text,
                anchor,
                bold,
                rotation,
                ..
            } => {
                let w = text_width(&plain(text).0, *size, *bold);
                let x = match anchor {
                    Anchor::Start => 0.0,
                    Anchor::Middle => -w / 2.0,
                    Anchor::End => -w,
                };
                let corner = |dx: f64, dy: f64| {
                    let (dx, dy) = turn(*rotation, (dx, dy));
                    (at.0 + dx, at.1 + dy)
                };
                let (low, high) = (-DESCENT * size, ASCENT * size);
                Bounds::of(&[corner(x, low), corner(x + w, high)])
            }
        }
    }
}

/// What a shape is, in the terms of the schematic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Body,
    Pin,
    PinName,
    PinNumber,
    /// Text that is part of the library symbol's drawing.
    SymbolText,
    Refdes,
    Value,
    /// Another visible symbol field (name, footprint, manufacturer, MPN).
    Field,
    /// Placeholder of a symbol whose library definition is missing.
    MissingPart,
    Wire,
    Junction,
    /// Anchor dot of a net label.
    LabelAnchor,
    LabelText,
    /// Numbers of the other sheets a labelled net is on.
    SheetRef,
    /// Off-page connector outline.
    PortShape,
    /// Ground, chassis or rail glyph.
    PowerPort,
    NoConnect,
    Bus,
    BusEntry,
    BusName,
    /// Free sheet drawing.
    Drawing,
    /// Free sheet text.
    DrawingText,
    /// Border, zones and title block.
    Frame,
}

impl Role {
    /// Stable name, used as the SVG `class`.
    pub fn name(self) -> &'static str {
        match self {
            Role::Body => "body",
            Role::Pin => "pin",
            Role::PinName => "pin-name",
            Role::PinNumber => "pin-number",
            Role::SymbolText => "symbol-text",
            Role::Refdes => "refdes",
            Role::Value => "value",
            Role::Field => "field",
            Role::MissingPart => "missing-part",
            Role::Wire => "wire",
            Role::Junction => "junction",
            Role::LabelAnchor => "label-anchor",
            Role::LabelText => "label",
            Role::SheetRef => "sheet-ref",
            Role::PortShape => "port-shape",
            Role::PowerPort => "power-port",
            Role::NoConnect => "no-connect",
            Role::Bus => "bus",
            Role::BusEntry => "bus-entry",
            Role::BusName => "bus-name",
            Role::Drawing => "drawing",
            Role::DrawingText => "drawing-text",
            Role::Frame => "frame",
        }
    }
}

/// One shape of a sheet with the object it draws.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    /// EAK-IR id of the object; `None` for derived ink (junctions, the frame).
    pub object: Option<Id>,
    pub role: Role,
    pub shape: Shape,
}

/// Axis-aligned bounding box in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Bounds {
    /// Box around `points` (a zero box at the origin when there are none).
    pub fn of(points: &[Pos]) -> Bounds {
        let Some(&(x, y)) = points.first() else {
            return Bounds::new(0.0, 0.0, 0.0, 0.0);
        };
        let mut b = Bounds::new(x, y, x, y);
        for &(x, y) in points {
            b = b.union(Bounds::new(x, y, x, y));
        }
        b
    }

    pub const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Bounds {
        Bounds { x0, y0, x1, y1 }
    }

    pub fn union(self, o: Bounds) -> Bounds {
        Bounds {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    /// Grown by `d` on every side (shrunk when negative; may become empty).
    pub fn inflate(self, d: f64) -> Bounds {
        Bounds::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }

    /// Whether the interiors overlap. A line-thin box overlaps what it runs through.
    pub fn overlaps(&self, o: &Bounds) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }

    pub fn inside(&self, outer: &Bounds) -> bool {
        self.x0 >= outer.x0 && self.y0 >= outer.y0 && self.x1 <= outer.x1 && self.y1 <= outer.y1
    }

    pub fn area(&self) -> f64 {
        (self.x1 - self.x0).max(0.0) * (self.y1 - self.y0).max(0.0)
    }

    pub fn center(&self) -> Pos {
        ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }

    /// The box in canonical nanometres.
    pub fn to_rect(self) -> Rect {
        Rect {
            min: Point::mm(self.x0, self.y0),
            max: Point::mm(self.x1, self.y1),
        }
    }

    /// Length of the part of segment `a`-`b` that lies in the box.
    pub fn length_inside(&self, a: Pos, b: Pos) -> f64 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
        for (p, q) in [
            (-dx, a.0 - self.x0),
            (dx, self.x1 - a.0),
            (-dy, a.1 - self.y0),
            (dy, self.y1 - a.1),
        ] {
            if p < 0.0 {
                t0 = t0.max(q / p);
            } else if p > 0.0 {
                t1 = t1.min(q / p);
            } else if q < 0.0 {
                return 0.0;
            }
        }
        (t1 - t0).max(0.0) * (dx * dx + dy * dy).sqrt()
    }
}

/// Part of the text height above and below the baseline (Helvetica).
const ASCENT: f64 = 0.72;
const DESCENT: f64 = 0.21;

/// Helvetica advance widths (1/1000 em) of the printable ASCII characters 32..=126.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// Width of `text` at `size` mm; bold is taken as 6 % wider.
pub fn text_width(text: &str, size: f64, bold: bool) -> f64 {
    let em: f64 = text
        .chars()
        .map(|c| f64::from(HELVETICA[(c as usize).saturating_sub(32).min(94)]))
        .sum();
    em * size / 1000.0 * if bold { 1.06 } else { 1.0 }
}

/// A text without its overbar marks, and the byte ranges of it that get a bar.
fn plain(text: &str) -> (String, Vec<(usize, usize)>) {
    let (mut out, mut bars) = (String::new(), vec![]);
    let mut rest = text;
    while let Some((before, marked)) = rest.split_once("~{") {
        let Some((inside, after)) = marked.split_once('}') else {
            break;
        };
        out.push_str(before);
        bars.push((out.len(), out.len() + inside.len()));
        out.push_str(inside);
        rest = after;
    }
    out.push_str(rest);
    (out, bars)
}

fn turn(r: Rotation, (x, y): Pos) -> Pos {
    match r {
        Rotation::R0 => (x, y),
        Rotation::R90 => (-y, x),
        Rotation::R180 => (-x, -y),
        Rotation::R270 => (y, -x),
    }
}

/// A canonical point in millimetres.
pub fn pos(p: Point) -> Pos {
    (to_mm(p.x), to_mm(p.y))
}

const WIRE: f64 = 0.25;
const BUS: f64 = 0.7;
const BODY: f64 = 0.25;
const PIN: f64 = 0.2;
const DRAWING: f64 = 0.2;
const PIN_TEXT: f64 = 1.0;
const NAME_GAP: f64 = 0.5;
/// Distances of a pin name from the body edge, the first that clears the symbol's own graphics.
const NAME_GAPS: [f64; 4] = [NAME_GAP, 1.1, 1.8, 2.6];
const NUMBER_LIFT: f64 = 0.35;
/// Half the size of the cross on an unconnected pin; the pin number stays beyond it.
const CROSS: f64 = 0.6;
/// Size of the sheet numbers after a label, and how many are written out.
const SHEET_REF_TEXT: f64 = 1.1;
const SHEET_REFS: usize = 4;
const REFDES_TEXT: f64 = 1.8;
const TEXT: f64 = 1.6;
/// Distance between the lines of a symbol's stacked fields.
const LINE_STEP: f64 = 2.2;

/// Points along a counter-clockwise arc, at most 5 degrees apart.
fn arc_points(center: Point, radius: Nm, start_deg: f64, end_deg: f64) -> Vec<Point> {
    let mut sweep = (end_deg - start_deg).rem_euclid(360.0);
    if sweep <= 0.0 {
        sweep = 360.0;
    }
    let n = (sweep / 5.0).ceil().max(2.0) as usize;
    let r = radius as f64;
    (0..=n)
        .map(|i| {
            let a = (start_deg + sweep * i as f64 / n as f64).to_radians();
            let (dx, dy) = ((r * a.cos()).round(), (r * a.sin()).round());
            center.plus(Point::new(dx as Nm, dy as Nm))
        })
        .collect()
}

/// Shape of a graphic with every point mapped by `at`; `None` for a text.
fn graphic_shape(g: &Graphic, at: &dyn Fn(Point) -> Pos, width: f64) -> Option<Shape> {
    let path = |points: Vec<Pos>, closed: bool, filled: bool, s: &Stroke| Shape::Path {
        points,
        closed,
        filled,
        pen: Pen::of(s, width),
    };
    let all = |points: &[Point]| points.iter().map(|p| at(*p)).collect::<Vec<Pos>>();
    Some(match g {
        Graphic::Line { a, b, stroke } => Shape::Line {
            a: at(*a),
            b: at(*b),
            pen: Pen::of(stroke, width),
        },
        Graphic::Polyline { points, stroke } => path(all(points), false, false, stroke),
        Graphic::Polygon {
            points,
            fill,
            stroke,
        } => path(all(points), true, *fill, stroke),
        Graphic::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            stroke,
        } => {
            let points = arc_points(*center, *radius, *start_deg, *end_deg);
            path(all(&points), false, false, stroke)
        }
        Graphic::Circle {
            center,
            radius,
            fill,
            stroke,
        } => Shape::Circle {
            at: at(*center),
            r: to_mm(*radius),
            filled: *fill,
            pen: Pen::of(stroke, width),
        },
        Graphic::Rectangle {
            min,
            max,
            fill,
            stroke,
        } => {
            let b = Bounds::of(&[at(*min), at(*max)]);
            Shape::Rect {
                at: (b.x0, b.y0),
                w: b.x1 - b.x0,
                h: b.y1 - b.y0,
                filled: *fill,
                pen: Pen::of(stroke, width),
            }
        }
        Graphic::Text { .. } => return None,
    })
}

/// Placed body of a symbol: the extent of its graphics (texts excluded), or its body box when it
/// has none. Pins are not part of the body.
pub fn symbol_body(def: &SymbolDef, s: &SymbolInstance) -> Bounds {
    let at = |p: Point| pos(s.place(p));
    def.graphics
        .iter()
        .filter_map(|g| graphic_shape(g, &at, BODY))
        .map(|shape| shape.bounds())
        .reduce(Bounds::union)
        .unwrap_or_else(|| body_box(def, s))
}

fn body_box(def: &SymbolDef, s: &SymbolInstance) -> Bounds {
    let (w, h) = (def.body_half_w, def.body_half_h);
    Bounds::of(&[
        pos(s.place(Point::new(-w, -h))),
        pos(s.place(Point::new(w, h))),
    ])
}

/// A placed pin line.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedPin {
    pub number: String,
    /// Connection point.
    pub at: Point,
    /// Body end of the pin line (mm); equals `at` for a pin without length.
    pub inner: Pos,
}

impl PlacedPin {
    /// Unit direction from the connection point to the body, (0, 0) for a pin without length.
    pub fn direction(&self) -> Pos {
        let (ax, ay) = pos(self.at);
        let (dx, dy) = (self.inner.0 - ax, self.inner.1 - ay);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            (0.0, 0.0)
        } else {
            (dx / len, dy / len)
        }
    }
}

/// The pins of a placed symbol, in library order.
pub fn placed_pins(def: &SymbolDef, s: &SymbolInstance) -> Vec<PlacedPin> {
    let body = body_box(def, s);
    def.pins
        .iter()
        .map(|pin| {
            let at = s.place(pin.position);
            let (x, y) = pos(at);
            let inner = if pin.length > 0 {
                let d = match pin.orientation {
                    PinOrientation::Right => Point::new(pin.length, 0),
                    PinOrientation::Left => Point::new(-pin.length, 0),
                    PinOrientation::Up => Point::new(0, pin.length),
                    PinOrientation::Down => Point::new(0, -pin.length),
                };
                pos(s.place(pin.position.plus(d)))
            } else if def.graphics.is_empty() {
                (x.clamp(body.x0, body.x1), y.clamp(body.y0, body.y1))
            } else {
                (x, y)
            };
            PlacedPin {
                number: pin.number.clone(),
                at,
                inner,
            }
        })
        .collect()
}

/// Whether a net name reads as a ground (the canvas's rule for an unstyled power port).
pub fn looks_like_ground(name: &str) -> bool {
    let n = name.trim().to_ascii_uppercase();
    let base = n.strip_prefix(['A', 'D', 'P', 'S']).unwrap_or(&n);
    base.starts_with("GND")
        || n.starts_with("GND")
        || n.starts_with("VSS")
        || n.starts_with("EARTH")
        || n == "0V"
}

/// Whether a net name reads as a negative supply (`-12V`, `PACK-`, `VEE`): drawn pointing down.
pub fn looks_negative(name: &str) -> bool {
    let n = name.trim().to_ascii_uppercase();
    n.len() > 1 && (n.starts_with('-') || n.ends_with('-') || n.starts_with("VEE"))
}

/// Whether a power port stands on its conductor. Grounds and negative supplies hang below it.
pub fn points_up(l: &NetLabel) -> bool {
    power_style(l) == PowerStyle::Rail && !looks_negative(&l.name)
}

/// Glyph a power port draws: its own style, else ground for ground-like names, else a rail.
pub fn power_style(l: &NetLabel) -> PowerStyle {
    l.power_style.unwrap_or(if looks_like_ground(&l.name) {
        PowerStyle::Ground
    } else {
        PowerStyle::Rail
    })
}

/// Collects shapes with their object and role.
struct Sink {
    out: Vec<Drawn>,
}

impl Sink {
    /// Add a shape; the overbar marks of a text become lines.
    fn push(&mut self, object: Option<&Id>, role: Role, mut shape: Shape) {
        let mut lines = vec![];
        if let Shape::Text {
            at,
            size,
            text,
            anchor,
            bold,
            rotation,
            ..
        } = &mut shape
        {
            let (shown, bars) = plain(text);
            let wide = |s: &str| text_width(s, *size, *bold);
            let left = match anchor {
                Anchor::Start => 0.0,
                Anchor::Middle => -wide(&shown) / 2.0,
                Anchor::End => -wide(&shown),
            };
            for (from, to) in bars {
                let end = |i: usize| {
                    let (dx, dy) = turn(*rotation, (left + wide(&shown[..i]), 0.84 * *size));
                    (at.0 + dx, at.1 + dy)
                };
                lines.push(Shape::line(end(from), end(to), 0.08 * *size));
            }
            *text = shown;
        }
        self.out.push(Drawn {
            object: object.cloned(),
            role,
            shape,
        });
        for line in lines {
            self.push(object, role, line);
        }
    }
}

/// Every object of one sheet, in drawing order. `None` draws all objects (a project whose
/// schematic has no sheet record).
pub fn draw_sheet(p: &Project, sheet: Option<&str>) -> Vec<Drawn> {
    let sch = &p.schematic;
    let on = |id: &str| sheet.is_none_or(|s| s == id);
    let mut sink = Sink { out: vec![] };
    for g in sch.graphics.values().filter(|g| on(&g.sheet_id)) {
        sheet_graphic(&g.id, &g.graphic, &mut sink);
    }
    for b in sch.buses.values().filter(|b| on(&b.sheet_id)) {
        let points: Vec<Pos> = b.points.iter().map(|q| pos(*q)).collect();
        let Some(&(x, y)) = points.first() else {
            continue;
        };
        let path = Shape::Path {
            points,
            closed: false,
            filled: false,
            pen: Pen::solid(BUS),
        };
        sink.push(Some(&b.id), Role::Bus, path);
        let name = Shape::text((x + 0.6, y + 1.0), TEXT, &b.name, Anchor::Start, true);
        sink.push(Some(&b.id), Role::BusName, name);
    }
    for e in sch.bus_entries.values().filter(|e| on(&e.sheet_id)) {
        let line = Shape::line(pos(e.bus_point), pos(e.wire_point), WIRE);
        sink.push(Some(&e.id), Role::BusEntry, line);
    }
    let wires: Vec<_> = sch.wires.values().filter(|w| on(&w.sheet_id)).collect();
    for w in &wires {
        let line = Shape::line(pos(w.a), pos(w.b), WIRE);
        sink.push(Some(&w.id), Role::Wire, line);
    }
    let mut pins: Vec<PlacedPin> = vec![];
    let symbols: Vec<_> = sch.symbols.values().filter(|s| on(&s.sheet_id)).collect();
    for s in &symbols {
        if let Some(def) = p.library.get(&s.component_id) {
            pins.extend(placed_pins(&def.symbol, s));
        }
    }
    let segments: Vec<(Point, Point)> = wires.iter().map(|w| (w.a, w.b)).collect();
    let ends: Vec<Point> = pins.iter().map(|q| q.at).collect();
    for at in junctions(&segments, &ends) {
        sink.push(None, Role::Junction, Shape::dot(pos(at), 0.45));
    }
    for s in &symbols {
        eak_core::budget::checkpoint();
        symbol(p, s, &segments, &mut sink);
    }
    for l in sch.labels.values().filter(|l| on(&l.sheet_id)) {
        eak_core::budget::checkpoint();
        let body = pins
            .iter()
            .find(|q| q.at == l.position)
            .map_or_else(|| wire_direction(l.position, &segments), |q| q.direction());
        let on = |&(a, b): &(Point, Point)| {
            point_segment_distance(l.position, a, b) <= ON_SEGMENT_TOL_NM
        };
        let loose = !ends.contains(&l.position) && !segments.iter().any(on);
        label(l, body, loose, &mut sink);
    }
    for nc in sch.no_connects.values() {
        let Some(s) = sch.symbols.get(&nc.symbol_id) else {
            continue;
        };
        if !on(&s.sheet_id) {
            continue;
        }
        if let Some(at) = p.pin_position(s, &nc.pin) {
            let (x, y) = pos(at);
            for dy in [CROSS, -CROSS] {
                let line = Shape::line((x - CROSS, y - dy), (x + CROSS, y + dy), WIRE);
                sink.push(Some(&nc.id), Role::NoConnect, line);
            }
        }
    }
    if let Some(sheet) = sheet {
        sheet_references(p, sheet, &mut sink);
    }
    sink.out
}

/// Whether the ink of `shape` runs through `b`. An outline around it does not.
fn strikes(shape: &Shape, b: &Bounds) -> bool {
    let along = |points: &[Pos], closed: bool| {
        let last = points.last().zip(points.first()).filter(|_| closed);
        points
            .windows(2)
            .map(|w| (w[0], w[1]))
            .chain(last.map(|(a, z)| (*a, *z)))
            .any(|(a, z)| b.length_inside(a, z) > 0.0)
    };
    match shape {
        Shape::Line { a, b: z, .. } => along(&[*a, *z], false),
        Shape::Path {
            points,
            closed,
            filled: false,
            ..
        } => along(points, *closed),
        Shape::Rect {
            at: (x, y),
            w,
            h,
            filled: false,
            ..
        } => along(&[(*x, *y), (x + w, *y), (x + w, y + h), (*x, y + h)], true),
        Shape::Circle { filled: false, .. } => {
            let c = shape.bounds();
            c.overlaps(b) && !b.inside(&c)
        }
        _ => shape.bounds().overlaps(b),
    }
}

/// After each net label that reaches other sheets, their numbers, unless something is in the way.
fn sheet_references(p: &Project, sheet: &str, sink: &mut Sink) {
    let sch = &p.schematic;
    let order: Vec<&Id> = p.sheets_in_order().into_iter().map(|s| &s.id).collect();
    if order.len() < 2 {
        return;
    }
    let joins = |l: &&NetLabel| l.kind == LabelKind::Net && l.connects_globally();
    let mut on: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for l in sch.labels.values().filter(joins) {
        if let Some(n) = order.iter().position(|id| **id == l.sheet_id) {
            on.entry(l.name.trim()).or_default().push(n + 1);
        }
    }
    let own = order.iter().position(|id| *id == sheet).map(|n| n + 1);
    let page = sch.sheets.get(sheet).map(|s| {
        let rows = title_rows(s.format.as_ref()).len();
        (border(page_size(s)), title_block(page_size(s), rows).0)
    });
    let bodies: Vec<Bounds> = sch
        .symbols
        .values()
        .filter(|s| s.sheet_id == sheet)
        .filter_map(|s| Some(symbol_body(&p.library.get(&s.component_id)?.symbol, s)))
        .collect();
    for l in sch.labels.values().filter(joins) {
        if l.sheet_id != sheet {
            continue;
        }
        let mut others = on[l.name.trim()].clone();
        others.sort_unstable();
        others.dedup();
        others.retain(|n| Some(*n) != own);
        if others.is_empty() {
            continue;
        }
        let mut numbers: Vec<String> = others.iter().map(usize::to_string).collect();
        if numbers.len() > SHEET_REFS {
            let more = numbers.split_off(SHEET_REFS - 1).len();
            numbers.push(format!("+{more}"));
        }
        let mine = |d: &&Drawn| d.object.as_ref() == Some(&l.id);
        let name = sink.out.iter().filter(mine).find_map(|d| match &d.shape {
            Shape::Text {
                at,
                text,
                size,
                anchor,
                rotation,
                ..
            } => {
                let wide = text_width(text, *size, false);
                Some((*at, wide, *anchor, *rotation, d.shape.bounds()))
            }
            _ => None,
        });
        let Some((at, wide, anchor, rotation, name)) = name else {
            continue;
        };
        // On from the end of the name, past the point of an off-page port.
        let port = l.scope == NetScope::OffPage;
        let far = wide + if port { 2.1 } else { 0.5 };
        let far = if anchor == Anchor::End { -far } else { far };
        let (dx, dy) = turn(rotation, (far, 0.0));
        let shape = Shape::Text {
            at: (at.0 + dx, at.1 + dy),
            size: SHEET_REF_TEXT,
            text: format!("[{}]", numbers.join(",")),
            anchor,
            bold: false,
            italic: false,
            rotation,
        };
        // Nothing in or next to it, and no wire between it and the name.
        let room = shape.bounds().inflate(0.4);
        let whole = shape.bounds().union(name);
        let mut rest = sink.out.iter().filter(|d| !mine(d));
        let taken = bodies.iter().any(|b| b.overlaps(&room))
            || page.is_some_and(|(b, title)| !room.inside(&b) || title.overlaps(&room))
            || rest.any(|d| {
                let between = d.role == Role::Wire && strikes(&d.shape, &whole);
                between || strikes(&d.shape, &room)
            });
        if !taken {
            sink.push(Some(&l.id), Role::SheetRef, shape);
        }
    }
}

fn sheet_graphic(id: &Id, g: &Graphic, sink: &mut Sink) {
    if let Some(shape) = graphic_shape(g, &pos, DRAWING) {
        sink.push(Some(id), Role::Drawing, shape);
    } else if let Graphic::Text {
        position,
        text,
        size,
        rotation,
    } = g
    {
        let shape = Shape::Text {
            at: pos(*position),
            size: to_mm(*size),
            text: text.clone(),
            anchor: Anchor::Start,
            bold: false,
            italic: false,
            rotation: *rotation,
        };
        sink.push(Some(id), Role::DrawingText, shape);
    }
}

/// What one placed symbol draws while nothing is wired to it, texts included.
pub fn draw_symbol(p: &Project, s: &SymbolInstance) -> Vec<Drawn> {
    let mut sink = Sink { out: vec![] };
    symbol(p, s, &[], &mut sink);
    sink.out
}

/// What a label or port draws when it does not sit on a pin.
pub fn draw_label(l: &NetLabel) -> Vec<Drawn> {
    let mut sink = Sink { out: vec![] };
    label(l, (0.0, 0.0), false, &mut sink);
    sink.out
}

/// Points that need a junction dot: three or more connections meet and at least one is a wire.
/// A wire passing through counts as two.
pub fn junctions(wires: &[(Point, Point)], pins: &[Point]) -> Vec<Point> {
    let mut nodes: BTreeMap<Point, (usize, usize)> = BTreeMap::new();
    for &(a, b) in wires {
        for e in [a, b] {
            let n = nodes.entry(e).or_default();
            n.0 += 1;
            n.1 += 1;
        }
    }
    for &at in pins {
        nodes.entry(at).or_default().0 += 1;
    }
    nodes
        .into_iter()
        .filter(|&(at, (n, wire_ends))| {
            let passes = wires.iter().any(|&(a, b)| {
                a != at && b != at && point_segment_distance(at, a, b) < ON_SEGMENT_TOL_NM
            });
            let through = if passes { 2 } else { 0 };
            wire_ends + through > 0 && n + through >= 3
        })
        .map(|(at, _)| at)
        .collect()
}

/// Unit direction of the one wire that ends at `at`; (0, 0) when none or several do.
fn wire_direction(at: Point, wires: &[(Point, Point)]) -> Pos {
    let mut far = wires.iter().filter_map(|&(a, b)| {
        if a == at {
            Some(b)
        } else {
            (b == at).then_some(a)
        }
    });
    let (Some(to), None) = (far.next(), far.next()) else {
        return (0.0, 0.0);
    };
    let ((ax, ay), (bx, by)) = (pos(at), pos(to));
    let len = at.dist(to) / 1e6;
    if len < 1e-6 {
        (0.0, 0.0)
    } else {
        ((bx - ax) / len, (by - ay) / len)
    }
}

/// Draw a symbol; `wires` are the sheet's wires, whose ends on its pins its fields keep clear of.
fn symbol(p: &Project, s: &SymbolInstance, wires: &[(Point, Point)], sink: &mut Sink) {
    let id = Some(&s.id);
    let (cx, cy) = pos(s.position);
    let Some(def) = p.library.get(&s.component_id) else {
        let b = Bounds::new(cx - 2.0, cy - 1.5, cx + 2.0, cy + 1.5);
        sink.push(id, Role::MissingPart, Shape::frame(b, BODY));
        let text = format!("{} (missing part {})", s.refdes, s.component_id);
        let shape = Shape::text((cx, cy + 2.5), REFDES_TEXT, text, Anchor::Middle, false);
        sink.push(id, Role::Refdes, shape);
        return;
    };
    let sym = &def.symbol;
    let start = sink.out.len();
    let pins = placed_pins(sym, s);
    for pin in &pins {
        if pin.direction() != (0.0, 0.0) {
            let line = Shape::line(pos(pin.at), pin.inner, PIN);
            sink.push(id, Role::Pin, line);
        }
    }
    let at = |q: Point| pos(s.place(q));
    for g in &sym.graphics {
        if let Some(shape) = graphic_shape(g, &at, BODY) {
            sink.push(id, Role::Body, shape);
        } else if let Graphic::Text {
            position,
            text,
            size,
            rotation,
        } = g
        {
            // Turns with the symbol but is never mirrored or drawn upside down.
            let upright = (rotation.degrees() + s.rotation.degrees()) % 180 == 0;
            let shape = Shape::Text {
                at: at(*position),
                size: to_mm(*size),
                text: text.clone(),
                anchor: Anchor::Middle,
                bold: false,
                italic: false,
                rotation: if upright { Rotation::R0 } else { Rotation::R90 },
            };
            sink.push(id, Role::SymbolText, shape);
        }
    }
    if sym.graphics.is_empty() && sym.body_half_w > 0 && sym.body_half_h > 0 {
        sink.push(id, Role::Body, Shape::frame(body_box(sym, s), BODY));
    }
    let shapes = sink.out[start..].iter();
    let ink: Vec<Shape> = shapes
        .filter(|d| d.role == Role::Body)
        .map(|d| d.shape.clone())
        .collect();
    let crossed: Vec<&str> = p
        .schematic
        .no_connects
        .values()
        .filter(|n| n.symbol_id == s.id)
        .map(|n| n.pin.as_str())
        .collect();
    let same = |a: &PlacedPin, b: &PlacedPin| a.at == b.at && a.inner == b.inner;
    for (i, pin) in pins.iter().enumerate() {
        if pins[..i].iter().any(|q| same(q, pin)) {
            continue; // Drawn with the first pin at this point.
        }
        let stack = pins.iter().zip(&sym.pins).filter(|(q, _)| same(q, pin));
        let (mut names, mut numbers): (Vec<&str>, Vec<&str>) = (vec![], vec![]);
        let mut cross = false;
        for (_, d) in stack {
            cross |= crossed.contains(&d.number.as_str());
            // "~" and an empty name mean unnamed.
            let name = d.name.trim();
            if d.name_visible && !name.is_empty() && name != "~" && !names.contains(&name) {
                names.push(name);
            }
            if d.number_visible {
                numbers.push(&d.number);
            }
        }
        pin_texts(pin, &names.join("/"), &numbers, cross, &ink, id, sink);
    }
    let mut own: Vec<Bounds> = sink.out[start..].iter().map(|d| d.shape.bounds()).collect();
    // Room for a port on every pin that leaves up or down.
    own.extend(pins.iter().filter_map(|q| {
        let (_, dy) = q.direction();
        let (x, y) = pos(q.at);
        // `direction` points at the body.
        let far = |mm: f64| (x, y - dy.signum() * mm);
        let exit = Bounds::of(&[far(PORT_FROM), far(PORT_TO)]);
        let wide = Bounds::new(exit.x0 - PORT_HALF, exit.y0, exit.x1 + PORT_HALF, exit.y1);
        (pins.len() > 2 && dy.abs() > 0.5).then_some(wide)
    }));
    let attached: Vec<Bounds> = wires
        .iter()
        .filter(|(a, b)| {
            pins.iter()
                .any(|q| point_segment_distance(q.at, *a, *b) <= ON_SEGMENT_TOL_NM)
        })
        .map(|(a, b)| Bounds::of(&[pos(*a), pos(*b)]))
        .collect();
    let value = s.value_text();
    let fields = [
        (SymbolField::Refdes, Some(&s.refdes)),
        (SymbolField::Value, Some(&value)),
        (SymbolField::Name, Some(&def.name)),
        (SymbolField::Footprint, Some(&def.footprint.name)),
        (SymbolField::Manufacturer, def.manufacturer.as_ref()),
        (SymbolField::Mpn, def.mpn.as_ref()),
    ];
    let mut refdes = None;
    let mut below = vec![];
    for (field, text) in fields {
        let Some(text) = text.filter(|t| s.field_visible(field) && !t.trim().is_empty()) else {
            continue;
        };
        let role = match field {
            SymbolField::Refdes => Role::Refdes,
            SymbolField::Value => Role::Value,
            _ => Role::Field,
        };
        if let Some(place) = s.field_placement.get(&field) {
            let is_refdes = field == SymbolField::Refdes;
            let shape = Shape::Text {
                at: pos(s.position.plus(place.offset)),
                size: if is_refdes { REFDES_TEXT } else { TEXT },
                text: text.clone(),
                anchor: Anchor::Middle,
                bold: is_refdes,
                italic: false,
                rotation: place.rotation,
            };
            own.push(shape.bounds());
            sink.push(id, role, shape);
        } else if field == SymbolField::Refdes {
            refdes = Some(text.clone());
        } else {
            below.push((role, text.clone()));
        }
    }
    for (role, shape) in place_fields(symbol_body(sym, s), &own, &attached, refdes, &below) {
        sink.push(id, role, shape);
    }
}

/// Numbers of the pins at one point: all of them where they fit over the pin line, else the first
/// and how many more there are.
fn number_list(numbers: &[&str], length: f64) -> String {
    let all = numbers.join(",");
    match numbers {
        [first, _, ..] if text_width(&all, PIN_TEXT, false) > length => {
            format!("{first} +{}", numbers.len() - 1)
        }
        _ => all,
    }
}

/// Name and numbers of the pins at one point. `ink` is the drawing of the body; `cross` marks a
/// pin with a no-connect cross on its end.
fn pin_texts(
    pin: &PlacedPin,
    name: &str,
    numbers: &[&str],
    cross: bool,
    ink: &[Shape],
    id: Option<&Id>,
    k: &mut Sink,
) {
    let (ux, uy) = pin.direction();
    if (ux, uy) == (0.0, 0.0) {
        return;
    }
    let (ax, ay) = pos(pin.at);
    let (ix, iy) = pin.inner;
    let horizontal = ux.abs() >= uy.abs();
    let rotation = if horizontal {
        Rotation::R0
    } else {
        Rotation::R90
    };
    let text = |at: Pos, text: &str, anchor: Anchor| Shape::Text {
        at,
        size: PIN_TEXT,
        text: text.into(),
        anchor,
        bold: false,
        italic: false,
        rotation,
    };
    if !name.is_empty() {
        // Inside the body, reading away from the pin, centred on the pin line.
        let shift = PIN_TEXT * 0.35;
        let inside = |gap: f64| {
            let (x, y) = (ix + ux * gap, iy + uy * gap);
            let (at, forward) = if horizontal {
                ((x, y - shift), ux > 0.0)
            } else {
                ((x + shift, y), uy > 0.0)
            };
            text(at, name, if forward { Anchor::Start } else { Anchor::End })
        };
        let clear = |s: &Shape| {
            let b = s.bounds().inflate(-0.05);
            !ink.iter().any(|o| strikes(o, &b))
        };
        let best = NAME_GAPS.into_iter().map(inside).find(clear);
        k.push(id, Role::PinName, best.unwrap_or_else(|| inside(NAME_GAP)));
    }
    if !numbers.is_empty() {
        // Above (or left of) the middle of the pin line; past a cross, but not into the body.
        let length = ((ix - ax).powi(2) + (iy - ay).powi(2)).sqrt();
        let list = number_list(numbers, length);
        let half = text_width(&list, PIN_TEXT, false) / 2.0;
        let beyond = if cross { CROSS + 0.1 + half } else { 0.0 };
        let along = beyond.min(length - half).max(length / 2.0);
        let (mx, my) = (ax + ux * along, ay + uy * along);
        let at = if horizontal {
            (mx, my + NUMBER_LIFT)
        } else {
            (mx - NUMBER_LIFT, my)
        };
        k.push(id, Role::PinNumber, text(at, &list, Anchor::Middle));
    }
}

/// What a port on a pin takes: from and to how far beyond its tip, and to each side, mm.
const PORT_FROM: f64 = 0.5;
const PORT_TO: f64 = 3.0;
const PORT_HALF: f64 = 1.6;

/// Reference above and the other fields below the body. When a pin, its text or its wire is in the
/// way: all fields to the right, all to the left, above and below but right of the centre line,
/// all above from the left edge, else outside the whole symbol. Where nothing clears the wires, the symbol alone decides.
fn place_fields(
    body: Bounds,
    own: &[Bounds],
    wires: &[Bounds],
    refdes: Option<String>,
    below: &[(Role, String)],
) -> Vec<(Role, Shape)> {
    let (cx, cy) = body.center();
    let around = |b: Bounds, x: f64, anchor: Anchor| {
        let mut v = vec![];
        if let Some(r) = &refdes {
            let shape = Shape::text((x, b.y1 + 1.0), REFDES_TEXT, r, anchor, true);
            v.push((Role::Refdes, shape));
        }
        for (i, (role, t)) in below.iter().enumerate() {
            let at = (x, b.y0 - 2.5 - LINE_STEP * i as f64);
            v.push((*role, Shape::text(at, TEXT, t, anchor, false)));
        }
        v
    };
    let beside = |x: f64, anchor: Anchor| {
        let lines = below.len() + usize::from(refdes.is_some());
        let mut y = cy + LINE_STEP * lines as f64 / 2.0 - 1.6;
        let mut v = vec![];
        if let Some(r) = &refdes {
            let shape = Shape::text((x, y), REFDES_TEXT, r, anchor, true);
            v.push((Role::Refdes, shape));
            y -= LINE_STEP;
        }
        for (role, t) in below {
            v.push((*role, Shape::text((x, y), TEXT, t, anchor, false)));
            y -= LINE_STEP;
        }
        v
    };
    let stacked = || {
        let mut y = body.y1 + 1.0;
        let mut v = vec![];
        for (role, t) in below.iter().rev() {
            v.push((
                *role,
                Shape::text((body.x0, y), TEXT, t, Anchor::Start, false),
            ));
            y += LINE_STEP;
        }
        if let Some(r) = &refdes {
            let shape = Shape::text((body.x0, y), REFDES_TEXT, r, Anchor::Start, true);
            v.push((Role::Refdes, shape));
        }
        v
    };
    let all = own.iter().copied().fold(body, Bounds::union);
    let mut candidates = vec![
        around(body, cx, Anchor::Middle),
        beside(body.x1 + 1.0, Anchor::Start),
        beside(body.x0 - 1.0, Anchor::End),
        around(body, cx + 1.0, Anchor::Start),
        around(body, cx + PORT_HALF + 1.0, Anchor::Start),
        stacked(),
        around(all, cx, Anchor::Middle),
    ];
    let clear_of = |v: &[(Role, Shape)], ink: &[Bounds], graze: f64| {
        v.iter().all(|(_, shape)| {
            let b = shape.bounds().inflate(-graze);
            ink.iter().all(|o| !o.overlaps(&b))
        })
    };
    // Clear of the wires, or at least not struck through.
    let best = candidates
        .iter()
        .position(|v| clear_of(v, own, 0.0) && clear_of(v, wires, -TEXT_CLEAR))
        .or_else(|| {
            let mut all = candidates.iter();
            all.position(|v| clear_of(v, own, 0.0) && clear_of(v, wires, 0.05))
        })
        .or_else(|| candidates.iter().position(|v| clear_of(v, own, 0.0)))
        .unwrap_or(candidates.len() - 1);
    candidates.swap_remove(best)
}

/// Room between a wire and the reference or value of a part, mm: a stroke half as wide as this lies
/// on the edge of the text and looks like striking it through.
pub const TEXT_CLEAR: f64 = 0.3;

/// A net label or port. `body` is the direction from the label to the body of the symbol whose
/// pin it sits on, or along the wire it ends ((0, 0) for neither): a label without an orientation
/// of its own reads away from there. The point of a `loose` one, that touches no wire or pin, is
/// marked; on a wire the mark would read as a junction.
fn label(l: &NetLabel, body: Pos, loose: bool, sink: &mut Sink) {
    let id = Some(&l.id);
    let (x, y) = pos(l.position);
    if l.kind == LabelKind::Power {
        let style = power_style(l);
        let up = points_up(l);
        let turn = if style == PowerStyle::Rail && !up {
            -1.0
        } else {
            1.0
        };
        for ((x0, y0), (x1, y1)) in power_glyph(style) {
            let (from, to) = ((x + x0, y + turn * y0), (x + x1, y + turn * y1));
            sink.push(id, Role::PowerPort, Shape::line(from, to, WIRE));
        }
        let dy = match style {
            PowerStyle::Rail if up => 1.9,
            PowerStyle::Rail => -2.9,
            _ => -3.8,
        };
        let text = Shape::text((x, y + dy), TEXT, &l.name, Anchor::Middle, true);
        sink.push(id, Role::LabelText, text);
        return;
    }
    let grows = l.orientation.unwrap_or(if body.0 > 0.5 {
        LabelOrientation::Left
    } else {
        LabelOrientation::Right
    });
    // From "along the text, above it" to the sheet.
    let at = |(along, above): Pos| match grows {
        LabelOrientation::Right => (x + along, y + above),
        LabelOrientation::Left => (x - along, y + above),
        LabelOrientation::Up => (x - above, y + along),
        LabelOrientation::Down => (x - above, y - along),
    };
    let anchor = match grows {
        LabelOrientation::Right | LabelOrientation::Up => Anchor::Start,
        LabelOrientation::Left | LabelOrientation::Down => Anchor::End,
    };
    let rotation = match grows {
        LabelOrientation::Right | LabelOrientation::Left => Rotation::R0,
        LabelOrientation::Up | LabelOrientation::Down => Rotation::R90,
    };
    let name = |from: Pos, italic: bool| Shape::Text {
        at: at(from),
        size: TEXT,
        text: l.name.clone(),
        anchor,
        bold: false,
        italic,
        rotation,
    };
    if l.scope == NetScope::OffPage {
        let w = (text_width(&plain(&l.name).0, TEXT, false) + 1.2).max(2.0);
        let points = [
            (0.0, 0.0),
            (1.0, 1.2),
            (1.0 + w, 1.2),
            (2.0 + w, 0.0),
            (1.0 + w, -1.2),
            (1.0, -1.2),
        ];
        let outline = Shape::Path {
            points: points.into_iter().map(at).collect(),
            closed: true,
            filled: false,
            pen: Pen::solid(DRAWING),
        };
        sink.push(id, Role::PortShape, outline);
        sink.push(id, Role::LabelText, name((1.6, -0.55), false));
        return;
    }
    if loose {
        sink.push(id, Role::LabelAnchor, Shape::dot((x, y), 0.3));
    }
    // Below the point when the body is above it, else above.
    let below = l.orientation.is_none() && body.1 > 0.5;
    let from = (1.0, if below { -2.0 } else { 0.8 });
    let text = name(from, l.scope == NetScope::Local);
    sink.push(id, Role::LabelText, text);
}

/// Strokes of a power port relative to its connection point.
fn power_glyph(style: PowerStyle) -> Vec<(Pos, Pos)> {
    match style {
        PowerStyle::Ground => vec![
            ((0.0, 0.0), (0.0, -1.27)),
            ((-1.27, -1.27), (1.27, -1.27)),
            ((-0.8, -1.75), (0.8, -1.75)),
            ((-0.3, -2.23), (0.3, -2.23)),
        ],
        PowerStyle::Chassis => vec![
            ((0.0, 0.0), (0.0, -1.27)),
            ((-1.27, -1.27), (1.27, -1.27)),
            ((-1.27, -1.27), (-1.9, -2.2)),
            ((0.0, -1.27), (-0.63, -2.2)),
            ((1.27, -1.27), (0.63, -2.2)),
        ],
        PowerStyle::Rail => vec![((0.0, 0.0), (0.0, 1.27)), ((-1.27, 1.27), (1.27, 1.27))],
    }
}

/// Distance of the border from the sheet edge, mm.
pub const BORDER_MARGIN: f64 = 4.0;

/// Page size of a sheet in mm (a sheet is never drawn smaller than 100 x 60 mm).
pub fn page_size(s: &Sheet) -> Pos {
    (to_mm(s.width).max(100.0), to_mm(s.height).max(60.0))
}

/// The border rectangle of a page.
pub fn border((w, h): Pos) -> Bounds {
    Bounds::new(0.0, 0.0, w, h).inflate(-BORDER_MARGIN)
}

/// One row of the title block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleRow {
    /// Field `n` of the sheet's own drawing format.
    Field(usize),
    Project,
    Sheet,
    /// Revision and date.
    Revision,
    Date,
    Status,
    Hash,
    Tool,
}

/// Rows of the title block: the format's own fields, then what every exported page must carry
/// and the format does not already show.
pub fn title_rows(format: Option<&DrawingFormat>) -> Vec<TitleRow> {
    let fields = format.map(|f| f.title_block.as_slice()).unwrap_or_default();
    let has = |s: FieldSource| fields.iter().any(|f| f.value == s);
    let mut rows: Vec<TitleRow> = (0..fields.len()).map(TitleRow::Field).collect();
    if !has(FieldSource::ProjectName) {
        rows.push(TitleRow::Project);
    }
    let sheet = [
        FieldSource::SheetName,
        FieldSource::SheetNumber,
        FieldSource::SheetCount,
    ];
    if !sheet.into_iter().all(has) {
        rows.push(TitleRow::Sheet);
    }
    let dated = fields.iter().any(|f| f.label.trim() == "Date");
    if !has(FieldSource::ProjectRevision) {
        rows.push(TitleRow::Revision);
    } else if !dated {
        rows.push(TitleRow::Date);
    }
    rows.extend([TitleRow::Status, TitleRow::Hash, TitleRow::Tool]);
    rows
}

/// The title block (lower-right corner) for `rows` rows, and its row pitch.
pub fn title_block((w, h): Pos, rows: usize) -> (Bounds, f64) {
    let b = border((w, h));
    let rows = rows.max(1) as f64;
    let pitch = ((b.y1 - b.y0 - 2.4) / rows).min(4.6);
    let width = 96.0_f64.min(b.x1 - b.x0);
    let block = Bounds::new(b.x1 - width, b.y0, b.x1, b.y0 + pitch * rows + 2.4);
    (block, pitch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{builtin, NoConnect, Wire};

    fn place(p: &mut Project, id: &str, comp: &str, x: f64, y: f64, rotation: Rotation) {
        let sheet_id = p.first_sheet_id().cloned().expect("a sheet");
        let def = builtin::get(comp).expect("built-in part");
        p.library.insert(comp.into(), def);
        p.schematic.symbols.insert(
            id.into(),
            SymbolInstance {
                id: id.into(),
                sheet_id,
                component_id: comp.into(),
                refdes: id.to_uppercase(),
                value: "100n".into(),
                position: Point::mm(x, y),
                rotation,
                mirror: false,
                field_visibility: Default::default(),
                field_placement: Default::default(),
                tolerance_pct: None,
                pin_uses: Default::default(),
                converter_output: None,
            },
        );
    }

    fn add_label(p: &mut Project, id: &str, name: &str, (x, y): Pos, kind: LabelKind) {
        let sheet_id = p.first_sheet_id().cloned().expect("a sheet");
        p.schematic.labels.insert(
            id.into(),
            NetLabel {
                id: id.into(),
                sheet_id,
                name: name.into(),
                position: Point::mm(x, y),
                kind,
                scope: NetScope::Global,
                power_style: None,
                orientation: None,
            },
        );
    }

    fn draw(p: &Project) -> Vec<Drawn> {
        draw_sheet(p, p.first_sheet_id().map(String::as_str))
    }

    fn of(d: &[Drawn], id: &str, role: Role) -> Vec<Shape> {
        d.iter()
            .filter(|x| x.object.as_deref() == Some(id) && x.role == role)
            .map(|x| x.shape.clone())
            .collect()
    }

    /// Reference, value and label text never overlap the ink of the symbol they belong to, for
    /// every built-in part in every orientation.
    #[test]
    fn fields_stay_clear_of_their_own_symbol() {
        for def in builtin::components() {
            for turn in 0..4 {
                let rotation = Rotation::from_degrees(90 * turn).expect("quarter turn");
                let mut p = Project::new("t");
                place(&mut p, "u1", &def.id, 100.0, 100.0, rotation);
                let d = draw(&p);
                let is_field = |r: Role| matches!(r, Role::Refdes | Role::Value);
                for t in d.iter().filter(|x| is_field(x.role)) {
                    for o in d.iter().filter(|x| !is_field(x.role)) {
                        assert!(
                            !t.shape.bounds().overlaps(&o.shape.bounds()),
                            "{} {rotation:?}: {t:?} over {o:?}",
                            def.id
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_capacitor_is_two_plates_and_a_box_part_is_a_rectangle() {
        let mut p = Project::new("t");
        place(&mut p, "c1", "C_0603", 50.0, 50.0, Rotation::R0);
        let d = draw(&p);
        let body = of(&d, "c1", Role::Body);
        assert_eq!(body.len(), 2);
        assert!(body.iter().all(|s| !matches!(s, Shape::Rect { .. })));
        assert_eq!(of(&d, "c1", Role::Pin).len(), 2);
        // Passives hide their pin numbers in the library.
        assert!(of(&d, "c1", Role::PinNumber).is_empty());

        // Without graphics the body box is drawn, with stubs to its edge.
        let def = p.library.get_mut("C_0603").expect("in library");
        def.symbol.graphics.clear();
        for pin in &mut def.symbol.pins {
            pin.length = 0;
        }
        let d = draw(&p);
        let body = of(&d, "c1", Role::Body);
        assert!(matches!(body[..], [Shape::Rect { .. }]), "{body:?}");
        assert_eq!(of(&d, "c1", Role::Pin).len(), 2);
    }

    #[test]
    fn labels_read_away_from_the_body_and_ground_points_down() {
        let mut p = Project::new("t");
        place(&mut p, "r1", "R_0603", 50.0, 50.0, Rotation::R0);
        add_label(&mut p, "l1", "IN", (44.92, 50.0), LabelKind::Net);
        add_label(&mut p, "l2", "GND", (55.08, 50.0), LabelKind::Power);
        let d = draw(&p);
        let text = of(&d, "l1", Role::LabelText)[0].bounds();
        assert!(text.x1 < 44.92, "{text:?}");
        let glyph = of(&d, "l2", Role::PowerPort);
        assert_eq!(glyph.len(), 4);
        assert!(glyph.iter().all(|s| s.bounds().y1 <= 50.0));
        assert_eq!(power_style(&p.schematic.labels["l2"]), PowerStyle::Ground);
        assert!(["AGND", "0V", "GND_PWR"].into_iter().all(looks_like_ground));
        assert!(!["+3V3", "SDA"].into_iter().any(looks_like_ground));
    }

    fn texts(shapes: &[Shape]) -> Vec<&str> {
        let of_text = shapes.iter().filter_map(|s| match s {
            Shape::Text { text, .. } => Some(text.as_str()),
            _ => None,
        });
        of_text.collect()
    }

    #[test]
    fn an_active_low_name_gets_a_bar_and_no_marks() {
        assert_eq!(plain("~{FLT}/OC"), ("FLT/OC".into(), vec![(0, 3)]));
        assert_eq!(plain("A~{B}C~{D}"), ("ABCD".into(), vec![(1, 2), (3, 4)]));
        assert_eq!(plain("~{open"), ("~{open".into(), vec![]));
        let mut p = Project::new("t");
        add_label(&mut p, "l1", "~{FLT}", (50.0, 50.0), LabelKind::Net);
        add_label(&mut p, "l2", "FLT", (90.0, 50.0), LabelKind::Net);
        place(&mut p, "u1", "LMR33630_HSOIC-8", 150.0, 100.0, Rotation::R0);
        let def = p.library.get_mut("LMR33630_HSOIC-8").expect("in library");
        def.symbol.pins[3].name = "~{PG}".into();
        let d = draw(&p);
        let (marked, simple) = (of(&d, "l1", Role::LabelText), of(&d, "l2", Role::LabelText));
        assert_eq!((texts(&marked), marked.len()), (vec!["FLT"], 2));
        let (text, bar) = (marked[0].bounds(), marked[1].bounds());
        let same = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let wide = |b: Bounds| b.x1 - b.x0;
        assert!(same(wide(text), wide(simple[0].bounds())));
        assert!(same(bar.x0, text.x0) && same(bar.x1, text.x1) && bar.y0 > text.y1);
        assert!(texts(&of(&d, "u1", Role::PinName)).contains(&"PG"));
        assert_eq!(
            p.schematic.labels["l1"].name, "~{FLT}",
            "the net keeps its name"
        );
    }

    #[test]
    fn pins_at_one_point_are_named_once_and_names_clear_the_graphics() {
        let mut p = Project::new("t");
        place(&mut p, "u1", "LMR33630_HSOIC-8", 100.0, 100.0, Rotation::R0);
        let def = p.library.get_mut("LMR33630_HSOIC-8").expect("in library");
        let first = def.symbol.pins[0].clone();
        for n in 20..28 {
            let number = n.to_string();
            def.symbol.pins.push(eak_core::SymbolPin {
                number,
                ..first.clone()
            });
        }
        let d = draw(&p);
        let (names, numbers) = (of(&d, "u1", Role::PinName), of(&d, "u1", Role::PinNumber));
        let named = texts(&names);
        assert_eq!(named.iter().filter(|n| **n == first.name).count(), 1);
        assert!(texts(&numbers).contains(&"1 +8"), "{numbers:?}");
        assert_eq!(number_list(&["1", "3"], 2.54), "1,3");
        for all in [&names, &numbers] {
            for (i, a) in all.iter().enumerate() {
                let hit = all[i + 1..]
                    .iter()
                    .any(|b| b.bounds().overlaps(&a.bounds()));
                assert!(!hit, "{a:?}");
            }
        }

        // A contact drawn at the end of the pin pushes the name further in.
        let pin = PlacedPin {
            number: "1".into(),
            at: Point::mm(0.0, 0.0),
            inner: (2.54, 0.0),
        };
        let contact = Shape::frame(Bounds::new(2.54, -0.25, 3.4, 0.25), BODY);
        let mut k = Sink { out: vec![] };
        pin_texts(
            &pin,
            "D+",
            &["1"],
            false,
            std::slice::from_ref(&contact),
            None,
            &mut k,
        );
        assert!(!strikes(&contact, &k.out[0].shape.bounds()));
    }

    #[test]
    fn the_cross_of_an_unconnected_pin_leaves_its_number_free() {
        let mut p = Project::new("t");
        place(&mut p, "u1", "LMR33630_HSOIC-8", 100.0, 100.0, Rotation::R0);
        let def = p.library.get_mut("LMR33630_HSOIC-8").expect("in library");
        def.symbol.pins[1].number = "102".into();
        for pin in ["1", "102"] {
            let nc = NoConnect {
                id: format!("n{pin}"),
                symbol_id: "u1".into(),
                pin: pin.into(),
            };
            p.schematic.no_connects.insert(nc.id.clone(), nc);
        }
        let d = draw(&p);
        for number in of(&d, "u1", Role::PinNumber) {
            for id in ["n1", "n102"] {
                let cross = of(&d, id, Role::NoConnect);
                assert_eq!(cross.len(), 2);
                assert!(!cross.iter().any(|c| strikes(c, &number.bounds())));
            }
        }
    }

    #[test]
    fn a_label_names_the_other_sheets_of_its_net() {
        let mut p = Project::new("t");
        let first = p.first_sheet_id().cloned().expect("a sheet");
        for n in 1..3 {
            let mut s = p.schematic.sheets[&first].clone();
            (s.id, s.order) = (format!("s{n}"), s.order + n);
            p.schematic.sheets.insert(s.id.clone(), s);
        }
        add_label(&mut p, "l1", "SDA", (50.0, 50.0), LabelKind::Net);
        add_label(&mut p, "l2", "ONLY", (50.0, 60.0), LabelKind::Net);
        add_label(&mut p, "l3", "3V3", (50.0, 70.0), LabelKind::Power);
        for (id, name, kind, sheet) in [
            ("m1", "SDA", LabelKind::Net, "s1"),
            ("m2", "SDA", LabelKind::Net, "s2"),
            ("m3", "3V3", LabelKind::Power, "s1"),
        ] {
            add_label(&mut p, id, name, (50.0, 50.0), kind);
            let l = p.schematic.labels.get_mut(id).expect("label");
            l.sheet_id = sheet.into();
        }
        let refs = |p: &Project, id: &str| of(&draw(p), id, Role::SheetRef);
        assert_eq!(texts(&refs(&p, "l1")), ["[2,3]"]);
        assert!(refs(&p, "l2").is_empty() && refs(&p, "l3").is_empty());
        let name = of(&draw(&p), "l1", Role::LabelText)[0].bounds();
        assert!(refs(&p, "l1")[0].bounds().x0 > name.x1);
        let l = p.schematic.labels.get_mut("l1").expect("label");
        l.scope = NetScope::OffPage;
        let port = of(&draw(&p), "l1", Role::PortShape)[0].bounds();
        assert!(refs(&p, "l1")[0].bounds().x0 > port.x1);
        let l = p.schematic.labels.get_mut("l1").expect("label");
        l.scope = NetScope::Local;
        assert!(
            refs(&p, "l1").is_empty(),
            "a local label stays on its sheet"
        );
        // A wire under the name does not matter; anything where the numbers go does.
        let l = p.schematic.labels.get_mut("l1").expect("label");
        (l.scope, l.orientation) = (NetScope::Global, Some(LabelOrientation::Right));
        let wire = Wire {
            id: "w1".into(),
            sheet_id: first,
            a: Point::mm(50.0, 50.0),
            b: Point::mm(80.0, 50.0),
        };
        p.schematic.wires.insert(wire.id.clone(), wire);
        assert_eq!(texts(&refs(&p, "l1")), ["[2,3]"]);
        add_label(&mut p, "l4", "OTHER", (55.0, 50.0), LabelKind::Net);
        let l = p.schematic.labels.get_mut("l4").expect("label");
        l.orientation = Some(LabelOrientation::Right);
        assert!(refs(&p, "l1").is_empty());
    }

    /// ADR-0084: a label's own orientation decides which way its name grows; without one it reads
    /// away from the wire it ends.
    #[test]
    fn a_label_grows_in_its_orientation_or_away_from_its_wire() {
        let (x, y) = (50.0, 50.0);
        let mut p = Project::new("t");
        add_label(&mut p, "l1", "RESET", (x, y), LabelKind::Net);
        let text = |p: &Project| of(&draw(p), "l1", Role::LabelText)[0].bounds();
        assert!(text(&p).x0 > x, "free label: to the right");
        let sheet_id = p.first_sheet_id().cloned().expect("a sheet");
        let wire = Wire {
            id: "w1".into(),
            sheet_id,
            a: Point::mm(x, y),
            b: Point::mm(x + 10.0, y),
        };
        p.schematic.wires.insert("w1".into(), wire);
        assert!(text(&p).x1 < x, "away from the wire on its right");
        for scope in [NetScope::Global, NetScope::OffPage] {
            for grows in [
                LabelOrientation::Right,
                LabelOrientation::Left,
                LabelOrientation::Up,
                LabelOrientation::Down,
            ] {
                let l = p.schematic.labels.get_mut("l1").expect("label");
                (l.orientation, l.scope) = (Some(grows), scope);
                let b = text(&p);
                let clear = match grows {
                    LabelOrientation::Right => b.x0 > x,
                    LabelOrientation::Left => b.x1 < x,
                    LabelOrientation::Up => b.y0 > y,
                    LabelOrientation::Down => b.y1 < y,
                };
                assert!(clear, "{scope:?} {grows:?}: {b:?}");
            }
        }
    }

    /// ADR-0084: a moved field is centred on its offset; the others keep clear of the wires on the
    /// symbol's pins.
    #[test]
    fn fields_follow_their_placement_and_avoid_attached_wires() {
        let mut p = Project::new("t");
        place(&mut p, "r1", "R_0603", 50.0, 50.0, Rotation::R0);
        let s = p.schematic.symbols.get_mut("r1").expect("symbol");
        let moved = eak_core::FieldPlacement {
            offset: Point::mm(0.0, 10.0),
            rotation: Rotation::R90,
        };
        s.field_placement.insert(SymbolField::Refdes, moved);
        match &of(&draw(&p), "r1", Role::Refdes)[0] {
            Shape::Text {
                at,
                anchor,
                rotation,
                ..
            } => {
                assert_eq!((*anchor, *rotation), (Anchor::Middle, Rotation::R90));
                assert!((at.0 - 50.0).abs() < 1e-9 && (at.1 - 60.0).abs() < 1e-9);
            }
            other => panic!("not a text: {other:?}"),
        }

        // An upright resistor has its fields on the right; a wire there sends them to the left.
        place(&mut p, "r2", "R_0603", 100.0, 50.0, Rotation::R90);
        let value = |p: &Project| of(&draw(p), "r2", Role::Value)[0].bounds();
        assert!(value(&p).x0 > 100.0);
        let sheet_id = p.first_sheet_id().cloned().expect("a sheet");
        let pin = p.pin_position(&p.schematic.symbols["r2"], "1");
        let wire = Wire {
            id: "w1".into(),
            sheet_id,
            a: pin.expect("pin 1"),
            b: Point::mm(110.0, 50.0),
        };
        p.schematic.wires.insert("w1".into(), wire);
        assert!(value(&p).x1 < 100.0);
    }

    #[test]
    fn junctions_need_three_connections_and_a_wire() {
        let q = Point::mm;
        let through = [(q(0.0, 0.0), q(20.0, 0.0)), (q(10.0, 0.0), q(10.0, 5.0))];
        assert_eq!(junctions(&through, &[]), vec![q(10.0, 0.0)]);
        let corner = [(q(0.0, 0.0), q(10.0, 0.0)), (q(10.0, 0.0), q(10.0, 5.0))];
        assert!(junctions(&corner, &[]).is_empty());
        assert_eq!(junctions(&corner, &[q(10.0, 0.0)]), vec![q(10.0, 0.0)]);
        // Crossing wires are not joined, and neither are pins that only touch each other.
        let cross = [(q(0.0, 0.0), q(20.0, 0.0)), (q(10.0, -5.0), q(10.0, 5.0))];
        assert!(junctions(&cross, &[]).is_empty());
        assert!(junctions(&[], &[q(1.0, 1.0); 3]).is_empty());
    }

    #[test]
    fn wires_and_no_connects_carry_their_ids() {
        let mut p = Project::new("t");
        place(&mut p, "r1", "R_0603", 50.0, 50.0, Rotation::R0);
        let sheet_id = p.first_sheet_id().cloned().expect("a sheet");
        p.schematic.wires.insert(
            "w1".into(),
            Wire {
                id: "w1".into(),
                sheet_id,
                a: Point::mm(30.0, 50.0),
                b: Point::mm(44.92, 50.0),
            },
        );
        p.schematic.no_connects.insert(
            "n1".into(),
            NoConnect {
                id: "n1".into(),
                symbol_id: "r1".into(),
                pin: "2".into(),
            },
        );
        let d = draw(&p);
        assert_eq!(of(&d, "w1", Role::Wire).len(), 1);
        assert_eq!(of(&d, "n1", Role::NoConnect).len(), 2);
        assert!(draw_sheet(&p, Some("another sheet")).is_empty());
    }

    #[test]
    fn segment_length_inside_a_box() {
        let b = Bounds::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(b.length_inside((-5.0, 5.0), (5.0, 5.0)), 5.0);
        assert_eq!(b.length_inside((-5.0, 5.0), (-1.0, 5.0)), 0.0);
        assert_eq!(b.length_inside((-5.0, 11.0), (15.0, 11.0)), 0.0);
        assert_eq!(b.length_inside((2.0, 2.0), (2.0, 4.0)), 2.0);
    }

    #[test]
    fn title_rows_add_only_what_the_format_does_not_show() {
        assert_eq!(title_rows(None).len(), 6);
        let rows = title_rows(Some(&DrawingFormat::standard()));
        assert!(rows.contains(&TitleRow::Date) && !rows.contains(&TitleRow::Project));
        assert!(!rows.contains(&TitleRow::Sheet) && !rows.contains(&TitleRow::Revision));
        let (block, pitch) = title_block((297.0, 210.0), 6);
        assert_eq!(pitch, 4.6);
        assert!(block.inside(&border((297.0, 210.0))));
    }
}
