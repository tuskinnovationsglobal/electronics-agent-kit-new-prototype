import { pickMenu, shellCmd, showDoc } from "./shell.test-data";
// End-to-end flow through the real UI against a small stateful fake backend:
// new project -> schematic -> Update PCB from schematic -> PCB -> ERC/DRC -> export dialog ->
// save / close / reopen. One test per step; each asserts the typed backend call it makes.
import { cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { IPC_COMMANDS } from "./api";
import { dismissSaved } from "./shell/exportSave";
import { App } from "./App";
import { fixture } from "./fixture.test-data";
import { forgetViewports } from "./shell/viewState";
import type { CommandResponse, ExportResult, Snapshot } from "./types";

configure({ asyncUtilTimeout: 6000 }); // the shared laptop is slow; these are flow tests, not latency tests
let calls: { cmd: string; args: Record<string, unknown> }[];
let proj: Snapshot | null;
let failOpen = false;
let lastClosed: Snapshot | null = null;
/** What the fake engine journalled for the last SyncSchematicToPcb (read by operation_changes). */
let syncChanges: unknown[] = [];
const LIB = [{ id: "R_0603", name: "Resistor 0603", category: "passive", refdes_prefix: "R", default_value: "10k", pins: [["1", "1"], ["2", "2"]] }];

function blank(name: string, withOutline: boolean): Snapshot {
  const s = fixture(0);
  s.project.id = `prj_${name}`;
  s.project.name = name;
  s.project.schematic.symbols = {};
  s.project.schematic.wires = {};
  s.project.schematic.labels = {};
  s.project.pcb.footprints = {};
  s.project.pcb.tracks = {};
  s.project.pcb.vias = {};
  s.project.pcb.zones = {};
  if (!withOutline) s.project.pcb.board.outline = [];
  s.geometry = { symbols: [], footprints: [] };
  s.can_undo = false;
  return s;
}
/** The fake engine's SyncSchematicToPcb delta: one footprint (pad 1 on N1) per symbol not on the PCB yet. */
function fakeSyncDelta(p: Snapshot): unknown[] {
  return Object.values(p.project.schematic.symbols)
    .filter((sy) => !p.project.pcb.footprints[`fp_${sy.id}`])
    .map((sy) => {
      const fid = `fp_${sy.id}`;
      return { path: ["pcb", "footprints"], key: fid, before: null, after: { id: fid, symbol_id: sy.id, component_id: sy.component_id, refdes: sy.refdes, side: "top", locked: false, pad_nets: { "1": "N1" } } };
    });
}
const resp = (command: string, before: number): CommandResponse => ({ op_id: "o", command, class: "reversible_local", accepted: true, revision_before: before, revision_after: before + 1, created: [], affected: [], warnings: [], error: null, validation_note: "" });
const exportResult = (rev: number): ExportResult => ({
  out_dir: "/p/output/rev-" + rev,
  manifest: { revision: rev, status: "DRAFT", statement: "DRAFT package", blocking_reasons: ["DRC has errors"], files: [{ name: "board.gtl", kind: "gerber", bytes: 10, sha256: "ab" }], not_verified: ["fit"] },
  reports: [],
});

beforeEach(() => {
  localStorage.clear();
  forgetViewports();
  calls = [];
  proj = null;
  failOpen = false;
  lastClosed = null;
  syncChanges = [];
  Element.prototype.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: 1000, bottom: 1000, width: 1000, height: 1000, toJSON: () => ({}) }) as DOMRect;
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args });
    if (cmd === "plugin:dialog|open") return "/p";
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown ${cmd}`);
    switch (cmd) {
      case "recent_projects":
        return (proj ?? lastClosed) ? [{ path: "/p/demo.eak", project_id: (proj ?? lastClosed)!.project.id, name: (proj ?? lastClosed)!.project.name, revision: (proj ?? lastClosed)!.project.revision, last_opened_ms: 1 }] : [];
      case "create_project":
        proj = blank(String(args.name), false);
        return proj;
      case "open_project":
        if (failOpen) {
          proj = null;
          throw new Error("project is locked by another process");
        }
        proj = lastClosed ?? blank("Reopened", true);
        return proj;
      case "current_project":
        if (!proj) throw new Error("no project is open");
        // A new object on every read, as over the real IPC (views memoise on the snapshot).
        return structuredClone(proj);
      case "close_project":
      case "close_project_by_id":
        lastClosed = proj;
        proj = null;
        return null;
      case "operation_changes":
        return syncChanges;
      case "events_since":
      case "model_providers":
        return [];
      case "library_components":
        return LIB;
      case "library_search":
        return LIB.map((c) => ({
          id: c.id,
          source: "builtin",
          in_project: false,
          unverified_ratings: 0,
          def: { ...c, manufacturer: null, mpn: null, distributor: null, datasheet: null, symbol: { pins: [], body_half_w: 1_000_000, body_half_h: 1_000_000 }, footprint: { name: "R_0603", pads: [], courtyard_half_w: 1_000_000, courtyard_half_h: 1_000_000, body_height: null }, pin_map: {}, ratings: [], provenance: "test" },
        }));
      case "library_browse":
        // Phase 1 D1: the Library dock browses through `library_browse`.
        return {
          entries: LIB.map((c) => ({
            scope: { kind: "builtin" },
            scope_label: "builtin",
            id: c.id,
            favourite: false,
            tags: [],
            recent_rank: null,
            unverified_ratings: 0,
            has_datasheet: false,
            in_project: false,
            supplier: null,
            def: { ...c, manufacturer: null, mpn: null, distributor: null, datasheet: null, symbol: { pins: [], body_half_w: 1_000_000, body_half_h: 1_000_000 }, footprint: { name: "R_0603", pads: [], courtyard_half_w: 1_000_000, courtyard_half_h: 1_000_000, body_height: null }, pin_map: {}, ratings: [], provenance: "test" },
          })),
          facets: { sources: [{ value: "builtin", count: LIB.length }], categories: [], manufacturers: [], packages: [], tags: [] },
          total: LIB.length,
          problems: [],
          imported: [],
        };
      case "library_footprint_candidates":
        return [];
      case "connectivity":
        return { revision: proj?.project.revision ?? 0, net_groups: {}, shorts: [], ratsnest: [] };
      case "execute_command": {
        const c = args.command as { type: string; component_id?: string };
        const p = proj!;
        const before = p.project.revision;
        p.project.revision += 1;
        p.can_undo = true;
        if (c.type === "PlaceSymbol") {
          const n = Object.keys(p.project.schematic.symbols).length + 1;
          const id = `sym_${n}`;
          p.project.schematic.symbols[id] = { id, sheet_id: "sht_1", component_id: c.component_id!, refdes: `R${n}`, value: "10k", position: { x: n * 10_000_000, y: 50_000_000 }, rotation: "R0" };
          p.geometry.symbols.push({ id, sheet_id: "sht_1", refdes: `R${n}`, value: "10k", position: { x: n * 10_000_000, y: 50_000_000 }, half_w: 2_000_000, half_h: 1_000_000, pins: [] });
        }
        const steps: { type: string }[] = c.type === "Batch" ? (args.command as { commands: { type: string }[] }).commands : [c];
        if (c.type === "Batch" && args.expected_revision !== before) {
          p.project.revision = before;
          return { ...resp(c.type, before), accepted: false, revision_after: before, error: { code: "StaleRevision", message: { expected: args.expected_revision, actual: before } } };
        }
        // SyncSchematicToPcbSelected: only the chosen footprints, each with only its chosen pad nets.
        const selected = steps.find((s) => s.type === "SyncSchematicToPcbSelected") as unknown as { changes: { kind: string; symbol_id: string; pad?: string }[] } | undefined;
        if (selected) {
          const chosen = selected.changes;
          syncChanges = fakeSyncDelta(p)
            .map((d) => d as { after: { symbol_id: string; pad_nets: Record<string, string> } })
            .filter((d) => chosen.some((c) => c.kind === "add_footprint" && c.symbol_id === d.after.symbol_id))
            .map((d) => ({ ...d, after: { ...d.after, pad_nets: Object.fromEntries(Object.entries(d.after.pad_nets).filter(([pad]) => chosen.some((c) => c.kind === "pad_net" && c.symbol_id === d.after.symbol_id && c.pad === pad))) } }));
        }
        if (selected || steps.some((s) => s.type === "SyncSchematicToPcb")) {
          if (!selected) syncChanges = fakeSyncDelta(p);
          for (const sy of Object.values(p.project.schematic.symbols)) {
            if (selected && !selected.changes.some((c) => c.kind === "add_footprint" && c.symbol_id === sy.id)) continue;
            const fid = `fp_${sy.id}`;
            p.project.pcb.footprints[fid] = { id: fid, symbol_id: sy.id, component_id: sy.component_id, refdes: sy.refdes, position: { x: 50_000_000, y: 0 }, rotation: "R0", side: "top", locked: false };
            p.geometry.footprints.push({ id: fid, symbol_id: sy.id, refdes: sy.refdes, side: "top", position: { x: 50_000_000, y: 0 }, half_w: 1_500_000, half_h: 800_000, pads: [] });
          }
        }
        return resp(c.type, before);
      }
      case "sync_preview":
        if (args.expected_revision !== proj!.project.revision) throw new Error(`stale revision: command expected ${args.expected_revision}, project is at ${proj!.project.revision}`);
        return { revision: proj!.project.revision, changes: fakeSyncDelta(proj!), warnings: [] };
      case "sync_preview_export":
        return { id: 1, path: "/home/me/eco.json", is_folder: false, can_open: false, files: 1, record_dir: null, note: null, result: null };
      case "run_check":
        return { report: { check: String(args.check).toUpperCase(), project_id: proj!.project.id, revision: proj!.project.revision, input_sha256: "x", tool: "t", findings: [], outcome: "NO_ERRORS_IN_IMPLEMENTED_CHECKS", errors: 0, warnings: 0, not_implemented: ["bus checks"], limitations: [] }, evidence_path: null };
      case "export_manufacturing":
        if (exportRefused) throw exportRefused;
        return { id: 1, path: "/home/me/Outlined-gerbers-rev1", is_folder: true, can_open: false, files: 3, record_dir: null, note: null, result: exportResult(proj!.project.revision) };
      default:
        { const h = shellCmd(cmd, null); if (h.handled) return h.value; throw new Error(`unmocked ${cmd}`); }
    }
  });
});
/** Why the engine refuses the manufacturing export, when it does. */
let exportRefused: string | null = null;

afterEach(() => {
  cleanup();
  clearMocks();
  dismissSaved();
  exportRefused = null;
});

const toolbar = () => within(screen.getByRole("toolbar", { name: "Main toolbar" }));
const menubar = () => within(screen.getByRole("navigation", { name: "Application menu" }));
const ran = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const execCalls = () => calls.filter((c) => c.cmd === "execute_command");
const executed = () => execCalls().map((c) => (c.args.command as { type: string }).type);

async function createFromHome(name = "Flow") {
  render(<App />);
  // Project Home: the parent folder from the native folder dialog (mocked IPC answer).
  fireEvent.click(await screen.findByRole("button", { name: "New Project" }));
  fireEvent.change(await screen.findByLabelText("Name"), { target: { value: name } });
  fireEvent.click(screen.getByRole("button", { name: "Choose parent folder…" }));
  await screen.findByDisplayValue("/p");
  fireEvent.click(screen.getByRole("button", { name: "Create" }));
  await screen.findByRole("img", { name: "Schematic canvas" });
}
async function placeResistor() {
  // The library is a tab of the bottom panel, opened from the View menu or the rail.
  pickMenu("View", /Show library/);
  fireEvent.click(await screen.findByText("Resistor 0603"));
  fireEvent.click(await screen.findByRole("button", { name: "Place on schematic" }));
  const svg = screen.getByRole("img", { name: "Schematic canvas" });
  fireEvent.pointerDown(svg, { clientX: 500, clientY: 500, button: 0, buttons: 1 });
  fireEvent.pointerUp(svg, { clientX: 500, clientY: 500, button: 0 });
  await waitFor(() => expect(executed()).toContain("PlaceSymbol"));
}

describe("end-to-end flow", () => {
  it("1. new project dialog opens the new project and lands in its schematic tab", async () => {
    await createFromHome("First");
    pickMenu("File", /^New project/);
    const dlg = await screen.findByRole("dialog", { name: "New project" });
    // F6 (audit §2): the backend keeps the other open projects open, so the hint must not say
    // the current one is closed.
    expect(within(dlg).getByText(/Other open projects stay open/)).toBeTruthy();
    expect(within(dlg).queryByText(/project is closed/)).toBeNull();
    fireEvent.change(within(dlg).getByLabelText(/Project folder/), { target: { value: "/p/second.eak" } });
    fireEvent.change(within(dlg).getByLabelText("Name"), { target: { value: "Second" } });
    fireEvent.click(within(dlg).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New project" })).toBeNull());
    expect(ran("create_project").at(-1)!.args).toEqual({ path: "/p/second.eak", name: "Second" });
    await screen.findByRole("img", { name: "Schematic canvas" });
    expect(menubar().getByText("Second")).toBeTruthy();
  });

  it("2. a part is placed in the schematic through a typed command", async () => {
    await createFromHome();
    await placeResistor();
    expect(execCalls()[0].args.command).toMatchObject({ type: "PlaceSymbol", component_id: "R_0603" });
    await waitFor(() => expect(screen.getAllByText(/R1/).length).toBeGreaterThan(0));
  });

  it("3. Update PCB previews the change list, applies it as one Batch, and reports what the engine added; the PCB opens only on request", async () => {
    await createFromHome();
    await placeResistor();
    calls.length = 0;
    fireEvent.click(toolbar().getByRole("button", { name: "Update PCB" }));
    // C2: a read-only preview first; nothing is executed until Apply.
    const eco = await screen.findByRole("dialog", { name: "Update PCB: review changes" });
    // ADR-0036 gate: ERC ran on this revision before the schematic was synchronised (unrun test).
    expect(ran("run_check").map((c) => c.args.check)).toEqual(["erc"]);
    expect(ran("sync_preview")).toHaveLength(1);
    const rev = proj!.project.revision;
    expect(ran("sync_preview")[0].args).toEqual({ expected_revision: rev });
    expect(executed()).toEqual([]);
    expect(within(eco).getByRole("checkbox", { name: "Apply Add Footprint R1" })).toBeTruthy();
    expect(within(eco).getByRole("checkbox", { name: "Apply Add Pad net R1.1" })).toBeTruthy();
    fireEvent.click(within(eco).getByRole("button", { name: "Apply changes" }));
    await waitFor(() => expect(executed()).toEqual(["Batch"]));
    expect(execCalls()[0].args).toEqual({ expected_revision: rev, command: { type: "Batch", commands: [{ type: "SyncSchematicToPcb" }], label: "Update PCB from schematic" } });
    const dlg = await screen.findByRole("dialog", { name: "Update PCB report" });
    // the report comes from the engine's own change list for that operation
    expect(ran("operation_changes")).toHaveLength(1);
    expect(ran("operation_changes")[0].args).toMatchObject({ op_id: "o" });
    expect(within(dlg).getByRole("region", { name: "Components added" }).textContent).toContain("R1");
    expect(within(dlg).getByRole("region", { name: "Connections added" }).textContent).toContain("R1.1 → N1");
    expect(within(dlg).getByRole("region", { name: "Components removed" }).textContent).toContain("None");
    // still in the schematic until the user asks for the PCB
    expect(screen.getByRole("img", { name: "PCB canvas" }).closest(".view-slot")!.className).toContain("off");
    fireEvent.click(within(dlg).getByRole("button", { name: "Open PCB editor" }));
    expect(screen.queryByRole("dialog", { name: "Update PCB report" })).toBeNull();
    await waitFor(() => expect(screen.getByRole("img", { name: "PCB canvas" }).closest(".view-slot")!.className).not.toContain("off"));
    await waitFor(() => expect(document.querySelector("[data-footprint-id]")).toBeTruthy());
  });

  it("3b. C2: unchecked changes are not applied; a pad net follows its footprint; Export report saves the engine's preview", async () => {
    await createFromHome();
    await placeResistor();
    calls.length = 0;
    fireEvent.click(toolbar().getByRole("button", { name: "Update PCB" }));
    const eco = await screen.findByRole("dialog", { name: "Update PCB: review changes" });
    const fp = () => within(eco).getByRole("checkbox", { name: "Apply Add Footprint R1" }) as HTMLInputElement;
    const net = () => within(eco).getByRole("checkbox", { name: "Apply Add Pad net R1.1" }) as HTMLInputElement;
    const apply = () => within(eco).getByRole("button", { name: "Apply changes" }) as HTMLButtonElement;
    expect(apply().disabled).toBe(false);
    // unchecking the footprint unchecks the pad net that needs it
    fireEvent.click(fp());
    expect(fp().checked).toBe(false);
    expect(net().checked).toBe(false);
    expect(apply().disabled).toBe(true);
    expect(within(eco).getByRole("note").textContent).toMatch(/^No change checked/);
    fireEvent.click(apply());
    // the export lists what was left unchecked; the report itself is recomputed by the engine
    fireEvent.click(within(eco).getByRole("button", { name: "Export report" }));
    await within(eco).findByText(/Report saved: \/home\/me\/eco\.json/);
    expect(ran("sync_preview_export")[0].args).toEqual({ expected_revision: proj!.project.revision, excluded: ["fp+:sym_1", "net:sym_1:1"] });
    // checking the pad net checks its footprint again
    fireEvent.click(net());
    expect(fp().checked).toBe(true);
    // group by object
    fireEvent.change(within(eco).getByRole("combobox", { name: "Group changes by" }), { target: { value: "object" } });
    expect(within(eco).getByRole("rowgroup", { name: "Pad net (1)" })).toBeTruthy();
    fireEvent.click(within(eco).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog", { name: "Update PCB: review changes" })).toBeNull();
    expect(executed()).toEqual([]);
    expect(Object.keys(proj!.project.pcb.footprints)).toHaveLength(0);
  });

  it("3d. C2: with some changes unchecked, Apply sends only the checked ones as one Batch (SyncSchematicToPcbSelected); the rest stay for the next update", async () => {
    await createFromHome();
    await placeResistor();
    // A second part, added straight to the fake engine's schematic (setup, not a UI action).
    proj!.project.schematic.symbols.sym_2 = { ...proj!.project.schematic.symbols.sym_1, id: "sym_2", refdes: "R2" };
    calls.length = 0;
    fireEvent.click(toolbar().getByRole("button", { name: "Update PCB" }));
    let eco = await screen.findByRole("dialog", { name: "Update PCB: review changes" });
    const rev = proj!.project.revision;
    // leave R2 (and the pad net that needs its footprint) out
    fireEvent.click(within(eco).getByRole("checkbox", { name: "Apply Add Footprint R2" }));
    expect((within(eco).getByRole("checkbox", { name: "Apply Add Pad net R2.1" }) as HTMLInputElement).checked).toBe(false);
    expect(within(eco).getByRole("note").textContent).toMatch(/^Applying 2 of 4 change\(s\) as one undo step/);
    fireEvent.click(within(eco).getByRole("button", { name: "Apply changes" }));
    await waitFor(() => expect(executed()).toEqual(["Batch"]));
    expect(execCalls()[0].args).toEqual({
      expected_revision: rev,
      command: {
        type: "Batch",
        commands: [{ type: "SyncSchematicToPcbSelected", changes: [{ kind: "add_footprint", symbol_id: "sym_1" }, { kind: "pad_net", symbol_id: "sym_1", pad: "1" }] }],
        label: "Update PCB from schematic (2 selected change(s))",
      },
    });
    const dlg = await screen.findByRole("dialog", { name: "Update PCB report" });
    const added = within(dlg).getByRole("region", { name: "Components added" }).textContent ?? "";
    expect(added).toContain("R1");
    expect(added).not.toContain("R2");
    expect(Object.keys(proj!.project.pcb.footprints)).toEqual(["fp_sym_1"]);
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Update PCB report" })).toBeNull());
    // the change left unchecked is what the next Update PCB lists
    fireEvent.click(toolbar().getByRole("button", { name: "Update PCB" }));
    eco = await screen.findByRole("dialog", { name: "Update PCB: review changes" });
    expect(within(eco).getByRole("checkbox", { name: "Apply Add Footprint R2" })).toBeTruthy();
    expect(within(eco).queryByRole("checkbox", { name: "Apply Add Footprint R1" })).toBeNull();
  });

  it("3c. C2: a preview made stale by another change is rejected on Apply and nothing is applied", async () => {
    await createFromHome();
    await placeResistor();
    calls.length = 0;
    fireEvent.click(toolbar().getByRole("button", { name: "Update PCB" }));
    const eco = await screen.findByRole("dialog", { name: "Update PCB: review changes" });
    const previewed = proj!.project.revision;
    proj!.project.revision += 1; // a terminal agent moved the project on while the dialog was open
    fireEvent.click(within(eco).getByRole("button", { name: "Apply changes" }));
    await waitFor(() => expect(executed()).toEqual(["Batch"]));
    expect(execCalls()[0].args.expected_revision).toBe(previewed);
    const dlg = await screen.findByRole("dialog", { name: "Update PCB report" });
    expect(within(dlg).getByRole("alert").textContent).toContain("StaleRevision");
    expect(Object.keys(proj!.project.pcb.footprints)).toHaveLength(0);
  });

  it("4. ERC and DRC run from the toolbar and show in Check reports", async () => {
    await createFromHome();
    pickMenu("View", /Show check reports/);
    fireEvent.click(toolbar().getByRole("button", { name: "Run ERC" }));
    await waitFor(() => expect(ran("run_check")).toHaveLength(1));
    expect(toolbar().queryByRole("button", { name: "Run DRC" })).toBeNull(); // DRC belongs to the PCB view
    showDoc("PCB");
    pickMenu("View", /Show check reports/); // the PCB has its own dock layout
    await waitFor(() => expect((toolbar().getByRole("button", { name: "Run DRC" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(toolbar().getByRole("button", { name: "Run DRC" }));
    await waitFor(() => expect(ran("run_check").map((c) => c.args.check)).toEqual(["erc", "drc"]));
    await screen.findByText(/DRC · revision/);
    expect(screen.getAllByText(/No errors in implemented checks/).length).toBeGreaterThan(0);
  });

  it("5a. the export dialog refuses to run until the board has an outline, and says so", async () => {
    await createFromHome();
    showDoc("PCB");
    fireEvent.click(toolbar().getByRole("button", { name: "Export manufacturing files" }));
    const dlg = await screen.findByRole("dialog", { name: "Export manufacturing files" });
    expect(within(dlg).getByRole("alert").textContent).toContain("no outline");
    expect((within(dlg).getByRole("button", { name: "Export" }) as HTMLButtonElement).disabled).toBe(true);
    expect(ran("export_manufacturing")).toHaveLength(0);
  });

  it("5b. with an outline the dialog exports and shows the DRAFT manifest, never 'ready'", async () => {
    proj = blank("Outlined", true);
    render(<App />);
    fireEvent.click((await screen.findAllByText("Outlined"))[0]);
    await screen.findByRole("img", { name: "Schematic canvas" });
    showDoc("PCB");
    fireEvent.click(toolbar().getByRole("button", { name: "Export manufacturing files" }));
    const dlg = await screen.findByRole("dialog", { name: "Export manufacturing files" });
    fireEvent.click(within(dlg).getByRole("button", { name: "Export" }));
    await within(dlg).findByText(/DRAFT — not for fabrication/);
    expect(within(dlg).getByText(/board\.gtl/)).toBeTruthy();
    expect(dlg.textContent).not.toMatch(/is manufacturing-ready|ready for fabrication|release candidate/i);
    expect(ran("export_manufacturing")).toHaveLength(1);
    const notice = within(screen.getByRole("region", { name: "Export saved" }));
    expect(notice.getByText("/home/me/Outlined-gerbers-rev1")).toBeTruthy();
    expect(notice.getByRole("button", { name: "Open folder" })).toBeTruthy();
  });

  it("5c. a refused export says why in the dialog and shows no confirmation", async () => {
    proj = blank("Refused", true);
    exportRefused = "Export refused: ERC 2 error(s).";
    render(<App />);
    fireEvent.click((await screen.findAllByText("Refused"))[0]);
    await screen.findByRole("img", { name: "Schematic canvas" });
    showDoc("PCB");
    fireEvent.click(toolbar().getByRole("button", { name: "Export manufacturing files" }));
    const dlg = await screen.findByRole("dialog", { name: "Export manufacturing files" });
    fireEvent.click(within(dlg).getByRole("button", { name: "Export" }));
    expect((await within(dlg).findByRole("alert")).textContent).toContain("ERC 2 error(s)");
    expect(screen.queryByRole("region", { name: "Export saved" })).toBeNull();
  });

  it("6. File menu: Save asks the engine, Close returns Home, the project reopens from Recent", async () => {
    await createFromHome("Persist");
    await placeResistor();
    calls.length = 0;
    fireEvent.click(menubar().getByRole("button", { name: "File" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /^Save(?! as)/ }));
    await waitFor(() => expect(ran("current_project")).toHaveLength(1));
    fireEvent.click(menubar().getByRole("button", { name: "File" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Close project" }));
    await screen.findByRole("heading", { name: "Recent projects" });
    fireEvent.click((await screen.findAllByText("Persist"))[0]);
    await screen.findByRole("img", { name: "Schematic canvas" });
    expect(ran("open_project").at(-1)!.args).toEqual({ path: "/p/demo.eak", take_over_lock: false });
    expect(Object.keys(proj!.project.schematic.symbols)).toHaveLength(1); // unchanged after reopen
  });

  it("1b. Project Home creates in <parent>/<name> and cancelling the dialog changes nothing", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "New Project" }));
    fireEvent.change(await screen.findByLabelText("Name"), { target: { value: "Board A" } });
    expect((screen.getByRole("button", { name: "Create" }) as HTMLButtonElement).disabled).toBe(true); // no parent chosen yet
    fireEvent.click(screen.getByRole("button", { name: "Choose parent folder…" }));
    await screen.findByDisplayValue("/p");
    expect(screen.getByText("/p/Board A")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    await screen.findByRole("img", { name: "Schematic canvas" });
    expect(ran("create_project").at(-1)!.args).toEqual({ path: "/p/Board A", name: "Board A" });
  });

  it("1c. Project Home takes a typed parent folder when the native chooser is not used (F6)", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "New Project" }));
    fireEvent.change(await screen.findByLabelText("Name"), { target: { value: "Board B" } });
    fireEvent.change(screen.getByLabelText("Parent folder"), { target: { value: "/work/boards" } });
    expect(screen.getByText("/work/boards/Board B")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    await screen.findByRole("img", { name: "Schematic canvas" });
    expect(ran("create_project").at(-1)!.args).toEqual({ path: "/work/boards/Board B", name: "Board B" });
  });

  it("7. a failed replace that drops the old project returns to Project Home, not a stale workspace", async () => {
    await createFromHome("Doomed");
    failOpen = true;
    pickMenu("File", /^Open project/);
    const dlg = await screen.findByRole("dialog", { name: "Open project" });
    fireEvent.change(within(dlg).getByLabelText(/Project folder/), { target: { value: "/p/locked.eak" } });
    fireEvent.click(within(dlg).getByRole("button", { name: "Open" }));
    await screen.findByRole("heading", { name: "Recent projects" });
  });
});
