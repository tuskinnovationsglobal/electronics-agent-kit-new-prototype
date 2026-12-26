// Real courtyards and pad sides (ADR-0121) in the PCB view: the shape that is drawn, what a click in the
// hollow of a ring reaches, pads on the board's other side, and what the inspector says about the body.
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { layerColour, stackLayers } from "../layers";
import { PcbView } from "../PcbView";
import { padAt } from "../routeTool";
import { courtyardKind, NO_SELECTION, selectionModel } from "../shell/inspectorModel";
import type { FootprintDef, Point, Snapshot } from "../types";
import { Canvas2DRenderer } from "./canvas2d";
import { shieldBoard } from "./fixtures";
import { inRings } from "./geometry";
import { buildPcbScene, INACTIVE_ALPHA } from "./pcbScene";
import { PickIndex } from "./pick";
import { stubContext } from "./stubContext.test-util";
import type { Pt } from "./types";

const nm = (v: number) => v * 1_000_000;
const pt = (x: number, y: number): Point => ({ x: nm(x), y: nm(y) });
const sceneOf = (s: Snapshot, activeLayer = "top", hidden: string[] = []) =>
  buildPcbScene(s, { order: stackLayers(s.project.pcb.board.stackup).map((l) => l.layer), hidden: new Set(hidden), colourOf: layerColour, activeLayer, airwires: null });
const objectOf = (s: Snapshot, key: string, activeLayer = "top", hidden: string[] = []) => sceneOf(s, activeLayer, hidden).objects.find((o) => o.key === key);
/** Board mm, Y up. */
const picked = (s: Snapshot, x: number, y: number, activeLayer = "top") => new PickIndex(sceneOf(s, activeLayer)).pick(x, -y, { tol: 0.1, activeLayer })?.ref.id ?? null;
const stacked = (s: Snapshot, x: number, y: number, activeLayer = "top") => new PickIndex(sceneOf(s, activeLayer)).stack(x, -y, { tol: 0.1, activeLayer }).map((h) => `${h.ref.id}${h.object.pad ? `.${h.object.pad}` : ""}`);
/** The can as an old project has it: a filled rectangle. */
const filled = () => {
  const s = shieldBoard();
  delete s.geometry.footprints[0].courtyard;
  return s;
};

afterEach(cleanup);

describe("courtyard shape", () => {
  it("a ring is drawn as its two lines in the courtyard style, a part without a shape as its rectangle", () => {
    const can = objectOf(shieldBoard(), "footprint:fp_can")!;
    expect(can.layerKey).toBe("top:silk");
    const lines = can.ops.filter((op) => op.t === "poly");
    expect(lines).toHaveLength(2);
    expect(can.ops.some((op) => op.t === "rect")).toBe(false);
    for (const l of lines) expect(l).toMatchObject({ stroke: "--c-courtyard", lineWidth: 0.05 });
    expect(lines[1].t === "poly" && lines[1].pts).toEqual([[13.25, -8.75], [30.75, -8.75], [30.75, -21.25], [13.25, -21.25]]);
    expect(objectOf(shieldBoard(), "footprint:fp_1")!.ops[0]).toMatchObject({ t: "rect", stroke: "--c-courtyard", lineWidth: 0.05 });
  });

  it("a flattened circle keeps its corners and is picked as a circle; a changed shape redraws", () => {
    const s = filled();
    const before = objectOf(s, "footprint:fp_can")!.sig;
    s.geometry.footprints[0].courtyard = [Array.from({ length: 48 }, (_, i) => pt(22 + 7.75 * Math.cos((i * Math.PI) / 24), 15 + 7.75 * Math.sin((i * Math.PI) / 24)))];
    const o = objectOf(s, "footprint:fp_can")!;
    expect(o.ops[0].t === "poly" && o.ops[0].pts).toHaveLength(48);
    expect(o.sig).not.toBe(before);
    expect(o.hit(22, -15, 0)).toBe(true);
    // The corner of its bounding box, away from every pad.
    expect(o.hit(29, -21.2, 0)).toBe(false);
  });

  it("the area between lines is even-odd, and near a line within the tolerance", () => {
    const ring: Pt[][] = [[[0, 0], [10, 0], [10, 10], [0, 10]], [[2, 2], [8, 2], [8, 8], [2, 8]]];
    expect([[1, 5], [5, 5], [11, 5]].map(([x, y]) => inRings(ring, x, y))).toEqual([true, false, false]);
    expect([inRings(ring, 2.2, 5, 0.3), inRings(ring, 2.4, 5, 0.3)]).toEqual([true, false]);
  });

  it("the selection tint covers the ring, not the parts in its hollow", () => {
    const { ctx, calls } = stubContext(200, 200);
    const r = new Canvas2DRenderer(ctx, { createSurface: null, resolveColour: (c) => c });
    const { area, selPoly } = objectOf(shieldBoard(), "footprint:fp_can")!;
    r.setOverlay({ items: [{ pts: selPoly!, closed: true, colour: "#f00", px: 2, fill: "#0f0", area }] });
    r.render({ x0: 0, y0: -30, scale: 5, width: 200, height: 200, dpr: 1 });
    expect(calls.filter((c) => c.fn === "fill").map((c) => c.args)).toEqual([["evenodd"]]);
  });

  it("SVG view: the ring is one even-odd path", () => {
    const { container } = render(<PcbView snapshot={shieldBoard()} selected={null} onSelect={() => {}} />);
    const path = container.querySelector('[data-footprint-id="fp_can"] path.courtyard')!;
    expect(path.getAttribute("fill-rule")).toBe("evenodd");
    expect(path.getAttribute("d")!.match(/M/g)).toHaveLength(2);
    expect(container.querySelector('[data-footprint-id="fp_1"] rect.courtyard')).toBeTruthy();
  });
});

describe("picking in a ring courtyard", () => {
  it("a click in the hollow reaches the part, the pad and the track inside, never the frame", () => {
    const s = shieldBoard();
    expect(picked(s, 22, 15)).toBe("fp_1");
    expect(picked(s, 27, 19)).toBe("trk_in");
    expect(stacked(s, 27, 19)).toEqual(["trk_in"]);
    expect(stacked(s, 16, 11)).toEqual(["fp_2"]);
    expect(picked(s, 27, 11)).toBeNull();
    // Filled, the same courtyard takes the click on the track.
    expect(picked(filled(), 27, 19)).toBe("fp_can");
  });
  it("its wall and its pads still pick the frame", () => {
    const s = shieldBoard();
    expect(picked(s, 13, 21.6)).toBe("fp_can");
    expect(stacked(s, 22, 22)).toEqual(["fp_can.1", "fp_can"]);
  });
});

describe("pads on the other side of the board", () => {
  it("are drawn with that side's layer and colour, dimmed and hidden with it", () => {
    const s = shieldBoard();
    const [front, back] = ["pad:fp_edge:1", "pad:fp_edge:2"].map((k) => objectOf(s, k)!);
    expect([front.layerKey, back.layerKey]).toEqual(["top:copper", "bottom:copper"]);
    expect(back.ops[0]).toMatchObject({ fill: layerColour("bottom") });
    expect(sceneOf(s).layers.find((l) => l.key === back.layerKey)!.alpha).toBe(INACTIVE_ALPHA);
    expect(sceneOf(s, "bottom").layers.find((l) => l.key === back.layerKey)!.alpha).toBe(1);
    expect(objectOf(s, "pad:fp_edge:2", "top", ["bottom"])).toBeUndefined();
    expect(objectOf(s, "pad:fp_edge:1", "top", ["bottom"])).toBeDefined();
    expect(objectOf(s, "pad:fp_edge:2", "bottom", ["top"])).toBeDefined();
    // Only the active side's numbers are written.
    expect([objectOf(s, "padnum:fp_edge:2"), objectOf(s, "padnum:fp_edge:2", "bottom")].map((o) => o !== undefined)).toEqual([false, true]);
  });
  it("are picked on that side, and a route starts on the pad of the active layer", () => {
    const s = shieldBoard();
    expect(stacked(s, 3, 15)[0]).toBe("fp_edge.1");
    expect(stacked(s, 3, 15, "bottom")[0]).toBe("fp_edge.2");
    // Past the body, a pad of the other side does not stand for the part on this one.
    s.geometry.footprints[3].pads[1].position = pt(3, 20);
    expect(picked(s, 3, 20)).toBeNull();
    expect(picked(s, 3, 20, "bottom")).toBe("fp_edge");
    const fps = shieldBoard().geometry.footprints;
    expect([padAt(fps, pt(3, 15), 0, "top")?.number, padAt(fps, pt(3, 15), 0, "bottom")?.number]).toEqual(["1", "2"]);
  });
  it("SVG view: the pad is with the other layer, not in its part's group", () => {
    const { container } = render(<PcbView snapshot={shieldBoard()} selected={null} onSelect={() => {}} />);
    const pads = (sel: string) => [...container.querySelectorAll(`${sel}[data-footprint-id="fp_edge"] [data-pad]`)].map((p) => p.getAttribute("data-pad"));
    expect(pads(".footprint")).toEqual(["1"]);
    expect(pads(".multi-pads")).toEqual(["2"]);
  });
});

describe("inspector", () => {
  const values = (s: Snapshot, ...footprints: string[]) => Object.fromEntries(selectionModel(s, { ...NO_SELECTION, footprints })!.fields.map((f) => [f.id, f.value]));
  it("names the courtyard, the clear height and an assumed body height", () => {
    const s = shieldBoard();
    const can = values(s, "fp_can");
    expect([can.courtyard, can["clear-height"]]).toEqual(["ring", "5.800 mm"]);
    expect(can["body-height"]).toMatch(/^6\.000 mm \(assumed/);
    const u2 = values(s, "fp_1");
    expect([u2.courtyard, u2["body-height"], u2["clear-height"]]).toEqual(["rectangle", "1.750 mm", undefined]);
    const lib = s.project.library as unknown as Record<string, { footprint: FootprintDef }>;
    lib.CAN.footprint.body_cavity = { clear_height: null, open_top: true };
    expect(values(s, "fp_can")["clear-height"]).toBe("open top");
    lib.CAN.footprint.body_cavity = null;
    expect(values(s, "fp_can")["clear-height"]).toBe("not given");
    delete s.project.library;
    expect(values(s, "fp_can").courtyard).toBeUndefined();
  });
  it("tells rectangles, circles and polygons apart", () => {
    const of = (points: Point[], arcs?: { edge: number; sweep_deg: number }[]) => courtyardKind({ courtyard: [{ outline: { points, arcs } }] });
    expect(of([pt(-1, -1), pt(1, -1), pt(1, 1), pt(-1, 1)])).toBe("rectangle");
    expect(of([pt(-1, 0), pt(1, 0)], [{ edge: 0, sweep_deg: 180 }, { edge: 1, sweep_deg: 180 }])).toBe("circle");
    expect(of([pt(-1, -1), pt(2, -1), pt(1, 1), pt(-1, 1)])).toBe("polygon");
  });
});
