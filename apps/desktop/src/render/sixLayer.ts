// The synthetic 6-layer oscilloscope-style board of the layer-view evidence, as an engine-shaped
// snapshot for render QA. The board itself (parts, nets, routes, vias, zones and the probe points
// the checks sample) is `sixLayerScope.json`; the desktop scenario builds the same file through the
// real engine (`e2e/six-layer.mjs`), so its fills are the engine's. The pads and fills here are
// simplified stand-ins.
import type { CopperLayer, FillView, PadGeom, Point, Snapshot, Track, Via, Zone } from "../types";
import { layerKey } from "../layers";
import { cellPolygons } from "./denseBoard";
import { segDist } from "./geometry";
import type { Pt } from "./types";
import data from "./sixLayerScope.json";

interface Part {
  ref: string;
  component: string;
  shape: string;
  x: number;
  y: number;
  side: "top" | "bottom";
  nets: Record<string, string>;
}
interface Spec {
  size: Pt;
  stack: [CopperLayer, "signal" | "plane"][];
  parts: Part[];
  routes: { layer: CopperLayer; width: number; net: string; path: (Pt | string)[] }[];
  vias: { net: string; at: Pt }[];
  zones: { name: string; layer: CopperLayer; net: string; outline: Pt[] }[];
}
const spec = data as unknown as Spec;

/** `placement`: parts and zones, nothing routed and no fill. `routed`: with tracks, vias and fills. */
export type SixLayerStage = "placement" | "routed";

const MM = 1_000_000;
const nm = (v: number) => Math.round(v * MM);
const pt = ([x, y]: Pt): Point => ({ x: nm(x), y: nm(y) });
const inMm = (p: Point): Pt => [p.x / MM, p.y / MM];

type Pad = { n: number; x: number; y: number; w: number; h: number; drill?: number };
/** Pads of a package around its origin (mm, Y up, seen from the top) and its courtyard half size. */
function land(shape: string): { pads: Pad[]; half: Pt } {
  const dual = (count: number, pitch: number, x: number, w: number, h: number): Pad[] => {
    const rows = count / 2;
    return Array.from({ length: count }, (_, i) => {
      const k = i < rows ? i : count - 1 - i;
      return { n: i + 1, x: i < rows ? -x : x, y: ((rows - 1) / 2 - k) * pitch, w, h };
    });
  };
  switch (shape) {
    case "chip":
      return { pads: [-0.8, 0.8].map((x, i) => ({ n: i + 1, x, y: 0, w: 0.8, h: 0.9 })), half: [1.5, 0.75] };
    case "soic8":
      return { pads: dual(8, 1.27, 2.7, 1.5, 0.6), half: [3.7, 2.7] };
    case "tsop54":
      return { pads: dual(54, 0.8, 5.5, 1.4, 0.45), half: [6.5, 11.4] };
    case "lqfp48":
      return {
        pads: Array.from({ length: 48 }, (_, i) => {
          const along = 2.75 - (i % 12) * 0.5;
          const [x, y] = [[-4.25, along], [-along, -4.25], [4.25, -along], [along, 4.25]][Math.floor(i / 12)];
          const upright = Math.floor(i / 12) % 2 === 1;
          return { n: i + 1, x, y, w: upright ? 0.3 : 1.2, h: upright ? 1.2 : 0.3 };
        }),
        half: [5.1, 5.1],
      };
    case "term3":
      return { pads: [-5.08, 0, 5.08].map((x, i) => ({ n: i + 1, x, y: 0, w: 2.6, h: 2.6, drill: 1.3 })), half: [7.9, 5] };
    case "hdr2x5":
      return { pads: Array.from({ length: 10 }, (_, i) => ({ n: i + 1, x: i % 2 ? 1.27 : -1.27, y: (2 - Math.floor(i / 2)) * 2.54, w: 1.7, h: 1.7, drill: 1 })), half: [2.8, 6.6] };
    case "hdr1x4":
      return { pads: Array.from({ length: 4 }, (_, i) => ({ n: i + 1, x: (i - 1.5) * 2, y: 0, w: 1.4, h: 1.7, drill: 0.8 })), half: [5, 2.8] };
    case "hole":
      return { pads: [{ n: 1, x: 0, y: 0, w: 6.4, h: 6.4, drill: 3.4 }], half: [3.45, 3.45] };
    default:
      throw new Error(`unknown package shape ${shape}`);
  }
}

export function sixLayerBoard(stage: SixLayerStage): Snapshot {
  const footprints: Snapshot["project"]["pcb"]["footprints"] = {};
  const geoms: Snapshot["geometry"]["footprints"] = [];
  for (const p of spec.parts) {
    const { pads, half } = land(p.shape);
    const id = `fp_${p.ref}`;
    const mirror = p.side === "bottom" ? -1 : 1;
    const base = { id, symbol_id: `sym_${p.ref}`, refdes: p.ref, side: p.side, position: pt([p.x, p.y]) };
    footprints[id] = { ...base, component_id: p.component, rotation: "R0", locked: false };
    geoms.push({
      ...base,
      half_w: nm(half[0]),
      half_h: nm(half[1]),
      pads: pads.map(
        (q): PadGeom => ({
          number: String(q.n),
          kind: q.drill ? "tht" : "smd",
          shape: q.drill ? "circle" : "rect",
          position: pt([p.x + mirror * q.x, p.y + q.y]),
          size_x: nm(q.w),
          size_y: nm(q.h),
          drill: q.drill ? nm(q.drill) : null,
          net: p.nets[q.n] ?? null,
        }),
      ),
    });
  }
  const at = (p: Pt | string): Point => {
    if (typeof p !== "string") return pt(p);
    const [ref, pad] = p.split(".");
    const hit = geoms.find((g) => g.refdes === ref)?.pads.find((q) => q.number === pad);
    if (!hit) throw new Error(`no pad ${p}`);
    return hit.position;
  };
  const tracks: Record<string, Track> = {};
  const vias: Record<string, Via> = {};
  if (stage === "routed") {
    spec.routes.forEach((r, i) =>
      r.path.slice(1).forEach((q, k) => {
        const id = `trk_${i}_${k}`;
        tracks[id] = { id, layer: r.layer, width: nm(r.width), a: at(r.path[k]), b: at(q), net: r.net };
      }),
    );
    spec.vias.forEach((v, i) => {
      vias[`via_${i}`] = { id: `via_${i}`, position: pt(v.at), drill: nm(0.3), diameter: nm(0.6), net: v.net };
    });
  }
  const zones: Record<string, Zone> = {};
  for (const z of spec.zones) zones[z.name] = { id: z.name, layer: z.layer, net: z.net, outline: z.outline.map(pt), clearance: nm(0.3) };
  const [w, h] = spec.size;
  const last = spec.stack.length - 1;
  return {
    project: {
      schema_version: 1,
      id: "prj_six_layer_scope",
      name: "six-layer-scope",
      revision: 1,
      schematic: { sheets: {}, symbols: {}, wires: {}, labels: {}, no_connects: {} },
      pcb: {
        board: {
          outline: [pt([0, 0]), pt([w, 0]), pt([w, h]), pt([0, h])],
          stackup: {
            layers: spec.stack.map(([layer, kind], i) => ({ layer, kind, copper_oz: 1, dielectric_after_um: i === last ? 0 : 278, er: 4.5 })),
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

/** Raster pitch of the stand-in fill, mm. */
const PITCH = 0.25;

/**
 * Stand-in zone fills (rectangular zones): the zone area less the clearance around copper of other
 * nets, one rectangle per run of cells. A zone with no copper of its own net gets none, as the
 * engine removes it as dead copper.
 */
export function sixLayerFills(s: Snapshot): FillView[] {
  const { zones, tracks, vias } = s.project.pcb;
  return Object.values(zones).map((z): FillView => {
    const lk = layerKey(z.layer);
    type Shape = { net: string | null; a: Pt; b: Pt; hw: number; hh: number };
    const shapes: Shape[] = [
      ...s.geometry.footprints.flatMap((f) =>
        f.pads
          .filter((p) => p.kind === "tht" || lk === f.side)
          .map((p): Shape => ({ net: p.net, a: inMm(p.position), b: inMm(p.position), hw: p.size_x / MM / 2, hh: p.size_y / MM / 2 })),
      ),
      ...Object.values(tracks)
        .filter((t) => layerKey(t.layer) === lk)
        .map((t): Shape => ({ net: t.net, a: inMm(t.a), b: inMm(t.b), hw: t.width / MM / 2, hh: t.width / MM / 2 })),
      ...Object.values(vias).map((v): Shape => ({ net: v.net, a: inMm(v.position), b: inMm(v.position), hw: v.diameter / MM / 2, hh: v.diameter / MM / 2 })),
    ];
    const xs = z.outline.map((p) => p.x / MM);
    const ys = z.outline.map((p) => p.y / MM);
    const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
    const near = shapes.filter((c) => Math.max(c.a[0], c.b[0]) + c.hw + 1 > x0 && Math.min(c.a[0], c.b[0]) - c.hw - 1 < x1 && Math.max(c.a[1], c.b[1]) + c.hh + 1 > y0 && Math.min(c.a[1], c.b[1]) - c.hh - 1 < y1);
    const rects: FillView["rects"] = [];
    if (near.some((c) => c.net === z.net)) {
      const gap = z.clearance / MM;
      const others = near.filter((c) => c.net !== z.net);
      const covered = (x: number, y: number) =>
        !others.some((c) =>
          c.a === c.b || (c.a[0] === c.b[0] && c.a[1] === c.b[1])
            ? Math.hypot(Math.max(0, Math.abs(x - c.a[0]) - c.hw), Math.max(0, Math.abs(y - c.a[1]) - c.hh)) < gap
            : segDist(x, y, c.a, c.b) < c.hw + gap,
        );
      for (let y = y0; y < y1 - 1e-9; y += PITCH) {
        let from: number | null = null;
        for (let x = x0; x <= x1 + 1e-9; x += PITCH) {
          const on = x < x1 - 1e-9 && covered(x + PITCH / 2, y + PITCH / 2);
          if (on && from === null) from = x;
          if (!on && from !== null) {
            rects.push([nm(from), nm(y), nm(x), nm(y + PITCH)]);
            from = null;
          }
        }
      }
    }
    const area = rects.reduce((t, r) => t + ((r[2] - r[0]) / MM) * ((r[3] - r[1]) / MM), 0);
    const [cols, rows] = [Math.round((x1 - x0) / PITCH), Math.round((y1 - y0) / PITCH)];
    const cells = new Uint8Array(cols * rows);
    const cell = (v: number, from: number) => Math.round((v / MM - from) / PITCH);
    for (const [ax, ay, bx] of rects) cells.fill(1, cell(ay, y0) * cols + cell(ax, x0), cell(ay, y0) * cols + cell(bx, x0));
    const polygons = cellPolygons(cells, cols, rows, { x: nm(x0), y: nm(y0) }, nm(PITCH));
    return { zone_id: z.id, layer: z.layer, net: z.net, islands: polygons.length, removed_islands: rects.length ? 0 : 1, filled_area_mm2: area, pitch: nm(PITCH), rects, polygons };
  });
}

/** Open connections: pads of each signal net no route starts or ends on, joined pad to pad. */
export function sixLayerAirwires(s: Snapshot): [string, Point, Point][] {
  const routed = new Set(Object.values(s.project.pcb.tracks).map((t) => t.net));
  const nets = new Map<string, Point[]>();
  for (const f of s.geometry.footprints)
    for (const p of f.pads) if (p.net && p.net !== "GND" && p.net !== "+3V3" && !routed.has(p.net)) nets.set(p.net, [...(nets.get(p.net) ?? []), p.position]);
  return [...nets].flatMap(([net, ps]) => ps.slice(1).map((p, i): [string, Point, Point] => [net, ps[i], p]));
}
