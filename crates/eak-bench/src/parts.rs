//! Land patterns the benchmark boards need and the built-in library lacks (USB-C receptacle,
//! fine-pitch QFN/QFP, SOIC/TSOP/DIP, BGA, board-to-board connectors, mounting hole).
//!
//! Every part here is a generic, parametric land pattern written for the benchmark. None is
//! copied from a manufacturer or another library, and none is fit for a real product.

use eak_core::geom::mm;
use eak_core::{
    ComponentDef, FootprintDef, Model3d, PadDef, PadKind, PadShape, PinType, Point, SymbolDef,
    SymbolPin,
};

const PROVENANCE: &str = "EAK benchmark part: generic land pattern, not manufacturer data";
/// Courtyard margin around the outermost copper (mm).
const COURTYARD: f64 = 0.25;
/// JEDEC BGA row letters (I, O, Q, S, X and Z are not used).
const BGA_ROWS: [&str; 20] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "J", "K", "L", "M", "N", "P", "R", "T", "U", "V", "W",
    "Y",
];

fn pad(number: &str, shape: PadShape, at: (f64, f64), size: (f64, f64)) -> PadDef {
    PadDef {
        number: number.into(),
        kind: PadKind::Smd,
        shape,
        position: Point::mm(at.0, at.1),
        size_x: mm(size.0),
        size_y: mm(size.1),
        drill: None,
        slot: None,
        plated: true,
        side: Default::default(),
        mask_expansion: None,
        paste_expansion: None,
    }
}

fn smd(number: &str, x: f64, y: f64, w: f64, h: f64) -> PadDef {
    pad(number, PadShape::Rect, (x, y), (w, h))
}

fn tht(number: &str, x: f64, y: f64, size: (f64, f64), drill: f64) -> PadDef {
    PadDef {
        kind: PadKind::Tht,
        drill: Some(mm(drill)),
        ..pad(number, PadShape::Oval, (x, y), size)
    }
}

/// A component with one symbol pin per pad (two pin columns) and a courtyard fitted to the pads.
fn part(id: &str, prefix: &str, height: f64, pads: Vec<PadDef>) -> ComponentDef {
    let rows = pads.len().div_ceil(2);
    let top = 1.27 * (rows as f64 - 1.0);
    let pins: Vec<SymbolPin> = pads
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let x = if i < rows { -10.16 } else { 10.16 };
            let at = Point::mm(x, top - 2.54 * (i % rows) as f64);
            SymbolPin::new(&p.number, &p.number, PinType::Passive, at)
        })
        .collect();
    let reach = |f: fn(&PadDef) -> i64| pads.iter().map(f).max().unwrap_or(0) + mm(COURTYARD);
    let half_w = reach(|p| p.position.x.abs() + p.size_x / 2);
    let half_h = reach(|p| p.position.y.abs() + p.size_y / 2);
    ComponentDef {
        id: id.into(),
        name: format!("{id} (benchmark)"),
        category: "Benchmark".into(),
        refdes_prefix: prefix.into(),
        default_value: id.into(),
        manufacturer: None,
        mpn: None,
        distributor: None,
        supplier_offers: vec![],
        datasheet: None,
        pin_map: pads
            .iter()
            .map(|p| (p.number.clone(), vec![p.number.clone()]))
            .collect(),
        symbol: SymbolDef::boxed(pins, mm(5.08), mm(1.27 * (rows as f64 + 1.0))),
        footprint: FootprintDef {
            name: id.into(),
            pads,
            courtyard_half_w: half_w,
            courtyard_half_h: half_h,
            body_height: Some(mm(height)),
            ..Default::default()
        },
        ratings: vec![],
        model3d: Model3d {
            kind: "box".into(),
            color: "#202020".into(),
            external_ref: None,
            model_ref: None,
        },
        provenance: PROVENANCE.into(),
    }
}

/// USB 2.0 Type-C receptacle: twelve contacts in one row, the eight signals at 0.5 mm pitch
/// (0.3 mm pads, 0.2 mm gaps), and four plated shell tabs. The contacts are at +Y, so an
/// unrotated part sits on the lower board edge.
fn usb_c() -> ComponentDef {
    let mut pads = Vec::new();
    for (n, x, w) in [
        ("A1", -3.2, 0.6),
        ("A4", -2.4, 0.6),
        ("B8", -1.75, 0.3),
        ("A5", -1.25, 0.3),
        ("B7", -0.75, 0.3),
        ("A6", -0.25, 0.3),
        ("A7", 0.25, 0.3),
        ("B6", 0.75, 0.3),
        ("A8", 1.25, 0.3),
        ("B5", 1.75, 0.3),
        ("B4", 2.4, 0.6),
        ("B1", 3.2, 0.6),
    ] {
        pads.push(smd(n, x, 3.1, w, 1.15));
    }
    for (n, x, y, h) in [
        ("S1", -4.32, 2.6, 2.1),
        ("S2", 4.32, 2.6, 2.1),
        ("S3", -4.32, -1.6, 1.8),
        ("S4", 4.32, -1.6, 1.8),
    ] {
        pads.push(tht(n, x, y, (1.0, h), 0.6));
    }
    part("BENCH_USB_C_16P", "J", 3.2, pads)
}

/// Quad package: `nx` pads on the top and bottom rows, `ny` on the left and right columns,
/// numbered counter-clockwise from the top left. `ep` is the exposed-pad side (0 = none).
fn quad(id: &str, n: (usize, usize), pitch: f64, size: (f64, f64), ep: f64) -> ComponentDef {
    let (nx, ny) = n;
    let (w, len) = size;
    let half = |k: usize| (k as f64 - 1.0) / 2.0 * pitch;
    // Rows sit far enough out that corner pads of two sides keep more than 0.2 mm.
    let col_x = half(nx) + len / 2.0 + 0.35;
    let row_y = half(ny) + len / 2.0 + 0.35;
    let mut pads = Vec::new();
    for i in 0..ny {
        let y = half(ny) - i as f64 * pitch;
        pads.push(smd(&format!("{}", i + 1), -col_x, y, len, w));
    }
    for i in 0..nx {
        let x = i as f64 * pitch - half(nx);
        pads.push(smd(&format!("{}", ny + i + 1), x, -row_y, w, len));
    }
    for i in 0..ny {
        let y = i as f64 * pitch - half(ny);
        pads.push(smd(&format!("{}", ny + nx + i + 1), col_x, y, len, w));
    }
    for i in 0..nx {
        let x = half(nx) - i as f64 * pitch;
        pads.push(smd(&format!("{}", 2 * ny + nx + i + 1), x, row_y, w, len));
    }
    if ep > 0.0 {
        pads.push(smd(&format!("{}", 2 * (nx + ny) + 1), 0.0, 0.0, ep, ep));
    }
    part(id, "U", 1.0, pads)
}

/// Dual-row SMD package, `n` pads a side at `pitch`, rows at `row` from the centre.
fn dual(id: &str, n: usize, pitch: f64, size: (f64, f64), row: f64) -> ComponentDef {
    let top = (n as f64 - 1.0) / 2.0 * pitch;
    let mut pads = Vec::new();
    for i in 0..n {
        let y = top - i as f64 * pitch;
        pads.push(smd(&format!("{}", i + 1), -row, y, size.0, size.1));
    }
    for i in 0..n {
        let y = i as f64 * pitch - top;
        pads.push(smd(&format!("{}", n + i + 1), row, y, size.0, size.1));
    }
    part(id, "U", 1.2, pads)
}

/// Through-hole DIP with rows 7.62 mm apart.
fn dip(id: &str, n: usize) -> ComponentDef {
    let top = (n as f64 - 1.0) * 1.27;
    let mut pads = Vec::new();
    for i in 0..n {
        let y = top - i as f64 * 2.54;
        pads.push(tht(&format!("{}", i + 1), -3.81, y, (1.6, 1.6), 0.8));
    }
    for i in 0..n {
        let y = i as f64 * 2.54 - top;
        pads.push(tht(&format!("{}", n + i + 1), 3.81, y, (1.6, 1.6), 0.8));
    }
    part(id, "U", 4.0, pads)
}

/// 2.54 mm dual-row through-hole header: odd pins on the left, even pins on the right.
fn header(id: &str, rows: usize) -> ComponentDef {
    let top = (rows as f64 - 1.0) * 1.27;
    let mut pads = Vec::new();
    for i in 0..rows {
        let y = top - i as f64 * 2.54;
        pads.push(tht(&format!("{}", 2 * i + 1), -1.27, y, (1.7, 1.7), 1.0));
        pads.push(tht(&format!("{}", 2 * i + 2), 1.27, y, (1.7, 1.7), 1.0));
    }
    part(id, "J", 8.5, pads)
}

/// 0.8 mm board-to-board connector: odd pins on the left, even pins on the right.
fn mezzanine(id: &str, rows: usize) -> ComponentDef {
    let top = (rows as f64 - 1.0) * 0.4;
    let mut pads = Vec::new();
    for i in 0..rows {
        let y = top - i as f64 * 0.8;
        pads.push(smd(&format!("{}", 2 * i + 1), -1.6, y, 1.4, 0.4));
        pads.push(smd(&format!("{}", 2 * i + 2), 1.6, y, 1.4, 0.4));
    }
    part(id, "J", 4.0, pads)
}

/// Full `n` x `n` ball grid, ball A1 at the top left.
fn bga(id: &str, n: usize, pitch: f64, ball: f64) -> ComponentDef {
    let half = (n as f64 - 1.0) / 2.0 * pitch;
    let mut pads = Vec::new();
    for r in 0..n {
        for c in 0..n {
            let at = (c as f64 * pitch - half, half - r as f64 * pitch);
            pads.push(pad(&ball_name(r, c), PadShape::Circle, at, (ball, ball)));
        }
    }
    part(id, "U", 1.4, pads)
}

/// Name of the ball in row `r`, column `c` (both from 0, A1 at the top left).
pub fn ball_name(r: usize, c: usize) -> String {
    format!("{}{}", BGA_ROWS[r], c + 1)
}

/// Every benchmark part.
pub fn all() -> Vec<ComponentDef> {
    vec![
        usb_c(),
        dual("BENCH_SOT23_6", 3, 0.95, (1.1, 0.6), 1.3),
        dual("BENCH_SOIC8", 4, 1.27, (1.5, 0.6), 2.7),
        dual("BENCH_SOIC16", 8, 1.27, (1.5, 0.6), 2.7),
        dual("BENCH_TSOP54", 27, 0.8, (1.4, 0.4), 5.4),
        dual("BENCH_IND_4X4", 1, 1.0, (1.4, 3.4), 1.6),
        quad("BENCH_LGA14", (3, 4), 0.5, (0.28, 0.5), 0.0),
        quad("BENCH_QFN16", (4, 4), 0.5, (0.28, 0.8), 1.6),
        quad("BENCH_QFN20", (5, 5), 0.5, (0.28, 0.8), 2.1),
        quad("BENCH_QFN32", (8, 8), 0.5, (0.28, 0.8), 3.4),
        quad("BENCH_QFN48", (12, 12), 0.5, (0.28, 0.8), 5.2),
        quad("BENCH_LQFP64", (16, 16), 0.5, (0.28, 1.5), 0.0),
        quad("BENCH_LQFP100", (25, 25), 0.5, (0.28, 1.5), 0.0),
        dip("BENCH_DIP28", 14),
        header("BENCH_HDR_2X10", 10),
        header("BENCH_HDR_2X20", 20),
        mezzanine("BENCH_MEZZ_2X20", 20),
        mezzanine("BENCH_MEZZ_2X30", 30),
        bga("BENCH_BGA196_P0.8", 14, 0.8, 0.4),
        bga("BENCH_BGA256_P0.8", 16, 0.8, 0.4),
        bga("BENCH_BGA400_P1.0", 20, 1.0, 0.5),
        part(
            "BENCH_CAP_THT",
            "C",
            11.5,
            vec![
                tht("1", -1.75, 0.0, (1.6, 1.6), 0.8),
                tht("2", 1.75, 0.0, (1.6, 1.6), 0.8),
            ],
        ),
        part(
            "BENCH_HOLE_M3",
            "H",
            0.1,
            vec![tht("1", 0.0, 0.0, (5.6, 5.6), 3.2)],
        ),
    ]
}

/// A benchmark or built-in component by id.
pub fn get(id: &str) -> Option<ComponentDef> {
    all()
        .into_iter()
        .find(|c| c.id == id)
        .or_else(|| eak_core::builtin::get(id))
}
