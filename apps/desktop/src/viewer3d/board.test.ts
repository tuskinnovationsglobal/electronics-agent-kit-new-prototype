// ADR-0086: the painted board and its solids. The painter runs against a recorded 2D context; the
// solids are checked for side, size and openings.
import { describe, expect, it } from "vitest";
import * as THREE from "three";
import { circle, faceGeometry, padGeometry, silkGeometry, wallGeometry } from "./boardGeometry";
import { paints, paintSide, pixelsPerMm } from "./boardPaint";
import { fillContours } from "./fillContours";
import type { BoardScene } from "./scene";
import { textureSide } from "./Viewer3D";
import { maskLook } from "./view";

interface Call { op: string; args: unknown[]; fill: unknown; stroke: unknown; width: number; mode: string }
/** A 2D context that records every call with the paint in force. */
function recorder(width: number, height: number) {
  const calls: Call[] = [];
  const state: Record<string, unknown> = { canvas: { width, height }, fillStyle: "", strokeStyle: "", lineWidth: 1, globalCompositeOperation: "source-over" };
  const ctx = new Proxy(state, {
    get: (t, k: string) =>
      k in t ? t[k] : (...args: unknown[]) => void calls.push({ op: k, args, fill: t.fillStyle, stroke: t.strokeStyle, width: t.lineWidth as number, mode: t.globalCompositeOperation as string }),
    set: (t, k: string, v) => {
      t[k] = v;
      return true;
    },
  }) as unknown as CanvasRenderingContext2D;
  return { ctx, calls };
}

const layer = (key: string, y: number) => ({ layer: key, key, name: key, colour: "#000", y, thickness: 0.035 });
const board = {
  bounds: [0, 0, 20, 10],
  outline: [[0, 0], [20, 0], [20, 10], [0, 10]],
  layers: [layer("top", 0.8), layer("bottom", -0.8)],
  tracks: [
    { layer: "top", ax: 1, ay: 1, bx: 5, by: 1, width: 0.25 },
    { layer: "top", ax: 5, ay: 1, bx: 5, by: 4, width: 0.25 },
    { layer: "bottom", ax: 1, ay: 1, bx: 5, by: 1, width: 0.5 },
  ],
  pads: [{ layer: "top", shape: "rect", x: 3, y: 5, sx: 1, sy: 2 }],
  vias: [{ x: 8, y: 8, diameter: 0.6, drill: 0.3, yTop: 0.82, yBottom: -0.82 }],
  fills: [],
  openings: [{ side: "top", shape: "rect", x: 3, y: 5, sx: 1.1, sy: 2.1 }],
  holes: [{ x: 8, y: 8, d: 0.3, plated: true, via: true }],
} as unknown as BoardScene;

describe("board painter", () => {
  const mask = maskLook("Green");
  const layers = { mask: true, copper: true };

  it("paints mask, copper under it, open pads in the finish, and cuts the holes out", () => {
    const { ctx, calls } = recorder(400, 200);
    const p = paints("colour", mask, "#d8b45a", layers);
    paintSide(ctx, board, "top", "colour", p, layers, 20);
    expect(calls.find((c) => c.op === "fillRect")).toMatchObject({ fill: mask.laminate, args: [0, 0, 400, 200] });
    // y up: the first canvas row is the board's upper edge
    expect(calls.some((c) => c.op === "setTransform" && JSON.stringify(c.args) === "[20,0,0,-20,0,200]")).toBe(true);
    // both top tracks in one stroke at their width: once under the mask, once inside the openings
    expect(calls.filter((c) => c.op === "stroke").map((c) => [c.stroke, c.width])).toEqual([[mask.copper, 0.25], ["#d8b45a", 0.25]]);
    const clip = calls.findIndex((c) => c.op === "clip");
    expect(calls.findIndex((c) => c.op === "stroke" && c.stroke === "#d8b45a")).toBeGreaterThan(clip);
    expect(calls.slice(0, clip).some((c) => c.op === "rect" && c.args[2] === 1.1)).toBe(true);
    expect(calls[calls.length - 2]).toMatchObject({ op: "fill", mode: "destination-out" });
  });

  it("leaves holes to the colour channel, and skips openings without a mask and copper when hidden", () => {
    const bare = { mask: false, copper: false };
    const { ctx, calls } = recorder(400, 200);
    paintSide(ctx, board, "top", "height", paints("height", mask, "#fff", bare), bare, 20);
    expect(calls.some((c) => c.mode === "destination-out" || c.op === "clip" || c.op === "stroke")).toBe(false);
  });

  it("chooses at least 40 px/mm on a 100 mm board and stays within the texture limit", () => {
    expect(pixelsPerMm([0, 0, 100, 100], 4096)).toBeGreaterThanOrEqual(40);
    expect(pixelsPerMm([0, 0, 400, 100], 4096) * 400).toBeLessThanOrEqual(4096);
    expect(pixelsPerMm([0, 0, 10, 10], 4096)).toBe(100);
    expect([textureSide("low_resource", 16384), textureSide("balanced", 16384), textureSide("high_performance", 4096)]).toEqual([2048, 4096, 4096]);
  });
});

describe("zone fill contours", () => {
  it("keeps a rectangle's edges and closes one loop", () => {
    const loops = fillContours([[1, 1, 3, 2]], 0.1)!;
    expect(loops).toHaveLength(1);
    const xs = loops[0].filter((_, i) => i % 2 === 0);
    const ys = loops[0].filter((_, i) => i % 2 === 1);
    expect([Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)].map((v) => Number(v.toFixed(6)))).toEqual([1, 3, 1, 2]);
    // four cut corners, two points each: straight runs are merged (the start may sit mid-run)
    expect(loops[0].length / 2).toBeLessThanOrEqual(9);
  });
  it("turns a staircase into a straight slope", () => {
    const steps = Array.from({ length: 10 }, (_, i): [number, number, number, number] => [0, i, 10 - i, i + 1]);
    const [loop] = fillContours(steps, 1)!;
    // Ten steps leave no point between the two ends of the slope.
    for (let i = 0; i < loop.length; i += 2) expect(loop[i] > 0.6 && loop[i + 1] > 0.6).toBe(false);
    expect(loop.length / 2).toBeLessThanOrEqual(7);
  });
  it("traces holes as their own loops and refuses rectangles off the raster", () => {
    expect(fillContours([[0, 0, 3, 1], [0, 1, 1, 2], [2, 1, 3, 2], [0, 2, 3, 3]], 1)).toHaveLength(2);
    expect(fillContours([[0, 0, 3, 1], [0.5, 1, 1, 2]], 1)).toBeNull();
    expect(fillContours([], 1)).toEqual([]);
  });
});

/** Sum of triangle areas, and whether every triangle faces along its own normals. */
function measure(g: THREE.BufferGeometry) {
  const [p, n] = [g.getAttribute("position"), g.getAttribute("normal")];
  const v = (i: number) => new THREE.Vector3(p.getX(i), p.getY(i), p.getZ(i));
  let area = 0;
  let outward = true;
  for (let i = 0; i < p.count; i += 3) {
    const c = v(i + 1).sub(v(i)).cross(v(i + 2).sub(v(i)));
    area += c.length() / 2;
    if (c.length() > 1e-9 && c.dot(new THREE.Vector3(n.getX(i), n.getY(i), n.getZ(i))) <= 0) outward = false;
  }
  return { area, outward };
}

describe("board solids", () => {
  const outline = board.outline;
  const hole = circle(10, 5, 2, 64);
  it("faces look up on top and down below, with cut-outs left open", () => {
    for (const up of [true, false]) {
      const m = measure(faceGeometry(outline, [hole], board.bounds, 0.8, up));
      expect(m.outward).toBe(true);
      expect(m.area).toBeCloseTo(200 - Math.PI * 4, 1);
    }
  });
  it("walls face away from the laminate whichever way the loop was drawn", () => {
    const reversed = [...outline].reverse();
    for (const l of [outline, reversed]) {
      const g = wallGeometry([{ points: l, outward: true, y0: -0.8, y1: 0.8 }]);
      expect(measure(g)).toMatchObject({ outward: true });
      expect(measure(g).area).toBeCloseTo(60 * 1.6, 5);
      // the first edge's normal points away from the board centre
      const [p, n] = [g.getAttribute("position"), g.getAttribute("normal")];
      expect((p.getX(0) - 10) * n.getX(0) + (p.getZ(0) + 5) * n.getZ(0)).toBeGreaterThan(0);
    }
    const drill = wallGeometry([{ points: hole, outward: false, y0: -0.8, y1: 0.8 }]);
    const [p, n] = [drill.getAttribute("position"), drill.getAttribute("normal")];
    expect((p.getX(0) - 10) * n.getX(0) + (p.getZ(0) + 5) * n.getZ(0)).toBeLessThan(0);
  });
  it("pads are plates above the surface, open at their drill; ink keeps its width", () => {
    const pad = { layer: "top", shape: "circle" as const, x: 5, y: 5, sx: 2, sy: 2 };
    const solid = padGeometry([pad], [], 0.8, true)!;
    const open = padGeometry([pad], [{ x: 5, y: 5, d: 1, plated: true, via: false }], 0.8, true)!;
    expect(measure(solid).area - measure(open).area).toBeCloseTo(Math.PI * 0.25, 1);
    solid.computeBoundingBox();
    expect(solid.boundingBox!.max.y).toBeCloseTo(0.82, 5);
    expect(padGeometry([pad], [{ x: 5, y: 5, d: 2, plated: false, via: false }], 0.8, true)).toBeNull();
    const ink = silkGeometry([{ side: "bottom", ax: 0, ay: 0, bx: 4, by: 0, width: 0.16 }], -0.8, false)!;
    ink.computeBoundingBox();
    const size = ink.boundingBox!.getSize(new THREE.Vector3());
    expect(size.x).toBeCloseTo(4.16, 3);
    expect(size.z).toBeCloseTo(0.16, 3);
    expect(measure(ink).outward).toBe(true);
    expect(silkGeometry([], 0.8, true)).toBeNull();
  });
});
