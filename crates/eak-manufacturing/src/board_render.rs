//! Board pictures (ADR-0085): the board as an engineer looks at it, one [`Picture`] per view,
//! written as SVG or PNG by [`crate::picture`].
//!
//! All geometry comes from [`BoardGeometry`], the value DRC, connectivity and the 3D scene read
//! (ADR-0052), and from `silk::mask_openings`, which matches the soldermask Gerber. Nothing is
//! derived again here, so what is drawn is what is checked and fabricated.
//!
//! A view of a bottom-side layer, and the bottom view, is mirrored left to right: it shows the
//! board as seen from below, with readable bottom legend. Every other view is seen from above.
//! The rulers carry board coordinates in millimetres in both cases.

use crate::picture::{Element, Group, Ink, Label, Mark, Picture, Rgb};
use crate::schematic_doc::num;
use eak_core::geom::to_mm;
use eak_core::{CopperLayer, Point, Project, Rect, Side, Stackup, Zone};
use eak_engineering::board::{BoardGeometry, Hole};
use eak_engineering::copper::{Connectivity, CopperItem, Core, ItemKind, Shape};
use eak_engineering::schematic_draw::{text_width, Anchor, Bounds, Pos};
use eak_engineering::silk;
use serde::Serialize;
use std::collections::BTreeSet;

const BACKGROUND: Rgb = [16, 19, 24];
const SUBSTRATE: Rgb = [24, 44, 38];
const TOP: Rgb = [200, 52, 52];
const BOTTOM: Rgb = [77, 127, 196];
const INNER: [Rgb; 6] = [
    [127, 200, 127],
    [206, 125, 44],
    [79, 203, 203],
    [219, 98, 139],
    [167, 165, 198],
    [194, 194, 0],
];
const VIA: Rgb = [201, 184, 122];
const SILK: Rgb = [236, 236, 225];
const MASK: Rgb = [176, 96, 190];
const EDGE: Rgb = [214, 217, 222];
const KEEP_OUT: Rgb = [255, 128, 128];
const RATSNEST: Rgb = [255, 233, 64];
const HIGHLIGHT: Rgb = [255, 64, 240];
const DRC_ERROR: Rgb = [255, 140, 0];
const DRC_OTHER: Rgb = [120, 230, 255];
const TEXT: Rgb = [240, 242, 245];
const DIM: Rgb = [160, 167, 178];
const DARK: Rgb = [12, 14, 18];

/// Opacity of a copper layer where several are drawn over each other.
const STACKED: f64 = 0.65;
/// Opacity of a zone fill where several layers are drawn over each other.
const POUR: f64 = 0.35;
/// Opacity of copper outside the highlighted nets.
const FADED: f64 = 0.35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Everything on the top side, seen from above.
    Top,
    /// Everything on the bottom side, seen from below.
    Bottom,
    /// Every copper layer, seen through the board from above.
    All,
    Copper(CopperLayer),
    Silk(Side),
    Mask(Side),
    Drills,
    Outline,
}

impl View {
    /// Every single-layer view of a board, in stack order.
    pub fn layers(stackup: &Stackup) -> Vec<View> {
        let mut out = vec![View::Silk(Side::Top), View::Mask(Side::Top)];
        out.extend(stackup.layer_ids().into_iter().map(View::Copper));
        out.extend([View::Mask(Side::Bottom), View::Silk(Side::Bottom)]);
        out.extend([View::Drills, View::Outline]);
        out
    }

    /// `top`, `bottom`, `all` or `layer:<name>`.
    pub fn name(self) -> String {
        let layer = match self {
            View::Top => return "top".into(),
            View::Bottom => return "bottom".into(),
            View::All => return "all".into(),
            View::Copper(l) => l.name(),
            View::Silk(Side::Top) => "F.Silkscreen".into(),
            View::Silk(Side::Bottom) => "B.Silkscreen".into(),
            View::Mask(Side::Top) => "F.Mask".into(),
            View::Mask(Side::Bottom) => "B.Mask".into(),
            View::Drills => "drills".into(),
            View::Outline => "outline".into(),
        };
        format!("layer:{layer}")
    }

    /// The view called `name` on this board, ignoring case.
    pub fn parse(name: &str, stackup: &Stackup) -> Option<View> {
        let want = name.trim();
        [View::Top, View::Bottom, View::All]
            .into_iter()
            .chain(View::layers(stackup))
            .find(|v| v.name().eq_ignore_ascii_case(want))
    }

    /// Seen from below, so mirrored left to right.
    pub fn mirrored(self) -> bool {
        matches!(
            self,
            View::Bottom
                | View::Copper(CopperLayer::Bottom)
                | View::Silk(Side::Bottom)
                | View::Mask(Side::Bottom)
        )
    }

    /// Copper layers drawn, lowest first.
    fn copper(self, stackup: &Stackup) -> Vec<CopperLayer> {
        match self {
            View::Top => vec![CopperLayer::Top],
            View::Bottom => vec![CopperLayer::Bottom],
            View::All => stackup.layer_ids().into_iter().rev().collect(),
            View::Copper(l) => vec![l],
            _ => vec![],
        }
    }

    /// Sides whose legend is drawn.
    fn silk(self) -> Vec<Side> {
        match self {
            View::Top => vec![Side::Top],
            View::Bottom => vec![Side::Bottom],
            View::Silk(s) => vec![s],
            _ => vec![],
        }
    }

    /// Whether the parts on `side` are named.
    fn names_parts_on(self, side: Side) -> bool {
        match self {
            View::Top | View::Copper(CopperLayer::Top) => side == Side::Top,
            View::Bottom | View::Copper(CopperLayer::Bottom) => side == Side::Bottom,
            View::Mask(s) => side == s,
            View::All | View::Copper(_) | View::Drills => true,
            View::Silk(_) | View::Outline => false,
        }
    }

    fn title(self) -> String {
        let what = match self {
            View::Top => "TOP SIDE".to_string(),
            View::Bottom => "BOTTOM SIDE".to_string(),
            View::All => "ALL COPPER LAYERS".to_string(),
            _ => self.name(),
        };
        if self.mirrored() {
            format!("{what} - seen from below (mirrored left to right)")
        } else {
            format!("{what} - seen from above")
        }
    }
}

/// A place to point at, such as a DRC finding.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    /// Finding id; the `data-id` in the SVG.
    pub id: String,
    /// Short text beside the marker.
    pub label: String,
    pub at: Point,
    pub error: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Options {
    /// Nets to draw in the highlight colour, with all other copper faded.
    pub highlight: BTreeSet<String>,
    pub ratsnest: bool,
    pub markers: Vec<Marker>,
    /// Draw this part of the board only.
    pub region: Option<Rect>,
    /// Widen the picture to the parts that wait beside the board (`eak_core::placed`).
    pub include_unplaced: bool,
}

/// What one view shows. `tracks`, `vias` and `zones` count objects on the drawn copper layers;
/// `unrouted` counts the missing connections of the whole board, drawn or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Stats {
    pub tracks: usize,
    pub vias: usize,
    pub zones: usize,
    pub holes: usize,
    pub unrouted: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardPicture {
    pub view: View,
    pub picture: Picture,
    pub stats: Stats,
}

/// The zones that are declared and have no copper, each with the reason.
pub fn unfilled<'a>(p: &'a Project, geo: &BoardGeometry) -> Vec<(&'a Zone, &'static str)> {
    let why = |z: &Zone| {
        let view = geo.fill_views.iter().find(|v| v.zone_id == z.id);
        if !p.pcb.board.stackup.contains(z.layer) {
            return Some("the stack-up does not have its layer");
        }
        match view {
            None => Some("its outline is no usable polygon"),
            Some(v) if !v.rects.is_empty() => None,
            Some(v) if v.removed_islands > 0 => {
                Some("it touches no pad, track or via of its net on this layer, so its fill was removed")
            }
            Some(_) => Some("nothing is left of it after clearances, keep-outs and the board edge"),
        }
    };
    let zones = p.pcb.zones.values();
    zones.filter_map(|z| Some((z, why(z)?))).collect()
}

/// The box around everything there is to draw; `None` for a board with no outline and no object.
pub fn extent(p: &Project, geo: &BoardGeometry, markers: &[Marker]) -> Option<Rect> {
    fn points(pts: &[Point]) -> Option<Rect> {
        Rect::from_points(pts)
    }
    let mut boxes: Vec<Rect> = vec![];
    boxes.extend(points(&geo.outline));
    boxes.extend(geo.cutouts.iter().filter_map(|c| points(c)));
    boxes.extend(geo.copper.iter().map(|i| i.shape.bbox()));
    boxes.extend(p.pcb.zones.values().filter_map(|z| points(&z.outline)));
    boxes.extend(p.pcb.regions.values().filter_map(|r| points(&r.outline)));
    for s in geo.silk.top.iter().chain(&geo.silk.bottom) {
        boxes.push(s.shape().bbox());
    }
    for fp in p.pcb.footprints.values() {
        boxes.extend(points(&[fp.position]));
    }
    boxes.extend(markers.iter().filter_map(|m| points(&[m.at])));
    boxes.into_iter().reduce(|a, b| a.union(&b))
}

/// The part of the board a picture shows: the asked region, else the board with every part that
/// stands on it. Parts still waiting beside the board would shrink it beyond reading, so they are
/// left out unless asked for. Without an outline, everything there is.
pub fn frame(p: &Project, geo: &BoardGeometry, o: &Options) -> Option<Rect> {
    if o.region.is_some() {
        return o.region;
    }
    if o.include_unplaced || geo.outline.len() < 3 {
        return extent(p, geo, &o.markers);
    }
    let waiting = p.unplaced();
    let fps = p.pcb.footprints.values();
    let placed = fps.filter(|f| !waiting.contains(&f.id));
    let boxes = placed.map(|f| p.footprint_box(f));
    let board = Rect::from_points(&geo.outline)?;
    Some(boxes.fold(board, |a, b| a.union(&b)))
}

/// Largest of 1, 2 or 5 times a power of ten that is not above `v`.
fn nice(v: f64) -> f64 {
    let power = 10f64.powi(v.log10().floor() as i32);
    let lead = [5.0, 2.0].into_iter().find(|m| v >= m * power);
    lead.unwrap_or(1.0) * power
}

/// Where the board lies on the picture.
struct Frame {
    /// Drawn part of the board in millimetres (Y up).
    area: Bounds,
    mirror: bool,
    /// Picture position of the area's upper-left corner.
    left: f64,
    top: f64,
    /// One hundredth of the area's long side: the unit of text and annotation sizes.
    u: f64,
}

impl Frame {
    fn map(&self, (x, y): Pos) -> Pos {
        let across = if self.mirror {
            self.area.x1 - x
        } else {
            x - self.area.x0
        };
        (self.left + across, self.top + self.area.y1 - y)
    }

    fn at(&self, p: Point) -> Pos {
        self.map((to_mm(p.x), to_mm(p.y)))
    }

    fn all(&self, pts: &[Point]) -> Vec<Pos> {
        pts.iter().map(|q| self.at(*q)).collect()
    }

    /// A closed polygon.
    fn area_mark(&self, pts: &[Point], ink: Ink) -> Mark {
        Mark::Path {
            parts: vec![self.all(pts)],
            closed: true,
            ink,
        }
    }

    /// A copper, hole or mask shape: its core grown by its radius.
    fn shape(&self, s: &Shape, colour: Rgb) -> Mark {
        let r = s.radius / 1e6;
        match &s.core {
            Core::Segment(a, b) if a == b => Mark::Circle {
                at: self.at(*a),
                r,
                ink: Ink::fill(colour),
            },
            Core::Segment(a, b) => Mark::Path {
                parts: vec![self.all(&[*a, *b])],
                closed: false,
                ink: Ink::line(colour, 2.0 * r),
            },
            Core::Polygon(pts) => {
                let mut ink = Ink::fill(colour);
                if r > 0.0 {
                    ink.stroke = Some((colour, 2.0 * r));
                }
                self.area_mark(pts, ink)
            }
        }
    }
}

fn group(name: impl Into<String>, opacity: f64, elements: Vec<Element>) -> Group {
    Group {
        name: name.into(),
        opacity,
        elements,
    }
}

fn label(at: Pos, size: f64, text: impl Into<String>, anchor: Anchor, colour: Rgb) -> Label {
    Label {
        at,
        size,
        text: text.into(),
        anchor,
        bold: false,
        italic: false,
        turn: 0,
        colour,
        halo: None,
    }
}

fn mix(a: Rgb, b: Rgb, part: f64) -> Rgb {
    let one = |i: usize| f64::from(a[i]) * (1.0 - part) + f64::from(b[i]) * part;
    [0, 1, 2].map(|i| one(i).round() as u8)
}

fn layer_colour(layer: CopperLayer) -> Rgb {
    match layer {
        CopperLayer::Top => TOP,
        CopperLayer::Bottom => BOTTOM,
        CopperLayer::Inner(n) => INNER[usize::from(n.max(1) - 1) % INNER.len()],
    }
}

struct Painter<'a> {
    p: &'a Project,
    geo: &'a BoardGeometry,
    rats: &'a Connectivity,
    o: &'a Options,
    view: View,
    frame: Frame,
    layers: Vec<CopperLayer>,
    /// Something lies outside the frame.
    cropped: bool,
}

/// Draw one view. `rats` is the connectivity of `geo`. Fails when there is nothing to draw.
pub fn render(
    p: &Project,
    geo: &BoardGeometry,
    rats: &Connectivity,
    view: View,
    o: &Options,
) -> Result<BoardPicture, String> {
    const EMPTY: &str = "the board is empty: it has no outline, footprint or copper to draw";
    let shown = frame(p, geo, o).ok_or(EMPTY)?;
    let all = extent(p, geo, &o.markers).ok_or(EMPTY)?;
    let area = Bounds::new(
        to_mm(shown.min.x),
        to_mm(shown.min.y),
        to_mm(shown.max.x),
        to_mm(shown.max.y),
    );
    let u = (area.x1 - area.x0).max(area.y1 - area.y0).max(1.0) / 100.0;
    let painter = Painter {
        p,
        geo,
        rats,
        o,
        view,
        frame: Frame {
            area,
            mirror: view.mirrored(),
            left: 6.0 * u,
            top: 8.0 * u,
            u,
        },
        layers: view.copper(&p.pcb.board.stackup),
        cropped: !(shown.contains(all.min) && shown.contains(all.max)),
    };
    Ok(painter.paint())
}

impl Painter<'_> {
    fn paint(&self) -> BoardPicture {
        let stats = self.stats();
        let mut groups = vec![self.substrate()];
        let mut over = vec![];
        for layer in &self.layers {
            for g in self.copper(*layer) {
                if self.layers.len() == 1 {
                    over.push(g);
                    continue;
                }
                // Pours go under the tracks of every layer, or they would hide them.
                let (pours, rest) = g.elements.into_iter().partition(|e| e.class == "zone");
                groups.push(group(format!("{} pours", g.name), POUR, pours));
                over.push(group(g.name, g.opacity, rest));
            }
        }
        groups.extend(over);
        groups.extend(self.mask());
        groups.push(self.holes());
        groups.extend(self.legend());
        groups.extend(self.keep_outs());
        groups.push(self.edge());
        groups.push(self.names());
        if self.o.ratsnest {
            groups.push(self.ratsnest());
        }
        groups.push(self.markers());
        let u = self.frame.u;
        let width = (self.frame.area.x1 - self.frame.area.x0).max(60.0 * u) + 12.0 * u;
        if self.cropped {
            self.crop(&mut groups);
        }
        let (notes, height) = self.annotations(&stats, width);
        groups.push(notes);
        BoardPicture {
            view: self.view,
            picture: Picture {
                width,
                height,
                background: BACKGROUND,
                groups,
            },
            stats,
        }
    }

    /// Take out what lies outside the frame, and cover the ends of what crosses its border.
    fn crop(&self, groups: &mut Vec<Group>) {
        let f = &self.frame;
        let edge = 0.5 * f.u;
        let (x0, y0) = (f.left - edge, f.top - edge);
        let x1 = f.left + f.area.x1 - f.area.x0 + edge;
        let y1 = f.top + f.area.y1 - f.area.y0 + edge;
        let inside = |q: &Pos| q.0 >= x0 && q.0 <= x1 && q.1 >= y0 && q.1 <= y1;
        for g in groups.iter_mut() {
            g.elements.retain(|e| match &e.mark {
                // A connection to a part that waits beside the board says nothing yet.
                Mark::Path { parts, .. } if e.class == "ratsnest" && self.o.region.is_none() => {
                    parts.iter().flatten().all(inside)
                }
                Mark::Path { parts, .. } => {
                    let all = || parts.iter().flatten();
                    let low = |v: fn(&Pos) -> f64| all().map(v).fold(f64::INFINITY, f64::min);
                    let high = |v: fn(&Pos) -> f64| all().map(v).fold(f64::NEG_INFINITY, f64::max);
                    low(|q| q.0) <= x1
                        && high(|q| q.0) >= x0
                        && low(|q| q.1) <= y1
                        && high(|q| q.1) >= y0
                }
                Mark::Circle { at, r, .. } => {
                    at.0 + r >= x0 && at.0 - r <= x1 && at.1 + r >= y0 && at.1 - r <= y1
                }
                Mark::Text(l) => inside(&l.at),
            });
        }
        // Wide enough for the longest line that can start inside.
        let far = 1e4;
        let side = |a: f64, b: f64, c: f64, d: f64| {
            let mark = Mark::Path {
                parts: vec![vec![(a, b), (c, b), (c, d), (a, d)]],
                closed: true,
                ink: Ink::fill(BACKGROUND),
            };
            Element::new("surround", mark)
        };
        let sides = vec![
            side(-far, -far, x0, far),
            side(x1, -far, far, far),
            side(x0, -far, x1, y0),
            side(x0, y1, x1, far),
        ];
        groups.push(group("surround", 1.0, sides));
    }

    fn stats(&self) -> Stats {
        let pcb = &self.p.pcb;
        let on = |l: &CopperLayer| self.layers.contains(l);
        let stackup = &pcb.board.stackup;
        Stats {
            tracks: pcb.tracks.values().filter(|t| on(&t.layer)).count(),
            vias: pcb
                .vias
                .values()
                .filter(|v| v.layers(stackup).iter().any(on))
                .count(),
            zones: pcb.zones.values().filter(|z| on(&z.layer)).count(),
            holes: self.visible_holes().len(),
            unrouted: self.rats.ratsnest.len(),
        }
    }

    fn substrate(&self) -> Group {
        let f = &self.frame;
        let mut out = vec![];
        if self.geo.outline.len() >= 3 {
            let mark = f.area_mark(&self.geo.outline, Ink::fill(SUBSTRATE));
            out.push(Element::new("board", mark));
        }
        for c in &self.geo.cutouts {
            let mark = f.area_mark(c, Ink::fill(BACKGROUND));
            out.push(Element::new("board-cutout", mark));
        }
        group("board", 1.0, out)
    }

    /// The copper of one layer: zone fills, tracks, vias, pads. With highlighted nets, the rest
    /// of the copper is faded under them.
    fn copper(&self, layer: CopperLayer) -> Vec<Group> {
        let f = &self.frame;
        let base = layer_colour(layer);
        let lit = |net: &str| self.o.highlight.contains(net);
        let colour = |net: &str, plain: Rgb| if lit(net) { HIGHLIGHT } else { plain };
        let mut all: Vec<Element> = vec![];
        for z in self.geo.fill_views.iter().filter(|z| z.layer == layer) {
            let corner = |x, y| f.at(Point::new(x, y));
            let rect = |r: &[i64; 4]| {
                vec![
                    corner(r[0], r[1]),
                    corner(r[2], r[1]),
                    corner(r[2], r[3]),
                    corner(r[0], r[3]),
                ]
            };
            let mark = Mark::Path {
                parts: z.rects.iter().map(rect).collect(),
                closed: true,
                ink: Ink::fill(mix(colour(&z.net, base), SUBSTRATE, 0.55)),
            };
            all.push(Element::new("zone", mark).of(&z.zone_id, &z.net));
        }
        // A zone without copper would be missing without a word: its outline stands for it.
        let u = f.u;
        for (z, _) in unfilled(self.p, self.geo) {
            if z.layer == layer && z.outline.len() >= 2 {
                let ink = Ink::dashed(colour(&z.net, base), 0.3 * u, [1.2 * u, 0.8 * u]);
                let mark = f.area_mark(&z.outline, ink);
                all.push(Element::new("zone-unfilled", mark).of(&z.id, &z.net));
            }
        }
        for t in self.p.pcb.tracks.values().filter(|t| t.layer == layer) {
            let mark = Mark::Path {
                parts: vec![f.all(&t.path())],
                closed: false,
                ink: Ink::line(colour(&t.net, base), to_mm(t.width)),
            };
            all.push(Element::new("track", mark).of(&t.id, &t.net));
        }
        let pad = mix(base, [255, 255, 255], 0.45);
        for (kind, class, plain) in [(ItemKind::Via, "via", VIA), (ItemKind::Pad, "pad", pad)] {
            let on = |i: &&CopperItem| i.kind == kind && i.layer == layer;
            for i in self.geo.copper.iter().filter(on) {
                let mark = f.shape(&i.shape, colour(&i.net, plain));
                all.push(Element::new(class, mark).of(&i.object_id, &i.net));
            }
        }
        let opacity = if self.layers.len() > 1 { STACKED } else { 1.0 };
        let name = layer.name();
        if self.o.highlight.is_empty() {
            return vec![group(name, opacity, all)];
        }
        let is_lit = |e: &Element| e.net.as_deref().is_some_and(lit);
        let (bright, rest) = all.into_iter().partition(is_lit);
        vec![
            group(name.clone(), FADED, rest),
            group(format!("{name} highlighted"), 1.0, bright),
        ]
    }

    fn mask(&self) -> Option<Group> {
        let View::Mask(side) = self.view else {
            return None;
        };
        let mut out = vec![];
        for o in silk::mask_openings(self.p, side.copper()) {
            let mark = self.frame.shape(&o.shape, MASK);
            out.push(Element::new("mask-opening", mark).of(&o.footprint_id, ""));
        }
        Some(group(self.view.name(), 1.0, out))
    }

    /// Holes that open on, or pass through, a drawn layer; all of them where no copper is drawn.
    fn visible_holes(&self) -> Vec<&Hole> {
        let stackup = &self.p.pcb.board.stackup;
        let none = matches!(self.view, View::Silk(_) | View::Outline);
        let layers: Vec<CopperLayer> = match self.view {
            View::Mask(s) => vec![s.copper()],
            _ => self.layers.clone(),
        };
        let shown = |h: &&Hole| {
            let via = self.p.pcb.vias.get(&h.object_id);
            match via.filter(|_| h.pad.is_empty() && !layers.is_empty()) {
                Some(v) => v.layers(stackup).iter().any(|l| layers.contains(l)),
                None => !none,
            }
        };
        self.geo.holes.iter().filter(shown).collect()
    }

    fn holes(&self) -> Group {
        let colour = if self.view == View::Drills {
            VIA
        } else {
            BACKGROUND
        };
        let mut out = vec![];
        for h in self.visible_holes() {
            let mark = self.frame.shape(&h.shape(), colour);
            out.push(Element::new("hole", mark).of(&h.object_id, &h.net));
        }
        group("holes", 1.0, out)
    }

    fn legend(&self) -> Vec<Group> {
        let mut out = vec![];
        for side in self.view.silk() {
            let strokes = self.geo.legend(side).iter();
            let marks = strokes.map(|s| self.frame.shape(&s.shape(), SILK));
            let elements = marks.map(|m| Element::new("silk", m)).collect();
            out.push(group("silkscreen", 0.85, elements));
        }
        out
    }

    /// Keep-out regions on the drawn layers and the keep-outs round the enclosure's mounting
    /// holes.
    fn keep_outs(&self) -> Option<Group> {
        if self.layers.is_empty() && self.view != View::Outline {
            return None;
        }
        let (f, u) = (&self.frame, self.frame.u);
        let ink = || Ink::dashed(KEEP_OUT, 0.2 * u, [u, 0.7 * u]);
        let mut out = vec![];
        for r in self.p.pcb.regions.values().filter(|r| r.is_keepout()) {
            if !self.layers.is_empty() && !self.layers.iter().any(|l| r.applies_to(*l)) {
                continue;
            }
            let Some(b) = Rect::from_points(&r.outline) else {
                continue;
            };
            let mark = f.area_mark(&r.outline, ink());
            out.push(Element::new("keep-out", mark).of(&r.id, ""));
            let mut name = label(f.at(b.center()), u, r.label(), Anchor::Middle, KEEP_OUT);
            name.halo = Some(DARK);
            let text = Mark::Text(name);
            out.push(Element::new("keep-out-name", text).of(&r.id, ""));
        }
        if let Some(e) = &self.p.constraints.enclosure {
            for h in &e.mounting_holes {
                let mark = Mark::Circle {
                    at: f.at(h.position),
                    r: to_mm(h.keepout_radius),
                    ink: ink(),
                };
                out.push(Element::new("mounting-keep-out", mark));
            }
        }
        Some(group("keep-outs", 1.0, out))
    }

    fn edge(&self) -> Group {
        let width = 0.25 * self.frame.u;
        let mut out = vec![];
        if self.geo.outline.len() >= 2 {
            let ink = Ink::line(EDGE, width);
            let mark = self.frame.area_mark(&self.geo.outline, ink);
            out.push(Element::new("outline", mark));
        }
        for c in &self.geo.cutouts {
            let mark = self.frame.area_mark(c, Ink::line(EDGE, width));
            out.push(Element::new("cutout", mark));
        }
        group("outline", 1.0, out)
    }

    /// Pad numbers, sized to their pads, and reference designators at the part centres.
    fn names(&self) -> Group {
        let (f, u) = (&self.frame, self.frame.u);
        let mut out = vec![];
        let mut seen = BTreeSet::new();
        let pads = self.geo.copper.iter().filter(|i| i.kind == ItemKind::Pad);
        for i in pads.filter(|i| self.layers.contains(&i.layer) && !i.sub.is_empty()) {
            let b = i.shape.bbox();
            // A through-hole pad has copper on every layer but one number.
            if !seen.insert((&i.object_id, &i.sub, b.center().x, b.center().y)) {
                continue;
            }
            let (w, h) = (to_mm(b.width()), to_mm(b.height()));
            let size = (0.6 * h).min(0.85 * w / text_width(&i.sub, 1.0, false));
            let (x, y) = f.at(b.center());
            let at = (x, y + 0.36 * size);
            let mut number = label(at, size, i.sub.as_str(), Anchor::Middle, DARK);
            number.halo = Some(EDGE);
            let text = Mark::Text(number);
            let mut e = Element::new("pad-number", text).of(&i.object_id, "");
            e.fine = true;
            out.push(e);
        }
        for fp in self.p.pcb.footprints.values() {
            if !self.view.names_parts_on(fp.side) {
                continue;
            }
            let (w, h) = match self.p.library.get(&fp.component_id) {
                Some(def) => fp.rotation.apply_size(
                    def.footprint.courtyard_half_w * 2,
                    def.footprint.courtyard_half_h * 2,
                ),
                None => (0, 0),
            };
            let wide = text_width(&fp.refdes, 1.0, true).max(0.1);
            let size = (0.5 * to_mm(h)).min(0.9 * to_mm(w) / wide);
            let size = size.clamp(0.9 * u, 2.4 * u);
            let (x, y) = f.at(fp.position);
            let at = (x, y + 0.36 * size);
            let mut name = label(at, size, fp.refdes.as_str(), Anchor::Middle, TEXT);
            (name.bold, name.halo) = (true, Some(DARK));
            out.push(Element::new("refdes", Mark::Text(name)).of(&fp.id, ""));
        }
        group("names", 1.0, out)
    }

    fn ratsnest(&self) -> Group {
        let (f, u) = (&self.frame, self.frame.u);
        let mut out = vec![];
        for (net, a, b) in &self.rats.ratsnest {
            let lit = self.o.highlight.contains(net);
            let colour = if lit { HIGHLIGHT } else { RATSNEST };
            let mark = Mark::Path {
                parts: vec![f.all(&[*a, *b])],
                closed: false,
                ink: Ink::dashed(colour, 0.18 * u, [0.9 * u, 0.6 * u]),
            };
            let mut e = Element::new("ratsnest", mark);
            e.net = Some(net.clone());
            out.push(e);
        }
        group("unrouted", 1.0, out)
    }

    fn markers(&self) -> Group {
        let (f, u) = (&self.frame, self.frame.u);
        let mut out = vec![];
        for (n, m) in self.o.markers.iter().enumerate() {
            let colour = if m.error { DRC_ERROR } else { DRC_OTHER };
            let (x, y) = f.at(m.at);
            let ring = Mark::Circle {
                at: (x, y),
                r: 1.1 * u,
                ink: Ink::line(colour, 0.3 * u),
            };
            out.push(Element::new("marker", ring).of(&m.id, ""));
            // Findings at one place are listed below each other.
            let above = self.o.markers[..n].iter().filter(|o| o.at == m.at).count();
            let line = y + (0.5 + 1.7 * above as f64) * u;
            let from_left = x - f.left < 0.8 * (f.area.x1 - f.area.x0);
            let (side, anchor) = if from_left {
                (1.6 * u, Anchor::Start)
            } else {
                (-1.6 * u, Anchor::End)
            };
            let text = m.label.as_str();
            let mut name = label((x + side, line), 1.5 * u, text, anchor, colour);
            (name.bold, name.halo) = (true, Some(DARK));
            out.push(Element::new("marker-name", Mark::Text(name)).of(&m.id, ""));
        }
        group("markers", 1.0, out)
    }

    /// Colour key entries of this view.
    fn key(&self) -> Vec<(Rgb, String)> {
        let mut out: Vec<(Rgb, String)> = vec![];
        for l in self.layers.iter().rev() {
            out.push((layer_colour(*l), format!("{} copper", l.name())));
        }
        if !self.layers.is_empty() {
            out.push((VIA, "via".into()));
        }
        match self.view {
            View::Top | View::Bottom | View::Silk(_) => out.push((SILK, "silkscreen".into())),
            View::Mask(_) => out.push((MASK, "mask opening".into())),
            View::Drills => out.push((VIA, "drilled hole".into())),
            _ => {}
        }
        out.push((EDGE, "board edge".into()));
        if !self.layers.is_empty() && !self.p.pcb.regions.is_empty() {
            out.push((KEEP_OUT, "keep-out".into()));
        }
        if self.o.ratsnest && !self.rats.ratsnest.is_empty() {
            out.push((RATSNEST, "unrouted connection".into()));
        }
        if !self.o.highlight.is_empty() {
            let nets: Vec<&str> = self.o.highlight.iter().map(String::as_str).collect();
            out.push((HIGHLIGHT, format!("net {}", nets.join(", "))));
        }
        if self.o.markers.iter().any(|m| m.error) {
            out.push((DRC_ERROR, "DRC error".into()));
        }
        if self.o.markers.iter().any(|m| !m.error) {
            out.push((DRC_OTHER, "DRC warning or info".into()));
        }
        out
    }

    /// Title, rulers in board millimetres, scale bar and colour key; and the picture's height.
    fn annotations(&self, stats: &Stats, width: f64) -> (Group, f64) {
        let (f, u) = (&self.frame, self.frame.u);
        let a = f.area;
        let mut out = vec![];
        let mut text = |class, at: Pos, size: f64, text: String, anchor, colour, bold| {
            let mut l = label(at, size, text, anchor, colour);
            l.bold = bold;
            out.push(Element::new(class, Mark::Text(l)));
        };
        let room = width - 4.0 * u;
        let fit = |s: &str, size: f64, bold| size * (room / text_width(s, size, bold)).min(1.0);

        let title = format!("{} - {}", self.p.name, self.view.title());
        let size = fit(&title, 2.4 * u, true);
        let at = (2.0 * u, 3.2 * u);
        text("title", at, size, title, Anchor::Start, TEXT, true);
        let board = match Rect::from_points(&self.geo.outline) {
            Some(b) => format!("{} x {} mm", num(to_mm(b.width())), num(to_mm(b.height()))),
            None => "no board outline".into(),
        };
        let counts = format!("{} tracks, {} vias here", stats.tracks, stats.vias);
        let line = format!(
            "revision {}, {board}, {counts}, {} unrouted on the board. Not for fabrication.",
            self.p.revision, stats.unrouted
        );
        let size = fit(&line, 1.6 * u, false);
        let at = (2.0 * u, 5.8 * u);
        text("title", at, size, line, Anchor::Start, DIM, false);

        // Rulers along the lower and the left edge of the drawn area.
        let mut lines: Vec<Vec<Pos>> = vec![];
        let step = nice(12.0 * u);
        let (bottom, left) = (f.top + a.y1 - a.y0 + u, f.left - u);
        let ticks = |from: f64, to: f64| {
            let (first, last) = ((from / step).ceil() as i64, (to / step).floor() as i64);
            (first..=last).map(move |k| k as f64 * step)
        };
        for v in ticks(a.x0, a.x1) {
            let (x, _) = f.map((v, a.y0));
            lines.push(vec![(x, bottom), (x, bottom + 0.8 * u)]);
            let at = (x, bottom + 2.2 * u);
            text("ruler", at, 1.3 * u, num(v), Anchor::Middle, DIM, false);
        }
        for v in ticks(a.y0, a.y1) {
            let (_, y) = f.map((a.x0, v));
            lines.push(vec![(left - 0.8 * u, y), (left, y)]);
            let at = (left - 1.1 * u, y + 0.45 * u);
            text("ruler", at, 1.3 * u, num(v), Anchor::End, DIM, false);
        }

        let mut y = bottom + 5.0 * u;
        let bar = nice(room / 4.0);
        let (x0, x1) = (2.0 * u, 2.0 * u + bar);
        lines.push(vec![(x0, y - u), (x0, y), (x1, y), (x1, y - u)]);
        let note = format!("{} mm (rulers: board x and y in mm)", num(bar));
        let at = (x1 + u, y);
        text("scale", at, 1.5 * u, note, Anchor::Start, TEXT, false);

        y += 3.2 * u;
        let mut x = 2.0 * u;
        let mut swatches = vec![];
        for (colour, name) in self.key() {
            let size = fit(&name, 1.5 * u, false);
            let wide = 2.0 * u + text_width(&name, size, false) + 2.5 * u;
            if x > 2.0 * u && x + wide > width {
                x = 2.0 * u;
                y += 2.4 * u;
            }
            let mark = Mark::Path {
                parts: vec![vec![(x, y - 0.5 * u), (x + 1.2 * u, y - 0.5 * u)]],
                closed: false,
                ink: Ink::line(colour, 0.9 * u),
            };
            swatches.push(Element::new("key", mark));
            let at = (x + 2.2 * u, y);
            text("key-name", at, size, name, Anchor::Start, TEXT, false);
            x += wide;
        }
        out.extend(swatches);
        let mark = Mark::Path {
            parts: lines,
            closed: false,
            ink: Ink::line(DIM, 0.15 * u),
        };
        out.push(Element::new("scale-line", mark));
        (group("annotations", 1.0, out), y + 2.0 * u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{self, tests::inked};
    use eak_core::{FootprintInstance, Region, RegionObject, Rotation, Track, Via, Zone};
    use eak_runtime::{fixtures, Engine};

    /// 40 x 20 mm board: J1 (left) and J2 (right) are two-pin headers on nets A and GND. A is
    /// routed by one track, GND is not; one via, one bottom pour of net P, one keep-out.
    fn board() -> Project {
        let mut p = Project::new("render");
        let def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
        p.library.insert(def.id.clone(), def.clone());
        let rect = |x0, y0, x1, y1| {
            vec![
                Point::mm(x0, y0),
                Point::mm(x1, y0),
                Point::mm(x1, y1),
                Point::mm(x0, y1),
            ]
        };
        p.pcb.board.outline = rect(0.0, 0.0, 40.0, 20.0);
        for (id, x) in [("J1", 8.0), ("J2", 30.0)] {
            let nets = [("1", "A"), ("2", "GND")];
            let fp = FootprintInstance {
                id: id.into(),
                symbol_id: format!("sym-{id}"),
                component_id: def.id.clone(),
                refdes: id.into(),
                position: Point::mm(x, 10.0),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: nets.map(|(k, v)| (k.to_string(), v.to_string())).into(),
                locked: false,
            };
            p.pcb.footprints.insert(id.into(), fp);
        }
        let pin = |id: &str| {
            let fp = &p.pcb.footprints[id];
            p.pad_position(fp, &def.footprint.pads[0])
        };
        let track = Track {
            id: "t".into(),
            layer: CopperLayer::Top,
            width: 250_000,
            a: pin("J1"),
            b: pin("J2"),
            net: "A".into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert("t".into(), track);
        let via = Via {
            id: "v".into(),
            position: Point::mm(20.0, 4.0),
            drill: 300_000,
            diameter: 600_000,
            net: "P".into(),
            from: CopperLayer::Top,
            to: CopperLayer::Bottom,
        };
        p.pcb.vias.insert("v".into(), via);
        let zone = Zone {
            id: "z".into(),
            layer: CopperLayer::Bottom,
            net: "P".into(),
            outline: rect(16.0, 1.0, 24.0, 7.0),
            clearance: 300_000,
        };
        p.pcb.zones.insert("z".into(), zone);
        let region = Region {
            id: "k".into(),
            name: "antenna".into(),
            outline: rect(16.0, 14.0, 24.0, 19.0),
            layers: vec![CopperLayer::Top],
            forbid: [RegionObject::Tracks].into(),
            min_track_width: None,
            max_track_width: None,
        };
        p.pcb.regions.insert("k".into(), region);
        p
    }

    fn options() -> Options {
        Options {
            ratsnest: true,
            ..Options::default()
        }
    }

    fn draw(p: &Project, view: View, o: &Options) -> BoardPicture {
        let geo = BoardGeometry::build(p);
        render(p, &geo, &geo.connectivity(), view, o).expect("a picture")
    }

    fn circle_x(b: &BoardPicture, class: &str) -> f64 {
        let mark = b.picture.elements().find(|e| e.class == class);
        match mark.map(|e| &e.mark) {
            Some(Mark::Circle { at, .. }) => at.0,
            other => panic!("no {class} circle: {other:?}"),
        }
    }

    #[test]
    fn each_view_draws_the_objects_of_its_layers() {
        let p = board();
        let o = options();
        let counts = |view| {
            let b = draw(&p, view, &o);
            let n = |class| b.picture.count(class);
            [n("track"), n("via"), n("zone"), n("pad"), n("hole")]
        };
        assert_eq!(counts(View::Top), [1, 1, 0, 4, 5]);
        assert_eq!(counts(View::Bottom), [0, 1, 1, 4, 5]);
        assert_eq!(counts(View::All), [1, 2, 1, 8, 5]);
        assert_eq!(counts(View::Copper(CopperLayer::Bottom)), [0, 1, 1, 4, 5]);
        assert_eq!(counts(View::Drills), [0, 0, 0, 0, 5]);
        assert_eq!(counts(View::Outline), [0; 5]);

        // Where layers are stacked, no pour hides a track.
        let all = draw(&p, View::All, &o);
        let place = |class| all.picture.elements().position(|e| e.class == class);
        assert!(place("zone") < place("track"));

        let top = draw(&p, View::Top, &o);
        let n = |class| top.picture.count(class);
        assert_eq!((n("outline"), n("keep-out")), (1, 1));
        assert_eq!((n("refdes"), n("pad-number")), (2, 4));
        assert!(n("silk") > 8, "{}", n("silk"));
        assert_eq!(top.stats.tracks, 1);
        assert_eq!((top.stats.vias, top.stats.zones), (1, 0));
        // The parts are on the top side: seen from below they have pads but no name.
        let bottom = draw(&p, View::Bottom, &o);
        assert_eq!(bottom.picture.count("refdes"), 0);
        let mask = draw(&p, View::Mask(Side::Top), &o);
        assert_eq!(mask.picture.count("mask-opening"), 4);
        let silk = draw(&p, View::Silk(Side::Top), &o);
        assert_eq!(silk.picture.count("silk"), n("silk"));
        assert_eq!(silk.picture.count("hole"), 0);
    }

    #[test]
    fn unrouted_nets_are_drawn_as_ratsnest_lines() {
        let p = board();
        let b = draw(&p, View::All, &options());
        assert_eq!(b.stats.unrouted, 1);
        let is_line = |e: &&Element| e.class == "ratsnest";
        let lines: Vec<&Element> = b.picture.elements().filter(is_line).collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].net.as_deref(), Some("GND"));
        let hidden = draw(&p, View::All, &Options::default());
        assert_eq!(hidden.picture.count("ratsnest"), 0);
        assert_eq!(hidden.stats.unrouted, 1);
    }

    #[test]
    fn the_bottom_view_is_mirrored_and_y_points_up() {
        let mut p = board();
        // Off centre, near the lower left corner.
        p.pcb.vias.get_mut("v").unwrap().position = Point::mm(3.0, 4.0);
        let (top, bottom) = (
            draw(&p, View::Top, &options()),
            draw(&p, View::Bottom, &options()),
        );
        let (a, b) = (circle_x(&top, "via"), circle_x(&bottom, "via"));
        // Both views have the same margins, so the two positions mirror about the middle.
        let left = 6.0 * 0.4;
        assert!((a - (left + 3.0)).abs() < 0.2, "{a}");
        assert!((b - (left + 37.0)).abs() < 0.2, "{b}");
        let svg = picture::svg(&bottom.picture, "t");
        assert!(svg.contains("seen from below (mirrored left to right)"));
        assert!(!picture::svg(&top.picture, "t").contains("mirrored"));
        assert!(View::Copper(CopperLayer::Bottom).mirrored());
        assert!(!View::All.mirrored() && !View::Copper(CopperLayer::Inner(1)).mirrored());

        let area = Bounds::new(0.0, 0.0, 40.0, 20.0);
        let f = Frame {
            area,
            mirror: false,
            left: 1.0,
            top: 2.0,
            u: 0.4,
        };
        assert_eq!(f.map((0.0, 20.0)), (1.0, 2.0));
        assert_eq!(f.map((40.0, 0.0)), (41.0, 22.0));
        let f = Frame { mirror: true, ..f };
        assert_eq!(f.map((40.0, 0.0)), (1.0, 22.0));
    }

    /// Regression: parts parked beside the board stretched the picture until nothing was readable.
    #[test]
    fn parts_beside_the_board_do_not_stretch_the_picture() {
        let mut p = board();
        let alone = draw(&p, View::Top, &options());
        let mut far = p.pcb.footprints["J2"].clone();
        (far.id, far.refdes) = ("J3".into(), "J3".into());
        far.position = Point::mm(60.0, 2000.0);
        p.pcb.footprints.insert("J3".into(), far);
        let b = draw(&p, View::Top, &options());
        assert_eq!(b.picture.width, alone.picture.width);
        let named = |b: &BoardPicture, id: &str| {
            let mut all = b.picture.elements();
            all.any(|e| e.id.as_deref() == Some(id))
        };
        assert!(named(&b, "J2") && !named(&b, "J3"));
        // Only the connection between the two parts on the board is drawn; all are counted.
        assert!(b.picture.count("ratsnest") <= 1);
        assert!(b.stats.unrouted > alone.stats.unrouted);
        let o = Options {
            include_unplaced: true,
            ..options()
        };
        let wide = draw(&p, View::Top, &o);
        assert!(named(&wide, "J3") && wide.picture.width > 10.0 * b.picture.width);
    }

    #[test]
    fn a_region_shows_that_part_of_the_board_only() {
        let p = board();
        let o = Options {
            region: Some(Rect {
                min: Point::mm(4.0, 5.0),
                max: Point::mm(14.0, 15.0),
            }),
            ..options()
        };
        let b = draw(&p, View::Top, &o);
        let ids = b.picture.elements().filter_map(|e| e.id.as_deref());
        let ids: BTreeSet<&str> = ids.collect();
        assert!(ids.contains("J1") && ids.contains("t"), "{ids:?}");
        assert!(!ids.contains("J2") && !ids.contains("v"), "{ids:?}");
        assert_eq!(b.picture.count("surround"), 4);
        let png = picture::png(&b.picture, 300).unwrap();
        assert!(inked(&png) > 0.1);
    }

    #[test]
    fn highlighted_nets_and_markers_stand_out() {
        let p = board();
        let marker = |id: &str, label: &str| Marker {
            id: id.into(),
            label: label.into(),
            at: Point::mm(10.0, 10.0),
            error: true,
        };
        let o = Options {
            highlight: ["A".to_string()].into(),
            markers: vec![marker("DRC-001-aa", "1 DRC-001"), marker("x", "2 DRC-002")],
            ..options()
        };
        let b = draw(&p, View::Top, &o);
        let names = |g: &&Group| g.name.ends_with(" highlighted");
        let lit: Vec<&Group> = b.picture.groups.iter().filter(names).collect();
        assert_eq!(lit.len(), 1);
        // The track and both pins of net A.
        assert_eq!(lit[0].elements.len(), 3);
        assert!(lit[0]
            .elements
            .iter()
            .all(|e| e.net.as_deref() == Some("A")));
        assert_eq!(b.picture.count("marker"), 2);
        let svg = picture::svg(&b.picture, "t");
        assert!(svg.contains("data-id=\"DRC-001-aa\"") && svg.contains(">2 DRC-002</text>"));
    }

    #[test]
    fn views_are_found_by_name() {
        let mut p = board();
        let stackup = &p.pcb.board.stackup;
        for v in View::layers(stackup) {
            assert_eq!(View::parse(&v.name(), stackup), Some(v));
        }
        assert_eq!(View::parse(" TOP ", stackup), Some(View::Top));
        let copper = View::Copper(CopperLayer::Bottom);
        assert_eq!(View::parse("layer:b.cu", stackup), Some(copper));
        assert_eq!(View::parse("layer:In7.Cu", stackup), None);
        assert_eq!((nice(12.0), nice(4.9), nice(0.6)), (10.0, 2.0, 0.5));

        // Nothing to draw is an error, not an empty picture.
        p.pcb = Default::default();
        let geo = BoardGeometry::build(&p);
        let rats = geo.connectivity();
        assert!(render(&p, &geo, &rats, View::Top, &options()).is_err());
    }

    #[test]
    fn png_files_show_the_board_and_are_reproducible() {
        let p = board();
        let b = draw(&p, View::Top, &options());
        let first = picture::png(&b.picture, 600).unwrap();
        assert_eq!(first.width.max(first.height), 600);
        let part = inked(&first);
        assert!((0.3..0.95).contains(&part), "{part}");
        let again = draw(&p, View::Top, &options());
        assert_eq!(picture::png(&again.picture, 600).unwrap(), first);
        let svg = |b: &BoardPicture| picture::svg(&b.picture, "t");
        assert_eq!(svg(&again), svg(&b));
        assert!(crate::schematic_doc::validate_svg(&svg(&b)).is_empty());
    }

    /// The four-layer reference board, built through typed commands: every view draws.
    #[test]
    fn a_routed_four_layer_board_draws_in_every_view() {
        let mut e = Engine::in_memory(Project::new("four"));
        fixtures::build_schematic(&mut e).expect("schematic");
        fixtures::build_pcb_layers(&mut e, 4).expect("board");
        let p = e.project();
        let geo = BoardGeometry::build(p);
        let rats = geo.connectivity();
        let views = View::layers(&p.pcb.board.stackup);
        assert_eq!(views.len(), 10);
        for view in views.into_iter().chain([View::All]) {
            let b = render(p, &geo, &rats, view, &options()).expect("a picture");
            let png = picture::png(&b.picture, 300).expect("a PNG");
            assert!(inked(&png) > 0.05, "{} is blank", view.name());
        }
        // The buried via (In1 to In2) has no copper on the top layer.
        let top = render(p, &geo, &rats, View::Top, &options()).unwrap();
        assert_eq!(top.stats.vias, p.pcb.vias.len() - 1);
        let all = render(p, &geo, &rats, View::All, &options()).unwrap();
        assert_eq!(all.stats.vias, p.pcb.vias.len());
        assert_eq!(all.picture.count("track"), p.pcb.tracks.len());
    }
}
