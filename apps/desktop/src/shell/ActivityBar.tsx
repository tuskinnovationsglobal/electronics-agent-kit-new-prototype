// Left navigation rail, the same five places wherever the user is: Project (the left dock beside
// the editors), Library, the top-level workspaces (Agents, Terminal) and Settings. The EDA
// workspace and the app shell (Home, Agents, Terminal) both draw it; every other view is in the
// menu bar and the document tabs. An entry that cannot act right now is disabled and says why.
import type { ReactNode } from "react";
import { tip } from "../design/shortcuts";
import { useActionKey } from "../settings/keymap";
import { Icons } from "./icons";

export type SideView = "overview" | "project" | "requirements" | "design" | "domain" | "manufacturing" | "assets";

/** The left dock's views; its header picks one, and View › Show … lists them all. */
export const SIDE_VIEWS: { id: SideView; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "project", label: "Explorer" },
  { id: "requirements", label: "Requirements" },
  { id: "design", label: "Design manager" },
  { id: "domain", label: "Domain" },
  { id: "manufacturing", label: "Manufacturing" },
  { id: "assets", label: "Assets" },
];

/** A rail entry: what it runs, whether it is what is shown now, or why it cannot act. */
export interface RailEntry {
  run: () => void;
  current?: boolean;
  /** Tooltip text; the entry's name when absent. */
  title?: string;
  unavailable?: string;
}

/** A top-level workspace of the app shell (Agents, Terminal). */
export interface ShellArea extends RailEntry {
  id: string;
  label: string;
  icon: ReactNode;
  shortcut?: string;
  /** Requests of agents that wait for the person's approval; shown as a count. */
  waiting?: number;
}

/** Registry id of the Agents workspace (workspaces/agents.workspace.tsx). */
export const AGENTS_AREA = "agents";

interface Props {
  project: RailEntry;
  library: RailEntry;
  apps?: ShellArea[];
  settings: RailEntry;
}

function RailButton({ id, label, icon, shortcut, current = false, title, unavailable, waiting = 0, run }: ShellArea) {
  return (
    <button
      type="button"
      className={current ? "ab on" : "ab"}
      data-nav={id}
      aria-label={label}
      aria-pressed={current}
      title={unavailable ? `${label}: ${unavailable}` : tip(title ?? label, shortcut)}
      disabled={!!unavailable}
      onClick={run}
    >
      {icon}
      {waiting > 0 && (
        <span className="ab-count" title={`${waiting} waiting for your approval`}>
          {waiting}
        </span>
      )}
    </button>
  );
}

export function ActivityBar({ project, library, apps = [], settings }: Props) {
  const sideKey = useActionKey("toggle-side");
  const settingsKey = useActionKey("preferences");
  return (
    <nav className="activity-bar nav-rail" aria-label="Activity bar">
      <RailButton id="project" label="Project" icon={Icons.project} shortcut={sideKey} {...project} />
      <RailButton id="library" label="Library" icon={Icons.parts} title="Library: parts, symbols and footprints" {...library} />
      {apps.map((a) => (
        <RailButton key={a.id} {...a} />
      ))}
      <span className="spacer" />
      <RailButton id="settings" label="Settings" icon={Icons.settings} shortcut={settingsKey} title="Settings: hotkeys, canvas colours, grid defaults, theme and models" {...settings} />
    </nav>
  );
}
