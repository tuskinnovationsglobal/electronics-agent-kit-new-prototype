// @vitest-environment jsdom
// The export helper and its confirmation (ADR-0120): saved, cancelled or failed, and nothing in
// between. File names, filters, the remembered folder and the write itself are on the Rust side and
// tested there (src-tauri/src/export_save.rs).
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api";
import { ExportNotice } from "./ExportNotice";
import { dismissSaved, saveExport, type Saved } from "./exportSave";

const saved = (over: Partial<Saved<null>> = {}): Saved<null> => ({ id: 7, path: "C:\\Users\\me\\प्रोजेक्ट\\Demo-schematic.pdf", is_folder: false, can_open: true, files: 1, record_dir: null, note: null, result: null, ...over });
let calls: { cmd: string; args: unknown }[];
let answer: () => unknown;

beforeEach(() => {
  calls = [];
  answer = () => saved();
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    return answer();
  });
});
afterEach(() => {
  cleanup();
  clearMocks();
  dismissSaved();
  vi.useRealTimers();
});

const notice = () => screen.queryByRole("region", { name: "Export saved" });

describe("saveExport", () => {
  it("shows the full path and opens by number, never by path", async () => {
    render(<ExportNotice />);
    expect(notice()).toBeNull();
    await act(async () => void (await api.exportViewImage(new Uint8Array([137, 80]))));
    expect(screen.getByRole("status").textContent).toContain("C:\\Users\\me\\प्रोजेक्ट\\Demo-schematic.pdf");
    fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    fireEvent.click(screen.getByRole("button", { name: "Open file" }));
    await waitFor(() => expect(calls.filter((c) => c.cmd === "export_open").map((c) => c.args)).toEqual([{ id: 7, what: "folder" }, { id: 7, what: "file" }]));
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(notice()).toBeNull();
  });

  it("cancelling changes nothing: no message, and the last confirmation stays", async () => {
    render(<ExportNotice />);
    expect(await saveExport(async () => null)).toBeNull();
    expect(notice()).toBeNull();
    await act(async () => void (await saveExport(async () => saved())));
    await act(async () => void (await saveExport(async () => null)));
    expect(notice()).not.toBeNull();
  });

  it("a failure is passed on and leaves no old confirmation beside it", async () => {
    render(<ExportNotice />);
    await act(async () => void (await saveExport(async () => saved())));
    await act(async () => {
      await expect(saveExport(() => Promise.reject("Not saved: C:\\x.pdf: the disk is full."))).rejects.toContain("C:\\x.pdf");
    });
    expect(notice()).toBeNull();
  });

  it("a folder has no Open file, shows its note, and says when it cannot be opened", async () => {
    render(<ExportNotice />);
    await act(async () => void (await saveExport(async () => saved({ is_folder: true, can_open: false, files: 12, note: "The check reports were not recorded: the project changed" }))));
    expect(screen.getByRole("status").textContent).toContain("Saved 12 files");
    expect(screen.getByRole("status").textContent).toContain("were not recorded");
    expect(screen.queryByRole("button", { name: "Open file" })).toBeNull();
    answer = () => {
      throw "it is no longer there";
    };
    fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no longer there");
  });

  it("goes away by itself, but not under the pointer", async () => {
    vi.useFakeTimers();
    render(<ExportNotice />);
    await act(async () => void (await saveExport(async () => saved())));
    fireEvent.mouseEnter(notice()!);
    act(() => void vi.advanceTimersByTime(60_000));
    expect(notice()).not.toBeNull();
    fireEvent.mouseLeave(notice()!);
    act(() => void vi.advanceTimersByTime(20_000));
    expect(notice()).toBeNull();
  });
});

// The rule itself: Rust commands that save an export are called only through the helper, and none
// is given a destination.
it("no export command is called around the helper or takes a path", () => {
  const src = readFileSync(resolve(process.cwd(), "src/api.ts"), "utf8");
  const commands = ["export_manufacturing", "export_bom", "export_documents", "export_findings", "export_view_image", "user_library_export", "fabricator_prepare", "sync_preview_export", "proposal_export"];
  for (const c of commands) {
    const line = src.split("\n").find((l) => l.includes(`("${c}"`)) ?? "";
    expect(line, c).toMatch(new RegExp(`save<[A-Za-z]+>\\("${c}"`));
    expect(line, c).not.toMatch(/path|folder|dir/i);
  }
});
