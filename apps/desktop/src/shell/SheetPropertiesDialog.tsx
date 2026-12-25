// Sheet properties (ADR-0084): paper size, orientation and title block of one schematic sheet.
// Apply sends one command, or one Batch when both the size and the title block change; the canvas
// and the exported documents draw the same border and title block from the engine.
import { useState } from "react";
import { batch } from "./inspectorModel";
import { CUSTOM, PAPER, sheetCommands, sheetForm, TITLE_FIELDS, type SheetForm } from "./sheetProperties";
import type { Command, Sheet } from "../types";

interface Props {
  sheet: Sheet;
  busy: boolean;
  /** Run the command; resolves to `false` when it was refused or could not run (busy). */
  apply: (c: Command) => Promise<boolean | void>;
  onClose: () => void;
}

export function SheetPropertiesDialog({ sheet, busy, apply, onClose }: Props) {
  const [form, setForm] = useState<SheetForm>(() => sheetForm(sheet));
  const [error, setError] = useState<string | null>(null);
  const set = (patch: Partial<SheetForm>) => setForm((f) => ({ ...f, ...patch }));
  const go = async () => {
    const cmd = batch(sheetCommands(sheet, form), `Sheet properties of ${sheet.name}`);
    if (!cmd) return onClose();
    setError(null);
    try {
      if ((await apply(cmd)) === false) return setError("Not applied: the engine refused it or another command was running. The status bar says why.");
      onClose();
    } catch (e) {
      setError(String(e));
    }
  };
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Sheet properties" onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.key === "Escape" && onClose()}>
        <div className="modal-head">
          <h2>Sheet properties: {sheet.name}</h2>
          <button type="button" onClick={onClose}>Close</button>
        </div>
        {error && <p role="alert" className="error">{error}</p>}
        <label>
          Size{" "}
          <select aria-label="Sheet size" value={form.paper} onChange={(e) => set({ paper: e.target.value })}>
            {PAPER.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
            {sheetForm(sheet).paper === CUSTOM && <option value={CUSTOM}>{`Custom (${sheet.width / 1e6} × ${sheet.height / 1e6} mm)`}</option>}
          </select>
        </label>
        <label>
          Orientation{" "}
          <select aria-label="Sheet orientation" value={form.landscape ? "landscape" : "portrait"} onChange={(e) => set({ landscape: e.target.value === "landscape" })}>
            <option value="landscape">Landscape</option>
            <option value="portrait">Portrait</option>
          </select>
        </label>
        {TITLE_FIELDS.map((f) => (
          <label key={f.key}>
            {f.name} <input aria-label={f.name} value={form[f.key]} placeholder={f.hint} title={f.hint} onChange={(e) => set({ [f.key]: e.target.value })} />
          </label>
        ))}
        <p className="muted hint">Nothing on the sheet moves when its size changes. Parts left outside the page are named in the status bar.</p>
        <div className="modal-actions">
          <button type="button" className="primary" disabled={busy} title={busy ? "Another command is running; wait for it to finish" : "Apply the size and title block"} onClick={() => void go()}>
            Apply
          </button>
        </div>
      </div>
    </div>
  );
}
