// Project workspace: toolbar, schematic + PCB views with cross-probing, Engineering
// Monitor, activity log, status bar and command palette. State shown here is always the
// latest engine snapshot; edits are engine calls carrying the rendered revision.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api, commandLabel, describeError } from "./api";
import { useRealtimeDrc } from "./realtimeDrc";
import { DomainPanel } from "./DomainPanel";
import { RequirementsPanel } from "./RequirementsPanel";
import { ManufacturingPanel as FabricatorPrepPanel } from "./ManufacturingPanel";
import { CommandPalette } from "./CommandPalette";
import type { EditCtx } from "./EditContext";
import { PcbView } from "./PcbView";
import { SchematicView } from "./SchematicView";
import { formatShortcut } from "./design/shortcuts";
import { actionForKey, contextMenuFor, keysOf, menusFor, paletteFor, runAction, toolbarFor, visibleIn } from "./actions/registry";
import { workspaceActions } from "./actions/sets";
import { quickOpenItems } from "./actions/quickOpen";
import { usePowerPorts } from "./settings/powerPorts";
import { editorKeys } from "./actions/editorKeys";
import { APP_VERSION } from "./version";
import { useEscape } from "./shell/useEscape";
import { docContext, type Action, type DocContext } from "./actions/types";
import type { Theme } from "./design/theme";
import { ActivityBar, SIDE_VIEWS, type ShellArea, type SideView } from "./shell/ActivityBar";
import { BottomPanel, type BottomTab } from "./shell/BottomPanel";
import { ManufacturingPanel } from "./shell/panels";
import { ProjectOverview } from "./shell/ProjectOverview";
import { LibraryDock } from "./shell/LibraryDock";
import { netInfo, netShort } from "./pcbNet";
import { requestPcbReveal, usePcbSelection } from "./pcbProbe";
import { StatusBar } from "./shell/StatusBar";
import { ExportDialog } from "./shell/ExportDialog";
import { BomExportDialog, DocumentExportDialog } from "./shell/OutputDialogs";
import { ReleaseCheckDialog } from "./shell/ReleaseCheckDialog";
import { ProposalReviewDialog } from "./shell/ProposalReviewDialog";
import { ActivityDialog } from "./shell/ActivityDialog";
import { ProjectStatusDialog } from "./shell/ProjectStatusDialog";
import { journeyStages, type StageId } from "./shell/journey";
import { MessagesPanel } from "./shell/MessagesPanel";
import { collectProblems, uncheckedChecks, type Problem } from "./shell/problems";
import { outputRevisions } from "./shell/assetsModel";
import { RulesDialog } from "./shell/RulesDialog";
import { AnnotateDialog } from "./shell/AnnotateDialog";
import { SheetPropertiesDialog } from "./shell/SheetPropertiesDialog";
import { NewProjectDialog, OpenProjectDialog } from "./shell/ProjectDialogs";
import { Toolbar } from "./shell/Toolbar";
import { canvasControls, DocIdContext, modalOpen, setActiveEditor, setEditorTool } from "./shell/viewState";
import { LayerManager } from "./shell/LayerManager";
import { useLayerView } from "./layerView";
import { lockProblem } from "./layerLock";
import { statusLayerName } from "./layers";
import type { Focus } from "./pcbFocus";
import { findingKey, probeTarget } from "./EngineeringMonitor";
import type { HomeTarget } from "./home/homeFacts";
import { DocTabs } from "./shell/DocTabs";
import { FileExplorer } from "./shell/FileExplorer";
import { FileViewer } from "./shell/FileViewer";
import { ProjectTabs } from "./shell/ProjectTabs";
import { EcoPreviewDialog } from "./shell/EcoPreviewDialog";
import type { SyncPreview } from "./shell/ecoPreview";
import { SyncReportDialog } from "./shell/SyncReportDialog";
import { buildSyncReport, summarizeSyncReport, type SyncReport } from "./shell/syncReport";
import { useTasks } from "./shell/tasks";
import { fileDocId, type FileEntry } from "./shell/files";
import { listWorkspaces, useRegistryVersion, type WorkspaceContext } from "./shell/registry";
import "./shell/workspaces";
import { availableDocs, closeDoc, fileDocs, loadDocState, openDoc, partDocId, partDocs, remapFileDocs, saveDocState, viewDoc, viewDocId, visibleDocs, type PartDocKind } from "./shell/documents";
import { PartEditor } from "./partEditor/PartEditor";
import { useView3dControls } from "./viewer3d/controls";
import { clampSize, DEFAULT_LAYOUT, LIMITS, useDockLayouts, type DockId, type LayoutWorkspace } from "./shell/layout";
import { CanvasStrip } from "./shell/CanvasStrip";
import { DesignManager } from "./shell/DesignManager";
import { AssetsPanel } from "./shell/AssetsPanel";
import { editorFor, pcbObjects, schematicPick, schematicPlace, schematicTarget, type ManagerTab, type NetRow, type Target } from "./shell/designManagerData";
import { RightDock, rightTabs, shownRightTab, type RightTab } from "./shell/RightDock";
import { Inspector } from "./shell/Inspector";
import { editorContext, selectionSize, useEditorContext } from "./shell/inspectorModel";
import { onPcb, pcbPlace, probeKey, probeName, probeOf, type ProbeTarget } from "./shell/crossProbe";
import { Frozen } from "./shell/Frozen";
import { netRows } from "./tools/schematic/useNetRows";
import { SelectionFilter } from "./shell/SelectionFilter";
import type { Bounds } from "./viewport";
import { MenuBar } from "./shell/MenuBar";
import { Splitter } from "./shell/Splitter";
import { nextRotation } from "./editing";
import { formatLength, GridControls, useGridConfig } from "./grid";
import type { ConnectStart } from "./ModelSettings";
import { SettingsDialog } from "./settings/SettingsDialog";
import { effectiveKeys, useKeymap } from "./settings/keymap";
import { acceptsSnapshot, exactChange, isStale, needsRefetch, onRevisionChange, reconcileSelection, withSavedChecks, type RevisionChange, type Shown } from "./revisionSync";
import { currentTask, taskPhase, taskTitle, useAgentTasks } from "./agentTasks";
import { requestFindPick, useFindReveal } from "./shell/findResults";
import type { FindHit } from "./tools/schematic/find";
import { whenConfirmed } from "./confirm";
import type { Saved } from "./shell/exportSave";
import type { OpenProject, RecentProject, Check, CheckResult, Command, ComponentDef, ConnectivityReport, Finding, CommandResponse, CopperLayer, DomainReport, EngineEvent, ExportResult, Id, LibraryEntry, ReleaseCheck, Snapshot, SyncChange } from "./types";

interface Props {
  initial: Snapshot;
  /** False while another top-level workspace (the terminal) is shown: global shortcuts and editor keys are then off. */
  visible: boolean;
  onClosed: () => void;
  /** A different project was created or opened from inside the workspace. */
  onOpened: (s: Snapshot) => void;
  onSettings: (start?: ConnectStart) => void;
  theme: Theme;
  onTheme: () => void;
  /** Every project open in the window (the engine keeps them all; one is active). */
  projects: OpenProject[];
  onProjectsChanged: () => void;
  /** File › Project Home. */
  onHome: () => void;
  /** The app shell's top-level workspaces (Agents, Terminal) for the navigation rail. */
  apps?: ShellArea[];
  /** Library clicks in the app shell's rail; each new one shows the library here. */
  libraryRequest?: number;
  /** Where to land on opening, when Project Home asked for a place (Continue, Needs attention). Applied once. */
  landing?: HomeTarget | null;
  /** Help › Take the tour. */
  onTour?: () => void;
  /** The revision on screen, on opening and after every change, for the other workspaces. */
  onRevision?: (projectId: string, revision: number) => void;
}


const MAX_EVENTS = 200;

// "Toolbar labels" (View menu): text beside the toolbar icons, remembered across sessions.
const TB_LABELS_KEY = "eak.toolbar.labels";
// Real-time DRC (slice C5): re-run DRC on each new revision, debounced; remembered across sessions.
const RT_DRC_KEY = "eak.drc.realtime";
const readFlag = (key: string): boolean => {
  try {
    return localStorage.getItem(key) === "1";
  } catch {
    return false;
  }
};
const writeFlag = (key: string, on: boolean) => {
  try {
    localStorage.setItem(key, on ? "1" : "0");
  } catch {
    // Storage unavailable: the option still applies for this session.
  }
};

export function Workspace({ initial, visible, onClosed, onOpened, onSettings, theme, onTheme, projects, onProjectsChanged, landing = null, onTour, onHome, apps, libraryRequest = 0, onRevision }: Props) {
  const [dialog, setDialog] = useState<null | "new" | "open" | "export" | "rules" | "bom" | "outputs" | "annotate" | "sheet" | "release" | "proposals" | "activity" | "status">(null);
  /** The sheet the Sheet properties dialog shows; null = the one in the active document. */
  const [propsSheet, setPropsSheet] = useState<string | null>(null);
  // Proposal the activity view asked the review dialog to show first.
  const [reviewId, setReviewId] = useState<string | null>(null);
  const [recent, setRecent] = useState<RecentProject[]>([]);
  const [snapshot, setSnapshot] = useState(initial);
  const [events, setEvents] = useState<EngineEvent[]>([]);
  const lastSeq = useRef(0);
  // What is on screen, and the engine's own account of the last external commit (src-tauri/src/sync.rs).
  const onScreen = useRef<Shown>({ projectId: initial.project.id, revision: initial.project.revision });
  const lastChange = useRef<RevisionChange | null>(null);
  const [results, setResults] = useState<Partial<Record<Check, CheckResult>>>({});
  // The last "evidence recorded" event: a check saves its report without moving the revision.
  const [evidenceSeq, setEvidenceSeq] = useState(0);
  const [selected, setSelected] = useState<Id | null>(null);
  // The net picked in one editor or in a list, highlighted in both (by its engine name). With a part
  // only for a PCB pad: its part and its net.
  const [probeNet, setProbeNet] = useState<string | null>(null);
  const selectPart = (id: Id | null) => {
    setSelected(id);
    if (id) setProbeNet(null);
  };
  const clearShared = () => {
    setSelected(null);
    setProbeNet(null);
  };
  const shareNet = (name: string) => {
    setSelected(null);
    setProbeNet(name);
  };
  const share = (t: ProbeTarget) => {
    if (t.kind === "net") return shareNet(t.name);
    setSelected(t.symbolId);
    setProbeNet(t.net ?? null);
  };
  const [message, setMessage] = useState<string | null>(null);
  const [palette, setPalette] = useState(false);
  const [busy, setBusy] = useState(false);
  const [baseLibrary, setLibrary] = useState<LibraryEntry[]>([]);
  const [exported, setExported] = useState<ExportResult | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);
  const [docState, setDocState] = useState(() => loadDocState(initial));
  // One view at a time by default: Schematic and PCB are separate documents; split is opt-in.
  const [split, setSplit] = useState(false);
  // The sheet used last: Split shows it beside the PCB (not simply the first open sheet).
  const [lastSheet, setLastSheet] = useState<string | null>(null);
  // Symbol/footprint editor documents with a draft the engine does not have yet (D2).
  const [dirtyParts, setDirtyParts] = useState<ReadonlySet<string>>(new Set());
  const markPartDirty = (id: string, dirty: boolean) =>
    setDirtyParts((s) => (s.has(id) === dirty ? s : dirty ? new Set(s).add(id) : new Set([...s].filter((x) => x !== id))));
  // Grid settings of both editors (shared with their snapping) and the toolbar labels option.
  const schGrid = useGridConfig("schematic");
  const pcbGrid = useGridConfig("pcb");
  const [tbLabels, setTbLabels] = useState(() => readFlag(TB_LABELS_KEY));
  const [syncDialog, setSyncDialog] = useState<null | { report: SyncReport | null; error: string | null; revision: number }>(null);
  // ECO review of a pending Update PCB (slice C2): the engine's read-only preview at one revision.
  const [ecoDialog, setEcoDialog] = useState<SyncPreview | null>(null);
  const { tasks, track, clearFinished } = useTasks();
  useRegistryVersion();
  // Registered EDA views (the 3D board viewer) open as document tabs next to the editors (C6).
  const edaViews = listWorkspaces("eda").map((w, i) => ({ ...w, shortcut: w.shortcut ?? (i < 7 ? `Mod+${3 + i}` : undefined) }));
  const view3d = useView3dControls();
  const [help, setHelp] = useState(false);
  const [about, setAbout] = useState(false);
  const [prefs, setPrefs] = useState(false);
  // Menus, tooltips and the palette show the effective keys: re-render when a key is rebound.
  useKeymap();
  const quickKey = effectiveKeys({ id: "quick-open" })[0];
  const [conn, setConn] = useState<ConnectivityReport | null>(null);
  const [focus, setFocus] = useState<Focus | null>(null);
  const [activeFinding, setActiveFinding] = useState<string | null>(null);
  const layerView = useLayerView(initial.project.id);
  const docks = useDockLayouts();
  const [dmTab, setDmTab] = useState<ManagerTab>("pages");
  // Design manager zoom into a schematic sheet, applied once that sheet's canvas is registered.
  const [pendingZoom, setPendingZoom] = useState<{ docId: string; bounds: Bounds } | null>(null);
  const [quickOpen, setQuickOpen] = useState(false);
  const [armPart, setArmPart] = useState<{ id: string; n: number } | null>(null);
  const [status, setStatus] = useState<{ layer: CopperLayer; gridMm: number }>({ layer: "top", gridMm: 0.5 });
  const revision = snapshot.project.revision;
  const [realtimeDrc, setRealtimeDrcState] = useState(() => readFlag(RT_DRC_KEY));
  const setRealtimeDrc = (on: boolean) => {
    writeFlag(RT_DRC_KEY, on);
    setRealtimeDrcState(on);
  };
  const agentTasks = useAgentTasks(snapshot.project.id, revision);
  // Facts the Project status dialog and the Messages tab read (S2, S3): the read-only release check of this
  // revision (re-read when a check result arrives, since checks save their evidence) and whether
  // an output folder exists for this revision (re-read after each export).
  const [release, setRelease] = useState<{ check: ReleaseCheck | null; error: string | null }>({ check: null, error: null });
  const [outputsSeq, setOutputsSeq] = useState(0);
  const [outputsCurrent, setOutputsCurrent] = useState<boolean | null>(null);
  const [activeProblem, setActiveProblem] = useState<string | null>(null);
  // An external commit may delete what is selected; otherwise selection (and camera) survive it.
  useEffect(() => {
    setSelected((s) => reconcileSelection(s, snapshot.project));
  }, [snapshot]);
  onScreen.current = { projectId: snapshot.project.id, revision };
  const shownId = snapshot.project.id;
  useEffect(() => onRevision?.(shownId, revision), [onRevision, shownId, revision]);
  const rank = (k: string) => (k === "schematic" ? 0 : k === "pcb" ? 1 : k === "view" ? 3 : 2);
  // What a view document (3D) gets: the selection and cross-probing, the engine path the editors
  // use, and the PCB layer manager's colours.
  const wsCtx = (active: boolean): WorkspaceContext => ({
    projectId: snapshot.project.id,
    projectName: snapshot.project.name,
    projectDir: snapshot.dir,
    revision,
    openProjects: projects,
    active,
    selected,
    select: selectPart,
    probeTo,
    execute: (c) => edit.execute(c),
    busy,
    layerColour: layerView.colourOf,
    layerHidden: layerView.hidden,
    toggleLayer: layerView.toggle,
  });
  // Built-in parts plus parts imported into this project (e.g. from Distributor), so an imported
  // part can be placed from the part picker.
  // A personal or imported part armed from the Library panel: kept in the Place tool's list so
  // the tool places that part (the backend copies it into the project on placement, F8).
  const [armedEntry, setArmedEntry] = useState<LibraryEntry | null>(null);
  const library = useMemo(() => {
    const known = new Set(baseLibrary.map((l) => l.id));
    const imported = Object.values(snapshot.project.library ?? {})
      .filter((d) => !known.has(d.id))
      .map<LibraryEntry>((d) => ({
        id: d.id,
        name: d.name,
        category: d.category,
        refdes_prefix: d.refdes_prefix,
        default_value: d.default_value,
        pins: d.symbol.pins.map((p) => [p.number, p.name]),
      }));
    const extra = armedEntry && !known.has(armedEntry.id) && !imported.some((l) => l.id === armedEntry.id) ? [armedEntry] : [];
    return [...baseLibrary, ...imported, ...extra];
  }, [baseLibrary, snapshot.project.library, armedEntry]);
  const docs = [...availableDocs(snapshot), ...fileDocs(docState.open), ...partDocs(docState.open, snapshot), ...edaViews.map((w) => viewDoc(w.id, w.label))];
  // Only documents the engine still has stay open (the snapshot is authoritative).
  const liveIds = new Set(docs.map((d) => d.id));
  const openIds = docState.open.filter((id) => liveIds.has(id));
  const activeId = docState.active && liveIds.has(docState.active) ? docState.active : (openIds[0] ?? null);
  const effective = { open: openIds, active: activeId };
  useEffect(() => saveDocState(snapshot.project.id, effective), [snapshot.project.id, openIds.join("|"), activeId]);
  const shown = visibleDocs(effective, docs, split, lastSheet);
  const activeKind = docs.find((d) => d.id === activeId)?.kind;
  useEffect(() => {
    if (activeKind === "schematic") setLastSheet(activeId);
  }, [activeKind, activeId]);
  const sheetsById: Partial<Snapshot["project"]["schematic"]["sheets"]> = snapshot.project.schematic.sheets;
  const dialogSheet = sheetsById[propsSheet ?? docs.find((d) => d.id === activeId)?.ref ?? ""];
  // The workspace whose dock layout is shown (spec UI-01: layout persists per workspace).
  const ctx: DocContext = docContext(activeKind);
  const layout = docks.get(ctx);
  const sideOpen = layout.left.open;
  const bottomOpen = layout.bottom.open;
  const rightOpen = layout.right.open;
  const sideView: SideView = SIDE_VIEWS.some((v) => v.id === layout.left.tab) ? (layout.left.tab as SideView) : "project";
  const bottomTab: BottomTab = layout.bottom.tab;
  // Where a finished check shows: Messages, unless the user is reading Check reports.
  const reportTab: BottomTab = bottomOpen && bottomTab === "findings" ? "findings" : "messages";
  const rightTab = shownRightTab(layout.right.tab, ctx === "pcb");
  const toggler = (dock: DockId) => (f: boolean | ((o: boolean) => boolean)) => docks.patch(ctx, dock, (d) => ({ open: typeof f === "function" ? f(d.open) : f }));
  const setSideOpen = toggler("left");
  const setBottomOpen = toggler("bottom");
  const setRightOpen = toggler("right");
  const setBottomTab = (tab: BottomTab, ws: LayoutWorkspace = ctx) => docks.patch(ws, "bottom", { tab, open: true });
  const showRight = (tab: RightTab, ws: LayoutWorkspace = ctx) => docks.patch(ws, "right", { tab, open: true });
  const resize = (dock: DockId, delta: number) => docks.patch(ctx, dock, (d) => ({ size: clampSize(dock, d.size + delta) }));
  const resetSize = (dock: DockId) => docks.patch(ctx, dock, { size: DEFAULT_LAYOUT[dock].size });
  // Editors listen on window: while this workspace is hidden none may act (a view tab being
  // active leaves no editor active either, since its id is no editor's).
  setActiveEditor(visible ? activeId : "__hidden__");
  const openDocs = openIds.map((id) => docs.find((d) => d.id === id)!);
  // Per-document marker (A-SAVE): the engine writes every accepted command before it returns, so
  // the only "unconfirmed" states are writes blocked (every engine document) or a command in
  // flight (the active document, which issued it). File viewers are not engine documents.
  const docMarker = (d: { id: string; kind: string } | undefined): string | null =>
    !d || d.kind === "file" || d.kind === "view"
      ? null
      : dirtyParts.has(d.id)
        ? "Unsaved changes in this editor; Save writes them to the project"
        : snapshot.blocked
          ? `Writes are blocked: ${snapshot.blocked}`
          : busy && d.id === activeId
            ? "A command is running; it is not written yet"
            : null;
  const [domain, setDomain] = useState<DomainReport | null>(null);
  const [domainError, setDomainError] = useState<string | null>(null);

  const pullEvents = useCallback(async () => {
    const fresh = await api.eventsSince(lastSeq.current);
    if (fresh.length === 0) return fresh;
    lastSeq.current = fresh[fresh.length - 1].seq;
    setEvents((old) => [...old, ...fresh].slice(-MAX_EVENTS));
    const saved = fresh.filter((e) => e.kind === "evidence_recorded");
    if (saved.length > 0) setEvidenceSeq(saved[saved.length - 1].seq);
    return fresh;
  }, []);

  const refresh = useCallback(async () => {
    setSnapshot(await api.currentProject());
    await pullEvents();
  }, [pullEvents]);

  useEffect(() => {
    api
      .libraryComponents()
      .then(setLibrary)
      .catch((e) => setMessage(`Library unavailable: ${String(e)}`));
  }, []);

  useEffect(() => {
    api
      .recentProjects(6)
      .then(setRecent)
      .catch(() => setRecent([]));
  }, [initial.project.id, dialog]);

  // Airwires come from the engine's connectivity analysis (the one DRC-004 uses), per revision.
  useEffect(() => {
    // An external commit that touched neither the schematic nor the PCB cannot change the airwires.
    if (!needsRefetch(lastChange.current, revision, ["schematic", "pcb"])) return;
    let live = true;
    api
      .connectivity()
      .then((r) => live && setConn(r))
      .catch(() => live && setConn(null));
    return () => {
      live = false;
    };
  }, [revision]);

  // The saved reports of this revision are the truth, whoever ran the check (this app, `eak` or
  // an agent); results of this session only add to them.
  useEffect(() => {
    let live = true;
    api
      .savedChecks()
      .then((saved) => live && Array.isArray(saved) && setResults((old) => withSavedChecks(old, saved)))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [snapshot.project.id, revision, evidenceSeq]);

  useEffect(() => {
    let live = true;
    api
      .releaseCheck()
      .then((c) => live && setRelease({ check: c, error: null }))
      .catch((e) => live && setRelease({ check: null, error: String(e).replace(/^Error: /, "") }));
    return () => {
      live = false;
    };
  }, [snapshot.project.id, revision, results, evidenceSeq]);
  useEffect(() => {
    setOutputsCurrent(null);
    if (!snapshot.dir) return;
    let live = true;
    const id = snapshot.project.id;
    api
      .projectFiles(id, "")
      .then(async (root) => (root.some((e) => e.is_dir && e.name === "output") ? outputRevisions(await api.projectFiles(id, "output"), revision).some((r) => r.current) : false))
      .then((current) => live && setOutputsCurrent(current))
      .catch(() => live && setOutputsCurrent(null));
    return () => {
      live = false;
    };
  }, [snapshot.project.id, snapshot.dir, revision, outputsSeq]);

  // Deterministic and local: re-run whenever the design revision changes.
  useEffect(() => {
    if (!needsRefetch(lastChange.current, revision, ["schematic", "library", "requirements", "constraints"])) return;
    let live = true;
    api
      .domainClassification()
      .then((r) => live && (setDomain(r), setDomainError(null)))
      .catch((e) => live && setDomainError(String(e)));
    return () => {
      live = false;
    };
  }, [revision]);

  useEffect(() => {
    pullEvents().catch((e) => setMessage(String(e)));
  }, [pullEvents]);

  // The backend announces every harness commit (docs/AGENT_HARNESS.md, "Live synchronisation"):
  // fetch the new snapshot once, and drop anything older than what is already on screen.
  useEffect(() => {
    let live = true;
    let off: (() => void) | undefined;
    onRevisionChange(async (ev) => {
      if (isStale(ev, onScreen.current)) return;
      const before = onScreen.current;
      try {
        const fresh = await api.currentProject();
        // A local commit may have landed while this was in flight: only a strictly newer snapshot wins.
        if (!live || !acceptsSnapshot({ projectId: fresh.project.id, revision: fresh.project.revision }, onScreen.current)) return;
        lastChange.current = exactChange(ev, before);
        setSnapshot(fresh);
        await pullEvents();
      } catch {
        /* the 1.5 s event poll below catches up */
      }
    })
      .then((un) => (live ? (off = un) : un()))
      .catch(() => undefined);
    return () => {
      live = false;
      off?.();
    };
  }, [pullEvents]);

  // Edits made by terminal agents through the harness endpoint run on this same engine; poll its
  // events and re-render when one moved the project past the revision on screen (ADR-0018).
  useEffect(() => {
    const timer = setInterval(() => {
      // Nothing to show while the window is hidden; the first visible tick catches up.
      if (typeof document !== "undefined" && document.hidden) return;
      pullEvents()
        .then(async (fresh) => {
          if (fresh.some((e) => e.revision !== revision)) setSnapshot(await api.currentProject());
        })
        .catch(() => undefined);
    }, 1500);
    return () => clearInterval(timer);
  }, [pullEvents, revision]);

  const guarded = useCallback(
    async (f: () => Promise<void>) => {
      if (busy) return;
      setBusy(true);
      try {
        await f();
      } catch (e) {
        setMessage(String(e).replace(/^Error: /, ""));
      } finally {
        setBusy(false);
      }
    },
    [busy],
  );

  const submit = (f: () => Promise<CommandResponse>) =>
    guarded(async () => {
      const r = await f();
      setMessage(
        r.accepted
          ? `${commandLabel(r.command)} → revision ${r.revision_after}${r.warnings.length ? ` (${r.warnings.length} warning(s))` : ""}. ${r.validation_note}`
          : `${commandLabel(r.command)} rejected: ${r.error ? describeError(r.error) : "unknown error"}`,
      );
      await refresh();
    });

  // C1: a command that would change a locked PCB layer is not sent (toolbar, inspector, editors).
  const lockRefusal = (commands: Command | Command[]): string | null => {
    for (const c of Array.isArray(commands) ? commands : [commands]) {
      const why = lockProblem(snapshot, layerView.locked, c);
      if (why) return why;
    }
    return null;
  };
  const refuse = (why: string) => {
    setMessage(why);
    return Promise.resolve();
  };
  const execute = (command: Command) => {
    const why = lockRefusal(command);
    return why ? refuse(why) : submit(() => api.execute(revision, command));
  };
  // Chain commands so each one carries the revision the previous one produced; stop at the
  // first rejection (the engine already left the project untouched for it). Resolves to whether
  // every command was accepted (false when refused, locked, busy or failed), so a caller such as
  // New part or Annotate proceeds only on acceptance (S18).
  const executeChecked = async (commands: Command | Command[]): Promise<boolean> => {
    const why = lockRefusal(commands);
    if (why) return refuse(why).then(() => false);
    let ok = false;
    await guarded(async () => {
      let rev = revision;
      let last: CommandResponse | null = null;
      for (const c of Array.isArray(commands) ? commands : [commands]) {
        last = await api.execute(rev, c);
        if (!last.accepted) break;
        rev = last.revision_after;
      }
      ok = !!last?.accepted;
      if (last)
        setMessage(
          last.accepted
            ? `${commandLabel(last.command)} → revision ${last.revision_after}, saved${last.warnings.length ? ` (${last.warnings.join("; ")})` : ""}`
            : `${commandLabel(last.command)} rejected: ${last.error ? describeError(last.error) : "unknown error"}`,
        );
      await refresh();
    });
    return ok;
  };
  const executeAll = (commands: Command | Command[]): Promise<void> => executeChecked(commands).then(() => undefined);
  const edit: EditCtx = { execute: executeAll, busy, library, notify: setMessage };
  // "Update PCB from schematic" (slice C2, ADR-0041): first the engine's read-only preview of what
  // SyncSchematicToPcb would change, reviewed in the ECO dialog. Nothing changes until Apply.
  const syncPcb = () =>
    guarded(async () => {
      await track(
        "Update PCB preview",
        async () => {
          // Gate (ADR-0036): the PCB is synchronised only from a schematic ERC has run on.
          if (results.erc?.report.revision !== revision) {
            const erc = await api.runCheck("erc");
            setResults((old) => ({ ...old, erc }));
          }
          const preview = await api.syncPreview(revision);
          if (preview.changes.length === 0 && preview.warnings.length === 0) {
            const report = buildSyncReport([], snapshot.project.pcb);
            setSyncDialog({ report, error: null, revision });
            setMessage(summarizeSyncReport(report));
            return summarizeSyncReport(report);
          }
          setEcoDialog(preview);
          return `${preview.changes.length} change(s) to review at revision ${preview.revision}`;
        },
        (d) => d,
      );
    });
  // Apply the reviewed preview as one Batch at the previewed revision (a project that moved on
  // since the preview rejects it as stale, spec AG-03): the full sync when every change is
  // checked, otherwise only the checked ones (SyncSchematicToPcbSelected, ADR-0042), so a partial
  // apply is one revision and one undo step. Then a report built from the engine's own journalled
  // change list for that operation, so it cannot disagree with what was applied.
  const applyEco = (preview: SyncPreview, changes: SyncChange[] | null) =>
    guarded(async () => {
      setEcoDialog(null);
      const pid = snapshot.project.id;
      const revision = preview.revision;
      await track(
        "Update PCB",
        async () => {
          const command: Command = changes ? { type: "SyncSchematicToPcbSelected", changes } : { type: "SyncSchematicToPcb" };
          const label = changes ? `Update PCB from schematic (${changes.length} selected change(s))` : "Update PCB from schematic";
          const r = await api.execute(revision, { type: "Batch", commands: [command], label });
          if (!r.accepted) {
            if (r.error?.code === "NothingTo") {
              const report = buildSyncReport([], snapshot.project.pcb);
              setSyncDialog({ report, error: null, revision });
              setMessage(summarizeSyncReport(report));
              return summarizeSyncReport(report);
            }
            const why = `Update PCB rejected: ${r.error ? describeError(r.error) : "unknown error"}`;
            setSyncDialog({ report: null, error: why, revision });
            throw new Error(why);
          }
          const fresh = await api.currentProject();
          setSnapshot(fresh);
          await pullEvents();
          try {
            const report = buildSyncReport(await api.operationChanges(pid, r.op_id), fresh.project.pcb);
            setSyncDialog({ report, error: null, revision: r.revision_after });
            setMessage(summarizeSyncReport(report));
            return summarizeSyncReport(report);
          } catch (e) {
            const why = `Update PCB applied (revision ${r.revision_after}), but the engine's change list could not be read: ${String(e)}`;
            setSyncDialog({ report: null, error: why, revision: r.revision_after });
            setMessage(why);
            return why;
          }
        },
        (d) => d,
      );
    });
  // Reopen a recent project: the backend drops the current one before opening the next, so a
  // failure that leaves no project open returns to Project Home instead of a stale workspace.
  const openRecent = (path: string) =>
    guarded(async () => {
      try {
        onOpened(await api.openProject(path, false));
      } catch (e) {
        setMessage(`Could not open ${path}: ${String(e)}`);
        try {
          await api.currentProject();
        } catch {
          onClosed();
        }
      }
    });
  const exportGerbers = () =>
    guarded(async () => {
      setExportError(null);
      const r = await track("Export manufacturing files", () => api.exportManufacturing(), (x) => `${x.files} files, status ${x.result.manifest.status}, saved to ${x.path}`).catch((e) => {
        setExportError(String(e).replace(/^Error: /, ""));
        // A refusal saves the reports it names: show them under Check reports.
        setEvidenceSeq((n) => n + 1);
        throw e;
      });
      if (!r) return;
      setExported(r.result);
      outputExported(r);
    });
  // Checks and exports run on the engine's current revision. If a terminal agent moved it past
  // the one on screen, re-render so the editor shows exactly what was evaluated.
  const syncTo = async (evaluated: number) => {
    if (evaluated !== revision) await refresh();
    else await pullEvents();
  };
  // D3 BOM and document exports (their dialogs run the export and show the manifest).
  const outputExported = (r: Saved<ExportResult>) => {
    const m = r.result.manifest;
    setOutputsSeq((n) => n + 1);
    setMessage(`Exported ${r.files} file(s) to ${r.path} (${m.status}, revision ${m.revision})`);
    void syncTo(m.revision).catch((e) => setMessage(String(e)));
  };
  const undo = () => submit(() => api.undo(revision));
  const redo = () => submit(() => api.redo(revision));
  // Zone fill is derived from the board at analysis time (the IR stores only the outline), so
  // "refill" recomputes the engine's connectivity (islands, airwires) and re-runs DRC for this
  // revision, and lists the results. It changes no design data.
  const refillZones = () =>
    guarded(async () => {
      const out = await track(
        "Refill zones",
        async () => ({ conn: await api.connectivity(), drc: await api.runCheck("drc") }),
        (r) => `DRC ${r.drc.report.errors} error(s), ${r.drc.report.warnings} warning(s) at revision ${r.drc.report.revision}`,
      );
      setConn(out.conn);
      setResults((old) => ({ ...old, drc: out.drc }));
      setBottomTab(reportTab);
      setMessage(`Zones refilled: connectivity and DRC recomputed for revision ${out.drc.report.revision}`);
    });
  const check = (c: Check) =>
    guarded(async () => {
      const result = await track(`Run ${c.toUpperCase()}`, () => api.runCheck(c), (r) => `${r.report.findings.length} finding(s) at revision ${r.report.revision}`);
      setResults((old) => ({ ...old, [c]: result }));
      setBottomTab(reportTab);
      setMessage(`${result.report.check} ran on revision ${result.report.revision}`);
      await syncTo(result.report.revision);
    });
  // Real-time DRC (C5): after each commit, once edits pause (see realtimeDrc.ts). A result older
  // than the DRC already shown is dropped.
  useRealtimeDrc(
    realtimeDrc,
    revision,
    results.drc?.report.revision,
    () => api.runCheck("drc"),
    (drc) => setResults((old) => (old.drc && old.drc.report.revision > drc.report.revision ? old : { ...old, drc })),
    setMessage,
  );
  // Switch to or close one of the projects open in this window. Closing the active one activates
  // the previous one (or returns to Project Home when none is left).
  const switchTo = (id: string) =>
    guarded(async () => {
      onOpened(await api.switchProject(id));
    });
  const closeProjectTab = (id: string) =>
    guarded(async () => {
      const next = await api.closeProjectById(id);
      if (id !== snapshot.project.id) return onProjectsChanged();
      if (next) onOpened(next);
      else onClosed();
    });
  const close = () => closeProjectTab(snapshot.project.id);
  const acknowledge = () =>
    guarded(async () => {
      setSnapshot(await api.acknowledgeRecovery());
      await pullEvents();
    });

  const selectedSymbol = selected ? snapshot.project.schematic.symbols[selected] : undefined;
  const selLabel = selectedSymbol ? `${selectedSymbol.refdes} (${selectedSymbol.value})` : null;

  // A net highlighted on the PCB, in one line, while the PCB is the active document.
  const pcbSel = usePcbSelection();
  const pcbNet = ctx === "pcb" ? (pcbSel?.net ?? null) : null;
  const pcbNetText = useMemo(() => {
    const n = pcbNet ? netInfo(snapshot, pcbNet, conn && conn.revision === revision ? conn.ratsnest : null) : null;
    return n ? [pcbSel?.pad, netShort(n)].filter(Boolean).join(" · ") : null;
  }, [snapshot, conn, pcbNet, pcbSel?.pad]);
  const pcbCycle = ctx === "pcb" && pcbSel?.cycle ? `${pcbSel.cycle.n} of ${pcbSel.cycle.of} here` : null;
  // A pick on the PCB shows its details: Properties replaces the tab in front, and a closed right
  // panel opens, unless the user closed it with a selection showing (then it stays closed until
  // they open it again).
  const keepRightClosed = useRef(false);
  useEffect(() => {
    if (rightOpen) keepRightClosed.current = false;
  }, [rightOpen]);
  const closeRight = () => {
    keepRightClosed.current = true;
    setRightOpen(false);
  };
  useEffect(() => {
    if (!pcbSel || pcbSel.empty || pcbSel.origin === "external" || keepRightClosed.current) return;
    showRight("properties", "pcb");
  }, [pcbSel?.seq]);

  // "Show <view>" (menus, overview links, the panel's own picker) always shows (E1).
  const showSide = (v: SideView) => docks.patch(ctx, "left", { open: true, tab: v });

  // Net summary from the geometry the engine derived (no model involved).
  const showNet = (name: string) => {
    const pads = snapshot.geometry.footprints.reduce((n, f) => n + f.pads.filter((p) => p.net === name).length, 0);
    const tracks = Object.values(snapshot.project.pcb.tracks).filter((t) => t.net === name).length;
    setMessage(`Net ${name}: ${pads} pad(s) and ${tracks} track segment(s) on the PCB.`);
  };

  const open = (id: string) => {
    setDocState((st) => openDoc({ open: openIds, active: st.active }, id));
  };
  const showKind = (kind: "schematic" | "pcb") => {
    if (shown.some((d) => d.kind === kind)) return;
    const d = docs.find((x) => x.kind === kind);
    if (d) open(d.id);
  };
  // Menu and shortcut navigation: "schematic" and "pcb" open that editor on its own;
  // anything else is a registered EDA view (e.g. 3D) that opens as its own document tab (C6).
  const showWorkspace = (id: string) => {
    if (id === "schematic" || id === "pcb") {
      const active = docs.find((d) => d.id === activeId);
      if (active?.kind === id) return;
      const same = openIds.map((i) => docs.find((d) => d.id === i)).find((d) => d?.kind === id) ?? docs.find((d) => d.kind === id);
      if (same) open(same.id);
    } else if (edaViews.some((w) => w.id === id)) open(viewDocId(id));
  };
  // Library in the rail: here it toggles the bottom dock's Library tab; from another workspace it shows it.
  const libraryShown = bottomOpen && bottomTab === "library";
  const seenLibraryRequest = useRef(libraryRequest);
  useEffect(() => {
    if (libraryRequest === seenLibraryRequest.current) return;
    seenLibraryRequest.current = libraryRequest;
    setBottomTab("library");
  }, [libraryRequest]);
  // Project Home (S1) opened the project for one item: show the place that acts on it, once.
  // A check target re-runs that read-only check so its findings are listed for this revision.
  const landed = useRef(false);
  useEffect(() => {
    if (landed.current || !landing) return;
    landed.current = true;
    switch (landing.kind) {
      case "check":
        void check(landing.check);
        break;
      case "view":
        showWorkspace(landing.view);
        break;
      case "release":
        setDialog("release");
        break;
      case "library":
        setBottomTab("library");
        break;
      case "overview":
        showSide("overview");
        break;
    }
  });
  // Cross-probe from the 3D document: open the PCB zoomed to the selected footprint, or the
  // schematic sheet that holds the selected symbol (the selection itself is shared).
  const probeTo = (kind: "pcb" | "schematic") => {
    const sym = selected ? snapshot.project.schematic.symbols[selected] : undefined;
    if (!sym) return;
    if (kind === "pcb") {
      const fp = Object.values(snapshot.project.pcb.footprints).find((f) => f.symbol_id === sym.id);
      const d = docs.find((x) => x.kind === "pcb");
      if (!fp || !d) return;
      open(d.id);
      setFocus({ n: Date.now(), objects: [fp.id], location: null });
    } else {
      const d = docs.find((x) => x.kind === "schematic" && x.ref === sym.sheet_id);
      if (d) open(d.id);
    }
  };
  const openFile = (entry: FileEntry) => open(fileDocId(entry.rel));
  const fileRemoved = (rel: string, isDir: boolean) =>
    setDocState((st) => remapFileDocs({ open: openIds, active: st.active }, (r) => (r === rel || (isDir && r.startsWith(`${rel}/`)) ? null : r)));
  const fileRenamed = (from: string, to: string) =>
    setDocState((st) => remapFileDocs({ open: openIds, active: st.active }, (r) => (r === from ? to : r.startsWith(`${from}/`) ? to + r.slice(from.length) : r)));
  const closeOne = (id: string) => {
    const d = docs.find((x) => x.id === id);
    // The engine writes every accepted command before it returns, so "unsaved" only means a
    // command is in flight or writes are blocked; closing then needs an explicit yes.
    const why = docMarker(d);
    const close = () => setDocState(closeDoc({ open: openIds, active: activeId }, id));
    if (why) void whenConfirmed(`${d?.title ?? "Document"}: ${why}. Close anyway?`, close);
    else close();
  };
  const closeAll = () => {
    const close = () => setDocState({ open: [], active: null });
    if (openDocs.some((d) => docMarker(d))) void whenConfirmed("The latest change is not written yet. Close all documents anyway?", close);
    else close();
  };
  const resetLayout = () => docks.reset(ctx);
  const sheetOf = (docId: string | null): Id | null => docs.find((d) => d.id === docId && d.kind === "schematic")?.ref ?? null;
  // Open the schematic sheet a target is on, select it there (through the editor's pick) and zoom
  // to it. False when the target has no place in the schematic (F7).
  const showInSchematic = (t: Target, netlist: NetRow[] | null): boolean => {
    const place = schematicPlace(snapshot, t, netlist, sheetOf(lastSheet));
    if (!place) return false;
    const pick = schematicPick(snapshot, t);
    if (pick?.kind === "symbol") selectPart(pick.id);
    if (pick) requestFindPick({ ...pick, sheet: place.sheetId });
    const docId = `sch:${place.sheetId}`;
    open(docId);
    setPendingZoom({ docId, bounds: place.bounds });
    return true;
  };
  // Click a finding: open the right editor, select the object, zoom to it, highlight it.
  // DRC and DFM findings live in the PCB editor (zoom + highlight); ERC findings open the sheet of
  // the first object they name that has a place there, select it and zoom to it (F7, S12).
  const navigateFinding = (f: Finding, checkName: Check, tab: BottomTab = "findings") => {
    const kind = checkName === "erc" ? "schematic" : "pcb";
    setActiveFinding(findingKey(f));
    // The findings (or the Messages list it came from) stay in view in the workspace the finding opened.
    setBottomTab(tab, kind);
    if (kind === "schematic") {
      setFocus(null);
      const placed = f.objects.some((id) => {
        const t = schematicTarget(snapshot, id);
        return !!t && showInSchematic(t, null);
      });
      if (placed) return;
      const d = docs.find((x) => x.kind === "schematic");
      if (d) open(d.id);
      setMessage(f.objects.length ? "None of the objects this finding names is in the schematic of this revision" : "This finding names no object to zoom to");
      return;
    }
    const d = docs.find((x) => x.kind === kind);
    if (d) open(d.id);
    const target = probeTarget(snapshot, f.objects);
    if (target) selectPart(target);
    setFocus({ n: Date.now(), objects: f.objects, location: f.location });
  };
  // One object a finding names (B5 object references): DRC/DFM objects are highlighted and
  // zoomed to on the PCB like the finding itself; ERC objects (symbols, wires, labels, buses, bus
  // entries, no-connects) are selected where the editor can and zoomed to on their sheet.
  const navigateObject = (f: Finding, checkName: Check, id: Id) => {
    if (checkName !== "erc") return navigateFinding({ ...f, objects: [id], location: null }, checkName);
    setActiveFinding(findingKey(f));
    setFocus(null);
    const t = schematicTarget(snapshot, id);
    if (!t || !showInSchematic(t, null)) {
      setMessage(`${id} has no position to zoom to in the schematic`);
      return;
    }
    setBottomTab("findings", "schematic");
  };
  // Project status dialog (S2): a stage opens the view that acts on it.
  const has3d = edaViews.some((w) => w.id === "viewer3d");
  const goStage = (id: StageId) => {
    switch (id) {
      case "requirements":
        return showSide("requirements");
      case "parts":
        return setBottomTab("library");
      case "schematic":
      case "erc":
        showWorkspace("schematic");
        if (id === "erc") setBottomTab("messages", "schematic");
        return;
      case "layout":
      case "routing":
      case "drc":
        showWorkspace("pcb");
        if (id === "drc") setBottomTab("messages", "pcb");
        return;
      case "3d":
        return showWorkspace("viewer3d");
      case "outputs":
        return showSide("manufacturing");
      case "release":
        return setDialog("release");
    }
  };
  // Messages tab (S3): findings go through the F7 navigation (the Messages tab stays in view);
  // the other rows open the view that holds what is missing.
  const goProblem = (p: Problem) => {
    if (!p.go) return;
    setActiveProblem(p.key);
    switch (p.go.kind) {
      case "finding":
        return navigateFinding(p.go.finding, p.go.check, "messages");
      case "rules":
        return setDialog("rules");
      case "assets":
        return showSide("assets");
      case "release":
        return setDialog("release");
      case "editor":
        return showWorkspace(p.go.editor);
    }
  };
  const problems = collectProblems({ snapshot, results, release: release.check, agentTasks });
  const stages = journeyStages({ snapshot, results, conn, release: release.check, releaseError: release.error, outputsCurrent });
  // B5 export: the engine re-runs the check on this revision and writes that report; the panel
  // then shows exactly the report that was written.
  const exportFindings = (c: Check, format: "csv" | "json") =>
    guarded(async () => {
      const out = await track(`Export ${c.toUpperCase()} findings (${format.toUpperCase()})`, () => api.exportFindings(c, format), (r) => r.path);
      if (!out) return;
      setResults((old) => ({ ...old, [c]: out.result }));
      setMessage(`Saved the ${out.result.report.check} report for revision ${out.result.report.revision}: ${out.path}`);
    });
  // Design manager entry: open the page, or select the object and zoom to it in the editor it
  // belongs to (components and nets follow the active editor; nothing on the board falls back to
  // the schematic).
  const navigateManager = (t: Target, netlist: NetRow[] | null) => {
    if (t.kind === "page") return open(t.docId);
    if (t.kind === "component") selectPart(t.symbolId);
    if (t.kind === "net") shareNet(t.name);
    const name = t.kind === "component" ? (snapshot.project.schematic.symbols[t.symbolId]?.refdes ?? t.symbolId) : t.kind === "net" ? `Net ${t.name}` : t.id;
    const objs = editorFor(t, activeKind) === "pcb" ? pcbObjects(snapshot, t) : [];
    if (objs.length > 0) {
      const d = docs.find((x) => x.kind === "pcb");
      if (d) open(d.id);
      setActiveFinding(null);
      if (t.kind === "net" || t.kind === "component") {
        setFocus(null);
        requestPcbReveal(t.kind === "net" ? { kind: "net", name: t.name } : { kind: "component", ref: t.symbolId });
      } else setFocus({ n: Date.now(), objects: objs, location: null });
      if (t.kind === "net") showNet(t.name);
      else setMessage(`${name}: selected and zoomed in the PCB`);
      return;
    }
    if (!showInSchematic(t, netlist)) {
      setMessage(`${name} has no position to zoom to in the schematic or on the PCB`);
      return;
    }
    const pins = t.kind === "net" ? netlist?.find((n) => n.name === t.name)?.pins.length : undefined;
    setMessage(t.kind === "net" ? `${name}: ${pins ?? 0} pin(s) in the netlist; zoomed in the schematic` : `${name}: selected and zoomed in the schematic`);
  };
  // Find Results (slice E4): a click on a hit opens its sheet, selects the object there (the
  // schematic editor of that sheet takes the pick) and zooms to it.
  const navigateFind = (h: FindHit) => {
    requestFindPick(h);
    if (h.kind === "symbol") selectPart(h.id);
    const place = schematicPlace(snapshot, h.kind === "symbol" ? { kind: "component", symbolId: h.id } : { kind: "object", obj: "label", id: h.id }, null);
    const docId = `sch:${place?.sheetId ?? h.sheet}`;
    open(docId);
    if (place) setPendingZoom({ docId, bounds: place.bounds });
    setMessage(`Find: ${h.text} selected on sheet ${snapshot.project.schematic.sheets[h.sheet]?.name ?? h.sheet}`);
  };
  // "List in Find Results" in the find bar shows the tab in this (visible) workspace.
  const findReveal = useFindReveal();
  const seenReveal = useRef(findReveal);
  useEffect(() => {
    if (findReveal === seenReveal.current) return;
    seenReveal.current = findReveal;
    if (visible) setBottomTab("find");
  }, [findReveal]);
  useEffect(() => {
    if (!pendingZoom) return;
    const c = canvasControls(pendingZoom.docId);
    if (!c) return;
    c.zoomTo(pendingZoom.bounds);
    setPendingZoom(null);
  }, [pendingZoom, activeId]);
  const placePart = (c: Pick<LibraryEntry, "id" | "name"> | LibraryEntry) => {
    if ("pins" in c) setArmedEntry(c);
    showKind("schematic");
    setArmPart({ id: c.id, n: Date.now() });
    setMessage(`Place tool armed with ${c.name}: click the schematic to place it.`);
  };

  // Quick open goes where the Design manager goes (F7, S11): a symbol is selected and zoomed to on
  // its sheet (or on the PCB when that is the active editor); a net is zoomed to with the engine's
  // netlist, fetched when it is picked.
  const quickItems = quickOpenItems({
    snapshot,
    library,
    placePart,
    showSymbol: (symbolId) => navigateManager({ kind: "component", symbolId }, null),
    showNet: (name) =>
      void api
        .netlist()
        .then((rows) => navigateManager({ kind: "net", name }, rows))
        .catch(() => navigateManager({ kind: "net", name }, null)),
    open,
  });

  // The single global key listener runs the registry action bound to the key (default key map in
  // design/shortcuts.ts); it reads the latest actions through this ref.
  const keys = useRef<{ actions: Action[]; ctx: DocContext }>({ actions: [], ctx: "home" });
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  // Layout effect: the listener is attached in the same commit as the workspace DOM, so a shortcut
  // pressed right after the editor appears is never lost (CI flake in shell.test quick open).
  useLayoutEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!visibleRef.current || modalOpen()) return;
      const typing = e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement || e.target instanceof HTMLTextAreaElement;
      const a = actionForKey(keys.current.actions, keys.current.ctx, e, typing);
      if (!a) return;
      if (a.id !== "deselect") e.preventDefault();
      void runAction(a);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const fpOfSelected = selected ? Object.values(snapshot.project.pcb.footprints).find((f) => f.symbol_id === selected) : undefined;
  const rotateSel = () => {
    if (!selectedSymbol) return;
    // In the PCB editor the selected part's footprint rotates; otherwise the schematic symbol.
    const activeKind = docs.find((d) => d.id === activeId)?.kind;
    if (activeKind === "pcb" && fpOfSelected)
      execute({ type: "MoveFootprint", footprint_id: fpOfSelected.id, position: fpOfSelected.position, rotation: nextRotation(fpOfSelected.rotation), side: null });
    else execute({ type: "RotateSymbol", symbol_id: selectedSymbol.id, rotation: nextRotation(selectedSymbol.rotation) });
  };
  const deleteSel = () => {
    if (!selectedSymbol) return;
    // The schematic delete policy (SchematicView): at once, one undo step, no prompt.
    execute({ type: "DeleteSymbol", symbol_id: selectedSymbol.id });
    setMessage(`Deleted ${selectedSymbol.refdes}: Ctrl+Z restores it.`);
  };
  // Save: the engine writes every accepted command before it returns, so "Save" asks it for its
  // state and reports whether anything is blocked; it never claims more than the engine says.
  const save = () =>
    guarded(async () => {
      const s2 = await api.currentProject();
      setSnapshot(s2);
      setMessage(
        s2.blocked
          ? `Writes are blocked: ${s2.blocked}`
          : `Revision ${s2.project.revision}: every change is already written to disk.`,
      );
    });
  const toolTo = (tool: string) => {
    if (!setEditorTool(activeId, tool)) setMessage(`The active editor has no ${tool} tool.`);
  };
  // One definition per operation (src/actions/): menus, toolbar, palette and keys of the active
  // document are all generated from it.
  const gridKind = ctx === "schematic" || ctx === "pcb" ? ctx : null;
  const [gridCfg, setGridCfg] = gridKind === "pcb" ? pcbGrid : schGrid;
  const activeGrid = gridKind ? { kind: gridKind, cfg: gridCfg, set: setGridCfg } : null;
  // B3: the active editor's own editing operations (clipboard, arrange, find, net highlight), read
  // from the context it publishes; subscribing re-renders the menus when their state changes.
  const editorDoc = visible && activeKind !== "view" ? activeId : null;
  const editorCtx = useEditorContext(editorDoc);
  const activeTool = editorCtx?.tool ?? null;
  // Cross-probing (shell/crossProbe.ts): what is picked in the active editor is shared with the other
  // one. A plain click never changes the tab; in Split the other view also moves to it.
  const probe = probeOf(snapshot, editorCtx);
  const seenProbe = useRef({ doc: editorDoc, key: probeKey(probe) });
  useEffect(() => {
    const key = probeKey(probe);
    const was = seenProbe.current;
    seenProbe.current = { doc: editorDoc, key };
    // Switching to another document is not a pick.
    if (was.doc !== editorDoc || was.key === key) return;
    if (!probe) return setProbeNet(null);
    const known = probe.kind === "part" ? selected === probe.symbolId && (probe.net ?? null) === probeNet : selected === null && probeNet === probe.name;
    if (!known) share(probe);
    void revealBeside(probe);
  }, [editorDoc, probeKey(probe)]);
  const seenRef = useRef({ snapshot, activeId });
  seenRef.current = { snapshot, activeId };
  /** Split: bring the target into view in the other editor, without making that one active. */
  const revealBeside = async (t: ProbeTarget) => {
    const other = shown.find((d) => d.id !== activeId);
    if (!split || !other) return;
    if (other.kind === "pcb") {
      const bounds = pcbPlace(snapshot, t);
      if (bounds) setPendingZoom({ docId: other.id, bounds });
      return;
    }
    if (other.kind !== "schematic") return;
    const rows = t.kind === "net" ? await netRows(snapshot) : null;
    // The design or the active document changed while the netlist was read.
    if (seenRef.current.snapshot !== snapshot || seenRef.current.activeId !== activeId) return;
    const place = schematicPlace(snapshot, t.kind === "part" ? { kind: "component", symbolId: t.symbolId } : t, rows, other.ref);
    if (!place) return;
    const docId = `sch:${place.sheetId}`;
    setDocState((st) => ({ ...openDoc(st, docId), active: st.active }));
    setLastSheet(docId);
    setPendingZoom({ docId, bounds: place.bounds });
  };
  // The explicit jump. A pin on no net stands for its part.
  const jumpTarget: ProbeTarget | null = probe ?? (editorCtx?.pin ? { kind: "part", symbolId: editorCtx.pin.symbolId } : null);
  const jump = {
    enabled: (): true | string => (activeKind === "schematic" ? onPcb(snapshot, jumpTarget) : jumpTarget ? true : "Select one footprint, track, via or zone with a net first"),
    run: () => {
      const t = jumpTarget;
      if (!t) return;
      if (activeKind === "schematic") {
        const d = docs.find((x) => x.kind === "pcb");
        if (!d) return;
        share(t);
        setFocus(null);
        open(d.id);
        requestPcbReveal(t.kind === "part" ? { kind: "component", ref: t.symbolId } : t);
        // The PCB may hold this selection already (it follows silently), so it reports no new pick.
        if (!keepRightClosed.current) showRight("properties", "pcb");
        setMessage(`${probeName(snapshot, t)}: ${t.kind === "part" ? "selected" : "highlighted"} and zoomed on the PCB`);
        return;
      }
      void netRows(snapshot).then((rows) => {
        if (seenRef.current.snapshot !== snapshot || seenRef.current.activeId !== activeId) return;
        if (t.kind === "net") shareNet(t.name);
        const ok = showInSchematic(t.kind === "part" ? { kind: "component", symbolId: t.symbolId } : t, rows);
        if (ok && !keepRightClosed.current) showRight("properties", "schematic");
        setMessage(ok ? `${probeName(snapshot, t)}: ${t.kind === "part" ? "selected" : "highlighted"} and zoomed in the schematic` : `${probeName(snapshot, t)} has no position in the schematic`);
      });
    },
  };
  /** A pin named in the Properties tab: open its sheet and select it there. */
  const goToPin = (symbolId: Id, pin: string) => {
    const place = schematicPlace(snapshot, { kind: "component", symbolId }, null);
    if (!place) return;
    requestFindPick({ kind: "symbol", id: symbolId, pin, sheet: place.sheetId });
    const docId = `sch:${place.sheetId}`;
    open(docId);
    setPendingZoom({ docId, bounds: place.bounds });
  };
  // A pick on the schematic shows its details at once, by the rule the PCB follows above. The panel
  // opens after the pointer is released, so the sheet never moves under a press.
  const canvasPress = useRef(false);
  const pointerDown = useRef(false);
  const openDetails = useRef<(() => void) | null>(null);
  useEffect(() => {
    const flush = () => {
      pointerDown.current = false;
      const f = openDetails.current;
      openDetails.current = null;
      if (f) setTimeout(f, 0);
    };
    // Runs before the canvas marks the press as its own (onPointerDownCapture of the view slot).
    const down = () => {
      pointerDown.current = true;
      canvasPress.current = false;
    };
    window.addEventListener("pointerdown", down, true);
    window.addEventListener("pointerup", flush);
    window.addEventListener("pointercancel", flush);
    return () => {
      window.removeEventListener("pointerdown", down, true);
      window.removeEventListener("pointerup", flush);
      window.removeEventListener("pointercancel", flush);
    };
  }, []);
  const pickSig =
    editorCtx?.editor === "schematic" && editorCtx.tool === "select" && (editorCtx.pin || selectionSize(editorCtx.selection) === 1)
      ? JSON.stringify([editorDoc, editorCtx.pin, editorCtx.selection])
      : "";
  useEffect(() => {
    if (!pickSig || !canvasPress.current) return;
    canvasPress.current = false;
    if (keepRightClosed.current || (rightOpen && rightTab === "properties")) return;
    const show = () => showRight("properties", "schematic");
    if (pointerDown.current) openDetails.current = show;
    else show();
  }, [pickSig]);
  const editorOp = (op: string) => {
    const o = editorContext(editorDoc)?.ops?.[op];
    return o ? { enabled: () => editorContext(editorDoc)?.ops?.[op]?.state ?? o.state, run: () => (editorContext(editorDoc)?.ops?.[op] ?? o).run() } : null;
  };
  // The Power port split button follows Settings › Power ports.
  const powerPortList = usePowerPorts();
  const allActions = workspaceActions({
    editorOp,
    crossProbe: jump.run,
    canCrossProbe: jump.enabled,
    netShown: probeNet !== null,
    snapshot, busy, powerPorts: powerPortList, selected, selectedSymbol, fpOfSelected, theme, sideOpen, bottomOpen, rightOpen, split, recent, library, docs, openIds, projects,
    sideViews: SIDE_VIEWS,
    edaViews,
    dialog: setDialog,
    home: onHome,
    save, undo, redo, close, openRecent, execute, check, syncPcb, refillZones, rotateSel, deleteSel,
    tool: toolTo,
    activeTool,
    // G2: say so instead of silently doing nothing when the document has no canvas registered yet.
    zoomBy: (f) => {
      const c = canvasControls(activeId);
      if (c) c.zoomBy(f);
      else setMessage("Zoom: no canvas is drawing in this document yet");
    },
    fit: () => {
      const c = canvasControls(activeId);
      if (c) c.fit();
      else setMessage("Fit to view: no canvas is drawing in this document yet");
    },
    select: (id) => (id ? selectPart(id) : clearShared()),
    toggleSplit: () => setSplit((v) => !v),
    showSide,
    toggleSide: () => setSideOpen((o) => !o),
    toggleBottom: () => setBottomOpen((o) => !o),
    toggleRight: () => (rightOpen ? closeRight() : setRightOpen(true)),
    showBottom: (t) => setBottomTab(t),
    showRight: (t) => showRight(t),
    onTheme, resetLayout, onSettings: () => onSettings(),
    palette: () => (setQuickOpen(false), setPalette(true)),
    quickOpen: () => (setPalette(false), setQuickOpen(true)),
    help: () => setHelp(true),
    about: () => setAbout(true),
    tour: () => onTour?.(),
    preferences: () => setPrefs(true),
    sideView,
    notify: setMessage,
    open, closeAll, showWorkspace, switchTo, placePart,
    grid: activeGrid,
    toolbarLabels: tbLabels,
    view3d,
    probeTo,
    toggleToolbarLabels: () => {
      writeFlag(TB_LABELS_KEY, !tbLabels);
      setTbLabels(!tbLabels);
    },
  });
  keys.current = { actions: allActions, ctx };
  const menus = menusFor(allActions, ctx);
  const shownToolbar = toolbarFor(allActions, ctx);
  const noParts = Object.keys(snapshot.project.schematic.symbols).length === 0;
  // A board with copper on it is not empty, and the hint would lie over the copper.
  const { tracks, vias, zones } = snapshot.project.pcb;
  const noCopper = [tracks, vias, zones].every((x) => Object.keys(x).length === 0);
  const shownTask = currentTask(agentTasks);

  return (
    <div className="workspace">
      <ActivityBar
        project={{ title: sideOpen ? "Project: hide the side panel" : "Project: show the side panel", current: sideOpen, run: () => setSideOpen((o) => !o) }}
        library={{ current: libraryShown, run: () => (libraryShown ? setBottomOpen(false) : setBottomTab("library")) }}
        apps={apps}
        settings={{ current: prefs, run: () => setPrefs(true) }}
      />
      <div className="workspace-body">
      <MenuBar
        menus={menus}
        aside={
          <div className="tb-title" title={snapshot.dir || undefined}>
            <strong>{snapshot.project.name}</strong>
            <span className="muted">revision {revision}</span>
            {snapshot.blocked ? (
              <span className="saved bad" data-state="blocked" title={`Writes are blocked: ${snapshot.blocked}`}>
                Writes blocked
              </span>
            ) : busy ? (
              <span className="saved busy" data-state="busy" title="A command is running; it is not written yet">
                Writing…
              </span>
            ) : (
              <span className="saved" data-state="saved" title="Every accepted change is written to disk at once">
                Saved
              </span>
            )}
          </div>
        }
      />
      <Toolbar groups={shownToolbar} labels={tbLabels} extras={gridKind ? { view: <GridControls kind={gridKind} /> } : {}} />
      {snapshot.blocked && (
        <div role="alert" className="banner">
          Writes are blocked: {snapshot.blocked}
          <button type="button" onClick={acknowledge} disabled={busy}>
            Accept on-disk state
          </button>
        </div>
      )}
      <div
        className="main"
        style={{ gridTemplateColumns: `${sideOpen ? layout.left.size : 0}px ${sideOpen ? 4 : 0}px minmax(0, 1fr) ${rightOpen ? 4 : 0}px ${rightOpen ? layout.right.size : 0}px` }}
      >
        <aside className={sideOpen ? "side open" : "side"} data-view={sideView} aria-label="Side panel" aria-hidden={!sideOpen}>
          <header className="panel-head">
            <select className="title" aria-label="Side panel view" value={sideView} onChange={(e) => showSide(e.target.value as SideView)}>
              {SIDE_VIEWS.map((v) => (
                <option key={v.id} value={v.id}>
                  {v.label}
                </option>
              ))}
            </select>
          </header>
          {sideView === "overview" && (
            <div className="side-scroll">
              <ProjectOverview
                snapshot={snapshot}
                results={results}
                conn={conn}
                domain={domain}
                events={events}
                busy={busy}
                views={edaViews.map((w) => w.id)}
                onView={showWorkspace}
                onCheck={check}
                onFindings={() => {
                  setBottomTab("findings");
                }}
                onLayers={() => {
                  showWorkspace("pcb");
                  showRight("layers", "pcb");
                }}
                onParts={() => setBottomTab("library")}
              />
            </div>
          )}
          {sideView === "project" && (
            <div className="side-scroll">
              <h3 className="side-h">Files</h3>
              <FileExplorer projectId={snapshot.project.id} revision={revision} onOpen={openFile} onRemoved={fileRemoved} onRenamed={fileRenamed} notify={setMessage} />
            </div>
          )}
          {sideView === "design" && (
            <DesignManager snapshot={snapshot} conn={conn} selected={selected} activeDoc={activeId} tab={dmTab} onTab={setDmTab} onNavigate={navigateManager} onCommand={execute} busy={busy} />
          )}
          {sideView === "requirements" && (
            <div className="side-scroll">
              <RequirementsPanel revision={revision} busy={busy} onCommand={executeChecked} />
            </div>
          )}
          {sideView === "domain" && (
            <div className="panel-body">
              <DomainPanel report={domain} revision={revision} error={domainError} />
            </div>
          )}
          {sideView === "manufacturing" && (
            <div className="side-scroll">
              <ManufacturingPanel result={exported} busy={busy} onExport={() => setDialog("export")} />
              <FabricatorPrepPanel revision={revision} onPrepared={setMessage} />
            </div>
          )}
          {sideView === "assets" && (
            <div className="side-scroll">
              <AssetsPanel snapshot={snapshot} onOpenFile={openFile} onPart={(symbolId) => navigateManager({ kind: "component", symbolId }, null)} outputsKey={exported?.out_dir ?? null} />
            </div>
          )}
        </aside>
        {sideOpen ? (
          <Splitter orientation="vertical" label="Resize side panel" value={layout.left.size} min={LIMITS.left[0]} max={LIMITS.left[1]} onResize={(d) => resize("left", d)} onReset={() => resetSize("left")} />
        ) : (
          <div />
        )}
        <div className="center">
          {projects.length > 1 && (
            <ProjectTabs projects={projects} onSwitch={switchTo} onClose={closeProjectTab} onOpen={() => setDialog("open")} disabled={busy ? "Wait for the running command to finish" : undefined} />
          )}
          <div className="editor-area">
            <DocTabs docs={openDocs} active={activeId} marker={docMarker} onSelect={open} onClose={closeOne} onCloseAll={closeAll} split={split} onSplit={() => setSplit((v) => !v)} onSheetProperties={(id) => (setPropsSheet(id), setDialog("sheet"))} />
            <div className={`views ${shown.length > 1 ? "split" : "single"}`}>
              {openDocs.length === 0 && (
                <div className="canvas-empty static" aria-label="No documents open">
                  <strong>No documents open</strong>
                  <span>Open the schematic or the PCB from the Project menu.</span>
                </div>
              )}
              {[...openDocs].sort((a, b) => rank(a.kind) - rank(b.kind)).map((d) => {
                const visible = shown.some((x) => x.id === d.id);
                // Editors stay mounted while another view is shown, so their tool, selection and
                // viewport survive switching. File viewers are cheap and only mounted when shown.
                if (d.kind === "file" && !visible) return null;
                return (
                  <DocIdContext.Provider key={d.id} value={d.id}>
                    <div className={visible ? "view-slot" : "view-slot off"} onPointerDownCapture={() => {
                        canvasPress.current = true;
                        if (d.id !== activeId) open(d.id);
                      }}>
                      {d.kind === "schematic" ? (
                        <Frozen live={visible}>
                          <SchematicView snapshot={snapshot} selected={selected} onSelect={selectPart} probeNet={probeNet} onClearNet={() => setProbeNet(null)} edit={edit} armPart={armPart} sheetId={d.ref} contextMenu={(t) => contextMenuFor(allActions, "schematic", t)} />
                        </Frozen>
                      ) : d.kind === "pcb" ? (
                        <PcbView snapshot={snapshot} selected={selected} onSelect={selectPart} probeNet={probeNet} edit={edit} onStatus={setStatus} layerView={layerView} focus={focus} airwires={conn && conn.revision === revision ? conn.ratsnest : null} zoneFills={conn && conn.revision === revision ? (conn.zone_fills ?? null) : null} />
                      ) : d.kind === "view" ? (
                        // A registered view document (3D): mounted from its first opening until its tab is closed.
                        (edaViews.find((w) => w.id === d.ref)?.render(wsCtx(visible)) ?? null)
                      ) : d.kind === "symbol" || d.kind === "footprint" ? (
                        <PartEditor
                          kind={d.kind}
                          def={snapshot.project.library![d.ref] as unknown as ComponentDef}
                          disabled={snapshot.blocked ? `Writes are blocked: ${snapshot.blocked}` : busy ? "Wait for the running command to finish" : null}
                          placedOnPcb={Object.values(snapshot.project.pcb.footprints).filter((f) => f.component_id === d.ref).length}
                          execute={edit.execute}
                          onDirty={(dirty) => markPartDirty(d.id, dirty)}
                        />
                      ) : (
                        <FileViewer projectId={snapshot.project.id} rel={d.ref} revision={revision} />
                      )}
                    </div>
                  </DocIdContext.Provider>
                );
              })}
              {noParts && (activeKind === "schematic" || (activeKind === "pcb" && noCopper)) && (
                <div className="canvas-empty" aria-label="Empty design">
                  <strong>An empty design</strong>
                  <span>Open the Library from the left rail to place a part, or use Quick open{quickKey ? ` (${formatShortcut(quickKey)})` : ""} to go anywhere.</span>
                </div>
              )}
            </div>
          </div>
          {bottomOpen && (
            <Splitter orientation="horizontal" label="Resize bottom panel" value={layout.bottom.size} min={LIMITS.bottom[0]} max={LIMITS.bottom[1]} onResize={(d) => resize("bottom", -d)} onReset={() => resetSize("bottom")} />
          )}
          {bottomOpen && (
            <BottomPanel
              height={layout.bottom.size}
              tab={bottomTab}
              onTab={(t) => setBottomTab(t)}
              snapshot={snapshot}
              results={results}
              onProbe={selectPart}
              tasks={tasks}
              onClearTasks={clearFinished}
              onNavigate={navigateFinding}
              onObject={navigateObject}
              onExport={exportFindings}
              exportBlocked={!snapshot.dir ? "Save the project to a folder first: it keeps a copy of each export" : busy ? "Wait for the running operation to finish" : null}
              realtimeDrc={realtimeDrc}
              onRealtimeDrc={setRealtimeDrc}
              activeFinding={activeFinding}
              execute={edit.execute}
              busy={busy}
              onFindPick={navigateFind}
              onClose={() => setBottomOpen(false)}
              problemCount={problems.length}
              messages={
                <MessagesPanel
                  problems={problems}
                  events={events}
                  revision={revision}
                  unchecked={uncheckedChecks(results, revision)}
                  onGo={goProblem}
                  onCheck={(c) => void check(c)}
                  onRelease={() => setDialog("release")}
                  busy={busy}
                  activeKey={activeProblem}
                />
              }
              library={
                <LibraryDock
                  revision={revision}
                  busy={busy}
                  execute={executeChecked}
                  onPlace={placePart}
                  onEdit={(kind: PartDocKind, id: string) => open(partDocId(kind, id))}
                  onImported={async (m) => {
                    setMessage(m);
                    await refresh();
                  }}
                />
              }
            />
          )}
        </div>
        {rightOpen ? (
          <Splitter orientation="vertical" label="Resize right panel" value={layout.right.size} min={LIMITS.right[0]} max={LIMITS.right[1]} onResize={(d) => resize("right", -d)} onReset={() => resetSize("right")} />
        ) : (
          <div />
        )}
        {rightOpen ? (
          <RightDock pcb={ctx === "pcb"} tab={rightTab} onTab={(t) => showRight(t)} onClose={closeRight}>
            {rightTab === "filter" ? (
              <SelectionFilter />
            ) : rightTab === "layers" ? (
              <LayerManager snapshot={snapshot} view={layerView} unrouted={conn && conn.revision === revision ? conn.ratsnest.length : null} edit={edit.execute} busy={busy} fills={conn && conn.revision === revision ? (conn.zone_fills ?? null) : null} />
            ) : (
              <Inspector snapshot={snapshot} docId={activeKind === "view" ? null : activeId} selected={selected} pcb={ctx === "pcb"} edit={edit} airwires={conn && conn.revision === revision ? conn.ratsnest : null} fills={conn && conn.revision === revision ? (conn.zone_fills ?? null) : null} onPin={goToPin} onNet={shareNet} probe={editorCtx ? { label: ctx === "pcb" ? "Show in schematic" : "Show on PCB", state: jump.enabled(), run: jump.run } : undefined} />
            )}
          </RightDock>
        ) : (
          <div />
        )}
      </div>
      <StatusBar
        strip={activeGrid ? <CanvasStrip docId={activeId} cfg={activeGrid.cfg} /> : null}
        revision={revision}
        layer={ctx === "pcb" ? statusLayerName(status.layer) : null}
        grid={activeGrid ? `${formatLength(activeGrid.cfg.spacingMm, activeGrid.cfg.unit)}${activeGrid.cfg.snap ? "" : " (snap off)"}` : null}
        drc={results.drc}
        selection={[pcbNetText ?? (ctx === "pcb" ? pcbSel?.zone : null) ?? (selLabel ? `Selected ${selLabel}` : null), pcbCycle].filter(Boolean).join(" · ") || null}
        task={shownTask ? { text: taskPhase(shownTask, revision), title: taskTitle(shownTask) } : undefined}
        busy={busy}
        message={message}
        problems={problems.length}
        messagesOpen={bottomOpen}
        onMessages={() => (bottomOpen ? setBottomOpen(false) : setBottomTab("messages"))}
        rightOpen={rightOpen}
        rightLabel={rightTabs(ctx === "pcb").find((t) => t.id === rightTab)?.label ?? "Properties"}
        onRight={() => (rightOpen ? closeRight() : setRightOpen(true))}
      />
      </div>
      {dialog === "new" && <NewProjectDialog onOpened={onOpened} onLost={onClosed} onClose={() => setDialog(null)} />}
      {dialog === "open" && <OpenProjectDialog recent={recent} onOpened={onOpened} onLost={onClosed} onClose={() => setDialog(null)} />}
      {dialog === "rules" && (
        <RulesDialog
          snapshot={snapshot}
          busy={busy}
          apply={edit.execute}
          reports={{ erc: results.erc?.report, drc: results.drc?.report }}
          onRun={(k) => void check(k)}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "annotate" && (
        <AnnotateDialog busy={busy} selected={selectedSymbol ? selected ?? undefined : undefined} apply={executeChecked} onClose={() => setDialog(null)} />
      )}
      {dialog === "sheet" && dialogSheet && (
        <SheetPropertiesDialog key={dialogSheet.id} sheet={dialogSheet} busy={busy} apply={executeChecked} onClose={() => (setPropsSheet(null), setDialog(null))} />
      )}
      {dialog === "bom" && <BomExportDialog revision={revision} busy={busy} onExported={outputExported} onClose={() => setDialog(null)} />}
      {dialog === "outputs" && <DocumentExportDialog revision={revision} busy={busy} onExported={outputExported} onClose={() => setDialog(null)} />}
      {dialog === "release" && <ReleaseCheckDialog revision={revision} busy={busy} onCheck={(c) => setRelease({ check: c, error: null })} onClose={() => setDialog(null)} />}
      {dialog === "status" && (
        <ProjectStatusDialog
          revision={revision}
          stages={stages}
          onStage={goStage}
          blocked={(id) => (id === "3d" && !has3d ? "Unavailable: no 3D view is registered in this window" : null)}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "activity" && (
        <ActivityDialog
          revision={revision}
          busy={busy}
          onReview={(id) => {
            setReviewId(id);
            setDialog("proposals");
          }}
          onUndo={() => undo()}
          onShow={(t) => {
            setDialog(null);
            if (t.editor === "schematic") {
              if (!showInSchematic({ kind: "component", symbolId: t.id }, null)) setMessage(`${t.id} is no longer on a sheet`);
            } else {
              const d = docs.find((x) => x.kind === "pcb");
              if (d && snapshot.project.pcb.footprints[t.id]) {
                open(d.id);
                setFocus({ n: Date.now(), objects: [t.id], location: null });
              } else setMessage(`${t.id} is no longer on the PCB`);
            }
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "proposals" && (
        <ProposalReviewDialog
          revision={revision}
          initialId={reviewId ?? undefined}
          busy={busy}
          onApplied={(out) => {
            setDialog(null);
            setReviewId(null);
            setMessage(`Applied as one undo step: proposal ${out.proposal.id} → revision ${out.response.revision_after} (checkpoint ${out.checkpoint})${out.response.warnings.length ? ` (${out.response.warnings.length} warning(s))` : ""}`);
            void refresh();
          }}
          onClose={() => {
            setDialog(null);
            setReviewId(null);
          }}
        />
      )}
      {dialog === "export" && (
        <ExportDialog
          result={exported}
          revision={revision}
          busy={busy}
          blocked={snapshot.project.pcb.board.outline.length === 0 ? "This board has no outline yet: draw one in the PCB editor (Board outline tool) before exporting." : undefined}
          error={exportError}
          onRun={exportGerbers}
          onClose={() => (setExportError(null), setDialog(null))}
        />
      )}
      {help && <ShortcutHelp actions={visibleIn(allActions, ctx).filter((a) => keysOf(a).length > 0)} editor={editorKeys(ctx)} onClose={() => setHelp(false)} />}
      {about && <AboutDialog onClose={() => setAbout(false)} />}
      {prefs && <SettingsDialog actions={allActions} theme={theme} onTheme={onTheme} onModel={(start) => (setPrefs(false), onSettings(start))} onTerminal={() => (setPrefs(false), apps?.find((a) => a.id === "terminal")?.run())} onClose={() => setPrefs(false)} />}
      {ecoDialog && (
        <EcoPreviewDialog
          preview={ecoDialog}
          busy={busy}
          onApply={(changes) => applyEco(ecoDialog, changes)}
          onExport={(excluded) => api.syncPreviewExport(ecoDialog.revision, excluded)}
          onClose={() => setEcoDialog(null)}
        />
      )}
      {syncDialog && (
        <SyncReportDialog
          report={syncDialog.report}
          error={syncDialog.error}
          revision={syncDialog.revision}
          onOpenPcb={() => {
            setSyncDialog(null);
            showWorkspace("pcb");
          }}
          onClose={() => setSyncDialog(null)}
        />
      )}
      {palette && <CommandPalette actions={paletteFor(allActions, ctx)} onClose={() => setPalette(false)} />}
      {quickOpen && (
        <CommandPalette
          actions={quickItems}
          onClose={() => setQuickOpen(false)}
          title="Quick open"
          searchLabel="Search parts, nets and sheets"
          placeholder="Go to part, net or sheet…"
          empty="Nothing matches"
        />
      )}
    </div>
  );
}

/** Help > Keyboard shortcuts: generated from the registry actions of the active document and the
 * active editor's own keys (actions/editorKeys.ts); nothing here is typed by hand. */
function ShortcutHelp({ actions, editor, onClose }: { actions: Action[]; editor: { keys: string; label: string }[]; onClose: () => void }) {
  useEscape(onClose);
  const fmt = (spec: string) => spec.split(" / ").map((k) => formatShortcut(k)).join(" / ");
  return (
    <div className="palette-backdrop" onClick={onClose}>
      <div className="palette help" role="dialog" aria-modal="true" aria-label="Keyboard shortcuts" onClick={(e) => e.stopPropagation()}>
        <h3>Keyboard shortcuts</h3>
        <ul aria-label="Workspace shortcuts">
          {actions.map((a) => (
            <li key={a.id}><span className="grow">{a.label}</span><kbd>{keysOf(a).map((k) => formatShortcut(k)).join(" / ")}</kbd></li>
          ))}
        </ul>
        {editor.length > 0 && (
          <>
            <h4>In the active editor</h4>
            <ul aria-label="Editor shortcuts">
              {editor.map((k) => (
                <li key={k.keys + k.label}><span className="grow">{k.label}</span><kbd>{fmt(k.keys)}</kbd></li>
              ))}
            </ul>
          </>
        )}
        <button type="button" onClick={onClose}>Close</button>
      </div>
    </div>
  );
}

/** Help > About EAK: the version this build reports and what EAK does and does not claim. */
function AboutDialog({ onClose }: { onClose: () => void }) {
  useEscape(onClose);
  return (
    <div className="palette-backdrop" onClick={onClose}>
      <div className="palette help" role="dialog" aria-modal="true" aria-label="About EAK" onClick={(e) => e.stopPropagation()}>
        <h3>About EAK</h3>
        <p>
          Electronics Agent Kit <strong data-testid="app-version">version {APP_VERSION}</strong>
        </p>
        <p>
          A Rust engineering core with one design representation, typed commands and independent validation. Every edit, from the UI, the CLI or an
          agent, is one engine command; AI output never certifies engineering numbers.
        </p>
        <p className="muted">Exports are drafts for review. Checks that are not implemented are listed as such, never as passing.</p>
        <button type="button" onClick={onClose}>Close</button>
      </div>
    </div>
  );
}
