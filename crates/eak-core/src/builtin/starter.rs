//! Starter set for small and medium boards (ADR-0078): connectors, regulators, MCUs and
//! modules, USB, protection, discretes, magnetics, bulk capacitors, mechanical parts.
//!
//! Every symbol and footprint here is drawn by EAK from package standards and the dimensions
//! manufacturers publish; no library file or datasheet drawing is copied. Policy:
//! * no rating is `verified`; a rating names a datasheet only when that document was read while
//!   the part was authored, else its source is `unverified`;
//! * the provenance says what the pinout and the land pattern are based on and starts with
//!   [`UNVERIFIED`];
//! * an MPN is given only for a part number that exists; generic parts have none;
//! * geometry the footprint model cannot hold is flagged with [`NEEDS_SLOT`], [`NEEDS_NPTH`] or
//!   [`NEEDS_NO_PASTE`] in the provenance, so tools can report it.

use super::*;

/// Start of the provenance of every part in this module.
pub const UNVERIFIED: &str = "unverified";
/// The part needs slotted holes; its pads carry round ones. Not orderable as drawn. No built-in
/// part has this any more (ADR-0079), but projects keep their own copy of an older drawing.
pub const NEEDS_SLOT: &str = "NEEDS-SLOT";
/// The part has non-plated holes that are drawn as plated pads. As [`NEEDS_SLOT`], only in projects
/// that hold an older drawing.
pub const NEEDS_NPTH: &str = "NEEDS-NPTH";
/// A copper-only pad: the stencil aperture is shrunk to 0.02 mm because it cannot be left out.
pub const NEEDS_NO_PASTE: &str = "NEEDS-NO-PASTE";

const TPS563200_DS: &str = "https://www.ti.com/lit/ds/symlink/tps563200.pdf";
const AP63203_DS: &str =
    "https://www.diodes.com/assets/Datasheets/AP63200-AP63201-AP63203-AP63205.pdf";
const AP2112_DS: &str = "https://www.diodes.com/assets/Datasheets/AP2112.pdf";
const LD1117_DS: &str = "https://www.st.com/resource/en/datasheet/ld1117.pdf";
const WROOM_32E_DS: &str = "https://www.espressif.com/sites/default/files/documentation/esp32-wroom-32e_esp32-wroom-32ue_datasheet_en.pdf";
const STM32F103_DS: &str = "https://www.st.com/resource/en/datasheet/stm32f103c8.pdf";
const STM32L432_DS: &str = "https://www.st.com/resource/en/datasheet/stm32l432kc.pdf";
const USBLC6_DS: &str = "https://www.st.com/resource/en/datasheet/usblc6-2.pdf";
const CH340_DS: &str = "https://cdn.sparkfun.com/assets/5/0/a/8/5/CH340DS1.PDF";
const AT24C256C_DS: &str = "https://ww1.microchip.com/downloads/en/DeviceDoc/20006270A.pdf";
const MCP6001_DS: &str = "https://ww1.microchip.com/downloads/en/DeviceDoc/MCP6001-1R-1U-2-4-1-MHz-Low-Power-Op-Amp-DS20001733L.pdf";
const LMV321_DS: &str = "https://www.ti.com/lit/ds/symlink/lmv321.pdf";
const LM358_DS: &str = "https://www.ti.com/lit/ds/symlink/lm358.pdf";
const AO3400A_DS: &str = "https://www.aosmd.com/res/datasheets/AO3400A.pdf";
const AO3401A_DS: &str = "https://www.aosmd.com/res/datasheets/AO3401A.pdf";
const JST_PH_DS: &str = "https://cdn.sparkfun.com/assets/0/e/f/7/2/ePH.pdf";

const AOS: &str = "Alpha & Omega Semiconductor";
const DIODES: &str = "Diodes Incorporated";
const MICROCHIP: &str = "Microchip";
const ONSEMI: &str = "onsemi";
const ST: &str = "STMicroelectronics";
const TI: &str = "Texas Instruments";

/// (number, name, type) of one symbol pin.
type P<'a> = (&'a str, &'a str, PinType);

/// Identity and text of a part; geometry and ratings are given to [`build`].
struct Head<'a> {
    id: &'a str,
    name: &'a str,
    category: &'a str,
    prefix: &'a str,
    value: &'a str,
    /// What the pinout and land pattern are based on.
    basis: &'a str,
}

fn build(
    h: Head,
    symbol: SymbolDef,
    footprint: FootprintDef,
    ratings: Vec<Rating>,
) -> ComponentDef {
    ComponentDef {
        id: h.id.into(),
        name: h.name.into(),
        category: h.category.into(),
        refdes_prefix: h.prefix.into(),
        default_value: h.value.into(),
        manufacturer: None,
        mpn: None,
        distributor: None,
        supplier_offers: vec![],
        datasheet: None,
        pin_map: one_to_one(&symbol.pins),
        symbol,
        footprint,
        ratings,
        model3d: model("#1a1a1a"),
        provenance: provenance(h.basis),
    }
}

fn provenance(basis: &str) -> String {
    format!("{UNVERIFIED}; EAK-drawn; {basis}")
}

/// Sets the manufacturer part this definition stands for.
fn made_by(mut c: ComponentDef, maker: &str, mpn: &str, datasheet: Option<&str>) -> ComponentDef {
    c.manufacturer = Some(maker.into());
    c.mpn = Some(mpn.into());
    c.datasheet = datasheet.map(String::from);
    c
}

/// Box symbol with pins on the left and right, on the 2.54 mm grid.
fn box_symbol(left: &[P], right: &[P], half_w: f64) -> SymbolDef {
    let top = 2.54 * (left.len().max(right.len()) / 2) as f64;
    let mut pins = column(left, -half_w - 2.54, top);
    pins.extend(column(right, half_w + 2.54, top));
    SymbolDef {
        graphics: Vec::new(),
        pins,
        body_half_w: mm(half_w),
        body_half_h: mm(top + 2.54),
    }
}

fn footprint(name: &str, pads: Vec<PadDef>, court: (f64, f64), height: f64) -> FootprintDef {
    FootprintDef {
        name: name.into(),
        pads,
        courtyard_half_w: mm(court.0),
        courtyard_half_h: mm(court.1),
        body_height: Some(mm(height)),
        ..Default::default()
    }
}

/// SOT-223 with the tab as pad 4 (same land as the AMS1117-3.3 part).
fn sot223() -> FootprintDef {
    let pads = vec![
        smd("1", -2.3, -3.15, 1.0, 2.0),
        smd("2", 0.0, -3.15, 1.0, 2.0),
        smd("3", 2.3, -3.15, 1.0, 2.0),
        smd("4", 0.0, 3.15, 3.3, 2.0),
    ];
    footprint("SOT-223-3_TabPin2", pads, (3.8, 4.6), 1.8)
}

/// SOT-23-5 / SOT-23-6 (0.95 mm pitch): pins 1-3 along the bottom, the rest back along the top.
fn sot23(pins: usize) -> FootprintDef {
    let mut pads = vec![
        smd("1", -0.95, -1.1, 0.6, 1.1),
        smd("2", 0.0, -1.1, 0.6, 1.1),
        smd("3", 0.95, -1.1, 0.6, 1.1),
        smd("4", 0.95, 1.1, 0.6, 1.1),
    ];
    if pins == 6 {
        pads.push(smd("5", 0.0, 1.1, 0.6, 1.1));
        pads.push(smd("6", -0.95, 1.1, 0.6, 1.1));
    } else {
        pads.push(smd("5", -0.95, 1.1, 0.6, 1.1));
    }
    footprint(&format!("SOT-23-{pins}"), pads, (1.75, 1.9), 1.45)
}

fn soic8() -> FootprintDef {
    footprint("SOIC-8_3.9x4.9mm_P1.27mm", soic8_pads(), (3.7, 2.7), 1.75)
}

/// SOP-16 / MS-012 AC, 3.9 mm body: rows 5.4 mm apart, pin 1 top left, counter-clockwise.
fn sop16() -> FootprintDef {
    let pads = (1..=16)
        .map(|i| {
            let (x, y) = if i <= 8 {
                (-2.7, 4.445 - 1.27 * (i - 1) as f64)
            } else {
                (2.7, -4.445 + 1.27 * (i - 9) as f64)
            };
            smd(&i.to_string(), x, y, 1.55, 0.6)
        })
        .collect();
    footprint("SOP-16_3.9x9.9mm_P1.27mm", pads, (3.7, 5.2), 1.75)
}

/// Pads of a four-sided package, pin 1 at the top of the left side, counter-clockwise.
/// `centre` is the pad row distance from the origin, `len` x `width` one pad.
fn quad_pads(n: usize, pitch: f64, centre: f64, len: f64, width: f64) -> Vec<PadDef> {
    let per_side = n / 4;
    let first = pitch * (per_side - 1) as f64 / 2.0;
    (0..n)
        .map(|i| {
            let along = first - pitch * (i % per_side) as f64;
            let num = (i + 1).to_string();
            match i / per_side {
                0 => smd(&num, -centre, along, len, width),
                1 => smd(&num, -along, -centre, width, len),
                2 => smd(&num, centre, -along, len, width),
                _ => smd(&num, along, centre, width, len),
            }
        })
        .collect()
}

/// Pins of one side of an MCU symbol: `list` holds pin numbers, `names` the names in pin order.
fn mcu_side<'a>(names: &[&'a str], numbers: &'a [String], list: &[usize]) -> Vec<P<'a>> {
    let mut side = vec![];
    for &n in list {
        let name = names[n - 1];
        let t = match name {
            "NRST" | "BOOT0" => PinType::Input,
            _ if name.starts_with('V') => PinType::PowerIn,
            _ => PinType::Bidirectional,
        };
        side.push((numbers[n - 1].as_str(), name, t));
    }
    side
}

/// Box symbol of an MCU from its pin names in pin order; `left` and `right` list pin numbers.
fn mcu_symbol(names: &[&str], left: &[usize], right: &[usize], half_w: f64) -> SymbolDef {
    let numbers: Vec<String> = (1..=names.len()).map(|n| n.to_string()).collect();
    let left = mcu_side(names, &numbers, left);
    let right = mcu_side(names, &numbers, right);
    box_symbol(&left, &right, half_w)
}

pub(super) fn parts() -> Vec<ComponentDef> {
    let mut v = regulators();
    v.extend(controllers());
    v.extend(usb_parts());
    v.extend(small_ics());
    v.extend(discretes());
    v.extend(passives());
    v.extend(timing_and_switch());
    v.extend(connectors());
    v.extend(mechanical());
    v
}

fn regulators() -> Vec<ComponentDef> {
    use PinType::*;
    let mut v = vec![];

    // SOT-223 fixed LDOs: 1 = GND, 2 and tab = VOUT, 3 = VIN.
    let ams = "Advanced Monolithic Systems";
    for (id, name, value, maker, mpn, ds, iout) in [
        (
            "AMS1117-5.0_SOT-223",
            "AMS1117-5.0 LDO regulator 5 V (SOT-223)",
            "AMS1117-5.0",
            ams,
            "AMS1117-5.0",
            None,
            1.0,
        ),
        (
            "LD1117S33_SOT-223",
            "LD1117S33 LDO regulator 3.3 V (SOT-223)",
            "LD1117S33",
            ST,
            "LD1117S33TR",
            Some(LD1117_DS),
            0.8,
        ),
    ] {
        let symbol = box_symbol(
            &[("3", "VIN", PowerIn), ("1", "GND", PowerIn)],
            &[("2", "VOUT", PowerOut)],
            5.08,
        );
        let src = ds.unwrap_or(UNVERIFIED);
        let mut c = build(
            Head {
                id,
                name,
                category: "Power",
                prefix: "U",
                value,
                basis: "pinout is the 1117 family SOT-223 assignment (1 GND, 2 and tab VOUT, \
                        3 VIN); land pattern generic SOT-223 (JEDEC TO-261 AA)",
            },
            symbol,
            sot223(),
            vec![
                datasheet_rating("input_voltage_max", 15.0, "V", src),
                unverified("output_current_max", iout, "A"),
                unverified("dropout_voltage", 1.3, "V"),
                unverified(
                    "output_voltage",
                    if id.contains("5.0") { 5.0 } else { 3.3 },
                    "V",
                ),
            ],
        );
        let with_tab = ["2", "4"].map(String::from).to_vec();
        c.pin_map.insert("2".into(), with_tab);
        v.push(made_by(c, maker, mpn, ds));
    }

    // SOT-23-5 fixed LDOs: 1 VIN, 2 GND, 3 EN, 4 NC, 5 VOUT.
    for (id, name, value, maker, mpn, ds, abs_max, iout) in [
        (
            "AP2112K-3.3_SOT-23-5",
            "AP2112K-3.3 LDO regulator 3.3 V 600 mA (SOT-23-5)",
            "AP2112K-3.3",
            DIODES,
            "AP2112K-3.3TRG1",
            Some(AP2112_DS),
            6.5,
            0.6,
        ),
        (
            "ME6211C33_SOT-23-5",
            "ME6211C33 LDO regulator 3.3 V 500 mA (SOT-23-5)",
            "ME6211C33",
            "Microne",
            "ME6211C33M5G-N",
            None,
            6.5,
            0.5,
        ),
    ] {
        let src = ds.unwrap_or(UNVERIFIED);
        let c = build(
            Head {
                id,
                name,
                category: "Power",
                prefix: "U",
                value,
                basis: "pinout 1 VIN, 2 GND, 3 EN, 4 NC, 5 VOUT; land pattern generic SOT-23-5 \
                        (JEDEC MO-178 AA)",
            },
            box_symbol(
                &[
                    ("1", "VIN", PowerIn),
                    ("3", "EN", Input),
                    ("2", "GND", PowerIn),
                ],
                &[("5", "VOUT", PowerOut), ("4", "NC", NoConnect)],
                5.08,
            ),
            sot23(5),
            vec![
                datasheet_rating("input_voltage_abs_max", abs_max, "V", src),
                unverified("output_current_max", iout, "A"),
                unverified("output_voltage", 3.3, "V"),
            ],
        );
        v.push(made_by(c, maker, mpn, ds));
    }

    // Buck converters in SOT-23-6 / TSOT-26. Pair with L_SMD_5x5 or larger.
    let c = build(
        Head {
            id: "TPS563200_SOT-23-6",
            name: "TPS563200 buck converter 17 V 3 A, adjustable (SOT-23-6)",
            category: "Power",
            prefix: "U",
            value: "TPS563200",
            basis: "pinout from the TI datasheet SLVSCB0E Table 5-1; land pattern generic \
                    SOT-23-6 (JEDEC MO-178 AB)",
        },
        box_symbol(
            &[
                ("3", "VIN", PowerIn),
                ("5", "EN", Input),
                ("1", "GND", PowerIn),
            ],
            &[
                ("2", "SW", Output),
                ("6", "VBST", Passive),
                ("4", "VFB", Input),
            ],
            5.08,
        ),
        sot23(6),
        vec![
            datasheet_rating("input_voltage_abs_max", 19.0, "V", TPS563200_DS),
            datasheet_rating("input_voltage_max", 17.0, "V", TPS563200_DS),
            datasheet_rating("output_current_max", 3.0, "A", TPS563200_DS),
            datasheet_rating("current_limit_max", 5.3, "A", TPS563200_DS),
            datasheet_rating("feedback_voltage", 0.765, "V", TPS563200_DS),
            datasheet_rating("switching_frequency", 650e3, "Hz", TPS563200_DS),
        ],
    );
    v.push(made_by(c, TI, "TPS563200DDCR", Some(TPS563200_DS)));
    let c = build(
        Head {
            id: "AP63203_TSOT-26",
            name: "AP63203 buck converter 32 V 2 A, fixed 3.3 V (TSOT-26 / SOT-23-6)",
            category: "Power",
            prefix: "U",
            value: "AP63203",
            basis: "pinout from the Diodes datasheet DS41326 pin table; FB connects straight to \
                    the 3.3 V output; land pattern generic SOT-23-6",
        },
        box_symbol(
            &[
                ("3", "VIN", PowerIn),
                ("2", "EN", Input),
                ("4", "GND", PowerIn),
            ],
            &[
                ("5", "SW", Output),
                ("6", "BST", Passive),
                ("1", "FB", Input),
            ],
            5.08,
        ),
        sot23(6),
        vec![
            datasheet_rating("input_voltage_abs_max", 35.0, "V", AP63203_DS),
            datasheet_rating("input_voltage_max", 32.0, "V", AP63203_DS),
            datasheet_rating("output_current_max", 2.0, "A", AP63203_DS),
            datasheet_rating("output_voltage", 3.3, "V", AP63203_DS),
            datasheet_rating("high_side_current_limit_max", 3.1, "A", AP63203_DS),
            datasheet_rating("switching_frequency", 1.1e6, "Hz", AP63203_DS),
        ],
    );
    v.push(made_by(c, DIODES, "AP63203WU-7", Some(AP63203_DS)));
    v
}

fn controllers() -> Vec<ComponentDef> {
    let mut v = vec![esp32_wroom_32e()];

    let names = [
        "VBAT",
        "PC13",
        "PC14/OSC32_IN",
        "PC15/OSC32_OUT",
        "PD0/OSC_IN",
        "PD1/OSC_OUT",
        "NRST",
        "VSSA",
        "VDDA",
        "PA0",
        "PA1",
        "PA2",
        "PA3",
        "PA4",
        "PA5",
        "PA6",
        "PA7",
        "PB0",
        "PB1",
        "PB2/BOOT1",
        "PB10",
        "PB11",
        "VSS",
        "VDD",
        "PB12",
        "PB13",
        "PB14",
        "PB15",
        "PA8",
        "PA9",
        "PA10",
        "PA11/USB_DM",
        "PA12/USB_DP",
        "PA13/SWDIO",
        "VSS",
        "VDD",
        "PA14/SWCLK",
        "PA15",
        "PB3/SWO",
        "PB4",
        "PB5",
        "PB6",
        "PB7",
        "BOOT0",
        "PB8",
        "PB9",
        "VSS",
        "VDD",
    ];
    let left = [
        7, 44, 5, 6, 2, 3, 4, 1, 9, 24, 36, 48, 8, 23, 35, 47, 45, 46, 21, 22, 25, 26, 27, 28,
    ];
    let right = [
        10, 11, 12, 13, 14, 15, 16, 17, 29, 30, 31, 32, 33, 34, 37, 38, 18, 19, 20, 39, 40, 41, 42,
        43,
    ];
    let c = build(
        Head {
            id: "STM32F103CB_LQFP-48",
            name: "STM32F103CB microcontroller, Cortex-M3 72 MHz 128 KB USB (LQFP-48)",
            category: "MCU",
            prefix: "U",
            value: "STM32F103CBT6",
            basis: "pinout from the ST datasheet DS5319 Fig. 8 (STM32F103C8 has the same one); \
                    land pattern for LQFP-48 7 x 7 mm, 0.5 mm pitch (JEDEC MS-026 BBC)",
        },
        mcu_symbol(&names, &left, &right, 12.7),
        footprint(
            "LQFP-48_7x7mm_P0.5mm",
            quad_pads(48, 0.5, 4.25, 1.2, 0.3),
            (5.1, 5.1),
            1.6,
        ),
        vec![
            datasheet_rating("supply_voltage_abs_max", 4.0, "V", STM32F103_DS),
            datasheet_rating("supply_voltage_min", 2.0, "V", STM32F103_DS),
            datasheet_rating("supply_voltage_max", 3.6, "V", STM32F103_DS),
        ],
    );
    v.push(made_by(c, ST, "STM32F103CBT6", Some(STM32F103_DS)));

    // Pin 33 is the exposed pad.
    let names = [
        "VDD",
        "PC14/OSC32_IN",
        "PC15/OSC32_OUT",
        "NRST",
        "VDDA/VREF+",
        "PA0/CK_IN",
        "PA1",
        "PA2",
        "PA3",
        "PA4",
        "PA5",
        "PA6",
        "PA7",
        "PB0",
        "PB1",
        "VSS",
        "VDD",
        "PA8",
        "PA9",
        "PA10",
        "PA11/USB_DM",
        "PA12/USB_DP",
        "PA13/SWDIO",
        "PA14/SWCLK",
        "PA15",
        "PB3/SWO",
        "PB4",
        "PB5",
        "PB6",
        "PB7",
        "PH3/BOOT0",
        "VSS",
        "VSS",
    ];
    let left = [
        4, 31, 2, 3, 1, 17, 5, 16, 32, 33, 14, 15, 26, 27, 28, 29, 30,
    ];
    let right = [6, 7, 8, 9, 10, 11, 12, 13, 18, 19, 20, 21, 22, 23, 24, 25];
    let mut pads = quad_pads(32, 0.5, 2.45, 0.8, 0.25);
    pads.push(smd("33", 0.0, 0.0, 3.45, 3.45));
    let c = build(
        Head {
            id: "STM32L432KC_QFN-32",
            name: "STM32L432KC microcontroller, Cortex-M4 80 MHz 256 KB USB (UFQFPN-32)",
            category: "MCU",
            prefix: "U",
            value: "STM32L432KCU6",
            basis: "pinout from the ST datasheet DS11451 Fig. 5; land pattern calculated from \
                    its 5 x 5 mm, 0.5 mm pitch package dimensions; pad 33 = exposed pad on VSS, \
                    drawn with full paste (window it for assembly)",
        },
        mcu_symbol(&names, &left, &right, 12.7),
        footprint("QFN-32-1EP_5x5mm_P0.5mm", pads, (3.1, 3.1), 0.6),
        vec![
            datasheet_rating("supply_voltage_abs_max", 4.0, "V", STM32L432_DS),
            datasheet_rating("supply_voltage_min", 1.71, "V", STM32L432_DS),
            datasheet_rating("supply_voltage_max", 3.6, "V", STM32L432_DS),
        ],
    );
    v.push(made_by(c, ST, "STM32L432KCU6", Some(STM32L432_DS)));
    v
}

/// Pads: 1-14 down the left, 15-24 along the bottom, 25-38 up the right, 39a-39i the centre
/// ground array. Origin is the module centre, antenna at +Y.
fn esp32_wroom_32e() -> ComponentDef {
    use PinType::*;
    let mut pads = vec![];
    for n in 1..=14 {
        let y = 5.26 - 1.27 * (n - 1) as f64;
        pads.push(smd(&n.to_string(), -8.75, y, 1.5, 0.9));
    }
    for n in 15..=24 {
        let x = -5.715 + 1.27 * (n - 15) as f64;
        pads.push(smd(&n.to_string(), x, -12.5, 0.9, 1.5));
    }
    for n in 25..=38 {
        let y = -11.25 + 1.27 * (n - 25) as f64;
        pads.push(smd(&n.to_string(), 8.75, y, 1.5, 0.9));
    }
    let mut gnd: Vec<String> = ["1", "15", "38"].map(String::from).to_vec();
    let grid = [-1.4, 0.0, 1.4];
    for (k, (x, y)) in grid.iter().flat_map(|y| grid.map(|x| (x, *y))).enumerate() {
        let num = format!("39{}", char::from(b'a' + k as u8));
        pads.push(smd(&num, x - 1.5, y - 2.46, 0.9, 0.9));
        gnd.push(num);
    }
    let left = [
        ("2", "3V3", PowerIn),
        ("3", "EN", Input),
        ("4", "SENSOR_VP/IO36", Input),
        ("5", "SENSOR_VN/IO39", Input),
        ("6", "IO34", Input),
        ("7", "IO35", Input),
        ("17", "NC", NoConnect),
        ("18", "NC", NoConnect),
        ("19", "NC", NoConnect),
        ("20", "NC", NoConnect),
        ("21", "NC", NoConnect),
        ("22", "NC", NoConnect),
        ("32", "NC", NoConnect),
        ("1", "GND", PowerIn),
    ];
    let right = [
        ("25", "IO0", Bidirectional),
        ("35", "TXD0", Bidirectional),
        ("34", "RXD0", Bidirectional),
        ("24", "IO2", Bidirectional),
        ("26", "IO4", Bidirectional),
        ("29", "IO5", Bidirectional),
        ("14", "IO12", Bidirectional),
        ("16", "IO13", Bidirectional),
        ("13", "IO14", Bidirectional),
        ("23", "IO15", Bidirectional),
        ("27", "IO16", Bidirectional),
        ("28", "IO17", Bidirectional),
        ("30", "IO18", Bidirectional),
        ("31", "IO19", Bidirectional),
        ("33", "IO21", Bidirectional),
        ("36", "IO22", Bidirectional),
        ("37", "IO23", Bidirectional),
        ("10", "IO25", Bidirectional),
        ("11", "IO26", Bidirectional),
        ("12", "IO27", Bidirectional),
        ("8", "IO32", Bidirectional),
        ("9", "IO33", Bidirectional),
    ];
    let mut c = build(
        Head {
            id: "ESP32-WROOM-32E",
            name: "ESP32-WROOM-32E Wi-Fi/Bluetooth module 4 MB (PCB antenna)",
            category: "MCU",
            prefix: "U",
            value: "ESP32-WROOM-32E",
            basis: "pinout from the Espressif datasheet v2.1 Table 3, land pattern from the \
                    dimensions of its Fig. 13; the antenna is the top 6.2 mm of the module (+Y): \
                    keep copper, tracks and parts off every layer under it (not modelled as a \
                    keep-out here)",
        },
        box_symbol(&left, &right, 12.7),
        footprint("ESP32-WROOM-32E", pads, (9.75, 13.5), 3.25),
        vec![
            datasheet_rating("supply_voltage_min", 3.0, "V", WROOM_32E_DS),
            datasheet_rating("supply_voltage_max", 3.6, "V", WROOM_32E_DS),
        ],
    );
    c.pin_map.insert("1".into(), gnd);
    c.model3d = model("#c8c8c8");
    made_by(
        c,
        "Espressif Systems",
        "ESP32-WROOM-32E-N4",
        Some(WROOM_32E_DS),
    )
}

fn usb_parts() -> Vec<ComponentDef> {
    use PinType::*;
    let mut v = vec![usb_c_receptacle()];

    let c = build(
        Head {
            id: "USBLC6-2SC6_SOT-23-6",
            name: "USBLC6-2 USB ESD protection array, 2 lines plus VBUS (SOT-23-6)",
            category: "Protection",
            prefix: "U",
            value: "USBLC6-2SC6",
            basis: "pinout from the ST datasheet DS4260 (1 and 6 = I/O1, 3 and 4 = I/O2, 2 GND, \
                    5 VBUS); land pattern generic SOT-23-6",
        },
        box_symbol(
            &[
                ("1", "I/O1", Passive),
                ("2", "GND", PowerIn),
                ("3", "I/O2", Passive),
            ],
            &[
                ("6", "I/O1", Passive),
                ("5", "VBUS", Passive),
                ("4", "I/O2", Passive),
            ],
            5.08,
        ),
        sot23(6),
        vec![unverified("reverse_standoff_voltage", 5.25, "V")],
    );
    v.push(made_by(c, ST, "USBLC6-2SC6", Some(USBLC6_DS)));

    let c = build(
        Head {
            id: "CH340C_SOP-16",
            name: "CH340C USB to UART bridge, internal oscillator (SOP-16)",
            category: "Interface",
            prefix: "U",
            value: "CH340C",
            basis: "pinout from the WCH CH340 datasheet; pin 8 is a no-connect, or OUT# on \
                    later batches, and is left open here; V3 needs 100 nF to GND at VCC = 5 V \
                    and joins VCC at 3.3 V; land pattern generic SOP-16 (JEDEC MS-012 AC)",
        },
        box_symbol(
            &[
                ("16", "VCC", PowerIn),
                ("4", "V3", Passive),
                ("5", "UD+", Bidirectional),
                ("6", "UD-", Bidirectional),
                ("7", "NC", NoConnect),
                ("8", "NC", NoConnect),
                ("15", "R232", Input),
                ("1", "GND", PowerIn),
            ],
            &[
                ("2", "TXD", Output),
                ("3", "RXD", Input),
                ("13", "DTR#", Output),
                ("14", "RTS#", Output),
                ("9", "CTS#", Input),
                ("10", "DSR#", Input),
                ("11", "RI#", Input),
                ("12", "DCD#", Input),
            ],
            7.62,
        ),
        sop16(),
        vec![
            datasheet_rating("supply_voltage_abs_max", 6.0, "V", CH340_DS),
            datasheet_rating("supply_voltage_max", 5.3, "V", CH340_DS),
        ],
    );
    v.push(made_by(c, "WCH", "CH340C", Some(CH340_DS)));
    v
}

/// 16-contact USB 2.0 Type-C receptacle. Contacts that sit side by side (A1/B12, A4/B9, B4/A9,
/// B1/A12) share one 0.6 mm pad named after both. Contacts at +Y, mating face at -Y.
fn usb_c_receptacle() -> ComponentDef {
    use PinType::Passive;
    let mut pads = vec![];
    for (n, x, w) in [
        ("A1B12", -3.25, 0.6),
        ("A4B9", -2.45, 0.6),
        ("B8", -1.75, 0.3),
        ("A5", -1.25, 0.3),
        ("B7", -0.75, 0.3),
        ("A6", -0.25, 0.3),
        ("A7", 0.25, 0.3),
        ("B6", 0.75, 0.3),
        ("A8", 1.25, 0.3),
        ("B5", 1.75, 0.3),
        ("B4A9", 2.45, 0.6),
        ("B1A12", 3.25, 0.6),
    ] {
        pads.push(smd(n, x, 3.625, w, 1.45));
    }
    // Shell tabs: 0.6 x 1.7 mm (rear) and 0.6 x 1.2 mm (front) plated slots. The copper is
    // 0.1 mm larger than HRO's land for a 0.25 mm ring, which common fabricators ask for.
    for (n, x, y, h, length) in [
        ("SH1", -4.32, 2.71, 2.2, 1.7),
        ("SH2", 4.32, 2.71, 2.2, 1.7),
        ("SH3", -4.32, -1.47, 1.7, 1.2),
        ("SH4", 4.32, -1.47, 1.7, 1.2),
    ] {
        let mut p = tht(n, x, y, 1.1, 0.6, false);
        p.shape = PadShape::Oval;
        p.size_y = mm(h);
        p.slot = Some(Slot {
            length: mm(length),
            axis: SlotAxis::Y,
        });
        pads.push(p);
    }
    // Locating pegs: 0.65 mm non-plated holes.
    for (n, x) in [("MP1", -2.89), ("MP2", 2.89)] {
        let mut p = tht(n, x, 2.18, 0.65, 0.65, false);
        p.plated = false;
        pads.push(p);
    }
    let basis = "contact order from the USB Type-C specification; land pattern from HRO's \
                 published TYPE-C-31-M-12 dimensions, not compared with the drawing; shell \
                 pads 0.1 mm larger for a 0.25 mm annular ring";
    let mut c = build(
        Head {
            id: "USB_C_Receptacle_USB2.0_16P",
            name: "USB-C receptacle, USB 2.0, 16-pin SMD (USB Type-C connector)",
            category: "Connector",
            prefix: "J",
            value: "USB_C_USB2.0",
            basis,
        },
        box_symbol(
            &[],
            &[
                ("A4", "VBUS", Passive),
                ("A5", "CC1", Passive),
                ("B5", "CC2", Passive),
                ("A6", "D+", Passive),
                ("B6", "D+", Passive),
                ("A7", "D-", Passive),
                ("B7", "D-", Passive),
                ("A8", "SBU1", Passive),
                ("B8", "SBU2", Passive),
                ("A1", "GND", Passive),
                ("S1", "SHIELD", Passive),
            ],
            7.62,
        ),
        footprint("USB_C_Receptacle_16P_TopMount", pads, (5.07, 4.6), 3.3),
        vec![
            unverified("current", 3.0, "A"),
            unverified("voltage", 20.0, "V"),
        ],
    );
    for (pin, on) in [
        ("A4", vec!["A4B9", "B4A9"]),
        ("A1", vec!["A1B12", "B1A12"]),
        ("S1", vec!["SH1", "SH2", "SH3", "SH4"]),
    ] {
        let on: Vec<String> = on.into_iter().map(String::from).collect();
        c.pin_map.insert(pin.into(), on);
    }
    c.model3d = model("#c0c0c0");
    made_by(c, "Korean Hroparts Elec", "TYPE-C-31-M-12", None)
}

fn small_ics() -> Vec<ComponentDef> {
    use PinType::*;
    let mut v = vec![];

    let c = build(
        Head {
            id: "AT24C256C_SOIC-8",
            name: "AT24C256C I2C EEPROM 256 Kbit (SOIC-8)",
            category: "Memory",
            prefix: "U",
            value: "AT24C256C",
            basis: "pinout from the Microchip datasheet DS20006270A Table 2-1; land pattern \
                    generic MS-012",
        },
        box_symbol(
            &[
                ("8", "VCC", PowerIn),
                ("1", "A0", Input),
                ("2", "A1", Input),
                ("3", "A2", Input),
                ("4", "GND", PowerIn),
            ],
            &[
                ("5", "SDA", Bidirectional),
                ("6", "SCL", Input),
                ("7", "WP", Input),
            ],
            5.08,
        ),
        soic8(),
        vec![unverified("supply_voltage_max", 5.5, "V")],
    );
    v.push(made_by(
        c,
        MICROCHIP,
        "AT24C256C-SSHL-T",
        Some(AT24C256C_DS),
    ));

    // Single op-amps in SOT-23-5: the two common pinouts differ, so each part has its own.
    let c = build(
        Head {
            id: "MCP6001_SOT-23-5",
            name: "MCP6001 op-amp, single, rail-to-rail 1 MHz (SOT-23-5)",
            category: "Amplifier",
            prefix: "U",
            value: "MCP6001",
            basis: "pinout from the Microchip datasheet DS20001733L (1 VOUT, 2 VSS, 3 VIN+, \
                    4 VIN-, 5 VDD; the 1R and 1U variants differ); land pattern generic SOT-23-5",
        },
        box_symbol(
            &[
                ("5", "VDD", PowerIn),
                ("3", "VIN+", Input),
                ("4", "VIN-", Input),
                ("2", "VSS", PowerIn),
            ],
            &[("1", "VOUT", Output)],
            5.08,
        ),
        sot23(5),
        vec![
            datasheet_rating("supply_voltage_abs_max", 7.0, "V", MCP6001_DS),
            unverified("supply_voltage_max", 6.0, "V"),
        ],
    );
    v.push(made_by(c, MICROCHIP, "MCP6001T-I/OT", Some(MCP6001_DS)));
    let c = build(
        Head {
            id: "LMV321_SOT-23-5",
            name: "LMV321 op-amp, single, low voltage (SOT-23-5)",
            category: "Amplifier",
            prefix: "U",
            value: "LMV321",
            basis: "pinout from the TI LMV321 datasheet Table 5-2 (1 IN+, 2 GND, 3 IN-, 4 OUT, \
                    5 VCC); land pattern generic SOT-23-5",
        },
        box_symbol(
            &[
                ("5", "VCC", PowerIn),
                ("1", "IN+", Input),
                ("3", "IN-", Input),
                ("2", "GND", PowerIn),
            ],
            &[("4", "OUT", Output)],
            5.08,
        ),
        sot23(5),
        vec![
            datasheet_rating("supply_voltage_abs_max", 5.5, "V", LMV321_DS),
            unverified("supply_voltage_min", 2.7, "V"),
        ],
    );
    v.push(made_by(c, TI, "LMV321IDBVR", Some(LMV321_DS)));

    // Dual op-amps in SOIC-8 share one pinout.
    for (id, name, value, maker, mpn, ds, supply_max) in [
        (
            "LM358_SOIC-8",
            "LM358 op-amp, dual, 30 V (SOIC-8)",
            "LM358",
            TI,
            "LM358DR",
            LM358_DS,
            30.0,
        ),
        (
            "MCP6002_SOIC-8",
            "MCP6002 op-amp, dual, rail-to-rail 1 MHz (SOIC-8)",
            "MCP6002",
            MICROCHIP,
            "MCP6002-I/SN",
            MCP6001_DS,
            6.0,
        ),
    ] {
        let c = build(
            Head {
                id,
                name,
                category: "Amplifier",
                prefix: "U",
                value,
                basis: "pinout is the standard dual op-amp SOIC-8 assignment given in the \
                        manufacturer's datasheet; land pattern generic MS-012",
            },
            box_symbol(
                &[
                    ("8", "V+", PowerIn),
                    ("3", "IN1+", Input),
                    ("2", "IN1-", Input),
                    ("5", "IN2+", Input),
                    ("6", "IN2-", Input),
                    ("4", "V-", PowerIn),
                ],
                &[("1", "OUT1", Output), ("7", "OUT2", Output)],
                5.08,
            ),
            soic8(),
            vec![unverified("supply_voltage_max", supply_max, "V")],
        );
        v.push(made_by(c, maker, mpn, Some(ds)));
    }
    v
}

/// Zener / unidirectional TVS: cathode (pin 1) on the left, bar with bent ends.
pub(super) fn zener() -> Vec<Graphic> {
    vec![
        polygon(&[(1.0, 1.0), (1.0, -1.0), (-1.0, 0.0)], true),
        polyline(&[(-1.4, 1.3), (-1.0, 1.0), (-1.0, -1.0), (-0.6, -1.3)]),
    ]
}

fn discretes() -> Vec<ComponentDef> {
    let mut v = vec![];

    // (id, name, kind drawn, pin names, maker, MPN, datasheet, voltage, current).
    type Sot23<'a> = (
        &'a str,
        &'a str,
        &'a str,
        [&'a str; 3],
        &'a str,
        &'a str,
        Option<&'a str>,
        f64,
        f64,
    );
    let gsd = ["G", "S", "D"];
    let bec = ["B", "E", "C"];
    let transistors: [Sot23; 5] = [
        (
            "2N7002_SOT-23",
            "2N7002 N-channel MOSFET 60 V 115 mA (SOT-23)",
            "NMOS",
            gsd,
            ONSEMI,
            "2N7002",
            None,
            60.0,
            0.115,
        ),
        (
            "AO3400A_SOT-23",
            "AO3400A N-channel MOSFET 30 V 5.7 A (SOT-23)",
            "NMOS",
            gsd,
            AOS,
            "AO3400A",
            Some(AO3400A_DS),
            30.0,
            5.7,
        ),
        (
            "AO3401A_SOT-23",
            "AO3401A P-channel MOSFET -30 V -4 A (SOT-23)",
            "PMOS",
            gsd,
            AOS,
            "AO3401A",
            Some(AO3401A_DS),
            30.0,
            4.0,
        ),
        (
            "MMBT3904_SOT-23",
            "MMBT3904 NPN transistor 40 V 200 mA (SOT-23)",
            "NPN",
            bec,
            ONSEMI,
            "MMBT3904LT1G",
            None,
            40.0,
            0.2,
        ),
        (
            "MMBT3906_SOT-23",
            "MMBT3906 PNP transistor 40 V 200 mA (SOT-23)",
            "PNP",
            bec,
            ONSEMI,
            "MMBT3906LT1G",
            None,
            40.0,
            0.2,
        ),
    ];
    for (id, name, kind, pins, maker, mpn, ds, volts, amps) in transistors {
        let (volt_name, amp_name) = if pins == gsd {
            ("vds_max", "drain_current_max")
        } else {
            ("vce_max", "collector_current_max")
        };
        let src = ds.unwrap_or(UNVERIFIED);
        let mut c = sot23_transistor(
            id,
            name,
            kind,
            pins,
            vec![
                datasheet_rating(volt_name, volts, "V", src),
                datasheet_rating(amp_name, amps, "A", src),
            ],
        );
        // The drawing follows the kind; the value then names the part.
        draw_symbol(&mut c);
        c.default_value = mpn.into();
        c.provenance = provenance(&format!(
            "pinout 1 {}, 2 {}, 3 {}; ratings are magnitudes; land pattern generic SOT-23 \
             (JEDEC TO-236 AB)",
            pins[0], pins[1], pins[2]
        ));
        v.push(made_by(c, maker, mpn, ds));
    }

    // Diodes: pin 1 = cathode (band), pin 2 = anode. `sma` picks the package.
    type DiodePart<'a> = (
        &'a str,
        &'a str,
        &'a str,
        bool,
        &'a str,
        &'a str,
        Vec<Rating>,
    );
    let diodes: [DiodePart; 7] = [
        (
            "1N4148W_SOD-123",
            "1N4148W switching diode 75 V 150 mA (SOD-123)",
            "Diode",
            false,
            DIODES,
            "1N4148W-7-F",
            vec![
                unverified("reverse_voltage_max", 75.0, "V"),
                unverified("forward_current_max", 0.15, "A"),
            ],
        ),
        (
            "1N5819HW_SOD-123",
            "1N5819HW Schottky diode 40 V 1 A (SOD-123)",
            "Schottky",
            false,
            DIODES,
            "1N5819HW-7-F",
            vec![
                unverified("reverse_voltage_max", 40.0, "V"),
                unverified("forward_current_max", 1.0, "A"),
            ],
        ),
        (
            "SS14_SMA",
            "SS14 Schottky diode 40 V 1 A (SMA)",
            "Schottky",
            true,
            ONSEMI,
            "SS14",
            vec![
                unverified("reverse_voltage_max", 40.0, "V"),
                unverified("forward_current_max", 1.0, "A"),
            ],
        ),
        (
            "B340A_SMA",
            "B340A Schottky diode 40 V 3 A (SMA)",
            "Schottky",
            true,
            DIODES,
            "B340A-13-F",
            vec![
                unverified("reverse_voltage_max", 40.0, "V"),
                unverified("forward_current_max", 3.0, "A"),
            ],
        ),
        (
            "BZT52C5V1_SOD-123",
            "BZT52C5V1 Zener diode 5.1 V (SOD-123)",
            "Zener",
            false,
            DIODES,
            "BZT52C5V1-7-F",
            vec![unverified("zener_voltage", 5.1, "V")],
        ),
        (
            "SMAJ5.0A_SMA",
            "SMAJ5.0A TVS diode 5 V unidirectional 400 W (SMA)",
            "Zener",
            true,
            "Littelfuse",
            "SMAJ5.0A",
            vec![
                unverified("reverse_standoff_voltage", 5.0, "V"),
                unverified("clamping_voltage_max", 9.2, "V"),
            ],
        ),
        (
            "SMAJ24A_SMA",
            "SMAJ24A TVS diode 24 V unidirectional 400 W (SMA)",
            "Zener",
            true,
            "Littelfuse",
            "SMAJ24A",
            vec![
                unverified("reverse_standoff_voltage", 24.0, "V"),
                unverified("clamping_voltage_max", 38.9, "V"),
            ],
        ),
    ];
    for (id, name, kind, sma, maker, mpn, ratings) in diodes {
        let (w, h, half, court, height) = if sma {
            (2.2, 1.8, 2.05, (3.4, 1.55), 2.3)
        } else {
            (0.9, 1.2, 1.65, (2.35, 0.95), 1.2)
        };
        let mut c = two_pin(
            id,
            name,
            "Diode",
            "D",
            mpn,
            ("K", "A"),
            w,
            h,
            half,
            court,
            height,
            ("box", "#1a1a1a"),
            ratings,
        );
        let drawing = match kind {
            "Zener" => zener(),
            _ => diode(kind),
        };
        two_terminal(&mut c.symbol, drawing, 1.0);
        let land = if sma { "D_SMA" } else { "D_SOD-123" };
        c.footprint.name = land.into();
        c.provenance = provenance(
            "pin 1 = cathode (band); land pattern generic for the package (JEDEC DO-214AC or \
             SOD-123)",
        );
        v.push(made_by(c, maker, mpn, None));
    }

    v.push(led("0402"));
    v.push(led("1206"));
    v
}

fn passives() -> Vec<ComponentDef> {
    let mut v = vec![];

    // Ferrite beads on the generic chip lands. The value is the impedance at 100 MHz.
    // (id, size, value, impedance, current, identity)
    type Bead<'a> = (&'a str, &'a str, &'a str, f64, f64, Option<&'a str>);
    let beads: [Bead; 5] = [
        ("FB_0402", "0402", "600R@100MHz", 600.0, 0.3, None),
        ("FB_0603", "0603", "600R@100MHz", 600.0, 0.5, None),
        ("FB_0805", "0805", "220R@100MHz", 220.0, 2.0, None),
        (
            "BLM18AG601SN1_0603",
            "0603",
            "600R@100MHz",
            600.0,
            0.5,
            Some("BLM18AG601SN1D"),
        ),
        (
            "BLM21PG221SN1_0805",
            "0805",
            "220R@100MHz",
            220.0,
            2.0,
            Some("BLM21PG221SN1D"),
        ),
    ];
    for (id, size, value, ohms, amps, mpn) in beads {
        let i = chip_size(size);
        let (_, w, h, half, court) = CHIP_SIZES[i];
        let mut c = two_pin(
            id,
            &format!("Ferrite bead {size}, {value}"),
            "Ferrite bead",
            "FB",
            value,
            ("~", "~"),
            w,
            h,
            half,
            court,
            [0.5, 0.8, 0.85, 1.1, 1.1][i],
            ("box", "#4a4a4a"),
            vec![
                unverified("impedance_100mhz", ohms, "ohm"),
                unverified("current", amps, "A"),
            ],
        );
        let drawing = vec![
            rect((-2.0, -0.8), (2.0, 0.8), LineStyle::Solid),
            line((-1.0, -0.8), (0.0, 0.8)),
            line((0.0, -0.8), (1.0, 0.8)),
        ];
        two_terminal(&mut c.symbol, drawing, 2.0);
        c.provenance = provenance("generic chip land pattern (IPC-7351 nominal, approximate)");
        v.push(match mpn {
            Some(m) => made_by(c, "Murata", m, None),
            None => c,
        });
    }

    // Generic shielded square power inductors. Real terminals differ between series, so the
    // land is calculated: terminals 0.3 of the body long and 0.9 wide, 0.2 mm toe.
    // (body mm, height, value, current)
    for (size, height, value, amps) in [
        (3.0, 1.5, "2.2u", 1.2),
        (4.0, 2.0, "4.7u", 1.8),
        (5.0, 2.5, "4.7u", 2.5),
        (6.0, 4.5, "10u", 3.0),
        (8.0, 4.5, "10u", 4.0),
        (10.0, 5.0, "22u", 5.0),
    ] {
        let len = 0.3 * size + 0.2;
        let mut c = two_pin(
            &format!("L_SMD_{size}x{size}"),
            &format!("Power inductor SMD {size} x {size} mm, shielded, generic"),
            "Inductor",
            "L",
            value,
            ("~", "~"),
            len,
            0.9 * size,
            size / 2.0 + 0.2 - len / 2.0,
            (size / 2.0 + 0.45, size / 2.0 + 0.25),
            height,
            ("box", "#3a3a3a"),
            vec![
                unverified("current", amps, "A"),
                unverified("saturation_current", amps, "A"),
            ],
        );
        c.provenance = provenance(
            "land pattern calculated for a generic part of this body size; replace it with the \
             chosen series' own land pattern, and check saturation current against the \
             regulator's peak current",
        );
        v.push(c);
    }

    // SMD aluminium electrolytics, lands from the Panasonic table as for the parts above.
    // (id, name, value, pad length, pad width, half pitch, base mm, height, volts)
    for (id, name, value, pad, half, base, height, volts) in [
        (
            "CP_Elec_4x5.4",
            "Electrolytic capacitor SMD 4 x 5.4 mm (case B)",
            "10u",
            (2.6, 1.6),
            1.8,
            4.3,
            5.8,
            16.0,
        ),
        (
            "CP_Elec_5x5.4",
            "Electrolytic capacitor SMD 5 x 5.4 mm (case C)",
            "22u",
            (2.8, 1.6),
            2.15,
            5.3,
            5.8,
            16.0,
        ),
        (
            "CP_Elec_6.3x7.7",
            "Electrolytic capacitor SMD 6.3 x 7.7 mm (case D8)",
            "100u",
            (3.2, 1.6),
            2.5,
            6.6,
            8.0,
            25.0,
        ),
        (
            "CP_Elec_10x10.2",
            "Electrolytic capacitor SMD 10 x 10.2 mm (case G)",
            "220u",
            (4.1, 2.0),
            4.35,
            10.3,
            10.5,
            35.0,
        ),
    ] {
        let mut c = two_pin(
            id,
            name,
            "Capacitor",
            "C",
            value,
            ("+", "-"),
            pad.0,
            pad.1,
            half,
            (half + pad.0 / 2.0 + 0.25, base / 2.0 + 0.25),
            height,
            ("cylinder", "#303060"),
            vec![unverified("voltage", volts, "V")],
        );
        c.provenance = provenance(&format!(
            "land pattern from the dimensions of the Panasonic SMD aluminium electrolytic land \
             table ({PANASONIC_SMD_ECAP_LAND}); pad 1 = + is an EAK convention, the can's band \
             marks the - side"
        ));
        v.push(c);
    }

    // Molded tantalum, EIA case sizes. Pin 1 = + (the marked end).
    // (case, EIA, value, volts, pad length, pad width, half pitch, courtyard, height)
    for (case, eia, value, volts, pad, half, court, height) in [
        (
            "A",
            "3216-18",
            "10u",
            10.0,
            (1.6, 1.4),
            1.5,
            (2.55, 1.05),
            1.8,
        ),
        (
            "B",
            "3528-21",
            "22u",
            10.0,
            (1.6, 2.4),
            1.6,
            (2.65, 1.65),
            2.1,
        ),
        (
            "C",
            "6032-28",
            "47u",
            16.0,
            (2.2, 2.4),
            2.7,
            (4.05, 1.85),
            2.8,
        ),
        (
            "D",
            "7343-31",
            "100u",
            16.0,
            (2.2, 2.6),
            3.35,
            (4.7, 2.4),
            3.1,
        ),
    ] {
        let mut c = two_pin(
            &format!("CP_Tantalum_{case}_{eia}"),
            &format!("Tantalum capacitor SMD case {case} (EIA {eia})"),
            "Capacitor",
            "C",
            value,
            ("+", "-"),
            pad.0,
            pad.1,
            half,
            court,
            height,
            ("box", "#c8a030"),
            vec![unverified("voltage", volts, "V")],
        );
        c.provenance = provenance(
            "land pattern calculated from the EIA case dimensions; pin 1 = + is the end with the \
             polarity bar; derate the voltage",
        );
        v.push(c);
    }
    v
}

fn timing_and_switch() -> Vec<ComponentDef> {
    let mut v = vec![];
    // (id, name, value, pad, half pitch, courtyard, height, load capacitance)
    for (id, name, value, pad, half, court, height, load) in [
        (
            "XTAL_HC-49S_SMD",
            "Crystal HC-49S SMD, 2-pad",
            "16MHz",
            (4.5, 2.0),
            4.25,
            (6.75, 2.6),
            4.3,
            20e-12,
        ),
        (
            "XTAL_32K768_3215",
            "Crystal 32.768 kHz, 3.2 x 1.5 mm, 2-pad (RTC)",
            "32.768kHz",
            (1.0, 1.8),
            1.25,
            (2.0, 1.15),
            0.9,
            12.5e-12,
        ),
    ] {
        let mut c = two_pin(
            id,
            name,
            "Crystal",
            "Y",
            value,
            ("1", "2"),
            pad.0,
            pad.1,
            half,
            court,
            height,
            ("box", "#c0c0c0"),
            vec![unverified("load_capacitance", load, "F")],
        );
        c.provenance = provenance("generic land for the body size, check the chosen part");
        v.push(c);
    }

    let mut c = two_pin(
        "SW_Tactile_6x6_SMD",
        "Tactile switch 6x6 mm (SMD)",
        "Switch",
        "SW",
        "SW_Push",
        ("1", "2"),
        1.0,
        1.0,
        1.0,
        (5.0, 3.25),
        4.3,
        ("box", "#303030"),
        vec![
            unverified("voltage_max", 12.0, "V"),
            unverified("current_max", 0.05, "A"),
        ],
    );
    c.footprint.pads = vec![
        smd("1", -3.98, 2.25, 1.55, 1.3),
        smd("2", 3.98, 2.25, 1.55, 1.3),
        smd("3", -3.98, -2.25, 1.55, 1.3),
        smd("4", 3.98, -2.25, 1.55, 1.3),
    ];
    for (pin, on) in [("1", ["1", "2"]), ("2", ["3", "4"])] {
        let on = on.map(String::from).to_vec();
        c.pin_map.insert(pin.into(), on);
    }
    c.provenance = provenance(
        "gull-wing 6 x 6 mm tactile switch of the C&K PTS645 class; the two pads of a row are \
         joined inside the switch, check the chosen part",
    );
    v.push(made_by(c, "C&K", "PTS645SM43SMTR92 LFS", None));
    v
}

/// Dual-row 2.54 mm pin header: odd pins left, even pins right, pin 1 square at the top left.
fn header_2xn(n: usize) -> ComponentDef {
    let pad_top = 1.27 * (n - 1) as f64;
    let pin_top = 2.54 * (n / 2) as f64;
    let mut pins = vec![];
    let mut pads = vec![];
    for i in 1..=2 * n {
        let row = ((i - 1) / 2) as f64;
        let side = if i % 2 == 1 { -1.0 } else { 1.0 };
        let num = i.to_string();
        pins.push(pin(
            &num,
            &format!("P{i}"),
            PinType::Passive,
            side * 7.62,
            pin_top - 2.54 * row,
        ));
        pads.push(tht(
            &num,
            side * 1.27,
            pad_top - 2.54 * row,
            1.7,
            1.0,
            i == 1,
        ));
    }
    let mut c = build(
        Head {
            id: &format!("CONN_2x{n:02}_P2.54"),
            name: &format!("Pin header 2x{n:02} 2.54 mm"),
            category: "Connector",
            prefix: "J",
            value: &format!("CONN_2x{n:02}"),
            basis: "generic 0.64 mm square-post header on a 2.54 mm grid",
        },
        SymbolDef {
            graphics: Vec::new(),
            pins,
            body_half_w: mm(5.08),
            body_half_h: mm(pin_top + 2.54),
        },
        footprint(
            &format!("PinHeader_2x{n:02}_P2.54mm"),
            pads,
            (2.87, pad_top + 1.52),
            8.5,
        ),
        vec![unverified("current", 3.0, "A")],
    );
    c.model3d.kind = "header".into();
    c
}

fn connectors() -> Vec<ComponentDef> {
    use PinType::{NoConnect, Passive};
    let mut v: Vec<ComponentDef> = [2, 3, 4, 5, 8, 10, 20].map(header_2xn).to_vec();

    // Vertical through-hole JST PH: 2.0 mm pitch, body 4.5 mm deep, holes 1.7 mm from its rear.
    for n in 2..=4_usize {
        let mut c = header_1xn(n);
        c.id = format!("JST_PH_1x{n:02}_P2.00_THT");
        c.name = format!("JST PH connector 1x{n:02} 2.0 mm, vertical (battery / wire-to-board)");
        c.default_value = format!("JST_PH_{n}");
        let pads = (1..=n)
            .map(|i| {
                let x = 2.0 * (i as f64 - (n + 1) as f64 / 2.0);
                let mut p = tht(&i.to_string(), x, 0.55, 1.25, 0.75, i == 1);
                p.size_y = mm(1.75);
                if i > 1 {
                    p.shape = PadShape::Oval;
                }
                p
            })
            .collect();
        c.footprint = footprint(
            &format!("JST_PH_B{n}B-PH-K_1x{n:02}_P2.00mm_Vertical"),
            pads,
            (n as f64 + 1.2, 2.5),
            6.0,
        );
        c.ratings = vec![
            datasheet_rating("current", 2.0, "A", JST_PH_DS),
            datasheet_rating("voltage", 100.0, "V", JST_PH_DS),
        ];
        c.model3d = model("#f0ead8");
        c.provenance = provenance(
            "pitch, body depth and ratings from the JST PH catalogue page; hole and pad sizes \
             are EAK practice; which pin is battery + is not standardised, check the cable",
        );
        let mpn = format!("B{n}B-PH-K-S(LF)(SN)");
        v.push(made_by(c, "JST", &mpn, Some(JST_PH_DS)));
    }

    let mut c = header_1xn(3);
    c.id = "TERM_1x03_P5.08".into();
    c.name = "Screw terminal 3-pin 5.08 mm (Phoenix MKDS 1,5/ 3-5,08)".into();
    c.default_value = "MKDS 1,5/ 3-5,08".into();
    c.footprint = footprint(
        "TerminalBlock_Phoenix_MKDS-1,5-3-5.08",
        vec![
            tht("1", -5.08, -0.3, 2.4, 1.3, true),
            tht("2", 0.0, -0.3, 2.4, 1.3, false),
            tht("3", 5.08, -0.3, 2.4, 1.3, false),
        ],
        (7.87, 5.15),
        13.8,
    );
    c.ratings = vec![
        unverified("current", 15.0, "A"),
        unverified("voltage", 300.0, "V"),
    ];
    c.model3d = model("#2f8f3f");
    c.provenance = provenance(
        "3-pole version of TERM_1x02_P5.08 (same drill, pitch and body depth); pad diameter is \
         EAK practice",
    );
    v.push(made_by(c, "Phoenix Contact", "1715734", None));

    let pads = (1..=10)
        .map(|i| {
            let x = if i % 2 == 1 { -2.035 } else { 2.035 };
            let y = 2.54 - 1.27 * ((i - 1) / 2) as f64;
            smd(&i.to_string(), x, y, 2.79, 0.74)
        })
        .collect();
    let mut c = build(
        Head {
            id: "SWD_2x05_P1.27_SMD",
            name: "SWD debug header 2x05 1.27 mm, ARM Cortex 10-pin (SMD)",
            category: "Connector",
            prefix: "J",
            value: "SWD",
            basis: "pin functions are the ARM Cortex debug 10-pin assignment; land pattern for \
                    the Samtec FTSH-105 DV class (1.27 mm pitch), not compared with the drawing; \
                    pin 7 is the key position",
        },
        box_symbol(
            &[
                ("1", "VTREF", Passive),
                ("3", "GND", Passive),
                ("5", "GND", Passive),
                ("7", "KEY", NoConnect),
                ("9", "GNDDETECT", Passive),
            ],
            &[
                ("2", "SWDIO/TMS", Passive),
                ("4", "SWCLK/TCK", Passive),
                ("6", "SWO/TDO", Passive),
                ("8", "TDI", Passive),
                ("10", "NRESET", Passive),
            ],
            12.7,
        ),
        footprint("PinHeader_2x05_P1.27mm_SMD", pads, (3.7, 3.45), 5.0),
        vec![],
    );
    c.model3d.kind = "header".into();
    v.push(made_by(c, "Samtec", "FTSH-105-01-L-DV-K", None));
    v
}

/// One-pin part: `radius` circle at the origin, the pin below it, its texts hidden.
fn one_pin_symbol(name: &str, t: PinType, radius: f64, mut extra: Vec<Graphic>) -> SymbolDef {
    let mut p = pin("1", name, t, 0.0, -radius - 2.54);
    reach(&mut p, (0.0, -radius));
    p.name_visible = false;
    p.number_visible = false;
    extra.insert(0, circle((0.0, 0.0), radius));
    SymbolDef {
        graphics: extra,
        pins: vec![p],
        body_half_w: mm(radius),
        body_half_h: mm(radius),
    }
}

/// Round copper pad that should get no solder paste.
fn bare_pad(d: f64) -> PadDef {
    let mut p = smd("1", 0.0, 0.0, d, d);
    p.shape = PadShape::Circle;
    p.paste_expansion = Some(mm(0.01 - d / 2.0));
    p
}

fn mechanical() -> Vec<ComponentDef> {
    let mut v = vec![];
    let no_paste = format!(
        "{NEEDS_NO_PASTE}: the stencil aperture is shrunk to 0.02 mm because the footprint model \
         cannot leave it out"
    );

    for d in [1.0, 1.5] {
        let basis = format!("round test pad, no part is fitted; {no_paste}");
        v.push(build(
            Head {
                id: &format!("TP_SMD_D{d:.1}"),
                name: &format!("Test point, SMD pad {d:.1} mm"),
                category: "Test point",
                prefix: "TP",
                value: "TestPoint",
                basis: &basis,
            },
            one_pin_symbol("TP", PinType::Passive, 1.27, vec![]),
            footprint(
                &format!("TestPoint_Pad_D{d:.1}mm"),
                vec![bare_pad(d)],
                (d / 2.0 + 0.25, d / 2.0 + 0.25),
                0.05,
            ),
            vec![],
        ));
    }
    v.push(build(
        Head {
            id: "TP_THT_D1.0",
            name: "Test point, through-hole 1.0 mm",
            category: "Test point",
            prefix: "TP",
            value: "TestPoint",
            basis: "plated hole for a probe or a wire loop",
        },
        one_pin_symbol("TP", PinType::Passive, 1.27, vec![]),
        footprint(
            "TestPoint_THTPad_D2.0mm_Drill1.0mm",
            vec![tht("1", 0.0, 0.0, 2.0, 1.0, false)],
            (1.25, 1.25),
            0.05,
        ),
        vec![],
    ));

    // ISO 273 medium-fit clearance holes, plated, with a pad for the screw head.
    for (screw, drill, pad, head) in [
        ("M2", 2.4, 4.4, 1.6),
        ("M2.5", 2.9, 5.4, 2.0),
        ("M3", 3.4, 6.4, 2.4),
        ("M4", 4.5, 8.6, 3.1),
    ] {
        v.push(build(
            Head {
                id: &format!("MountingHole_{screw}"),
                name: &format!("Mounting hole {screw}, plated, {pad} mm pad"),
                category: "Mechanical",
                prefix: "H",
                value: &format!("MountingHole_{screw}"),
                basis: "ISO 273 medium clearance hole; plated: connect pin 1 to GND or chassis, \
                        or mark it no-connect; keep parts clear of the screw head and washer",
            },
            one_pin_symbol(
                "MOUNT",
                PinType::Passive,
                1.27,
                vec![circle((0.0, 0.0), 0.64)],
            ),
            footprint(
                &format!("MountingHole_{screw}_Pad"),
                vec![tht("1", 0.0, 0.0, pad, drill, false)],
                (pad / 2.0 + 0.25, pad / 2.0 + 0.25),
                head,
            ),
            vec![],
        ));
        // The same hole without copper, for a screw that must not touch any net. The symbol has
        // no pin: there is nothing to connect.
        let mut hole = tht("MP1", 0.0, 0.0, drill, drill, false);
        hole.plated = false;
        let half = pad / 2.0 + 0.25;
        v.push(build(
            Head {
                id: &format!("MountingHole_{screw}_NPTH"),
                name: &format!("Mounting hole {screw}, non-plated, {drill} mm"),
                category: "Mechanical",
                prefix: "H",
                value: &format!("MountingHole_{screw}_NPTH"),
                basis:
                    "ISO 273 medium clearance hole, non-plated; the courtyard keeps parts clear \
                        of the screw head and washer; copper is kept off the hole only, so add a \
                        keep-out region if the head must not cover any",
            },
            SymbolDef {
                graphics: vec![circle((0.0, 0.0), 1.27), circle((0.0, 0.0), 0.64)],
                pins: vec![],
                body_half_w: mm(1.27),
                body_half_h: mm(1.27),
            },
            footprint(
                &format!("MountingHole_{screw}_NPTH"),
                vec![hole],
                (half, half),
                head,
            ),
            vec![],
        ));
    }

    let mut pad = bare_pad(1.0);
    pad.mask_expansion = Some(mm(0.5));
    let basis = format!("1 mm copper dot in a 2 mm mask opening, no part is fitted; {no_paste}");
    v.push(build(
        Head {
            id: "Fiducial_1.0mm",
            name: "Fiducial mark, 1.0 mm copper, 2.0 mm mask opening",
            category: "Mechanical",
            prefix: "FID",
            value: "Fiducial",
            basis: &basis,
        },
        one_pin_symbol(
            "FID",
            PinType::NoConnect,
            1.27,
            vec![
                line((-1.27, 0.0), (1.27, 0.0)),
                line((0.0, -1.27), (0.0, 1.27)),
            ],
        ),
        footprint("Fiducial_1mm_Mask2mm", vec![pad], (1.25, 1.25), 0.05),
        vec![],
    ));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn part(id: &str) -> ComponentDef {
        get(id).unwrap_or_else(|| panic!("{id} missing"))
    }

    fn names(id: &str, pins: &[&str]) -> Vec<String> {
        let c = part(id);
        pins.iter()
            .map(|n| c.pin(n).expect("pin").name.clone())
            .collect()
    }

    /// The structural rules themselves run over every built-in part in `builtin::tests`.
    #[test]
    fn every_starter_part_is_unverified_and_says_what_it_is_based_on() {
        let all = parts();
        assert!(all.len() > 60, "{}", all.len());
        for c in &all {
            assert!(
                c.provenance.starts_with(UNVERIFIED) || c.provenance.contains("not verified"),
                "{}: {}",
                c.id,
                c.provenance
            );
            assert_eq!(c.mpn.is_some(), c.manufacturer.is_some(), "{}", c.id);
            assert!(!c.default_value.is_empty(), "{}", c.id);
            for p in &c.symbol.pins {
                let on_grid = p.position.x % mm(1.27) == 0 && p.position.y % mm(1.27) == 0;
                assert!(on_grid, "{} pin {} is off the 1.27 mm grid", c.id, p.number);
            }
        }
    }

    #[test]
    fn the_starter_set_covers_everyday_boards() {
        for id in [
            "USB_C_Receptacle_USB2.0_16P",
            "USBLC6-2SC6_SOT-23-6",
            "LD1117S33_SOT-223",
            "AP2112K-3.3_SOT-23-5",
            "TPS563200_SOT-23-6",
            "ESP32-C3-MINI-1",
            "ESP32-WROOM-32E",
            "STM32F103CB_LQFP-48",
            "STM32L432KC_QFN-32",
            "ATTINY85_SOIC-8",
            "CH340C_SOP-16",
            "SHT40_DFN-4",
            "AT24C256C_SOIC-8",
            "MCP6001_SOT-23-5",
            "LM358_SOIC-8",
            "AO3400A_SOT-23",
            "AO3401A_SOT-23",
            "MMBT3904_SOT-23",
            "MMBT3906_SOT-23",
            "SS14_SMA",
            "SMAJ5.0A_SMA",
            "XTAL_32K768_3215",
            "XTAL_HC-49S_SMD",
            "FB_0603",
            "L_SMD_4x4",
            "CP_Tantalum_A_3216-18",
            "SW_Tactile_6x6_SMD",
            "CONN_2x03_P2.54",
            "CONN_2x05_P2.54",
            "JST_PH_1x02_P2.00_THT",
            "JST_PH_1x04_P2.00_THT",
            "TERM_1x03_P5.08",
            "SWD_2x05_P1.27_SMD",
            "TP_SMD_D1.0",
            "MountingHole_M3",
            "MountingHole_M2_NPTH",
            "MountingHole_M2.5_NPTH",
            "MountingHole_M3_NPTH",
            "MountingHole_M4_NPTH",
            "Fiducial_1.0mm",
        ] {
            part(id);
        }
    }

    #[test]
    fn pinouts_match_the_datasheets_they_name() {
        assert_eq!(
            names("TPS563200_SOT-23-6", &["1", "2", "3", "4", "5", "6"]),
            ["GND", "SW", "VIN", "VFB", "EN", "VBST"]
        );
        assert_eq!(
            names("AP63203_TSOT-26", &["1", "2", "3", "4", "5", "6"]),
            ["FB", "EN", "VIN", "GND", "SW", "BST"]
        );
        assert_eq!(
            names("USBLC6-2SC6_SOT-23-6", &["1", "2", "3", "4", "5", "6"]),
            ["I/O1", "GND", "I/O2", "I/O2", "VBUS", "I/O1"]
        );
        assert_eq!(
            names("MCP6001_SOT-23-5", &["1", "2", "3", "4", "5"]),
            ["VOUT", "VSS", "VIN+", "VIN-", "VDD"]
        );
        assert_eq!(
            names("STM32F103CB_LQFP-48", &["1", "7", "34", "37", "44"]),
            ["VBAT", "NRST", "PA13/SWDIO", "PA14/SWCLK", "BOOT0"]
        );
        assert_eq!(
            names("STM32L432KC_QFN-32", &["1", "4", "16", "23", "31", "33"]),
            ["VDD", "NRST", "VSS", "PA13/SWDIO", "PH3/BOOT0", "VSS"]
        );
        assert_eq!(
            names("ESP32-WROOM-32E", &["2", "3", "25", "34", "35", "37"]),
            ["3V3", "EN", "IO0", "RXD0", "TXD0", "IO23"]
        );
    }

    #[test]
    fn mcu_symbols_have_every_package_pin_once() {
        for (id, n) in [("STM32F103CB_LQFP-48", 48), ("STM32L432KC_QFN-32", 33)] {
            let c = part(id);
            let numbers: BTreeSet<usize> = c
                .symbol
                .pins
                .iter()
                .map(|p| p.number.parse().expect("numeric pin"))
                .collect();
            assert_eq!(numbers, (1..=n).collect::<BTreeSet<_>>(), "{id}");
            assert_eq!(c.symbol.pins.len(), n, "{id}");
            assert_eq!(c.footprint.pads.len(), n, "{id}");
        }
    }

    /// Multi-row packages number their pads counter-clockwise seen from above (Y up): the
    /// polygon through the pads in number order has positive area. A mirrored land fails.
    #[test]
    fn packages_are_not_mirrored() {
        for (id, n) in [
            ("STM32F103CB_LQFP-48", 48),
            ("STM32L432KC_QFN-32", 32),
            ("CH340C_SOP-16", 16),
            ("LM358_SOIC-8", 8),
            ("TPS563200_SOT-23-6", 6),
            ("AP2112K-3.3_SOT-23-5", 5),
            ("ESP32-WROOM-32E", 38),
        ] {
            let c = part(id);
            let at: Vec<Point> = (1..=n)
                .map(|i| c.pad(&i.to_string()).expect("numbered pad").position)
                .collect();
            let twice_area: f64 = (0..at.len())
                .map(|i| {
                    let (a, b) = (at[i], at[(i + 1) % at.len()]);
                    a.x as f64 * b.y as f64 - b.x as f64 * a.y as f64
                })
                .sum();
            assert!(twice_area > 0.0, "{id} is mirrored");
        }
    }

    #[test]
    fn usb_c_joins_both_orientations_and_has_its_slots_and_pegs() {
        let c = part("USB_C_Receptacle_USB2.0_16P");
        assert_eq!(c.pin_map["A4"], ["A4B9", "B4A9"]);
        assert_eq!(c.pin_map["A1"], ["A1B12", "B1A12"]);
        assert_eq!(
            names(&c.id, &["A6", "B6", "A7", "B7"]),
            ["D+", "D+", "D-", "D-"]
        );
        assert!(!c.provenance.contains(NEEDS_SLOT) && !c.provenance.contains(NEEDS_NPTH));
        let mut slots = c.footprint.pads.iter().filter(|p| p.slot.is_some());
        assert_eq!(slots.clone().count(), 4);
        // The default fabrication profile's plated-pad ring (DFM-004).
        assert!(slots.all(|p| p.annular_ring() == Some(250_000)));
        let mut pegs = c.footprint.pads.iter().filter(|p| !p.plated);
        assert!(pegs.all(|p| p.number.starts_with("MP") && p.drill == Some(650_000)));
        // Contact order across the connector, mating face towards the viewer.
        let mut row: Vec<&PadDef> = c.footprint.pads.iter().collect();
        row.retain(|p| p.drill.is_none());
        row.sort_by_key(|p| p.position.x);
        let order: Vec<&str> = row.iter().map(|p| p.number.as_str()).collect();
        let expected = "A1B12 A4B9 B8 A5 B7 A6 A7 B6 A8 B5 B4A9 B1A12";
        assert_eq!(order.join(" "), expected);
    }

    /// The drawing follows the transistor type even though the value is a part number.
    #[test]
    fn p_channel_and_n_channel_parts_are_drawn_differently() {
        let drawn = |id: &str| part(id).symbol.graphics;
        assert_eq!(drawn("AO3401A_SOT-23"), drawn("Q_PMOS_SOT-23"));
        assert_eq!(drawn("AO3400A_SOT-23"), drawn("Q_NMOS_SOT-23"));
        assert_eq!(drawn("MMBT3906_SOT-23"), drawn("Q_PNP_SOT-23"));
        assert_ne!(drawn("AO3401A_SOT-23"), drawn("AO3400A_SOT-23"));
    }
}
