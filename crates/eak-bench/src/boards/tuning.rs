//! Generated tuning boards. Placement and routing changes may be developed against these.

use super::wiring::{bus, connector_signals, core_power, edge_balls, ground_rows, pick, Edge, Rng};
use crate::script::Script;
use eak_core::{CopperLayer, LayerKind, Rotation, Stackup};
use serde_json::{json, Value};

/// 4 layers, GND and +3V3 planes: an LQFP-64 controller, a QFN-32 PHY, flash and headers.
pub fn qfp_planes_4l() -> Vec<Value> {
    let mut s = Script::new("Benchmark: LQFP-64 and QFN-32 on planes", 66.0, 46.0, 4);
    s.parts(
        "U1 BENCH_LQFP64 MCU 28 24 0
         U2 BENCH_QFN32 PHY 50 26 0
         U3 BENCH_SOIC8 FLASH 28 39 90
         U4 AMS1117-3.3_SOT-223 3V3 50 8 0
         J1 BENCH_HDR_2X10 GPIO 4.5 24 0
         J2 CONN_1x06_P2.54 LINE 62 26 0
         J3 CONN_1x02_P2.54 5V 60 6 0
         C1 C_0805 10u 56 8 90
         C2 C_0805 10u 43.5 8 90
         C3 C_0402 100n 20 31.5 0
         C4 C_0402 100n 36 31.5 0
         C5 C_0402 100n 20 16.5 0
         C6 C_0402 100n 36 16.5 0
         C7 C_0402 100n 44.5 28 90
         C8 C_0402 100n 50 31.5 0
         Y1 XTAL_3225 25M 14 15 0
         C9 C_0402 12p 14 12 0
         C10 C_0402 12p 14 18 0
         R1 R_0402 10k 38.5 40 0
         R2 R_0402 4k7 44 38 0
         R3 R_0402 4k7 44 40.5 0
         R4 R_0603 1k 50 40 0
         D1 LED_0603 GREEN 54 40 0",
    );
    s.nets(
        "+5V J3.1 C1.1 U4.3 J1.2
         GND J3.2 C1.2 U4.1 C2.2 C3.2 C4.2 C5.2 C6.2 C7.2 C8.2 C9.2 C10.2 Y1.2 J1.19 J1.20
         GND U1.16 U1.32 U1.48 U1.64 U2.16 U2.33 U3.4 J2.6 D1.1
         +3V3 U4.2 C2.1 C3.1 C4.1 C5.1 C6.1 C7.1 C8.1 J1.1 R1.1 R2.1 R3.1
         +3V3 U1.1 U1.17 U1.33 U1.49 U2.9 U2.25 U3.3 U3.7 U3.8
         OSC_IN U1.5 Y1.1 C9.1
         OSC_OUT U1.6 Y1.3 C10.1
         NRST U1.7 R1.2
         PA0 U1.8 J1.3
         PA1 U1.9 J1.5
         PA2 U1.10 J1.7
         PA3 U1.11 J1.9
         PA4 U1.12 J1.11
         PA5 U1.13 J1.13
         PA6 U1.14 J1.15
         PA7 U1.15 J1.17
         PB0 U1.18 J1.4
         PB1 U1.19 J1.6
         PB2 U1.20 J1.8
         PB3 U1.21 J1.10
         PB4 U1.22 J1.12
         PB5 U1.23 J1.14
         PB6 U1.24 J1.16
         PB7 U1.25 J1.18
         TXD0 U1.42 U2.1
         TXD1 U1.41 U2.2
         TXEN U1.40 U2.3
         RXD0 U1.39 U2.4
         RXD1 U1.38 U2.5
         CRS U1.37 U2.6
         REFCLK U1.36 U2.7
         MDC U1.35 U2.8
         MDIO U1.34 U2.10 R3.2
         TXP U2.22 J2.1
         TXN U2.21 J2.2
         RXP U2.20 J2.3
         RXN U2.19 J2.4
         LINK U2.18 J2.5
         CS U1.50 U3.1
         SCK U1.51 U3.6
         MISO U1.52 U3.2
         MOSI U1.53 U3.5
         SDA U1.54 R2.2
         LED U1.55 R4.1
         LED_A R4.2 D1.2",
    );
    s.rule(json!({"type": "SetNetCurrent", "net": "+5V", "amps": 0.5}));
    s.plane(CopperLayer::Inner(1), "GND");
    s.plane(CopperLayer::Inner(2), "+3V3");
    s.finish()
}

/// 4 layers with declared pairs (USB 2.0 and three LVDS-like pairs) and a nine-net group that
/// must match in length between an LQFP-100 and a TSOP-54 memory.
pub fn usb_mem_pairs_4l() -> Vec<Value> {
    let mut s = Script::new(
        "Benchmark: USB, LVDS pairs and a matched bus",
        72.0,
        50.0,
        4,
    );
    s.parts(
        "U1 BENCH_LQFP100 SOC 24 26 0
         U2 BENCH_TSOP54 SDRAM 50 26 0
         U3 AMS1117-3.3_SOT-223 3V3 64 40 0
         J1 BENCH_USB_C_16P USB 14 4.8 0
         J2 BENCH_MEZZ_2X20 LVDS 24 45 90
         J3 CONN_1x04_P2.54 I2C 67 10 0
         R1 R_0402 5k1 7 11 0
         R2 R_0402 5k1 21 11 0
         C1 C_0402 100n 36 38 0
         C2 C_0402 100n 12 38 0
         C3 C_0402 100n 12 15 0
         C4 C_0402 100n 36 14 0
         C5 C_0402 100n 52 40 0
         C6 C_0402 100n 60 14 0
         C7 C_0805 10u 58 43 90
         C8 C_0805 10u 69.8 40 90",
    );
    s.nets(
        "VBUS J1.A4 J1.B4 U3.3 C8.1
         GND J1.A1 J1.B1 J1.S1 J1.S2 J1.S3 J1.S4 R1.2 R2.2 U3.1 C8.2 C7.2
         GND C1.2 C2.2 C3.2 C4.2 C5.2 C6.2 U1.25 U1.50 U1.75 U1.100 U2.28 U2.41 U2.54
         GND J3.2 J2.2 J2.12 J2.19 J2.25 J2.33 J2.40
         +3V3 U3.2 C7.1 C1.1 C2.1 C3.1 C4.1 C5.1 C6.1 U1.1 U1.26 U1.51 U1.76
         +3V3 U2.1 U2.14 U2.27 J3.1
         CC1 J1.A5 R1.1
         CC2 J1.B5 R2.1
         USB_P J1.A6 J1.B6 U1.28
         USB_N J1.A7 J1.B7 U1.29
         LV0_P U1.90 J2.15
         LV0_N U1.89 J2.17
         LV1_P U1.86 J2.21
         LV1_N U1.85 J2.23
         LVC_P U1.82 J2.27
         LVC_N U1.81 J2.29
         SDA U1.77 J3.3
         SCL U1.78 J3.4
         CLK U1.66 U2.11
         WE U1.57 U2.23
         CAS U1.56 U2.24
         RAS U1.55 U2.25
         CS U1.54 U2.26",
    );
    for i in 0..8 {
        s.pin(&format!("D{i}"), "U1", &(74 - i).to_string());
        s.pin(&format!("D{i}"), "U2", &(2 + i).to_string());
        s.pin(&format!("A{i}"), "U1", &(65 - i).to_string());
        s.pin(&format!("A{i}"), "U2", &(15 + i).to_string());
    }
    s.rule(json!({
        "type": "SetDesignRules",
        "default_track_width": 150_000,
        "default_clearance": 150_000
    }));
    for base in ["USB", "LV0", "LV1", "LVC"] {
        s.pair(base, 0.15, 0.15, 0.15);
    }
    s.plane(CopperLayer::Inner(1), "GND");
    s.plane(CopperLayer::Inner(2), "+3V3");
    s.finish()
}

/// 6 layers: a 256-ball 0.8 mm BGA fanned out to two connectors, a memory, flash and LEDs.
pub fn bga256_6l() -> Vec<Value> {
    let mut s = Script::new("Benchmark: 0.8 mm BGA-256 on six layers", 76.0, 64.0, 6);
    s.parts(
        "U1 BENCH_BGA256_P0.8 FPGA 38 32 0
         U2 BENCH_TSOP54 SDRAM 40 54 90
         U3 BENCH_SOIC8 FLASH 24 10 0
         U4 AMS1117-3.3_SOT-223 3V3 10 56 0
         U5 LDO_SOT-23-5 1V2 60 56 0
         J1 BENCH_MEZZ_2X20 WEST 5 32 0
         J2 BENCH_MEZZ_2X20 EAST 71 32 0
         J3 CONN_1x06_P2.54 UART 44 6 90
         J4 CONN_1x04_P2.54 PWR 20 56 0
         C9 C_0805 10u 16 56 90
         C10 C_0805 10u 25 56 90
         C11 C_0805 10u 56 56 90
         C12 C_0805 10u 64 56 90
         R1 R_0603 1k 58 15 0
         D1 LED_0603 RED 58 12 0
         R2 R_0603 1k 64 15 0
         D2 LED_0603 GREEN 64 12 0",
    );
    for (i, x) in [33.0, 36.0, 40.0, 43.0].into_iter().enumerate() {
        for (j, y) in [30.4, 33.6].into_iter().enumerate() {
            let refdes = format!("C{}", 2 * i + j + 1);
            s.parts(&format!("{refdes} C_0402 100n {x} {y} 0 bottom"));
            s.pin(if i < 2 { "VCORE" } else { "+3V3" }, &refdes, "1");
            s.pin("GND", &refdes, "2");
        }
    }
    core_power(&mut s, "U1", 16, 6, ["VCORE", "+3V3"]);
    let rows = [0, 5, 10, 14, 19];
    let pins = connector_signals(20, &rows);
    for (refdes, edge, prefix) in [("J1", Edge::West, "W"), ("J2", Edge::East, "E")] {
        ground_rows(&mut s, refdes, &rows);
        let balls = pick(&edge_balls(16, 2, edge), 30);
        bus(&mut s, prefix, ("U1", &balls), (refdes, &pins));
    }
    let near = (2..14).chain(15..27);
    let far = (42..54).rev().chain((29..41).rev());
    let memory: Vec<String> = near
        .zip(far)
        .flat_map(|(a, b): (u32, u32)| [a.to_string(), b.to_string()])
        .collect();
    let north = edge_balls(16, 2, Edge::North);
    bus(&mut s, "M", ("U1", &north), ("U2", &memory));
    let south = pick(&edge_balls(16, 2, Edge::South), 8);
    for (ball, net) in south
        .iter()
        .zip(["CS", "MISO", "SCK", "MOSI", "TX", "RX", "LED1", "LED2"])
    {
        s.pin(net, "U1", ball);
    }
    s.nets(
        "+5V J4.1 J4.3 U4.3 C9.1
         GND J4.2 J4.4 U4.1 U5.2 C9.2 C10.2 C11.2 C12.2 J3.1 U3.4 D1.1 D2.1
         GND U2.28 U2.41 U2.54
         +3V3 U4.2 C10.1 C11.1 U5.1 U5.3 U2.1 U2.14 U2.27 U3.3 U3.7 U3.8 J3.2
         VCORE U5.5 C12.1
         CS U3.1
         MISO U3.2
         MOSI U3.5
         SCK U3.6
         TX J3.3
         RX J3.4
         LED1 R1.1
         LED1_A R1.2 D1.2
         LED2 R2.1
         LED2_A R2.2 D2.2",
    );
    s.fine_rules();
    s.plane(CopperLayer::Inner(1), "GND");
    s.plane(CopperLayer::Inner(4), "+3V3");
    s.finish()
}

/// 16 layers: a 1.0 mm BGA-400 and a 0.8 mm BGA-196, six planes, blind and buried spans and six
/// declared pairs.
pub fn dual_bga_16l() -> Vec<Value> {
    let mut s = Script::new("Benchmark: two BGAs on sixteen layers", 110.0, 90.0, 16);
    let mut stack = Stackup::multilayer(16, 2_000_000, 1.0, 0.5, "FR-4", 4.5);
    let planes = [
        (1, "GND"),
        (4, "VCORE"),
        (6, "GND"),
        (9, "GND"),
        (11, "+1V8"),
        (14, "GND"),
    ];
    for (i, l) in stack.layers.iter_mut().enumerate() {
        l.kind = if planes.iter().any(|p| p.0 == i) {
            LayerKind::Plane
        } else {
            LayerKind::Signal
        };
    }
    s.stackup(stack);
    s.parts(
        "U1 BENCH_BGA400_P1.0 SOC 45 45 0
         U2 BENCH_BGA196_P0.8 PHY 82 45 0
         J1 BENCH_MEZZ_2X30 WEST 6 45 0
         J2 BENCH_MEZZ_2X20 NORTH 45 84 90
         J3 BENCH_MEZZ_2X20 SOUTH 45 6 90
         J4 BENCH_MEZZ_2X20 EAST 104 45 0
         J5 CONN_1x06_P2.54 PWR 100 80 90
         C1 C_0805 10u 90 72 0
         C2 C_0805 10u 98 72 0",
    );
    for i in 0..8 {
        let refdes = format!("C{}", i + 3);
        let (x, y) = (39.0 + 4.0 * (i % 4) as f64, 43.0 + 4.0 * (i / 4) as f64);
        s.parts(&format!("{refdes} C_0402 100n {x} {y} 0 bottom"));
        s.pin(if i % 4 < 2 { "VCORE" } else { "+1V8" }, &refdes, "1");
        s.pin("GND", &refdes, "2");
    }
    core_power(&mut s, "U1", 20, 8, ["VCORE", "+1V8"]);
    core_power(&mut s, "U2", 14, 4, ["VCORE", "+1V8"]);
    let link = pick(&edge_balls(20, 3, Edge::East), 40);
    let phy = pick(&edge_balls(14, 4, Edge::West), 40);
    // Eight of the forty links are four declared pairs.
    for (i, (a, b)) in link.iter().zip(&phy).enumerate() {
        let net = match i {
            8..=15 if i.is_multiple_of(2) => format!("SER{}_P", (i - 8) / 2),
            8..=15 => format!("SER{}_N", (i - 8) / 2),
            _ => format!("L{i}"),
        };
        s.pin(&net, "U1", a);
        s.pin(&net, "U2", b);
    }
    let rows30 = [0, 6, 12, 18, 24, 29];
    let west = edge_balls(20, 3, Edge::West);
    ground_rows(&mut s, "J1", &rows30);
    let pins = connector_signals(30, &rows30);
    bus(&mut s, "W", ("U1", &pick(&west, 48)), ("J1", &pins));
    let rows20 = [0, 5, 10, 14, 19];
    let pins = connector_signals(20, &rows20);
    for (refdes, chip, n, edge, prefix) in [
        ("J2", "U1", 20, Edge::North, "N"),
        ("J3", "U1", 20, Edge::South, "S"),
        ("J4", "U2", 14, Edge::East, "E"),
    ] {
        ground_rows(&mut s, refdes, &rows20);
        let balls = pick(&edge_balls(n, 3, edge), 30);
        bus(&mut s, prefix, (chip, &balls), (refdes, &pins));
    }
    s.nets(
        "VCORE J5.1 J5.2 C1.1
         +1V8 J5.5 J5.6 C2.1
         GND J5.3 J5.4 C1.2 C2.2",
    );
    s.fine_rules();
    s.rule(json!({"type": "SetViaSpans", "spans": [
        {"from": "top", "to": {"inner": 2}, "drill": 200_000, "diameter": 400_000},
        {"from": {"inner": 2}, "to": {"inner": 13}, "drill": 200_000, "diameter": 450_000},
        {"from": {"inner": 13}, "to": "bottom", "drill": 200_000, "diameter": 400_000}
    ]}));
    for i in 0..4 {
        s.pair(&format!("SER{i}"), 0.125, 0.15, 0.2);
    }
    for (inner, net) in planes {
        s.plane(CopperLayer::Inner(inner as u8), net);
    }
    s.finish()
}

/// 2 layers: a 32-signal bus between two 2x20 headers, locally permuted, with pull-ups in the way.
pub fn bus_2l() -> Vec<Value> {
    let mut s = Script::new("Benchmark: permuted 32-bit bus", 84.0, 56.0, 2);
    s.part("J1", "BENCH_HDR_2X20", (5.0, 28.0), Rotation::R0);
    s.part("J2", "BENCH_HDR_2X20", (79.0, 28.0), Rotation::R0);
    let rows = [0, 6, 13, 19];
    ground_rows(&mut s, "J1", &rows[1..]);
    ground_rows(&mut s, "J2", &rows[1..]);
    let left = connector_signals(20, &rows);
    let mut right = left.clone();
    Rng::new(7).shuffle_near(&mut right, 3);
    bus(&mut s, "BUS", ("J1", &left), ("J2", &right));
    for i in 0..8 {
        let refdes = format!("R{}", i + 1);
        s.part(
            &refdes,
            "R_0603",
            (42.0, 8.0 + 5.0 * i as f64),
            Rotation::R0,
        );
        s.pin(&format!("BUS{}", 31 - 4 * i), &refdes, "1");
        s.pin("+5V", &refdes, "2");
    }
    s.parts(
        "C1 C_0805 10u 12 52 0
         C2 C_0805 10u 72 52 0",
    );
    s.nets(
        "+5V J1.1 J1.2 J2.1 J2.2 C1.1 C2.1
         GND C1.2 C2.2",
    );
    s.finish()
}
