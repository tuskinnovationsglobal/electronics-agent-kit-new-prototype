import { pickMenu, shellCmd } from "./shell.test-data";
// End-to-end UI flow against a mocked Tauri IPC: verifies command names and argument
// shapes the Rust layer expects, and that the UI re-renders engine state only.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// The native folder dialog is an OS window: the test stands in for the user's choice.
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => "/p") }));
import { IPC_COMMANDS } from "./api";
import { App } from "./App";
import { ercResult, fixture } from "./fixture.test-data";
import { domainReport } from "./domain.test-data";
import type { CommandResponse } from "./types";

type Call = { cmd: string; args: Record<string, unknown> };
let calls: Call[];
let revision: number;

const response = (command: string, accepted: boolean): CommandResponse => ({
  op_id: "op_1",
  command,
  class: "reversible_local",
  accepted,
  revision_before: revision,
  revision_after: accepted ? revision + 1 : revision,
  created: [],
  affected: [],
  warnings: [],
  error: accepted ? null : { code: "StaleRevision", message: { expected: 1, actual: 2 } },
  validation_note: "command accepted is not engineering validation; run ERC/DRC for evidence",
});

let closed = false;
beforeEach(() => {
  // The dock layout, including each dock's tab, is persisted per workspace (Phase 1 A3): start
  // every test from the defaults (bottom dock closed) rather than the last test's layout.
  localStorage.clear();
  calls = [];
  closed = false;
  revision = 7;
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args });
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown command ${cmd}`);
    switch (cmd) {
      case "recent_projects":
        return [{ path: "/projects/fixture.eak", project_id: "prj_1", name: "Fixture board", revision: 7, last_opened_ms: 1 }];
      case "open_project":
      case "create_project":
        closed = false;
        return fixture(revision);
      case "current_project":
        if (closed) throw new Error("no project is open");
        return fixture(revision);
      case "events_since":
        return args.seq === 0
          ? [{ seq: 1, op_id: "-", kind: "project_opened", actor: "system", summary: "opened at revision 7", revision: 7, timestamp_ms: 1 }]
          : [];
      case "undo": {
        const ok = args.expected_revision === revision;
        const r = response("Undo", ok);
        if (ok) revision += 1;
        return r;
      }
      case "execute_command":
        return response(String((args.command as { type: string }).type), false);
      case "sync_preview":
        return { revision, changes: [{ path: ["pcb", "footprints"], key: "fp_new", before: null, after: { id: "fp_new", symbol_id: "sym_r9", component_id: "R_0603", refdes: "R9", pad_nets: {} } }], warnings: [] };
      case "domain_classification":
        return domainReport(revision);
      case "run_check":
        return ercResult(revision);
      case "close_project":
      case "close_project_by_id":
        closed = true;
        return null;
      default:
        { const h = shellCmd(cmd, null); if (h.handled) return h.value; throw new Error(`unexpected ${cmd}`); }
    }
  });
});

afterEach(() => {
  cleanup();
  clearMocks();
});

async function openFromRecent() {
  render(<App />);
  fireEvent.click((await screen.findAllByText("Fixture board"))[0]);
  await screen.findByRole("img", { name: "Schematic canvas" });
  // The canvas appears at commit, but Workspace attaches its global key listener in a passive
  // effect and reads the event log after that: let both settle.
  await act(() => new Promise<void>((r) => setTimeout(r, 0)));
}

describe("desktop shell flow", () => {
  it("lists recent projects and opens one into the workspace", async () => {
    await openFromRecent();
    expect(calls.find((c) => c.cmd === "open_project")!.args).toEqual({
      path: "/projects/fixture.eak",
      take_over_lock: false,
    });
    fireEvent.click(screen.getByRole("button", { name: "Messages" }));
    expect(await screen.findByText(/opened at revision 7/)).toBeTruthy();
    expect(screen.getByText("revision 7")).toBeTruthy();
  });

  it("tells the terminals which project is open before the Terminal workspace was ever shown", async () => {
    await openFromRecent();
    const { dir, project } = fixture(7);
    const told = calls.filter((c) => c.cmd === "terminal_set_context").at(-1);
    expect(told?.args).toEqual({ dir: dir ?? null, project: project.name, project_id: project.id });
  });

  it("creates a project with the typed path and name", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "New Project" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "New" } });
    // The parent folder comes from the (mocked) native folder dialog here; typing it is test 1c of flow.test.tsx.
    fireEvent.click(screen.getByRole("button", { name: /Choose parent folder/ }));
    await screen.findByDisplayValue("/p");
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    await screen.findByRole("img", { name: "PCB canvas" });
    expect(calls.find((c) => c.cmd === "create_project")!.args).toEqual({ path: "/p/New", name: "New" });
  });

  it("undo sends the rendered revision and the view refreshes from the engine", async () => {
    await openFromRecent();
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    await screen.findByText("revision 8");
    expect(calls.find((c) => c.cmd === "undo")!.args).toEqual({ expected_revision: 7 });
    expect(screen.getByRole("status").textContent).toContain("Undo → revision 8");
  });

  it("palette commands go to execute_command and rejections are shown", async () => {
    await openFromRecent();
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input = await screen.findByRole("textbox", { name: "Search commands" });
    fireEvent.change(input, { target: { value: "Update PCB" } });
    fireEvent.keyDown(input, { key: "Enter" });
    // Update PCB opens the engine's read-only preview (slice C2); Apply sends one Batch.
    fireEvent.click(await screen.findByRole("button", { name: "Apply changes" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("rejected"));
    expect(calls.find((c) => c.cmd === "sync_preview")!.args).toEqual({ expected_revision: 7 });
    expect(calls.find((c) => c.cmd === "execute_command")!.args).toEqual({
      expected_revision: 7,
      command: { type: "Batch", commands: [{ type: "SyncSchematicToPcb" }], label: "Update PCB from schematic" },
    });
  });

  it("runs ERC and shows findings in Messages", async () => {
    await openFromRecent();
    fireEvent.click(screen.getByRole("button", { name: "Run ERC" }));
    expect(await screen.findByText(/D1 pin 1 \(K\) is unconnected/)).toBeTruthy();
    expect(screen.getByRole("region", { name: "Messages" })).toBeTruthy();
    expect(calls.find((c) => c.cmd === "run_check")!.args).toEqual({ check: "erc" });
  });

  it("close returns to Project Home", async () => {
    await openFromRecent();
    pickMenu("File", "Close project");
    await screen.findByRole("heading", { name: "Recent projects" });
  });
});
