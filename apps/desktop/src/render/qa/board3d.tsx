// A populated demo board for the 3D view's render QA (ADR-0086). Dev-server only: `render-qa.html
// ?view=3d` mounts the real viewer on it, and `e2e/render-qa.mjs` photographs it. The board and its
// geometry are made up here in the engine's own shapes; no engine runs in this page.
import { mockIPC } from "@tauri-apps/api/mocks";
import { useState } from "react";
import type { BoardGeometry, CopperItem, CopperLayer, CopperShape, PadGeom, Point, SilkStroke, Snapshot } from "../../types";
import { tuning } from "../../viewer3d/stage";
import { Viewer3D } from "../../viewer3d/Viewer3D";
import { REFERENCE_BOARDS, shieldBoard } from "../fixtures";
import { MM, P, text } from "./legend";
import { galleryBoard } from "./partsBoard";

const [W, H] = [64, 44];

interface Pad { n: string; x: number; y: number; w: number; h: number; drill?: number; shape?: PadGeom["shape"]; slot?: number }
interface Part { ref: string; name: string; value: string; category: string; height: number | null; x: number; y: number; rot?: 0 | 90 | 180 | 270; bottom?: boolean; pads: Pad[]; hw: number; hh: number }

const two = (half: number, w: number, h: number): Pad[] => [{ n: "1", x: -half, y: 0, w, h }, { n: "2", x: half, y: 0, w, h }];
const row = (count: number, pitch: number, size: number, drill: number): Pad[] => Array.from({ length: count }, (_, i) => ({ n: String(i + 1), x: 0, y: ((count - 1) / 2 - i) * pitch, w: size, h: size, drill, shape: i ? "circle" : "rect" }));
const dual = (perSide: number, pitch: number, at: number, w: number, h: number): Pad[] =>
  Array.from({ length: 2 * perSide }, (_, i) => (i < perSide ? { n: String(i + 1), x: -at, y: ((perSide - 1) / 2 - i) * pitch, w, h } : { n: String(i + 1), x: at, y: (i - perSide - (perSide - 1) / 2) * pitch, w, h }));
const quad = (perSide: number, pitch: number, at: number, len: number, wid: number): Pad[] =>
  [0, 1, 2, 3].flatMap((side) =>
    Array.from({ length: perSide }, (_, i): Pad => {
      const t = (i - (perSide - 1) / 2) * pitch;
      const n = String(side * perSide + i + 1);
      return side === 0 ? { n, x: -at, y: -t, w: len, h: wid } : side === 1 ? { n, x: t, y: -at, w: wid, h: len } : side === 2 ? { n, x: at, y: t, w: len, h: wid } : { n, x: -t, y: at, w: wid, h: len };
    }),
  );
const usb: Pad[] = [
  ...Array.from({ length: 12 }, (_, i): Pad => ({ n: `A${i + 1}`, x: i * 0.5 - 2.75, y: 3.7, w: 0.3, h: 1.1 })),
  ...[-4.32, 4.32].flatMap((x): Pad[] => [{ n: "S1", x, y: 3.1, w: 1, h: 2.1, drill: 0.6, shape: "oval", slot: 1.1 }, { n: "S1", x, y: -1.05, w: 1, h: 1.8, drill: 0.6, shape: "oval", slot: 0.8 }]),
];

const chip = (ref: string, x: number, y: number, value: string, rot: Part["rot"] = 0, bottom = false): Part => {
  const r = ref[0] === "R";
  return r
    ? { ref, name: "R_0603_1608Metric", value, category: "Resistor", height: 0.45, x, y, rot, bottom, pads: two(0.825, 0.8, 0.95), hw: 1.48, hh: 0.73 }
    : { ref, name: "C_0805_2012Metric", value, category: "Capacitor", height: 1.25, x, y, rot, bottom, pads: two(0.95, 1, 1.45), hw: 1.7, hh: 0.98 };
};
const led = (ref: string, x: number, y: number, value: string): Part => ({ ref, name: "LED_0603_1608Metric", value, category: "LED", height: 0.7, x, y, rot: 90, pads: two(0.79, 0.88, 0.95), hw: 1.48, hh: 0.73 });
const hole = (ref: string, x: number, y: number): Part => ({ ref, name: "MountingHole_3.2mm_M3_Pad", value: "", category: "", height: null, x, y, pads: [{ n: "1", x: 0, y: 0, w: 6, h: 6, drill: 3.2, shape: "circle" }], hw: 3.2, hh: 3.2 });

const PARTS: Part[] = [
  { ref: "U1", name: "LQFP-48_7x7mm_P0.5mm", value: "STM32G431", category: "MCU", height: 1.6, x: 32, y: 22, pads: quad(12, 0.5, 4.16, 1.475, 0.3), hw: 5.2, hh: 5.2 },
  { ref: "U2", name: "SOIC-8_3.9x4.9mm_P1.27mm", value: "TCAN1042", category: "Interface", height: 1.75, x: 46, y: 27, pads: dual(4, 1.27, 2.475, 1.95, 0.6), hw: 3.7, hh: 2.7 },
  { ref: "U3", name: "SOT-23-5", value: "AP2112K", category: "Regulator", height: 1.45, x: 17, y: 30, pads: dual(3, 0.95, 1.1375, 1.325, 0.6).filter((p) => p.n !== "5"), hw: 2.05, hh: 1.75 },
  { ref: "U4", name: "QFN-16-1EP_3x3mm_P0.5mm", value: "ICM42688", category: "Sensor", height: 0.9, x: 21, y: 13, pads: [...quad(4, 0.5, 1.45, 0.8, 0.25), { n: "17", x: 0, y: 0, w: 1.7, h: 1.7 }], hw: 2.1, hh: 2.1 },
  { ref: "J1", name: "USB_C_Receptacle_GCT_USB4105", value: "USB-C", category: "Connector", height: 3.2, x: 3.4, y: 22, rot: 270, pads: usb, hw: 5.3, hh: 4.8 },
  { ref: "J2", name: "PinHeader_1x06_P2.54mm_Vertical", value: "SWD", category: "Connector", height: 8.5, x: 32, y: 40, rot: 90, pads: row(6, 2.54, 1.7, 1), hw: 1.8, hh: 8.1 },
  { ref: "J3", name: "JST_PH_B4B-PH-K_1x04_P2.00mm_Vertical", value: "I2C", category: "Connector", height: 6, x: 18, y: 4.6, rot: 90, pads: row(4, 2, 1.2, 0.75), hw: 2.5, hh: 5.2 },
  { ref: "J4", name: "TerminalBlock_Phoenix_MKDS-1,5-2_P5.08mm", value: "CAN", category: "Connector", height: null, x: 57.5, y: 27, rot: 90, pads: two(2.54, 2.6, 2.6).map((p) => ({ ...p, drill: 1.3 })), hw: 5.3, hh: 5 },
  { ref: "C1", name: "CP_Elec_6.3x5.4", value: "100uF", category: "Capacitor", height: 5.4, x: 17, y: 37.5, pads: two(2.7, 3.5, 1.6), hw: 4.8, hh: 3.5 },
  { ref: "L1", name: "L_Bourns_SRN6045", value: "10uH", category: "Inductor", height: 4.5, x: 46, y: 14, pads: two(2.2, 1.9, 5.6), hw: 3.3, hh: 3.3 },
  { ref: "D1", name: "D_SMA", value: "SS34", category: "Diode", height: 2.3, x: 46, y: 7.5, rot: 180, pads: two(2, 2.5, 1.8), hw: 3.5, hh: 1.75 },
  { ref: "Y1", name: "Crystal_SMD_3225-4Pin_3.2x2.5mm", value: "8 MHz", category: "Crystal", height: 0.8, x: 31, y: 12.6, pads: [{ n: "1", x: -1.1, y: -0.85, w: 1.4, h: 1.2 }, { n: "2", x: 1.1, y: -0.85, w: 1.4, h: 1.2 }, { n: "3", x: 1.1, y: 0.85, w: 1.4, h: 1.2 }, { n: "4", x: -1.1, y: 0.85, w: 1.4, h: 1.2 }], hw: 2.1, hh: 1.75 },
  { ref: "SW1", name: "SW_Tactile_6x6mm_THT", value: "RESET", category: "Switch", height: 5, x: 32, y: 4.8, pads: [[-3.25, 2.25], [3.25, 2.25], [-3.25, -2.25], [3.25, -2.25]].map(([x, y], i) => ({ n: String((i % 2) + 1), x, y, w: 2, h: 2, drill: 1.1, shape: "circle" as const })), hw: 4.6, hh: 3.6 },
  ...["10k", "4k7", "330", "10k", "22"].map((v, i) => chip(`R${i + 1}`, 39.5, 15 + i * 1.9, v)),
  ...[0, 1, 2].map((i) => chip(`C${i + 2}`, 24.5, 19.5 + i * 2.6, "100n", 90)),
  chip("C5", 21, 25.5, "10uF"),
  chip("C6", 32, 30.5, "100n"),
  chip("R6", 26, 13, "0", 90),
  led("D2", 53, 38, "Green"),
  led("D3", 50.5, 38, "Red"),
  led("D4", 48, 38, "Blue"),
  ...[0, 1, 2, 3].map((i) => chip(i % 2 ? `R${7 + i}` : `C${7 + i}`, 28 + i * 4, 24, i % 2 ? "120" : "1u", 0, true)),
  hole("H1", 4, 40),
  hole("H2", 60, 40),
  hole("H3", 4, 4),
  hole("H4", 60, 4),
];

const placed = (p: Part, x: number, y: number): [number, number] => {
  const u = p.bottom ? -x : x;
  const [a, b] = p.rot === 90 ? [-y, u] : p.rot === 180 ? [-u, -y] : p.rot === 270 ? [y, -u] : [u, y];
  return [p.x + a, p.y + b];
};

function makeBoard(): { snap: Snapshot; geometry: BoardGeometry } {
  const snap = structuredClone(REFERENCE_BOARDS[0].build());
  const { project } = snap;
  const revision = project.revision;
  const copper: CopperItem[] = [];
  const mask: { top: CopperShape[]; bottom: CopperShape[] } = { top: [], bottom: [] };
  const silk: { top: SilkStroke[]; bottom: SilkStroke[] } = { top: [], bottom: [] };
  const library: Record<string, unknown> = {};
  const symbols: Record<string, unknown> = {};
  const instances: Record<string, unknown> = {};
  const at = new Map<string, [number, number]>();
  const layers: CopperLayer[] = ["top", { inner: 1 }, { inner: 2 }, "bottom"];

  const shape = (kind: PadGeom["shape"], x: number, y: number, w: number, h: number, grow = 0): CopperShape => {
    const [a, b] = [w / 2 + grow, h / 2 + grow];
    if (kind === "rect") return { core: { polygon: [P(x - a, y - b), P(x + a, y - b), P(x + a, y + b), P(x - a, y + b)] }, radius: 0 };
    const r = Math.min(a, b);
    return { core: { segment: [P(x - a + r, y - b + r), P(x + a - r, y + b - r)] }, radius: Math.round(r * MM) };
  };

  snap.geometry.footprints = PARTS.map((p) => {
    const id = `fp_${p.ref}`;
    const side = p.bottom ? ("bottom" as const) : ("top" as const);
    const turned = p.rot === 90 || p.rot === 270;
    library[`lib_${p.name}`] = { id: `lib_${p.name}`, name: p.name, category: p.category, footprint: { name: p.name, body_height: p.height === null ? null : p.height * MM }, mpn: null };
    symbols[`sym_${p.ref}`] = { id: `sym_${p.ref}`, value: p.value };
    instances[id] = { id, symbol_id: `sym_${p.ref}`, component_id: `lib_${p.name}`, refdes: p.ref, position: P(p.x, p.y), rotation: `R${p.rot ?? 0}`, side, locked: false };
    const [hw, hh] = turned ? [p.hh, p.hw] : [p.hw, p.hh];
    const pads = p.pads.map((q): PadGeom => {
      const [x, y] = placed(p, q.x, q.y);
      const [w, h] = turned ? [q.h, q.w] : [q.w, q.h];
      const kind = q.shape ?? "rect";
      at.set(`${p.ref}.${q.n}`, [x, y]);
      for (const l of q.drill ? layers : [side]) copper.push({ kind: "pad", object_id: id, sub: q.n, layer: l, net: `${p.ref}.${q.n}`, shape: shape(kind, x, y, w, h) });
      for (const s of q.drill ? (["top", "bottom"] as const) : [side]) mask[s].push(shape(kind, x, y, w, h, 0.05));
      const reach = (q.slot ?? 0) / 2;
      return { number: q.n, kind: q.drill ? "tht" : "smd", shape: kind, position: P(x, y), size_x: w * MM, size_y: h * MM, drill: q.drill ? q.drill * MM : null, slot: q.slot ? (turned ? [P(x - reach, y), P(x + reach, y)] : [P(x, y - reach), P(x, y + reach)]) : null, net: null };
    });
    if (p.ref[0] !== "H") {
      // Corner ticks of the body, a pin 1 dot and the reference.
      for (const [sx, sy] of [[1, 1], [-1, 1], [-1, -1], [1, -1]]) {
        const [cx, cy] = [p.x + sx * (hw + 0.1), p.y + sy * (hh + 0.1)];
        const t = Math.min(0.8, hw * 0.4, hh * 0.4);
        silk[side].push({ a: P(cx, cy), b: P(cx - sx * t, cy), width: 120_000 }, { a: P(cx, cy), b: P(cx, cy - sy * t), width: 120_000 });
      }
      const one = placed(p, -p.hw - 0.35, p.pads[0].y);
      if (p.pads.length > 2) silk[side].push({ a: P(...one), b: P(...one), width: 350_000 });
      silk[side].push(...text(p.ref, p.bottom ? p.x + hw : p.x - hw, p.y + hh + 0.35, 1, p.bottom));
    }
    return { id, symbol_id: `sym_${p.ref}`, refdes: p.ref, side, position: P(p.x, p.y), half_w: hw * MM, half_h: hh * MM, pads };
  });

  const track = (net: string, layer: CopperLayer, width: number, ...pts: [number, number][]) =>
    pts.slice(1).forEach((b, i) => copper.push({ kind: "track", object_id: `t_${net}_${i}`, sub: "", layer, net, shape: { core: { segment: [P(...pts[i]), P(...b)] }, radius: (width / 2) * MM } }));
  const vias: { id: string; at: Point }[] = [];
  const via = (x: number, y: number, net: string) => {
    const id = `via_${vias.length}`;
    vias.push({ id, at: P(x, y) });
    for (const l of layers) copper.push({ kind: "via", object_id: id, sub: "", layer: l, net, shape: { core: { segment: [P(x, y), P(x, y)] }, radius: 300_000 } });
  };
  /** 45 degrees first, then straight. */
  const link = (from: string, to: string, width: number, layer: CopperLayer = "top") => {
    const [a, b] = [at.get(from), at.get(to)];
    if (!a || !b) return;
    const d = Math.min(Math.abs(b[0] - a[0]), Math.abs(b[1] - a[1]));
    track(from, layer, width, a, [a[0] + Math.sign(b[0] - a[0]) * d, a[1] + Math.sign(b[1] - a[1]) * d], b);
  };
  [["U1.25", "R1.1"], ["U1.27", "R2.1"], ["U1.29", "R3.1"], ["U1.31", "R4.1"], ["U1.33", "R5.1"], ["R4.2", "U2.1"], ["R5.2", "U2.2"], ["U1.2", "C2.1"], ["U1.6", "C3.1"], ["U1.10", "C4.2"], ["U1.16", "Y1.4"], ["U1.18", "Y1.3"], ["U1.42", "C6.1"], ["U4.9", "R6.1"]].forEach(([a, b]) => link(a, b, 0.2));
  [["U2.7", "J4.1"], ["U2.6", "J4.2"], ["U3.6", "C1.1"], ["L1.2", "D1.1"]].forEach(([a, b]) => link(a, b, 0.6));
  // Fan-out: short stubs from the MCU to vias, then long bottom tracks.
  for (let i = 0; i < 6; i++) {
    const [x, y] = [29.75 + i * 0.9, 34.4 - (i % 2) * 0.9];
    via(x, y, `N${i}`);
    track(`N${i}`, "top", 0.2, [x, y], [x, 36.5], [32 + (i - 2.5) * 2.54, 38.5], [32 + (i - 2.5) * 2.54, 40]);
    track(`N${i}`, "bottom", 0.2, [x, y], [x, 20 - i * 0.5], [x - 8, 12 - i * 0.5], [12, 12 - i * 0.5], [10 + i * 0.4, 10 - i * 0.5]);
  }
  for (let i = 0; i < 90; i++) {
    const [x, y] = [3 + ((i * 7.31) % 58), 2.2 + ((i * 11.17) % 39.6)];
    const clear = PARTS.every((p) => p.pads.every((q) => Math.hypot(...placed(p, q.x, q.y).map((v, k) => v - [x, y][k])) > Math.max(q.w, q.h) / 2 + 0.9));
    if (clear) via(x, y, "GND");
  }

  // Heat vias under the sensor, in the pad itself.
  for (const dx of [-0.5, 0.5]) for (const dy of [-0.5, 0.5]) via(21 + dx, 13 + dy, "U4.17");
  // A bar of the ground pour left free of mask, half over a clearance gap.
  mask.top.push(shape("rect", 12, 26, 5, 1.6));

  // GND pours: the raster minus everything on another net, with clearance.
  const pitch = 0.1;
  const [nx, ny] = [Math.round(W / pitch), Math.round(H / pitch)];
  const fill_views = layers.map((layer, li) => {
    const free = new Uint8Array(nx * ny).fill(1);
    for (const it of copper) {
      if (JSON.stringify(it.layer) !== JSON.stringify(layer) || it.net === "GND") continue;
      const pts = "polygon" in it.shape.core ? it.shape.core.polygon : it.shape.core.segment;
      const [a, b] = "polygon" in it.shape.core ? [pts[0], pts[2]] : [pts[0], pts[1]];
      const reach = it.shape.radius / MM + 0.25;
      const [x0, x1] = [Math.min(a.x, b.x) / MM, Math.max(a.x, b.x) / MM];
      const [y0, y1] = [Math.min(a.y, b.y) / MM, Math.max(a.y, b.y) / MM];
      const [dx, dy] = [(b.x - a.x) / MM, (b.y - a.y) / MM];
      for (let j = Math.max(0, Math.floor((y0 - reach) / pitch)); j < Math.min(ny, Math.ceil((y1 + reach) / pitch)); j++)
        for (let i = Math.max(0, Math.floor((x0 - reach) / pitch)); i < Math.min(nx, Math.ceil((x1 + reach) / pitch)); i++) {
          const [x, y] = [(i + 0.5) * pitch, (j + 0.5) * pitch];
          let d: number;
          if ("polygon" in it.shape.core) d = Math.hypot(Math.max(x0 - x, 0, x - x1), Math.max(y0 - y, 0, y - y1));
          else {
            const t = Math.min(Math.max(((x - a.x / MM) * dx + (y - a.y / MM) * dy) / (dx * dx + dy * dy || 1), 0), 1);
            d = Math.hypot(x - a.x / MM - t * dx, y - a.y / MM - t * dy);
          }
          if (d < reach) free[j * nx + i] = 0;
        }
    }
    const rects: [number, number, number, number][] = [];
    const m = 5; // half a millimetre back from the board edge
    for (let j = m; j < ny - m; j++)
      for (let i = m; i < nx - m; i++) {
        if (!free[j * nx + i]) continue;
        const from = i;
        while (i < nx - m && free[j * nx + i]) i++;
        rects.push([from, j, i, j + 1].map((v) => Math.round(v * pitch * MM)) as [number, number, number, number]);
      }
    return { zone_id: `z${li}`, layer, net: "GND", islands: 1, removed_islands: 0, filled_area_mm2: 0, pitch: pitch * MM, rects };
  });

  const corner = (x: number, y: number, from: number) => Array.from({ length: 9 }, (_, i) => P(x + 3 * Math.cos(((from + i / 8) * Math.PI) / 2), y + 3 * Math.sin(((from + i / 8) * Math.PI) / 2)));
  const outline = [...corner(W - 3, H - 3, 0), ...corner(3, H - 3, 1), ...corner(3, 3, 2), ...corner(W - 3, 3, 3)];
  const cutouts = [[P(52, 17), P(60, 17), P(60, 18.6), P(52, 18.6)]];
  silk.top.push(...text("EAK 3D", 42, 32.4, 2));
  silk.bottom.push(...text("EAK 3D", 40, 34, 3, true));

  project.pcb.board.outline = outline;
  project.pcb.board.stackup = {
    board_thickness: 1.6 * MM,
    dielectric: "FR-4",
    layers: [[210, "signal"], [1065, "plane"], [210, "plane"], [0, "signal"]].map(([gap, kind], i) => ({ layer: layers[i], kind: kind as "signal", copper_oz: i % 3 ? 0.5 : 1, dielectric_after_um: gap as number, er: 4.4 })),
  };
  project.pcb.footprints = instances as unknown as typeof project.pcb.footprints;
  project.pcb.tracks = {};
  project.pcb.vias = {};
  project.pcb.zones = {};
  project.schematic.symbols = symbols as typeof project.schematic.symbols;
  project.manufacturing = { fabricator_profile: "generic", surface_finish: "ENIG", solder_mask_color: "Green", mask_expansion: 50_000 };
  (project as unknown as { library: unknown }).library = library;
  const geometry: BoardGeometry = {
    revision,
    outline,
    cutouts,
    thickness: 1.6 * MM,
    copper,
    fill_views,
    holes: [
      ...vias.map((v) => ({ object_id: v.id, pad: "", label: v.id, center: v.at, drill: 300_000, net: "GND" })),
      // Bare locating holes, one of them a slot.
      { object_id: "npth1", pad: "MP1", label: "MP1", center: P(56, 10), drill: 2 * MM, net: "", plated: false },
      { object_id: "npth2", pad: "MP2", label: "MP2", center: P(52, 10), drill: 1.2 * MM, net: "", plated: false, ends: [P(52, 9), P(52, 11)] as [Point, Point] },
    ],
    silk,
    mask,
    outline_mm: [],
    thickness_mm: 1.6,
    bodies: [],
    missing_models: PARTS.filter((p) => p.height === null && p.ref[0] !== "H").map((p) => p.ref),
  };
  return { snap, geometry };
}

/** The board `nx` by `ny` times side by side, for load figures at the size of a real product. */
function tiled({ snap, geometry }: ReturnType<typeof makeBoard>, nx: number, ny: number): ReturnType<typeof makeBoard> {
  const many = structuredClone({ snap, geometry });
  const { pcb } = many.snap.project;
  const g = many.geometry;
  const outline = [P(0, 0), P(W * nx, 0), P(W * nx, H * ny), P(0, H * ny)];
  pcb.board.outline = g.outline = outline;
  for (let c = 1; c < nx * ny; c++) {
    const [dx, dy] = [(c % nx) * W * MM, Math.floor(c / nx) * H * MM];
    const move = <T,>(v: T): T => {
      if (Array.isArray(v)) return v.map(move) as T;
      if (v === null || typeof v !== "object") return v;
      const o = Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k.endsWith("id") && typeof x === "string" && !x.startsWith("sym_") && !x.startsWith("lib_") ? `${x}_${c}` : move(x)])) as Record<string, unknown>;
      if (typeof o.x === "number" && typeof o.y === "number") [o.x, o.y] = [o.x + dx, o.y + dy];
      return o as T;
    };
    g.copper.push(...move(geometry.copper));
    g.holes.push(...move(geometry.holes));
    g.cutouts.push(...move(geometry.cutouts));
    for (const side of ["top", "bottom"] as const) {
      g.silk[side].push(...move(geometry.silk[side]));
      g.mask?.[side].push(...move(geometry.mask?.[side] ?? []));
    }
    // One fill per copy: the ground zone of every tile is its own zone.
    const shift = (ring: [number, number][]) => ring.map(([x, y]) => [x + dx, y + dy] as [number, number]);
    g.fill_views.push(...geometry.fill_views.map((f) => ({ ...f, zone_id: `${f.zone_id}_${c}`, rects: f.rects.map(([x0, y0, x1, y1]) => [x0 + dx, y0 + dy, x1 + dx, y1 + dy] as [number, number, number, number]), polygons: f.polygons?.map((g) => ({ outer: shift(g.outer), holes: g.holes.map(shift) })) })));
    many.snap.geometry.footprints.push(...move(snap.geometry.footprints));
    for (const [id, f] of Object.entries(snap.project.pcb.footprints)) pcb.footprints[`${id}_${c}`] = move(f);
  }
  return many;
}

/** The shield can board (`fixtures.ts`) with its pads and tracks as engine copper. */
function shieldDemo(): ReturnType<typeof makeBoard> {
  const snap = shieldBoard();
  const { project } = snap;
  project.manufacturing = { fabricator_profile: "generic", surface_finish: "ENIG", solder_mask_color: "Green", mask_expansion: 50_000 };
  const pads = snap.geometry.footprints.flatMap((f) =>
    f.pads.map((p) => {
      const at = (grow: number): CopperShape => {
        const [a, b] = [p.size_x / 2 + grow, p.size_y / 2 + grow];
        const { x, y } = p.position;
        return { core: { polygon: [{ x: x - a, y: y - b }, { x: x + a, y: y - b }, { x: x + a, y: y + b }, { x: x - a, y: y + b }] }, radius: 0 };
      };
      return { f, p, side: p.side ?? f.side, at };
    }),
  );
  const copper: CopperItem[] = [
    ...pads.map(({ f, p, side, at }): CopperItem => ({ kind: "pad", object_id: f.id, sub: p.number, layer: side, net: p.net ?? "", shape: at(0) })),
    ...Object.values(project.pcb.tracks).map((t): CopperItem => ({ kind: "track", object_id: t.id, sub: "", layer: t.layer, net: t.net, shape: { core: { segment: [t.a, t.b] }, radius: t.width / 2 } })),
  ];
  const mask = (side: "top" | "bottom") => pads.filter((q) => q.side === side).map((q) => q.at(50_000));
  const geometry: BoardGeometry = {
    revision: project.revision, outline: project.pcb.board.outline, cutouts: [], thickness: 1.6 * MM, copper, fill_views: [], holes: [], silk: { top: [], bottom: [] },
    mask: { top: mask("top"), bottom: mask("bottom") }, outline_mm: [], thickness_mm: 1.6, bodies: [], missing_models: [],
  };
  return { snap, geometry };
}

/** The real viewer on the demo board. `tiles` repeats it. `look` picks mask and finish; `fast` skips the GPU speed test (CI has no GPU);
 * `parts` shows the shield can board ("shield") or one page of the parts gallery instead, `loose` without its board. */
export function Board3dPage({ mask, finish, fast, tiles, parts = null, loose = false }: { mask: string | null; finish: string | null; fast: boolean; tiles: [number, number] | null; parts?: string | null; loose?: boolean }) {
  const [selected, setSelected] = useState<string | null>(null);
  const [project] = useState(() => {
    if (fast) tuning.slowFrameMs = Infinity;
    const { snap, geometry } = parts === "shield" ? shieldDemo() : parts ? galleryBoard(parts, loose) : tiles ? tiled(makeBoard(), ...tiles) : makeBoard();
    const m = snap.project.manufacturing;
    if (m && mask) m.solder_mask_color = mask;
    if (m && finish) m.surface_finish = finish;
    mockIPC((cmd) => {
      if (cmd === "current_project") return snap;
      if (cmd === "board_geometry") return geometry;
      throw new Error(`not available on the QA page: ${cmd}`);
    });
    return snap.project;
  });
  return <Viewer3D projectId={project.id} revision={project.revision} active selected={selected} onSelect={setSelected} />;
}
