//! Silkscreen (legend) geometry: component outlines, pin-1 markers and reference-designator
//! text drawn with a built-in stroke font, clipped clear of soldermask openings.
//!
//! Reference designators have no stored position: `labels` finds each a free slot around its part
//! from the board as it is, so moving a part or adding a via moves the text with it.
//!
//! The Gerber writer and the DRC both read this one model, so the checked legend is the
//! fabricated legend.
//!
//! Font provenance: the glyph strokes below are an original single-stroke set authored for
//! EAK in this repository (no third-party font data was used or consulted for coordinates);
//! they are covered by the repository's own license. See docs/engineering/IPC_RULE_VALUES.md.

use crate::copper::{distance, pad_shape, Core, Shape};
use crate::courtyards::Standing;
use crate::placer::{rect_clear_of_polygon, rect_inside};
use eak_core::geom::{point_in_polygon, point_segment_distance};
use eak_core::placed::BoardArea;
use eak_core::{
    Area, ComponentDef, CopperLayer, FootprintInstance, Id, Nm, PadKind, PcbText, Point, Project,
    Rect, Rotation, Side, DEFAULT_DRAW_STROKE_NM,
};

/// Legend stroke width: 0.16 mm, above the 0.153 mm Fabricator minimum (DFM-010).
pub const LINE_WIDTH: Nm = 160_000;
/// Cap height of reference-designator text.
pub const TEXT_HEIGHT: Nm = 1_000_000;
/// Smallest cap height a designator shrinks to, and the legibility minimum of DRC-023.
pub const MIN_TEXT_HEIGHT: Nm = 800_000;
/// Gap between the courtyard outline and the text baseline.
pub const TEXT_GAP: Nm = 250_000;
/// Pin-1 marker dot diameter.
pub const PIN1_DOT: Nm = 300_000;
/// Minimum ink-to-soldermask-opening distance kept by clipping and checked by DRC.
// shortcut: fixed value because ManufacturingConfig has no silkscreen clearance field;
// upgrade when an ADR adds fabricator-profile silkscreen rules to the IR.
pub const MASK_CLEARANCE: Nm = 100_000;

/// Minimum ink-to-board-edge distance kept by clipping and checked by DRC-020.
pub const EDGE_CLEARANCE: Nm = 200_000;
/// Step between the designator slots along one side of a part.
const SLOT_STEP: Nm = 500_000;

/// Grid of, and reach around pad 1 for, the search for a pin-1 dot with no room beside the pad.
const PIN1_STEP: Nm = 100_000;
const PIN1_SEARCH: Nm = 2_000_000;
/// How much nearer to pad 1 than to any other pad a dot found by that search must be.
const PIN1_MARGIN: f64 = 100_000.0;

/// One legend stroke: a round-ended line of `width` (a == b draws a round dot).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Stroke {
    pub a: Point,
    pub b: Point,
    pub width: Nm,
}

impl Stroke {
    pub fn shape(&self) -> Shape {
        Shape {
            core: Core::Segment(self.a, self.b),
            radius: self.width as f64 / 2.0,
        }
    }
}

/// A soldermask opening (pad plus mask expansion) on one side.
#[derive(Debug, Clone)]
pub struct Opening {
    pub footprint_id: Id,
    pub refdes: String,
    pub pad: String,
    pub shape: Shape,
}

/// Soldermask openings on `layer`, matching the soldermask Gerber exactly (each pad's own mask
/// expansion, else the board-wide one; ADR-0044).
pub fn mask_openings(p: &Project, layer: CopperLayer) -> Vec<Opening> {
    let board = p.manufacturing.mask_expansion;
    let mut out = Vec::new();
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for pad in &def.footprint.pads {
            if pad.kind != PadKind::Tht && pad.side_on(fp.side).copper() != layer {
                continue;
            }
            let e = pad.mask_expansion_or(board);
            out.push(Opening {
                footprint_id: fp.id.clone(),
                refdes: fp.refdes.clone(),
                pad: pad.number.clone(),
                shape: pad_shape(
                    p.pad_position(fp, pad),
                    fp.rotation,
                    pad.shape,
                    pad.size_x + 2 * e,
                    pad.size_y + 2 * e,
                ),
            });
        }
    }
    out
}

/// The courtyard of `fp` as placed.
fn courtyard(p: &Project, fp: &FootprintInstance) -> Option<Rect> {
    let f = &p.library.get(&fp.component_id)?.footprint;
    let (w, h) = fp
        .rotation
        .apply_size(f.courtyard_half_w * 2, f.courtyard_half_h * 2);
    Some(Rect::centered(fp.position, w, h))
}

/// The parts on `side`: courtyard rectangle, and what ink of other parts keeps off (nothing in the
/// room of a hollow part, where others stand).
fn parts_on(p: &Project, side: Side) -> Vec<(&FootprintInstance, Rect, Area)> {
    let fps = p.pcb.footprints.values().filter(|f| f.side == side);
    fps.filter_map(|fp| {
        let def = &p.library.get(&fp.component_id)?.footprint;
        Some((fp, courtyard(p, fp)?, Standing::court(fp, def).area))
    })
    .collect()
}

/// The number of the one pad that is pin 1: `1`, else `A1` (ball grids, USB-C, whose first
/// contact may be the merged `A1B12`). `None` when no pad or several carry it, or it is alone.
fn pin1_pad(def: &ComponentDef) -> Option<&str> {
    let pads = &def.footprint.pads;
    let named = |want: fn(&str) -> bool| {
        let numbers = pads.iter().map(|x| x.number.as_str());
        let mut hits = numbers.filter(|n| want(n));
        Some((hits.next()?, hits.next().is_none()))
    };
    let (number, single) = named(|n| n == "1")
        .or_else(|| named(|n| n == "A1"))
        .or_else(|| named(|n| n.starts_with("A1B")))?;
    (single && pads.len() > 1).then_some(number)
}

/// Places for the pin-1 dot of a part with courtyard `r` whose pad 1 fills `pad`, when none of the
/// four beside the pad is free: every point near the pad on a 0.1 mm grid, just outside the
/// courtyard first, then inside it, off vias where possible, nearest first.
fn pin1_search(p: &Project, r: &Rect, pad: &Rect) -> Vec<Point> {
    let c = pad.center();
    let near = pad.inflate(PIN1_SEARCH);
    let vias: Vec<Rect> = p
        .pcb
        .vias
        .values()
        .map(|v| Rect::centered(v.position, v.diameter + PIN1_DOT, v.diameter + PIN1_DOT))
        .filter(|v| v.intersects(&near))
        .collect();
    let beyond = r.inflate(PIN1_DOT - 1);
    let band = r.inflate(2 * PIN1_DOT);
    let within = r.inflate(-PIN1_DOT);
    let nx = near.width() / 2 / PIN1_STEP;
    let ny = near.height() / 2 / PIN1_STEP;
    let mut out = vec![];
    for i in -nx..=nx {
        for k in -ny..=ny {
            let at = Point::new(c.x + i * PIN1_STEP, c.y + k * PIN1_STEP);
            let inside = within.contains(at);
            if inside || (band.contains(at) && !beyond.contains(at)) {
                let on_via = vias.iter().any(|v| v.contains(at));
                out.push(((inside, on_via, i * i + k * k, i, k), at));
            }
        }
    }
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, at)| at).collect()
}

/// Pin-1 dots of the parts on `side`, by footprint: just outside the courtyard, beside pad 1 where
/// it stands on the board, or inside the courtyard where neighbours take that room. A dot is nearer
/// to pad 1 than to any other pad of its part, clear of mask openings and the board edge, and never
/// on another part or its dot. A part without an identifiable pin 1, or without such a place, gets
/// none: a missing mark is safer than a wrong one, and DRC-038 names the part.
pub fn pin1_dots(p: &Project, side: Side) -> Vec<(Id, Stroke)> {
    let parts = parts_on(p, side);
    let openings = mask_openings(p, side.copper());
    let boxes: Vec<Rect> = openings.iter().map(|o| o.shape.bbox()).collect();
    let edge = BoardEdge::new(p);
    let area = BoardArea::new(p);
    let mut out: Vec<(Id, Stroke)> = vec![];
    for (fp, r, _) in &parts {
        let Some(number) = p.library.get(&fp.component_id).and_then(pin1_pad) else {
            continue;
        };
        let own = openings.iter().filter(|o| o.footprint_id == fp.id);
        let (first, others): (Vec<&Opening>, Vec<&Opening>) = own.partition(|o| o.pad == number);
        let Some(pad) = first.first() else {
            continue;
        };
        let pad_box = pad.shape.bbox();
        // Every place tried below lies in here. Off the board none is any good; a part that waits
        // beside it used to be tried at every point of the search, against every pad there is.
        let reach = pad_box.inflate(PIN1_SEARCH).union(&r.inflate(2 * PIN1_DOT));
        if !area.touches(&reach) {
            continue;
        }
        let near = reach.inflate(PIN1_DOT + MASK_CLEARANCE);
        let bodies: Vec<&Area> = parts
            .iter()
            .filter(|(q, around, _)| q.id != fp.id && around.intersects(&near))
            .map(|(_, _, body)| body)
            .collect();
        let pads = openings.iter().zip(&boxes);
        let pads: Vec<Opening> = pads
            .filter(|(_, b)| b.intersects(&near))
            .map(|(o, _)| o.clone())
            .collect();
        let c = pad_box.center();
        let mut places = [
            (c.x - r.min.x, Point::new(r.min.x - PIN1_DOT, c.y)),
            (r.max.y - c.y, Point::new(c.x, r.max.y + PIN1_DOT)),
            (r.max.x - c.x, Point::new(r.max.x + PIN1_DOT, c.y)),
            (c.y - r.min.y, Point::new(c.x, r.min.y - PIN1_DOT)),
        ];
        places.sort_by_key(|(depth, _)| *depth);
        let dot_at = |at: Point| Stroke {
            a: at,
            b: at,
            width: PIN1_DOT,
        };
        let good = |at: Point, margin: f64| {
            let dot = dot_at(at);
            let ink = dot.shape();
            let bb = ink.bbox();
            let to_pin1 = distance(&ink, &pad.shape) + margin;
            !bodies.iter().any(|body| body.meets_rect(&bb))
                && !out.iter().any(|(_, dot)| {
                    let room = dot.shape().bbox().inflate(LINE_WIDTH);
                    room.intersects(&bb)
                })
                && others.iter().all(|o| distance(&ink, &o.shape) > to_pin1)
                && !clip(&dot, &pads, MASK_CLEARANCE).is_empty()
                && !edge.clip(&dot).is_empty()
        };
        let beside = places.iter().map(|(_, at)| *at).find(|at| good(*at, 0.0));
        let found = beside.or_else(|| {
            let mut wider = pin1_search(p, r, &pad_box).into_iter();
            wider.find(|at| good(*at, PIN1_MARGIN))
        });
        if let Some(at) = found {
            out.push((fp.id.clone(), dot_at(at)));
        }
    }
    out
}

/// Whether a pin-1 dot of `fp` lies inside its outline, where the body can hide it once the part is
/// soldered.
pub fn dot_inside_outline(p: &Project, fp: &FootprintInstance, dot: &Stroke) -> bool {
    courtyard(p, fp).is_some_and(|r| r.contains(dot.a))
}

/// A reference designator on the legend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub footprint_id: Id,
    /// Centre of the baseline, about which the text turns.
    pub at: Point,
    pub height: Nm,
    /// `R0` or `R90`.
    pub rotation: Rotation,
}

impl Label {
    /// Middle of the text.
    pub fn center(&self) -> Point {
        let up = Point::new(0, self.height / 2);
        self.at.plus(self.rotation.apply(up))
    }

    /// The ink of `text` set as this label.
    fn ink(&self, text: &str) -> Rect {
        let (w, h) = self
            .rotation
            .apply_size(text_width(text, self.height), self.height);
        Rect::centered(self.center(), w + LINE_WIDTH, h + LINE_WIDTH)
    }
}

/// The reference designators of one side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Labels {
    pub placed: Vec<Label>,
    /// Parts on the board whose designator has no free slot; it is not printed.
    pub lost: Vec<Id>,
}

/// Slots for the designator `text` of a part with courtyard `r`, best first: above, below, left
/// and right, sliding along the part, then a quarter turned, then the same further out.
fn slots(id: &str, text: &str, r: &Rect, height: Nm) -> Vec<Label> {
    let c = r.center();
    let (hw, hh) = (r.width() / 2, r.height() / 2);
    let long = text_width(text, height);
    let mut out = vec![];
    for gap in [TEXT_GAP, 3 * TEXT_GAP] {
        for rotation in [Rotation::R0, Rotation::R90] {
            let (w, h) = rotation.apply_size(long, height);
            // The text keeps at least half of itself beside the part.
            let steps = hw.max(hh) / SLOT_STEP + 1;
            for k in 0..=2 * steps {
                let far = (k + 1) / 2 * SLOT_STEP;
                let slide = if k % 2 == 1 { -far } else { far };
                for (dx, dy) in [(0, 1), (0, -1), (-1, 0), (1, 0)] {
                    let reach = if dy != 0 { hw } else { hh };
                    if slide.abs() > reach {
                        continue;
                    }
                    let x = dx * (hw + gap + w / 2) + dy * dy * slide;
                    let y = dy * (hh + gap + h / 2) + dx * dx * slide;
                    let down = rotation.apply(Point::new(0, -height / 2));
                    out.push(Label {
                        footprint_id: id.into(),
                        at: c.plus(Point::new(x, y)).plus(down),
                        height,
                        rotation,
                    });
                }
            }
        }
    }
    out
}

/// Place the reference designators of `side`: each in the first slot around its part that is clear
/// of mask openings, vias, other parts, other legend ink, cut-outs and the board edge. The text
/// shrinks to `MIN_TEXT_HEIGHT` before it may cross a (tented) via, and is left out when nothing
/// fits. Small parts choose first, because they have the fewest slots.
pub fn labels(p: &Project, side: Side) -> Labels {
    let mut parts = parts_on(p, side);
    parts.sort_by_key(|(f, r, _)| (r.width() + r.height(), &f.refdes, &f.id));
    let openings = mask_openings(p, side.copper());
    let mut taken: Vec<Rect> = openings.iter().map(|o| o.shape.bbox()).collect();
    let drawn = drawing_strokes(p, side);
    let dots = pin1_dots(p, side).into_iter().map(|(_, dot)| dot);
    taken.extend(dots.chain(drawn).map(|s| s.shape().bbox()));
    let vias: Vec<Rect> = p
        .pcb
        .vias
        .values()
        .map(|v| Rect::centered(v.position, v.diameter, v.diameter))
        .collect();
    let outline = p.pcb.board.outline_path();
    let on_board = |r: &Rect| {
        let cutouts = &p.pcb.cutouts;
        (outline.len() < 3 || rect_inside(r, &outline, EDGE_CLEARANCE))
            && cutouts
                .values()
                .all(|c| rect_clear_of_polygon(r, &c.outline, EDGE_CLEARANCE))
    };
    let mut out = Labels::default();
    for (i, (fp, r, _)) in parts.iter().enumerate() {
        if fp.refdes.is_empty() || (outline.len() >= 3 && !point_in_polygon(fp.position, &outline))
        {
            continue;
        }
        // Only what lies within reach of the slots matters.
        let near = r.inflate(text_width(&fp.refdes, TEXT_HEIGHT) + 4 * TEXT_HEIGHT);
        let bodies = parts.iter().enumerate().filter(|(j, _)| *j != i);
        let bodies: Vec<&Area> = bodies
            .map(|(_, (_, _, b))| b)
            .filter(|b| b.meets_rect(&near.inflate(LINE_WIDTH / 2)))
            .collect();
        let walls: Vec<Rect> = taken
            .iter()
            .copied()
            .filter(|b| b.intersects(&near))
            .collect();
        let drills: Vec<&Rect> = vias.iter().filter(|b| b.intersects(&near)).collect();
        let sizes = [TEXT_HEIGHT, MIN_TEXT_HEIGHT];
        let tries: Vec<Label> = sizes
            .iter()
            .flat_map(|h| slots(&fp.id, &fp.refdes, r, *h))
            .filter(|l| {
                let ink = l.ink(&fp.refdes);
                let room = ink.inflate(MASK_CLEARANCE);
                let reach = room.inflate(LINE_WIDTH / 2);
                !walls.iter().any(|b| b.intersects(&room))
                    && !bodies.iter().any(|b| b.meets_rect(&reach))
                    && on_board(&ink)
            })
            .collect();
        let clear = |l: &&Label| {
            let ink = l.ink(&fp.refdes);
            !drills.iter().any(|b| b.intersects(&ink))
        };
        match tries.iter().find(clear).or(tries.first()) {
            Some(l) => {
                taken.push(l.ink(&fp.refdes));
                out.placed.push(l.clone());
            }
            None => out.lost.push(fp.id.clone()),
        }
    }
    out
}

/// Unclipped legend of `side`: courtyard outline and pin-1 dot of every footprint, the reference
/// designators where `labels` puts them, and the PCB text and dimensions.
pub fn raw_legend(p: &Project, side: Side) -> Vec<Stroke> {
    let mut out = part_strokes(p, side);
    for l in labels(p, side).placed {
        let text = &p.pcb.footprints[&l.footprint_id].refdes;
        let mirror = side == Side::Bottom;
        for (a, b) in placed_text(text, l.at, l.height, l.rotation, mirror) {
            out.push(Stroke {
                a,
                b,
                width: LINE_WIDTH,
            });
        }
    }
    out.extend(drawing_strokes(p, side));
    out
}

/// The courtyard outline of every footprint on `side`, by footprint, unclipped.
fn outlines(p: &Project, side: Side) -> Vec<(Id, Stroke)> {
    let mut out = Vec::new();
    for fp in p.pcb.footprints.values().filter(|f| f.side == side) {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let area = def.footprint.courtyard_area();
        // A rectangle starts at its lower left corner however the part is turned.
        let area = match courtyard(p, fp).filter(|_| area.as_rect().is_some()) {
            Some(r) => Area::from_rect(r),
            None => area.placed(fp.position, fp.rotation, fp.side),
        };
        for c in area.rings() {
            for (i, a) in c.iter().enumerate() {
                let line = Stroke {
                    a: *a,
                    b: c[(i + 1) % c.len()],
                    width: LINE_WIDTH,
                };
                out.push((fp.id.clone(), line));
            }
        }
    }
    out
}

/// The part outlines as the legend prints them, by footprint: clipped like `legend`.
pub fn printed_outlines(p: &Project, side: Side) -> Vec<(Id, Stroke)> {
    let openings = mask_openings(p, side.copper());
    let edge = BoardEdge::new(p);
    let mut out = vec![];
    for (id, line) in outlines(p, side) {
        for piece in clip(&line, &openings, MASK_CLEARANCE) {
            out.extend(edge.clip(&piece).into_iter().map(|s| (id.clone(), s)));
        }
    }
    out
}

/// Courtyard outline and pin-1 dot of every footprint on `side`.
pub fn part_strokes(p: &Project, side: Side) -> Vec<Stroke> {
    let lines = outlines(p, side).into_iter();
    let dots = pin1_dots(p, side).into_iter();
    lines.chain(dots).map(|(_, stroke)| stroke).collect()
}

/// Strokes of `text` with cap height `height`, its baseline centred on `at` and turned by `rot`
/// about `at`; `mirror` flips it first (bottom side, read from below).
pub fn placed_text(
    text: &str,
    at: Point,
    height: Nm,
    rot: Rotation,
    mirror: bool,
) -> Vec<(Point, Point)> {
    let turn = |q: Point| at.plus(rot.apply(q.minus(at)));
    text_strokes(text, at, height, mirror)
        .into_iter()
        .map(|(a, b)| (turn(a), turn(b)))
        .collect()
}

/// Unclipped strokes of one PCB text on the silk of `side`.
pub fn text_ink(t: &PcbText, side: Side) -> Vec<Stroke> {
    let mirror = side == Side::Bottom;
    placed_text(&t.text, t.position, t.size, t.rotation, mirror)
        .into_iter()
        .map(|(a, b)| Stroke {
            a,
            b,
            width: t.line_width(),
        })
        .collect()
}

/// Legend strokes of the PCB text and dimensions on the silk of `side` (schema v4, ADR-0042).
/// Documentation-layer objects are not fabricated and have none.
pub fn drawing_strokes(p: &Project, side: Side) -> Vec<Stroke> {
    let mirror = side == Side::Bottom;
    let mut out = Vec::new();
    for t in p
        .pcb
        .texts
        .values()
        .filter(|t| t.layer.silk_side() == Some(side))
    {
        out.extend(text_ink(t, side));
    }
    for d in p
        .pcb
        .dimensions
        .values()
        .filter(|d| d.layer.silk_side() == Some(side))
    {
        let g = d.drawing();
        let label = placed_text(&g.label, g.label_at, g.text_size, g.label_rotation, mirror);
        for (a, b) in g.lines.into_iter().chain(label) {
            out.push(Stroke {
                a,
                b,
                width: DEFAULT_DRAW_STROKE_NM,
            });
        }
    }
    out
}

/// Legend of `side` clipped so no ink comes within `MASK_CLEARANCE` of a mask opening or within
/// `EDGE_CLEARANCE` of the board edge and cut-outs, and none lies off the board.
pub fn legend(p: &Project, side: Side) -> Vec<Stroke> {
    // Parts that wait beside the board print nothing on it.
    let off = crate::board::not_placed(p);
    let mut on_board = std::borrow::Cow::Borrowed(p);
    if !off.is_empty() {
        let parts = &mut on_board.to_mut().pcb.footprints;
        parts.retain(|id, _| !off.contains(id));
    }
    let p = on_board.as_ref();
    let openings = mask_openings(p, side.copper());
    let edge = BoardEdge::new(p);
    let area = BoardArea::new(p);
    raw_legend(p, side)
        .iter()
        .filter(|s| area.touches(&s.shape().bbox()))
        .flat_map(|s| clip(s, &openings, MASK_CLEARANCE))
        .flat_map(|s| edge.clip(&s))
        .collect()
}

/// The board outline and cut-outs, as the legend is clipped to them.
pub struct BoardEdge {
    outline: Vec<Point>,
    cutouts: Vec<Vec<Point>>,
    /// Every edge as something to keep clear of.
    edges: Vec<Opening>,
}

impl BoardEdge {
    pub fn new(p: &Project) -> BoardEdge {
        let outline = p.pcb.board.outline_path();
        let cutouts: Vec<Vec<Point>> = p.pcb.cutouts.values().map(|c| c.outline.clone()).collect();
        let mut edges = vec![];
        for poly in cutouts.iter().chain([&outline]).filter(|o| o.len() >= 3) {
            for (i, a) in poly.iter().enumerate() {
                edges.push(Opening {
                    footprint_id: Id::new(),
                    refdes: String::new(),
                    pad: String::new(),
                    shape: Shape {
                        core: Core::Segment(*a, poly[(i + 1) % poly.len()]),
                        radius: 0.0,
                    },
                });
            }
        }
        BoardEdge {
            outline,
            cutouts,
            edges,
        }
    }

    /// The parts of `s` on the board and clear of its edges. Without an outline nothing is cut
    /// but the cut-outs.
    pub fn clip(&self, s: &Stroke) -> Vec<Stroke> {
        let mut out = clip(s, &self.edges, EDGE_CLEARANCE);
        // A piece no longer meets an edge, so one point tells on which side it lies.
        out.retain(|s| {
            let within = |o: &Vec<Point>| o.len() >= 3 && point_in_polygon(s.a, o);
            (self.outline.len() < 3 || within(&self.outline)) && !self.cutouts.iter().any(within)
        });
        out
    }
}

/// Distance from `pt` to a shape's core (0 inside a polygon core).
fn core_dist(pt: Point, core: &Core) -> f64 {
    match core {
        Core::Segment(a, b) => point_segment_distance(pt, *a, *b),
        Core::Polygon(poly) => {
            if point_in_polygon(pt, poly) {
                0.0
            } else {
                eak_core::geom::point_polygon_boundary_distance(pt, poly)
            }
        }
    }
}

/// Remove the parts of `s` whose ink would come within `clearance` of any opening.
/// Pieces shorter than the stroke width are dropped (they would print as blobs).
pub fn clip(s: &Stroke, openings: &[Opening], clearance: Nm) -> Vec<Stroke> {
    let half = s.width as f64 / 2.0;
    let (ax, ay) = (s.a.x as f64, s.a.y as f64);
    let (dx, dy) = ((s.b.x - s.a.x) as f64, (s.b.y - s.a.y) as f64);
    let len = (dx * dx + dy * dy).sqrt();
    let at = |t: f64| Point::new((ax + t * dx).round() as Nm, (ay + t * dy).round() as Nm);
    let mut cut: Vec<(f64, f64)> = Vec::new();
    let reach = s.shape().bbox().inflate(clearance);
    for o in openings {
        if !o.shape.bbox().intersects(&reach) {
            continue;
        }
        let keep_out = o.shape.radius + half + clearance as f64;
        let f = |t: f64| core_dist(at(t), &o.shape.core) - keep_out;
        if len == 0.0 {
            if f(0.0) < 0.0 {
                return vec![];
            }
            continue;
        }
        // Distance to a convex set is convex along a line: ternary-search its minimum,
        // then bisect each side for the boundary crossings.
        let (mut lo, mut hi) = (0.0f64, 1.0f64);
        for _ in 0..100 {
            let m1 = lo + (hi - lo) / 3.0;
            let m2 = hi - (hi - lo) / 3.0;
            if f(m1) <= f(m2) {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        let tmin = (lo + hi) / 2.0;
        if f(tmin) >= 0.0 {
            continue;
        }
        let crossing = |mut inside: f64, mut outside: f64| {
            for _ in 0..64 {
                let m = (inside + outside) / 2.0;
                if f(m) < 0.0 {
                    inside = m;
                } else {
                    outside = m;
                }
            }
            outside
        };
        let t0 = if f(0.0) < 0.0 {
            0.0
        } else {
            crossing(tmin, 0.0)
        };
        let t1 = if f(1.0) < 0.0 {
            1.0
        } else {
            crossing(tmin, 1.0)
        };
        // Widen by 2 nm so rounding to integer nanometres never re-enters the keep-out.
        let pad = 2.0 / len;
        cut.push(((t0 - pad).max(0.0), (t1 + pad).min(1.0)));
    }
    if len == 0.0 {
        return vec![*s];
    }
    cut.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut start = 0.0f64;
    let mut emit = |t0: f64, t1: f64| {
        if (t1 - t0) * len >= s.width as f64 {
            out.push(Stroke {
                a: at(t0),
                b: at(t1),
                width: s.width,
            });
        }
    };
    for (t0, t1) in cut {
        if t0 > start {
            emit(start, t0);
        }
        start = start.max(t1);
    }
    if start < 1.0 {
        emit(start, 1.0);
    }
    out
}

/// Glyph strokes on a 4 × 6 unit grid (x right, y up, baseline at 0).
type Glyph = &'static [&'static [(i8, i8)]];

const BOX: Glyph = &[&[(0, 0), (4, 0), (4, 6), (0, 6), (0, 0)]];
const RING: &[(i8, i8)] = &[
    (1, 0),
    (3, 0),
    (4, 1),
    (4, 5),
    (3, 6),
    (1, 6),
    (0, 5),
    (0, 1),
    (1, 0),
];
const P_BOWL: &[(i8, i8)] = &[(0, 0), (0, 6), (3, 6), (4, 5), (4, 4), (3, 3), (0, 3)];

/// Stroke glyph for `ch` (case-insensitive). Unsupported characters draw a hollow box so a
/// missing glyph is visible on the board instead of silently vanishing.
/// Whether the stroke font draws `ch` (anything else is drawn as a hollow box).
pub fn has_glyph(ch: char) -> bool {
    glyph(ch) != BOX
}

pub fn glyph(ch: char) -> Glyph {
    match ch.to_ascii_uppercase() {
        'A' => &[&[(0, 0), (0, 4), (2, 6), (4, 4), (4, 0)], &[(0, 3), (4, 3)]],
        'B' => &[
            &[(0, 0), (0, 6), (3, 6), (4, 5), (4, 4), (3, 3), (0, 3)],
            &[(3, 3), (4, 2), (4, 1), (3, 0), (0, 0)],
        ],
        'C' => &[&[
            (4, 1),
            (3, 0),
            (1, 0),
            (0, 1),
            (0, 5),
            (1, 6),
            (3, 6),
            (4, 5),
        ]],
        'D' => &[&[(0, 0), (0, 6), (2, 6), (4, 4), (4, 2), (2, 0), (0, 0)]],
        'E' => &[&[(4, 0), (0, 0), (0, 6), (4, 6)], &[(0, 3), (3, 3)]],
        'F' => &[&[(0, 0), (0, 6), (4, 6)], &[(0, 3), (3, 3)]],
        'G' => &[&[
            (4, 5),
            (3, 6),
            (1, 6),
            (0, 5),
            (0, 1),
            (1, 0),
            (3, 0),
            (4, 1),
            (4, 3),
            (2, 3),
        ]],
        'H' => &[&[(0, 0), (0, 6)], &[(4, 0), (4, 6)], &[(0, 3), (4, 3)]],
        'I' => &[&[(1, 0), (3, 0)], &[(2, 0), (2, 6)], &[(1, 6), (3, 6)]],
        'J' => &[&[(4, 6), (4, 1), (3, 0), (1, 0), (0, 1)]],
        'K' => &[&[(0, 0), (0, 6)], &[(4, 6), (0, 2)], &[(1, 3), (4, 0)]],
        'L' => &[&[(0, 6), (0, 0), (4, 0)]],
        'M' => &[&[(0, 0), (0, 6), (2, 3), (4, 6), (4, 0)]],
        'N' => &[&[(0, 0), (0, 6), (4, 0), (4, 6)]],
        'O' => &[RING],
        'P' => &[P_BOWL],
        'Q' => &[RING, &[(2, 2), (4, 0)]],
        'R' => &[P_BOWL, &[(2, 3), (4, 0)]],
        'S' => &[&[
            (4, 5),
            (3, 6),
            (1, 6),
            (0, 5),
            (0, 4),
            (1, 3),
            (3, 3),
            (4, 2),
            (4, 1),
            (3, 0),
            (1, 0),
            (0, 1),
        ]],
        'T' => &[&[(0, 6), (4, 6)], &[(2, 6), (2, 0)]],
        'U' => &[&[(0, 6), (0, 1), (1, 0), (3, 0), (4, 1), (4, 6)]],
        'V' => &[&[(0, 6), (2, 0), (4, 6)]],
        'W' => &[&[(0, 6), (1, 0), (2, 3), (3, 0), (4, 6)]],
        'X' => &[&[(0, 0), (4, 6)], &[(0, 6), (4, 0)]],
        'Y' => &[&[(0, 6), (2, 3), (4, 6)], &[(2, 3), (2, 0)]],
        'Z' => &[&[(0, 6), (4, 6), (0, 0), (4, 0)]],
        // Slashed zero keeps 0 distinct from O.
        '0' => &[RING, &[(0, 1), (4, 5)]],
        '1' => &[&[(1, 5), (2, 6), (2, 0)], &[(1, 0), (3, 0)]],
        '2' => &[&[(0, 5), (1, 6), (3, 6), (4, 5), (4, 4), (0, 0), (4, 0)]],
        '3' => &[
            &[
                (0, 5),
                (1, 6),
                (3, 6),
                (4, 5),
                (4, 4),
                (3, 3),
                (4, 2),
                (4, 1),
                (3, 0),
                (1, 0),
                (0, 1),
            ],
            &[(1, 3), (3, 3)],
        ],
        '4' => &[&[(3, 0), (3, 6), (0, 2), (4, 2)]],
        '5' => &[&[
            (4, 6),
            (0, 6),
            (0, 3),
            (3, 3),
            (4, 2),
            (4, 1),
            (3, 0),
            (1, 0),
            (0, 1),
        ]],
        '6' => &[&[
            (3, 6),
            (1, 6),
            (0, 5),
            (0, 1),
            (1, 0),
            (3, 0),
            (4, 1),
            (4, 2),
            (3, 3),
            (0, 3),
        ]],
        '7' => &[&[(0, 6), (4, 6), (1, 0)]],
        '8' => &[&[
            (1, 3),
            (0, 4),
            (0, 5),
            (1, 6),
            (3, 6),
            (4, 5),
            (4, 4),
            (3, 3),
            (1, 3),
            (0, 2),
            (0, 1),
            (1, 0),
            (3, 0),
            (4, 1),
            (4, 2),
            (3, 3),
        ]],
        '9' => &[&[
            (1, 0),
            (3, 0),
            (4, 1),
            (4, 5),
            (3, 6),
            (1, 6),
            (0, 5),
            (0, 4),
            (1, 3),
            (4, 3),
        ]],
        '-' => &[&[(1, 3), (3, 3)]],
        '+' => &[&[(0, 3), (4, 3)], &[(2, 1), (2, 5)]],
        '_' => &[&[(0, 0), (4, 0)]],
        '.' => &[&[(2, 0), (2, 0)]],
        '/' => &[&[(0, 0), (4, 6)]],
        ' ' => &[],
        _ => BOX,
    }
}

/// Glyph advance in grid units (4 units of glyph + 2 of spacing).
const ADVANCE: i64 = 6;
const CAP_UNITS: i64 = 6;

/// Width of `text` at cap height `height`.
pub fn text_width(text: &str, height: Nm) -> Nm {
    let n = text.chars().count() as i64;
    if n == 0 {
        return 0;
    }
    (n * ADVANCE - 2) * height / CAP_UNITS
}

/// Centre-lines of `text` set horizontally with its baseline centred on `base`. `mirror`
/// flips it left-to-right so bottom-side text reads correctly when viewed from below.
pub fn text_strokes(text: &str, base: Point, height: Nm, mirror: bool) -> Vec<(Point, Point)> {
    let left = base.x - text_width(text, height) / 2;
    let mut out = Vec::new();
    for (k, ch) in text.chars().enumerate() {
        let x0 = k as i64 * ADVANCE;
        for line in glyph(ch) {
            let pt = |&(gx, gy): &(i8, i8)| {
                let x = left + (x0 + gx as i64) * height / CAP_UNITS;
                let x = if mirror { 2 * base.x - x } else { x };
                Point::new(x, base.y + gy as i64 * height / CAP_UNITS)
            };
            let pts: Vec<Point> = line.iter().map(pt).collect();
            if pts.len() == 1 {
                out.push((pts[0], pts[0]));
            }
            for w in pts.windows(2) {
                out.push((w[0], w[1]));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_opening(c: Point, w: Nm, h: Nm) -> Opening {
        Opening {
            footprint_id: "fp".into(),
            refdes: "U1".into(),
            pad: "1".into(),
            shape: pad_shape(c, eak_core::Rotation::R0, eak_core::PadShape::Rect, w, h),
        }
    }

    #[test]
    fn every_refdes_character_has_a_distinct_glyph() {
        let chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-+_./";
        for (i, a) in chars.chars().enumerate() {
            assert_ne!(glyph(a), BOX, "{a} has no glyph");
            for b in chars.chars().skip(i + 1) {
                assert_ne!(glyph(a), glyph(b), "{a} and {b} share a glyph");
            }
            for line in glyph(a) {
                for &(x, y) in *line {
                    assert!((0..=4).contains(&x) && (0..=6).contains(&y), "{a}");
                }
            }
        }
        assert_eq!(glyph('r'), glyph('R'));
        assert_eq!(glyph('§'), BOX);
    }

    #[test]
    fn text_is_centred_and_bottom_text_is_mirrored() {
        let base = Point::mm(10.0, 5.0);
        let w = text_width("R8", TEXT_HEIGHT);
        assert_eq!(w, 10 * TEXT_HEIGHT / 6);
        let top = text_strokes("R8", base, TEXT_HEIGHT, false);
        let bot = text_strokes("R8", base, TEXT_HEIGHT, true);
        assert_eq!(top.len(), bot.len());
        let xs = |v: &[(Point, Point)]| {
            let it = v.iter().flat_map(|(a, b)| [a.x, b.x]);
            (it.clone().min().unwrap(), it.max().unwrap())
        };
        assert_eq!(xs(&top), (base.x - w / 2, base.x + w / 2));
        assert_eq!(xs(&bot), xs(&top));
        for ((a, b), (c, d)) in top.iter().zip(&bot) {
            assert_eq!((a.x + c.x, b.x + d.x), (2 * base.x, 2 * base.x));
            assert_eq!((a.y, b.y), (c.y, d.y));
        }
        let ys = top.iter().flat_map(|(a, b)| [a.y, b.y]);
        assert_eq!(ys.clone().min(), Some(base.y));
        assert_eq!(ys.max(), Some(base.y + TEXT_HEIGHT));
    }

    /// A 20 x 12 mm board with the given 0603 resistors.
    fn resistors(at: &[(f64, f64)]) -> Project {
        let mut p = Project::new("labels");
        let c = Point::mm;
        p.pcb.board.outline = vec![c(0.0, 0.0), c(20.0, 0.0), c(20.0, 12.0), c(0.0, 12.0)];
        let def = eak_core::builtin::get("R_0603").unwrap();
        for (i, (x, y)) in at.iter().enumerate() {
            let id = format!("fp_{i}");
            let fp = FootprintInstance {
                id: id.clone(),
                symbol_id: format!("sym_{i}"),
                component_id: def.id.clone(),
                refdes: format!("R{}", i + 1),
                position: c(*x, *y),
                rotation: Rotation::R0,
                side: Side::Top,
                locked: false,
                pad_nets: Default::default(),
            };
            p.pcb.footprints.insert(id, fp);
        }
        p.library.insert(def.id.clone(), def);
        p
    }

    #[test]
    fn designators_take_the_first_free_slot_around_their_part() {
        // Alone: above, where it always was.
        let p = resistors(&[(10.0, 6.0)]);
        let r = courtyard(&p, &p.pcb.footprints["fp_0"]).unwrap();
        let alone = labels(&p, Side::Top).placed.remove(0);
        assert_eq!(alone.at, Point::new(r.center().x, r.max.y + TEXT_GAP));
        assert_eq!((alone.height, alone.rotation), (TEXT_HEIGHT, Rotation::R0));

        // One against the top edge, and a stack with no room between its parts.
        let p = resistors(&[(4.0, 11.0), (12.0, 7.7), (12.0, 6.0), (12.0, 4.3)]);
        let l = labels(&p, Side::Top);
        assert!(l.lost.is_empty(), "{l:?}");
        let text = |l: &Label| p.pcb.footprints[&l.footprint_id].refdes.clone();
        let ink: Vec<Rect> = l.placed.iter().map(|l| l.ink(&text(l))).collect();
        let board = Rect::from_points(&p.pcb.board.outline).unwrap();
        for (i, a) in ink.iter().enumerate() {
            assert!(board.contains(a.min) && board.contains(a.max), "{l:?}");
            assert!(ink[i + 1..].iter().all(|b| !a.intersects(b)), "{l:?}");
            for fp in p.pcb.footprints.values() {
                assert!(!a.intersects(&courtyard(&p, fp).unwrap()), "{l:?}");
            }
        }
    }

    #[test]
    fn the_pin_1_dot_follows_pad_1_through_every_turn_and_flip() {
        let mut p = resistors(&[(10.0, 6.0)]);
        let def = eak_core::builtin::get("ATTINY85_SOIC-8").unwrap();
        let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
        for side in [Side::Top, Side::Bottom] {
            for rotation in turns {
                let fp = p.pcb.footprints.get_mut("fp_0").unwrap();
                fp.component_id = def.id.clone();
                (fp.side, fp.rotation) = (side, rotation);
                p.library.insert(def.id.clone(), def.clone());
                let fp = &p.pcb.footprints["fp_0"];
                // The fabricated legend carries exactly one dot of this size.
                let ink = legend(&p, side);
                let dots: Vec<&Stroke> = ink.iter().filter(|s| s.width == PIN1_DOT).collect();
                assert_eq!(dots.len(), 1, "{side:?} {rotation:?}");
                let dot = dots[0];
                let mut pads: Vec<(f64, &str)> = def
                    .footprint
                    .pads
                    .iter()
                    .map(|pad| (dot.a.dist(p.pad_position(fp, pad)), pad.number.as_str()))
                    .collect();
                pads.sort_by(|a, b| a.0.total_cmp(&b.0));
                assert_eq!(pads[0].1, "1", "{side:?} {rotation:?} {pads:?}");
                assert!(pads[1].0 > pads[0].0 + 100_000.0, "{pads:?}");
                let body = courtyard(&p, fp).unwrap();
                assert!(!dot.shape().bbox().intersects(&body));
                for o in mask_openings(&p, side.copper()) {
                    assert!(distance(&dot.shape(), &o.shape) >= MASK_CLEARANCE as f64);
                }
            }
        }

        // No pad 1, or two of them: no dot rather than a guess.
        let part = p.library.get_mut(&def.id).unwrap();
        part.footprint.pads[0].number = "X".into();
        assert!(pin1_dots(&p, Side::Bottom).is_empty());
        let part = p.library.get_mut(&def.id).unwrap();
        part.footprint.pads[0].number = "1".into();
        part.footprint.pads[1].number = "1".into();
        assert!(pin1_dots(&p, Side::Bottom).is_empty());
    }

    #[test]
    fn the_pin_1_dots_of_two_parts_never_share_a_place() {
        // Turned half round and shifted so that the first choice of both is the same point.
        let mut p = resistors(&[(12.0, 3.2), (6.6, 9.2)]);
        let def = eak_core::builtin::get("ATTINY85_SOIC-8").unwrap();
        p.library.insert(def.id.clone(), def.clone());
        for (id, rotation) in [("fp_0", Rotation::R0), ("fp_1", Rotation::R180)] {
            let fp = p.pcb.footprints.get_mut(id).unwrap();
            (fp.component_id, fp.rotation) = (def.id.clone(), rotation);
        }
        let dots = pin1_dots(&p, Side::Top);
        assert_eq!(dots.len(), 2);
        let gap = distance(&dots[0].1.shape(), &dots[1].1.shape());
        assert!(gap >= LINE_WIDTH as f64, "{dots:?}");
        for (id, dot) in &dots {
            assert!(!dot_inside_outline(&p, &p.pcb.footprints[id], dot));
        }
    }

    #[test]
    fn a_crowded_ic_carries_its_pin_1_dot_inside_the_outline() {
        let packages = [
            "STM32F103CB_LQFP-48",
            "STM32L432KC_QFN-32",
            "ATTINY85_SOIC-8",
        ];
        for part in packages {
            let mut p = resistors(&[(20.0, 20.0)]);
            let c = Point::mm;
            p.pcb.board.outline = vec![c(0.0, 0.0), c(40.0, 0.0), c(40.0, 40.0), c(0.0, 40.0)];
            let def = eak_core::builtin::get(part).unwrap();
            p.library.insert(def.id.clone(), def.clone());
            let fp = p.pcb.footprints.get_mut("fp_0").unwrap();
            (fp.component_id, fp.rotation) = (def.id.clone(), Rotation::R90);
            let ic = fp.clone();
            let body = courtyard(&p, &ic).unwrap();
            // The same part all round, corners too, 0.2 mm away.
            let (dx, dy) = (body.width() + 200_000, body.height() + 200_000);
            for i in (0..9).filter(|i| *i != 4) {
                let mut other = ic.clone();
                other.id = format!("near_{i}");
                let step = Point::new((i % 3 - 1) * dx, (i / 3 - 1) * dy);
                other.position = ic.position.plus(step);
                p.pcb.footprints.insert(other.id.clone(), other);
            }
            let dots = pin1_dots(&p, Side::Top);
            let dot = dots.iter().find(|(id, _)| id == "fp_0").expect(part).1;
            assert!(body.contains(dot.a), "{part}: {dot:?}");
            let gap = |o: &Opening| distance(&dot.shape(), &o.shape);
            let openings = mask_openings(&p, Side::Top.copper());
            let near = openings.iter().min_by(|a, b| gap(a).total_cmp(&gap(b)));
            let near = near.unwrap();
            assert_eq!(near.footprint_id, "fp_0", "{part}");
            assert_eq!(near.pad, "1", "{part}");
            assert!(gap(near) >= MASK_CLEARANCE as f64);
        }
    }

    #[test]
    fn a_designator_without_room_is_left_out_and_named() {
        let mut p = resistors(&[(2.0, 1.2)]);
        let c = Point::mm;
        p.pcb.board.outline = vec![c(0.0, 0.0), c(4.0, 0.0), c(4.0, 2.4), c(0.0, 2.4)];
        let l = labels(&p, Side::Top);
        assert_eq!((l.placed.len(), l.lost), (0, vec!["fp_0".to_string()]));
    }

    #[test]
    fn the_legend_stops_at_the_board_edge_and_cut_outs() {
        // Half over the left edge, as an overhanging connector stands.
        let mut p = resistors(&[(0.5, 6.0), (10.0, 6.0)]);
        let c = Point::mm;
        let slot = vec![c(10.5, 2.0), c(12.5, 2.0), c(12.5, 10.0), c(10.5, 10.0)];
        p.pcb.cutouts.insert(
            "cut".into(),
            eak_core::Cutout {
                id: "cut".into(),
                outline: slot,
            },
        );
        let ink = legend(&p, Side::Top);
        assert!(!ink.is_empty());
        for s in &ink {
            let b = s.shape().bbox();
            assert!(b.min.x >= EDGE_CLEARANCE - 5, "{s:?}");
            let hole = Rect {
                min: c(10.5, 2.0),
                max: c(12.5, 10.0),
            };
            assert!(!b.intersects(&hole.inflate(EDGE_CLEARANCE - 5)), "{s:?}");
        }
    }

    #[test]
    fn clip_removes_ink_over_openings_and_keeps_the_rest() {
        let o = rect_opening(Point::mm(5.0, 0.0), 1_000_000, 1_000_000);
        let s = Stroke {
            a: Point::mm(0.0, 0.0),
            b: Point::mm(10.0, 0.0),
            width: LINE_WIDTH,
        };
        let parts = clip(&s, std::slice::from_ref(&o), MASK_CLEARANCE);
        assert_eq!(parts.len(), 2);
        let keep = 500_000 + LINE_WIDTH / 2 + MASK_CLEARANCE;
        assert!((parts[0].b.x - (5_000_000 - keep)).abs() <= 3);
        assert!((parts[1].a.x - (5_000_000 + keep)).abs() <= 3);
        assert_eq!((parts[0].a, parts[1].b), (s.a, s.b));
        for p in &parts {
            let d = distance(&p.shape(), &o.shape);
            assert!(d >= MASK_CLEARANCE as f64 - 1.0, "{d}");
        }
        // A stroke clear of every opening is unchanged; a dot over a pad disappears.
        let far = Stroke {
            a: Point::mm(0.0, 3.0),
            b: Point::mm(10.0, 3.0),
            width: LINE_WIDTH,
        };
        assert_eq!(
            clip(&far, std::slice::from_ref(&o), MASK_CLEARANCE),
            vec![far]
        );
        let dot = Stroke {
            a: Point::mm(5.0, 0.6),
            b: Point::mm(5.0, 0.6),
            width: PIN1_DOT,
        };
        assert!(clip(&dot, &[o], MASK_CLEARANCE).is_empty());
    }

    #[test]
    fn clip_against_round_and_diagonal_geometry() {
        let o = Opening {
            footprint_id: "fp".into(),
            refdes: "J1".into(),
            pad: "2".into(),
            shape: pad_shape(
                Point::mm(0.0, 0.0),
                eak_core::Rotation::R90,
                eak_core::PadShape::Oval,
                2_000_000,
                1_000_000,
            ),
        };
        let s = Stroke {
            a: Point::mm(-3.0, -2.5),
            b: Point::mm(3.0, 2.0),
            width: LINE_WIDTH,
        };
        let parts = clip(&s, std::slice::from_ref(&o), MASK_CLEARANCE);
        assert_eq!(parts.len(), 2);
        for p in &parts {
            assert!(distance(&p.shape(), &o.shape) >= MASK_CLEARANCE as f64 - 1.0);
        }
        // A stroke ending inside the keep-out is shortened, not split.
        let end_in = Stroke {
            a: Point::mm(-3.0, 0.0),
            b: Point::mm(0.0, 0.0),
            width: LINE_WIDTH,
        };
        let parts = clip(&end_in, &[o], MASK_CLEARANCE);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].a, end_in.a);
    }

    #[test]
    fn pcb_text_and_dimensions_join_the_legend_of_their_side_only() {
        use eak_core::{DimensionUnit, DrawLayer, PcbDimension, PcbText};
        let mut p = Project::new("legend");
        let text = |id: &str, layer| PcbText {
            id: id.into(),
            layer,
            position: Point::mm(10.0, 10.0),
            text: "AB".into(),
            size: TEXT_HEIGHT,
            stroke_width: 0,
            rotation: Rotation::R0,
        };
        for (id, layer) in [
            ("top", DrawLayer::TopSilk),
            ("bot", DrawLayer::BottomSilk),
            ("doc", DrawLayer::Documentation),
        ] {
            p.pcb.texts.insert(id.into(), text(id, layer));
        }
        p.pcb.dimensions.insert(
            "dim".into(),
            PcbDimension {
                id: "dim".into(),
                layer: DrawLayer::TopSilk,
                a: Point::mm(0.0, 0.0),
                b: Point::mm(20.0, 0.0),
                offset: 2_000_000,
                unit: DimensionUnit::Mm,
                precision: 1,
                text_size: 0,
            },
        );
        let ab = text_strokes("AB", Point::mm(10.0, 10.0), TEXT_HEIGHT, false).len();
        let label = text_strokes("20.0 mm", Point::default(), TEXT_HEIGHT, false).len();
        let top = drawing_strokes(&p, Side::Top);
        assert_eq!(top.len(), ab + 7 + label);
        assert!(top.iter().all(|s| s.width == DEFAULT_DRAW_STROKE_NM));
        let bottom = drawing_strokes(&p, Side::Bottom);
        assert_eq!(bottom.len(), ab);
        // Bottom text is mirrored about its anchor: the first stroke lands right of it.
        assert!(bottom[0].a.x > Point::mm(10.0, 10.0).x);
        assert_eq!(raw_legend(&p, Side::Top).len(), top.len());
        // A quarter turn stands the text up about its anchor.
        let up = placed_text(
            "AB",
            Point::mm(10.0, 10.0),
            TEXT_HEIGHT,
            Rotation::R90,
            false,
        );
        assert!(up.iter().all(|(a, _)| a.x <= Point::mm(10.0, 10.0).x));
        assert!(has_glyph('A') && has_glyph(' ') && !has_glyph('§'));
    }
}
