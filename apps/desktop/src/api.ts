// Typed client for the Tauri IPC commands in src-tauri/src/lib.rs. This is the only
// module that talks to Rust; every project change is an engine call made here.
import { invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { saveExport, type Saved } from "./shell/exportSave";
import type { PerformanceSettings, ResourceProfile } from "./resourceProfile";
import type { ComponentSaved, FootprintReport, PinPadReport } from "./library/VerificationReport";
import type {
  AiProposal,
  RouteStepReport,
  RouteStepRequest,
  Check,
  CheckResult,
  Command,
  CommandError,
  CommandResponse,
  ComponentDef,
  LockState,
  BoardGeometry,
  ConnectivityReport,
  ImpedanceQuery,
  StackupImpedance,
  ConnectionReport,
  EngineEvent,
  ModelInfo,
  ProfileInput,
  ProviderSpec,
  ProviderView,
  ExportResult,
  BomConfig,
  BomFormat,
  BomTable,
  OutputRequest,
  ReleaseCheck,
  ImportResult,
  LibraryEntry,
  LibraryPart,
  FootprintCandidate,
  ManufacturingPreview,
  Report,
  PartsSearch,
  AssemblyClass,
  CatalogueQuery,
  CatalogueReply,
  CatalogueResults,
  CategoryNode,
  DistributorView,
  LibraryBrowse,
  LibraryCatalogView,
  LibraryBrowseQuery,
  LibraryImportSummary,
  LibraryMeta,
  SavedRecord,
  Manufacturer,
  PrepareResult,
  RecentProject,
  DomainReport,
  RequirementsView,
  IntelligenceSummary,
  SimRequest,
  SimResult,
  SimulationStatus,
  Snapshot,
  OpenProject,
} from "./types";
import type { FileContent, FileEntry, GitStatus } from "./shell/files";
import type { SyncPreview } from "./shell/ecoPreview";
import type { ApplyOutcome, ProposalReview, ProposalSummary } from "./shell/proposalReview";
import type { EngineChange } from "./shell/syncReport";
import type { HomeFacts } from "./home/homeFacts";
import type { AgentSession, Surface as AgentSurface, ToolStatus } from "./settings/aiTools";
import type { SessionInfo as TerminalSessionInfo } from "./terminal/api";

// Settings › AI tools commands: must match `AGENT_COMMANDS` in src-tauri/src/agents.rs.
export const AGENT_IPC = [
  "agent_tools",
  "agent_tool_connect",
  "agent_tool_disconnect",
  "agent_tool_login",
  "agent_tool_launch",
  "agent_sessions",
  "agent_session_log",
  "agent_tool_stop",
  "agent_session_restart",
  "weft_state",
  "agent_session_index_error",
  "agent_readiness",
  "agent_tool_install",
  "agent_setup_check",
] as const;

// Terminal workspace commands: must match `TERMINAL_COMMANDS` in src-tauri/src/terminal.rs.
export const TERMINAL_IPC = [
  "terminal_overview",
  "terminal_shells",
  "terminal_launchers",
  "terminal_api",
  "terminal_set_context",
  "terminal_create",
  "terminal_write",
  "terminal_run",
  "terminal_resize",
  "terminal_scrollback",
  "terminal_rename",
  "terminal_focus",
  "terminal_restart",
  "terminal_close",
  "terminal_space_create",
  "terminal_space_rename",
  "terminal_space_close",
  "terminal_move_tab",
  "terminal_tab_rename",
] as const;

// Must match `IPC_COMMANDS` in src-tauri/src/lib.rs (checked by tests/ipc.rs).
export const IPC_COMMANDS = [
  "create_project",
  "open_project",
  "project_lock_state",
  "close_project",
  "current_project",
  "agent_tasks",
  "netlist",
  "kicad_import_report",
  "kicad_import_commit",
  "execute_command",
  "undo",
  "redo",
  "events_since",
  "acknowledge_recovery",
  "run_check",
  "recent_projects",
  "model_providers",
  "model_save_provider",
  "model_remove_provider",
  "model_set_key",
  "model_clear_key",
  "model_list_models",
  "model_test_connection",
  "model_catalog",
  "model_set_default",
  "model_export_config",
  "model_import_config",
  "provider_sign_in_start",
  "provider_sign_in_finish",
  "provider_sign_in_cancel",
  "open_web_page",
  "library_components",
  "library_search",
  "library_footprint_candidates",
  "library_model_read",
  "domain_classification",
  "requirements_report",
  "intelligence_summary",
  "export_manufacturing",
  "bom_table",
  "export_bom",
  "export_documents",
  "export_findings",
  "export_view_image",
  "export_open",
  "saved_checks",
  "release_check",
  "run_release_checks",
  "connectivity",
  "stackup_impedance",
  "board_geometry",
  "ai_propose",
  "ai_accept",
  "ai_reject",
  "ai_rollback",
  "simulation_status",
  "run_simulation",
  "route_step",
  "parts_search",
  "parts_import",
  "distributor_settings_get",
  "distributor_settings_save",
  "distributor_settings_clear",
  "distributor_test_connection",
  "catalogue_categories",
  "catalogue_manufacturers",
  "catalogue_search",
  "parts_save_record",
  "library_browse",
  "library_catalog",
  "library_set_enabled",
  "library_meta",
  "library_personal_save",
  "library_personal_remove",
  "library_import_open_source",
  "library_imported_remove",
  "kicad_library_scan",
  "kicad_library_import",
  "library_db_search",
  "user_library_export",
  "user_library_import",
  "assembly_attest",
  "assembly_import_parts_file",
  "manufacturing_preview",
  "part_standardisation",
  "fabricator_prepare",
  "footprint_verify",
  "pin_pad_verify",
  "component_save",
  "open_projects",
  "switch_project",
  "close_project_by_id",
  "operation_changes",
  "sync_preview",
  "sync_preview_export",
  "proposal_list",
  "proposal_review",
  "proposal_apply",
  "proposal_discard",
  "proposal_export",
  "activity_timeline",
  "weft_conflicts",
  "weft_engineer_queue",
  "weft_engineer_verdict",
  "approval_requests",
  "approval_decide",
  "project_files",
  "project_file_read",
  "project_file_create",
  "project_file_rename",
  "project_file_delete",
  "project_git_status",
  "resource_profile",
  "performance_settings",
  "set_performance_settings",
  "home_project_facts",
  "home_default_dir",
  "home_suggest_folder",
  "create_project_with_brief",
  "create_sample_project",
  "chat_list_conversations",
  "chat_create_conversation",
  "chat_get_conversation",
  "chat_rename_conversation",
  "chat_delete_conversation",
  "chat_set_model",
  "chat_set_mode",
  "chat_set_lead_agent",
  "chat_send_message",
  "chat_stop_generation",
  "project_file_write_bytes",
  "project_file_read_data_url",
  "project_memory_get",
  "project_memory_save",
  ...TERMINAL_IPC,
  ...AGENT_IPC,
] as const;
type IpcCommand = (typeof IPC_COMMANDS)[number];

function call<T>(cmd: IpcCommand, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(cmd, args);
}

/** An export: every one goes through `saveExport`. */
const save = <T>(cmd: IpcCommand, args?: Record<string, unknown>) => saveExport(() => call<Saved<T> | null>(cmd, args));

/** Native folder picker (OS dialog). Resolves to the chosen absolute path, or null when cancelled. */
export async function pickFolder(title: string): Promise<string | null> {
  const r = await openDialog({ directory: true, multiple: false, title });
  return typeof r === "string" ? r : null;
}

/** Native file picker for a 3D model (STEP/WRL/GLB). Resolves to the absolute path, or null when cancelled. */
export async function pickModelFile(title: string): Promise<string | null> {
  const r = await openDialog({ directory: false, multiple: false, title, filters: [{ name: "3D model", extensions: ["step", "stp", "wrl", "glb"] }] });
  return typeof r === "string" ? r : null;
}

/** Must match `KicadImportView` in src-tauri/src/kicad.rs (eak-core `ImportReport`). */
export interface KicadImportView {
  file: string;
  imported: number;
  rejected: number;
  report: {
    format: string;
    items: { name: string; status: "imported" | "rejected"; notes: string[] }[];
    unsupported: Record<string, number>;
  };
}

export interface KicadCommitResult {
  library_name: string;
  /** Licence and source the user named; a commit without them is refused (F2). */
  licence: string;
  source_url: string;
  /** Symbol imports: every footprint is a one-pad-per-pin placeholder, not the real package. */
  placeholder_footprints: boolean;
  components_created: number;
  component_ids: string[];
  rejected: string[];
  report: {
    format: string;
    items: { name: string; status: "imported" | "rejected"; notes: string[] }[];
    unsupported: Record<string, number>;
  };
}

/** Native file picker for an optional KiCad interchange file. Resolves to the path, or null when cancelled. */
export async function pickKicadFile(title: string): Promise<string | null> {
  const r = await openDialog({ directory: false, multiple: false, title, filters: [{ name: "KiCad symbol or footprint", extensions: ["kicad_sym", "kicad_mod"] }] });
  return typeof r === "string" ? r : null;
}

/** One library found in a KiCad folder (from a lib table or by looking in the folder). */
export interface KicadFoundLibrary {
  name: string;
  kind: "symbol" | "footprint";
  path: string | null;
  origin: "table" | "folder";
  exists: boolean;
  usable: boolean;
  notes: string[];
}
export interface KicadFolderScan {
  folder: string;
  symbol_libs: KicadFoundLibrary[];
  footprint_libs: KicadFoundLibrary[];
  problems: string[];
}
export interface KicadFolderImportSummary {
  folder: string;
  symbols: number;
  footprints: number;
  stored: number;
  unpaired: string[];
  models_found: number;
  models_missing: string[];
  skipped_libraries: string[];
  problems: string[];
}
export interface LibraryDbSearch {
  libraries: { library: string; items: number }[];
  items: { kind: string; library: string; name: string; description: string; maturity: string; licence: string; source: string }[];
}
export interface UserLibraryImportReport {
  library: string;
  imported: number;
  rejected: [string, string][];
  maturity_not_kept: string[];
}

/** Native file picker for a user library file (`*.eak-library.json`). */
export async function pickUserLibraryFile(title: string): Promise<string | null> {
  const r = await openDialog({ directory: false, multiple: false, title, filters: [{ name: "EAK user library", extensions: ["json"] }] });
  return typeof r === "string" ? r : null;
}

export const api = {
  createProject: (path: string, name: string) => call<Snapshot>("create_project", { path, name }),
  // Project Home (slice S1, src-tauri/src/home.rs): read-only facts of a project folder, the default
  // projects folder, a free folder name, and the two Home starts that go through the engine.
  homeProjectFacts: (path: string) => call<HomeFacts>("home_project_facts", { path }),
  homeDefaultDir: () => call<string | null>("home_default_dir"),
  homeSuggestFolder: (parent: string, name: string) => call<string>("home_suggest_folder", { parent, name }),
  createProjectWithBrief: (path: string, name: string, brief: string[]) => call<Snapshot>("create_project_with_brief", { path, name, brief }),
  createSampleProject: (path: string) => call<Snapshot>("create_sample_project", { path }),
  openProject: (path: string, takeOverLock: boolean) =>
    call<Snapshot>("open_project", { path, take_over_lock: takeOverLock }),
  projectLockState: (path: string) => call<LockState>("project_lock_state", { path }),
  closeProject: () => call<void>("close_project"),
  currentProject: () => call<Snapshot>("current_project"),
  kicadImportReport: (path: string) => call<KicadImportView>("kicad_import_report", { path }),
  kicadImportCommit: (path: string, licence: string, source: string) =>
    call<KicadCommitResult>("kicad_import_commit", { path, licence, source }),
  netlist: () => call<{ name: string; pins: string[]; label_names: string[]; has_power_port: boolean }[]>("netlist"),
  agentTasks: () => call<import("./agentTasks").AgentTask[]>("agent_tasks"),
  execute: (expectedRevision: number, command: Command) =>
    call<CommandResponse>("execute_command", { expected_revision: expectedRevision, command }),
  undo: (expectedRevision: number) =>
    call<CommandResponse>("undo", { expected_revision: expectedRevision }),
  redo: (expectedRevision: number) =>
    call<CommandResponse>("redo", { expected_revision: expectedRevision }),
  eventsSince: (seq: number) => call<EngineEvent[]>("events_since", { seq }),
  acknowledgeRecovery: () => call<Snapshot>("acknowledge_recovery"),
  runCheck: (check: Check) => call<CheckResult>("run_check", { check }),
  recentProjects: (limit: number) => call<RecentProject[]>("recent_projects", { limit }),
  modelProviders: () => call<ProviderView[]>("model_providers"),
  saveProvider: (profile: ProfileInput, apiKey: string | null) =>
    call<ProviderView>("model_save_provider", { profile, api_key: apiKey }),
  removeProvider: (id: string) => call<void>("model_remove_provider", { id }),
  setKey: (id: string, apiKey: string) => call<ProviderView>("model_set_key", { id, api_key: apiKey }),
  clearKey: (id: string) => call<ProviderView>("model_clear_key", { id }),
  listModels: (id: string) => call<ModelInfo[]>("model_list_models", { id }),
  testConnection: (id: string) => call<ConnectionReport>("model_test_connection", { id }),
  modelCatalog: () => call<ProviderSpec[]>("model_catalog"),
  setDefaultProvider: (id: string) => call<ProviderView[]>("model_set_default", { id }),
  exportProviders: () => call<string>("model_export_config"),
  importProviders: (json: string) => call<ProviderView[]>("model_import_config", { json }),
  // Browser sign-in to a model provider (src-tauri/src/signin.rs, ADR-0115). The key goes from the
  // provider to the OS credential store; it never comes here. `finish` answers when the browser is done.
  providerSignInStart: (provider: string) => call<{ url: string; opened: boolean }>("provider_sign_in_start", { provider }),
  providerSignInFinish: (provider: string) => call<ProviderView>("provider_sign_in_finish", { provider }),
  providerSignInCancel: () => call<void>("provider_sign_in_cancel"),
  /** Open a page EAK itself links to in the system browser; other addresses are refused. */
  openWebPage: (url: string) => call<void>("open_web_page", { url }),
  libraryComponents: () => call<LibraryEntry[]>("library_components"),
  librarySearch: (query: string, category: string, source: string) => call<LibraryPart[]>("library_search", { query, category, source }),
  libraryFootprintCandidates: (componentId: string) => call<FootprintCandidate[]>("library_footprint_candidates", { component_id: componentId }),
  /** Raw bytes of a component 3D model file (absolute path; .step/.stp/.wrl/.glb only). */
  libraryModelRead: (path: string) => call<ArrayBuffer>("library_model_read", { path }),
  domainClassification: () => call<DomainReport>("domain_classification"),
  requirementsReport: () => call<RequirementsView>("requirements_report"),
  intelligenceSummary: () => call<IntelligenceSummary>("intelligence_summary"),
  // Exports ask where to save and resolve to null when the person cancels (ADR-0120, exportSave.ts).
  exportManufacturing: () => save<ExportResult>("export_manufacturing"),
  // D3 outputs: the BOM dialog preview and export, and the schematic/netlist documents.
  bomTable: (config: BomConfig) => call<BomTable>("bom_table", { config }),
  exportBom: (config: BomConfig, format: BomFormat) => save<ExportResult>("export_bom", { bom: { config, format } }),
  exportDocuments: (request: OutputRequest) => save<ExportResult>("export_documents", { request }),
  /** B5: re-run `check` on the current revision and save its report as CSV or JSON. */
  exportFindings: (check: Check, format: "csv" | "json") => save<CheckResult>("export_findings", { check, format }),
  /** The 3D view as a PNG. */
  exportViewImage: (png: Uint8Array) => save<null>("export_view_image", { png: Array.from(png) }),
  /** Show a saved export in the file manager, or open it. `id` is from this session's `Saved`. */
  exportOpen: (id: number, what: "folder" | "file") => call<void>("export_open", { id, what }),
  /** The saved ERC/DRC/DFM reports of the current revision, whoever ran them (this app, `eak` or an agent). */
  savedChecks: () => call<CheckResult[]>("saved_checks"),
  // E7 release check: read-only over the saved reports and the engineering gates; the run saves ERC/DRC/MECH/DFM evidence.
  releaseCheck: () => call<ReleaseCheck>("release_check"),
  runReleaseChecks: () => call<ReleaseCheck>("run_release_checks"),
  connectivity: () => call<ConnectivityReport>("connectivity"),
  /** Impedance of every signal layer for a track width, and the width or gap that reaches a target (ADR-0082). */
  stackupImpedance: (query: ImpedanceQuery) => call<StackupImpedance>("stackup_impedance", { query }),
  /** E1 (ADR-0052): the board as fabricated, the geometry DRC checks; the 2D and 3D views draw it. */
  boardGeometry: () => call<BoardGeometry>("board_geometry"),
  aiPropose: (providerId: string, prompt: string) => call<AiProposal>("ai_propose", { provider_id: providerId, prompt }),
  aiAccept: (stepId: number) => call<CommandResponse>("ai_accept", { step_id: stepId }),
  aiReject: (stepId: number) => call<void>("ai_reject", { step_id: stepId }),
  aiRollback: (opId: string) => call<CommandResponse>("ai_rollback", { op_id: opId }),
  simulationStatus: () => call<SimulationStatus>("simulation_status"),
  runSimulation: (request: SimRequest) => call<SimResult>("run_simulation", { request }),
  routeStep: (request: RouteStepRequest) => call<RouteStepReport>("route_step", { request }),
  partsSearch: (query: string) => call<PartsSearch>("parts_search", { query }),
  partsImport: (expectedRevision: number, distributor: string) =>
    call<ImportResult>("parts_import", { expected_revision: expectedRevision, distributor }),
  distributorSettings: () => call<DistributorView>("distributor_settings_get"),
  distributorSaveCredentials: (key: string, secret: string) => call<DistributorView>("distributor_settings_save", { key, secret }),
  distributorClearCredentials: () => call<DistributorView>("distributor_settings_clear"),
  distributorTestConnection: () => call<DistributorView>("distributor_test_connection"),
  catalogueCategories: (refresh: boolean) => call<CatalogueReply<CategoryNode[]>>("catalogue_categories", { refresh }),
  catalogueManufacturers: (refresh: boolean) => call<CatalogueReply<Manufacturer[]>>("catalogue_manufacturers", { refresh }),
  catalogueSearch: (query: CatalogueQuery) => call<CatalogueReply<CatalogueResults>>("catalogue_search", { query }),
  partsSaveRecord: (distributor: string) => call<SavedRecord>("parts_save_record", { distributor }),
  libraryBrowse: (query: LibraryBrowseQuery) => call<LibraryBrowse>("library_browse", { query }),
  libraryCatalog: () => call<LibraryCatalogView>("library_catalog"),
  librarySetEnabled: (id: string, enabled: boolean) => call<LibraryCatalogView>("library_set_enabled", { id, enabled }),
  libraryMeta: (id: string, change: { favourite?: boolean; tags?: string[]; touch?: boolean }) =>
    call<LibraryMeta>("library_meta", { id, ...change }),
  libraryPersonalSave: (id: string) => call<void>("library_personal_save", { id }),
  libraryPersonalRemove: (id: string) => call<void>("library_personal_remove", { id }),
  libraryImportOpenSource: (dir: string) => call<LibraryImportSummary>("library_import_open_source", { dir }),
  libraryImportedRemove: (name: string) => call<void>("library_imported_remove", { name }),
  // KiCad library folders, the local library database and user library files (library_import.rs).
  kicadLibraryScan: (folder: string) => call<KicadFolderScan>("kicad_library_scan", { folder }),
  kicadLibraryImport: (folder: string, licence: string, source: string) =>
    call<KicadFolderImportSummary>("kicad_library_import", { folder, licence, source }),
  libraryDbSearch: (query: string, kind?: string) => call<LibraryDbSearch>("library_db_search", { query, kind: kind ?? null }),
  userLibraryExport: (library: string) => save<null>("user_library_export", { library }),
  userLibraryImport: (path: string, library?: string) => call<UserLibraryImportReport>("user_library_import", { path, library: library ?? null }),
  assemblyAttest: (distributor: string, cls: AssemblyClass) => call<unknown>("assembly_attest", { distributor, class: cls }),
  assemblyImportPartsFile: (path: string) =>
    call<{ file: string; recorded: number; unknown_class: number }>("assembly_import_parts_file", { path }),
  manufacturingPreview: () => call<ManufacturingPreview>("manufacturing_preview"),
  /** Part standardisation (D1): the SOURCING check over the placed parts and the stored supplier records (read-only, offline). */
  partStandardisation: () => call<Report>("part_standardisation"),
  fabricatorPrepare: () => save<PrepareResult>("fabricator_prepare"),
  /** Footprint rules FP-001..FP-009 of one library part (read-only; UNKNOWN without a land-pattern table). */
  footprintVerify: (id: string) => call<FootprintReport>("footprint_verify", { id }),
  /** Pin-to-pad rules PP-001..PP-005 of one library part (read-only). */
  pinPadVerify: (id: string) => call<PinPadReport>("pin_pad_verify", { id }),
  /** Create or edit a component in the personal library; refused when the pin map fails PP-001. */
  componentSave: (def: ComponentDef) => call<ComponentSaved>("component_save", { def }),
  // IDE shell: several open projects (one active) and the sandboxed project file explorer. Every
  // file call names its project, so a late call from one project can never act on another.
  openProjects: () => call<OpenProject[]>("open_projects"),
  switchProject: (projectId: string) => call<Snapshot>("switch_project", { project_id: projectId }),
  closeProjectById: (projectId: string) => call<Snapshot | null>("close_project_by_id", { project_id: projectId }),
  operationChanges: (projectId: string, opId: string) => call<EngineChange[]>("operation_changes", { project_id: projectId, op_id: opId }),
  // ECO preview (slice C2): what Update PCB would change at `revision`, computed by the engine on a
  // copy (read-only); the export saves that preview as project evidence.
  syncPreview: (revision: number) => call<SyncPreview>("sync_preview", { expected_revision: revision }),
  syncPreviewExport: (revision: number, excluded: string[]) => save<null>("sync_preview_export", { expected_revision: revision, excluded }),
  // Agent proposals (slice S9, ADR-0051): an agent session in propose mode stores its edits as a
  // proposal; EAK reviews it on a copy (read-only) and only the person applies it, as one Batch at
  // the expected revision. `steps` null means every step.
  proposalList: () => call<ProposalSummary[]>("proposal_list"),
  proposalReview: (id: string, steps: number[] | null) => call<ProposalReview>("proposal_review", { id, steps }),
  proposalApply: (id: string, revision: number, steps: number[] | null) => call<ApplyOutcome>("proposal_apply", { id, expected_revision: revision, steps }),
  proposalDiscard: (id: string) => call<ProposalSummary>("proposal_discard", { id }),
  proposalExport: (id: string, steps: number[] | null) => save<null>("proposal_export", { id, steps }),
  // Agent activity (ADR-0053): revisions, proposal events, WEFT messages and saved checks, read from the project journals.
  activityTimeline: () => call<import("./shell/activity").ActivityItem[]>("activity_timeline"),
  // WEFT, the engineer's side (ADR-0053): conflicts among open proposals, review requests routed to
  // the engineer, and the engineer's verdict sent to the author (then discarding, when asked).
  weftConflicts: () => call<import("./shell/activity").WeftConflict[]>("weft_conflicts"),
  weftEngineerQueue: () => call<import("./shell/activity").EngineerRequest[]>("weft_engineer_queue"),
  weftEngineerVerdict: (proposalId: string, verdict: "approve" | "request_changes" | "reject", body: string, discard: boolean) =>
    call<unknown>("weft_engineer_verdict", { proposal_id: proposalId, verdict, body, discard }),
  // Approval requests (ADR-0131): deletions agents ask a person for, in every open project, and the decision.
  approvalRequests: () => call<import("./agents/approvals").ApprovalRequest[]>("approval_requests"),
  approvalDecide: (projectId: string, id: string, approve: boolean, note: string) => call<import("./agents/approvals").ApprovalRequest>("approval_decide", { project_id: projectId, id, approve, note }),
  projectFiles: (projectId: string, rel: string) => call<FileEntry[]>("project_files", { project_id: projectId, rel }),
  projectFileRead: (projectId: string, rel: string) => call<FileContent>("project_file_read", { project_id: projectId, rel }),
  projectFileCreate: (projectId: string, rel: string, isDir: boolean) =>
    call<FileEntry>("project_file_create", { project_id: projectId, rel, is_dir: isDir }),
  projectFileRename: (projectId: string, from: string, to: string) => call<void>("project_file_rename", { project_id: projectId, from, to }),
  projectGitStatus: (projectId: string) => call<GitStatus>("project_git_status", { project_id: projectId }),
  // Central resource profile (src-tauri/src/resources.rs): job limits, cache budget, 3D tier, scrollback.
  resourceProfile: () => call<ResourceProfile>("resource_profile"),
  performanceSettings: () => call<PerformanceSettings>("performance_settings"),
  setPerformanceSettings: (settings: PerformanceSettings) => call<ResourceProfile>("set_performance_settings", { settings }),
  projectFileDelete: (projectId: string, rel: string, recursive: boolean) =>
    call<void>("project_file_delete", { project_id: projectId, rel, recursive }),
  projectFileWriteBytes: (projectId: string, rel: string, bytes: number[]) =>
    call<import("./shell/files").FileEntry>("project_file_write_bytes", { project_id: projectId, rel, bytes }),
  projectFileReadDataUrl: (projectId: string, rel: string) =>
    call<string>("project_file_read_data_url", { project_id: projectId, rel }),
  // Settings › AI tools (src-tauri/src/agents.rs): locally installed coding-agent CLIs, probed with
  // their own commands; Connect registers eak-mcp through the tool's own CLI; Sign in and terminal
  // sessions open as tabs of the existing Terminal workspace.
  agentTools: () => call<ToolStatus[]>("agent_tools"),
  agentToolConnect: (tool: string) => call<ToolStatus>("agent_tool_connect", { tool }),
  agentToolDisconnect: (tool: string) => call<ToolStatus>("agent_tool_disconnect", { tool }),
  agentToolLogin: (tool: string) => call<TerminalSessionInfo>("agent_tool_login", { tool }),
  /** Run the vendor's own install command in a tab of the Terminal workspace. */
  agentToolInstall: (tool: string) => call<TerminalSessionInfo>("agent_tool_install", { tool }),
  /** How the install or sign-in in that terminal tab is going, checked with the tool itself. */
  agentSetupCheck: (tool: string, session: number, kind: "install" | "sign_in", already: boolean) =>
    call<{ state: "waiting" | "done" | "unverified" | "failed"; detail: string }>("agent_setup_check", { tool, session, kind, already }),
  agentToolLaunch: (tool: string, surface: AgentSurface, prompt: string | null) =>
    call<AgentSession>("agent_tool_launch", { tool, surface, prompt }),
  agentSessions: () => call<AgentSession[]>("agent_sessions"),
  agentSessionLog: (id: string, lines: number) => call<string>("agent_session_log", { id, lines }),
  agentToolStop: (id: string) => call<AgentSession>("agent_tool_stop", { id }),
  agentSessionRestart: (id: string) => call<AgentSession>("agent_session_restart", { id }),
  // Agents workspace (ADR-0058): the open project's WEFT journal, replayed (read only).
  weftState: () => call<import("./agents/weft").WeftView>("weft_state"),
  // Why the session index could not be written this run (ADR-0058), or null.
  agentSessionIndexError: () => call<string | null>("agent_session_index_error"),
  // What the Agents panel can work with now (ADR-0075): the start-up check, or a new one for
  // one agent (`tool`) or for all of them.
  agentReadiness: (refresh = false, tool: string | null = null) =>
    call<import("./agents/readiness").Readiness>("agent_readiness", { refresh, tool }),
  // Conversational orchestration (Phase 1-4).
  chatListConversations: (projectId: string | null, query?: string) =>
    call<import("./agents/chatTypes").ConversationSummary[]>("chat_list_conversations", {
      project_id: projectId,
      query: query ?? null,
    }),
  chatCreateConversation: (title?: string | null, providerId?: string | null, model?: string | null) =>
    call<import("./agents/chatTypes").Conversation>("chat_create_conversation", {
      title: title ?? null,
      provider_id: providerId ?? null,
      model: model ?? null,
    }),
  chatGetConversation: (id: string) =>
    call<import("./agents/chatTypes").Conversation>("chat_get_conversation", { id }),
  chatRenameConversation: (id: string, title: string) =>
    call<import("./agents/chatTypes").ConversationSummary>("chat_rename_conversation", { id, title }),
  chatDeleteConversation: (id: string) =>
    call<void>("chat_delete_conversation", { id }),
  chatSetModel: (id: string, providerId: string | null, model: string | null) =>
    call<import("./agents/chatTypes").ConversationSummary>("chat_set_model", {
      id,
      provider_id: providerId,
      model,
    }),
  chatSetMode: (id: string, mode: import("./agents/chatTypes").AgentMode) =>
    call<import("./agents/chatTypes").ConversationSummary>("chat_set_mode", { id, mode }),
  chatSetLeadAgent: (id: string, leadAgent: string) =>
    call<import("./agents/chatTypes").ConversationSummary>("chat_set_lead_agent", {
      id,
      lead_agent: leadAgent,
    }),
  chatSendMessage: (
    conversationId: string,
    prompt: string,
    providerId?: string | null,
    model?: string | null,
    mode?: import("./agents/chatTypes").AgentMode | null,
    connectTools?: boolean,
    withoutTools?: boolean,
    ownSignIn?: boolean,
  ) =>
    call<import("./agents/chatTypes").ChatSendResult>("chat_send_message", {
      conversation_id: conversationId,
      prompt,
      provider_id: providerId ?? null,
      model: model ?? null,
      mode: mode ?? null,
      connect_tools: connectTools ?? null,
      without_tools: withoutTools ?? null,
      own_sign_in: ownSignIn ?? null,
    }),
  chatStopGeneration: (conversationId: string) =>
    call<boolean>("chat_stop_generation", { conversation_id: conversationId }),
  projectMemoryGet: (projectId: string) =>
    call<import("./agents/chatTypes").ProjectMemory>("project_memory_get", { project_id: projectId }),
  projectMemorySave: (memory: import("./agents/chatTypes").ProjectMemory) =>
    call<import("./agents/chatTypes").ProjectMemory>("project_memory_save", { memory }),
};

/** Plain words for a command's name in messages: "SetDesignRules" → "Set design rules". */
export const commandLabel = (command: string): string =>
  command === "Batch" ? "Change" : command.replace(/([a-z0-9])([A-Z])/g, (_, a: string, b: string) => `${a} ${b.toLowerCase()}`);

export function describeError(e: CommandError): string {
  const m = e.message;
  if (typeof m === "string") return `${e.code}: ${m}`;
  if (m && typeof m === "object") return `${e.code}: ${JSON.stringify(m)}`;
  return e.code;
}
