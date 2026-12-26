// The 3D parts gallery: made-up boards that carry one of every package kind on a labelled grid, plus
// one with the same parts at every rotation on both sides. Pure data in the engine's own shapes
// (`board3d.tsx` shows it, `partCoverage.test.ts` measures it); no real project is used.
import type { BoardGeometry, CopperItem, CopperLayer, CopperShape, PadGeom, SilkStroke, Snapshot } from "../../types";
import type { PackageInput } from "../../viewer3d/classify";
import { LIBRARY, SAMPLES } from "../../viewer3d/fixtures/samples";
import { REFERENCE_BOARDS } from "../fixtures";
import { MM, P, text, textWidth } from "./legend";

interface Item {
  label: string;
  pkg: PackageInput;
  rot?: 0 | 90 | 180 | 270;
  bottom?: boolean;
}
const lib = (footprint: string, label: string, value = ""): Item => {
  const found = LIBRARY.find((r) => r.pkg.footprint === footprint);
  if (!found) throw new Error(`no footprint ${footprint} in the library list`);
  return { label, pkg: { ...found.pkg, value } };
};
const sample = (refdes: string, label: string): Item => {
  const found = SAMPLES.find((r) => r.pkg.refdes === refdes);
  if (!found) throw new Error(`no sample ${refdes}`);
  return { label, pkg: found.pkg };
};
const turns = (item: Item): Item[] => ([0, 90, 180, 270] as const).map((rot) => ({ ...item, label: `R${rot}`, rot }));
const PLACED = () => [lib("SOIC-8_3.9x4.9mm_P1.27mm", ""), lib("TO-252-2_DPAK", ""), lib("USB_C_Receptacle_16P_TopMount", ""), lib("CP_Tantalum_C_6032-28", ""), sample("J9", ""), sample("J6", "")].flatMap(turns);

const PAGES: Record<string, () => Item[]> = {
  chips: () => [
    lib("CHIP_0201", "0201"), lib("R_0402", "R0402", "10k"), lib("R_0603", "R0603", "4k7"), lib("R_0805", "R0805", "330"), lib("R_1206", "R1206", "1M"), lib("R_2512", "R2512", "0"), lib("R_Shunt_2512_4T", "SHUNT 4T"),
    lib("C_0402", "C0402"), lib("C_0805", "C0805"), lib("C_1210", "C1210"), lib("L_0603", "L0603"), lib("FB_0805", "FB0805"), lib("F_1812", "F1812"), lib("LED_0603", "LED0603", "Red"), lib("LED_1206", "LED1206", "Blue"), sample("R1", "MELF R"), sample("D1", "MELF D"),
    lib("CP_Tantalum_A_3216-18", "TANT A"), lib("CP_Tantalum_D_7343-31", "TANT D"), lib("D_SOD-523", "SOD523"), lib("D_SOD-123", "SOD123"), lib("D_SMA", "SMA"), lib("D_SMB", "SMB"), lib("D_SMC", "SMC"),
    lib("Crystal_SMD_2016-4Pin", "XT2016"), lib("Crystal_SMD_3225-4Pin", "XT3225"), lib("XTAL_32K768_3215", "XT3215"), sample("Y1", "OSC7050"),
  ],
  passives: () => [
    lib("CP_Elec_4x5.4", "ELEC4", "10uF"), lib("CP_Elec_6.3x7.7", "ELEC6.3", "47uF"), lib("CP_Elec_10x10.2", "ELEC10", "220uF"), lib("CP_Radial_D8mm_P3.5mm", "RAD8", "100uF"), lib("CP_Radial_D16mm_P7.5mm", "RAD16", "1000uF"),
    lib("L_SMD_4x4", "L4X4"), lib("L_SRP1038A", "SRP1038"), lib("L_WE-PD_7345", "WE-PD"), lib("L_12.5x12.5mm", "L12.5"), sample("L2", "L RADIAL"), sample("L1", "CM CHOKE"),
    lib("Crystal_HC49-US_P4.88mm", "HC49", "8 MHz"), lib("XTAL_HC-49S_SMD", "HC49S", "8 MHz"), sample("R2", "R AXIAL"), sample("D2", "DO-41"), sample("C1", "DISC"), sample("C2", "FILM"), sample("D3", "LED 5"), sample("D4", "LED 3"), sample("D5", "RGB5050"), sample("RV1", "TRIMMER"),
  ],
  ics: () => [
    lib("SOT-23", "SOT23", "2N7002"), lib("SOT-23-5", "SOT23-5"), lib("SOT-23-6", "SOT23-6"), lib("SOT-323_SC-70", "SOT323"), lib("SOT-363_SC-70-6", "SOT363"), lib("SOT-89-3", "SOT89"), lib("SOT-223-3_TabPin2", "SOT223", "LDO 3V3"),
    lib("SOIC-8_3.9x4.9mm_P1.27mm", "SOIC8", "TCAN1042"), lib("HSOIC-8-1EP_3.9x4.9mm_P1.27mm_EP2.41x3.1mm", "HSOIC8", "TPS5430"), lib("SOIC-16_7.5x10.26mm_P1.27mm", "SOIC16W", "ISO7741"), lib("MSOP-10_3x3mm_P0.5mm", "MSOP10"), lib("TSSOP-20_4.4x6.5mm_P0.65mm", "TSSOP20", "STM32"), lib("SSOP-20_5.3x7.2mm_P0.65mm", "SSOP20"),
    lib("LQFP-48_7x7mm_P0.5mm", "LQFP48", "STM32G431"), lib("TQFP-32_7x7mm_P0.8mm", "TQFP32"), lib("QFN-32-1EP_5x5mm_P0.5mm", "QFN32"), lib("WSON-8-1EP_6x5mm_P1.27mm_EP3.4x4.3mm", "WSON8"), lib("DFN-8-1EP_3x3mm_P0.65mm_EP1.6x2.4mm", "DFN8"), lib("LGA-14_2.5x3mm_P0.5mm_NoEP", "LGA14"), lib("LGA-16_2.2x2.2mm_P0.5mm", "LGA16"),
    lib("BGA-256_14x14mm_P0.8mm", "BGA256", "FPGA"), lib("WLCSP-25_2.1x2.1mm_P0.4mm", "CSP25"), lib("DIP-8_W7.62mm", "DIP8", "NE555"), lib("DIP-4_W7.62mm", "DIP4", "PC817"),
  ],
  power: () => [
    lib("TO-252-2_DPAK", "DPAK"), lib("TO-263-2_D2PAK", "D2PAK"), lib("TO-263-7_D2PAK", "D2PAK7"), lib("TDSON-8_5x6mm", "TDSON8"), lib("TSDSON-8_3.3x3.3mm", "TSDSON8"), lib("LFPAK56", "LFPAK56"), lib("TO-220-3_Vertical", "TO220", "IRF540N"), sample("Q2", "TO220 FLAT"), lib("TO-247-3_Vertical", "TO247", "IGBT"), sample("Q1", "TO92"),
    lib("ESP32-WROOM-32E", "WROOM32"), lib("ESP32-C3-MINI-1", "C3-MINI"), sample("HS1", "HEATSINK"),
  ],
  headers: () => [
    lib("PinHeader_1x04_P2.54mm", "1X4 2.54"), lib("PinHeader_2x05_P2.54mm", "2X5 2.54"), lib("PinHeader_2x07_P2mm", "2X7 2.0"), lib("PinHeader_1x06_P1.27mm", "1X6 1.27"), lib("PinHeader_2x05_P1.27mm_SMD", "SWD SMD"), sample("J5", "2X5 SMD"), sample("J1", "RA 1X4"), sample("J2", "RA 2X5"), sample("J3", "SOCKET 1X6"), sample("J4", "SOCKET 2X4"),
    sample("J6", "IDC 2X5"), sample("J7", "JTAG 2X7"), lib("JST_PH_B4B-PH-K_1x04_P2.00mm_Vertical", "JST PH"), sample("J8", "JST XH"), sample("J9", "JST SH"), sample("J10", "JST PH RA"), sample("J11", "FFC 10"), lib("TerminalBlock_Phoenix_MKDS-1,5-2-5.08", "TERM 5.08"), lib("TerminalBlock_1x03_P3.5mm", "TERM 3.5"), lib("Lug_M4", "LUG M4"),
  ],
  cables: () => ["USB-C 24", "MICRO USB", "MINI USB", "USB-A", "USB-B", "HDMI", "RJ45", "MICROSD", "M.2", "SMA VERT", "", "SMA RA", "BNC RA", "BNC VERT", "U.FL", "BARREL", "AUDIO"].map((label, i) => sample(`J${13 + i}`, label)).filter((i) => i.label).concat(lib("USB_C_Receptacle_16P_TopMount", "USB-C 16"), sample("J23", "")),
  electromech: () => [
    lib("SW_Tactile_6x6mm_THT", "TACT THT"), sample("SW1", "TACT SMD"), sample("SW2", "SLIDE"), sample("SW3", "DIP SW"), sample("SW4", "ENCODER"), sample("K1", "RELAY"), sample("BZ1", "BUZZER"), sample("BT1", "CR2032"), sample("F1", "FUSE 5X20"), sample("F2", "PTC"), sample("T1", "XFMR"), sample("TP1", "TP LOOP"), sample("H1", "STANDOFF"), lib("Shield_20x15mm", "SHIELD"), sample("X1", "GENERIC"),
  ],
  placement: () => [...PLACED(), ...PLACED().map((i) => ({ ...i, bottom: true }))],
};
export const GALLERY_PAGES = Object.entries(PAGES).map(([name, items]) => ({ name, count: items().length }));

/** One gallery page ("ics", or "ics:6-12" for some of it) as a snapshot with its engine geometry. `loose` leaves the board out, to see the undersides. */
export function galleryBoard(view: string, loose = false): { snap: Snapshot; geometry: BoardGeometry } {
  const [page, range] = view.split(":");
  const make = PAGES[page];
  if (!make) throw new Error(`no gallery page ${page}`);
  const items = make().slice(...(range?.split("-").map(Number) ?? []));
  const letter = page === "chips" ? 0.8 : 1.3;
  const gap = page === "chips" ? 1.4 : 2;
  const cells = items.map((i) => {
    const flat = i.rot === 90 || i.rot === 270;
    const [w, h] = flat ? [2 * i.pkg.halfH, 2 * i.pkg.halfW] : [2 * i.pkg.halfW, 2 * i.pkg.halfH];
    return { ...i, w, h, cw: Math.max(w, textWidth(i.label, letter)) + gap, ch: h + letter + 1.5 * gap };
  });
  // Shelves, with the label in front of its part; bottom-side parts start over on their own side.
  const shelves = (width: number) => {
    let [x, y, shelf, side, low, right] = [3, -2, 0, false, 0, 0];
    const at = cells.map((c) => {
      if (!!c.bottom !== side) [x, y, shelf, side] = [3, -2, 0, true];
      if (x + c.cw > width && x > 3) [x, y, shelf] = [3, y - shelf, 0];
      const pos: [number, number] = [x + c.cw / 2, y - gap / 2 - c.h / 2];
      x += c.cw;
      shelf = Math.max(shelf, c.ch);
      [low, right] = [Math.min(low, y - shelf), Math.max(right, x)];
      return pos;
    });
    return { at, W: right + 2, H: 2 - low };
  };
  // The width that leaves the least empty board.
  const base = Math.sqrt(cells.filter((c) => !c.bottom).reduce((a, c) => a + c.cw * c.ch, 0));
  const { at, W, H } = Array.from({ length: 24 }, (_, i) => shelves(Math.max(base * (0.9 + i * 0.05), ...cells.map((c) => c.cw + 3)))).reduce((a, b) => (Math.hypot(b.W, b.H) < Math.hypot(a.W, a.H) ? b : a));
  // An edge-launch jack stands across the front edge of the board.
  cells.forEach((c, i) => {
    if (/EdgeMount/.test(c.pkg.footprint)) at[i][1] = -H + 0.1 - Math.min(...c.pkg.pads.map((q) => q.y - q.sy / 2));
  });

  const snap = structuredClone(REFERENCE_BOARDS[0].build());
  const { project } = snap;
  const layers: CopperLayer[] = ["top", "bottom"];
  const copper: CopperItem[] = [];
  const mask: { top: CopperShape[]; bottom: CopperShape[] } = { top: [], bottom: [] };
  const silk: { top: SilkStroke[]; bottom: SilkStroke[] } = { top: [], bottom: [] };
  const library: Record<string, unknown> = {};
  const symbols: Record<string, unknown> = {};
  const instances: Record<string, unknown> = {};
  snap.geometry.footprints = cells.map((c, n) => {
    const { pkg } = c;
    const [px, py] = at[n];
    const [id, lid, sid, refdes] = [`fp_${n}`, `lib_${n}`, `sym_${n}`, `${/^[A-Z]+/.exec(pkg.refdes)?.[0] ?? "U"}${n + 1}`];
    const on = c.bottom ? ("bottom" as const) : ("top" as const);
    const rot = c.rot ?? 0;
    const flat = rot % 180 !== 0;
    library[lid] = { id: lid, name: pkg.component, category: pkg.category, footprint: { name: pkg.footprint, body_height: pkg.height === null ? null : pkg.height * MM }, mpn: null };
    symbols[sid] = { id: sid, value: pkg.value };
    instances[id] = { id, symbol_id: sid, component_id: lid, refdes, position: P(px, py), rotation: `R${rot}`, side: on, locked: false };
    const pads = pkg.pads.map((q): PadGeom => {
      const u = c.bottom ? -q.x : q.x;
      const [dx, dy] = rot === 90 ? [-q.y, u] : rot === 180 ? [-u, -q.y] : rot === 270 ? [q.y, -u] : [u, q.y];
      const [w, h] = flat ? [q.sy, q.sx] : [q.sx, q.sy];
      const kind: PadGeom["shape"] = q.round ? "circle" : "rect";
      const shape = (grow: number): CopperShape => {
        const [a, b] = [w / 2 + grow, h / 2 + grow];
        const centre: [number, number] = [px + dx, py + dy];
        if (q.round) return { core: { segment: [P(...centre), P(...centre)] }, radius: Math.round(a * MM) };
        return { core: { polygon: [P(centre[0] - a, centre[1] - b), P(centre[0] + a, centre[1] - b), P(centre[0] + a, centre[1] + b), P(centre[0] - a, centre[1] + b)] }, radius: 0 };
      };
      const net = `${refdes}.${q.number}`;
      if (!loose) for (const l of q.drill ? layers : [on]) copper.push({ kind: "pad", object_id: id, sub: q.number, layer: l, net, shape: shape(0) });
      if (!loose) for (const l of q.drill ? (["top", "bottom"] as const) : [on]) mask[l].push(shape(0.05));
      return { number: q.number, kind: q.drill ? "tht" : "smd", shape: kind, position: P(px + dx, py + dy), size_x: w * MM, size_y: h * MM, drill: q.drill ? q.drill * MM : null, slot: null, net: null };
    });
    if (!loose) {
      const start = textWidth(c.label, letter) / 2;
      silk[on].push(...text(c.label, px + (c.bottom ? start : -start), py - c.h / 2 - gap * 0.35 - letter, letter, c.bottom));
    }
    return { id, symbol_id: sid, refdes, side: on, position: P(px, py), half_w: (c.w / 2) * MM, half_h: (c.h / 2) * MM, pads };
  });
  const outline = loose ? [] : [P(0, -H), P(W, -H), P(W, 0), P(0, 0)];
  project.pcb.board.outline = outline;
  project.pcb.board.stackup = { board_thickness: 1.6 * MM, dielectric: "FR-4", layers: layers.map((layer, i) => ({ layer, kind: "signal" as const, copper_oz: 1, dielectric_after_um: i ? 0 : 1530, er: 4.4 })) };
  project.pcb.footprints = instances as unknown as typeof project.pcb.footprints;
  project.pcb.tracks = {};
  project.pcb.vias = {};
  project.pcb.zones = {};
  project.schematic.symbols = symbols as typeof project.schematic.symbols;
  project.manufacturing = { fabricator_profile: "generic", surface_finish: "ENIG", solder_mask_color: "Green", mask_expansion: 50_000 };
  (project as unknown as { library: unknown }).library = library;
  const geometry: BoardGeometry = {
    revision: project.revision, outline, cutouts: [], thickness: 1.6 * MM, copper, fill_views: [], holes: [], silk, mask, outline_mm: [], thickness_mm: 1.6, bodies: [], missing_models: [],
  };
  return { snap, geometry };
}
