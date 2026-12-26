//! Copper that tracks of other nets keep out of (ADR-0100, DRC-041).
//!
//! * **Pours that carry a load.** A pour on a signal layer is refilled around every new track, so a
//!   track laid across it cuts it in two without breaking a spacing rule. Protected are the pours of
//!   nets with a known current (`current::net_currents`), and pours of any other net but ground over at most a quarter of
//!   the board. Pads inside such a pour may be left for [`ESCAPE_NM`], to a via for instance.
//! * **The gap under a series part of a controlled net**, such as the coupling capacitors of a pair:
//!   a track between its pads runs across the signal.

use crate::board::BoardGeometry;
use crate::copper::{self, distance, CopperItem, Core, ItemKind, Shape, ZoneFill};
use crate::current::net_currents;
use crate::placement_intel::is_ground;
use crate::power_path;
use crate::reference::controlled_nets;
use eak_core::{CopperLayer, Id, LayerKind, Nm, Point, Project};
use std::collections::BTreeSet;

/// How far a track may lead away from a pad inside a protected pour of another net.
pub const ESCAPE_NM: f64 = 1_000_000.0;
/// Share of the board a pour without a declared current may cover and still be protected.
const LOCAL_SHARE: f64 = 0.25;
/// Pieces of a pour smaller than this do not count: slivers at its edge.
const PIECE_MM2: f64 = 2.0;
/// Longest gap under a part that is protected.
const SERIES_NM: f64 = 10_000_000.0;
/// Length inside a protected area that is put down to the routing grid.
const SLACK_NM: f64 = 300_000.0;

/// An area on one layer that only some nets may cross.
#[derive(Debug, Clone)]
pub struct Guard {
    pub layer: CopperLayer,
    pub shape: Shape,
    /// Nets that may be there.
    pub nets: Vec<String>,
    pub label: String,
    /// The zone, or the part over the gap.
    pub object: Id,
    pub pour: bool,
    /// Pads of other nets inside a pour.
    pads: Vec<Shape>,
}

impl Guard {
    /// Whether a track of another net may not pass over `at`, with `half` its width.
    pub fn holds(&self, at: Point, half: f64) -> bool {
        let dot = Shape {
            core: Core::Segment(at, at),
            radius: if self.pour { 0.0 } else { half },
        };
        distance(&dot, &self.shape) <= 0.0
            && !self.pads.iter().any(|s| distance(&dot, s) <= ESCAPE_NM)
    }

    /// Whether a track `a`-`b` of `net` runs through the area.
    pub fn crossed(&self, net: &str, (a, b): (Point, Point), half: f64) -> bool {
        const STEP: f64 = 50_000.0;
        let near = self.shape.bbox().inflate(half as Nm + 1);
        let of = |x: Nm, y: Nm| (x.min(y), x.max(y));
        let ((x0, x1), (y0, y1)) = (of(a.x, b.x), of(a.y, b.y));
        let apart = x1 < near.min.x || x0 > near.max.x || y1 < near.min.y || y0 > near.max.y;
        if apart || self.nets.iter().any(|n| n == net) {
            return false;
        }
        let n = (a.dist(b) / STEP).ceil().max(1.0) as i64;
        let at = |k: i64| Point::new(a.x + (b.x - a.x) * k / n, a.y + (b.y - a.y) * k / n);
        let inside = (0..=n).filter(|k| self.holds(at(*k), half)).count();
        inside as f64 * a.dist(b) / n as f64 > SLACK_NM
    }
}

fn area_mm2(outline: &[Point]) -> f64 {
    let next = outline.iter().cycle().skip(1);
    let twice: f64 = outline
        .iter()
        .zip(next)
        .map(|(a, b)| a.x as f64 * b.y as f64 - b.x as f64 * a.y as f64)
        .sum();
    twice.abs() / 2e12
}

/// The protected pours of the board.
fn pours(p: &Project) -> Vec<&eak_core::Zone> {
    let currents = net_currents(p, &power_path::of_board(p));
    let board = area_mm2(&p.pcb.board.outline);
    let plane = |l: CopperLayer| p.pcb.board.stackup.kind_of(l) == Some(LayerKind::Plane);
    let loaded = |net: &str| currents.get(net).is_some_and(|c| c.amps >= 1.0);
    let zones = p.pcb.zones.values().filter(|z| z.outline.len() >= 3);
    zones
        .filter(|z| !z.net.is_empty() && !is_ground(&z.net) && !plane(z.layer))
        .filter(|z| loaded(&z.net) || area_mm2(&z.outline) <= LOCAL_SHARE * board)
        .collect()
}

/// Every protected area of the board.
pub fn guards(p: &Project, copper: &[CopperItem]) -> Vec<Guard> {
    let pads: Vec<&CopperItem> = copper
        .iter()
        .filter(|it| it.kind == ItemKind::Pad)
        .collect();
    let mut out: Vec<Guard> = vec![];
    for z in pours(p) {
        let shape = Shape {
            core: Core::Polygon(z.outline.clone()),
            radius: 0.0,
        };
        let foreign = pads
            .iter()
            .filter(|it| it.layer == z.layer && it.net != z.net);
        let inside = foreign.filter(|it| distance(&it.shape, &shape) <= 0.0);
        out.push(Guard {
            layer: z.layer,
            nets: vec![z.net.clone()],
            label: format!("the {} pour, which other nets may not cut [DRC-041]", z.net),
            object: z.id.clone(),
            pour: true,
            pads: inside.map(|it| it.shape.clone()).collect(),
            shape,
        });
    }
    let controlled = controlled_nets(p);
    for fp in p.pcb.footprints.values() {
        let own: Vec<&CopperItem> = pads
            .iter()
            .copied()
            .filter(|it| it.object_id == fp.id)
            .collect();
        let [a, b] = own[..] else { continue };
        let known = [a, b].iter().any(|it| controlled.contains_key(&it.net));
        let quiet = [a, b]
            .iter()
            .any(|it| it.net.is_empty() || is_ground(&it.net));
        if !known || quiet || a.net == b.net || a.layer != b.layer {
            continue;
        }
        let (ba, bb) = (a.shape.bbox(), b.shape.bbox());
        let (ca, cb) = (ba.center(), bb.center());
        if ca.dist(cb) > SERIES_NM {
            continue;
        }
        let sizes = [ba.width(), ba.height(), bb.width(), bb.height()];
        let least = sizes.into_iter().min().unwrap_or(0);
        out.push(Guard {
            layer: a.layer,
            shape: Shape {
                core: Core::Segment(ca, cb),
                radius: least as f64 / 2.0,
            },
            nets: vec![a.net.clone(), b.net.clone()],
            label: format!(
                "the gap under {} between {} and {} [DRC-041]",
                fp.refdes, a.net, b.net
            ),
            object: fp.id.clone(),
            pour: false,
            pads: vec![],
        });
    }
    out
}

/// Pieces of at least [`PIECE_MM2`] in a fill.
fn pieces(fill: &ZoneFill) -> usize {
    let mut cells = vec![0usize; fill.islands as usize + 1];
    for &k in &fill.cells {
        cells[k as usize] += 1;
    }
    let cell = (fill.pitch as f64 / 1e6).powi(2);
    let large = |n: &&usize| **n as f64 * cell >= PIECE_MM2;
    cells[1..].iter().filter(large).count()
}

/// Pours that tracks and vias of other nets split into more pieces than the pads leave them in.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    pub zone: Id,
    pub net: String,
    pub layer: CopperLayer,
    pub pieces: usize,
    /// Tracks and vias of other nets inside the pour.
    pub tracks: Vec<Id>,
    /// Their nets.
    pub by: Vec<String>,
    pub at: Point,
}

/// The protected pours cut by tracks and vias of other nets.
pub fn cuts(p: &Project, copper: &[CopperItem]) -> Vec<Cut> {
    let mut out = vec![];
    for z in pours(p) {
        let shape = Shape {
            core: Core::Polygon(z.outline.clone()),
            radius: 0.0,
        };
        let inside = |it: &&CopperItem| {
            matches!(it.kind, ItemKind::Track | ItemKind::Via)
                && it.layer == z.layer
                && it.net != z.net
                && distance(&it.shape, &shape) <= 0.0
        };
        let tracks: Vec<&CopperItem> = copper.iter().filter(inside).collect();
        let Some(first) = tracks.first() else {
            continue;
        };
        let without: Vec<CopperItem> = copper.iter().filter(|it| !inside(it)).cloned().collect();
        let count = |copper: &[CopperItem]| {
            copper::fill_zone_raw(p, &z.id, copper).map_or(0, |f| pieces(&f))
        };
        let now = count(copper);
        if now <= count(&without) {
            continue;
        }
        let nets: BTreeSet<&str> = tracks.iter().map(|it| it.net.as_str()).collect();
        out.push(Cut {
            zone: z.id.clone(),
            net: z.net.clone(),
            layer: z.layer,
            pieces: now,
            tracks: tracks.iter().map(|it| it.object_id.clone()).collect(),
            by: nets.into_iter().map(String::from).collect(),
            at: first.shape.bbox().center(),
        });
    }
    out
}

/// Tracks that run under a series part of a controlled net: the track, its net and the gap.
pub fn under_parts(p: &Project, geo: &BoardGeometry) -> Vec<(Id, String, Guard)> {
    let guards = guards(p, &geo.copper);
    let gaps: Vec<&Guard> = guards.iter().filter(|g| !g.pour).collect();
    let mut out = vec![];
    for t in p.pcb.tracks.values() {
        let on = gaps.iter().filter(|g| g.layer == t.layer);
        let half = t.width as f64 / 2.0;
        for g in on {
            let mut legs = t.path();
            legs.dedup();
            if legs
                .windows(2)
                .any(|w| g.crossed(&t.net, (w[0], w[1]), half))
            {
                out.push((t.id.clone(), t.net.clone(), (*g).clone()));
            }
        }
    }
    out
}
