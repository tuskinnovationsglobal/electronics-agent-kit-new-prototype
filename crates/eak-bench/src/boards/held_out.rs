//! Generated HELD-OUT boards.
//!
//! Do not look at these boards, their routes or their failures while changing the placer or the
//! router: see "Held-out policy" in `docs/qa/ROUTING_BENCHMARK.md`.

use super::wiring::{
    bus, connector_signals, core_power, corner_holes, edge_balls, ground_rows, pick, region, Edge,
    Rng,
};
use crate::script::{rect, Script};
use eak_core::{CopperLayer, Rotation};
use serde_json::{json, Value};

/// 4 layers: QFN-48 with USB, two serial pairs and a six-net matched group to a QFN-32.
pub fn qfn_pairs_4l() -> Vec<Value> {
    let mut s = Script::new("Benchmark: QFN pairs and a matched group", 62.0, 44.0, 4);
    s.parts(
        "U1 BENCH_QFN48 SOC 30 22 0
         U2 BENCH_QFN32 PHY 46 24 0
         U3 LDO_SOT-23-5 3V3 14 8 0
         J1 BENCH_USB_C_16P USB 30 4.8 0
         J2 BENCH_MEZZ_2X20 LINK 30 39 90
         J3 CONN_1x04_P2.54 I2C 4 22 0
         J4 CONN_1x06_P2.54 LINE 57 24 0
         R1 R_0402 5k1 22 11 0
         R2 R_0402 5k1 38 11 0
         R3 R_0402 4k7 12 26 0
         R4 R_0402 4k7 12 28 0
         C1 C_0805 10u 10 8 90
         C2 C_0805 10u 18 8 90
         C3 C_0402 100n 23 29 0
         C4 C_0402 100n 37 29 0
         C5 C_0402 100n 23 15 0
         C6 C_0402 100n 38 15 0
         C7 C_0402 100n 46 30 0
         C8 C_0402 100n 46 17 0",
    );
    s.nets(
        "VBUS J1.A4 J1.B4 U3.1 U3.3 C1.1
         GND J1.A1 J1.B1 J1.S1 J1.S2 J1.S3 J1.S4 R1.2 R2.2 U3.2 C1.2 C2.2
         GND C3.2 C4.2 C5.2 C6.2 C7.2 C8.2 U1.12 U1.49 U2.16 U2.33 J3.2 J4.6
         GND J2.1 J2.2 J2.12 J2.19 J2.25 J2.39 J2.40
         +3V3 U3.5 C2.1 C3.1 C4.1 C5.1 C6.1 C7.1 C8.1 U1.1 U1.25 U1.36 U2.9 U2.25
         +3V3 J3.1 R3.1 R4.1
         CC1 J1.A5 R1.1
         CC2 J1.B5 R2.1
         USB_P J1.A6 J1.B6 U1.18
         USB_N J1.A7 J1.B7 U1.19
         TX_P U1.46 J2.15
         TX_N U1.45 J2.17
         RX_P U1.42 J2.21
         RX_N U1.41 J2.23
         G0 U1.35 U2.1
         G1 U1.34 U2.2
         G2 U1.33 U2.3
         G3 U1.32 U2.4
         GCK U1.31 U2.5
         GEN U1.30 U2.6
         MDC U1.29 U2.7
         MDIO U1.28 U2.8
         SDA U1.5 R3.2 J3.3
         SCL U1.6 R4.2 J3.4
         LA U2.22 J4.1
         LB U2.21 J4.2
         LC U2.20 J4.3
         LD U2.19 J4.4
         LED U2.18 J4.5
         GP0 U1.47 J2.11
         GP1 U1.39 J2.29",
    );
    s.rule(json!({
        "type": "SetDesignRules",
        "default_track_width": 150_000,
        "default_clearance": 150_000
    }));
    for base in ["USB", "TX", "RX"] {
        s.pair(base, 0.15, 0.15, 0.15);
    }
    s.plane(CopperLayer::Inner(1), "GND");
    s.plane(CopperLayer::Inner(2), "+3V3");
    s.finish()
}

/// 8 layers: a 196-ball 0.8 mm BGA with a four-ring escape to a connector and an LQFP-64.
pub fn bga196_8l() -> Vec<Value> {
    let mut s = Script::new("Benchmark: 0.8 mm BGA-196 on eight layers", 80.0, 60.0, 8);
    s.parts(
        "U1 BENCH_BGA196_P0.8 ASIC 40 30 0
         U2 BENCH_LQFP64 MCU 64 30 0
         U3 BENCH_SOIC8 FLASH 40 9 90
         J1 BENCH_MEZZ_2X30 HOST 6 30 0
         J2 BENCH_HDR_2X10 GPIO 40 54 90
         J3 CONN_1x06_P2.54 PWR 76 30 0
         C1 C_0805 10u 74 44 0
         C2 C_0805 10u 74 48 0
         C3 C_0402 100n 55 40 0
         C4 C_0402 100n 55 20 0
         C5 C_0402 100n 38 28 0 bottom
         C6 C_0402 100n 38 32 0 bottom
         C7 C_0402 100n 42 28 0 bottom
         C8 C_0402 100n 42 32 0 bottom",
    );
    core_power(&mut s, "U1", 14, 6, ["VCORE", "+3V3"]);
    let rows = [0, 4, 8, 13, 17, 21, 25, 29];
    ground_rows(&mut s, "J1", &rows);
    let pins = connector_signals(30, &rows);
    let west = edge_balls(14, 4, Edge::West);
    bus(&mut s, "H", ("U1", &west), ("J1", &pins));
    let mcu: Vec<String> = (50..58).rev().chain(2..16).map(|p| p.to_string()).collect();
    let east = pick(&edge_balls(14, 2, Edge::East), 22);
    bus(&mut s, "M", ("U1", &east), ("U2", &mcu));
    let gpio: Vec<String> = (3..19).map(|p| p.to_string()).collect();
    let north = pick(&edge_balls(14, 2, Edge::North), 16);
    bus(&mut s, "G", ("U1", &north), ("J2", &gpio));
    let south = pick(&edge_balls(14, 2, Edge::South), 4);
    for (ball, net) in south.iter().zip(["CS", "MISO", "SCK", "MOSI"]) {
        s.pin(net, "U1", ball);
    }
    s.nets(
        "CS U3.1
         MISO U3.2
         MOSI U3.5
         SCK U3.6
         TX U2.35 J3.5
         RX U2.36 J3.6
         +3V3 J3.1 J2.1 J2.2 C1.1 C3.1 C4.1 C7.1 C8.1 U3.3 U3.7 U3.8
         +3V3 U2.1 U2.17 U2.33 U2.49
         VCORE J3.2 C2.1 C5.1 C6.1
         GND J3.3 J3.4 J2.19 J2.20 C1.2 C2.2 C3.2 C4.2 C5.2 C6.2 C7.2 C8.2 U3.4
         GND U2.16 U2.32 U2.48 U2.64",
    );
    s.fine_rules();
    s.plane(CopperLayer::Inner(1), "GND");
    s.plane(CopperLayer::Inner(6), "+3V3");
    s.finish()
}

/// 4 layers: a permuted 48-signal bus between fine-pitch connectors past slots and keep-outs.
pub fn bus_slots_4l() -> Vec<Value> {
    let (w, h) = (96.0, 56.0);
    let mut s = Script::new("Benchmark: bus past slots and keep-outs", w, h, 4);
    s.part("J1", "BENCH_MEZZ_2X30", (5.0, 28.0), Rotation::R0);
    s.part("J2", "BENCH_MEZZ_2X30", (91.0, 28.0), Rotation::R0);
    s.part("U1", "BENCH_SOIC16", (48.0, 28.0), Rotation::R0);
    corner_holes(&mut s, w, h, 5.0);
    let rows = [0, 5, 11, 17, 23, 29];
    ground_rows(&mut s, "J1", &rows);
    ground_rows(&mut s, "J2", &rows);
    let left = connector_signals(30, &rows);
    let mut right = left.clone();
    Rng::new(29).shuffle_near(&mut right, 5);
    bus(&mut s, "X", ("J1", &left), ("J2", &right));
    s.parts(
        "C1 C_0402 100n 48 35 0
         C2 C_0805 10u 14 50 0",
    );
    s.nets(
        "+3V3 U1.16 C1.1 C2.1
         GND U1.8 C1.2 C2.2
         X20 U1.2
         X21 U1.3
         X26 U1.14
         X27 U1.13",
    );
    s.rule(json!({
        "type": "SetDesignRules",
        "default_track_width": 150_000,
        "default_clearance": 150_000
    }));
    for (x0, y0, x1, y1) in [(46.0, 6.0, 50.0, 20.0), (46.0, 38.0, 50.0, 50.0)] {
        s.copper(json!({"type": "AddBoardCutout", "outline": rect(x0, y0, x1, y1)}));
    }
    let top = (62.0, 18.0, 70.0, 38.0);
    s.copper(region("top shield", &["tracks"], &["top"], top));
    let vias = (26.0, 10.0, 32.0, 46.0);
    s.copper(region("no vias", &["vias"], &[], vias));
    s.plane(CopperLayer::Inner(1), "GND");
    s.finish()
}
