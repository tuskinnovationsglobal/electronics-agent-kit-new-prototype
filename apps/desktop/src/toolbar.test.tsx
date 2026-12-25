// Main toolbar and per-tab viewport persistence.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IPC_COMMANDS } from "./api";
import { App } from "./App";
import { pickMenu, shellCmd, showDoc } from "./shell.test-data";
import { fixture } from "./fixture.test-data";
import { bind } from "./settings/keymap";
import type { Action } from "./actions/types";
import { forgetViewports, loadViewport, sanitizeViewBox, saveViewport } from "./shell/viewState";
import type { CommandResponse } from "./types";

describe("viewport store", () => {
  it("rejects malformed viewports and round-trips a good one", () => {
    expect(sanitizeViewBox({ x: 1, y: 2, w: 0, h: 3 })).toBeNull();
    expect(sanitizeViewBox({ x: "a" })).toBeNull();
    forgetViewports();
    localStorage.clear();
    saveViewport("sch:x", { x: 1, y: 2, w: 3, h: 4 });
    expect(loadViewport("sch:x")).toEqual({ x: 1, y: 2, w: 3, h: 4 });
    forgetViewports();
    localStorage.setItem("eak.viewport.sch:y", "garbage");
    expect(loadViewport("sch:y")).toBeNull();
  });
});

let revision: number;
let executed: unknown[];
let calls: string[];
const resp = (): CommandResponse => ({ op_id: "o", command: "x", class: "reversible_local", accepted: true, revision_before: revision, revision_after: revision + 1, created: [], affected: [], warnings: [], error: null, validation_note: "" });
beforeEach(() => {
  localStorage.clear();
  forgetViewports();
  revision = 7;
  executed = [];
  calls = [];
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, unknown>;
    calls.push(cmd);
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown ${cmd}`);
    switch (cmd) {
      case "recent_projects":
        return [{ path: "/p.eak", project_id: "prj_1", name: "Fixture board", revision: 7, last_opened_ms: 1 }];
      case "open_project":
      case "current_project":
        return fixture(revision);
      case "events_since":
        return [];
      case "execute_command":
        executed.push(args.command);
        revision += 1;
        return resp();
      case "undo":
        revision += 1;
        return resp();
      case "simulation_status":
        return { ngspice: { available: false, path: null, version: null, message: "ngspice is not installed or not on PATH." }, revision, nets: [], elements: [], skipped: [] };
      case "manufacturing_preview":
        throw new Error("no preview in this test");
      case "library_components":
      case "model_providers":
        return [];
      default:
        { const h = shellCmd(cmd, null); if (h.handled) return h.value; { const h = shellCmd(cmd, null); if (h.handled) return h.value; throw new Error(`unmocked ${cmd}`); } }
    }
  });
});
afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
});

async function open() {
  render(<App />);
  fireEvent.click((await screen.findAllByText("Fixture board"))[0]);
  await screen.findByRole("img", { name: "Schematic canvas" });
  // The canvas appears before the workspace's startup IPC chain (events_since, then current_project, then
  // setSnapshot) has settled; a click in that window could race that update (CI flake on zoom and
  // grid). Drain the pending mocked-IPC promises inside act so every test starts from a settled app.
  await act(() => new Promise<void>((r) => setTimeout(r, 0)));
}
const tb = () => within(screen.getByRole("toolbar", { name: "Main toolbar" }));
const viewBox = () => screen.getByRole("img", { name: "Schematic canvas" }).getAttribute("viewBox");

describe("main toolbar", () => {
  it("slice E1: no permanently disabled placeholder is left on the toolbar; state-dependent controls say why", async () => {
    await open();
    for (const name of ["Save as", "Junction", "Grid"]) expect(tb().queryByRole("button", { name }), name).toBeNull();
    for (const b of tb().getAllByRole("button") as HTMLButtonElement[]) if (b.disabled) expect(b.title, b.getAttribute("aria-label") ?? "").not.toMatch(/not implemented/i);
    // selection-dependent controls explain themselves too
    expect((tb().getByRole("button", { name: "Rotate selection" }) as HTMLButtonElement).title).toContain("Select a part first");
  });

  it("slice A2: the grid placeholder is gone; the View group holds the active editor's grid, unit and snap combos", async () => {
    await open();
    expect(tb().queryByRole("button", { name: "Grid" })).toBeNull();
    const view = within(tb().getByRole("group", { name: "View" }));
    expect(view.getByRole("group", { name: "Schematic grid" })).toBeTruthy();
    fireEvent.change(view.getByLabelText("Unit"), { target: { value: "mil" } });
    expect((view.getByLabelText("Grid spacing") as HTMLSelectElement).value).toBe("1.27");
    expect([...(view.getByLabelText("Grid spacing") as HTMLSelectElement).options].map((o) => o.text)).toEqual(["10 mil", "25 mil", "50 mil", "100 mil"]);
    expect(JSON.parse(localStorage.getItem("eak.grid.schematic")!)).toMatchObject({ unit: "mil", spacingMm: 1.27 });
    expect(screen.getByRole("status").textContent).toContain("Grid 50 mil");
    // the PCB keeps its own grid
    showDoc("PCB");
    await waitFor(() => expect(within(tb().getByRole("group", { name: "View" })).getByRole("group", { name: "PCB grid" })).toBeTruthy());
    expect((within(tb().getByRole("group", { name: "View" })).getByLabelText("Unit") as HTMLSelectElement).value).toBe("mm");
    // every toolbar button carries an EAK icon
    for (const b of tb().getAllByRole("button").filter((x) => x.classList.contains("tb-btn"))) expect(b.querySelector("svg[data-icon]"), b.getAttribute("aria-label") ?? "").not.toBeNull();
  });

  it("slice A2: View > Toolbar labels shows text beside the icons and is remembered", async () => {
    await open();
    expect(tb().getByRole("button", { name: "Undo" }).textContent).toBe("");
    fireEvent.click(within(screen.getByRole("navigation", { name: "Application menu" })).getByRole("button", { name: "View" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Toolbar labels" }));
    await waitFor(() => expect(tb().getByRole("button", { name: "Undo" }).textContent).toBe("Undo"));
    expect(localStorage.getItem("eak.toolbar.labels")).toBe("1");
  });

  it("actions that live in the menus only still act: engine command, IPC call or UI state", async () => {
    await open();
    for (const name of ["Save", "Zoom in", "Design rules"]) expect(tb().queryByRole("button", { name }), name).toBeNull();
    showDoc("PCB"); // Auto-route is in the PCB's Route menu
    pickMenu("Route", "Auto-route all nets");
    await waitFor(() => expect(executed).toEqual([{ type: "AutoRoute", nets: null }]));
    showDoc("Sheet 1");
    calls.length = 0;
    pickMenu("File", /^Save \(/);
    await waitFor(() => expect(calls).toContain("current_project"));
    expect(screen.getByRole("status").textContent).toContain("already written");
    const before = viewBox();
    pickMenu("View", /^Zoom in/);
    await waitFor(() => expect(viewBox()).not.toBe(before));
    fireEvent.click(tb().getByRole("button", { name: "Fit to view" }));
    await waitFor(() => expect(viewBox()).toBe(before));
  });

  it("Move tool arms the active editor's move tool; Rotate and Delete act on the selection through typed commands", async () => {
    await open();
    // The editor registers its tool handler in an effect; a key pressed before that arms nothing.
    // The key is idempotent, so retry it until the editor reports the tool as armed.
    await waitFor(() => {
      fireEvent.keyDown(window, { key: "6" });
      expect(screen.getByRole("region", { name: "Schematic view" }).getAttribute("data-tool")).toBe("move");
    });
    // The part list is the design manager's Components tab (Phase 1 A3).
    fireEvent.click(screen.getByRole("tab", { name: "Components" }));
    fireEvent.click(screen.getByRole("button", { name: /R1 330/ }));
    fireEvent.click(tb().getByRole("button", { name: "Rotate selection" }));
    await waitFor(() => expect(executed).toEqual([{ type: "RotateSymbol", symbol_id: "sym_r1", rotation: "R90" }]));
    // Delete's state comes from the editor's published operations, one render after the engine is idle.
    await waitFor(() => expect((tb().getByRole("button", { name: "Rotate selection" }) as HTMLButtonElement).disabled).toBe(false));
    // One delete policy (S22): no prompt; the delete is one undo step.
    const confirm = vi.spyOn(window, "confirm");
    pickMenu("Edit", /^Delete selection/);
    await waitFor(() => expect(executed[1]).toEqual({ type: "DeleteSymbol", symbol_id: "sym_r1" }));
    expect(confirm).not.toHaveBeenCalled();
  });
});

describe("per-tab viewport", () => {
  it("a closed tab reopens at its last zoom, not at fit", async () => {
    await open();
    const fitted = viewBox();
    pickMenu("View", /^Zoom in/);
    await waitFor(() => expect(viewBox()).not.toBe(fitted));
    const zoomed = viewBox();
    fireEvent.click(screen.getByRole("button", { name: "Close Sheet 1" }));
    await waitFor(() => expect(screen.queryByRole("img", { name: "Schematic canvas" })).toBeNull());
    fireEvent.click(within(screen.getByRole("navigation", { name: "Application menu" })).getByRole("button", { name: "Project" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Open sheet Sheet 1" }));
    await screen.findByRole("img", { name: "Schematic canvas" });
    expect(viewBox()).toBe(zoomed);
  });
});

describe("keyboard scope (evaluator C4)", () => {
  it("C4: in split view a keypress acts only in the active editor; clicking the other editor hands it the keyboard", async () => {
    await open();
    const armed = (view: string) => screen.getByRole("region", { name: view }).getAttribute("data-tool");
    await waitFor(() => {
      fireEvent.keyDown(window, { key: "3" }); // schematic: Wire, PCB: Move
      expect(armed("Schematic view")).toBe("wire");
    });
    expect(armed("PCB view")).toBe("select");
    fireEvent.pointerDown(screen.getByRole("region", { name: "PCB view" }));
    await waitFor(() => {
      fireEvent.keyDown(window, { key: "6" }); // PCB: Delete, schematic: Move
      expect(armed("PCB view")).toBe("delete");
    });
    expect(armed("Schematic view")).toBe("wire"); // untouched
  });
});

describe("design rules entry point", () => {
  it("Design > Design rules opens the dialog", async () => {
    await open();
    pickMenu("Design", /^Design rules/);
    expect(await screen.findByRole("dialog", { name: "Design rules" })).toBeTruthy();
  });

  it("F8 (audit S9): Ctrl+Z with Design rules open does not undo behind the modal dialog; closed, it does", async () => {
    await open();
    pickMenu("Design", /^Design rules/);
    const dialog = await screen.findByRole("dialog", { name: "Design rules" });
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    const bottomShown = () => screen.queryByRole("region", { name: "Bottom panel" }) !== null;
    const shownBefore = bottomShown();
    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    fireEvent.keyDown(window, { key: "j", ctrlKey: true });
    await act(() => new Promise<void>((r) => setTimeout(r, 0)));
    expect(calls).not.toContain("undo");
    expect(bottomShown()).toBe(shownBefore);
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Design rules" })).toBeNull());
    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    await waitFor(() => expect(calls).toContain("undo"));
  });
});

describe("tooltips follow the key map (F8, audit S24)", () => {
  it("rebinding Bottom panel and Side panel changes the dock and rail tooltips", async () => {
    await open();
    fireEvent.click(screen.getByRole("button", { name: "Messages" }));
    const project = () => within(screen.getByRole("navigation", { name: "Activity bar" })).getByRole("button", { name: "Project" });
    const hide = () => screen.getByRole("button", { name: "Hide bottom panel" });
    expect(hide().title).toBe("Hide panel (Ctrl+J)");
    expect(project().title).toContain("(Ctrl+B)");
    act(() => {
      expect(bind([], { id: "toggle-bottom", label: "Bottom panel" } as Action, "Mod+Alt+J")).toBeNull();
      expect(bind([], { id: "toggle-side", label: "Side panel" } as Action, "Mod+Alt+E")).toBeNull();
    });
    expect(hide().title).toBe("Hide panel (Ctrl+Alt+J)");
    expect(project().title).toContain("(Ctrl+Alt+E)");
  });
});

// @ts-expect-error node types are not installed for the frontend project
const { readFileSync } = await import("node:fs");
const css: string = readFileSync("src/styles.css", "utf8");
describe("desktop layout fixes (E2E defects F1-F3)", () => {
  const rule = (sel: string) => css.split("\n").find((l: string) => l.startsWith(`${sel} {`)) ?? "";

  it("Simulation > Run simulation opens the Simulation panel", async () => {
    await open();
    pickMenu("Simulation", /^Run simulation/);
    expect((await screen.findByRole("tab", { name: "Simulation" })).getAttribute("aria-selected")).toBe("true");
    await screen.findByRole("button", { name: "Run simulation" });
  });

  it("split view: rows are bounded so the PCB view cannot paint over the bottom panel", () => {
    for (const sel of [".main", ".views"]) expect(rule(sel)).toContain("grid-template-rows: minmax(0, 1fr)");
    expect(rule(".views")).toContain("overflow: hidden");
    expect(rule(".view")).toContain("overflow: hidden");
    expect(rule(".view")).toContain("minmax(0, 1fr)");
    expect(rule(".center")).toContain("overflow: hidden");
  });

  it("Manufacturing panel content scrolls inside the side panel", async () => {
    await open();
    pickMenu("View", /^Show Manufacturing/);
    const mfg = await screen.findByRole("region", { name: "Manufacturing prep" });
    expect(mfg.closest(".side-scroll")).not.toBeNull();
    expect(rule(".side-scroll")).toMatch(/overflow: auto/);
    expect(rule(".side-scroll")).toContain("min-height: 0");
  });
});
