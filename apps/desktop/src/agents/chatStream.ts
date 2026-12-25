// The answer being streamed: a pure reduction of the `eak://chat-event` events.
import type { ChatEventKind, OrchestratedTask, TimelineEntry } from "./chatTypes";

export interface StreamingState {
  active: boolean;
  text: string;
  thinking: string;
  timeline: TimelineEntry[];
  tasks: OrchestratedTask[];
  domain: string | null;
}

export const IDLE: StreamingState = { active: false, text: "", thinking: "", timeline: [], tasks: [], domain: null };
/** A message was sent and nothing came back yet. */
export const WAITING: StreamingState = { ...IDLE, active: true };

const mapTool = (timeline: TimelineEntry[], id: string, change: Partial<Extract<TimelineEntry, { kind: "tool" }>>): TimelineEntry[] =>
  timeline.map((e) => (e.kind === "tool" && e.id === id ? { ...e, ...change } : e));

export function reduceStream(s: StreamingState, k: ChatEventKind): StreamingState {
  switch (k.type) {
    case "run_started":
      return { ...WAITING, tasks: k.tasks, domain: k.domain };
    case "task_updated":
      return { ...s, tasks: s.tasks.some((t) => t.id === k.task.id) ? s.tasks.map((t) => (t.id === k.task.id ? k.task : t)) : [...s.tasks, k.task] };
    case "text_delta": {
      const last = s.timeline[s.timeline.length - 1];
      const timeline: TimelineEntry[] =
        last?.kind === "text" ? [...s.timeline.slice(0, -1), { kind: "text", text: last.text + k.text }] : [...s.timeline, { kind: "text", text: k.text }];
      return { ...s, text: s.text + k.text, timeline };
    }
    case "thinking_delta":
      return { ...s, thinking: s.thinking + k.text };
    case "tool_call_started":
      return { ...s, timeline: [...s.timeline, { kind: "tool", id: k.id, name: k.name, status: "running" }] };
    case "tool_call_input":
      return s.timeline.some((e) => e.kind === "tool" && e.id === k.call_id)
        ? { ...s, timeline: mapTool(s.timeline, k.call_id, { inputPreview: k.input_preview }) }
        : { ...s, timeline: [...s.timeline, { kind: "tool", id: k.call_id, name: k.name, inputPreview: k.input_preview, status: "running" }] };
    case "tool_call_output":
      return { ...s, timeline: mapTool(s.timeline, k.call_id, { summary: k.summary, status: k.is_error ? "error" : "done" }) };
    case "tool_executed":
      return { ...s, timeline: mapTool(s.timeline, k.call_id, { status: k.is_error ? "error" : "done" }) };
    case "run_completed":
    case "run_failed":
    case "run_cancelled":
      return { ...s, active: false };
    default:
      return s;
  }
}
