//! The pours of the measured board as polygons (ADR-0136): every clearance is kept, the copper is
//! that of the cells sampled from it, and working them out takes a bounded time.

use eak_bench::big_board::build;
use eak_core::Project;
use eak_engineering::copper::{self, item_clearance, object_class, Shape};
use eak_engineering::fill::{Edges, Piece};
use eak_engineering::isolation;
use std::io::Write;
use std::time::Instant;

/// A figure for the log of the run, which shows no print of a test that passes.
fn note(what: &str) {
    writeln!(std::io::stderr(), "pours: {what}").ok();
}

fn perimeter_mm(pieces: &[Piece]) -> f64 {
    let ring = |r: &Vec<eak_core::Point>| -> f64 {
        (0..r.len()).map(|i| r[i].dist(r[(i + 1) % r.len()])).sum()
    };
    pieces.iter().flat_map(Piece::rings).map(ring).sum::<f64>() / 1e6
}

fn zones_of(p: &Project) -> usize {
    p.pcb.zones.len()
}

#[test]
fn pours_of_a_large_board_keep_every_clearance() {
    let p = build(0);
    let items = copper::items(&p);
    let start = Instant::now();
    let fills = copper::fill_zones(&p, &items);
    let spent = start.elapsed();
    let count = |f: fn(&Piece) -> usize| -> usize {
        fills.iter().flat_map(|x| x.pieces.iter()).map(f).sum()
    };
    let corners = count(|x| x.rings().map(Vec::len).sum());
    note(&format!(
        "{} zones in {spent:?}: {} pieces, {} holes, {corners} corners, {} rectangles",
        zones_of(&p),
        count(|_| 1),
        count(|x| x.holes.len()),
        fills
            .iter()
            .map(|f| eak_engineering::fill_view::rects_of(f).len())
            .sum::<usize>(),
    ));
    let start = Instant::now();
    copper::fill_zones(&p, &items);
    note(&format!("again, from memory: {:?}", start.elapsed()));
    assert!(spent.as_secs() < 120, "{spent:?}");

    let rules = isolation::effective(&p);
    let (mut smooth, mut sampled, mut missed, mut cells) = (0.0, 0.0, 0usize, 0usize);
    let mut band = 0.0;
    for f in &fills {
        let z = &p.pcb.zones[&f.zone_id];
        let edges = Edges::new(&f.pieces);
        let bb = f.bbox();
        for it in items
            .iter()
            .filter(|i| i.layer == z.layer && i.net != z.net)
        {
            let need = item_clearance(&rules, z, &it.net, object_class(&p, it));
            let grown = Shape {
                core: it.shape.core.clone(),
                radius: it.shape.radius + need - 1.0,
            };
            if grown.bbox().touches(&bb) {
                let met = edges.touching(&grown);
                assert!(met.is_empty(), "{} is too near {}", it.label(), z.id);
            }
        }
        smooth += f.pieces.iter().map(Piece::area_mm2).sum::<f64>();
        let cell = (f.pitch as f64 / 1e6).powi(2);
        sampled += f.cells.iter().filter(|k| **k != 0).count() as f64 * cell;
        band += perimeter_mm(&f.pieces) * f.pitch as f64 / 1e6;
        // One filled cell in seven stands for all.
        for i in (0..f.cells.len()).step_by(7).filter(|i| f.cells[*i] != 0) {
            cells += 1;
            let at = f.cell_center(i % f.cols, i / f.cols);
            missed += usize::from(edges.piece_at(at).is_none());
        }
    }
    note(&format!(
        "area {smooth:.1} mm2, sampled {sampled:.1} mm2, {missed} of {cells} cells outside, edge band {band:.1} mm2"
    ));
    // The cells sample the polygons: they may differ by a part of a cell along every edge.
    assert!(smooth >= sampled * 0.99, "{smooth} {sampled}");
    assert!(smooth <= sampled + band, "{smooth} {sampled} {band}");
    assert!(missed * 100 <= cells, "{missed} of {cells}");
}
