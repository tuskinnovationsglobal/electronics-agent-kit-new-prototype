// Hand-written footprints for package kinds the built-in library has no part for (connectors,
// switches, holders…), with the names and origins an imported library gives them: origin in the middle
// of the courtyard, no height. Used by the coverage tests and the parts gallery; made up here from the
// parts' common dimensions, not copied from any library.
import type { LocalPad, PackageInput, PackageKind } from "../classify";
import rows from "./footprints.json";

export interface Sample {
  kind: PackageKind;
  pkg: PackageInput;
}
type Q = [number: string, x: number, y: number, sx: number, sy: number, drill?: number];
type Box = [x0: number, y0: number, x1: number, y1: number];

function make(kind: PackageKind, refdes: string, footprint: string, box: Box, pads: Q[], over: Partial<PackageInput> = {}): Sample {
  const [cx, cy] = [(box[0] + box[2]) / 2, (box[1] + box[3]) / 2];
  const local = pads.map(([number, x, y, sx, sy, drill]): LocalPad => ({ number, x: x - cx, y: y - cy, sx, sy, round: drill !== undefined && sx === sy, drill: drill ?? null }));
  return { kind, pkg: { footprint, component: "", category: "", refdes, value: "", mpn: null, height: null, halfW: (box[2] - box[0]) / 2, halfH: (box[3] - box[1]) / 2, pads: local, ...over } };
}
/** `n` pads in a row along x, centred, numbered from `from`. */
const run = (n: number, pitch: number, y: number, sx: number, sy: number, drill?: number, from = 1): Q[] => Array.from({ length: n }, (_, i) => [String(i + from), (i - (n - 1) / 2) * pitch, y, sx, sy, drill]);
/** Two columns of pins, odd numbers on the left, pin 1 at the top (box header order). */
const columns2 = (perSide: number, pitch: number, size: number, drill: number): Q[] => Array.from({ length: 2 * perSide }, (_, i) => [String(i + 1), (i % 2 ? 0.5 : -0.5) * pitch, ((perSide - 1) / 2 - Math.floor(i / 2)) * pitch, size, size, drill]);
const corners = (dx: number, dy: number, sx: number, sy: number, drill?: number): Q[] => [["1", -dx, dy, sx, sy, drill], ["2", dx, dy, sx, sy, drill], ["3", -dx, -dy, sx, sy, drill], ["4", dx, -dy, sx, sy, drill]];

export const SAMPLES: Sample[] = [
  // ---- headers and wire-to-board ----
  make("header-angled", "J1", "PinHeader_1x04_P2.54mm_Horizontal", [-5.6, -10.6, 5.6, 1.8], run(4, 2.54, 0, 1.7, 1.7, 1)),
  make("header-angled", "J2", "PinHeader_2x05_P2.54mm_Horizontal", [-6.9, -10.6, 6.9, 4.3], run(5, 2.54, 0, 1.7, 1.7, 1).flatMap((q, i): Q[] => [[String(2 * i + 1), q[1], 0, 1.7, 1.7, 1], [String(2 * i + 2), q[1], 2.54, 1.7, 1.7, 1]])),
  make("socket", "J3", "PinSocket_1x06_P2.54mm_Vertical", [-8.1, -1.8, 8.1, 1.8], run(6, 2.54, 0, 1.7, 1.7, 1)),
  make("socket", "J4", "PinSocket_2x04_P2.54mm_Vertical", [-3.1, -5.6, 3.1, 5.6], columns2(4, 2.54, 1.7, 1)),
  make("header-smd", "J5", "PinHeader_2x05_P2.54mm_Vertical_SMD", [-5.9, -6.9, 5.9, 6.9], Array.from({ length: 10 }, (_, i): Q => [String(i + 1), i % 2 ? 2.525 : -2.525, (2 - Math.floor(i / 2)) * 2.54, 3.15, 1])),
  make("box-header", "J6", "IDC-Header_2x05_P2.54mm_Vertical", [-4.95, -10.7, 4.95, 10.7], columns2(5, 2.54, 1.7, 1)),
  make("box-header", "J7", "BoxHeader_2x07_P2.00mm_Vertical_JTAG", [-3.7, -10.3, 3.7, 10.3], columns2(7, 2, 1.35, 0.8)),
  make("jst", "J8", "JST_XH_B3B-XH-A_1x03_P2.50mm_Vertical", [-5.45, -3.9, 5.45, 2.85], run(3, 2.5, 0, 1.7, 1.95, 0.95)),
  make("jst-side", "J9", "JST_SH_SM04B-SRSS-TB_1x04-1MP_P1.00mm_Horizontal", [-3.9, -3.3, 3.9, 3.3], [...run(4, 1, 2, 0.6, 1.55), ["MP", -2.8, -1.875, 1.2, 1.8], ["MP", 2.8, -1.875, 1.2, 1.8]]),
  make("jst-side", "J10", "JST_PH_S4B-PH-K_1x04_P2.00mm_Horizontal", [-5.5, -6.8, 5.5, 1.9], run(4, 2, 0, 1.2, 1.75, 0.75)),
  make("ffc", "J11", "FFC_1x10-1MP_P0.5mm_Horizontal", [-5.4, -3.3, 5.4, 3.3], [...run(10, 0.5, 2.1, 0.3, 1.3), ["MP", -4.14, -0.6, 1.8, 2.2], ["MP", 4.14, -0.6, 1.8, 2.2]]),
  make("terminal", "J12", "TerminalBlock_Phoenix_MKDS-1,5-3-5.08_1x03_P5.08mm", [-8.1, -5.7, 8.1, 5.1], run(3, 5.08, 0, 2.6, 2.6, 1.3)),
  // ---- cable receptacles ----
  make("usb-c", "J13", "USB_C_Receptacle_24P_MidLength", [-5.3, -5.3, 5.3, 4.9], [
    ...run(12, 0.5, 3.9, 0.3, 1).map(([n, ...q]): Q => [`A${n}`, ...q]),
    ...run(12, 0.5, 2.4, 0.3, 1).map(([n, ...q]): Q => [`B${n}`, ...q]),
    ["S1", -4.32, 2.9, 1, 2, 0.6], ["S1", 4.32, 2.9, 1, 2, 0.6], ["S1", -4.32, -1.2, 1, 1.8, 0.6], ["S1", 4.32, -1.2, 1, 1.8, 0.6],
  ]),
  make("usb-micro", "J14", "USB_Micro-B_Receptacle_SMD", [-4.9, -3.9, 4.9, 3.6], [...run(5, 0.65, 2.4, 0.4, 1.35), ["6", -3.1, 2.3, 1.6, 1.6], ["6", 3.1, 2.3, 1.6, 1.6], ["6", -1.2, -0.3, 1.5, 1.9], ["6", 1.2, -0.3, 1.5, 1.9]]),
  make("usb-mini", "J15", "USB_Mini-B_Receptacle_SMD", [-5.9, -6.9, 5.9, 4.6], [...run(5, 0.8, 3, 0.5, 2.3), ["6", -4.45, 2.9, 2, 2.5], ["6", 4.45, 2.9, 2, 2.5], ["6", -4.45, -2.6, 2, 2.5], ["6", 4.45, -2.6, 2, 2.5]]),
  make("usb-a", "J16", "USB_A_Receptacle_Horizontal", [-8.4, -13.6, 8.4, 1.9], [["1", -3.5, 0, 1.6, 1.6, 0.95], ["2", -1, 0, 1.6, 1.6, 0.95], ["3", 1, 0, 1.6, 1.6, 0.95], ["4", 3.5, 0, 1.6, 1.6, 0.95], ["5", -6.57, -2.71, 3, 3, 2.3], ["5", 6.57, -2.71, 3, 3, 2.3]]),
  make("usb-b", "J17", "USB_B_Receptacle_Horizontal", [-7.7, -13.6, 7.7, 4.2], [["1", 1.25, 2, 1.7, 1.7, 1], ["2", -1.25, 2, 1.7, 1.7, 1], ["3", -1.25, 0, 1.7, 1.7, 1], ["4", 1.25, 0, 1.7, 1.7, 1], ["5", -6.02, -2.71, 3.4, 3.4, 2.3], ["5", 6.02, -2.71, 3.4, 3.4, 2.3]]),
  make("hdmi", "J18", "HDMI_A_Receptacle_Horizontal", [-8.6, -8.3, 8.6, 5.6], [...run(19, 0.5, 4.1, 0.28, 2.2), ["SH", -7.25, 3.6, 1.6, 2.4, 1], ["SH", 7.25, 3.6, 1.6, 2.4, 1], ["SH", -7.25, -2.3, 1.6, 2.4, 1], ["SH", 7.25, -2.3, 1.6, 2.4, 1]]),
  make("rj45", "J19", "RJ45_8P8C_Shielded_Horizontal", [-9.2, -14.2, 9.2, 8.5], [...run(8, 1.02, 0, 1.4, 1.4, 0.9).map((q, i): Q => [q[0], q[1], i % 2 ? 6.6 : 4.06, 1.4, 1.4, 0.9]), ["SH", -7.75, -1.5, 2.4, 2.4, 1.6], ["SH", 7.75, -1.5, 2.4, 2.4, 1.6]]),
  make("sd", "J20", "microSD_Card_Socket_Horizontal", [-8.2, -8.6, 8.2, 8.6], [...run(8, 1.1, 7.2, 0.7, 1.6), ["9", -7.1, 6.8, 1.3, 1.8], ["9", 7.1, 6.8, 1.3, 1.8], ["9", -7.1, -5.4, 1.3, 1.8], ["9", 7.1, -5.4, 1.3, 1.8]]),
  make("m2", "J21", "M.2_Key_M_Socket_H4.2mm", [-11.8, -6.4, 11.8, 4.4], [...run(38, 0.5, 2.9, 0.3, 1.55).filter((_, i) => i < 30 || i > 33), ["MP", -10.35, 0.2, 1.6, 2.2], ["MP", 10.35, 0.2, 1.6, 2.2]]),
  make("sma", "J22", "SMA_Coaxial_Vertical", [-4.2, -4.2, 4.2, 4.2], [["1", 0, 0, 2.2, 2.2, 1.3], ...corners(2.54, 2.54, 2.4, 2.4, 1.5).map(([, ...q]): Q => ["2", ...q])]),
  make("sma", "J23", "SMA_EdgeMount_Coaxial", [-5.5, -11.2, 5.5, 3.2], [["1", 0, 0, 1.5, 4.6], ["2", -4.25, 0, 1.5, 4.6], ["2", 4.25, 0, 1.5, 4.6]]),
  make("sma", "J24", "SMA_Coaxial_Horizontal", [-4.2, -13.8, 4.2, 4.2], [["1", 0, 0, 2.2, 2.2, 1.3], ...corners(2.54, 2.54, 2.4, 2.4, 1.5).map(([, ...q]): Q => ["2", ...q])]),
  make("bnc", "J25", "BNC_Jack_Horizontal", [-8, -30, 8, 6.6], [["1", 0, 2.54, 1.8, 1.8, 0.9], ["2", 2.54, 5.08, 1.8, 1.8, 0.9], ["MP", -5.08, 0, 3.5, 3.5, 2], ["MP", 5.08, 0, 3.5, 3.5, 2]]),
  make("bnc", "J26", "BNC_Jack_Vertical", [-7.8, -7.8, 7.8, 7.8], [["1", 0, 0, 1.8, 1.8, 0.9], ...corners(5.08, 5.08, 3, 3, 1.6).map(([, ...q]): Q => ["2", ...q])]),
  make("coax-mini", "J27", "U.FL_Receptacle_Vertical", [-2.1, -2.1, 2.3, 2.1], [["1", 1.5, 0, 1.05, 1], ["2", 0, 1.475, 2.2, 1.05], ["2", 0, -1.475, 2.2, 1.05]]),
  make("barrel", "J28", "BarrelJack_Horizontal", [-5, -14.2, 6.2, 1.5], [["1", 0, 0, 3.5, 2.4, 1.2], ["2", 0, -6, 3.5, 2.4, 1.2], ["3", 4.7, -3, 2.4, 3.5, 1.2]]),
  make("audio", "J29", "Jack_3.5mm_Audio_Horizontal", [-3.9, -9.6, 3.9, 6.2], [["S", -2.6, 3, 1.5, 2.2, 1], ["T", 2.6, 0, 1.5, 2.2, 1], ["R", 2.6, -4, 1.5, 2.2, 1]]),
  // ---- hardware ----
  make("testpoint", "TP1", "TestPoint_Loop_D1.8mm_Drill1.0mm", [-1.6, -1.6, 1.6, 1.6], [["1", 0, 0, 2, 2, 1]]),
  make("standoff", "H1", "Standoff_M3_Pad", [-3.6, -3.6, 3.6, 3.6], [["1", 0, 0, 6.4, 6.4, 3.4]]),
  make("heatsink", "HS1", "Heatsink_25x25mm_2Pins", [-12.8, -12.8, 12.8, 12.8], [["1", -10, 0, 3, 3, 1.6], ["2", 10, 0, 3, 3, 1.6]]),
  // ---- switches, relays, holders ----
  make("switch", "SW1", "SW_SPST_Tactile_6x6mm_SMD", [-5.2, -3.4, 5.2, 3.4], corners(3.975, 2.25, 1.55, 1.3)),
  make("slide-switch", "SW2", "SW_Slide_SPDT_8.5x3.7mm_THT", [-4.6, -2.2, 4.6, 2.2], run(3, 2.5, 0, 1.5, 1.5, 0.9)),
  make("dip-switch", "SW3", "SW_DIP_SPSTx04_W7.62mm_P2.54mm", [-5.6, -5.6, 5.6, 5.6], [...run(4, 2.54, -3.81, 1.6, 1.6, 0.8), ...run(4, -2.54, 3.81, 1.6, 1.6, 0.8, 5)]),
  make("relay", "K1", "Relay_SPDT_SRD_19x15.5mm", [-9.8, -8, 9.8, 8], [["1", -7.1, 0, 3, 3, 1.3], ["2", -5.1, 6, 2.5, 2.5, 1], ["3", 7.1, 6, 3, 3, 1.3], ["4", 7.1, -6, 3, 3, 1.3], ["5", -5.1, -6, 2.5, 2.5, 1]]),
  make("buzzer", "BZ1", "Buzzer_12x9.5mm_P7.6mm", [-6.3, -6.3, 6.3, 6.3], [["1", -3.8, 0, 2, 2, 1], ["2", 3.8, 0, 2, 2, 1]]),
  make("battery", "BT1", "BatteryHolder_CR2032_SMD", [-17, -11.7, 17, 11.7], [["1", -14.7, 0, 3.2, 4.2], ["2", 14.7, 0, 3.2, 4.2]]),
  make("fuse-tht", "F1", "Fuseholder_Clip_5x20mm_P22.6mm", [-13.2, -3.9, 13.2, 3.9], [["1", -11.3, 0, 2.8, 2.8, 1.3], ["2", 11.3, 0, 2.8, 2.8, 1.3]]),
  make("fuse-tht", "F2", "Fuse_Radial_L7.4mm_P5.1mm", [-4, -1.9, 4, 1.9], [["1", -2.55, 0, 1.6, 1.6, 0.8], ["2", 2.55, 0, 1.6, 1.6, 0.8]]),
  make("transformer", "T1", "Transformer_EE16_THT", [-9.4, -8.6, 9.4, 8.6], [...run(5, 3.2, 6.5, 1.8, 1.8, 1), ...run(5, -3.2, -6.5, 1.8, 1.8, 1, 6)]),
  make("choke", "L1", "L_CommonMode_7x6mm_SMD", [-4.4, -3.4, 4.4, 3.4], [["1", -2.9, 1.9, 1.8, 1.5], ["2", -2.9, -1.9, 1.8, 1.5], ["3", 2.9, -1.9, 1.8, 1.5], ["4", 2.9, 1.9, 1.8, 1.5]]),
  make("trimmer", "RV1", "Potentiometer_Trimmer_9.5x4.8mm_Vertical", [-5.1, -2.7, 5.1, 2.7], run(3, 2.54, 0, 1.45, 1.45, 0.8)),
  make("encoder", "SW4", "RotaryEncoder_EC11E_Vertical", [-8.6, -7.8, 8.6, 9.4], [["A", -2.5, 7.5, 2, 2, 1], ["C", 0, 7.5, 2, 2, 1], ["B", 2.5, 7.5, 2, 2, 1], ["S1", -2.5, -7, 1.5, 1.5, 1], ["S2", 2.5, -7, 1.5, 1.5, 1], ["MP", -5.6, 0, 3.2, 3.2, 2.1], ["MP", 5.6, 0, 3.2, 3.2, 2.1]]),
  // ---- leaded and rarer passives, discretes ----
  make("melf", "R1", "R_MiniMELF_MMA-0204", [-2.4, -1.1, 2.4, 1.1], [["1", -1.5, 0, 1.3, 1.6], ["2", 1.5, 0, 1.3, 1.6]], { value: "10k" }),
  make("melf", "D1", "D_MiniMELF", [-2.7, -1.15, 2.7, 1.15], [["1", -1.75, 0, 1.3, 1.7], ["2", 1.75, 0, 1.3, 1.7]]),
  make("axial", "R2", "R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal", [-6.2, -1.6, 6.2, 1.6], [["1", -5.08, 0, 1.6, 1.6, 0.8], ["2", 5.08, 0, 1.6, 1.6, 0.8]], { value: "4k7" }),
  make("axial", "D2", "D_DO-41_P10.16mm_Horizontal", [-6.4, -1.7, 6.4, 1.7], [["1", -5.08, 0, 2.2, 2.2, 1.1], ["2", 5.08, 0, 2.2, 2.2, 1.1]]),
  make("disc", "C1", "C_Disc_D5.0mm_W2.5mm_P5.00mm", [-3.6, -1.6, 3.6, 1.6], [["1", -2.5, 0, 1.6, 1.6, 0.8], ["2", 2.5, 0, 1.6, 1.6, 0.8]]),
  make("film", "C2", "C_Rect_L13.0mm_W5.0mm_P10.00mm_Film", [-6.8, -2.8, 6.8, 2.8], [["1", -5, 0, 2, 2, 1], ["2", 5, 0, 2, 2, 1]]),
  make("power-inductor", "L2", "L_Radial_D10.0mm_P5.00mm", [-5.3, -5.3, 5.3, 5.3], [["1", -2.5, 0, 2, 2, 1], ["2", 2.5, 0, 2, 2, 1]]),
  make("to-92", "Q1", "TO-92_Inline", [-2.8, -2.2, 2.8, 2.9], run(3, 1.27, 0, 1.05, 1.5, 0.75)),
  make("tab-tht", "Q2", "TO-220-3_Horizontal_TabDown", [-5.3, -2, 5.3, 20.4], run(3, 2.54, 0, 1.9, 2, 1.1)),
  make("led-tht", "D3", "LED_D5.0mm", [-3.3, -3.3, 3.3, 3.3], [["1", -1.27, 0, 1.8, 1.8, 0.9], ["2", 1.27, 0, 1.8, 1.8, 0.9]], { value: "Red" }),
  make("led-tht", "D4", "LED_D3.0mm", [-2.3, -2.3, 2.3, 2.3], [["1", -1.27, 0, 1.8, 1.8, 0.9], ["2", 1.27, 0, 1.8, 1.8, 0.9]], { value: "Green" }),
  make("led-multi", "D5", "LED_RGB_5050_5.0x5.0mm", [-3.5, -2.8, 3.5, 2.8], corners(2.45, 1.6, 1.5, 0.9)),
  make("crystal", "Y1", "Oscillator_SMD_7.0x5.0mm-4Pin", [-3.8, -2.9, 3.8, 2.9], corners(2.54, 2.1, 1.4, 1.5), { value: "25 MHz" }),
  make("generic", "X1", "CustomPart_17", [-4, -3, 4, 3], [["1", -3, 1, 1, 1], ["2", -3, -1, 1, 1], ["3", 3, 0, 1, 2]]),
];

interface Row { id: string; name: string; category: string; prefix: string; footprint: string; height: number | null; hw: number; hh: number; pads: [string, number, number, number, number, number, number, number][] }
/** One library part: `family` rows are examples of what the package generator draws, the rest are built-in parts. */
export interface LibraryPart { id: string; family: boolean; pkg: PackageInput }

/** Every built-in part and one example per generated package family (`viewer_footprints.rs`), as the scene hands them over. */
export const LIBRARY: LibraryPart[] = (rows as unknown as Row[]).map((r) => ({
  id: r.id,
  family: r.id.startsWith("package:"),
  pkg: {
    footprint: r.footprint,
    component: r.id.startsWith("package:") ? "" : `${r.id} ${r.name}`,
    category: r.category,
    refdes: r.prefix ? `${r.prefix}1` : "",
    value: "",
    mpn: null,
    height: r.height,
    halfW: r.hw,
    halfH: r.hh,
    // Bare holes carry no lead.
    pads: r.pads.filter((q) => q[7]).map(([number, x, y, sx, sy, round, drill]) => ({ number, x, y, sx, sy, round: !!round, drill: drill || null })),
  },
}));
