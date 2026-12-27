// Pours on the canvas: the engine's polygons, drawn smooth, never across a gap, each layer in its own
// colour in every active-layer state, and cheap enough to pan on a dense 6-layer board.
import { describe, expect, it } from "vitest";
import { layerKey } from "../layers";
import type { FillView } from "../types";
import { Canvas2DRenderer } from "./canvas2d";
import { DENSE_ORDER, denseAirwires, denseBoard, denseFills } from "./denseBoard";
import { segDist } from "./geometry";
import { buildPcbScene, INACTIVE_ALPHA, pcbLayers } from "./pcbScene";
import { PickIndex } from "./pick";
import { hatchAngle, hatchLines, pourArea, pourAt, pourOf, ringsAt, simplifyRing, SIMPLIFY_PX, tracePour } from "./pour";
import type { DrawOp, Pt } from "./types";

const MM = 1e6;
const square = (x0: number, y0: number, x1: number, y1: number): [number, number][] => [[x0 * MM, y0 * MM], [x1 * MM, y0 * MM], [x1 * MM, y1 * MM], [x0 * MM, y1 * MM]];
/** A plate with a hole, and an island in the hole. */
const PLATE: FillView = {
  zone_id: "z", layer: "top", net: "GND", islands: 2, removed_islands: 0, filled_area_mm2: 88, pitch: 100_000, rects: [],
  polygons: [{ outer: square(0, 0, 10, 10), holes: [square(3, 3, 7, 7).reverse()] }, { outer: square(4, 4, 6, 6), holes: [] }],
};

const snap = denseBoard();
const fills = denseFills(snap);
const airwires = denseAirwires(snap);
const COLOURS: Record<string, string> = { top: "#ff0000", in1: "#ffbf00", in2: "#00ff00", in3: "#8000ff", in4: "#ff8000", bottom: "#0000ff" };
const sceneOf = (activeLayer: string, hidden: string[] = []) => buildPcbScene(snap, { order: DENSE_ORDER, hidden: new Set(hidden), colourOf: (l) => COLOURS[layerKey(l)], activeLayer, airwires, fills });

describe("the shape of a pour", () => {
  it("copper is inside an outer edge and outside its cut-outs", () => {
    const p = pourOf(PLATE);
    expect(pourOf(PLATE)).toBe(p);
    expect([[1, 1], [3.5, 3.5], [5, 5], [11, 5]].map(([x, y]) => pourAt(p, x, -y))).toEqual([true, false, true, false]);
    expect(pourArea(p)).toBeCloseTo(100 - 16 + 4);
  });

  it("the same copper has the same signature in the next revision, other copper another", () => {
    expect(pourOf({ ...PLATE }).sig).toBe(pourOf(PLATE).sig);
    expect(pourOf({ ...PLATE, polygons: PLATE.polygons!.slice(0, 1) }).sig).not.toBe(pourOf(PLATE).sig);
  });

  it("simplifying keeps every corner within the tolerance and drops the rest", () => {
    const circle: Pt[] = Array.from({ length: 360 }, (_, i) => [Math.cos((i * Math.PI) / 180), Math.sin((i * Math.PI) / 180)]);
    const s = simplifyRing(circle, 0.01);
    expect(s.length).toBeLessThan(60);
    const worst = Math.max(...circle.map(([x, y]) => Math.min(...s.map((a, i) => segDist(x, y, a, s[(i + 1) % s.length])))));
    expect(worst).toBeLessThanOrEqual(0.01);
  });

  it("at every zoom the drawn edge is within a quarter of a device pixel of the engine's", () => {
    const plane = pourOf(fills.find((f) => f.zone_id === "pour_in1")!);
    for (const px of [6, 45, 180]) {
      const drawn = new Map(ringsAt(plane, px).map((r) => [r.box, r.pts]));
      expect(ringsAt(plane, px)).toBe(ringsAt(plane, px)); // kept
      for (const { pts, box } of plane.rings.slice(0, 40)) {
        const d = drawn.get(box);
        if (!d) continue; // under half a pixel in size
        for (const [x, y] of pts) expect(Math.min(...d.map((a, i) => segDist(x, y, a, d[(i + 1) % d.length]))) * px).toBeLessThanOrEqual(SIMPLIFY_PX + 1e-9);
      }
    }
  });

  it("only the rings that meet the region drawn are traced", () => {
    let moves = 0;
    const sink = { moveTo: () => void moves++, lineTo: () => {}, closePath: () => {} };
    tracePour(sink, pourOf(PLATE), 100, { minX: 0, minY: -2, maxX: 2, maxY: 0 });
    expect(moves).toBe(1);
    tracePour(sink, pourOf(PLATE), 100, { minX: 0, minY: -10, maxX: 10, maxY: 0 });
    expect(moves).toBe(4);
  });
});

describe("hatches", () => {
  it("six layers, six directions, none along the grid", () => {
    const a = DENSE_ORDER.map((_, i) => hatchAngle(i));
    expect(new Set(a).size).toBe(6);
    for (const d of a) expect(d % 90).not.toBe(0);
  });
  it("lines lie on fixed places of the board, 14 to 28 device pixels apart", () => {
    for (const px of [6, 20, 45, 180]) {
      const lines = hatchLines(45, px, { minX: 0, minY: 0, maxX: 40, maxY: 40 });
      const gap = segDist(lines[1][0][0], lines[1][0][1], lines[0][0], lines[0][1]) * px;
      expect(gap).toBeGreaterThanOrEqual(14 - 1e-6);
      expect(gap).toBeLessThanOrEqual(28 + 1e-6);
      // A strip of the view has the same lines as the whole view.
      const off = ([a]: [Pt, Pt]) => (a[1] - a[0]) * Math.SQRT1_2;
      const all = lines.map(off);
      for (const l of hatchLines(45, px, { minX: 0, minY: 10, maxX: 40, maxY: 12 })) expect(all.some((v) => Math.abs(v - off(l)) < 1e-6)).toBe(true);
    }
  });
});

describe("the dense board, whichever layer is active", () => {
  const KEYS = DENSE_ORDER.map(layerKey);
  const pourOps = (active: string, hidden: string[] = []) =>
    sceneOf(active, hidden).objects.flatMap((o) => (o.ref?.kind === "zone" ? o.ops.filter((op): op is DrawOp & { t: "pour" } => op.t === "pour").map((op) => ({ layer: o.layerKey.split(":")[0], op })) : []));

  it.each(KEYS)("%s active: its pours solid and last, the others hatched and dim, all in their panel colours", (active) => {
    const ops = pourOps(active);
    expect(new Set(ops.map((x) => x.layer))).toEqual(new Set(KEYS));
    for (const { layer, op } of ops) {
      expect(op.fill).toBe(COLOURS[layer]);
      expect(op.hatch).toBe(layer === active ? undefined : hatchAngle(KEYS.indexOf(layer)));
    }
    const order = pcbLayers(DENSE_ORDER, active).filter((l) => l.key.endsWith(":zone"));
    expect(order[order.length - 1].key).toBe(`${active}:zone`);
    expect(order.map((l) => l.alpha)).toEqual([...Array<number>(5).fill(INACTIVE_ALPHA), 1]);
    expect(pourOps(active, [active]).some((x) => x.layer === active)).toBe(false);
  });

  it("the place render QA clicks on is pour and nothing else", () => {
    expect(new PickIndex(sceneOf("top")).stack(75, -5, { tol: 0.4, activeLayer: "top" })[0].ref).toEqual({ kind: "zone", id: "pour_top" });
  });

  it("panning redraws a thin strip: far less than a whole picture", () => {
    let points = 0;
    const surface = (w: number, h: number) => {
      const ctx = new Proxy({} as Record<string, unknown>, {
        get: (t, k: string) => t[k] ?? (k === "lineTo" ? () => void points++ : k === "measureText" ? () => ({ width: 10 }) : () => {}),
        set: (t, k: string, v) => ((t[k] = v), true),
      });
      return { canvas: { width: w, height: h } as HTMLCanvasElement, ctx: ctx as unknown as CanvasRenderingContext2D };
    };
    const r = new Canvas2DRenderer(surface(1600, 1000).ctx, { createSurface: surface, resolveColour: () => "#000" });
    r.setScene(sceneOf("top"));
    const spent: string[] = [];
    for (const scale of [8, 40]) {
      const view = { x0: 10, y0: -110, scale, width: 1600, height: 1000, dpr: 1 };
      r.invalidate();
      r.render(view); // simplifies the rings for this zoom, once
      r.invalidate();
      points = 0;
      const t0 = performance.now();
      r.render(view);
      const full = performance.now() - t0;
      const whole = points;
      points = 0;
      const t1 = performance.now();
      for (let i = 1; i <= 40; i++) r.render({ ...view, x0: view.x0 + (i * 8) / scale });
      const pan = (performance.now() - t1) / 40;
      expect(points / 40).toBeLessThan(whole / 4);
      expect(pan).toBeLessThan(16);
      spent.push(`${scale} px/mm: whole ${full.toFixed(1)} ms, pan step ${pan.toFixed(2)} ms`);
    }
    console.info(`POUR-SPEED ${fills.length} pours, ${fills.reduce((n, f) => n + pourOf(f).rings.length, 0)} rings: ${spent.join("; ")}`);
  });
});
