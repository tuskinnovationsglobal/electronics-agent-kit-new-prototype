// Agent activity (ADR-0053): the timeline of what the project recorded, read through
// `activity_timeline` (crates/eak-harness/src/activity.rs). The engine journal gives committed
// revisions, proposals/journal.jsonl gives proposal events, weft/journal.jsonl gives WEFT
// messages and evidence/ gives saved check reports. Nothing here is invented: every row is one
// recorded item. Pure helpers for grouping by agent and for the ERC/DRC change across a revision.

import { commandLabel } from "../api";

/** Must match `activity::Item` in crates/eak-harness/src/activity.rs. */
export interface ActivityItem {
  ts_ms: number;
  source: "revision" | "proposal" | "weft" | "approval" | "check";
  actor: string;
  kind: string;
  summary: string;
  revision_before: number | null;
  revision_after: number | null;
  op_id: string | null;
  proposal_id: string | null;
  task_id: string | null;
  objects: string[];
  errors: number | null;
  warnings: number | null;
}

const KIND_LABEL: Record<string, string> = {
  agent_registered: "Joined",
  task_status: "Task status",
  delegate: "Task handed over",
  context_share: "Shared context",
  review_request: "Review request",
  review_verdict: "Review answer",
  run_started: "Working",
  tool_call: "Tool",
  approval_requested: "Asked for approval",
  approval_used: "Did what was approved",
  deleted_of_others: "Deleted another agent's work",
};

/** What a row is, in words: a command name, a check name, or a recorded event. */
export function kindLabel(it: Pick<ActivityItem, "source" | "kind">): string {
  if (it.source === "revision") return commandLabel(it.kind);
  if (it.source === "check") return it.kind;
  const text = KIND_LABEL[it.kind] ?? it.kind.replace(/_/g, " ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** "agent:layout@s1" → "layout (session s1)"; a person's own edits are "You". */
export function actorName(actor: string): string {
  const m = /^agent:([^@]+)@(.+)$/.exec(actor);
  if (m) return `${m[1]} (session ${m[2]})`;
  if (actor.startsWith("human")) return "You";
  if (actor === "engineer") return "You (engineer, in agent messages)";
  if (actor === "system") return "EAK checks";
  return actor || "unknown";
}

/** One group per actor, in order of each actor's first item; items keep timeline order. */
export function groupByActor(items: ActivityItem[]): { actor: string; items: ActivityItem[] }[] {
  const out = new Map<string, ActivityItem[]>();
  for (const it of items) out.set(it.actor, [...(out.get(it.actor) ?? []), it]);
  return [...out].map(([actor, xs]) => ({ actor, items: xs }));
}

/** The saved report of `check` for `revision`, if one was run there. */
function reportAt(items: ActivityItem[], check: string, revision: number | null): ActivityItem | undefined {
  if (revision === null) return undefined;
  return [...items].reverse().find((i) => i.source === "check" && i.kind.toUpperCase() === check && i.revision_after === revision);
}

/**
 * ERC and DRC errors before and after a revision, from the reports saved for those two revisions.
 * A side with no saved report is "not run", never zero.
 */
export function checkDeltas(items: ActivityItem[], it: ActivityItem): { check: string; text: string }[] {
  if (it.source !== "revision") return [];
  return ["ERC", "DRC"].flatMap((check) => {
    const before = reportAt(items, check, it.revision_before);
    const after = reportAt(items, check, it.revision_after);
    if (!before && !after) return [];
    const side = (r?: ActivityItem) => (r ? `${r.errors} error(s)` : "not run");
    return [{ check, text: `${check}: ${side(before)} → ${side(after)}` }];
  });
}

/** The newest committed revision row, the only one Edit › Undo takes back. */
export function latestRevision(items: ActivityItem[], current: number): ActivityItem | null {
  const revs = items.filter((i) => i.source === "revision" && i.revision_after === current);
  return revs.length ? revs[revs.length - 1] : null;
}

/** The first changed part (schematic symbol) or footprint of a revision, to show on the canvas. */
export function firstChanged(it: ActivityItem): { editor: "schematic" | "pcb"; id: string } | null {
  for (const o of it.objects) {
    const [path, key] = [o.slice(0, o.lastIndexOf(":")), o.slice(o.lastIndexOf(":") + 1)];
    if (!key) continue;
    if (path === "schematic.symbols") return { editor: "schematic", id: key };
    if (path === "pcb.footprints") return { editor: "pcb", id: key };
  }
  return null;
}

/** One flagged conflict among open proposals (`weft::conflicts`, ADR-0053). */
export interface WeftConflict {
  kind: "stale" | "overlap";
  proposals: string[];
  objects?: string[];
  base_revision?: number;
  current_revision?: number;
  resolve: string;
}

/** A review request an agent routed to the engineer, not answered yet (`weft::engineer_queue`). */
export interface EngineerRequest {
  seq: number;
  proposal_id: string;
  from: string;
  body: string;
  title: string;
  base_revision: number;
}

/** What a conflict is, in one line. */
export function conflictText(c: WeftConflict): string {
  if (c.kind === "stale") return `Stale: made at revision ${c.base_revision}, the project is at revision ${c.current_revision}.`;
  return `Overlap: both change ${(c.objects ?? []).join(", ") || "the same objects"}.`;
}
