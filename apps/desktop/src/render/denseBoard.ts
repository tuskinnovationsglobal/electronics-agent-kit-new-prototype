// A dense synthetic 6-layer board for picking, pour and render QA at scale: 675 parts on both sides,
// more than 5,000 tracks at every angle in tight bundles and long buses, 1,400 vias, 100 zones (a pour
// or plane on every layer and small islands in it) and hundreds of airwires. Every part's courtyard and
// every pour covers tracks, but copper of one layer never overlaps, so each track has one right answer.
import { layerKey, padSide } from "../layers";
import type { CopperLayer, FillPolygon, FillView, PadGeom, Point, Snapshot, Track, Via, Zone } from "../types";
import { segDist } from "./geometry";
import { simplifyRing } from "./pour";
import type { Pt } from "./types";

const MM = 1_000_000;
const nm = (v: number) => Math.round(v * MM);
const pt = (x: number, y: number): Point => ({ x: nm(x), y: nm(y) });

export const DENSE_W = 150;
export const DENSE_H = 125;
export const DENSE_ORDER: CopperLayer[] = ["top", { inner: 1 }, { inner: 2 }, { inner: 3 }, { inner: 4 }, "bottom"];
export const DENSE_SIGNAL: CopperLayer[] = ["top", { inner: 2 }, "bottom"];
const PLANES = new Set(["in1", "in3", "in4"]);

/** Lattice: bundles of tracks sit in cells, pads and vias on cell corners. */
const CELL = 2.4;
const COLS = 62;
const ROWS = 44;
const X0 = 0.6;
const Y0 = 12;
const TRACK_W = 0.127;

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function denseBoard(seed = 11): Snapshot {
  const r = rng(seed);
  const net = () => {
    const k = r();
    return k < 0.1 ? "GND" : k < 0.14 ? "+3V3" : `N${Math.floor(r() * 500)}`;
  };
  const corner = (c: number, row: number): Pt => [X0 + c * CELL, Y0 + row * CELL];
  const taken = new Set<string>();
  const footprints: Snapshot["project"]["pcb"]["footprints"] = {};
  const geoms: Snapshot["geometry"]["footprints"] = [];
  const part = (refdes: string, component_id: string, side: "top" | "bottom", x: number, y: number, hw: number, hh: number, pads: PadGeom[]) => {
    const base = { id: `fp_${refdes}`, symbol_id: `sym_${refdes}`, refdes, side, position: pt(x, y) };
    footprints[base.id] = { ...base, component_id, rotation: "R0", locked: false };
    geoms.push({ ...base, half_w: nm(hw), half_h: nm(hh), pads });
  };
  const smd = (n: number, x: number, y: number, s: number): PadGeom => ({ number: String(n), kind: "smd", shape: "rect", position: pt(x, y), size_x: nm(s), size_y: nm(s), drill: null, net: net() });

  // 12 large area-array parts whose courtyards cover dozens of tracks.
  for (let j = 0; j < 3; j++)
    for (let k = 0; k < 4; k++) {
      const [c0, r0] = [4 + k * 14, 4 + j * 14];
      const pads: PadGeom[] = [];
      for (let a = 0; a < 6; a++)
        for (let b = 0; b < 6; b++) {
          taken.add(`${c0 + a},${r0 + b}`);
          const [x, y] = corner(c0 + a, r0 + b);
          pads.push(smd(pads.length + 1, x, y, 0.5));
        }
      const [x, y] = corner(c0 + 2.5, r0 + 2.5);
      part(`U${j * 4 + k + 1}`, "BGA36", k % 2 ? "bottom" : "top", x, y, 8, 8, pads);
    }
  // 8 through-hole headers along the lower edge.
  for (let k = 0; k < 8; k++) {
    const x = 12 + k * 18;
    const pads = Array.from({ length: 6 }, (_, i): PadGeom => ({ number: String(i + 1), kind: "tht", shape: "circle", position: pt(x + (i - 2.5) * 2.54, 5.5), size_x: nm(1.7), size_y: nm(1.7), drill: nm(1), net: net() }));
    part(`J${k + 1}`, "HDR1x6", "top", x, 5.5, 8, 1.6, pads);
  }
  // The free corners, in random order: 1,400 vias, then 655 chip parts on both sides.
  const free: Pt[] = [];
  for (let c = 1; c < COLS; c++) for (let row = 1; row < ROWS; row++) if (!taken.has(`${c},${row}`)) free.push(corner(c, row));
  for (let i = free.length - 1; i > 0; i--) {
    const j = Math.floor(r() * (i + 1));
    [free[i], free[j]] = [free[j], free[i]];
  }
  const vias: Record<string, Via> = {};
  free.slice(0, 1400).forEach(([x, y], i) => (vias[`v${i}`] = { id: `v${i}`, position: pt(x, y), drill: nm(0.25), diameter: nm(0.5), net: net() }));
  free.slice(1400, 2055).forEach(([x, y], i) => part(`R${i + 1}`, "R_0402", r() < 0.35 ? "bottom" : "top", x, y, 1.1, 0.6, [smd(1, x - 0.5, y, 0.5), smd(2, x + 0.5, y, 0.5)]));

  // Tracks: bundles of three at a random angle in a cell, and twelve long, slightly sloping lines.
  const tracks: Record<string, Track> = {};
  let made = 0;
  const track = (layer: CopperLayer, a: Pt, b: Pt) => {
    const id = `t_${layerKey(layer)}_${made++}`;
    tracks[id] = { id, layer, width: nm(TRACK_W), a: pt(...a), b: pt(...b), net: net() };
  };
  for (const layer of DENSE_SIGNAL) {
    for (let c = 0; c < COLS; c++)
      for (let row = 0; row < ROWS; row++) {
        if (r() > 0.24) continue;
        const [x, y] = corner(c + 0.5, row + 0.5);
        const ang = r() * Math.PI;
        const [ux, uy] = [Math.cos(ang), Math.sin(ang)];
        for (const off of [-0.25, 0, 0.25]) track(layer, [x - ux * 0.8 - uy * off, y - uy * 0.8 + ux * off], [x + ux * 0.8 - uy * off, y + uy * 0.8 + ux * off]);
      }
    for (let i = 0; i < 12; i++) track(layer, [5, 118.6 + i * 0.3], [145, 119.4 + i * 0.3]);
  }

  // A pour or plane over the whole board on every layer, and 94 islands of other nets.
  const zones: Record<string, Zone> = {};
  const zone = (id: string, layer: CopperLayer, n: string, x0: number, y0: number, x1: number, y1: number) =>
    (zones[id] = { id, layer, net: n, outline: [pt(x0, y0), pt(x1, y0), pt(x1, y1), pt(x0, y1)], clearance: nm(0.2) });
  for (const l of DENSE_ORDER) zone(`pour_${layerKey(l)}`, l, layerKey(l) === "in2" || layerKey(l) === "in3" ? "+3V3" : "GND", 1, 1, DENSE_W - 1, DENSE_H - 1);
  for (let i = 0; i < 94; i++) {
    const k = Math.floor(i / 6);
    const [x, y] = [14 + (k % 4) * 36, 20 + Math.floor(k / 4) * 26];
    zone(`isl_${i}`, DENSE_ORDER[i % 6], `N${i}`, x, y, x + 4.5, y + 4.5);
  }

  return {
    project: {
      schema_version: 1,
      id: "prj_dense",
      name: "dense-six-layer",
      revision: 1,
      schematic: { sheets: {}, symbols: {}, wires: {}, labels: {}, no_connects: {} },
      pcb: {
        board: {
          outline: [pt(0, 0), pt(DENSE_W, 0), pt(DENSE_W, DENSE_H), pt(0, DENSE_H)],
          stackup: {
            layers: DENSE_ORDER.map((layer, i) => ({ layer, kind: PLANES.has(layerKey(layer)) ? "plane" : "signal", copper_oz: 1, dielectric_after_um: i === 5 ? 0 : 278, er: 4.5 })),
            board_thickness: nm(1.6),
            dielectric: "FR-4",
          },
        },
        footprints,
        tracks,
        vias,
        zones,
      },
    },
    dir: null,
    can_undo: false,
    can_redo: false,
    blocked: null,
    recovery: { reconciled: [], torn_temp_file_removed: false },
    geometry: { symbols: [], footprints: geoms },
  };
}

/** Open connections: pads of one net joined in a chain, `count` in all. */
export function denseAirwires(s: Snapshot, count = 400): [string, Point, Point][] {
  const last = new Map<string, Point>();
  const out: [string, Point, Point][] = [];
  for (const f of s.geometry.footprints)
    for (const p of f.pads) {
      if (!p.net || !p.net.startsWith("N") || out.length >= count) continue;
      const from = last.get(p.net);
      if (from) out.push([p.net, from, p.position]);
      last.set(p.net, p.position);
    }
  return out;
}

const PITCH = 300_000;
/**
 * Engine-shaped fills: a 0.3 mm raster (what the engine uses at this size) of each zone less the
 * clearance around copper of other nets, as rectangles (runs per row, extended while they repeat) and
 * as polygons: the outline of the cells with the steps taken off, within 0.4 of a cell.
 */
export function denseFills(s: Snapshot): FillView[] {
  const { zones, tracks, vias } = s.project.pcb;
  const all = Object.values(zones);
  const area = (z: Zone) => (z.outline[2].x - z.outline[0].x) * (z.outline[2].y - z.outline[0].y);
  return all.map((z): FillView => {
    const lk = layerKey(z.layer);
    const [o, , e] = z.outline;
    const cols = Math.floor((e.x - o.x) / PITCH);
    const rows = Math.floor((e.y - o.y) / PITCH);
    const cells = new Uint8Array(cols * rows).fill(1);
    /** Clear every cell whose centre is nearer than the clearance to a box (rounded) or a segment. */
    const cut = (net: string | null, a: Point, b: Point, hw: number, hh: number, round: boolean) => {
      if (net === z.net) return;
      const gap = z.clearance;
      const c0 = Math.max(0, Math.floor((Math.min(a.x, b.x) - hw - gap - o.x) / PITCH));
      const c1 = Math.min(cols - 1, Math.ceil((Math.max(a.x, b.x) + hw + gap - o.x) / PITCH));
      const r0 = Math.max(0, Math.floor((Math.min(a.y, b.y) - hh - gap - o.y) / PITCH));
      const r1 = Math.min(rows - 1, Math.ceil((Math.max(a.y, b.y) + hh + gap - o.y) / PITCH));
      for (let row = r0; row <= r1; row++)
        for (let c = c0; c <= c1; c++) {
          const x = o.x + (c + 0.5) * PITCH;
          const y = o.y + (row + 0.5) * PITCH;
          const d = round ? segDist(x, y, [a.x, a.y], [b.x, b.y]) - hw : Math.hypot(Math.max(0, Math.abs(x - a.x) - hw), Math.max(0, Math.abs(y - a.y) - hh));
          if (d < gap) cells[row * cols + c] = 0;
        }
    };
    for (const f of s.geometry.footprints) for (const p of f.pads) if (p.kind === "tht" || padSide(f, p) === lk) cut(p.net, p.position, p.position, p.size_x / 2, p.size_y / 2, p.kind === "tht");
    for (const t of Object.values(tracks)) if (layerKey(t.layer) === lk) cut(t.net, t.a, t.b, t.width / 2, t.width / 2, true);
    for (const v of Object.values(vias)) cut(v.net, v.position, v.position, v.diameter / 2, v.diameter / 2, true);
    for (const q of all)
      if (q.id !== z.id && layerKey(q.layer) === lk && area(q) < area(z)) {
        const [a, , b] = q.outline;
        const mid = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
        cut(q.net, mid, mid, (b.x - a.x) / 2, (b.y - a.y) / 2, false);
      }
    const rects: FillView["rects"] = [];
    let open = new Map<string, [number, number, number]>();
    let filled = 0;
    for (let row = 0; row <= rows; row++) {
      const next = new Map<string, [number, number, number]>();
      for (let c = 0; row < rows && c < cols; c++) {
        if (!cells[row * cols + c]) continue;
        const from = c;
        while (c < cols && cells[row * cols + c]) c++;
        filled += c - from;
        next.set(`${from},${c}`, open.get(`${from},${c}`) ?? [from, c, row]);
      }
      for (const [k, [c0, c1, from]] of open) if (!next.has(k)) rects.push([o.x + c0 * PITCH, o.y + from * PITCH, o.x + c1 * PITCH, o.y + row * PITCH]);
      open = next;
    }
    const polygons = cellPolygons(cells, cols, rows, o, PITCH);
    return { zone_id: z.id, layer: z.layer, net: z.net, islands: polygons.length, removed_islands: 0, filled_area_mm2: filled * 0.09, pitch: PITCH, rects, polygons };
  });
}

/** Stand-in for the engine's polygons on synthetic boards: the filled cells' outline with the steps taken off. */
export function cellPolygons(cells: Uint8Array, cols: number, rows: number, o: Point, pitch: number): FillPolygon[] {
  const rings = cellRings(cells, cols, rows).map((r) => simplifyRing(r, 0.4).map(([c, row]): Pt => [Math.round(o.x + c * pitch), Math.round(o.y + row * pitch)]));
  const turn = (r: Pt[]) => r.reduce((t, [x, y], i) => t + x * r[(i + 1) % r.length][1] - r[(i + 1) % r.length][0] * y, 0);
  const holes = rings.filter((r) => turn(r) < 0);
  // Which piece a cut-out belongs to changes no drawing and no pick: all are listed with the first.
  return rings.filter((r) => turn(r) > 0).map((outer, i) => ({ outer, holes: i ? [] : holes }));
}

/** The edges of the filled cells as closed rings in cell units, copper on the left: outer edges counter-clockwise. */
function cellRings(cells: Uint8Array, cols: number, rows: number): Pt[][] {
  const at = (c: number, r: number) => c >= 0 && r >= 0 && c < cols && r < rows && cells[r * cols + c] === 1;
  const w = cols + 1;
  /** Edges by start corner; two start at a corner where cells touch diagonally. */
  const next = new Map<number, number[]>();
  const add = (c0: number, r0: number, c1: number, r1: number) => {
    const k = r0 * w + c0;
    next.set(k, [...(next.get(k) ?? []), r1 * w + c1]);
  };
  for (let r = 0; r < rows; r++)
    for (let c = 0; c < cols; c++) {
      if (!at(c, r)) continue;
      if (!at(c, r - 1)) add(c, r, c + 1, r);
      if (!at(c + 1, r)) add(c + 1, r, c + 1, r + 1);
      if (!at(c, r + 1)) add(c + 1, r + 1, c, r + 1);
      if (!at(c - 1, r)) add(c, r + 1, c, r);
    }
  const rings: Pt[][] = [];
  const pos = (k: number): Pt => [k % w, Math.floor(k / w)];
  for (const [start, ends] of next)
    while (ends.length) {
      const ring: Pt[] = [pos(start)];
      let from = start;
      let to = ends.pop()!;
      while (to !== start) {
        ring.push(pos(to));
        const outs = next.get(to)!;
        const [[ax, ay], [bx, by]] = [pos(from), pos(to)];
        // Stay with the same cell where two touch at a corner: turn left.
        const left = outs.findIndex((k) => (bx - ax) * (pos(k)[1] - by) - (by - ay) * (pos(k)[0] - bx) > 0);
        from = to;
        to = outs.splice(outs.length > 1 && left >= 0 ? left : 0, 1)[0];
      }
      rings.push(ring);
    }
  return rings;
}
