//! Drawing positions of a block: upright parts first, then each two-terminal chain as a vertical
//! column, left to right and wrapped into rows, in the first free area of the sheet. Every
//! origin is on the 2.54 mm schematic grid.

use super::{unsupported, BlockError, BlockRequest, Link, PlanPart};
use crate::schematic_draw::{title_block, title_rows};
use eak_core::geom::{mm, to_mm};
use eak_core::{ComponentDef, Id, Nm, Point, Project, Rotation, SymbolPin};

/// Schematic grid.
const GRID: Nm = 2_540_000;
/// Free room left and right of a part's pins, for net names.
const SIDE: Nm = 7 * GRID;
/// Free room above and below a part's pins, for power ports and text.
const ENDS: Nm = 3 * GRID;
/// Length of the wire between two parts of a chain.
const WIRE: Nm = 2 * GRID;
/// Width of a chain column; the part stands a third of the way in, its value text to the right.
const COLUMN: Nm = 7 * GRID;
/// Distance kept from the sheet edge.
const MARGIN: Nm = 5 * GRID;

pub(super) enum Item {
    /// A multi-pin part, unrotated.
    Upright(usize),
    /// Two-terminal parts wired in series, top to bottom.
    Chain(Vec<Link>),
}

/// An axis-aligned box: left, bottom, right, top.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    x0: Nm,
    y0: Nm,
    x1: Nm,
    y1: Nm,
}

impl Area {
    fn overlaps(&self, o: &Area) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }

    fn around(points: impl Iterator<Item = Point>, pad_x: Nm, pad_y: Nm) -> Option<Area> {
        points
            .map(|p| Area {
                x0: p.x - pad_x,
                y0: p.y - pad_y,
                x1: p.x + pad_x,
                y1: p.y + pad_y,
            })
            .reduce(|a, b| Area {
                x0: a.x0.min(b.x0),
                y0: a.y0.min(b.y0),
                x1: a.x1.max(b.x1),
                y1: a.y1.max(b.y1),
            })
    }
}

/// `v` rounded up to the grid.
fn up(v: Nm) -> Nm {
    v.div_euclid(GRID) * GRID + if v.rem_euclid(GRID) == 0 { 0 } else { GRID }
}

fn snap(v: Nm) -> Nm {
    (v + GRID / 2).div_euclid(GRID) * GRID
}

/// A part of an item: index, origin relative to the item's top-left corner, rotation.
type Placed = (usize, Point, Rotation);

/// Size of an item and where its parts go.
fn arrange(item: &Item, defs: &[ComponentDef]) -> Result<(Nm, Nm, Vec<Placed>), BlockError> {
    match item {
        Item::Upright(i) => {
            let s = &defs[*i].symbol;
            let reach = |f: &dyn Fn(&SymbolPin) -> Nm, body: Nm| {
                up(s.pins.iter().map(f).max().unwrap_or(0).max(body))
            };
            let left = reach(&|p| -p.position.x, s.body_half_w) + SIDE;
            let right = reach(&|p| p.position.x, s.body_half_w) + SIDE;
            let top = reach(&|p| p.position.y, s.body_half_h) + ENDS;
            let bottom = reach(&|p| -p.position.y, s.body_half_h) + ENDS;
            let at = Point::new(left, -top);
            Ok((left + right, top + bottom, vec![(*i, at, Rotation::R0)]))
        }
        Item::Chain(links) => {
            let mut y = -ENDS;
            let mut placed = vec![];
            for link in links {
                let def = &defs[link.part];
                let pin = |n: &str| def.pin(n).map(|p| p.position).unwrap_or_default();
                let (a, b) = (pin(&link.top), pin(&link.bottom));
                let upright = |r: &Rotation| {
                    let (a, b) = (r.apply(a), r.apply(b));
                    a.x == b.x && a.y > b.y
                };
                let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
                let r = turns.into_iter().find(upright).ok_or_else(|| {
                    unsupported(&def.id, "its two pins are not on one axis of the symbol")
                })?;
                let (a, b) = (r.apply(a), r.apply(b));
                placed.push((link.part, Point::new(snap(COLUMN / 3) - a.x, y - a.y), r));
                y -= a.y - b.y + WIRE;
            }
            Ok((COLUMN, ENDS - WIRE - y, placed))
        }
    }
}

/// Lay the items out in rows no wider than `width`: total size and every part's place.
fn flow(items: &[(Nm, Nm, Vec<Placed>)], width: Nm) -> (Nm, Nm, Vec<Placed>) {
    let (mut x, mut y, mut row, mut widest) = (0, 0, 0, 0);
    let mut out = vec![];
    for (w, h, placed) in items {
        if x > 0 && x + w > width {
            y -= row;
            (x, row) = (0, 0);
        }
        let corner = Point::new(x, y);
        out.extend(placed.iter().map(|(i, at, r)| (*i, at.plus(corner), *r)));
        x += w;
        row = row.max(*h);
        widest = widest.max(x);
    }
    (widest, row - y, out)
}

/// What is already drawn on `sheet`, title block included.
fn occupied(p: &Project, sheet_id: &Id) -> Vec<Area> {
    let sch = &p.schematic;
    let mut out = vec![];
    for s in sch.symbols.values().filter(|s| &s.sheet_id == sheet_id) {
        let pins = p.library.get(&s.component_id).into_iter().flat_map(|d| {
            let pins = d.symbol.pins.iter();
            pins.map(move |pin| s.place(pin.position))
        });
        let points = pins.chain([s.position]);
        out.extend(Area::around(points, 2 * GRID, 2 * GRID));
    }
    for l in sch.labels.values().filter(|l| &l.sheet_id == sheet_id) {
        out.extend(Area::around([l.position].into_iter(), 3 * GRID, GRID));
    }
    for w in sch.wires.values().filter(|w| &w.sheet_id == sheet_id) {
        out.extend(Area::around([w.a, w.b].into_iter(), GRID, GRID));
    }
    for b in sch.buses.values().filter(|b| &b.sheet_id == sheet_id) {
        out.extend(Area::around(b.points.iter().copied(), GRID, GRID));
    }
    if let Some(s) = sch.sheets.get(sheet_id) {
        let size = (to_mm(s.width), to_mm(s.height));
        let (t, _) = title_block(size, title_rows(s.format.as_ref()).len());
        out.push(Area {
            x0: mm(t.x0),
            y0: mm(t.y0),
            x1: mm(t.x1),
            y1: mm(t.y1),
        });
    }
    out
}

/// Give every part of the block its position and rotation.
pub(super) fn place(
    p: &Project,
    req: &BlockRequest,
    items: &[Item],
    defs: &[ComponentDef],
    parts: &mut [PlanPart],
) -> Result<(), BlockError> {
    let sheet = p.schematic.sheets.get(req.sheet_id).ok_or_else(|| {
        BlockError::Invalid(format!("sheet {} is not in the project", req.sheet_id))
    })?;
    let items = items
        .iter()
        .map(|i| arrange(i, defs))
        .collect::<Result<Vec<_>, _>>()?;
    let (right, top) = (sheet.width - MARGIN, sheet.height - MARGIN);
    let taken = occupied(p, req.sheet_id);
    let fits = |at: Point, w: Nm, h: Nm| {
        let a = Area {
            x0: at.x,
            y0: at.y - h,
            x1: at.x + w,
            y1: at.y,
        };
        let inside = a.x0 >= 0 && a.y0 >= MARGIN && a.x1 <= right && a.y1 <= sheet.height;
        inside && !taken.iter().any(|o| o.overlaps(&a))
    };
    let mut found = None;
    if let Some(at) = req.position {
        let at = Point::new(snap(at.x), snap(at.y));
        let (w, h, placed) = flow(&items, right - at.x);
        if !fits(at, w, h) {
            return Err(BlockError::Conflict(format!(
                "the block needs {:.0} x {:.0} mm of free sheet below and right of its position; omit position to let EAK find room",
                to_mm(w),
                to_mm(h)
            )));
        }
        found = Some((at, placed));
    }
    let full = right - MARGIN;
    let mut need = (0, 0);
    for width in [full, full * 2 / 3, full / 2, full / 3] {
        if found.is_some() {
            break;
        }
        let (w, h, placed) = flow(&items, width);
        if need == (0, 0) {
            need = (w, h);
        }
        let rows = (0..).map(|i| snap(top) - i * 2 * GRID);
        let corner = rows
            .take_while(|y| y - h >= MARGIN)
            .flat_map(|y| {
                let columns = (0..).map(|i| snap(MARGIN) + i * 2 * GRID);
                columns
                    .take_while(move |x| x + w <= right)
                    .map(move |x| Point::new(x, y))
            })
            .find(|at| fits(*at, w, h));
        found = corner.map(|at| (at, placed));
    }
    let Some((at, placed)) = found else {
        return Err(BlockError::Conflict(format!(
            "sheet {} has no free area of {:.0} x {:.0} mm for the block; add a sheet (AddSheet) and put the block there",
            sheet.name,
            to_mm(need.0),
            to_mm(need.1)
        )));
    };
    for (i, offset, rotation) in placed {
        parts[i].position = at.plus(offset);
        parts[i].rotation = rotation;
    }
    Ok(())
}
