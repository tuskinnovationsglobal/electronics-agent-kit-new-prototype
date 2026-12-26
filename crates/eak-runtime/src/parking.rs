//! Where `SyncSchematicToPcb` leaves parts that have no place on the board yet (ADR-0132): in one
//! compact block beside the board, sheet by sheet and function by function, in rows. A part there
//! is unplaced (`eak_core::placed`); the block never touches the board or another part.

use eak_core::{Graphic, Id, Nm, Point, Project, Rect};
use std::collections::BTreeMap;

/// Free space between the board and the block, between the sheets, and between parts.
const BESIDE: Nm = 5_000_000;
const SHEET_GAP: Nm = 3_000_000;
const PART_GAP: Nm = 500_000;
/// Width of the block for its area: the rows are not full, so the block comes out about square.
const ROOM: f64 = 1.3;

/// The frame a layout drew around the function each symbol belongs to, by the frame's id. A symbol
/// outside every frame has none.
fn functions(p: &Project) -> BTreeMap<&Id, &Id> {
    let frames: Vec<(&Id, &Id, Rect)> = p
        .schematic
        .graphics
        .values()
        .filter(|g| crate::schematic_layout::is_frame(&g.id))
        .filter_map(|g| match &g.graphic {
            Graphic::Rectangle { min, max, .. } => {
                Some((&g.sheet_id, &g.id, Rect::from_points(&[*min, *max])?))
            }
            _ => None,
        })
        .collect();
    let symbols = p.schematic.symbols.values();
    symbols
        .filter_map(|s| {
            let mut own = frames.iter().filter(|(sheet, _, _)| **sheet == s.sheet_id);
            let (_, id, _) = own.find(|(_, _, r)| r.contains(s.position))?;
            Some((&s.id, *id))
        })
        .collect()
}

/// Park the footprints `ids`. Every other part stays where it is.
pub(crate) fn park(p: &mut Project, ids: &[Id]) {
    struct Item {
        id: Id,
        /// Sheet number and function: what stands together.
        group: (usize, Option<Id>),
        refdes: String,
        /// The part's box, seen from its origin.
        own: Rect,
    }
    let function = functions(p);
    let order: BTreeMap<&Id, usize> = p
        .sheets_in_order()
        .into_iter()
        .enumerate()
        .map(|(n, s)| (&s.id, n))
        .collect();
    let mut items: Vec<Item> = ids
        .iter()
        .filter_map(|id| p.pcb.footprints.get(id))
        .map(|fp| {
            let sheet = p.sheet_of(fp).and_then(|s| order.get(&s.id));
            let r = p.footprint_box(fp);
            Item {
                id: fp.id.clone(),
                group: (
                    sheet.copied().unwrap_or(usize::MAX),
                    function.get(&fp.symbol_id).map(|f| (*f).clone()),
                ),
                refdes: fp.refdes.clone(),
                own: Rect {
                    min: r.min.minus(fp.position),
                    max: r.max.minus(fp.position),
                },
            }
        })
        .collect();
    if items.is_empty() {
        return;
    }
    // Tall parts first within a function, so that a row holds parts of one height.
    items.sort_by(|a, b| {
        let key = |i: &Item| std::cmp::Reverse(i.own.height());
        (&a.group, key(a), &a.refdes, &a.id).cmp(&(&b.group, key(b), &b.refdes, &b.id))
    });
    let area: f64 = items
        .iter()
        .map(|i| (i.own.width() + PART_GAP) as f64 * (i.own.height() + PART_GAP) as f64)
        .sum();
    let widest = items.iter().map(|i| i.own.width()).max().unwrap_or(0);
    let width = ((area * ROOM).sqrt().ceil() as Nm).max(widest);

    // Lower left corner of each part's box, from the corner of the block.
    let mut at: Vec<Point> = vec![];
    let (mut x, mut y, mut row) = (0, 0, 0);
    let mut sheet = items[0].group.0;
    for i in &items {
        let new_sheet = i.group.0 != sheet;
        if new_sheet || x + i.own.width() > width {
            y += row + if new_sheet { SHEET_GAP } else { PART_GAP };
            (x, row) = (0, 0);
            sheet = i.group.0;
        }
        at.push(Point::new(x, y));
        x += i.own.width() + PART_GAP;
        row = row.max(i.own.height());
    }
    let size = Point::new(width, y + row);

    let board = eak_core::placed::BoardArea::new(p).bounds();
    let mut corner = board.map_or(Point::new(0, 0), |b| {
        Point::new(b.max.x + BESIDE, b.min.y)
    });
    let taken: Vec<Rect> = p
        .pcb
        .footprints
        .values()
        .filter(|fp| !ids.contains(&fp.id))
        .map(|fp| p.footprint_box(fp))
        .collect();
    // To the right of whatever already stands there: parts parked by an earlier synchronisation.
    loop {
        let block = Rect {
            min: corner,
            max: corner.plus(size),
        }
        .inflate(PART_GAP);
        let beyond = taken.iter().filter(|t| t.intersects(&block));
        let Some(x) = beyond.map(|t| t.max.x).max() else {
            break;
        };
        corner.x = x + SHEET_GAP;
    }
    for (i, at) in items.iter().zip(at) {
        if let Some(fp) = p.pcb.footprints.get_mut(&i.id) {
            fp.position = corner.plus(at).minus(i.own.min);
        }
    }
}

/// Parts that waited beside the board and that a larger outline now covers go back beside it:
/// nobody chose that place, and `AutoPlace` would take it for one. Returns how many moved.
pub(crate) fn step_aside(p: &mut Project, waiting: &std::collections::BTreeSet<Id>) -> usize {
    let still = p.unplaced();
    let covered: Vec<Id> = waiting
        .iter()
        .filter(|id| !still.contains(*id))
        .filter(|id| p.pcb.footprints.get(*id).is_some_and(|f| !f.locked))
        .cloned()
        .collect();
    park(p, &covered);
    covered.len()
}
