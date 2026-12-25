// Engine-laid-out texts and frame on the canvas (ADR-0084), dragging a part's text, and moving
// buses and drawings with the Select tool.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { EditCtx } from "../../EditContext";
import { fixture } from "../../fixture.test-data";
import { SchematicView } from "../../SchematicView";
import type { Command, SheetText, Snapshot } from "../../types";
import { boundsOf, fit, type ViewBox } from "../../viewport";

const SIZE = 1000;
const mm = (v: number) => Math.round(v * 1_000_000);
const pt = (x: number, y: number) => ({ x: mm(x), y: mm(y) });
let sent: Command[];
const edit = (): EditCtx => ({
  execute: async (c) => {
    sent.push(...(Array.isArray(c) ? c : [c]));
  },
  busy: false,
  library: [],
  notify: () => {},
});

beforeEach(() => {
  sent = [];
  Element.prototype.getBoundingClientRect = () =>
    ({ x: 0, y: 0, left: 0, top: 0, right: SIZE, bottom: SIZE, width: SIZE, height: SIZE, toJSON: () => ({}) }) as DOMRect;
});
afterEach(cleanup);

const vb: ViewBox = fit(boundsOf([[0, 0], [297, -210]])!);
function client(x: number, y: number) {
  const s = Math.min(SIZE / vb.w, SIZE / vb.h);
  return { clientX: (x - vb.x) * s + (SIZE - vb.w * s) / 2, clientY: (-y - vb.y) * s + (SIZE - vb.h * s) / 2 };
}
function dragOn(target: Element, from: [number, number], to: [number, number]) {
  fireEvent.pointerDown(target, { ...client(...from), button: 0, buttons: 1 });
  fireEvent.pointerMove(target, { ...client((from[0] + to[0]) / 2, (from[1] + to[1]) / 2), buttons: 1 });
  fireEvent.pointerMove(target, { ...client(...to), buttons: 1 });
  fireEvent.pointerUp(target, { ...client(...to), button: 0 });
}

const text = (t: Partial<SheetText> & Pick<SheetText, "object" | "field" | "text" | "x" | "y">): SheetText => ({
  size: 1.6,
  anchor: "middle",
  upright: false,
  bold: false,
  italic: false,
  middle: pt(t.x, t.y),
  ...t,
});

function laidOut(): Snapshot {
  const s = fixture();
  s.project.schematic.labels.lab_2 = { id: "lab_2", sheet_id: "sht_1", name: "SDA", position: pt(120, 50), kind: "net", orientation: "left" };
  s.project.schematic.graphics = { gfx_1: { id: "gfx_1", sheet_id: "sht_1", graphic: { kind: "line", a: pt(100, 100), b: pt(120, 100) } } };
  s.geometry.texts = [
    text({ object: "sym_r1", field: "refdes", text: "R1", x: 47, y: 50, upright: true }),
    text({ object: "sym_r1", field: "value", text: "330", x: 50, y: 46 }),
    text({ object: "lab_2", field: null, text: "SDA", x: 119, y: 50.8, anchor: "end" }),
  ];
  s.geometry.frames = [{ sheet_id: "sht_1", lines: [[4, 4, 293, 4, 0.35]], texts: [text({ object: "", field: null, text: "Title: Fixture board", x: 200, y: 20, anchor: "start" })] }];
  return s;
}
const view = (s: Snapshot) => render(<SchematicView snapshot={s} selected={null} onSelect={() => {}} edit={edit()} />).container;

describe("texts laid out by the engine", () => {
  it("draws fields, labels and the frame where the engine put them", () => {
    const c = view(laidOut());
    const refdes = c.querySelector('[data-symbol-id="sym_r1"] text.refdes')!;
    expect(refdes.getAttribute("transform")).toBe("rotate(-90 47 -50)");
    expect(c.querySelector('[data-symbol-id="sym_r1"] text.value')!.getAttribute("y")).toBe("-46");
    const label = c.querySelector<SVGTextElement>('[data-label-id="lab_2"] text')!;
    expect([label.getAttribute("x"), label.style.textAnchor]).toEqual(["119", "end"]);
    expect(c.querySelectorAll(".sheet-frame line")).toHaveLength(1);
    expect(screen.getByText("Title: Fixture board")).toBeTruthy();
  });

  it("without engine texts a label still runs the way it is stored", () => {
    const s = laidOut();
    delete s.geometry.texts;
    const c = view(s);
    const label = c.querySelector<SVGTextElement>('[data-label-id="lab_2"] text')!;
    expect([label.getAttribute("x"), label.style.textAnchor]).toEqual(["119", "end"]);
    expect(c.querySelector('[data-symbol-id="sym_r1"] text.refdes')!.textContent).toBe("R1");
  });

  it("dragging a part's text moves only the text", () => {
    const c = view(laidOut());
    dragOn(c.querySelector('[data-symbol-id="sym_r1"] text.value')!, [50, 46], [55.08, 43.46]);
    expect(sent).toEqual([{ type: "SetFieldPlacement", symbol_id: "sym_r1", field: "value", placement: { offset: pt(5.08, -6.54) } }]);
  });

  it("a sheet drawing is selected, moved and deleted like a wire", () => {
    const c = view(laidOut());
    dragOn(c.querySelector('[data-graphic-id="gfx_1"] line.gfx')!, [110, 100], [110, 112.7]);
    expect(sent).toEqual([{ type: "MoveSheetGraphic", graphic_id: "gfx_1", by: pt(0, 12.7) }]);
    expect(c.querySelector('[data-graphic-id="gfx_1"]')!.classList.contains("selected")).toBe(true);
    fireEvent.keyDown(window, { key: "Delete" });
    expect(sent[1]).toEqual({ type: "DeleteSheetGraphic", graphic_id: "gfx_1" });
  });
});
