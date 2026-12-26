// Cross-probe mapping, the inspector's data, and both directions in the whole app.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { IPC_COMMANDS } from "../api";
import { App } from "../App";
import { fixture } from "../fixture.test-data";
import { shellCmd } from "../shell.test-data";
import type { NetRow } from "../tools/schematic/nets";
import type { Snapshot } from "../types";
import { footprintsOf, onPcb, pcbPlace, pinPlaces, probeOf } from "./crossProbe";
import { NO_SELECTION, type EditorContext, type SelectionRef } from "./inspectorModel";
import { netDetails, pinModel, pinRows, specFields } from "./schematicInspect";
import { forgetViewports } from "./viewState";

const ROWS: NetRow[] = [
  { name: "GND", pins: ["D1.1"], label_names: ["GND"] },
  { name: "N1", pins: ["R1.2", "D1.2"], label_names: [] },
  { name: "N_R1_1", pins: ["R1.1"], label_names: [] },
];
const ctx = (editor: "schematic" | "pcb", sel: Partial<SelectionRef>, net: EditorContext["net"] = null): EditorContext => ({ editor, tool: "select", toolLabel: "Select", options: [], selection: { ...NO_SELECTION, ...sel }, net });

describe("cross-probe mapping", () => {
  const s = fixture();
  it("maps a symbol and its footprint to one part, a net to one name", () => {
    expect(probeOf(s, ctx("schematic", { symbols: ["sym_r1"] }))).toEqual({ kind: "part", symbolId: "sym_r1" });
    expect(probeOf(s, ctx("pcb", { footprints: ["fp_r1"] }))).toEqual({ kind: "part", symbolId: "sym_r1" });
    // A pad stands for its part and lights its net.
    expect(probeOf(s, ctx("pcb", { pads: ["fp_r1:1"] }))).toEqual({ kind: "part", symbolId: "sym_r1", net: "N1" });
    expect(probeOf(s, ctx("pcb", { nets: ["GND"] }))).toEqual({ kind: "net", name: "GND" });
    expect(probeOf(s, ctx("pcb", { tracks: ["trk_1"] }))).toEqual({ kind: "net", name: "N1" });
    expect(probeOf(s, ctx("schematic", { wires: ["wir_1"] }, { name: "N1", pins: [], labelNames: [], seed: "wir_1" }))).toEqual({ kind: "net", name: "N1" });
    expect(probeOf(s, ctx("schematic", { symbols: ["sym_r1", "sym_d1"] }))).toBeNull();
    expect(probeOf(s, null)).toBeNull();
    expect(onPcb(s, { kind: "part", symbolId: "sym_r1" })).toBe(true);
    expect(pcbPlace(s, { kind: "net", name: "GND" })).not.toBeNull();
  });
  it("a symbol without a footprint says so; a deleted one maps to nothing", () => {
    const t = fixture();
    delete t.project.pcb.footprints.fp_r1;
    t.geometry.footprints = t.geometry.footprints.filter((f) => f.id !== "fp_r1");
    expect(onPcb(t, { kind: "part", symbolId: "sym_r1" })).toMatch(/R1 has no footprint/);
    expect(pcbPlace(t, { kind: "part", symbolId: "sym_r1" })).toBeNull();
    expect(onPcb(t, { kind: "net", name: "nowhere" })).toMatch(/not on the PCB/);
    delete t.project.schematic.symbols.sym_d1;
    expect(probeOf(t, ctx("pcb", { footprints: ["fp_d1"] }))).toBeNull();
  });
  it("two footprints of one symbol, and two parts with one designator, are all found", () => {
    const t = fixture();
    t.project.pcb.footprints.fp_r1b = { ...t.project.pcb.footprints.fp_r1, id: "fp_r1b" };
    expect(footprintsOf(t, "sym_r1")).toEqual(["fp_r1", "fp_r1b"]);
    expect(pcbPlace(t, { kind: "part", symbolId: "sym_r1" })).not.toBeNull();
    t.geometry.symbols.push({ ...t.geometry.symbols[0], id: "sym_r1b" });
    expect(pinPlaces(t, ["R1.2", "R9.1", "nonsense"]).map((p) => p.symbolId)).toEqual(["sym_r1", "sym_r1b"]);
  });
});

/** The fixture with a library definition of the resistor, as the engine sends it. */
function withLibrary(): Snapshot {
  const s = fixture();
  s.project.schematic.wires.wir_1 = { id: "wir_1", sheet_id: "sht_1", a: { x: 54e6, y: 50e6 }, b: { x: 76e6, y: 50e6 } };
  const pin = (number: string) => ({ number, name: "~", electrical_type: "passive" });
  s.project.library = {
    R_0603: {
      id: "R_0603",
      name: "Resistor 0603",
      category: "resistor",
      refdes_prefix: "R",
      default_value: "1k",
      symbol: { pins: [pin("1"), pin("2")] },
      footprint: { name: "R_0603_1608Metric", pads: [] },
      ratings: [{ name: "power_rating", value: 0.1, unit: "W", source: "datasheet", verified: false }],
    },
  } as unknown as Snapshot["project"]["library"];
  return s;
}

describe("inspector data", () => {
  const s = withLibrary();
  it("lists pins with type and net, and only the ratings the library holds", () => {
    expect(pinRows(s, "sym_r1", ROWS)).toEqual([
      { number: "1", name: "", type: "passive", net: null, note: "not connected" },
      { number: "2", name: "", type: "passive", net: "N1", note: "" },
    ]);
    expect(pinRows(s, "sym_r1", null)[1].note).toMatch(/unavailable/);
    expect(specFields(s, "sym_r1").map((f) => [f.label, f.value])).toEqual([["Part", "Resistor 0603"], ["Category", "resistor"], ["power rating", "0.1 W (not verified)"]]);
    expect(specFields(s, "sym_d1")).toEqual([]);
    expect(pinModel(s, "sym_r1", "2", ROWS)?.fields.map((f) => f.value)).toEqual(["2", "unnamed", "passive", "N1", "R1 330"]);
    expect(pinModel(s, "sym_r1", "9", ROWS)).toBeNull();
  });
  it("describes a net: sheets, pins, declared voltage and unrouted connections of this revision", () => {
    s.project.constraints = { net_voltages_v: { N1: 3.3 } } as unknown as Snapshot["project"]["constraints"];
    const h = { name: "N1", pins: ["R1.2", "D1.2"], labelNames: [], seed: "wir_1" };
    const o = { x: 0, y: 0 };
    const d = netDetails(s, h, [["N1", o, o]]);
    expect(Object.fromEntries(d.fields.map((f) => [f.id, f.value]))).toEqual({ "net-name": "N1", "net-sheets": "Sheet 1", "net-voltage": "3.3 V", "net-length": "8.00 mm (tracks only)", "net-status": "unrouted: 1 open connection" });
    expect(d.pins.map((p) => `${p.refdes}.${p.pin}`)).toEqual(["D1.2", "R1.2"]);
    expect(netDetails(s, h, null).fields.at(-1)?.value).toMatch(/^not known yet/);
  });
});

describe("in the app", () => {
  beforeEach(() => {
    localStorage.clear();
    forgetViewports();
    Element.prototype.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: 1000, bottom: 1000, width: 1000, height: 1000, toJSON: () => ({}) }) as DOMRect;
    mockIPC((cmd) => {
      if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown ${cmd}`);
      switch (cmd) {
        case "recent_projects":
          return [{ path: "/p.eak", project_id: "prj_1", name: "Fixture board", revision: 7, last_opened_ms: 1 }];
        case "open_project":
        case "current_project":
          return withLibrary();
        case "events_since":
        case "library_components":
        case "model_providers":
          return [];
        case "netlist":
          return ROWS;
        default: {
          const h = shellCmd(cmd, null);
          if (h.handled) return h.value;
          throw new Error(`unmocked ${cmd}`);
        }
      }
    });
  });
  afterEach(() => {
    cleanup();
    clearMocks();
    localStorage.clear();
  });
  const press = (el: Element) => {
    fireEvent.pointerDown(el, { button: 0, buttons: 1, clientX: 5, clientY: 5 });
    fireEvent.pointerUp(el, { button: 0, clientX: 5, clientY: 5 });
  };
  const props = () => screen.findByRole("region", { name: "Properties" });
  const tab = (name: RegExp) => within(screen.getByRole("tablist", { name: "Documents" })).queryByRole("tab", { name })?.getAttribute("aria-selected");

  it("in Split a pick lights and brings into view the same part or net on the PCB; the schematic stays active", async () => {
    render(<App />);
    fireEvent.click((await screen.findAllByText("Fixture board"))[0]);
    await screen.findAllByRole("img", { name: "Schematic canvas" });
    fireEvent.click(screen.getByRole("button", { name: /^Split/ }));
    const view = () => screen.getByRole("img", { name: "PCB canvas" }).getAttribute("viewBox");
    const before = view();
    press(document.querySelector('[data-symbol-id="sym_r1"] rect.sym-hit')!);
    await waitFor(() => expect(document.querySelector('[data-footprint-id="fp_r1"].selected')).toBeTruthy());
    await waitFor(() => expect(view()).not.toBe(before));
    press(document.querySelector('[data-wire-id="wir_1"] line.hit')!);
    await waitFor(() => expect(document.querySelector(".pcb-view")!.getAttribute("data-net")).toBe("N1"));
    expect(document.querySelector('[data-footprint-id="fp_r1"].selected')).toBeNull();
    expect(tab(/Sheet 1/)).toBe("true");
  });

  it("a click fills Properties, Show on PCB selects the same part there, and back", async () => {
    render(<App />);
    fireEvent.click((await screen.findAllByText("Fixture board"))[0]);
    await screen.findAllByRole("img", { name: "Schematic canvas" });
    press(document.querySelector('[data-symbol-id="sym_r1"] rect.sym-hit')!);
    const p = await props();
    expect(p.textContent).toContain("R_0603_1608Metric");
    await waitFor(() => expect(p.querySelector('[data-pin-row="2"]')?.textContent).toContain("N1"));
    fireEvent.click(within(p).getByRole("button", { name: "Show on PCB" }));
    await waitFor(() => expect(tab(/PCB/)).toBe("true"));
    await waitFor(() => expect(document.querySelector('[data-footprint-id="fp_r1"].selected')).toBeTruthy());
    fireEvent.click(await screen.findByRole("button", { name: "Show in schematic" }));
    await waitFor(() => expect(tab(/Sheet 1/)).toBe("true"));
    expect(document.querySelector('[data-symbol-id="sym_r1"].selected')).toBeTruthy();
  });
});
