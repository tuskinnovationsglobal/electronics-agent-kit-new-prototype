// Scene renderer (slice A4): render-object table, layer draw-order stack, picking, and the
// Canvas2D backend's composite cache with dirty rectangles, against a recording 2D
// context (jsdom has none). Real-browser pixels and frame rates are measured by the render QA
// page in CI (`e2e/render-qa.mjs`), not here.
import { describe, expect, it } from "vitest";
import { layerKey } from "../layers";
import type { CopperLayer, FillView, Snapshot } from "../types";
import { Canvas2DRenderer, diffBoxes, MAX_DIRTY_RECTS, SETTLE_MS, STALE_ZOOM_RANGE } from "./canvas2d";
import { benchmarkBoard, BENCH_FOOTPRINTS, BENCH_SEGMENTS, rectPolygons, referenceBasic, referenceFourLayer } from "./fixtures";
import { GridIndex } from "./geometry";
import { buildPcbScene, copperDrawOrder, INACTIVE_ALPHA, MULTI_LAYER_COLOUR, pcbLayers, type PcbSceneOptions } from "./pcbScene";
import { PickIndex } from "./pick";
import { stubContext, stubSurfaces, type Call } from "./stubContext.test-util";
import type { DrawOp, PickOptions, RenderObject, Scene, ViewTransform } from "./types";

const FOUR: CopperLayer[] = ["top", { inner: 1 }, { inner: 2 }, "bottom"];
const opts = (order: CopperLayer[], o: Partial<PcbSceneOptions> = {}): PcbSceneOptions => ({
  order,
  hidden: new Set(),
  colourOf: (l) => (typeof l === "string" ? (l === "top" ? "#c0392b" : "#2f6fb5") : "#3fa66b"),
  activeLayer: "top",
  airwires: null,
  ...o,
});
const basic = (o: Partial<PcbSceneOptions> = {}) => buildPcbScene(referenceBasic(), opts(["top", "bottom"], o));
const count = (s: Scene, prefix: string) => s.objects.filter((o) => o.key.startsWith(prefix)).length;

describe("layer draw-order stack", () => {
  it("runs the inactive layers from the bottom up < the active layer < multi-layer < outline < ratsnest < drill", () => {
    const keys = pcbLayers(FOUR, "top").map((l) => l.key);
    expect(keys).toEqual([
      "bottom:zone",
      "bottom:copper",
      "bottom:netNames",
      "bottom:padNumbers",
      "bottom:silk",
      "in2:zone",
      "in2:copper",
      "in2:netNames",
      "in1:zone",
      "in1:copper",
      "in1:netNames",
      "multi:off",
      "top:zone",
      "top:copper",
      "top:netNames",
      "top:padNumbers",
      "top:silk",
      "multi",
      "multi:padNumbers",
      "outline",
      "ratsnest",
      "drill",
    ]);
  });

  it("dims every layer but the active one and marks pad numbers / net names as annotation layers", () => {
    const fromTop = new Map(pcbLayers(FOUR, "top").map((l) => [l.key, l]));
    expect(fromTop.get("bottom:copper")!.alpha).toBe(INACTIVE_ALPHA);
    expect(fromTop.get("top:copper")!.alpha).toBe(1);
    expect(fromTop.get("in1:copper")!.alpha).toBe(INACTIVE_ALPHA);
    expect(fromTop.get("multi")!.alpha).toBe(1);
    const fromBottom = new Map(pcbLayers(FOUR, "bottom").map((l) => [l.key, l]));
    expect(fromBottom.get("top:copper")!.alpha).toBe(INACTIVE_ALPHA);
    expect(fromBottom.get("bottom:copper")!.alpha).toBe(1);
    expect([...fromTop.values()].filter((l) => l.annotation).map((l) => l.key)).toEqual([
      "bottom:netNames",
      "bottom:padNumbers",
      "in2:netNames",
      "in1:netNames",
      "top:netNames",
      "top:padNumbers",
      "multi:padNumbers",
    ]);
  });
});

describe("render-object table", () => {
  it("carries bbox, hit, layerKey, pathPts, selPoly and pickLayers for the pickable objects", () => {
    const s = buildPcbScene(referenceFourLayer(), opts(FOUR));
    const by = new Map(s.objects.map((o) => [o.key, o]));
    const track = by.get("track:t3")!;
    expect(track.layerKey).toBe("in2:copper");
    expect(track.pathPts).toHaveLength(2);
    expect(track.pickLayers).toEqual(["in2"]);
    const tht = by.get("pad:fp_3:1")!;
    expect(tht.layerKey).toBe("multi");
    expect(tht.pickLayers).toEqual(["top", "in1", "in2", "bottom"]);
    expect(by.get("via:v1")!.pickLayers).toEqual(["top", "in1", "in2"]);
    expect(by.get("footprint:fp_2")!.layerKey).toBe("bottom:silk");
    expect(by.get("footprint:fp_2")!.selPoly).toHaveLength(4);
    expect(by.get("zone:z1")!.pathPts).toHaveLength(4);
    for (const o of s.objects) expect(o.bbox.minX).toBeLessThanOrEqual(o.bbox.maxX);
  });

  it("E1: draws the engine silkscreen legend on each side's silk in place of the refdes label", () => {
    const plain = basic();
    const labelled = plain.objects.find((o) => o.key.startsWith("footprint:"))!;
    expect(labelled.ops.some((op) => op.t === "text")).toBe(true);
    const st = { a: { x: 1_000_000, y: 2_000_000 }, b: { x: 3_000_000, y: 2_000_000 }, width: 160_000 };
    const s = basic({ silk: { top: [st, st], bottom: [] } });
    const legend = s.objects.find((o) => o.key === "silk:top")!;
    expect(legend.layerKey).toBe("top:silk");
    expect(legend.ops).toHaveLength(2);
    expect(legend.ops[0]).toMatchObject({ t: "seg", width: 0.16 });
    expect(s.objects.some((o) => o.key === "silk:bottom")).toBe(false);
    const fp = s.objects.find((o) => o.key === labelled.key)!;
    expect(fp.ops.some((op) => op.t === "text")).toBe(false);
    expect(fp.sig).not.toBe(labelled.sig);
  });

  it("leaves hidden layers out, as the SVG view does, and keeps a via while one of its layers shows", () => {
    const s = basic({ hidden: new Set(["bottom"]) });
    expect(count(s, "zone:")).toBe(0);
    expect(count(s, "via:")).toBe(1);
    expect(count(s, "track:")).toBe(1);
  });

  it("builds the benchmark board: 2,000 footprints and 20,000 segments", () => {
    const s = buildPcbScene(benchmarkBoard(), opts(FOUR));
    expect(count(s, "footprint:")).toBe(BENCH_FOOTPRINTS);
    expect(count(s, "track:")).toBe(BENCH_SEGMENTS);
  });
});

/** A 6-layer board: a pour on F.Cu and three inner planes over the whole board, all filled. */
const SIX: CopperLayer[] = ["top", { inner: 1 }, { inner: 2 }, { inner: 3 }, { inner: 4 }, "bottom"];
const SIX_COLOURS: Record<string, string> = { top: "#c0392b", in1: "#c9a227", in2: "#3fa66b", in3: "#8a5cc6", in4: "#d9743c", bottom: "#2f6fb5" };
function sixLayer(): { snap: Snapshot; fills: FillView[] } {
  const snap = referenceBasic();
  const z = snap.project.pcb.zones.zon_1;
  snap.project.pcb.zones = {};
  const fills: FillView[] = [];
  for (const [id, layer] of [["z_top", "top"], ["z_in1", { inner: 1 }], ["z_in3", { inner: 3 }], ["z_in4", { inner: 4 }]] as [string, CopperLayer][]) {
    snap.project.pcb.zones[id] = { ...z, id, layer };
    // Two halves with a gap from x = 14 to 16 mm.
    fills.push({ zone_id: id, layer, net: "GND", islands: 2, removed_islands: 0, filled_area_mm2: 468, pitch: 100_000, rects: [], polygons: rectPolygons([[1e6, 1e6, 14e6, 19e6], [16e6, 1e6, 29e6, 19e6]]) });
  }
  return { snap, fills };
}
const sixOpts = (o: Partial<PcbSceneOptions>) => opts(SIX, { colourOf: (l) => SIX_COLOURS[typeof l === "string" ? l : `in${l.inner}`], ...o });

describe("zone fills: solid on the active layer, hatched on the others", () => {
  const { snap, fills } = sixLayer();
  const zones = (o: Partial<PcbSceneOptions>, s = snap) => buildPcbScene(s, sixOpts({ fills, ...o })).objects.filter((ob) => ob.key.startsWith("zone:"));
  const filled = (o: Partial<PcbSceneOptions>, s = snap) =>
    zones(o, s).flatMap((ob) => ob.ops.flatMap((op) => ("fill" in op && op.fill && !("hatch" in op) ? [`${ob.key} ${op.fill}`] : [])));
  const hatched = (o: Partial<PcbSceneOptions>) => zones(o).flatMap((ob) => ob.ops.flatMap((op) => (op.t === "pour" && op.hatch !== undefined ? [`${ob.key} ${op.fill} ${op.hatch}`] : [])));

  it("with F.Cu active only the F.Cu pour is solid; the three planes are dim hatches, each its own way", () => {
    expect(filled({ activeLayer: "top" })).toEqual(["zone:z_top #c0392b"]);
    expect(hatched({ activeLayer: "top" })).toEqual(["zone:z_in1 #c9a227 135", "zone:z_in3 #8a5cc6 112.5", "zone:z_in4 #d9743c 67.5"]);
    const planes = zones({ activeLayer: "top" }).filter((z) => z.key !== "zone:z_top");
    expect(planes).toHaveLength(3);
    // Dimmed once, by their layer.
    const alpha = new Map(pcbLayers(SIX, "top").map((l) => [l.key, l.alpha]));
    for (const p of planes) {
      expect(p.ops).toEqual([expect.objectContaining({ t: "pour" }), expect.objectContaining({ t: "poly", alpha: 1 })]);
      expect(alpha.get(p.layerKey)).toBe(INACTIVE_ALPHA);
    }
  });

  it("an active inner layer shows its own plane in its own colour", () => {
    expect(filled({ activeLayer: "in1" })).toEqual(["zone:z_in1 #c9a227"]);
    expect(filled({ activeLayer: "in3" })).toEqual(["zone:z_in3 #8a5cc6"]);
    expect(filled({ activeLayer: "in2" })).toEqual([]); // a signal layer without a pour
  });

  it("an unfilled zone and outline view give outlines only", () => {
    expect(filled({ activeLayer: "in1", fills: null })).toEqual([]);
    expect(filled({ activeLayer: "in1", fills: [] })).toEqual([]);
    expect(filled({ activeLayer: "in1", outlineView: true })).toEqual([]);
    for (const o of [{ fills: null }, { outlineView: true }]) {
      expect(zones({ activeLayer: "in1", ...o })).toHaveLength(4);
      expect(hatched({ activeLayer: "in1", ...o })).toEqual([]);
    }
  });

  it("a hidden layer and a deleted zone draw nothing at all", () => {
    expect(zones({ activeLayer: "in1", hidden: new Set(["in1"]) }).map((z) => z.key)).toEqual(["zone:z_top", "zone:z_in3", "zone:z_in4"]);
    const without = sixLayer().snap;
    delete without.project.pcb.zones.z_in1;
    // Even with the old revision's fills still at hand.
    expect(zones({ activeLayer: "in1" }, without).map((z) => z.key)).not.toContain("zone:z_in1");
    expect(filled({ activeLayer: "in1" }, without)).toEqual([]);
  });

  it("the canvas cache redraws the whole zone when its fill comes, goes, or the zone is deleted", () => {
    const at = (o: Partial<PcbSceneOptions>, s = snap) => zones({ activeLayer: "in1", ...o }, s).filter((z) => z.layerKey === "in1:zone");
    const without = sixLayer().snap;
    delete without.project.pcb.zones.z_in1;
    for (const [a, b] of [[at({}), at({ fills: null })], [at({ fills: null }), at({})], [at({}), at({}, without)], [at({}), at({ activeLayer: "top" })], [at({}), at({ hidden: new Set(["in1"]) })]]) {
      const [box, ...rest] = diffBoxes(a, b)!;
      expect(rest).toEqual([]);
      expect(box.minX).toBeLessThan(1);
      expect(box.maxX).toBeGreaterThan(29);
    }
    expect(diffBoxes(at({}), at({}))).toEqual([]);
  });

  it("picks a zone by its outline or its visible fill, never by an empty interior", () => {
    const pickAt = (x: number, y: number, o: Partial<PcbSceneOptions>) =>
      new PickIndex(buildPcbScene(snap, sixOpts({ fills, ...o }))).pick(x, -y, { tol: 0.1, activeLayer: o.activeLayer })?.ref ?? null;
    const plane = { kind: "zone", id: "z_in1" };
    expect(pickAt(5, 5, { activeLayer: "in1" })).toEqual(plane);
    expect(pickAt(15, 5, { activeLayer: "in1" })).toBeNull(); // the gap in the fill
    expect(pickAt(5, 5, { activeLayer: "in1", fills: null })).toBeNull();
    expect(pickAt(5, 5, { activeLayer: "in1", outlineView: true })).toBeNull();
    expect(pickAt(1, 5, { activeLayer: "in1", fills: null })).toEqual(plane);
    expect(pickAt(1, 5, { activeLayer: "in1", outlineView: true })).toEqual(plane);
  });

  it("the backend fills a pour as one path, hatches inside a clip, and dims a stroke-only outline", () => {
    const target = stubContext(600, 400);
    const alphas: number[] = [];
    const ctx = target.ctx;
    const stroke = ctx.stroke.bind(ctx);
    ctx.stroke = (() => {
      alphas.push(ctx.globalAlpha);
      stroke();
    }) as typeof ctx.stroke;
    const r = new Canvas2DRenderer(ctx, { createSurface: null, resolveColour: () => "#000" });
    const [top, in1] = zones({ activeLayer: "top" });
    r.setScene({ layers: [{ key: "L", order: 0, alpha: 1 }], objects: [top, { ...in1, ops: in1.ops.map((op) => ({ ...op, alpha: 0.5 }) as DrawOp) }].map((o) => ({ ...o, layerKey: "L" })), bounds: null });
    r.render({ x0: 0, y0: -20, scale: 20, width: 600, height: 400, dpr: 1 });
    expect(target.calls.filter((c) => c.fn === "fill")).toHaveLength(1);
    expect(target.calls.filter((c) => c.fn === "fill")[0].args).toEqual(["evenodd"]);
    expect(target.calls.filter((c) => c.fn === "clip").map((c) => c.args)).toEqual([["evenodd"]]);
    expect(alphas).toEqual([1, 0.5, 0.5]); // the solid pour's outline, then the hatch and its outline
  });
});

describe("active layer on a 6-layer board: on top, opaque, in its Layers panel colour", () => {
  const KEYS = SIX.map(layerKey);
  const COLOURS: Record<string, string> = { top: "#ff0000", in1: "#ffbf00", in2: "#00ff00", in3: "#8000ff", in4: "#ff8000", bottom: "#0000ff" };
  /** The four-layer board (SMD parts on both sides, a DIP) with a net-named track on each of six layers. */
  const board = () => {
    const s = referenceFourLayer();
    const { pcb } = s.project;
    pcb.zones = {};
    pcb.tracks = {};
    SIX.forEach((layer, i) => {
      const y = 2_000_000 + i * 1_000_000;
      pcb.tracks[`k${i}`] = { id: `k${i}`, layer, width: 200_000, a: { x: 2_000_000, y }, b: { x: 9_000_000, y }, net: `N${i}` };
      pcb.zones[`z${i}`] = { id: `z${i}`, layer, net: "GND", outline: [{ x: 0, y: 0 }, { x: 50_000_000, y: 0 }, { x: 50_000_000, y: 40_000_000 }], clearance: 300_000 };
    });
    return s;
  };
  const scene = (o: Partial<PcbSceneOptions> = {}) => buildPcbScene(board(), opts(SIX, { colourOf: (l) => COLOURS[layerKey(l)], ...o }));
  const colours = (ops: DrawOp[]) => [...new Set(ops.map((op) => ("colour" in op ? op.colour : op.fill)))];

  it("every layer, once active, is the last copper layer drawn and the only one at full strength", () => {
    expect(INACTIVE_ALPHA).toBeGreaterThan(0.2);
    expect(INACTIVE_ALPHA).toBeLessThanOrEqual(0.4);
    for (const active of KEYS) {
      expect(copperDrawOrder(SIX, active)[5]).toBe(active);
      const layers = pcbLayers(SIX, active);
      expect(layers.map((l) => l.order)).toEqual(layers.map((_, i) => i));
      const last = (k: string) => Math.max(...layers.filter((l) => l.key.startsWith(`${k}:`)).map((l) => l.order));
      const first = Math.min(...layers.filter((l) => l.key.startsWith(`${active}:`)).map((l) => l.order));
      for (const k of KEYS) {
        const own = layers.filter((l) => l.key.startsWith(`${k}:`));
        expect(own.length).toBeGreaterThan(0);
        for (const l of own) expect(l.alpha, `${l.key}, ${active} active`).toBe(k === active ? 1 : INACTIVE_ALPHA);
        if (k !== active) expect(last(k)).toBeLessThan(first);
      }
      expect(layers.find((l) => l.key === "multi")!.order).toBeGreaterThan(last(active));
    }
  });

  it("tracks and SMD pads carry their layer's colour; through-hole pads and vias the multi-layer one", () => {
    const by = new Map(scene().objects.map((o) => [o.key, o]));
    KEYS.forEach((k, i) => {
      expect(by.get(`track:k${i}`)!.layerKey).toBe(`${k}:copper`);
      expect(colours(by.get(`track:k${i}`)!.ops)).toEqual([COLOURS[k]]);
    });
    expect(colours(by.get("pad:fp_1:1")!.ops)).toEqual([COLOURS.top]);
    expect(colours(by.get("pad:fp_2:1")!.ops)).toEqual([COLOURS.bottom]);
    expect(colours(by.get("pad:fp_3:1")!.ops)).toEqual([MULTI_LAYER_COLOUR]);
    expect(colours(by.get("via:v2")!.ops)).toEqual([MULTI_LAYER_COLOUR]);
  });

  it("a colour change alters the signatures of that layer's copper only", () => {
    const a = new Map(scene().objects.map((o) => [o.key, o.sig]));
    const changed = scene({ colourOf: (l) => (l === "bottom" ? "#123456" : COLOURS[layerKey(l)]) }).objects.filter((o) => a.get(o.key) !== o.sig).map((o) => o.key);
    expect(changed.sort()).toEqual(["pad:fp_2:1", "pad:fp_2:2", "track:k5", "zone:z5"]);
  });

  it("a hidden layer yields no copper, pad numbers, net names or zones, also while it is active; showing restores", () => {
    for (const [i, k] of KEYS.entries()) {
      const on = scene({ activeLayer: k }).objects;
      expect(on.some((o) => o.key === `netname:k${i}`)).toBe(true);
      const off = scene({ activeLayer: k, hidden: new Set([k]) }).objects;
      expect(off.filter((o) => o.layerKey.startsWith(`${k}:`) && !o.layerKey.endsWith(":silk")).map((o) => o.key)).toEqual([]);
      expect(off.filter((o) => o.key.startsWith("track:"))).toHaveLength(5);
      expect(off.some((o) => o.key === "pad:fp_3:1")).toBe(true); // through-hole: still on the other layers
    }
    const none = scene({ hidden: new Set(KEYS) }).objects;
    expect(none.filter((o) => /^(track|zone|via|viadrill|pad|paddrill|padnum|netname):/.test(o.key))).toEqual([]);
  });

  it("only the active layer's net names are built: text is painted over the composited copper", () => {
    const names = (activeLayer: string) => scene({ activeLayer }).objects.filter((o) => o.key.startsWith("netname:")).map((o) => o.key);
    expect(names("in2")).toEqual(["netname:k2"]);
    expect(names("bottom")).toEqual(["netname:k5"]);
  });

  it("a blind via that does not reach the active layer is dimmed under it, hole included", () => {
    const at = (activeLayer: string, key: string) => scene({ activeLayer }).objects.find((o) => o.key === key)!.layerKey;
    expect([at("in1", "via:v1"), at("in1", "viadrill:v1")]).toEqual(["multi", "drill"]); // F.Cu to In2.Cu
    expect([at("bottom", "via:v1"), at("bottom", "viadrill:v1")]).toEqual(["multi:off", "multi:off"]);
    expect([at("bottom", "via:v2"), at("bottom", "viadrill:v2")]).toEqual(["multi", "drill"]);
  });

  it("every change of the active layer redraws the canvas", () => {
    const target = stubContext(600, 400);
    const r = new Canvas2DRenderer(target.ctx, { createSurface: stubSurfaces([]).create, resolveColour: () => "#123456", now: () => 0 });
    const v: ViewTransform = { x0: 0, y0: -40, scale: 10, width: 600, height: 400, dpr: 1 };
    r.setScene(scene({ activeLayer: "top" }));
    r.render(v);
    for (const k of ["bottom", "in2", "in1", "in4", "in3", "top"]) {
      r.setScene(scene({ activeLayer: k }));
      expect(r.render(v).fullLayers, k).toBeGreaterThan(0);
      expect(r.render(v).fullLayers, k).toBe(0);
    }
  });

  it("picks the active layer's track over a part on another layer, and that part over a pour", () => {
    const s = referenceBasic();
    s.project.pcb.tracks.under = { id: "under", layer: "bottom", width: 200_000, a: { x: 8_000_000, y: 10_000_000 }, b: { x: 12_000_000, y: 10_000_000 }, net: "GND" };
    const pour: FillView = { zone_id: "zon_1", layer: "bottom", net: "GND", islands: 1, removed_islands: 0, filled_area_mm2: 504, pitch: 100_000, rects: [], polygons: rectPolygons([[1e6, 1e6, 29e6, 19e6]]) };
    const pk = new PickIndex(buildPcbScene(s, opts(["top", "bottom"], { activeLayer: "bottom", fills: [pour] })));
    const at = (y: number, activeLayer: string) => pk.pick(10, -y, { tol: 0.05, activeLayer })?.ref ?? null;
    expect(at(10, "top")).toEqual({ kind: "footprint", id: "fp_0" });
    expect(at(10, "bottom")).toEqual({ kind: "track", id: "under" });
    expect(at(10.5, "bottom")).toEqual({ kind: "footprint", id: "fp_0" }); // over the B.Cu pour
    expect(at(5, "bottom")).toEqual({ kind: "zone", id: "zon_1" });
  });
});

describe("picking", () => {
  const pk = new PickIndex(basic());
  const at = (x: number, y: number, o: PickOptions = {}) => pk.pick(x, -y, { tol: 0.1, ...o })?.ref ?? null;

  it("returns what the topmost SVG element would be: via > footprint > track > zone", () => {
    expect(at(10, 10)).toEqual({ kind: "footprint", id: "fp_0" });
    expect(at(15, 10)).toEqual({ kind: "track", id: "trk_1" });
    expect(at(15, 15)).toEqual({ kind: "via", id: "via_1" });
    expect(at(1, 5)).toEqual({ kind: "zone", id: "zon_1" });
    expect(at(5, 5)).toBeNull(); // inside the outline of a zone that is not filled
    expect(at(40, 40)).toBeNull();
    expect(at(10.9, 10, { kinds: ["track"] })).toEqual({ kind: "track", id: "trk_1" });
  });

  it("active-layer-exclusive picking: a miss is a miss, through-hole objects pick on every layer", () => {
    expect(at(1, 5, { activeLayer: "top" })).toBeNull();
    expect(at(1, 5, { activeLayer: "bottom" })).toEqual({ kind: "zone", id: "zon_1" });
    expect(at(15, 10, { activeLayer: "bottom" })).toBeNull();
    const four = new PickIndex(buildPcbScene(referenceFourLayer(), opts(FOUR)));
    const p4 = (x: number, y: number, activeLayer: string) => four.pick(x, -y, { tol: 0.05, activeLayer })?.ref ?? null;
    expect(p4(17.46, 26.19, "in2")).toEqual({ kind: "footprint", id: "fp_3" });
    expect(p4(26, 22, "bottom")).toBeNull();
    expect(p4(26, 22, "in1")).toEqual({ kind: "via", id: "v1" });
  });

  it("grid index returns each overlapping item once, in draw order", () => {
    const boxes = [
      { minX: 0, minY: 0, maxX: 1, maxY: 1 },
      { minX: 5, minY: 5, maxX: 6, maxY: 6 },
      { minX: -100, minY: -100, maxX: 100, maxY: 100 },
      { minX: 0.5, minY: 0.5, maxX: 5.5, maxY: 5.5 },
    ];
    const g = new GridIndex(boxes, 1);
    expect(g.query({ minX: 0.6, minY: 0.6, maxX: 0.7, maxY: 0.7 })).toEqual([0, 2, 3]);
    expect(g.query({ minX: 200, minY: 200, maxX: 201, maxY: 201 })).toEqual([]);
  });
});

describe("Canvas2D backend: composite cache, dirty rectangles, deferred zoom redraw, level of detail", () => {
  const view = (o: Partial<ViewTransform> = {}): ViewTransform => ({ x0: 0, y0: -20, scale: 20, width: 600, height: 400, dpr: 1, ...o });
  const setup = (scene = basic()) => {
    const log: Call[] = [];
    const target = stubContext(600, 400);
    const clock = { t: 0 };
    const r = new Canvas2DRenderer(target.ctx, { createSurface: stubSurfaces(log).create, resolveColour: () => "#123456", now: () => clock.t });
    r.setScene(scene);
    return { r, target, clock, log };
  };
  // Non-empty cached layers of the basic board: bottom:zone, top:copper, top:silk, multi, outline, drill.
  const CACHED = 6;

  it("draws every layer once, then shows the composite while the view is unchanged", () => {
    const { r } = setup();
    const first = r.render(view());
    expect(first.fullLayers).toBe(CACHED);
    // top:padNumbers is drawn live; top:netNames is skipped: a 10 px name cannot fit a 0.25 mm
    // track (5 px) at 20 px/mm.
    expect(first).toMatchObject({ directLayers: 1, lodLayers: 1, stale: false });
    expect(r.render(view())).toMatchObject({ fullLayers: 0, dirtyRects: 0, cachedLayers: CACHED });
  });

  it("pans by shifting the composite and redrawing only the exposed strips", () => {
    const { r } = setup();
    r.render(view());
    expect(r.render(view({ x0: -0.25 }))).toMatchObject({ fullLayers: 0, dirtyRects: 1 }); // 5 px right
    // 10 px left and 10 px down: two strips.
    expect(r.render(view({ x0: 0.25, y0: -20.5 }))).toMatchObject({ fullLayers: 0, dirtyRects: 2 });
  });

  it("snaps a sub-pixel pan to whole device pixels instead of redrawing", () => {
    const { r } = setup();
    r.render(view());
    // 0.26 px: snapped to no move at all.
    expect(r.render(view({ x0: -0.013 }))).toMatchObject({ fullLayers: 0, dirtyRects: 0, cachedLayers: CACHED });
    // 2.5 px: shifted 3 px, one strip.
    expect(r.render(view({ x0: -0.125 }))).toMatchObject({ fullLayers: 0, dirtyRects: 1 });
    // 5.2 px in all, 2.2 px from the composite (now at 3 px): shifted 2 px more.
    expect(r.render(view({ x0: -0.26 }))).toMatchObject({ fullLayers: 0, dirtyRects: 1 });
  });

  it("shows the scaled composite while a zoom moves and redraws it once the zoom settles", () => {
    const { r, clock } = setup();
    r.render(view());
    clock.t = 1000;
    expect(r.render(view({ scale: 25 }))).toMatchObject({ fullLayers: 0, stale: true, cachedLayers: CACHED });
    clock.t = 1050;
    expect(r.render(view({ scale: 26 }))).toMatchObject({ fullLayers: 0, stale: true });
    clock.t = 1050 + SETTLE_MS - 1;
    expect(r.render(view({ scale: 26 })).stale).toBe(true);
    clock.t = 1050 + SETTLE_MS;
    expect(r.render(view({ scale: 26 }))).toMatchObject({ fullLayers: CACHED, stale: false });
    expect(r.render(view({ scale: 26 }))).toMatchObject({ fullLayers: 0, dirtyRects: 0, stale: false });
  });

  it("redraws a zoom at once when the scaled composite would be too far off", () => {
    const { r, clock } = setup();
    r.render(view());
    clock.t = 1000;
    expect(r.render(view({ scale: 20 * STALE_ZOOM_RANGE[1] * 1.01 }))).toMatchObject({ fullLayers: CACHED, stale: false });
    clock.t = 1010;
    expect(r.render(view({ scale: 20 * STALE_ZOOM_RANGE[1] * 1.01 * STALE_ZOOM_RANGE[0] * 0.99 }))).toMatchObject({ fullLayers: CACHED, stale: false });
  });

  it("an edit during a moving zoom redraws at once (no stale frame for changed objects)", () => {
    const { r, clock } = setup();
    r.render(view());
    clock.t = 1000;
    expect(r.render(view({ scale: 22 })).stale).toBe(true);
    const snap = referenceBasic();
    snap.project.pcb.tracks.trk_1.b = { x: 19_200_000, y: 12_000_000 };
    r.setScene(buildPcbScene(snap, opts(["top", "bottom"])));
    clock.t = 1010;
    expect(r.render(view({ scale: 22 }))).toMatchObject({ fullLayers: CACHED, stale: false });
  });

  it("an edit redraws only the changed object's rectangle", () => {
    const { r } = setup();
    r.render(view());
    const snap = referenceBasic();
    snap.project.pcb.tracks.trk_1.b = { x: 19_200_000, y: 12_000_000 };
    r.setScene(buildPcbScene(snap, opts(["top", "bottom"])));
    expect(r.render(view())).toMatchObject({ fullLayers: 0, dirtyRects: 1 });
  });

  it("a layer-stack change (active side switch) redraws the composite: opacity is baked in", () => {
    const { r } = setup();
    r.render(view());
    r.setScene(basic({ activeLayer: "bottom" }));
    expect(r.render(view()).fullLayers).toBe(CACHED);
  });

  it("draws translucent layers through the scratch surface and opaque ones straight into the composite", () => {
    const { r, log } = setup();
    r.render(view());
    // One translucent layer with objects (bottom:zone, the far side): one region copy into the
    // composite; then the composite is copied to the screen (logged on the target, not `log`).
    expect(log.filter((c) => c.fn === "drawImage")).toHaveLength(1);
  });

  it("skips objects under half a CSS pixel", () => {
    const tiny: RenderObject = {
      key: "dot",
      ref: null,
      layerKey: "L",
      bbox: { minX: 0, minY: 0, maxX: 0.01, maxY: 0.01 },
      hit: () => false,
      ops: [{ t: "circle", cx: 0.005, cy: 0.005, r: 0.005, fill: "#fff" }],
      sig: "dot",
    };
    const target = stubContext(600, 400);
    const r = new Canvas2DRenderer(target.ctx, { createSurface: null, resolveColour: () => "#000" });
    r.setScene({ layers: [{ key: "L", order: 0, alpha: 1 }], objects: [tiny], bounds: null });
    r.render(view({ y0: 0, scale: 20 })); // 0.2 px
    expect(target.calls.filter((c) => c.fn === "arc")).toHaveLength(0);
    r.render(view({ y0: 0, scale: 100 })); // 1 px
    expect(target.calls.filter((c) => c.fn === "arc")).toHaveLength(1);
  });

  it("diffs layers by signature and gives up past the dirty-rectangle limit", () => {
    const a = basic().objects;
    expect(diffBoxes(a, a)).toEqual([]);
    const many: RenderObject[] = Array.from({ length: MAX_DIRTY_RECTS + 1 }, (_, i) => ({ ...a[0], key: `k${i}` }));
    expect(diffBoxes([], many)).toBeNull();
  });

  it("strokes all segments of one colour and width as one path", () => {
    const seg = (i: number): RenderObject => ({
      key: `s${i}`,
      ref: null,
      layerKey: "L",
      bbox: { minX: 0, minY: i, maxX: 10, maxY: i + 0.2 },
      hit: () => false,
      ops: [{ t: "seg", a: [0, i], b: [10, i], width: 0.2, colour: "#c0392b" }],
      sig: String(i),
    });
    const target = stubContext(600, 400);
    const r = new Canvas2DRenderer(target.ctx, { createSurface: null, resolveColour: () => "#000" });
    r.setScene({ layers: [{ key: "L", order: 0, alpha: 1 }], objects: [seg(1), seg(2), seg(3)], bounds: null });
    r.render(view({ y0: 0 }));
    expect(target.calls.filter((c) => c.fn === "stroke")).toHaveLength(1);
    expect(target.calls.filter((c) => c.fn === "moveTo")).toHaveLength(3);
  });

  it("pad numbers are constant-pixel: drawn where they fit the pad, hidden when zoomed out", () => {
    const texts = (scale: number) => {
      const target = stubContext(600, 400);
      const r = new Canvas2DRenderer(target.ctx, { createSurface: null, resolveColour: () => "#000" });
      r.setScene(basic());
      r.render(view({ scale }));
      return target.calls.filter((c) => c.fn === "fillText").map((c) => String(c.args[0]));
    };
    // 20 px/mm: a 0.8 x 0.9 mm pad is 16 x 18 px, room for a 10 px "1"; the 0.25 mm track (5 px)
    // has no room for its net name; the refdes (0.9 mm = 18 px) is shown.
    expect(texts(20).sort()).toEqual(["1", "1", "2", "2", "R1", "R2"]);
    // 5 px/mm: no pad number fits and the refdes is under 5 px.
    expect(texts(5)).toEqual([]);
  });

  it("draws the overlay (selection outline) over the composited layers", () => {
    const { r, target } = setup();
    r.setOverlay({
      items: [
        {
          pts: [
            [8, -11],
            [12, -11],
            [12, -9],
            [8, -9],
          ],
          closed: true,
          colour: "--accent",
          px: 2,
        },
      ],
    });
    r.render(view());
    const fns = target.calls.map((c) => c.fn);
    expect(fns.lastIndexOf("stroke")).toBeGreaterThan(fns.lastIndexOf("drawImage"));
    expect(fns).toContain("setLineDash");
  });
});
