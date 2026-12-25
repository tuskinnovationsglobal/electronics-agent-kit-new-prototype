// Layer Stack dialog (ADR-0082): every change is one typed command, copper is never deleted
// unasked, and impedances are the engine's figures or "unknown".
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "./api";
import { fixture } from "./fixture.test-data";
import { useLayerView } from "./layerView";
import { LayerManager } from "./shell/LayerManager";
import { LayerStackDialog, pairRule, removedCopper, spanProblem, thicknessOptions } from "./shell/LayerStackDialog";
import type { Command, DielectricType, Snapshot, ViaSpanRule } from "./types";

function board(count = 6): Snapshot {
  const s = fixture();
  const gap = (i: number): DielectricType => (i % 2 === 0 ? "prepreg" : "core");
  const inner = Array.from({ length: count - 2 }, (_, i) => ({
    layer: { inner: i + 1 } as const,
    kind: i === 0 || i === count - 3 ? ("plane" as const) : ("signal" as const),
    copper_oz: 0.5,
    dielectric_after_um: 280,
    er: 4.5,
    dielectric_type: gap(i + 1),
  }));
  s.project.pcb.board.stackup = {
    layers: [
      { layer: "top", kind: "signal", copper_oz: 1, dielectric_after_um: 280, er: 4.5, dielectric_type: "prepreg" },
      ...inner,
      { layer: "bottom", kind: "signal", copper_oz: 1, dielectric_after_um: 0, er: 4.5 },
    ],
    board_thickness: 1_600_000,
    dielectric: "FR-4",
  };
  s.project.constraints = {
    min_track_width: 150_000, min_clearance: 150_000, min_drill: 300_000, min_annular_ring: 130_000, board_edge_clearance: 300_000,
    default_class: { name: "Default", track_width: 250_000, clearance: 200_000, via_drill: 300_000, via_diameter: 600_000, nets: [] },
    net_classes: [], net_currents_a: {}, net_voltages_v: {}, temp_rise_c: 10, max_component_height: null,
  };
  return s;
}

let sent: (Command | Command[])[];
const show = (snap: Snapshot) => render(<LayerStackDialog snapshot={snap} busy={false} edit={async (c) => void sent.push(c)} onClose={() => {}} />);
const change = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const tab = (name: string) => fireEvent.click(screen.getByRole("tab", { name }));

beforeEach(() => {
  sent = [];
  vi.spyOn(api, "stackupImpedance").mockResolvedValue({
    revision: 7,
    layers: [
      {
        layer: "top",
        z0: { state: "known", ohm: 61.23, formula: "microstrip" },
        width_for_target: null,
        zdiff: { state: "known", ohm: 101.5, formula: "pair" },
        gap_for_target: { state: "known", value: 180_000, achieved_ohm: 90, formula: "pair" },
      },
      { layer: "bottom", z0: { state: "unknown", missing: "a reference plane" }, width_for_target: null, zdiff: null, gap_for_target: null },
    ],
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("stackup tab", () => {
  it("shows the dielectric type and the engine's Z0 per signal layer, unknown where it has none", async () => {
    const { container } = show(board());
    expect(await screen.findByText("61.2 Ω")).toBeTruthy();
    expect(container.querySelector('[data-z0="bottom"]')!.textContent).toBe("unknown");
    expect(container.querySelector('[data-z0="in1"]')!.textContent).toBe("—");
    expect((screen.getByLabelText("Dielectric In1.Cu") as HTMLSelectElement).value).toBe("core");
    expect(container.querySelector("[data-build-up-um]")).toBeTruthy();
    change("Dielectric In1.Cu", "prepreg");
    const c = sent[0] as Extract<Command, { type: "SetStackup" }>;
    expect(c.type).toBe("SetStackup");
    expect(c.stackup.layers[1]).toMatchObject({ dielectric_type: "prepreg", copper_oz: 0.5, kind: "plane" });
  });

  it("changes count, thickness and template with SetLayerCount", () => {
    show(board());
    change("Stack layer count", "8");
    change("Track width for Z0 (mm)", "0.2");
    click("Reset to template");
    expect(sent).toEqual([
      { type: "SetLayerCount", count: 8, board_thickness: null },
      { type: "SetLayerCount", count: 6, board_thickness: null, reset: true },
    ]);
    expect(thicknessOptions(8, 1.6)).toEqual([1.6]);
    expect(thicknessOptions(16, 1.6)).toEqual([1.6, 2, 2.4]);
  });

  it("asks before a smaller count deletes copper, and only then sends force", () => {
    const s = board();
    s.project.pcb.tracks.trk_1.layer = { inner: 3 };
    expect(removedCopper(s, 4)).toEqual({ layers: ["In3.Cu", "In4.Cu"], objects: 1 });
    show(s);
    change("Stack layer count", "4");
    expect(sent).toEqual([]);
    expect(screen.getByRole("alert").textContent).toContain("In3.Cu, In4.Cu");
    click("Delete them and change");
    expect(sent).toEqual([{ type: "SetLayerCount", count: 4, board_thickness: null, force: true }]);
  });
});

describe("via spans tab", () => {
  const span = (from: ViaSpanRule["from"], to: ViaSpanRule["to"], drill = 100_000, diameter = 300_000): ViaSpanRule => ({ from, to, drill, diameter });
  it("validates a span against the stackup", () => {
    const st = board().project.pcb.board.stackup!;
    expect(spanProblem(st, [], span("top", { inner: 1 }))).toBeNull();
    expect(spanProblem(st, [], span("top", { inner: 9 }))).toContain("in the stackup");
    expect(spanProblem(st, [], span("top", "top"))).toContain("two different layers");
    expect(spanProblem(st, [], span({ inner: 2 }, "top"))).toContain("upper layer first");
    expect(spanProblem(st, [], span("top", "bottom"))).toContain("always allowed");
    expect(spanProblem(st, [span({ inner: 1 }, "top")], span("top", { inner: 1 }))).toContain("already declared");
    expect(spanProblem(st, [], span("top", { inner: 1 }, 0))).toContain("drill");
    expect(spanProblem(st, [], span("top", { inner: 1 }, 300_000))).toContain("larger than its drill");
  });
  it("adds and removes spans, always sending the whole list", () => {
    const s = board();
    const kept = span({ inner: 2 }, { inner: 3 });
    s.project.constraints!.via_spans = [kept];
    show(s);
    tab("Via spans");
    change("Span drill (mm)", "0.1");
    change("Span diameter (mm)", "0.3");
    click("Add via span");
    expect(sent[0]).toEqual({ type: "SetViaSpans", spans: [kept, span("top", { inner: 1 })] });
    change("Span to", "bottom");
    click("Add via span");
    expect(screen.getByRole("alert").textContent).toContain("always allowed");
    click("Remove span In2.Cu – In3.Cu");
    expect(sent.slice(1)).toEqual([{ type: "SetViaSpans", spans: [] }]);
  });
});

describe("differential pairs tab", () => {
  it("declares a pair, proposes the engine's gap and leaves empty figures undeclared", async () => {
    show(board());
    tab("Differential pairs");
    change("Positive net", "GND");
    change("Negative net", "N1");
    change("Target Zdiff (Ω)", "90");
    const table = await screen.findByRole("table", { name: "Pair impedance per layer" });
    expect(within(table).getByText("0.18 mm (90.0 Ω)")).toBeTruthy();
    expect(api.stackupImpedance).toHaveBeenLastCalledWith({ width: 250_000, gap: null, target_zdiff_ohm: 90 });
    click("Use the F.Cu gap");
    click("Save differential pair");
    expect(sent).toEqual([{ type: "SetDiffPair", rule: { positive: "GND", negative: "N1", gap: 180_000, target_zdiff_ohm: 90, zdiff_tolerance_pct: 10 } }]);
  });
  it("loads a stored pair complete and removes it", () => {
    const s = board();
    const rule = { positive: "D+", negative: "D-", width: 200_000, gap: 150_000, target_zdiff_ohm: 90, zdiff_tolerance_pct: 15, max_skew: 500_000 };
    s.project.constraints!.diff_pairs = [rule];
    show(s);
    tab("Differential pairs");
    click(/^D\+ \/ D-/);
    click("Save differential pair");
    click("Remove pair D+ / D-");
    expect(sent).toEqual([{ type: "SetDiffPair", rule }, { type: "DeleteDiffPair", net: "D+" }]);
  });
  it("refuses one net twice and a figure that is not a positive number", () => {
    const f = { positive: "A", negative: "A", width: "", gap: "", zdiff: "", tolerance: "", skew: "" };
    expect(pairRule(f)).toMatchObject({ error: expect.stringContaining("two different nets") });
    expect(pairRule({ ...f, negative: "B", gap: "-1" })).toMatchObject({ error: expect.stringContaining("Pair gap") });
  });
});

function Panel() {
  const view = useLayerView(null);
  return <LayerManager snapshot={board()} view={view} unrouted={0} edit={async () => {}} busy={false} />;
}
it("opens from the Layers panel and closes on Escape", () => {
  render(<Panel />);
  click("Edit layer stack…");
  expect(screen.getByRole("dialog", { name: "Layer stack" })).toBeTruthy();
  fireEvent.keyDown(window, { key: "Escape" });
  expect(screen.queryByRole("dialog", { name: "Layer stack" })).toBeNull();
});
