// Application shell (product vision §1): the navigation rail and the workspace hosts.
//
// The rail (shell/ActivityBar.tsx) has five places: Project, Library, Agents, Terminal and
// Settings. The EDA workspace draws it from its live dock state; beside Home and the registered
// top-level workspaces (Agents and Terminal, shell/registry.ts) the shell draws the same rail,
// where Project returns to the open project, or to Home while none is open. Every workspace that
// has been opened stays mounted while another is shown, so switching never kills a terminal
// process or loses EDA editor state.
import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import { matches, SHORTCUTS } from "./design/shortcuts";
import { applyTheme, loadTheme, type Theme } from "./design/theme";
import { useApprovals } from "./agents/approvals";
import { ApprovalsBar, ApprovalsDialog } from "./agents/ApprovalsDialog";
import "./agents/approvals.css";
import { onEnd } from "./agents/signIn";
import { ModelSettings, type ConnectStart } from "./ModelSettings";
import type { HomeTarget } from "./home/homeFacts";
import { ProjectHome, saveSession } from "./ProjectHome";
import { SettingsDialog } from "./settings/SettingsDialog";
import { ActivityBar, AGENTS_AREA, type ShellArea } from "./shell/ActivityBar";
import { ExportNotice } from "./shell/ExportNotice";
import { Tour } from "./shell/onboarding/Tour";
import { listWorkspaces, useRegistryVersion, type WorkspaceContext } from "./shell/registry";
import { modalOpen } from "./shell/viewState";
import "./shell/workspaces";
import { term } from "./terminal/api";
import type { OpenProject, Snapshot } from "./types";
import { Workspace } from "./Workspace";

const TERMINAL_AREA = "terminal";

export function App() {
  const [opened, setOpenedState] = useState<Snapshot | null>(null);
  // Where a project opened from Home lands first (a Needs attention item, Continue); used once.
  const [landing, setLanding] = useState<HomeTarget | null>(null);
  const setOpened = (s: Snapshot | null, to?: HomeTarget) => {
    setLanding(to ?? null);
    setOpenedState(s);
  };
  // The introduction tour (slice S1) runs only when asked for from Help: in Home, or as a corner
  // panel over the workspace.
  const [tour, setTour] = useState<null | "home" | "floating">(null);
  const closeTour = () => setTour(null);
  /** Model settings: closed, or what it opens on. */
  const [settings, setSettings] = useState<{ start?: ConnectStart } | null>(null);
  // Settings opened beside Home, Agents or Terminal; the EDA workspace opens its own (with the hotkeys).
  const [prefs, setPrefs] = useState(false);
  const [theme, setTheme] = useState<Theme>(loadTheme);
  // "eda" (the project workspace, or Home while nothing is open), "home", or a registered app id.
  const [current, setCurrent] = useState("eda");
  const [visited, setVisited] = useState<ReadonlySet<string>>(new Set());
  const [projects, setProjects] = useState<OpenProject[]>([]);
  /** Counts the Library entry's clicks in the shell's rail; the workspace opens the library on each. */
  const [libraryRequest, setLibraryRequest] = useState(0);
  /** The open project's revision as the editors show it; `opened` stays the snapshot of opening. */
  const [live, setLive] = useState<{ id: string; revision: number } | null>(null);
  const onRevision = useCallback((id: string, revision: number) => setLive({ id, revision }), []);
  // Agents wait for a person whatever workspace is shown (ADR-0131).
  const approvals = useApprovals(opened?.project.id ?? null, live?.revision ?? null);
  const [approving, setApproving] = useState(false);
  useRegistryVersion();
  const apps = listWorkspaces("app");
  const active = current === "home" || apps.some((a) => a.id === current) ? current : "eda";
  const homeShown = active === "home" || (!opened && active === "eda");
  const creator = apps.find((a) => a.onNew);
  useEffect(() => {
    applyTheme(theme);
  }, [theme]);
  const toggleTheme = () => setTheme((t) => (t === "dark" ? "light" : "dark"));

  const refreshProjects = useCallback(
    () =>
      api
        .openProjects()
        .then((p) => setProjects(Array.isArray(p) ? p : []))
        .catch(() => setProjects([])),
    [],
  );
  useEffect(() => {
    void refreshProjects();
  }, [opened?.project.id, refreshProjects]);

  // The backend binds terminal spaces on the project folder to this project, so their sessions export
  // EAK_PROJECT_DIR / EAK_PROJECT_ID (docs/AGENT_HARNESS.md). Told here and not by the Terminal
  // workspace: an agent may start sessions over the terminal API before that was ever shown.
  const [pDir, pName, pId] = [opened?.dir ?? null, opened?.project.name ?? null, opened?.project.id ?? null];
  useEffect(() => {
    void (async () => term.setContext(pDir, pName, pId))().catch(() => {});
  }, [pDir, pName, pId]);

  // Remember which projects are open so Project Home can offer to reopen them next time.
  useEffect(() => {
    const dirs = projects.map((p) => p.dir).filter((d): d is string => !!d);
    if (dirs.length > 0) saveSession(dirs);
  }, [projects]);

  const show = (id: string) => {
    setCurrent(id);
    if (id !== "eda" && id !== "home") setVisited((v) => new Set(v).add(id));
  };
  // An agent's install or sign-in that ended well in the Terminal workspace leads back to the agents;
  // a person who went elsewhere meanwhile, or whose terminal shows an error, stays there.
  useEffect(
    () =>
      onEnd((p) => {
        if (p.kind === "provider" || p.phase === "failed") return;
        setVisited((v) => new Set(v).add(AGENTS_AREA));
        setCurrent((c) => (c === TERMINAL_AREA ? AGENTS_AREA : c));
      }),
    [],
  );
  // After a project closes the engine may still hold another one: go back to it, else to Home.
  const onClosed = async () => {
    try {
      setOpened(await api.currentProject());
    } catch {
      setOpened(null);
    }
  };
  // Opening a project from Home shows it in the EDA workspace.
  const openedFromHome = (s: Snapshot, to?: HomeTarget) => {
    setOpened(s, to);
    setCurrent("eda");
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (creator && !modalOpen() && matches(e, SHORTCUTS.newTerminalSpace)) {
        e.preventDefault();
        creator.onNew?.();
        show(creator.id);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const ctx = (isActive: boolean): WorkspaceContext => ({
    projectId: opened?.project.id ?? null,
    projectName: opened?.project.name ?? null,
    projectDir: opened?.dir ?? null,
    revision: opened && live?.id === opened.project.id ? live.revision : (opened?.project.revision ?? null),
    openProjects: projects,
    active: isActive,
    openModelSettings: () => setSettings({}),
    showWorkspace: show,
  });

  const appAreas: ShellArea[] = apps.map((a) => ({ id: a.id, label: a.navLabel ?? a.label, icon: a.icon, title: a.title ?? a.label, shortcut: a.shortcut, current: active === a.id, waiting: a.id === AGENTS_AREA ? approvals.pending.length : 0, run: () => show(a.id) }));
  const rail = (
    <ActivityBar
      project={{ title: opened ? `Project: ${opened.project.name}` : "Project Home", current: homeShown && !opened, run: () => show("eda") }}
      library={{
        unavailable: opened ? undefined : "Open or create a project first",
        run: () => {
          show("eda");
          setLibraryRequest((n) => n + 1);
        },
      }}
      apps={appAreas}
      settings={{ current: prefs, run: () => setPrefs(true) }}
    />
  );

  return (
    <div className="app">
      <div className="ws-host" hidden={active !== "eda" || !opened}>
        {opened && (
          <Workspace
            key={opened.project.id}
            initial={opened}
            visible={active === "eda"}
            onClosed={onClosed}
            onOpened={setOpened}
            landing={landing}
            onTour={() => setTour("floating")}
            onSettings={(start) => setSettings({ start })}
            theme={theme}
            onTheme={toggleTheme}
            projects={projects}
            onProjectsChanged={() => void refreshProjects()}
            onHome={() => show("home")}
            apps={appAreas}
            libraryRequest={libraryRequest}
            onRevision={onRevision}
          />
        )}
      </div>
      {(!opened || active === "home") && (
        <div className="ws-host rail-host" hidden={!homeShown}>
          {rail}
          <div className="rail-content">
            <ProjectHome
              onOpened={openedFromHome}
              active={homeShown}
              tourOpen={tour !== null}
              onTourClose={closeTour}
              onTour={() => setTour("home")}
            />
          </div>
        </div>
      )}
      {apps
        .filter((a) => a.id === active || visited.has(a.id))
        .map((a) => (
          <div key={a.id} className="ws-host rail-host" hidden={active !== a.id}>
            {rail}
            <div className="rail-content">{a.render(ctx(active === a.id))}</div>
          </div>
        ))}
      {tour === "floating" && opened && active === "eda" && <Tour floating onClose={closeTour} />}
      {!approving && <ApprovalsBar pending={approvals.pending} onOpen={() => setApproving(true)} />}
      {approving && <ApprovalsDialog approvals={approvals} onClose={() => setApproving(false)} />}
      {prefs && <SettingsDialog actions={null} theme={theme} onTheme={toggleTheme} onModel={(start) => (setPrefs(false), setSettings({ start }))} onTerminal={() => (setPrefs(false), show(TERMINAL_AREA))} onClose={() => setPrefs(false)} />}
      {settings && <ModelSettings start={settings.start} onClose={() => setSettings(null)} />}
      <ExportNotice />
    </div>
  );
}
