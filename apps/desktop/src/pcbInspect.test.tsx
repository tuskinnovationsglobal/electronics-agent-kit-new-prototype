// Selecting and inspecting on the PCB canvas: what a click picks, that nothing keeps a selection
// stuck, what a net highlight covers, what the inspector says, and the cross-probe in and out.
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { rectPolygons } from "./render/fixtures";
import type { EditCtx } from "./EditContext";
import { fixture } from "./fixture.test-data";
import { layerColour, stackLayers } from "./layers";
import { netInfo, netShort, routedText, trackLengthNm, type Airwires } from "./pcbNet";
import { onPcbSelection, pcbSelection, requestPcbReveal, resetPcbProbe, type PcbSelection } from "./pcbProbe";
import { PcbView, pcbBounds } from "./PcbView";
import { Canvas2DRenderer } from "./render/canvas2d";
import { setCanvas2dAvailableForTests } from "./render/flag";
import { LIT_POUR_ALPHA, netMarks, netObjects } from "./render/netHighlight";
import { buildPcbScene } from "./render/pcbScene";
import { PickIndex } from "./render/pick";
import { sixLayerAirwires, sixLayerBoard } from "./render/sixLayer";
import { stubContext, type Call } from "./render/stubContext.test-util";
import type { PickHit } from "./render/types";
import { netTrackLength } from "./routeTool";
import { Inspector } from "./shell/Inspector";
import { NO_SELECTION, fillState, footprintDetails, resetInspectorStore, selectionModel, selectionNet, type PropModel } from "./shell/inspectorModel";
import { DocIdContext, forgetViewports } from "./shell/viewState";
import type { Command, CopperLayer, FillView, Id, Snapshot } from "./types";
import { fit, type ViewBox } from "./viewport";

const nm = (v: number) => v * 1_000_000;
const pt = (x: number, y: number) => ({ x: nm(x), y: nm(y) });

/**
 * The fixture board on four layers. J1 (a large part, courtyard 20 x 8 mm around (15, 5)) holds a
 * smaller part's worth of objects: pad 1 at (8, 5), a F.Cu track, an In1.Cu track and a via.
 * Net BUS: 5 mm on F.Cu, 10 mm on In1.Cu and a quarter circle of radius 10 mm on B.Cu.
 */
function board(): Snapshot {
  const s = fixture();
  const l = (layer: CopperLayer) => ({ layer, kind: "signal" as const, copper_oz: 1, dielectric_after_um: 200, er: 4.2 });
  const { pcb } = s.project;
  pcb.board.stackup = { layers: [l("top"), l({ inner: 1 }), l({ inner: 2 }), l("bottom")], board_thickness: nm(1.6), dielectric: "FR-4" };
  s.project.schematic.symbols.sym_j1 = { ...s.project.schematic.symbols.sym_r1, id: "sym_j1", refdes: "J1", value: "2x7 header", component_id: "HDR" };
  pcb.footprints.fp_j1 = { ...pcb.footprints.fp_r1, id: "fp_j1", symbol_id: "sym_j1", refdes: "J1", component_id: "HDR", position: pt(15, 5), locked: true };
  const pad = { kind: "smd" as const, shape: "rect" as const, size_x: nm(1), size_y: nm(1), drill: null };
  s.geometry.footprints.push({
    id: "fp_j1", symbol_id: "sym_j1", refdes: "J1", side: "top", position: pt(15, 5), half_w: nm(10), half_h: nm(4),
    pads: [{ ...pad, number: "1", position: pt(8, 5), net: "BUS" }, { ...pad, number: "2", position: pt(22, 5), net: null }, { ...pad, number: "10", position: pt(22, 7), net: "GND" }],
  });
  pcb.tracks = {
    ...pcb.tracks,
    bus_top: { id: "bus_top", layer: "top", width: nm(0.2), a: pt(12, 4), b: pt(16, 7), net: "BUS" },
    bus_in1: { id: "bus_in1", layer: { inner: 1 }, width: nm(0.2), a: pt(10, 3), b: pt(20, 3), net: "BUS" },
    bus_arc: { id: "bus_arc", layer: "bottom", width: nm(0.2), a: pt(10, 0), b: pt(0, 10), net: "BUS", arc_deg: 90 },
  };
  pcb.vias.bus_via = { id: "bus_via", position: pt(20, 3), drill: nm(0.3), diameter: nm(0.6), net: "BUS", from: "top", to: { inner: 1 } };
  s.project.library = {
    HDR: {
      id: "HDR", name: "Header", category: "connector", refdes_prefix: "J", default_value: "", manufacturer: "Acme", mpn: "H-14",
      footprint: { name: "HDR_2x7_P2.00" }, pin_map: { "1": ["1"], "2": ["2"], "3": ["10"] }, datasheet: "https://example.com/h14.pdf",
      ratings: [{ name: "current_max", value: 1.5, unit: "A", source: "datasheet", verified: true }, { name: "voltage_max", value: 50, unit: "V", source: "library", verified: false }],
      symbol: { pins: [{ number: "1", name: "TCK" }, { number: "2", name: "~" }, { number: "3", name: "GND" }] },
    },
  } as Snapshot["project"]["library"];
  const cls = { name: "Default", track_width: nm(0.25), clearance: nm(0.2), via_drill: nm(0.3), via_diameter: nm(0.6), nets: [] as string[] };
  s.project.constraints = {
    min_track_width: nm(0.1), min_clearance: nm(0.1), min_drill: nm(0.2), min_annular_ring: nm(0.1), board_edge_clearance: nm(0.2), temp_rise_c: 10,
    default_class: cls, net_classes: [{ ...cls, name: "Fast", nets: ["BUS"] }], net_currents_a: { BUS: 0.5 }, net_voltages_v: { BUS: 3.3 },
  };
  return s;
}
const AIR: Airwires = [["BUS", pt(8, 5), pt(12, 4)], ["GND", pt(0, 0), pt(1, 1)]];
const BUS_MM = 5 + 10 + (Math.PI / 2) * 10;

const sceneOf = (s: Snapshot, activeLayer = "top", hidden: string[] = [], airwires: Airwires | null = AIR, fills: FillView[] | null = null) =>
  buildPcbScene(s, { fills, order: stackLayers(s.project.pcb.board.stackup).map((l) => l.layer), hidden: new Set(hidden), colourOf: layerColour, activeLayer, airwires });
const name = (h: PickHit) => (h.object.pad !== undefined ? `pad:${h.ref.id}.${h.object.pad}` : `${h.ref.kind}:${h.ref.id}`);
const stack = (s: Snapshot, x: number, y: number, tol = 0.1, activeLayer = "top") => new PickIndex(sceneOf(s, activeLayer)).stack(x, -y, { tol, activeLayer }).map(name);

/** The board with a filled GND pour on F.Cu under everything. */
function poured(): { s: Snapshot; fills: FillView[] } {
  const s = board();
  s.project.pcb.zones.pour = { id: "pour", layer: "top", net: "GND", outline: [pt(0, 0), pt(30, 0), pt(30, 20), pt(0, 20)], clearance: nm(0.3) };
  return { s, fills: [{ zone_id: "pour", layer: "top", net: "GND", islands: 1, removed_islands: 1, filled_area_mm2: 0, pitch: nm(0.1), rects: [], polygons: rectPolygons([[nm(0.5), nm(0.5), nm(29.5), nm(19.5)]]) }] };
}

describe("order of a click over a pour", () => {
  const { s, fills } = poured();
  const at = (x: number, y: number, activeLayer = "top") => new PickIndex(sceneOf(s, activeLayer, [], AIR, fills)).stack(x, -y, { tol: 0.1, activeLayer }).map(name);
  it("copper and airwires before the pour, the pour before the body of a part", () => {
    expect(at(14, 5.5)).toEqual(["track:bus_top", "zone:pour", "footprint:fp_j1"]);
    expect(at(15, 3)).toEqual(["track:bus_in1", "zone:pour", "footprint:fp_j1"]); // a track of another layer too
    expect(at(8, 5)).toEqual(["pad:fp_j1.1", "footprint:fp_j1", "airwire:BUS", "zone:pour"]);
    expect(at(10, 4.5)).toEqual(["airwire:BUS", "zone:pour", "footprint:fp_j1"]);
    expect(at(15, 15)).toEqual(["via:via_1", "zone:pour"]);
    expect(at(11, 6)).toEqual(["zone:pour", "footprint:fp_j1"]);
    expect(at(25, 15)).toEqual(["zone:pour"]);
  });
  it("of two near misses the nearer track wins, however long each is", () => {
    const t = board();
    t.project.pcb.tracks.long = { id: "long", layer: "top", width: nm(0.1), a: pt(1, 14), b: pt(29, 15), net: "A" };
    t.project.pcb.tracks.short = { id: "short", layer: "top", width: nm(0.1), a: pt(8, 14.65), b: pt(9, 14.68), net: "B" };
    const y = 14 + (7.5 / 28) + 0.05; // on x = 8.5: the long track's upper edge
    expect(stack(t, 8.5, y + 0.05, 0.6)[0]).toBe("track:long");
    expect(stack(t, 8.5, 14.55, 0.6)[0]).toBe("track:short");
  });
});

describe("what is under the pointer (PickIndex.stack)", () => {
  it("the small object wins inside a large part: track, via and pad before the courtyard around them", () => {
    expect(stack(board(), 14, 5.5)).toEqual(["track:bus_top", "footprint:fp_j1"]);
    expect(stack(board(), 20, 3)[0]).toBe("via:bus_via");
    expect(stack(board(), 8, 5)).toEqual(["pad:fp_j1.1", "footprint:fp_j1", "airwire:BUS"]);
    expect(stack(board(), 11, 6)).toEqual(["footprint:fp_j1"]);
  });
  it("of two overlapping parts the smaller one wins", () => {
    const s = board();
    s.geometry.footprints.find((f) => f.id === "fp_r1")!.position = pt(12, 6.5);
    expect(stack(s, 12.8, 6.5).slice(0, 2)).toEqual(["footprint:fp_r1", "footprint:fp_j1"]);
  });
  it("prefers the active layer; the other layers follow and are never unreachable", () => {
    const s = board();
    s.project.pcb.tracks.over = { ...s.project.pcb.tracks.bus_in1, id: "over", layer: "top", net: "N1" };
    expect(stack(s, 15, 3)).toEqual(["track:over", "track:bus_in1", "footprint:fp_j1"]);
    expect(stack(s, 15, 3, 0.1, "in1")[0]).toBe("track:bus_in1");
  });
  it("the tolerance is the caller's (screen pixels over scale): a near miss counts only zoomed out", () => {
    // 0.4 mm beside the F.Cu track N1 (0.25 mm wide, y = 10), clear of both parts.
    expect(stack(board(), 15, 10.525, 0.1)).toEqual([]);
    expect(stack(board(), 15, 10.525, 0.5)).toEqual(["track:trk_1"]);
  });
  it("zoomed far out, a pad of a few pixels gives way to its part", () => {
    expect(stack(board(), 8, 5, 0.1)[0]).toBe("pad:fp_j1.1");
    expect(stack(board(), 8, 5, 0.5)[0]).toBe("footprint:fp_j1");
  });
});

// ---- The editor on its canvas ----------------------------------------------------------------

const SIZE = 1000;
let sent: Command[];
let drawn: Call[];
let busy: boolean;
const realGetContext = HTMLCanvasElement.prototype.getContext;
const notify = vi.fn();
const edit = (): EditCtx => ({ execute: async (c) => void sent.push(...(Array.isArray(c) ? c : [c])), busy, library: [], notify });

beforeEach(() => {
  sent = [];
  drawn = [];
  busy = false;
  notify.mockClear();
  localStorage.clear();
  resetInspectorStore();
  resetPcbProbe();
  forgetViewports();
  Element.prototype.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: SIZE, bottom: SIZE, width: SIZE, height: SIZE, toJSON: () => ({}) }) as DOMRect;
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
  setCanvas2dAvailableForTests(true);
  HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement) {
    return stubContext(this.width, this.height, drawn).ctx;
  } as unknown as typeof HTMLCanvasElement.prototype.getContext;
});
afterEach(() => {
  cleanup();
  HTMLCanvasElement.prototype.getContext = realGetContext;
  setCanvas2dAvailableForTests(null);
  vi.unstubAllGlobals();
});

let vb: ViewBox;
let pickElsewhere: (id: Id | null) => void;
/** The editor and the inspector sharing one symbol selection, as the workspace wires them. */
function Desk({ snap, fills }: { snap: Snapshot; fills: FillView[] | null }) {
  const [selected, setSelected] = useState<Id | null>(null);
  pickElsewhere = setSelected;
  const e = edit();
  return (
    <>
      <DocIdContext.Provider value="pcb:t">
        <PcbView snapshot={snap} selected={selected} onSelect={setSelected} edit={e} airwires={AIR} zoneFills={fills} />
      </DocIdContext.Provider>
      <Inspector snapshot={snap} docId="pcb:t" pcb selected={selected} edit={e} airwires={AIR} fills={fills} />
      <output data-testid="symbol">{selected ?? "none"}</output>
    </>
  );
}
function setup(snap = board(), fills: FillView[] | null = null) {
  vb = fit(pcbBounds(snap));
  const r = render(<Desk snap={snap} fills={fills} />);
  return { ...r, svg: r.container.querySelector("svg.canvas")! };
}
function client(x: number, y: number) {
  const s = Math.min(SIZE / vb.w, SIZE / vb.h);
  return { clientX: (x - vb.x) * s + (SIZE - vb.w * s) / 2, clientY: (-y - vb.y) * s + (SIZE - vb.h * s) / 2 };
}
function click(svg: Element, x: number, y: number, dx = 0) {
  const c = client(x, y);
  fireEvent.pointerDown(svg, { ...c, button: 0, buttons: 1 });
  if (dx) fireEvent.pointerMove(svg, { ...c, clientX: c.clientX + dx, buttons: 1 });
  fireEvent.pointerUp(svg, { ...c, clientX: c.clientX + dx, button: 0 });
}
const title = () => screen.getByRole("region", { name: "Properties" }).querySelector("h3")!.textContent;
const symbol = () => screen.getByTestId("symbol").textContent;

describe("clicking on the canvas", () => {
  it("a further click at the same place takes the next object, then starts over", () => {
    const { svg } = setup();
    const seen = [0, 1, 2].map(() => (click(svg, 14, 5.5), title()));
    expect(seen).toEqual(["Track BUS", "Footprint J1", "Track BUS"]);
    click(svg, 11, 6); // elsewhere: no cycling
    expect(title()).toBe("Footprint J1");
  });

  it("regression: Esc and an empty click clear a part, although the rest of the app still held its symbol", () => {
    const { svg } = setup();
    for (const clear of [() => fireEvent.keyDown(window, { key: "Escape" }), () => click(svg, 28, 16)]) {
      click(svg, 11, 6);
      expect([title(), symbol()]).toEqual(["Footprint J1", "sym_j1"]);
      clear();
      expect([title(), symbol()]).toEqual(["PCB document", "none"]);
    }
  });

  it("regression: a part selected elsewhere replaces the part picked here", () => {
    const { svg } = setup();
    click(svg, 11, 6);
    act(() => pickElsewhere("sym_r1"));
    expect(title()).toBe("Footprint R1");
  });

  it("regression: a click selects while a command is running", () => {
    busy = true;
    const { svg } = setup();
    click(svg, 14, 5.5);
    expect(title()).toBe("Track BUS");
  });

  it("regression: a press that slips a few pixels is still a click, on a locked part too", () => {
    const { svg } = setup();
    click(svg, 11, 6, 6);
    expect(title()).toBe("Footprint J1");
    click(svg, 28, 16, 6);
    expect(title()).toBe("PCB document");
    expect(sent).toEqual([]);
    expect(notify).not.toHaveBeenCalled();
  });

  it("a double click on an object does not zoom away from it; on empty board it fits", () => {
    const { svg } = setup();
    fireEvent.wheel(svg, { ...client(14, 5.5), deltaY: -100 });
    const zoomed = svg.getAttribute("viewBox");
    fireEvent.doubleClick(svg, client(14, 5.5)); // zoomed about this point: it is still under the pointer
    expect(svg.getAttribute("viewBox")).toBe(zoomed);
  });
});

describe("pours", () => {
  const field = (id: string) => screen.getByRole("region", { name: "Properties" }).querySelector(`[data-field="${id}"] dd`)!.textContent;
  const open = () => {
    const { s, fills } = poured();
    return setup(s, fills);
  };

  it("a click on pour copper selects the pour; again, the part over it; and says which of how many", () => {
    const { svg } = open();
    click(svg, 11, 6);
    expect(title()).toBe("Zone GND");
    expect(pcbSelection()).toMatchObject({ zone: "Zone GND · F.Cu", cycle: { n: 1, of: 2 } });
    expect(screen.getByTestId("pick-cycle").textContent).toMatch(/^1 of 2 here/);
    click(svg, 11, 6);
    expect([title(), pcbSelection()?.cycle]).toEqual(["Footprint J1", { n: 2, of: 2 }]);
    click(svg, 25, 15);
    expect([title(), pcbSelection()?.cycle]).toEqual(["Zone GND", null]);
    expect(screen.queryByTestId("pick-cycle")).toBeNull();
  });

  it("Properties: layer, net, priority, clearance, width, pad connection, area and fill state", () => {
    const { svg } = open();
    click(svg, 25, 15);
    const box = within(screen.getByRole("region", { name: "Properties" }));
    const input = (id: string) => screen.getByRole("region", { name: "Properties" }).querySelector<HTMLInputElement>(`[data-field="${id}"] :is(select, input)`)!.value;
    expect(["net", "layer", "clearance"].map(input)).toEqual(["GND", "top", "0.300"]);
    expect(field("priority")).toMatch(/^fixed by the engine/);
    expect(field("min-width")).toBe("0.100 mm (the narrowest track allowed)");
    expect(field("thermal")).toBe("thermal relief: 0.300 mm gap, up to 4 spokes of 0.250 mm");
    expect(field("fill-area")).toBe("551.00 mm²");
    expect(field("fill-state")).toBe("filled: 1 island; 1 island removed: no GND copper of this layer touches it");
    fireEvent.change(box.getByLabelText("Layer"), { target: { value: "in1" } });
    fireEvent.click(box.getByRole("button", { name: "Delete this zone" }));
    expect(sent).toEqual([{ type: "EditZone", zone_id: "pour", layer: { inner: 1 } }, { type: "DeleteZone", zone_id: "pour" }]);
  });

  it("an unfilled zone says why", () => {
    const { s, fills } = poured();
    const z = s.project.pcb.zones.pour;
    expect(fillState(z, null).state).toMatch(/^not known yet/);
    expect(fillState(z, []).state).toMatch(/^unfilled: the zone outline/);
    expect(fillState(z, [{ ...fills[0], polygons: [], islands: 0, removed_islands: 2 }]).state).toBe("unfilled: 2 islands removed: no GND copper of this layer touches them");
    expect(fillState(z, [{ ...fills[0], polygons: [], islands: 0, removed_islands: 0 }]).state).toMatch(/leaves no room$/);
  });

  it("a part over a pour is still dragged by its body", () => {
    const { svg } = open();
    const [a, b] = [client(10.4, 10.5), client(10.4, 13.5)];
    fireEvent.pointerDown(svg, { ...a, button: 0, buttons: 1 });
    fireEvent.pointerMove(svg, { ...b, buttons: 1 });
    fireEvent.pointerUp(svg, { ...b, button: 0 });
    expect(sent).toMatchObject([{ type: "MoveFootprint", footprint_id: "fp_r1" }]);
  });

  it("a click on an airwire selects its net", () => {
    const { svg } = open();
    click(svg, 10, 4.5);
    expect([title(), pcbSelection()?.net]).toEqual(["Net BUS", "BUS"]);
  });
});

describe("inspector", () => {
  it("a part: designator, value, part number, footprint, place, lock, ratings and every pad with its net", () => {
    const { svg } = setup();
    click(svg, 11, 6);
    const box = within(screen.getByRole("region", { name: "Properties" }));
    const text = (id: string) => screen.getByRole("region", { name: "Properties" }).querySelector(`[data-field="${id}"] dd`)!.textContent;
    expect(["refdes", "value", "package", "mpn"].map(text)).toEqual(["J1", "2x7 header", "HDR_2x7_P2.00", "Acme H-14"]);
    expect(["X (mm)", "Y (mm)", "Rotation", "Locked", "Layer (side)"].map((l) => (box.getByLabelText(l) as HTMLInputElement).value)).toEqual(["15.000", "5.000", "R0", "yes", "top"]);
    expect([text("rating-0"), text("rating-1")]).toEqual(["1.5 A", "50 V (not verified)"]);
    expect([...box.getByRole("table", { name: "Pads" }).querySelectorAll("tbody tr")].map((r) => [...r.children].map((c) => c.textContent))).toEqual([
      ["1", "TCK", "BUS"],
      ["2", "", "not connected"],
      ["10", "GND", "GND"],
    ]);
  });

  it("a track shows its net; a listed pad selects that pad, a listed net that net", () => {
    const { svg } = setup();
    click(svg, 14, 5.5);
    const net = screen.getByRole("region", { name: "Net details" });
    const row = (id: string) => net.querySelector(`[data-field="${id}"] dd`)!.textContent;
    expect(row("net-length")).toBe(`${BUS_MM.toFixed(2)} mm (tracks only, via height not counted)`);
    expect(row("net-layers")).toBe("F.Cu · In1.Cu · B.Cu");
    expect(row("net-status")).toBe("unrouted: 1 open connection");
    fireEvent.click(within(net).getByRole("button", { name: "J1.1" }));
    expect(title()).toBe("Pad J1.1");
    expect(symbol()).toBe("sym_j1");
    click(svg, 11, 6);
  });

  it("fields of a pad, a via and a track; kinds that hold no net have none", () => {
    const s = board();
    const values = (m: PropModel | null) => Object.fromEntries(m!.fields.map((f) => [f.id, f.value]));
    const pad = { ...NO_SELECTION, pads: ["fp_j1:1"] };
    expect(values(selectionModel(s, pad))).toMatchObject({ number: "1", name: "TCK", net: "BUS", layers: "F.Cu", size: "1.000 × 1.000 mm, rect", drill: "none (surface mount)" });
    expect(values(selectionModel(s, { ...NO_SELECTION, pads: ["fp_d1:1"] }))).toMatchObject({ layers: "F.Cu · In1.Cu · In2.Cu · B.Cu", drill: "0.800 mm" });
    expect(values(selectionModel(s, { ...NO_SELECTION, vias: ["bus_via"] }))).toMatchObject({ net: "BUS", span: "F.Cu – In1.Cu", diameter: "0.600", drill: "0.300" });
    expect(values(selectionModel(s, { ...NO_SELECTION, tracks: ["bus_top"] }))).toMatchObject({ net: "BUS", layer: "top", width: "0.200", length: "5.000 mm" });
    expect(selectionNet(s, pad)).toBe("BUS");
    // A pad on the other side than its part (ADR-0121) is named by its own side.
    const far = s.geometry.footprints.find((f) => f.id === "fp_j1")!.pads[1];
    far.side = "bottom";
    expect(values(selectionModel(s, { ...NO_SELECTION, pads: ["fp_j1:2"] })).layers).toBe("B.Cu");
    expect(selectionNet(s, { ...NO_SELECTION, footprints: ["fp_j1"] })).toBeNull();
    // Without a library definition nothing is made up.
    delete s.project.library;
    expect(footprintDetails(s, { ...NO_SELECTION, footprints: ["fp_j1"] })!.specs).toEqual([]);
    expect(values(selectionModel(s, { ...NO_SELECTION, footprints: ["fp_j1"] })).package).toBe("not in the project library");
  });
});

describe("net details", () => {
  it("sums the track lengths, arcs along the arc", () => {
    const s = board();
    expect(trackLengthNm(s.project.pcb.tracks.bus_arc) / 1e6).toBeCloseTo((Math.PI / 2) * 10, 6);
    expect(trackLengthNm({ a: pt(10, 0), b: pt(0, 10), arc_deg: -270 }) / 1e6).toBeCloseTo(((3 * Math.PI) / 2) * 10, 6);
    const n = netInfo(s, "BUS", AIR)!;
    expect(n.lengthNm / 1e6).toBeCloseTo(BUS_MM, 6);
    expect(netTrackLength(Object.values(s.project.pcb.tracks), "BUS")).toBeCloseTo(n.lengthNm, 3);
    expect(n).toMatchObject({ tracks: 3, vias: 1, open: 1, netClass: "Fast", currentA: 0.5, voltageV: 3.3, layers: ["F.Cu", "In1.Cu", "B.Cu"] });
    expect(n.pads.map((p) => `${p.refdes}.${p.pad}`)).toEqual(["J1.1"]);
    expect(netShort(n)).toBe(`Net BUS · ${BUS_MM.toFixed(2)} mm · F.Cu, In1.Cu, B.Cu · 1 pad · 1 open`);
  });
  it("never calls a net routed before the engine's connectivity is known", () => {
    expect(routedText(netInfo(board(), "GND", null)!)).toMatch(/not known yet/);
    expect(routedText(netInfo(board(), "GND", [])!)).toBe("routed: no open connection");
    expect(netInfo(board(), "NOPE", [])).toBeNull();
  });
});

describe("net highlight", () => {
  const keys = (s: Snapshot, net: string, active = "top") => netObjects(sceneOf(s, active), s, net).map((o) => o.key);

  it("covers tracks on every layer, vias, pads, pours and airwires, whichever layer is active", () => {
    const s = board();
    s.project.pcb.zones.z_bus = { ...s.project.pcb.zones.zon_1, id: "z_bus", layer: { inner: 2 }, net: "BUS" };
    for (const active of ["top", "in2", "bottom"])
      expect(keys(s, "BUS", active).sort()).toEqual(["airwire:0:BUS", "pad:fp_j1:1", "track:bus_arc", "track:bus_in1", "track:bus_top", "via:bus_via", "viadrill:bus_via", "zone:z_bus"]);
    const zone = netObjects(sceneOf(s, "in2"), s, "BUS").find((o) => o.key === "zone:z_bus")!;
    expect(zone.ops).toEqual([expect.objectContaining({ t: "poly", alpha: 1 })]);
    // Filled: the copper is lit too, light where it is solid so that the route in it stays readable.
    const p = poured();
    const lit = (active: string) => netObjects(sceneOf(p.s, active, [], AIR, p.fills), p.s, "GND").find((o) => o.key === "zone:pour")!.ops[0];
    expect(lit("top")).toMatchObject({ t: "pour", alpha: LIT_POUR_ALPHA });
    expect(lit("in1")).toMatchObject({ t: "pour", hatch: 45 });
    expect(lit("in1")).not.toHaveProperty("alpha");
    expect(netMarks(netObjects(sceneOf(s), s, "BUS"))).toHaveLength(7); // all but the drill hole
  });

  it("on the six-layer board every track, via and airwire of a net is lit", () => {
    const s = sixLayerBoard("routed");
    const air = sixLayerAirwires(s);
    const scene = sceneOf(s, "bottom", [], air);
    for (const net of ["CH2_IN", "SCL", "TRIG_IN"]) {
      const got = netObjects(scene, s, net).map((o) => o.key);
      const { tracks, vias } = s.project.pcb;
      for (const t of Object.values(tracks)) expect(got.includes(`track:${t.id}`), t.id).toBe(t.net === net);
      for (const v of Object.values(vias)) expect(got.includes(`via:${v.id}`), v.id).toBe(v.net === net);
      expect(got.filter((k) => k.startsWith("airwire:"))).toHaveLength(air.filter(([n]) => n === net).length);
    }
  });

  it("the renderer dims the scene with a veil, then draws the net at full opacity", () => {
    const s = board();
    const scene = sceneOf(s);
    const target = stubContext(600, 400);
    const log: [string, number][] = [];
    for (const fn of ["fill", "stroke"] as const) target.ctx[fn] = (() => void log.push([fn, target.ctx.globalAlpha])) as never;
    const r = new Canvas2DRenderer(target.ctx, { createSurface: null, resolveColour: () => "#000" });
    r.setScene(scene);
    r.setOverlay({ items: [], veil: 0.6, lit: netObjects(scene, s, "BUS").filter((o) => o.key.startsWith("track:")) });
    r.render({ x0: 0, y0: -20, scale: 20, width: 600, height: 400, dpr: 1 });
    const veil = log.findIndex(([fn, a]) => fn === "fill" && a === 0.6);
    expect(veil).toBeGreaterThan(-1);
    const after = log.slice(veil + 1);
    expect(after.length).toBeGreaterThan(0);
    expect(after.every(([fn, a]) => fn === "stroke" && a === 1)).toBe(true);
  });

  it("the SVG fallback marks the net and dims the rest", () => {
    setCanvas2dAvailableForTests(false);
    const { container } = setup();
    act(() => requestPcbReveal({ kind: "net", name: "BUS" }));
    expect(container.querySelector("section.pcb-view")!.classList).toContain("net-lit");
    expect([...container.querySelectorAll("[data-track-id].net-hit")].map((e) => e.getAttribute("data-track-id")).sort()).toEqual(["bus_arc", "bus_in1", "bus_top"]);
    expect(container.querySelectorAll(".pad.net-active")).toHaveLength(1);
  });
});

describe("cross-probe", () => {
  it("in: a component by id, symbol or designator, a pad and a net are selected and zoomed to", () => {
    const { svg } = setup();
    let view = svg.getAttribute("viewBox");
    for (const [target, want] of [
      [{ kind: "component", ref: "fp_r1" }, "Footprint R1"],
      [{ kind: "component", ref: "sym_j1" }, "Footprint J1"],
      [{ kind: "component", ref: "D1" }, "Footprint D1"],
      [{ kind: "pad", footprintId: "fp_j1", pad: "10" }, "Pad J1.10"],
      [{ kind: "net", name: "BUS" }, "Net BUS"],
    ] as const) {
      act(() => requestPcbReveal(target));
      expect(title()).toBe(want);
      expect(svg.getAttribute("viewBox")).not.toBe(view);
      view = svg.getAttribute("viewBox");
    }
    act(() => requestPcbReveal({ kind: "component", ref: "R1" }, false));
    expect(svg.getAttribute("viewBox")).toBe(view);
    act(() => requestPcbReveal({ kind: "net", name: "NOPE" }));
    expect(notify).toHaveBeenCalledWith("Net NOPE is not on the PCB.");
    expect(title()).toBe("Footprint R1");
  });

  it("in: a net shared as a prop is highlighted, gives way to a pick here, and goes when it is dropped", () => {
    const s = board();
    vb = fit(pcbBounds(s));
    const view = (probeNet: string | null) => <PcbView snapshot={s} selected={null} onSelect={() => {}} probeNet={probeNet} airwires={AIR} />;
    const { container, rerender } = render(view(null));
    const lit = () => container.querySelector("section.pcb-view")!.getAttribute("data-net");
    rerender(view("BUS"));
    expect([lit(), pcbSelection()?.origin]).toEqual(["BUS", "external"]);
    rerender(view(null));
    expect(lit()).toBeNull();
    rerender(view("BUS"));
    click(container.querySelector("svg.canvas")!, 11, 6);
    expect([lit(), pcbSelection()?.footprints.map((f) => f.refdes)]).toEqual([null, ["J1"]]);
  });

  it("in: a request made before the PCB opens is carried out when it does", () => {
    requestPcbReveal({ kind: "net", name: "BUS" });
    setup();
    expect(title()).toBe("Net BUS");
  });

  it("out: every change is published with who made it, and withdrawn when the editor closes", () => {
    const seen: (PcbSelection | null)[] = [];
    const stop = onPcbSelection((s) => seen.push(s));
    const { svg, unmount } = setup();
    click(svg, 11, 6);
    expect(pcbSelection()).toMatchObject({ origin: "canvas", empty: false, net: null, footprints: [{ id: "fp_j1", symbolId: "sym_j1", refdes: "J1" }] });
    click(svg, 14, 5.5);
    expect(pcbSelection()).toMatchObject({ origin: "canvas", net: "BUS", footprints: [] });
    act(() => requestPcbReveal({ kind: "pad", footprintId: "fp_j1", pad: "1" }));
    expect(pcbSelection()).toMatchObject({ origin: "probe", net: "BUS", pad: "J1.1" });
    act(() => pickElsewhere("sym_r1"));
    expect(pcbSelection()).toMatchObject({ origin: "external", footprints: [{ refdes: "R1" }] });
    unmount();
    expect(seen[seen.length - 1]).toBeNull();
    stop();
  });
});
