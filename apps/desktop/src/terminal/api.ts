// Typed client for the terminal workspace IPC (src-tauri/src/terminal.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { TERMINAL_IPC } from "../api";

type Cmd = (typeof TERMINAL_IPC)[number];
const call = <T>(cmd: Cmd, args?: Record<string, unknown>) => invoke<T>(cmd, args);

export type SessionState = "running" | "idle" | "waiting_for_input" | "blocked" | "completed" | "failed" | "ended";
export interface Status {
  state: SessionState;
  source: "process" | "integration" | "heuristic";
  detail: string;
  foreground: string | null;
  agent: string | null;
  exit_code: number | null;
}
export interface SessionInfo {
  id: number;
  name: string;
  space: number;
  tab: number;
  spec: { program: { kind: "shell"; path: string | null } | { kind: "command"; argv: string[] }; cwd: string; project: string | null };
  pid: number | null;
  status: Status;
  output_seq: number;
}
export interface Space { id: number; name: string; root: string; project_id: string | null }
export interface Tab { id: number; space: number; name: string | null; direction: "row" | "column"; panes: number[] }
export interface Overview { spaces: Space[]; tabs: Tab[]; sessions: SessionInfo[]; focused: number | null; layout_seq: number; /** Windows build number; absent or null on other systems. */ windows_build?: number | null }
export interface CreateOptions { space?: number; name?: string; cwd?: string; shell?: string; command?: string[]; env?: [string, string][]; /** Typed, then Enter, once the new shell shows its prompt. */ run?: string; split_of?: number; direction?: "row" | "column"; cols?: number; rows?: number }
/** Must match `Launcher` in src-tauri/src/terminal.rs. `path` is null when it is not installed. */
export interface Launcher { name: string; label: string; command: string; path: string | null; agent_name: string; install: string | null }
export interface OutputEvent { id: number; data: string; seq: number }

export const term = {
  overview: () => call<Overview>("terminal_overview"),
  shells: () => call<string[]>("terminal_shells"),
  launchers: () => call<Launcher[]>("terminal_launchers"),
  rename: (id: number, name: string) => call<void>("terminal_rename", { id, name }),
  run: (id: number, command: string) => call<number>("terminal_run", { id, command }),
  spaceCreate: (name: string, root: string) => call<Space>("terminal_space_create", { name, root }),
  spaceRename: (id: number, name: string) => call<void>("terminal_space_rename", { id, name }),
  spaceClose: (id: number) => call<void>("terminal_space_close", { id }),
  moveTab: (tab: number, index: number) => call<void>("terminal_move_tab", { tab, index }),
  tabRename: (tab: number, name: string) => call<void>("terminal_tab_rename", { tab, name }),
  setContext: (dir: string | null, project: string | null, projectId: string | null) =>
    call<void>("terminal_set_context", { dir, project, project_id: projectId }),
  create: (opts: CreateOptions) => call<SessionInfo>("terminal_create", { opts }),
  write: (id: number, data: string) => call<void>("terminal_write", { id, data }),
  resize: (id: number, cols: number, rows: number) => call<void>("terminal_resize", { id, cols, rows }),
  scrollback: (id: number) => call<{ data: string; seq: number }>("terminal_scrollback", { id }),
  restart: (id: number) => call<SessionInfo>("terminal_restart", { id }),
  close: (id: number) => call<void>("terminal_close", { id }),
  focus: (id: number) => call<void>("terminal_focus", { id }),
  onOutput: (f: (e: OutputEvent) => void): Promise<UnlistenFn> => listen<OutputEvent>("terminal-output", (e) => f(e.payload)),
};

export const STATE_LABEL: Record<SessionState, string> = {
  running: "Running",
  idle: "Idle",
  waiting_for_input: "Waiting for input",
  blocked: "Blocked",
  completed: "Completed",
  failed: "Failed",
  ended: "Ended (restart to run again)",
};

/** "Waiting for input (heuristic)": the source is shown unless it is a process fact. */
export function describeStatus(s: Status): string {
  const base = STATE_LABEL[s.state];
  const code = s.exit_code !== null && (s.state === "completed" || s.state === "failed") ? ` · exit ${s.exit_code}` : "";
  const src = s.source === "process" ? "" : ` (${s.source})`;
  return `${base}${code}${src}`;
}
