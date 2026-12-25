// Sheet properties (ADR-0084): the form's commands, the dialog, and the sheet tab's context menu.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { fixture } from "../fixture.test-data";
import type { Command, Sheet } from "../types";
import { DocTabs } from "./DocTabs";
import { SheetPropertiesDialog } from "./SheetPropertiesDialog";
import { sheetCommands, sheetForm, STANDARD_FORMAT } from "./sheetProperties";

afterEach(cleanup);

const sheet = (): Sheet => ({ ...fixture().project.schematic.sheets.sht_1, format: STANDARD_FORMAT });

describe("sheet properties", () => {
  it("an unchanged form sends nothing; size and orientation are one SetSheetSize", () => {
    const s = sheet();
    const form = sheetForm(s);
    expect(form).toMatchObject({ paper: "A4", landscape: true, title: "", author: "" });
    expect(sheetCommands(s, form)).toEqual([]);
    expect(sheetCommands(s, { ...form, paper: "A3", landscape: false })).toEqual([{ type: "SetSheetSize", sheet_id: "sht_1", width: 297_000_000, height: 420_000_000 }]);
    expect(sheetForm({ ...s, width: 279_400_000, height: 215_900_000 }).paper).toBe("Letter");
    const odd = { ...s, width: 300_000_000 };
    expect(sheetForm(odd).paper).toBe("custom");
    expect(sheetCommands(odd, sheetForm(odd))).toEqual([]);
  });

  it("typed fields become fixed text, emptied ones go back to the project's own value", () => {
    const s = sheet();
    const [c] = sheetCommands(s, { ...sheetForm(s), title: "Power stage", author: "Design team" });
    if (c.type !== "SetSheetFormat" || !c.format) throw new Error("a format was expected");
    expect(c.format.title_block[0]).toEqual({ label: "Title", value: { source: "text", text: "Power stage" } });
    expect(c.format.title_block.at(-1)).toEqual({ label: "Author", value: { source: "text", text: "Design team" } });
    const named = { ...s, format: c.format };
    expect(sheetForm(named)).toMatchObject({ title: "Power stage", author: "Design team" });
    expect(sheetCommands(named, { ...sheetForm(named), title: "", author: "" })).toEqual([{ type: "SetSheetFormat", sheet_id: "sht_1", format: STANDARD_FORMAT }]);
  });

  it("the dialog applies one Batch and closes; a refusal keeps it open", async () => {
    const sent: Command[] = [];
    let ok = false;
    const onClose = vi.fn();
    const apply = async (c: Command) => {
      sent.push(c);
      return ok;
    };
    render(<SheetPropertiesDialog sheet={sheet()} busy={false} apply={apply} onClose={onClose} />);
    fireEvent.change(screen.getByLabelText("Sheet size"), { target: { value: "A3" } });
    fireEvent.change(screen.getByLabelText("Date"), { target: { value: "2026-01-31" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    ok = true;
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const last = sent[1] as Extract<Command, { type: "Batch" }>;
    expect(last.commands.map((c) => c.type)).toEqual(["SetSheetSize", "SetSheetFormat"]);
  });

  it("opens from a sheet tab's context menu, not from the board's", () => {
    const open = vi.fn();
    const docs = [
      { id: "sch:sht_1", kind: "schematic" as const, title: "Sheet 1", ref: "sht_1" },
      { id: "pcb:prj_1", kind: "pcb" as const, title: "PCB", ref: "prj_1" },
    ];
    render(<DocTabs docs={docs} active="sch:sht_1" marker={() => null} onSelect={() => {}} onClose={() => {}} onCloseAll={() => {}} split={false} onSplit={() => {}} onSheetProperties={open} />);
    fireEvent.contextMenu(screen.getByRole("tab", { name: "PCB" }));
    expect(screen.queryByRole("menu")).toBeNull();
    fireEvent.contextMenu(screen.getByRole("tab", { name: "Sheet 1" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Sheet properties…" }));
    expect(open).toHaveBeenCalledWith("sht_1");
  });
});
