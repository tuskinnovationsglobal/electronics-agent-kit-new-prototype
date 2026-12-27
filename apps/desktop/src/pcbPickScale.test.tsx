// Clicking on a dense 6-layer board (render/denseBoard.ts), through the real editor: pointer events
// on its canvas, its own zoom and mirror, and the picking code behind them. What should be selected is
// worked out here from the board data alone.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EditCtx } from "./EditContext";
import { layerColour, layerKey, padSide } from "./layers";
import { resetPcbProbe } from "./pcbProbe";
import { PcbView } from "./PcbView";
import { DENSE_ORDER, denseAirwires, denseBoard, denseFills } from "./render/denseBoard";
import { setCanvas2dAvailableForTests } from "./render/flag";
import { segDist } from "./render/geometry";
import { buildPcbScene } from "./render/pcbScene";
import { PickIndex } from "./render/pick";
import { PX_PER_MM_AT_100 } from "./shell/CanvasStrip";
import { editorContext, resetInspectorStore } from "./shell/inspectorModel";
import { canvasControls, DocIdContext, forgetViewports } from "./shell/viewState";
import type { Id, Snapshot, Track } from "./types";

const DOC = "pcb:dense";
const snap = denseBoard();
const fills = denseFills(snap);
const air = denseAirwires(snap);
const tracks = Object.values(snap.project.pcb.tracks);

/** The pane, as a window at 125 % or 150 % scaling gives it: fractional, not at the origin. */
const PANE = { left: 48.4, top: 130.8, width: 1283.2, height: 742.4 };
const CENTRE: [number, number] = [690, 502];
const realGetContext = HTMLCanvasElement.prototype.getContext;
const realRect = Element.prototype.getBoundingClientRect;
/** A 2D context that takes every call and keeps nothing (thousands of objects are drawn). */
const nullContext = () => new Proxy({} as Record<string, unknown>, { get: (t, k) => (k in t ? t[k as string] : k === "measureText" ? () => ({ width: 1e9 }) : () => undefined), set: (t, k, v) => ((t[k as string] = v), true) });

beforeEach(() => {
  localStorage.clear();
  resetInspectorStore();
  resetPcbProbe();
  forgetViewports();
  Element.prototype.getBoundingClientRect = () => ({ ...PANE, x: PANE.left, y: PANE.top, right: PANE.left + PANE.width, bottom: PANE.top + PANE.height, toJSON: () => ({}) }) as DOMRect;
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
  setCanvas2dAvailableForTests(true);
  HTMLCanvasElement.prototype.getContext = nullContext as unknown as typeof HTMLCanvasElement.prototype.getContext;
});
afterEach(() => {
  cleanup();
  HTMLCanvasElement.prototype.getContext = realGetContext;
  Element.prototype.getBoundingClientRect = realRect;
  setCanvas2dAvailableForTests(null);
  vi.unstubAllGlobals();
});

const edit: EditCtx = { execute: async () => {}, busy: false, library: [], notify: () => {} };
function Desk({ s }: { s: Snapshot }) {
  const [selected, setSelected] = useState<Id | null>(null);
  return (
    <DocIdContext.Provider value={DOC}>
      <PcbView snapshot={s} selected={selected} onSelect={setSelected} edit={edit} airwires={air} zoneFills={fills} />
    </DocIdContext.Provider>
  );
}
const TAB: Record<string, string> = { top: "F.Cu", in2: "In2.Cu", bottom: "B.Cu" };
function open(layer: string, flip: boolean) {
  const r = render(<Desk s={snap} />);
  if (layer !== "top") fireEvent.click(screen.getByRole("tab", { name: TAB[layer] }));
  if (flip) fireEvent.click(screen.getByRole("button", { name: "Flip board" }));
  return r.container.querySelector("svg.canvas")!;
}

/** Zoom so that board point (x, y) is `offset` CSS px from the middle of the pane at `scale` px/mm. */
function look(x: number, y: number, scale: number, offset: [number, number], flip: boolean) {
  const half = PANE.height / 1.8 / scale / 2;
  const cx = x - ((flip ? -1 : 1) * offset[0]) / scale;
  const cy = -y - offset[1] / scale;
  act(() => canvasControls(DOC)!.zoomTo({ minX: cx - half, maxX: cx + half, minY: cy - half, maxY: cy + half }));
}
const sent = (v: number) => new MouseEvent("pointerdown", { clientX: v }).clientX;
/** Press and release at a client point; returns the board point under it, from the SVG's own view box. */
function clickAt(svg: Element, clientX: number, clientY: number, flip: boolean): [number, number] {
  fireEvent.pointerDown(svg, { clientX, clientY, button: 0, buttons: 1 });
  fireEvent.pointerUp(svg, { clientX, clientY, button: 0 });
  const [vx, vy, vw, vh] = svg.getAttribute("viewBox")!.split(" ").map(Number);
  const s = Math.min(PANE.width / vw, PANE.height / vh);
  const dx = sent(clientX) - (PANE.left + PANE.width / 2);
  const dy = sent(clientY) - (PANE.top + PANE.height / 2);
  return [vx + vw / 2 + ((flip ? -1 : 1) * dx) / s, -(vy + vh / 2 + dy / s)];
}
const picked = (): string => {
  const s = editorContext(DOC)!.selection;
  return s.tracks[0] ?? s.vias[0] ?? s.pads[0] ?? s.footprints[0] ?? s.zones[0] ?? (s.nets[0] ? `net ${s.nets[0]}` : "nothing");
};

/** Distance in mm from a board point to every track, via and pad on a layer (0 on it), nearest first. */
function nearest(layer: string, x: number, y: number): { ids: string[]; d: number }[] {
  const mm = (v: number) => v / 1e6;
  const out: { ids: string[]; d: number }[] = [];
  for (const t of tracks) if (layerKey(t.layer) === layer) out.push({ ids: [t.id], d: Math.max(0, segDist(x, y, [mm(t.a.x), mm(t.a.y)], [mm(t.b.x), mm(t.b.y)]) - mm(t.width) / 2) });
  for (const v of Object.values(snap.project.pcb.vias)) out.push({ ids: [v.id], d: Math.max(0, Math.hypot(x - mm(v.position.x), y - mm(v.position.y)) - mm(v.diameter) / 2) });
  for (const f of snap.geometry.footprints)
    for (const p of f.pads)
      if (p.kind === "tht" || padSide(f, p) === layer) out.push({ ids: [`${f.id}:${p.number}`, f.id], d: Math.hypot(Math.max(0, Math.abs(x - mm(p.position.x)) - mm(p.size_x) / 2), Math.max(0, Math.abs(y - mm(p.position.y)) - mm(p.size_y) / 2)) });
  return out.sort((a, b) => a.d - b.d).slice(0, 8);
}

const sample = (layer: string, n: number): Track[] => {
  const own = tracks.filter((t) => layerKey(t.layer) === layer);
  const long = own.slice(-12);
  const step = (own.length - 12) / n;
  return [...Array.from({ length: n }, (_, i) => own[Math.floor(i * step)]), long[1], long[6], long[10]];
};
const at = (t: Track, along: number, across: number): [number, number] => {
  const [dx, dy] = [t.b.x - t.a.x, t.b.y - t.a.y];
  const len = Math.hypot(dx, dy);
  return [(t.a.x + dx * along - (dy / len) * across * t.width) / 1e6, (t.a.y + dy * along + (dx / len) * across * t.width) / 1e6];
};

describe("the dense board", () => {
  it("is as large as the board it stands for", () => {
    const { pcb } = snap.project;
    expect(Object.keys(pcb.footprints)).toHaveLength(675);
    expect(tracks.length).toBeGreaterThan(5000);
    expect(Object.keys(pcb.vias)).toHaveLength(1400);
    expect(Object.keys(pcb.zones)).toHaveLength(100);
    expect(air.length).toBeGreaterThanOrEqual(300);
    expect(fills.filter((f) => f.zone_id.startsWith("pour_")).every((f) => f.filled_area_mm2 > 5000)).toBe(true);
  });
});

describe("clicking a track selects that track", () => {
  for (const [percent, dpr, layer, flip] of [
    [77, 1, "top", false],
    [77, 1.25, "bottom", true],
    [200, 1.5, "in2", false],
    [600, 1.25, "top", true],
    [2500, 1, "bottom", false],
    [2500, 1.5, "top", true],
  ] as const) {
    it(`${percent} %, pixel ratio ${dpr}, ${TAB[layer]} active${flip ? ", board flipped" : ""}`, () => {
      vi.stubGlobal("devicePixelRatio", dpr);
      const svg = open(layer, flip);
      const scale = (percent / 100) * PX_PER_MM_AT_100;
      const wrong: string[] = [];
      let n = 0;
      // Exactly on the track: its middle, and near either edge (never twice in a row at one place).
      for (const [along, across] of [[0.5, 0], [0.3, 0.42], [0.7, -0.42]])
        for (const t of sample(layer, 24)) {
          const p = at(t, along, across);
          look(...p, scale, [0, 0], flip);
          clickAt(svg, ...CENTRE, flip);
          n++;
          if (picked() !== t.id) wrong.push(`on ${t.id} at ${along}/${across}: ${picked()}`);
        }
      const exact = wrong.length;
      // On the whole pixel nearest to it, anywhere in the pane: the nearest copper within reach.
      let m = 0;
      sample(layer, 40).forEach((t, i) => {
        // The track is a fraction of a pixel off the whole pixel a mouse reports.
        const off: [number, number] = [((i * 137) % 1100) - 550 + ((i * 0.618) % 1) - 0.5, ((i * 71) % 600) - 300 + ((i * 0.382) % 1) - 0.5];
        look(...at(t, 0.5, 0), scale, off, flip);
        const [x, y] = clickAt(svg, Math.round(CENTRE[0] + off[0]), Math.round(CENTRE[1] + off[1]), flip);
        const near = nearest(layer, x, y);
        if (near[0].d * scale > 1.4) return;
        m++;
        const ok = near.filter((c) => c.d <= near[0].d + 1e-6).flatMap((c) => c.ids);
        if (!ok.includes(picked())) wrong.push(`pixel by ${t.id}, ${(near[0].d * scale).toFixed(2)} px from ${ok[0]}: ${picked()}`);
      });
      console.info(`PICK-SCALE ${percent} % dpr ${dpr} ${layer}${flip ? " flipped" : ""}: ${exact} of ${n} exact and ${wrong.length - exact} of ${m} whole-pixel clicks wrong; ${wrong.slice(0, 6).join(" | ")}`);
      expect(m).toBeGreaterThan(20);
      expect(wrong).toEqual([]);
    }, 120_000);
  }
});

describe("clicking a pour", () => {
  it("selects the pour where no copper or airwire is under the pointer, and the smaller of two", () => {
    const svg = open("top", false);
    const scale = 6 * PX_PER_MM_AT_100;
    const reach = 3.2 / scale; // just beyond the pick tolerance
    const clear = (x: number, y: number) =>
      ["top", "in2", "bottom"].every((l) => nearest(l, x, y)[0].d > reach) && air.every(([, a, b]) => segDist(x, y, [a.x / 1e6, a.y / 1e6], [b.x / 1e6, b.y / 1e6]) > reach);
    let n = 0;
    for (const id of ["pour_top", "isl_0", "isl_6"]) {
      const { rects } = fills.find((f) => f.zone_id === id)!;
      for (let i = 0, got = 0; i < rects.length && got < 12; i += Math.max(1, Math.floor(rects.length / 500))) {
        const [x, y] = [(rects[i][0] + rects[i][2]) / 2e6, (rects[i][1] + rects[i][3]) / 2e6];
        if (!clear(x, y)) continue;
        look(x, y, scale, [0, 0], false);
        clickAt(svg, ...CENTRE, false);
        expect(picked()).toBe(id);
        got++;
        n++;
      }
    }
    expect(n).toBeGreaterThan(15);
  }, 60_000);
});

describe("speed", () => {
  it("a pick on the dense board takes well under a few milliseconds", () => {
    const t0 = performance.now();
    const scene = buildPcbScene(snap, { order: DENSE_ORDER, hidden: new Set(), colourOf: layerColour, activeLayer: "top", airwires: air, fills });
    const t1 = performance.now();
    const index = new PickIndex(scene);
    const t2 = performance.now();
    const spent: string[] = [];
    for (const percent of [77, 600]) {
      const tol = 3 / ((percent / 100) * PX_PER_MM_AT_100);
      index.stack(75, -60, { tol, activeLayer: "top" }); // the first pick builds the fill mask
      const t = performance.now();
      for (let i = 0; i < 2000; i++) index.stack(2 + ((i * 37) % 146), -(2 + ((i * 53) % 121)), { tol, activeLayer: "top" });
      const mean = (performance.now() - t) / 2000;
      spent.push(`${percent} %: ${mean.toFixed(3)} ms`);
      expect(mean).toBeLessThan(3);
    }
    console.info(`PICK-SPEED ${scene.objects.length} objects: scene ${(t1 - t0).toFixed(0)} ms, index ${(t2 - t1).toFixed(0)} ms, mean pick ${spent.join(", ")}`);
  });
});
