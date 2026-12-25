//! Deterministic helpers for the generated boards.

use crate::parts::ball_name;
use crate::script::{rect, Script};
use eak_core::Rotation;
use serde_json::{json, Value};

/// SplitMix64: a small fixed generator, so a seed gives the same board everywhere and forever.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Shuffle `v` locally: each element may trade places with one at most `window` further on.
    pub fn shuffle_near<T>(&mut self, v: &mut [T], window: usize) {
        for i in 0..v.len() {
            let span = window.min(v.len() - 1 - i) as u64 + 1;
            let j = i + (self.next() % span) as usize;
            v.swap(i, j);
        }
    }
}

/// Side of a BGA.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    West,
    East,
    North,
    South,
}

/// The balls of an `n` x `n` grid nearest to `edge`, `depth` rings deep, ordered along the edge
/// (top to bottom or left to right), outer ring first.
pub fn edge_balls(n: usize, depth: usize, edge: Edge) -> Vec<String> {
    let mut found: Vec<(usize, usize, String)> = vec![];
    for r in 0..n {
        for c in 0..n {
            let reach = [
                (Edge::West, c),
                (Edge::East, n - 1 - c),
                (Edge::North, r),
                (Edge::South, n - 1 - r),
            ];
            let ring = reach.iter().map(|x| x.1).min().unwrap_or(0);
            let owner = reach.iter().find(|x| x.1 == ring).map(|x| x.0);
            if ring < depth && owner == Some(edge) {
                let along = match edge {
                    Edge::West | Edge::East => r,
                    Edge::North | Edge::South => c,
                };
                found.push((along, ring, ball_name(r, c)));
            }
        }
    }
    found.sort();
    found.into_iter().map(|f| f.2).collect()
}

/// The central `k` x `k` balls of an `n` x `n` grid with their (row, column).
fn core_balls(n: usize, k: usize) -> Vec<(usize, usize, String)> {
    let first = (n - k) / 2;
    let cells = (0..k * k).map(|i| (first + i / k, first + i % k));
    cells.map(|(r, c)| (r, c, ball_name(r, c))).collect()
}

/// `n` items of `v`, evenly spread, in order.
pub fn pick(v: &[String], n: usize) -> Vec<String> {
    assert!(n <= v.len(), "asked for {n} of {} balls", v.len());
    (0..n).map(|i| v[i * v.len() / n].clone()).collect()
}

/// Signal pins of a two-row connector whose rows in `ground` are ground, in row order.
pub fn connector_signals(rows: usize, ground: &[usize]) -> Vec<String> {
    (0..rows)
        .filter(|r| !ground.contains(r))
        .flat_map(|r| [2 * r + 1, 2 * r + 2])
        .map(|p| p.to_string())
        .collect()
}

/// One net `<prefix><i>` from pin `a[i]` of `from` to pin `b[i]` of `to`.
pub fn bus(s: &mut Script, prefix: &str, from: (&str, &[String]), to: (&str, &[String])) {
    assert!(to.1.len() >= from.1.len(), "{prefix}: not enough pins");
    for (i, (a, b)) in from.1.iter().zip(to.1).enumerate() {
        let net = format!("{prefix}{i}");
        s.pin(&net, from.0, a);
        s.pin(&net, to.0, b);
    }
}

/// Ground the connector rows in `rows` (both pins).
pub fn ground_rows(s: &mut Script, refdes: &str, rows: &[usize]) {
    for r in rows {
        s.pin("GND", refdes, &(2 * r + 1).to_string());
        s.pin("GND", refdes, &(2 * r + 2).to_string());
    }
}

/// Spread GND and two supplies over the central balls of a BGA.
pub fn core_power(s: &mut Script, refdes: &str, n: usize, k: usize, rails: [&str; 2]) {
    for (r, c, ball) in core_balls(n, k) {
        let net = match ((r + c) % 2, c < n / 2) {
            (0, _) => "GND",
            (_, true) => rails[0],
            (_, false) => rails[1],
        };
        s.pin(net, refdes, &ball);
    }
}

/// Corner mounting holes `inset` mm in from the corners of a `w` x `h` board.
pub fn corner_holes(s: &mut Script, w: f64, h: f64, inset: f64) {
    let corners = [
        (inset, inset),
        (w - inset, inset),
        (inset, h - inset),
        (w - inset, h - inset),
    ];
    for (i, at) in corners.into_iter().enumerate() {
        s.part(&format!("H{}", i + 1), "BENCH_HOLE_M3", at, Rotation::R0);
    }
}

/// A named region forbidding `forbid` on `layers` (empty = every layer), in mm.
pub fn region(name: &str, forbid: &[&str], layers: &[&str], b: (f64, f64, f64, f64)) -> Value {
    json!({
        "type": "AddRegion",
        "name": name,
        "forbid": forbid,
        "layers": layers,
        "outline": rect(b.0, b.1, b.2, b.3)
    })
}
