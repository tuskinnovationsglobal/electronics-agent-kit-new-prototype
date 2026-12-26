// ADR-0086: the painted board and its solids. The painter runs against a recorded 2D context; the
// solids are checked for side, size and openings: every hole is cut out of every shape it reaches.
import { describe, expect, it } from "vitest";
import * as THREE from "three";
import { cutPlates, signedArea, subtract, type Loop } from "./boardCut";
import { circle, edgeGeometry, faceGeometry, holeLight, holeLoop, lipGeometry, padLoop, segmentsFor, OPEN_RISE, openingGeometry, PAD_RISE, padGeometry, SILK_RISE, silkGeometry, triangulate, wallGeometry } from "./boardGeometry";
import { buildBoard, Skins, voidsOf } from "./boardModel";
import { paintCoverage, pixelsPerMm } from "./boardPaint";
import { coverageMaterial, swap } from "./coverage";
import { fillContours, smoothLoop } from "./fillContours";
import { finishMaterial, PALETTE } from "./palette";
import type { BoardScene, SceneHole } from "./scene";
import { studioScene, tent } from "./studio";
import { textureSide } from "./Viewer3D";
import { FINISHES, finishLook, type Appearance } from "./view";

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
  it("paints white copper on black, tracks of one width in one stroke, and no holes or openings", () => {
    const { ctx, calls } = recorder(400, 200);
    paintCoverage(ctx, board, "top", true, 20);
    expect(calls.find((c) => c.op === "fillRect")).toMatchObject({ fill: "#000", args: [0, 0, 400, 200] });
    // y up: the first canvas row is the board's upper edge
    expect(calls.some((c) => c.op === "setTransform" && JSON.stringify(c.args) === "[20,0,0,-20,0,200]")).toBe(true);
    expect(calls.filter((c) => c.op === "stroke").map((c) => [c.stroke, c.width])).toEqual([["#fff", 0.25]]);
    expect(calls.some((c) => c.op === "clip" || c.mode !== "source-over")).toBe(false);
  });
  it("leaves hidden copper out, and paints the other side from its own layer", () => {
    const off = recorder(400, 200);
    paintCoverage(off.ctx, board, "top", false, 20);
    expect(off.calls.some((c) => c.op === "stroke" || c.op === "fill")).toBe(false);
    const bottom = recorder(400, 200);
    paintCoverage(bottom.ctx, board, "bottom", true, 20);
    expect(bottom.calls.filter((c) => c.op === "stroke").map((c) => c.width)).toEqual([0.5]);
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
  it("smooths the ripple of a round pour edge, keeps straight ones in place and leaves tiny loops alone", () => {
    // A disc of radius 20 cells on the raster.
    const rows = Array.from({ length: 40 }, (_, j): [number, number, number, number] => {
      const half = Math.round(Math.sqrt(400 - (j - 19.5) ** 2));
      return [20 - half, j, 20 + half, j + 1];
    });
    const spread = (l: number[]) => {
      const r = Array.from({ length: l.length / 2 }, (_, i) => Math.hypot(l[2 * i] - 20, l[2 * i + 1] - 20));
      return Math.max(...r) - Math.min(...r);
    };
    const [raw] = fillContours(rows, 1)!;
    expect(spread(smoothLoop(raw, 1))).toBeLessThan(spread(raw) * 0.7);
    // No more points than the shape needs.
    expect(smoothLoop(raw, 1).length / 2).toBeLessThan(125);
    const flat = smoothLoop(fillContours([[0, 0, 40, 30]], 1)![0], 1);
    expect(Math.min(...flat)).toBeCloseTo(0, 6);
    expect(Math.max(...flat)).toBeCloseTo(40, 6);
    const tiny = fillContours([[0, 0, 2, 2]], 1)![0];
    expect(smoothLoop(tiny, 1)).toBe(tiny);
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

const square = (x: number, y: number, w: number, h = w): Loop => [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
const areaOf = (ps: ReturnType<typeof cutPlates>) => ps.reduce((a, p) => a + signedArea(p.outline) - p.holes.reduce((s, h) => s + Math.abs(signedArea(h)), 0), 0);

describe("cutting holes", () => {
  it("opens a hole inside a shape, bites one over its edge, and removes a shape inside a hole", () => {
    const pad = square(0, 0, 4);
    const inner = cutPlates([pad], [circle(2, 2, 1, 64)]);
    expect(inner).toHaveLength(1);
    expect(inner[0].holes).toHaveLength(1);
    expect(areaOf(inner)).toBeCloseTo(16 - Math.PI, 1);
    const edge = cutPlates([pad], [circle(4, 2, 1, 64)]);
    expect(edge[0].holes).toHaveLength(0);
    expect(areaOf(edge)).toBeCloseTo(16 - Math.PI / 2, 1);
    expect(cutPlates([square(1.9, 1.9, 0.2)], [circle(2, 2, 1)])).toEqual([]);
    expect(cutPlates([pad], [circle(9, 9, 1)])[0]).toMatchObject({ holes: [] });
  });
  it("splits a thin stroke that crosses a wide hole in two", () => {
    const parts = subtract(square(0, 0, 10, 0.2), circle(5, 0.1, 1, 32));
    expect(parts).toHaveLength(2);
    expect(parts.reduce((a, l) => a + signedArea(l), 0)).toBeCloseTo(8 * 0.2, 1);
  });
  it("cuts every hole of a board once, both sides from one triangulation, 2,000 vias in good time", () => {
    const holes: Loop[] = Array.from({ length: 2000 }, (_, i) => circle(2 + (i % 50) * 3, 2 + Math.floor(i / 50) * 2.5, 0.15));
    const t0 = performance.now();
    const plates = cutPlates([square(0, 0, 152, 104)], holes);
    const tris = triangulate(plates);
    const ms = performance.now() - t0;
    console.info(`2,000 holes cut and triangulated in ${ms.toFixed(0)} ms, ${tris.length / 6} triangles`);
    expect(plates[0].holes).toHaveLength(2000);
    let area = 0;
    for (let i = 0; i < tris.length; i += 6) area += signedArea([[tris[i], tris[i + 1]], [tris[i + 2], tris[i + 3]], [tris[i + 4], tris[i + 5]]]);
    expect(area).toBeCloseTo(areaOf(plates), 3);
    expect(ms).toBeLessThan(5000);
  });
  it("leaves out a hole that runs into another one instead of breaking the face", () => {
    expect(cutPlates([square(0, 0, 10)], [circle(5, 5, 1), circle(5.5, 5, 1)])[0].holes).toHaveLength(1);
  });
});

const hole = (x: number, y: number, d: number, over: Partial<SceneHole> = {}): SceneHole => ({ x, y, d, plated: true, via: false, ...over });
const flatArea = (g: THREE.BufferGeometry | null) => (g ? measure(g).area : 0);

describe("mask openings, pads and ink", () => {
  const bounds = [0, 0, 20, 10] as const;
  const opening = { shape: "rect" as const, x: 3, y: 5, sx: 1.1, sy: 2.1 };
  it("makes one opening per pad at its fabricated size, above the ink and below the pad", () => {
    const g = openingGeometry([opening, { ...opening, x: 7 }], [], bounds, 0.8, true)!;
    g.computeBoundingBox();
    const size = g.boundingBox!.getSize(new THREE.Vector3());
    expect([size.x, size.z].map((v) => Number(v.toFixed(3)))).toEqual([5.1, 2.1]);
    expect(measure(g)).toMatchObject({ outward: true });
    expect(measure(g).area).toBeCloseTo(2 * 1.1 * 2.1, 1);
    // UVs address the coverage map: u along x, v down from the upper edge.
    expect(g.getAttribute("uv").getX(0)).toBeCloseTo(g.getAttribute("position").getX(0) / 20, 5);
    expect(SILK_RISE < OPEN_RISE && OPEN_RISE < PAD_RISE).toBe(true);
    expect(openingGeometry([], [], bounds, 0, true)).toBeNull();
  });
  it("opens vias in a pad, not only the pad's own drill", () => {
    const pad = { layer: "top", shape: "rect" as const, x: 5, y: 5, sx: 3, sy: 3 };
    const solid = flatArea(padGeometry([pad], [], 0.8, true));
    const vias = [hole(4.5, 5, 0.3, { via: true }), hole(5.5, 5, 0.3, { via: true })];
    expect(solid - flatArea(padGeometry([pad], vias, 0.8, true))).toBeCloseTo(2 * signedArea(holeLoop(vias[0])), 4);
  });
  it("clips ink at drills, and lays the rest at one height under every opening", () => {
    const stroke = { side: "top" as const, ax: 0, ay: 5, bx: 10, by: 5, width: 0.2 };
    const g = silkGeometry([stroke], 0, true, [circle(5, 5, 1.5, 32)])!;
    const p = g.getAttribute("position");
    for (let i = 0; i < p.count; i++) {
      expect(Math.abs(p.getX(i) - 5)).toBeGreaterThan(1.45);
      expect(p.getY(i)).toBeCloseTo(SILK_RISE, 6);
    }
    expect(flatArea(silkGeometry([stroke], 0, true))).toBeCloseTo(10 * 0.2 + Math.PI * 0.01, 2);
  });
  it("leans the lip of an opening into it and a pad's edge out of it, on both sides", () => {
    for (const up of [true, false]) {
      const lip = lipGeometry([opening], [], bounds, 0, up)!;
      const [p, n] = [lip.getAttribute("position"), lip.getAttribute("normal")];
      expect((p.getX(0) - 3) * n.getX(0) + (p.getZ(0) + 5) * n.getZ(0)).toBeLessThan(0);
      expect(Math.sign(n.getY(0))).toBe(up ? 1 : -1);
      const bevel = edgeGeometry([{ loop: square(2, 4, 2), width: -0.1, lean: 0.9 }], null, 0, up);
      const [q, m] = [bevel.getAttribute("position"), bevel.getAttribute("normal")];
      expect((q.getX(0) - 3) * m.getX(0) + (q.getZ(0) + 5) * m.getZ(0)).toBeGreaterThan(0);
      expect(measure(bevel).outward).toBe(true);
    }
  });
  it("rounds a pad without the slope crossing itself or its drill", () => {
    for (const shape of ["rect", "oval", "circle"] as const) {
      const pad = { layer: "top", shape, x: 0, y: 0, sx: 2, sy: 2 };
      expect(padLoop(pad, 0.35)).toHaveLength(padLoop(pad).length);
      const strip = (holes: SceneHole[]) => {
        const all = measure(padGeometry([pad], holes, 0, true, { bevel: 0.35, lean: 0.28 })!);
        expect(all.outward).toBe(true);
        return all.area - flatArea(padGeometry([pad], holes, 0, true));
      };
      const [outer, inner] = [padLoop(pad), padLoop(pad, 0.35)].map(signedArea);
      expect(strip([])).toBeCloseTo(outer - inner, 3);
      // A 0.2 mm ring around the drill takes a narrower slope.
      expect(strip([hole(0, 0, 1.6)])).toBeCloseTo(outer - signedArea(padLoop(pad, 0.18)), 3);
    }
  });
  it("gives a circle more corners the bigger it is", () => {
    expect([0.1, 0.5, 3].map(segmentsFor)).toEqual([...[0.1, 0.5, 3].map(segmentsFor)].sort((a, b) => a - b));
    for (const r of [0.15, 0.5, 1.6]) expect(r * (1 - Math.cos(Math.PI / segmentsFor(r)))).toBeLessThanOrEqual(0.002 + 1e-9);
  });
  it("darkens a narrow deep hole more than a wide one", () => {
    expect(holeLight(0.3, 1.6)).toBeLessThan(0.3);
    expect(holeLight(3.2, 1.6)).toBeGreaterThan(0.7);
    const g = wallGeometry([{ points: circle(0, 0, 0.15), outward: false, y0: 0, y1: 1.6, dim: 0.2 }], true);
    const c = g.getAttribute("color");
    const values = new Set(Array.from({ length: c.count }, (_, i) => Number(c.getX(i).toFixed(2))));
    expect([...values].sort()).toEqual([0.2, 0.6]);
  });
});

describe("the whole board", () => {
  const scene = {
    ...board,
    thickness: 1.6,
    cutouts: [circle(15, 5, 1, 32)],
    pads: [...board.pads, { layer: "top", shape: "circle", x: 12, y: 2, sx: 2, sy: 2 }, { layer: "bottom", shape: "circle", x: 12, y: 2, sx: 2, sy: 2 }],
    openings: [...board.openings, { side: "top", shape: "circle", x: 12, y: 2, sx: 2.1, sy: 2.1 }, { side: "bottom", shape: "circle", x: 12, y: 2, sx: 2.1, sy: 2.1 }],
    holes: [...board.holes, hole(12, 2, 1), hole(17, 8, 0.8, { plated: false })],
    silk: [{ side: "bottom", ax: 1, ay: 9, bx: 3, by: 9, width: 0.16 }],
  } as unknown as BoardScene;
  const look: Appearance = { maskName: "Green", finishName: "ENIG", maskKey: "Green", finishKey: "ENIG", mask: 0, pad: FINISHES.ENIG, unknown: [] };
  const make = (over = {}) => {
    const skins = new Skins(scene, look, { mask: true, silkTop: true, silkBottom: true, hidden: new Set(), ...over }, 1024, 1, () => undefined);
    const group = buildBoard(scene, skins, false);
    const mesh = (name: string) => group.getObjectByName(name) as THREE.Mesh | undefined;
    return { skins, group, mesh };
  };

  it("cuts vias, plated and bare holes and cut-outs through both faces, and walls each with its own material", () => {
    const { skins, mesh } = make();
    const open = voidsOf(scene).reduce((a, l) => a + Math.abs(signedArea(l)), 0);
    for (const side of ["top", "bottom"]) expect(flatArea(mesh(`face-${side}`)!.geometry)).toBeCloseTo(200 - open, 3);
    expect(mesh("barrels")!.material).toBe(skins.barrel);
    expect(skins.barrel.metalness).toBe(1);
    expect(mesh("vias")!.material).toBe(skins.via);
    expect(mesh("drills")!.material).toBe(skins.drill);
    expect(skins.drill.metalness).toBe(0);
    skins.dispose();
  });
  it("draws the bottom from its own data, facing down, at the same x: mirrored when looked at from below", () => {
    const { skins, mesh } = make();
    expect(mesh("silk-top")).toBeUndefined();
    const silk = mesh("silk-bottom")!;
    silk.geometry.computeBoundingBox();
    expect(silk.geometry.boundingBox!.min.x).toBeCloseTo(0.92, 3);
    expect(silk.geometry.getAttribute("normal").getY(0)).toBe(-1);
    expect(silk.position.y).toBeLessThan(-0.8);
    // Only the through-hole pad has a bottom side: annular rings on both faces.
    expect(flatArea(mesh("openings-bottom")!.geometry)).toBeLessThan(flatArea(mesh("openings-top")!.geometry));
    expect(mesh("pads-bottom")).toBeDefined();
    skins.dispose();
  });
  it("takes the mask away with its openings, and reuses the flat shapes for the next look", () => {
    const a = make();
    const b = make({ mask: false });
    expect(b.mesh("openings-top")).toBeUndefined();
    expect(b.mesh("face-top")!.geometry).toBe(a.mesh("face-top")!.geometry);
    expect(a.group.children.length).toBeLessThanOrEqual(16);
    a.skins.dispose();
    b.skins.dispose();
  });
});

describe("materials and light", () => {
  it("exposed metal is bare metal in every finish; solder is brighter and rounder than gold plating", () => {
    for (const k of Object.keys(FINISHES)) expect(finishLook(k).roughness).toBeLessThanOrEqual(0.4);
    expect(finishLook("HASL").roughness).toBeLessThan(finishLook("ENIG").roughness);
    expect(finishLook("HASL").edge.bevel).toBeGreaterThan(finishLook("ENIG").edge.bevel);
    expect(finishLook("something else")).toBe(finishLook("ENIG"));
  });
  it("the shared palette gives parts and board the same metals", () => {
    for (const k of ["tin", "solder", "gold", "nickel", "stainless", "copper"] as const) {
      const m = finishMaterial(PALETTE[k]);
      expect(m.metalness).toBe(1);
      expect(m.roughness).toBeGreaterThan(0.1);
      expect(m.roughness).toBeLessThan(0.45);
    }
    const epoxy = finishMaterial(PALETTE.epoxy);
    expect(epoxy.metalness).toBe(0);
    // Edge-on walls are pushed back, so they cannot show through the board.
    expect([epoxy.polygonOffset, epoxy.polygonOffsetFactor]).toEqual([true, 1]);
  });
  it("mask and bare copper come from the map through three's own shader, and a renamed hook is an error", () => {
    const m = coverageMaterial({ map: new THREE.Texture(), base: { color: "#000", rough: 0.5, metal: 0 }, copper: { color: "#fff", rough: 0.3, metal: 1 }, coat: 0.6, relief: 0.03, extent: [20, 10] });
    const shader = { uniforms: {} as Record<string, { value: unknown }>, fragmentShader: THREE.ShaderLib.physical.fragmentShader };
    m.onBeforeCompile(shader as never, null as never);
    expect(shader.fragmentShader).toContain("eakCu");
    expect(shader.uniforms.eakSurface.value).toEqual(new THREE.Vector4(0.5, 0, 0.3, 1));
    expect(() => swap("void main() {}", "#include <map_fragment>", "")).toThrow(/no longer has/);
  });
  it("lights both sides of the board alike", () => {
    expect(tent(0.7)).toBe(tent(-0.7));
    const s = studioScene();
    const ys = s.children.map((c) => c.position.y).filter((y) => Math.abs(y) > 0.1);
    expect(ys.reduce((a, y) => a + y, 0)).toBeCloseTo(0, 6);
  });
});
