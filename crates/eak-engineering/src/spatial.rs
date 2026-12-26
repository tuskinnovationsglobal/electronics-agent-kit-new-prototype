//! Which boxes lie near a place, without looking at all of them: a uniform grid over the boxes it
//! holds. The rules that compare pairs of copper, holes and parts ask it instead of looping over
//! every pair (ADR-0123).
//!
//! The grid only narrows the choice. It returns every box that touches the window, in the order the
//! boxes were given, so a rule that applies its own test to them finds exactly what it found with a
//! full loop. The cells are kept in a map, so far-away objects cost nothing.

use crate::copper::CopperItem;
use eak_core::{CopperLayer, Nm, Rect};
use std::collections::{BTreeMap, HashMap};

/// Side of a grid cell: about a pad and its clearance.
const CELL: Nm = 1_000_000;
/// A box over more cells than this is kept aside and looked at every time.
const MANY: i64 = 2_048;

#[derive(Debug, Default)]
pub struct Grid {
    boxes: Vec<Rect>,
    cells: HashMap<(i64, i64), Vec<u32>>,
    wide: Vec<u32>,
}

/// First and last column and row of the cells under `r`.
fn span(r: &Rect) -> [i64; 4] {
    [r.min.x, r.min.y, r.max.x, r.max.y].map(|v| v.div_euclid(CELL))
}

fn count([c0, r0, c1, r1]: [i64; 4]) -> i64 {
    (c1 - c0 + 1).max(0).saturating_mul((r1 - r0 + 1).max(0))
}

impl Grid {
    pub fn new(boxes: Vec<Rect>) -> Grid {
        let mut g = Grid::default();
        for (i, b) in boxes.iter().enumerate() {
            let s = span(b);
            if count(s) > MANY {
                g.wide.push(i as u32);
                continue;
            }
            for r in s[1]..=s[3] {
                for c in s[0]..=s[2] {
                    g.cells.entry((c, r)).or_default().push(i as u32);
                }
            }
        }
        g.boxes = boxes;
        g
    }

    pub fn bbox(&self, i: usize) -> &Rect {
        &self.boxes[i]
    }

    /// Every box that touches `window`, ascending.
    pub fn near(&self, window: &Rect) -> Vec<usize> {
        let s = span(window);
        let all = count(s) > MANY.max(self.cells.len() as i64);
        let mut out: Vec<usize> = if all {
            (0..self.boxes.len()).collect()
        } else {
            let mut found: Vec<usize> = self.wide.iter().map(|i| *i as usize).collect();
            for r in s[1]..=s[3] {
                for c in s[0]..=s[2] {
                    let here = self.cells.get(&(c, r));
                    found.extend(here.into_iter().flatten().map(|i| *i as usize));
                }
            }
            found.sort_unstable();
            found.dedup();
            found
        };
        out.retain(|i| self.boxes[*i].touches(window));
        out
    }
}

/// Copper items by layer.
#[derive(Debug, Default)]
pub struct CopperIndex {
    layers: BTreeMap<CopperLayer, (Vec<usize>, Grid)>,
}

impl CopperIndex {
    pub fn new(items: &[CopperItem]) -> CopperIndex {
        let mut by_layer: BTreeMap<CopperLayer, (Vec<usize>, Vec<Rect>)> = BTreeMap::new();
        for (i, it) in items.iter().enumerate() {
            let e = by_layer.entry(it.layer).or_default();
            e.0.push(i);
            e.1.push(it.shape.bbox());
        }
        let grid = |(ids, boxes)| (ids, Grid::new(boxes));
        CopperIndex {
            layers: by_layer.into_iter().map(|(l, x)| (l, grid(x))).collect(),
        }
    }

    /// The layers with copper.
    pub fn layers(&self) -> impl Iterator<Item = CopperLayer> + '_ {
        self.layers.keys().copied()
    }

    /// Indices of the items on `layer` whose box touches `window`, ascending.
    pub fn near(&self, layer: CopperLayer, window: &Rect) -> Vec<usize> {
        let Some((ids, grid)) = self.layers.get(&layer) else {
            return vec![];
        };
        grid.near(window).into_iter().map(|k| ids[k]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::Point;

    /// The grid finds what a loop over all boxes finds, with boxes across cell borders, far away,
    /// negative, and too wide for the cells.
    #[test]
    fn the_grid_finds_what_a_full_loop_finds() {
        let mut seed = 7u64;
        let mut next = |n: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ((seed >> 33) as i64) % n
        };
        let mut boxes: Vec<Rect> = (0..600)
            .map(|_| {
                let at = Point::new(next(40_000_000) - 20_000_000, next(30_000_000));
                Rect::centered(at, next(3_000_000), next(900_000))
            })
            .collect();
        let huge = Rect::centered(Point::default(), 90_000_000, 90_000_000);
        let far = Rect::centered(Point::mm(-60.0, 2_080.0), 1_000_000, 1_000_000);
        boxes.extend([huge, far]);
        let g = Grid::new(boxes.clone());
        let mut windows: Vec<Rect> = boxes.iter().map(|b| b.inflate(200_000)).collect();
        windows.push(Rect::centered(
            Point::default(),
            5_000_000_000,
            5_000_000_000,
        ));
        for w in windows {
            let all: Vec<usize> = (0..boxes.len()).filter(|i| boxes[*i].touches(&w)).collect();
            assert_eq!(g.near(&w), all);
        }
        assert!(Grid::default().near(&huge).is_empty());
    }
}
