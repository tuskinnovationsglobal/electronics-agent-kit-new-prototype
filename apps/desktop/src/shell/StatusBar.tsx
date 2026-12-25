// The one status row: the active editor's canvas readout, layer and grid, the DRC count, the agent
// task, the selection and the latest message (role="status", so assistive tech announces command
// results), and the two buttons that show the docks that start closed.
import type { ReactNode } from "react";
import { tip } from "../design/shortcuts";
import { useActionKey } from "../settings/keymap";
import type { CheckResult } from "../types";

interface Props {
  /** The active editor's canvas readout (CanvasStrip); absent outside the editors. */
  strip?: ReactNode;
  revision: number;
  /** Active copper layer; null unless the PCB editor is the active document. */
  layer: string | null;
  /** Grid of the active editor ("1.27 mm", "25 mil (snap off)"); null outside the editors. */
  grid: string | null;
  drc: CheckResult | undefined;
  selection: string | null;
  /** Revision + agent task phase, the same text the Terminal workspace shows (ADR-0036). */
  task?: { text: string; title: string };
  busy: boolean;
  message: string | null;
  /** Problems listed in Messages, and the toggles of the bottom and right docks. */
  problems: number;
  messagesOpen: boolean;
  onMessages: () => void;
  /** Name of the right dock's tab, shown on its button. */
  rightLabel: string;
  rightOpen: boolean;
  onRight: () => void;
}

export function drcText(drc: CheckResult | undefined, revision: number): string {
  if (!drc) return "DRC not run";
  const r = drc.report;
  return `DRC ${r.errors} err · ${r.warnings} warn${r.revision !== revision ? " (stale)" : ""}`;
}

export function StatusBar({ strip, revision, layer, grid, drc, selection, task, busy, message, problems, messagesOpen, onMessages, rightLabel, rightOpen, onRight }: Props) {
  const bottomKey = useActionKey("toggle-bottom");
  const rightKey = useActionKey("toggle-right");
  const stale = drc && drc.report.revision !== revision;
  const sev = drc ? (drc.report.errors > 0 ? "bad" : stale ? "warn" : "") : "";
  return (
    <footer className="status" role="status">
      {strip}
      {layer && <span className="item">Layer {layer}</span>}
      {grid && <span className="item">Grid {grid}</span>}
      <span className={`item ${sev}`}>{drcText(drc, revision)}</span>
      {task && (
        <span className="item" data-testid="agent-task" title={task.title}>
          {task.text}
        </span>
      )}
      {selection && <span className="item">{selection}</span>}
      <span className="item grow msg" title={message ?? undefined}>
        {busy ? "Working…" : message}
      </span>
      <button type="button" className="status-btn" aria-pressed={messagesOpen} title={tip(messagesOpen ? "Hide the bottom panel" : "Show the messages: problems and the log", bottomKey)} onClick={onMessages}>
        Messages{problems > 0 ? ` (${problems})` : ""}
      </button>
      <button type="button" className="status-btn" aria-pressed={rightOpen} title={tip(rightOpen ? "Hide the right panel" : "Show the right panel", rightKey)} onClick={onRight}>
        {rightLabel}
      </button>
    </footer>
  );
}
