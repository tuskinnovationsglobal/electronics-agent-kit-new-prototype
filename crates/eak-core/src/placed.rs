//! Which parts stand on the board (ADR-0132).
//!
//! A part is **unplaced** when the board has an outline and nothing of the part, neither its
//! courtyard nor a pad, touches it. That is where `SyncSchematicToPcb` parks new parts, and a part
//! that wholly missed the board is in the same state: it has no place yet. A part that hangs over
//! the edge touches the board, so it is placed, rightly or wrongly, and the checks judge it.
//!
//! The state follows from the geometry and is never stored, so it cannot go stale: a part moved
//! onto the board is placed whichever command, undo or import moved it. Everything that leaves
//! waiting parts out (pictures, extents, geometry checks) asks here and counts them openly.

use crate::courtyard::{CourtyardLoop, CourtyardRegion};
use crate::geom::{point_in_polygon, polygon_area2, segments_intersect, Point, Rect};
use crate::ir::{FootprintInstance, Id, Project, Sheet};
use crate::library::FootprintDef;
use std::collections::{BTreeMap, BTreeSet};

/// The board's outline, to ask what touches it.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardArea {
    outline: Vec<Point>,
    bounds: Option<Rect>,
}

impl BoardArea {
    pub fn new(p: &Project) -> BoardArea {
        BoardArea::of(p.pcb.board.outline_path())
    }

    /// The area inside `outline` (arcs already flattened).
    pub fn of(outline: Vec<Point>) -> BoardArea {
        let bounds = Rect::from_points(&outline).filter(|_| outline.len() >= 3);
        BoardArea { outline, bounds }
    }

    /// The box around the outline; `None` when the board has no outline.
    pub fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    /// Whether any part of `r` lies on the board or its edge. Without an outline nothing can be
    /// said to be off the board, so everything touches it.
    pub fn touches(&self, r: &Rect) -> bool {
        let Some(bounds) = &self.bounds else {
            return true;
        };
        let apart = r.min.x > bounds.max.x
            || r.max.x < bounds.min.x
            || r.min.y > bounds.max.y
            || r.max.y < bounds.min.y;
        if apart {
            return false;
        }
        let corners = [
            r.min,
            Point::new(r.max.x, r.min.y),
            r.max,
            Point::new(r.min.x, r.max.y),
        ];
        if corners.iter().any(|c| point_in_polygon(*c, &self.outline)) {
            return true;
        }
        let n = self.outline.len();
        (0..n).any(|i| {
            let (a, b) = (self.outline[i], self.outline[(i + 1) % n]);
            r.contains(a)
                || (0..4).any(|k| segments_intersect(a, b, corners[k], corners[(k + 1) % 4]))
        })
    }
}

/// Area of a footprint's courtyard (mm²); `None` for a part without a footprint to speak of (no
/// courtyard and no pad), whose area is unknown, not zero.
/// A hole in a real courtyard (the inside of a shield can) is room for other parts.
pub fn courtyard_area_mm2(f: &FootprintDef) -> Option<f64> {
    if !f.courtyard.is_empty() {
        let mm2 = |l: &CourtyardLoop| polygon_area2(&l.flat()).unsigned_abs() as f64 / 2e12;
        let one = |r: &CourtyardRegion| mm2(&r.outline) - r.holes.iter().map(mm2).sum::<f64>();
        let area: f64 = f.courtyard.iter().map(one).sum();
        return (area > 0.0).then_some(area);
    }
    let r = local_box(f)?;
    let (w, h) = match (f.courtyard_half_w > 0, f.courtyard_half_h > 0) {
        (true, true) => (f.courtyard_half_w * 2, f.courtyard_half_h * 2),
        _ => (r.width(), r.height()),
    };
    let area = w as f64 / 1e6 * (h as f64 / 1e6);
    (area > 0.0).then_some(area)
}

/// Courtyard and pads of `f` in its own axes.
fn local_box(f: &FootprintDef) -> Option<Rect> {
    let pads = f
        .pads
        .iter()
        .map(|d| Rect::centered(d.position, d.size_x, d.size_y));
    let yard = (f.courtyard_half_w > 0 && f.courtyard_half_h > 0).then(|| {
        Rect::centered(
            Point::new(0, 0),
            f.courtyard_half_w * 2,
            f.courtyard_half_h * 2,
        )
    });
    pads.chain(yard).reduce(|a, b| a.union(&b))
}

impl Project {
    /// The box around the courtyard and the pads of `fp` as it stands; its origin alone when its
    /// part is not in the library or has neither.
    pub fn footprint_box(&self, fp: &FootprintInstance) -> Rect {
        let own = self
            .library
            .get(&fp.component_id)
            .and_then(|d| local_box(&d.footprint));
        let own = own.unwrap_or(Rect::centered(Point::new(0, 0), 0, 0));
        let corner = |mut q: Point| {
            if fp.side == crate::ir::Side::Bottom {
                q.x = -q.x;
            }
            fp.position.plus(fp.rotation.apply(q))
        };
        let ends = [corner(own.min), corner(own.max)];
        Rect::from_points(&ends).expect("two points")
    }

    /// The footprints that have no place on the board yet (see the module text).
    pub fn unplaced(&self) -> BTreeSet<Id> {
        let area = BoardArea::new(self);
        let all = self.pcb.footprints.values();
        all.filter(|fp| !area.touches(&self.footprint_box(fp)))
            .map(|fp| fp.id.clone())
            .collect()
    }

    /// [`Project::unplaced`] by sheet, in sheet order: the sheet's name and the designators.
    pub fn unplaced_by_sheet(&self) -> Vec<(String, Vec<String>)> {
        let mut groups: BTreeMap<(usize, String), Vec<String>> = BTreeMap::new();
        for id in self.unplaced() {
            let fp = &self.pcb.footprints[&id];
            let sheet = self.sheet_of(fp);
            let number = sheet.and_then(|s| self.sheet_number(&s.id));
            let name = sheet.map_or("no sheet", |s| s.name.as_str());
            groups
                .entry((number.unwrap_or(usize::MAX), name.into()))
                .or_default()
                .push(fp.refdes.clone());
        }
        let named = groups.into_iter().map(|((_, name), mut parts)| {
            let prefix = |r: &str| r.trim_end_matches(char::is_numeric).to_string();
            parts.sort_by_key(|r| (prefix(r), r.len(), r.clone()));
            (name, parts)
        });
        named.collect()
    }

    /// The floorplan zone `at` lies in (the smallest one where zones overlap).
    pub fn floor_zone_at(&self, at: Point) -> Option<&crate::pcb_objects::FloorZone> {
        let zones = self.pcb.floor_zones.values();
        zones
            .filter(|z| point_in_polygon(at, &z.outline))
            .min_by_key(|z| polygon_area2(&z.outline).unsigned_abs())
    }

    /// Board area inside the outline less its cut-outs (mm²); `None` without an outline.
    pub fn board_area_mm2(&self) -> Option<f64> {
        let area = |o: &[Point]| polygon_area2(o).unsigned_abs() as f64 / 2e12;
        let outline = self.pcb.board.outline_path();
        let holes: f64 = self.pcb.cutouts.values().map(|c| area(&c.outline)).sum();
        (outline.len() >= 3).then(|| (area(&outline) - holes).max(0.0))
    }

    /// The sheet a footprint's symbol is drawn on.
    pub fn sheet_of(&self, fp: &FootprintInstance) -> Option<&Sheet> {
        let symbol = self.schematic.symbols.get(&fp.symbol_id)?;
        self.schematic.sheets.get(&symbol.sheet_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Rotation;
    use crate::ir::Side;

    /// An L-shaped board, 40 x 40 mm with its upper right quarter missing.
    fn board() -> Project {
        let mut p = Project::new("placed");
        let part = crate::builtin::get("CONN_1x02_P2.54").unwrap();
        p.library.insert(part.id.clone(), part);
        p.pcb.board.outline = [(0, 0), (40, 0), (40, 20), (20, 20), (20, 40), (0, 40)]
            .map(|(x, y)| Point::mm(f64::from(x), f64::from(y)))
            .to_vec();
        p
    }

    fn put(p: &mut Project, id: &str, x: f64, y: f64) {
        let fp = FootprintInstance {
            id: id.into(),
            symbol_id: format!("sym_{id}"),
            component_id: "CONN_1x02_P2.54".into(),
            refdes: id.into(),
            position: Point::mm(x, y),
            rotation: Rotation::R90,
            side: Side::Top,
            pad_nets: Default::default(),
            locked: false,
        };
        p.pcb.footprints.insert(id.into(), fp);
    }

    #[test]
    fn a_part_that_touches_the_board_is_placed_and_one_wholly_beside_it_is_not() {
        let mut p = board();
        put(&mut p, "on", 10.0, 10.0);
        put(&mut p, "over_the_edge", 40.5, 10.0);
        put(&mut p, "beside", 60.0, 10.0);
        // Inside the box around the outline, but in the missing quarter.
        put(&mut p, "in_the_notch", 32.0, 32.0);
        let off: Vec<String> = p.unplaced().into_iter().collect();
        assert_eq!(off, ["beside", "in_the_notch"]);
        assert_eq!(p.board_area_mm2(), Some(1200.0));
    }

    #[test]
    fn a_part_larger_than_the_board_touches_it_and_without_an_outline_nothing_is_off() {
        let area = BoardArea::of(board().pcb.board.outline);
        assert!(area.touches(&Rect::centered(
            Point::mm(20.0, 20.0),
            90_000_000,
            90_000_000
        )));
        // A bar across the board with every corner outside it.
        assert!(area.touches(&Rect::centered(
            Point::mm(10.0, 10.0),
            90_000_000,
            1_000_000
        )));
        let mut p = board();
        put(&mut p, "far", 900.0, 0.0);
        assert_eq!(p.unplaced().len(), 1);
        p.pcb.board.outline.clear();
        assert!(p.unplaced().is_empty());
        assert_eq!(p.board_area_mm2(), None);
    }

    #[test]
    fn a_part_without_a_footprint_has_an_unknown_area() {
        let mut f = crate::builtin::get("R_0603").unwrap().footprint;
        assert!(courtyard_area_mm2(&f).is_some_and(|a| a > 1.0));
        f.courtyard_half_w = 0;
        assert!(
            courtyard_area_mm2(&f).is_some(),
            "its pads still say something"
        );
        f.pads.clear();
        assert_eq!(courtyard_area_mm2(&f), None);

        // The real shape counts, less the room inside it.
        let square = |side: i64| CourtyardLoop::rect(Rect::centered(Point::new(0, 0), side, side));
        f.courtyard = vec![CourtyardRegion {
            outline: square(10_000_000),
            holes: vec![square(8_000_000)],
        }];
        assert_eq!(courtyard_area_mm2(&f), Some(36.0));
    }
}
