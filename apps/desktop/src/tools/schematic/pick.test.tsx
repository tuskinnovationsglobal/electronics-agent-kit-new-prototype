// Picking on the schematic canvas: what a click takes on a dense sheet, at any zoom, and what the
// Select tool does with it (pin, net highlight, stepping through a stack, clearing).
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EditCtx } from "../../EditContext";
import { fixture } from "../../fixture.test-data";
import { SchematicView } from "../../SchematicView";
import type { Snapshot } from "../../types";
import { boundsOf, fit } from "../../viewport";
import { netAt, netMembers, netNamed, sheetGroups, type NetRow } from "./nets";
import { buildPickIndex, PICK_PX, pickStack } from "./pick";

const pt = (x: number, y: number) => ({ x: x * 1_000_000, y: y * 1_000_000 });

/** R1 (46..54, 50) wired to D1 (76..84, 50), with a function frame drawn around both. */
function framed(): Snapshot {
  const s = fixture();
  const sch = s.project.schematic;
  sch.wires.wir_1 = { id: "wir_1", sheet_id: "sht_1", a: pt(54, 50), b: pt(76, 50) };
  sch.labels.lab_1.position = pt(84, 50);
  sch.graphics = { gfx_1: { id: "gfx_1", sheet_id: "sht_1", graphic: { kind: "rectangle", min: pt(30, 30), max: pt(100, 70) } } } as unknown as typeof sch.graphics;
  return s;
}
const at = (s: Snapshot, x: number, y: number, tol = 1) => pickStack(buildPickIndex(s, "sht_1"), x, -y, tol);

describe("pickStack", () => {
  it("takes a wire inside a function frame; the frame only on its outline", () => {
    expect(at(framed(), 65, 50.4)).toEqual([{ kind: "wire", id: "wir_1" }]);
    expect(at(framed(), 65, 60)).toEqual([]);
    expect(at(framed(), 65, 70)).toEqual([{ kind: "drawn", id: "gfx_1" }]);
  });
  it("tells a pin, the body and the wire next to the symbol apart", () => {
    const s = framed();
    expect(at(s, 46, 50)[0]).toEqual({ kind: "pin", symbol: "sym_r1", pin: "1" });
    expect(at(s, 54, 50)[0]).toEqual({ kind: "pin", symbol: "sym_r1", pin: "2" });
    expect(at(s, 50, 50)[0]).toEqual({ kind: "symbol", id: "sym_r1" });
    expect(at(s, 57, 50)[0]).toEqual({ kind: "wire", id: "wir_1" });
  });
  it("keeps the tolerance in pixels: a thin wire on a sheet seen whole is still reachable", () => {
    const s = framed();
    // 1 px/mm: 5 px beside the wire takes it, 7 px does not. 10 px/mm: 5 px is only 0.5 mm.
    expect(at(s, 65, 55, PICK_PX / 1)[0]).toEqual({ kind: "wire", id: "wir_1" });
    expect(at(s, 65, 57, PICK_PX / 1)).toEqual([]);
    expect(at(s, 65, 50.5, PICK_PX / 10)[0]).toEqual({ kind: "wire", id: "wir_1" });
    expect(at(s, 65, 51, PICK_PX / 10)).toEqual([]);
  });
  it("still takes a small part by its middle when its pins are within the tolerance", () => {
    expect(at(framed(), 50, 50, 6)[0]).toEqual({ kind: "symbol", id: "sym_r1" });
  });
});

describe("net membership over sheets", () => {
  // Two sheets, each with a local net called SIG: one name, two nets.
  const s = framed();
  const sch = s.project.schematic;
  sch.sheets.sht_2 = { id: "sht_2", name: "Sheet 2", width: 297_000_000, height: 210_000_000 };
  sch.wires.wir_2 = { id: "wir_2", sheet_id: "sht_2", a: pt(10, 10), b: pt(20, 10) };
  sch.labels.lab_2 = { id: "lab_2", sheet_id: "sht_2", name: "GND", position: pt(20, 10), kind: "power" };
  const rows: NetRow[] = [
    { name: "GND", pins: ["D1.1"], label_names: ["GND"], has_power_port: true },
    { name: "N1", pins: ["R1.2", "D1.2"], label_names: [], has_power_port: false },
  ];
  it("a wire, its pins and a pin itself name the same net", () => {
    const g = sheetGroups(s, "sht_1");
    for (const seed of ["wir_1", "sym_r1/2", "sym_d1/2"]) expect(netAt(g, rows, seed)?.name).toBe("N1");
    const m = netMembers(g, netAt(g, rows, "wir_1")!);
    expect([...m.wires]).toEqual(["wir_1"]);
    expect([...m.pinKeys].sort()).toEqual(["sym_d1/2", "sym_r1/2"]);
  });
  it("a net named elsewhere lights its wires on the other sheet, and only there", () => {
    expect([...netMembers(sheetGroups(s, "sht_2"), netNamed(rows, "GND")).wires]).toEqual(["wir_2"]);
    expect(netMembers(sheetGroups(s, "sht_2"), netNamed(rows, "N1")).wires.size).toBe(0);
  });
});

describe("Select tool", () => {
  const SIZE = 1000;
  const vb = fit(boundsOf([[0, 0], [297, -210]])!);
  const scale = Math.min(SIZE / vb.w, SIZE / vb.h);
  const client = (x: number, y: number) => ({ clientX: (x - vb.x) * scale + (SIZE - vb.w * scale) / 2, clientY: (-y - vb.y) * scale + (SIZE - vb.h * scale) / 2 });
  beforeEach(() => {
    Element.prototype.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: SIZE, bottom: SIZE, width: SIZE, height: SIZE, toJSON: () => ({}) }) as DOMRect;
  });
  afterEach(cleanup);
  function setup(busy = false, selected: string | null = null) {
    const onSelect = vi.fn();
    const edit: EditCtx = { execute: async () => undefined, busy, library: [], notify: vi.fn() };
    const view = (sel: string | null) => <SchematicView snapshot={framed()} selected={sel} onSelect={onSelect} edit={edit} />;
    const r = render(view(selected));
    const svg = r.container.querySelector("svg.canvas")!;
    // Always on the canvas itself: the pick must not depend on the element under the pointer.
    const click = (x: number, y: number) => {
      fireEvent.pointerDown(svg, { ...client(x, y), button: 0, buttons: 1 });
      fireEvent.pointerUp(svg, { ...client(x, y), button: 0 });
    };
    const ids = (sel: string, attr: string) => [...r.container.querySelectorAll(sel)].map((e) => e.getAttribute(attr));
    return { ...r, click, ids, onSelect, reselect: (sel: string | null) => r.rerender(view(sel)) };
  }

  it("a click on a wire selects it and lights its net at once", () => {
    const { click, ids, container } = setup();
    click(65, 50);
    expect(ids("[data-wire-id].selected", "data-wire-id")).toEqual(["wir_1"]);
    expect(container.querySelectorAll(".pin-end.net-hi")).toHaveLength(2);
    expect(container.querySelector(".net-active")).toBeTruthy();
  });
  it("clicking again on one spot steps through the stack; an empty click clears", () => {
    const { click, ids, container, onSelect } = setup();
    click(54, 50); // pin 2 of R1, on the end of the wire
    expect(container.querySelector('[data-symbol-id="sym_r1"].selected')).toBeNull();
    expect(container.querySelector('[data-symbol-id="sym_r1"] .pin-end.active')).toBeTruthy();
    click(54, 50);
    expect(ids("[data-wire-id].selected", "data-wire-id")).toEqual(["wir_1"]);
    click(120, 120);
    expect(ids(".selected[data-wire-id], .selected[data-symbol-id]", "class")).toEqual([]);
    expect(container.querySelector(".net-active")).toBeNull();
    expect(onSelect).toHaveBeenLastCalledWith(null);
  });
  it("an empty click also drops the part the workspace had selected", () => {
    const { click, ids, onSelect, reselect } = setup(false, "sym_r1");
    expect(ids(".symbol.selected", "data-symbol-id")).toEqual(["sym_r1"]);
    click(120, 120);
    expect(onSelect).toHaveBeenLastCalledWith(null);
    reselect(null);
    expect(ids(".symbol.selected", "data-symbol-id")).toEqual([]);
  });
  it("a part selected elsewhere replaces an older pick", () => {
    const { click, ids, reselect } = setup();
    click(65, 50);
    reselect("sym_d1");
    expect(ids(".symbol.selected", "data-symbol-id")).toEqual(["sym_d1"]);
    expect(ids("[data-wire-id].selected", "data-wire-id")).toEqual([]);
  });
  it("still selects while a command is running", () => {
    const { click, ids } = setup(true);
    click(50, 50);
    expect(ids(".symbol.selected", "data-symbol-id")).toEqual(["sym_r1"]);
  });
});
