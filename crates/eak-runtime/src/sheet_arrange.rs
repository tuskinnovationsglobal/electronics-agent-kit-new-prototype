//! Where the framed functions of a laid-out sheet stand (ADR-0112): columns from left to right in
//! signal order, filled evenly, spread over the sheet and clear of the title block.

use eak_engineering::schematic_draw::Bounds;

/// Free space between a frame and what it holds, mm.
pub(crate) const PAD: f64 = 3.0;
/// Height of the title line inside the top of a frame, mm.
pub(crate) const HEAD: f64 = 5.0;
/// Least and most space between two frames, mm.
const GAP: f64 = 4.0;
/// Tried in turn until the drawing covers `COVERED` of the sheet.
const GAP_MAX: [f64; 2] = [14.0, 24.0];
/// Least share of the sheet a drawing should cover, and the most it may: SCH-017 asks for the
/// same. On the largest sheets there is nothing larger to go to.
const COVERED: (f64, f64) = (0.52, 0.84);
/// Below this share of its width or height a sheet has room to spare; above it, a step from one
/// kind of function to the next inside a column is worth this much of the sheet.
const ROOMY: f64 = 0.7;
const MIXED: f64 = 0.04;
const LARGE: f64 = 800.0;

/// A function with its frame.
#[derive(Clone, Copy)]
pub(crate) struct Cell {
    /// Lower ranks stand further left.
    pub rank: u8,
    pub w: f64,
    pub h: f64,
}

/// Cells side by side in a column, with the height of the tallest.
struct Row {
    cells: Vec<usize>,
    w: f64,
    h: f64,
}

struct Column {
    cells: Vec<usize>,
    rows: Vec<Row>,
    x: f64,
    w: f64,
    /// Height of the rows with the least gap between them.
    h: f64,
}

impl Column {
    /// The cells in order in a column at `x` as wide as the widest of them; narrow ones share a
    /// row.
    fn of(cells: &[Cell], ids: Vec<usize>, x: f64) -> Column {
        let w = ids.iter().map(|&i| cells[i].w).fold(0.0, f64::max);
        let mut rows: Vec<Row> = vec![];
        for &i in &ids {
            let c = cells[i];
            match rows.last_mut() {
                Some(r) if r.w + GAP + c.w <= w => {
                    r.w += GAP + c.w;
                    r.h = r.h.max(c.h);
                    r.cells.push(i);
                }
                _ => rows.push(Row {
                    cells: vec![i],
                    w: c.w,
                    h: c.h,
                }),
            }
        }
        let gaps = GAP * (rows.len() as f64 - 1.0);
        let h = rows.iter().map(|r| r.h).sum::<f64>() + gaps;
        Column {
            cells: ids,
            rows,
            x,
            w,
            h,
        }
    }
}

/// The frame of every cell, or `None` when they do not fit in `area` clear of the title `block`
/// and what is `fixed` on the sheet. The rows of a column have one width.
pub(crate) fn arrange(
    cells: &[Cell],
    area: Bounds,
    block: Bounds,
    fixed: &[Bounds],
) -> Option<Vec<Bounds>> {
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by_key(|&i| (cells[i].rank, i));
    let (width, height) = (area.x1 - area.x0, area.y1 - area.y0);
    let mut best: Option<(f64, Vec<Bounds>)> = None;
    let kind = |i: usize| cells[i].rank / 10;
    let ways = (4..=20).flat_map(|step| [false, true].map(|apart| (step, apart)));
    for (step, apart) in ways {
        let limit = height * f64::from(step) / 20.0;
        let Some(columns) = columns(cells, &order, area, block, limit, apart) else {
            continue;
        };
        let used = columns.last().map_or(0.0, |c| c.x + c.w - area.x0);
        if used > width {
            continue;
        }
        let tallest = columns.iter().map(|c| c.h).fold(0.0, f64::max);
        let mixed: usize = columns
            .iter()
            .map(|c| {
                c.cells
                    .windows(2)
                    .filter(|w| kind(w[0]) != kind(w[1]))
                    .count()
            })
            .sum();
        let share = (used / width).max(tallest / height).max(ROOMY) + MIXED * mixed as f64;
        if best.as_ref().is_some_and(|(s, _)| *s <= share) {
            continue;
        }
        let share_of = |frames: &[Bounds]| {
            let all = frames.iter().copied().reduce(Bounds::union);
            all.map_or(0.0, |b| b.area() / area.area())
        };
        let clear = |frames: &Vec<Bounds>| {
            let airy = width > LARGE || share_of(frames) <= COVERED.1;
            airy && frames.iter().all(|b| {
                let mut taken = fixed.iter().chain([&block]);
                b.inflate(-0.01).inside(&area) && !taken.any(|o| o.overlaps(&b.inflate(1.0)))
            })
        };
        let ways = GAP_MAX.map(|gap| spread(cells, &columns, area, block, gap));
        let mut ways: Vec<Vec<Bounds>> = ways.into_iter().filter(clear).collect();
        if ways.is_empty() {
            // A full sheet has narrow gaps, but stays centred while the title block allows it.
            let narrow = |gap| spread(cells, &columns, area, block, gap);
            let left = tight(cells, &columns, area);
            let mut last = [narrow(2.0 * GAP), narrow(GAP), left].into_iter();
            ways.extend(last.find(clear));
        }
        let wide = ways.iter().position(|f| share_of(f) >= COVERED.0);
        let pick = wide.unwrap_or(ways.len().saturating_sub(1));
        if let Some(frames) = ways.into_iter().nth(pick) {
            best = Some((share, frames));
        }
    }
    best.map(|(_, frames)| frames)
}

/// Height a column at `x` can use: less above the title block.
fn room(area: Bounds, block: Bounds, x: f64, w: f64) -> f64 {
    let over = x < block.x1 + GAP && x + w > block.x0 - GAP;
    let bottom = if over { block.y1 + GAP } else { area.y0 };
    area.y1 - bottom.max(area.y0)
}

/// Fill columns up to `limit` in the given order, the next one right of the last. `apart` gives
/// every kind of function a column of its own.
fn columns(
    cells: &[Cell],
    order: &[usize],
    area: Bounds,
    block: Bounds,
    limit: f64,
    apart: bool,
) -> Option<Vec<Column>> {
    let mut out: Vec<Column> = vec![];
    for &i in order {
        let follows = |c: &&mut Column| {
            let kind = |i: usize| cells[i].rank / 10;
            !apart || c.cells.last().is_some_and(|&j| kind(j) == kind(i))
        };
        if let Some(last) = out.last_mut().filter(follows) {
            let ids = last.cells.iter().copied().chain([i]).collect();
            let more = Column::of(cells, ids, last.x);
            if more.h <= limit.min(room(area, block, more.x, more.w)) {
                *last = more;
                continue;
            }
        }
        let x = out.last().map_or(area.x0, |l| l.x + l.w + GAP);
        let next = Column::of(cells, vec![i], x);
        if next.h > room(area, block, x, next.w) {
            return None;
        }
        out.push(next);
    }
    Some(out)
}

/// The frames with the least gaps, from the upper left corner.
fn tight(cells: &[Cell], columns: &[Column], area: Bounds) -> Vec<Bounds> {
    let at: Vec<(f64, f64)> = columns.iter().map(|c| (c.x, GAP)).collect();
    frames(cells, columns, &at, area.y1)
}

/// The frames with the free space shared out: the columns centred on the sheet, short columns
/// opened up towards the tallest one.
fn spread(
    cells: &[Cell],
    columns: &[Column],
    area: Bounds,
    block: Bounds,
    most: f64,
) -> Vec<Bounds> {
    let n = columns.len() as f64;
    let solid: f64 = columns.iter().map(|c| c.w).sum();
    let spare = (area.x1 - area.x0 - solid - GAP * (n - 1.0)).max(0.0);
    let gap = GAP + (spare / (n + 1.0)).min(most - GAP);
    let mut x = area.x0 + (area.x1 - area.x0 - solid - gap * (n - 1.0)) / 2.0;
    let tallest = columns.iter().map(|c| c.h).fold(0.0, f64::max);
    let mut down = (area.y1 - area.y0 - tallest) / 2.0;
    let mut at = vec![];
    for c in columns {
        let room = room(area, block, x, c.w);
        let gaps = c.rows.len() as f64 - 1.0;
        let free = (tallest.min(room) - c.h).max(0.0);
        let open = if gaps > 0.0 {
            (free / gaps).min(most - GAP)
        } else {
            0.0
        };
        down = down.min(room - c.h - open * gaps);
        at.push((x, GAP + open));
        x += c.w + gap;
    }
    frames(cells, columns, &at, area.y1 - down.max(0.0))
}

/// The frames of columns that start at `at` (left edge, gap between rows) and hang from `top`. The
/// cells of a row share its spare width and have one height.
fn frames(cells: &[Cell], columns: &[Column], at: &[(f64, f64)], top: f64) -> Vec<Bounds> {
    let mut out = vec![Bounds::new(0.0, 0.0, 0.0, 0.0); cells.len()];
    for (c, (x, gap)) in columns.iter().zip(at) {
        let mut y = top;
        for r in &c.rows {
            let more = (c.w - r.w) / r.cells.len() as f64;
            let mut left = *x;
            for &i in &r.cells {
                let right = left + cells[i].w + more;
                out[i] = Bounds::new(left, y - r.h, right, y);
                left = right + GAP;
            }
            y -= r.h + gap;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Bounds = Bounds::new(5.0, 5.0, 292.0, 205.0);
    const BLOCK: Bounds = Bounds::new(197.0, 4.0, 293.0, 45.0);

    fn cell(rank: u8, w: f64, h: f64) -> Cell {
        Cell { rank, w, h }
    }

    fn apart(frames: &[Bounds]) {
        for (i, a) in frames.iter().enumerate() {
            assert!(a.inflate(-0.01).inside(&AREA), "{a:?} is off the sheet");
            assert!(!a.overlaps(&BLOCK), "{a:?} is over the title block");
            for b in &frames[i + 1..] {
                assert!(!a.overlaps(b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn functions_use_the_whole_sheet_in_signal_order() {
        let cells = [
            cell(4, 50.0, 40.0),
            cell(0, 60.0, 50.0),
            cell(1, 50.0, 45.0),
            cell(3, 90.0, 110.0),
            cell(4, 50.0, 40.0),
            cell(5, 40.0, 30.0),
        ];
        let f = arrange(&cells, AREA, BLOCK, &[]).expect("they fit");
        apart(&f);
        assert!(f[1].x0 < f[3].x0 && f[3].x0 < f[5].x0);
        let all = f.iter().copied().reduce(Bounds::union).expect("frames");
        assert!(all.x1 - all.x0 > 0.6 * (AREA.x1 - AREA.x0), "{all:?}");
        let (left, right) = (all.x0 - AREA.x0, AREA.x1 - all.x1);
        assert!((left - right).abs() < 1.0, "not centred: {all:?}");
    }

    #[test]
    fn narrow_functions_share_a_row_under_a_wide_one() {
        let cells = [
            cell(21, 120.0, 100.0),
            cell(22, 50.0, 30.0),
            cell(22, 50.0, 60.0),
            cell(50, 120.0, 80.0),
        ];
        let f = arrange(&cells, AREA, BLOCK, &[]).expect("they fit");
        apart(&f);
        assert_eq!((f[1].y0, f[1].y1), (f[2].y0, f[2].y1));
        assert!((f[1].x0 - f[0].x0).abs() < 0.01 && (f[2].x1 - f[0].x1).abs() < 0.01);
    }

    #[test]
    fn a_full_sheet_is_centred() {
        let cells = [0, 10, 20].map(|rank| cell(rank, 84.0, 180.0));
        let block = Bounds::new(290.0, 4.0, 293.0, 5.0);
        let f = arrange(&cells, AREA, block, &[]).expect("they fit");
        let (left, right) = (f[0].x0 - AREA.x0, AREA.x1 - f[2].x1);
        assert!(left > 5.0 && (left - right).abs() < 0.1, "{left} {right}");
    }

    #[test]
    fn input_converter_and_output_stand_side_by_side() {
        let cells = [
            cell(0, 40.0, 50.0),
            cell(10, 90.0, 80.0),
            cell(50, 30.0, 30.0),
            cell(50, 30.0, 30.0),
        ];
        let f = arrange(&cells, AREA, BLOCK, &[]).expect("they fit");
        apart(&f);
        assert!(f[0].x1 < f[1].x0 && f[1].x1 < f[2].x0 && f[1].x1 < f[3].x0);
    }

    #[test]
    fn a_sheet_is_neither_stuffed_nor_left_empty() {
        let covers = |cells: &[Cell]| {
            let f = arrange(cells, AREA, BLOCK, &[])?;
            let all = f.into_iter().reduce(Bounds::union)?;
            Some(all.area() / AREA.area())
        };
        // Two columns that would fit only from edge to edge.
        assert_eq!(
            covers(&[cell(0, 170.0, 190.0), cell(1, 100.0, 150.0)]),
            None
        );
        let small = [
            cell(00, 70.0, 65.0),
            cell(10, 70.0, 65.0),
            cell(20, 70.0, 65.0),
        ];
        let six: Vec<Cell> = small.iter().chain(&small).copied().collect();
        assert!(covers(&six).is_some_and(|s| (0.5..=0.85).contains(&s)));
    }

    #[test]
    fn what_does_not_fit_or_is_blocked_has_no_place() {
        assert!(arrange(&[cell(0, 300.0, 20.0)], AREA, BLOCK, &[]).is_none());
        let many = [cell(0, 90.0, 90.0); 12];
        assert!(arrange(&many, AREA, BLOCK, &[]).is_none());
        assert!(arrange(&[cell(0, 50.0, 50.0)], AREA, BLOCK, &[AREA]).is_none());
    }
}
