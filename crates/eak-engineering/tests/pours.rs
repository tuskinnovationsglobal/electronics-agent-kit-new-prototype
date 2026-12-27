//! The polygons of a zone fill (ADR-0136) on boards whose copper is known by hand.

use eak_core::geom::point_in_polygon;
use eak_core::{CopperLayer, FootprintInstance, Point, Project, Rotation, Side, Track, Via, Zone};
use eak_engineering::copper::{self, distance, Core, Shape, ZoneFill};
use eak_engineering::fill::{Edges, Piece, TOLERANCE};

/// Clearance of the zone, nm.
const GAP: f64 = 300_000.0;
/// What rounding and the margin of the solver may add to a distance, nm.
const ROUNDING: f64 = 150.0;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        .map(|(x, y)| Point::mm(x, y))
        .to_vec()
}

/// A 20 x 20 mm board with a GND zone on the bottom, 1 mm from the edge.
fn board() -> Project {
    let mut p = Project::new("pour");
    p.pcb.board.outline = rect(0.0, 0.0, 20.0, 20.0);
    p.constraints.min_track_width = 150_000;
    p.constraints.default_class.track_width = 250_000;
    zone(&mut p, "z", "GND", rect(1.0, 1.0, 19.0, 19.0));
    p
}

fn zone(p: &mut Project, id: &str, net: &str, outline: Vec<Point>) {
    let z = Zone {
        id: id.into(),
        layer: CopperLayer::Bottom,
        net: net.into(),
        outline,
        clearance: GAP as i64,
    };
    p.pcb.zones.insert(id.into(), z);
}

fn track(p: &mut Project, id: &str, net: &str, a: (f64, f64), b: (f64, f64)) {
    let t = Track {
        id: id.into(),
        layer: CopperLayer::Bottom,
        width: 250_000,
        a: Point::mm(a.0, a.1),
        b: Point::mm(b.0, b.1),
        net: net.into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert(id.into(), t);
}

fn via(p: &mut Project, id: &str, net: &str, at: (f64, f64)) {
    let v = Via {
        id: id.into(),
        position: Point::mm(at.0, at.1),
        drill: 300_000,
        diameter: 600_000,
        net: net.into(),
        from: CopperLayer::Top,
        to: CopperLayer::Bottom,
    };
    p.pcb.vias.insert(id.into(), v);
}

/// A part with one square through-hole pad of 1.7 mm on GND.
fn pad(p: &mut Project, id: &str, at: (f64, f64)) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.footprint.pads.truncate(1);
    def.footprint.pads[0].position = Point::default();
    let part = FootprintInstance {
        id: id.into(),
        symbol_id: format!("sym_{id}"),
        component_id: def.id.clone(),
        refdes: id.to_uppercase(),
        position: Point::mm(at.0, at.1),
        rotation: Rotation::R0,
        side: Side::Top,
        pad_nets: [("1".to_string(), "GND".to_string())].into(),
        locked: false,
    };
    p.library.insert(def.id.clone(), def);
    p.pcb.footprints.insert(id.into(), part);
}

/// The fill with the pieces that touch no copper of the net.
fn raw(p: &Project) -> ZoneFill {
    copper::fill_zone_raw(p, "z", &copper::items(p)).unwrap()
}

fn finished(p: &Project) -> ZoneFill {
    copper::fill_zone(p, "z", &copper::items(p)).unwrap()
}

fn lines(pieces: &[Piece]) -> Vec<(Point, Point)> {
    let mut out = vec![];
    for ring in pieces.iter().flat_map(Piece::rings) {
        out.extend((0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()])));
    }
    out
}

/// The distance from a copper object to a line.
fn off(s: &Shape, (a, b): (Point, Point)) -> f64 {
    let core = Core::Segment(a, b);
    distance(s, &Shape { core, radius: 0.0 })
}

fn shape(p: &Project, id: &str) -> Shape {
    let items = copper::items(p);
    let on = |i: &&copper::CopperItem| i.object_id == id && i.layer == CopperLayer::Bottom;
    items.iter().find(on).unwrap().shape.clone()
}

#[test]
fn an_empty_zone_is_its_outline() {
    let f = raw(&board());
    assert_eq!(f.pieces.len(), 1);
    assert!(f.pieces[0].holes.is_empty());
    let area = f.pieces[0].area_mm2();
    assert!((323.98..=324.0).contains(&area), "{area}");
    // The board edge cuts back a zone that reaches over it, by the edge clearance.
    let mut p = board();
    p.pcb.zones.get_mut("z").unwrap().outline = rect(-3.0, -3.0, 23.0, 23.0);
    let edge = p.constraints.board_edge_clearance;
    let low = lines(&raw(&p).pieces).iter().map(|(a, _)| a.x).min();
    assert!((edge..=edge + 200).contains(&low.unwrap()), "{low:?}");
}

#[test]
fn a_track_through_a_pour_leaves_a_slot_of_its_width_and_two_clearances() {
    let mut p = board();
    track(&mut p, "t", "SIG", (0.5, 10.0), (19.5, 10.0));
    let f = raw(&p);
    assert_eq!(f.pieces.len(), 2);
    let at = Edges::new(&f.pieces);
    let half = 125_000 + GAP as i64;
    for x in [3.0, 9.7, 16.0] {
        for side in [-1, 1] {
            let y = |d: i64| Point::new(Point::mm(x, 0.0).x, 10_000_000 + side * d);
            assert_eq!(at.piece_at(y(half - 1)), None);
            assert!(at.piece_at(y(half + ROUNDING as i64)).is_some());
        }
    }
}

#[test]
fn a_via_leaves_a_round_hole() {
    let mut p = board();
    via(&mut p, "v", "SIG", (10.0, 10.0));
    let f = raw(&p);
    assert_eq!((f.pieces.len(), f.pieces[0].holes.len()), (1, 1));
    let hole = &f.pieces[0].holes[0];
    assert!((12..=80).contains(&hole.len()), "{} corners", hole.len());
    let v = shape(&p, "v");
    for i in 0..hole.len() {
        let (a, b) = (hole[i], hole[(i + 1) % hole.len()]);
        assert!(off(&v, (a, b)) >= GAP, "{a:?} {b:?}");
        assert!(off(&v, (a, a)) <= GAP + TOLERANCE + ROUNDING, "{a:?}");
    }
}

/// A slanted track: its slot has two long straight sides, not steps at the pitch of a raster.
#[test]
fn a_slanted_track_leaves_no_staircase() {
    let mut p = board();
    track(&mut p, "t", "SIG", (4.0, 3.0), (16.0, 14.5));
    let f = raw(&p);
    let t = shape(&p, "t");
    let mut near = lines(&f.pieces);
    near.retain(|l| off(&t, *l) < GAP + 2.0 * TOLERANCE);
    assert!(near.len() <= 60, "{} edges round one track", near.len());
    let long = near.iter().filter(|(a, b)| a.dist(*b) > 16e6).count();
    assert_eq!(long, 2);
    let mut in_a_row = 0;
    for (a, b) in near {
        let step = (a.x == b.x || a.y == b.y) && a.dist(b) < 300_000.0;
        in_a_row = if step { in_a_row + 1 } else { 0 };
        assert!(in_a_row < 2, "steps at {a:?}");
        assert!(off(&t, (a, b)) >= GAP);
    }
}

#[test]
fn a_sliver_between_two_tracks_disappears() {
    for (left, stays) in [(0.13, false), (0.17, true)] {
        let mut p = board();
        // Copper `left` mm wide would remain between the two clearances.
        let half = (left + 0.25 + 2.0 * 0.3) / 2.0;
        for (id, y) in [("a", 10.0 - half), ("b", 10.0 + half)] {
            track(&mut p, id, "SIG", (0.5, y), (19.5, y));
        }
        let f = raw(&p);
        assert_eq!(f.pieces.len(), if stays { 3 } else { 2 }, "{left}");
        let middle = Edges::new(&f.pieces).piece_at(Point::mm(10.0, 10.0));
        assert_eq!(middle.is_some(), stays, "{left}");
    }
}

#[test]
fn a_piece_without_copper_of_its_net_is_removed_and_counted() {
    let mut p = board();
    track(&mut p, "cut", "SIG", (0.5, 10.0), (19.5, 10.0));
    via(&mut p, "v", "GND", (5.0, 5.0));
    let f = finished(&p);
    assert_eq!((f.pieces.len(), f.removed_islands), (1, 1));
    let at = Edges::new(&f.pieces);
    assert!(at.piece_at(Point::mm(15.0, 5.0)).is_some());
    assert_eq!(at.piece_at(Point::mm(15.0, 15.0)), None);
    // With ground copper on the other side both stay.
    track(&mut p, "g", "GND", (5.0, 15.0), (8.0, 15.0));
    assert_eq!(finished(&p).pieces.len(), 2);
}

/// The copper along a line, as (start, end) in nm from `from`, found in steps of 1 um.
fn runs(pieces: &[Piece], from: Point, dir: (i64, i64), length: i64) -> Vec<(i64, i64)> {
    let at = Edges::new(pieces);
    let mut out: Vec<(i64, i64)> = vec![];
    for d in (0..length).step_by(1000) {
        let q = Point::new(from.x + dir.0 * d, from.y + dir.1 * d);
        if at.piece_at(q).is_none() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.1 == d => last.1 = d + 1000,
            _ => out.push((d, d + 1000)),
        }
    }
    out
}

#[test]
fn a_relief_has_four_spokes_of_the_track_width() {
    let mut p = board();
    pad(&mut p, "j1", (10.0, 10.0));
    let f = finished(&p);
    assert_eq!(f.pieces.len(), 1);
    // Along the middle of the gap on each side of the 1.7 mm pad: one spoke and nothing else.
    for (x, y, dir) in [
        (9.0, 9.0, (1, 0)),
        (9.0, 11.0, (1, 0)),
        (9.0, 9.0, (0, 1)),
        (11.0, 9.0, (0, 1)),
    ] {
        let found = runs(&f.pieces, Point::mm(x, y), dir, 2_000_000);
        assert_eq!(found.len(), 1, "{found:?}");
        let (a, b) = found[0];
        assert!((b - a - 250_000).abs() <= 2_000, "{found:?}");
        assert!((a + b - 2_000_000).abs() <= 3_000, "{found:?}");
    }
    // Four openings between the spokes, each a hole of its own.
    assert_eq!(f.pieces[0].holes.len(), 4);
}

/// A spoke that would come too close to other copper is not drawn, and the others stay.
#[test]
fn a_blocked_spoke_is_left_out() {
    let mut p = board();
    pad(&mut p, "j1", (10.0, 10.0));
    track(&mut p, "t", "SIG", (11.6, 8.5), (11.6, 11.5));
    let f = finished(&p);
    let right = runs(&f.pieces, Point::mm(11.0, 9.0), (0, 1), 2_000_000);
    assert!(right.is_empty(), "{right:?}");
    let left = runs(&f.pieces, Point::mm(9.0, 9.0), (0, 1), 2_000_000);
    assert_eq!(left.len(), 1);
}

/// The smaller zone has priority. It is L-shaped here, so no convex obstacle.
#[test]
fn a_smaller_zone_is_cut_out_with_the_clearance() {
    let mut p = board();
    let l = [
        (6.0, 6.0),
        (12.0, 6.0),
        (12.0, 8.0),
        (8.0, 8.0),
        (8.0, 12.0),
        (6.0, 12.0),
    ];
    let l = l.map(|(x, y)| Point::mm(x, y)).to_vec();
    zone(&mut p, "inner", "VCC", l);
    let f = raw(&p);
    let at = Edges::new(&f.pieces);
    for (x, y, copper) in [
        (7.0, 7.0, false),
        (8.29, 10.0, false),
        (8.31, 10.0, true),
        (10.0, 8.29, false),
        (10.0, 8.31, true),
        (5.71, 9.0, false),
        (5.69, 9.0, true),
    ] {
        let found = at.piece_at(Point::mm(x, y)).is_some();
        assert_eq!(found, copper, "{x} {y}");
    }
}

/// A board larger than the 32-bit range of the polygon engine in nanometres.
#[test]
fn a_board_of_three_metres_is_filled() {
    let mut p = board();
    p.pcb.board.outline = rect(0.0, 0.0, 3000.0, 20.0);
    p.pcb.zones.get_mut("z").unwrap().outline = rect(1.0, 1.0, 2999.0, 19.0);
    via(&mut p, "v", "SIG", (2990.0, 10.0));
    let f = raw(&p);
    assert_eq!((f.pieces.len(), f.pieces[0].holes.len()), (1, 1));
    let v = shape(&p, "v");
    let near = lines(&f.pieces).into_iter().map(|l| off(&v, l));
    assert!(near.fold(f64::INFINITY, f64::min) >= GAP);
}

/// Formats without holes get one closed line; the slits between the rings must not cost area.
#[test]
fn a_piece_cut_open_is_one_line_with_the_same_area() {
    let mut p = board();
    for (k, at) in [
        (8.0, 8.0),
        (12.0, 8.0),
        (10.0, 8.0),
        (10.0, 13.0),
        (5.0, 13.0),
    ]
    .into_iter()
    .enumerate()
    {
        via(&mut p, &format!("v{k}"), "SIG", at);
    }
    let f = raw(&p);
    let piece = &f.pieces[0];
    assert_eq!(piece.holes.len(), 5);
    let line = piece.cut_open();
    let corners: usize = piece.rings().map(Vec::len).sum();
    // For each hole its first corner once more, and the other end of the slit twice, or once where
    // that is a corner already.
    assert!((corners + 2 * 5..=corners + 3 * 5).contains(&line.len()));
    let area = eak_core::geom::polygon_area2(&line) as f64 / 2e12;
    assert!((area - piece.area_mm2()).abs() < 1e-6, "{area}");
}

/// The look-up by tiles says what the polygons say, also where a tile has no edge.
#[test]
fn a_place_is_in_the_piece_whose_polygon_holds_it() {
    let mut p = board();
    track(&mut p, "t", "SIG", (0.5, 7.0), (19.5, 12.0));
    for (k, x) in [4.0, 7.5, 11.0].into_iter().enumerate() {
        via(&mut p, &format!("v{k}"), "SIG", (x, 15.0));
    }
    let f = raw(&p);
    assert_eq!(f.pieces.len(), 2);
    let mut seen = [0; 3];
    for x in 0..=100 {
        for y in 0..=100 {
            let at = Point::mm(0.2003 * f64::from(x), 0.2007 * f64::from(y));
            let holds = |piece: &Piece| {
                let odd = piece.rings().filter(|r| point_in_polygon(at, r)).count();
                odd % 2 == 1
            };
            let want = f.pieces.iter().position(holds);
            assert_eq!(f.edges.piece_at(at), want, "{at:?}");
            seen[want.unwrap_or(2)] += 1;
        }
    }
    assert!(seen.iter().all(|n| *n > 100), "{seen:?}");
}
