// Agents workspace (M2.1/M2.2, docs/product/EAK_AGENT_WORKSPACE_SPEC.md, ADR-0058): the control
// room for agent work on the open project. Context bar · roster (Conversations, Needs you, Agents,
// Tasks, Sessions) · work surface for the selection · inspector · activity timeline.
//
// It opens on one composer whose agent is already chosen (ADR-0075, ./readiness.ts). The rest reads
// only what EAK recorded: the agents' message journal (`weft_state`), the engineer's review queue
// and conflicts (ADR-0053), the activity timeline, and the AI tools' sessions (ADR-0054). A
// capability that does not exist yet (interrupt or resume a session, create a task) is said to be
// unavailable, with the reason; nothing here is simulated. It polls files while shown, never a model.
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { api } from "../api";
import { EmptyState, Pill } from "../design/ui";
import { ModelSettings, type ConnectStart } from "../ModelSettings";
import type { AiProposal, AiStep } from "../types";
import { eventText, SESSION_STATE_LABEL, type AgentSession } from "../settings/aiTools";
import { actorName, kindLabel, type ActivityItem, type EngineerRequest, type WeftConflict } from "../shell/activity";
import { ProposalReviewDialog } from "../shell/ProposalReviewDialog";
import {
  CHAT,
  clock,
  CONTRACT_GAPS,
  delivery,
  inProject,
  matches,
  MESSAGE_KIND_LABEL,
  needsYou,
  OVERVIEW,
  permissionText,
  revisionText,
  selectionKey,
  SESSION_TONE,
  sessionOf,
  stopBlocker,
  TASK_STATUS_LABEL,
  TASK_TONE,
  taskTree,
  threadOf,
  who,
  type NeedsYou,
  type Selection,
} from "./agentsModel";
import { IDLE, reduceStream, WAITING, type StreamingState } from "./chatStream";
import { ConversationList } from "./ConversationList";
import { AGENT_MODES, ConversationPanel, TASK_TONE_MAP, type ChatError, type StepStates } from "./ConversationPanel";
import type { AgentMode, ChatAttachment, ChatEventPayload, Conversation, ConversationSummary, OrchestratedTask } from "./chatTypes";
import { MemoryPanel } from "./MemoryPanel";
import { SignInDialog } from "./SignInDialog";
import { backendOf, canSendWithoutTools, choosePick, cliTool, hasConsent, lastPick, modelOf, rememberPick, usesOwnSignIn, type AgentPick, type CliRef } from "./readiness";
import { useReadiness } from "./useReadiness";
import type { WeftMessageView, WeftView } from "./weft";
import "./agents.css";

/** How often the journals and sessions are re-read while the workspace is shown. */
export const POLL_MS = 2000;
const NO_PROJECT = "No project is open: agent messages, tasks and the activity timeline belong to a project. Sessions are listed in the roster.";
const message = (e: unknown) => String(e instanceof Error ? e.message : e).replace(/^Error: /, "");
const secs = (s: number) => (s ? new Date(s * 1000).toLocaleString() : "—");

interface Props {
  active: boolean;
  projectId: string | null;
  projectName: string | null;
  projectDir: string | null;
  /** Opens Model settings (providers and models), when the shell offers it. */
  openModelSettings?: () => void;
  /** Shows another top-level workspace (the Terminal), when the shell offers it. */
  showWorkspace?: (id: string) => void;
}

function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="facts ag-facts">
      {rows.map(([k, v]) => (
        <div className="fact" key={k}>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </div>
      ))}
    </dl>
  );
}

export function AgentsWorkspace({ active, projectId, projectName, projectDir, openModelSettings, showWorkspace }: Props) {
  const [weft, setWeft] = useState<WeftView | null>(null);
  const [indexError, setIndexError] = useState<string | null>(null);
  const [queue, setQueue] = useState<EngineerRequest[]>([]);
  const [conflicts, setConflicts] = useState<WeftConflict[]>([]);
  const [activity, setActivity] = useState<ActivityItem[]>([]);
  const [readErrors, setReadErrors] = useState<string[]>([]);
  const [sessions, setSessions] = useState<AgentSession[]>([]);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [sel, setSel] = useState<Selection>(CHAT);
  const [filter, setFilter] = useState("");
  const [thisProject, setThisProject] = useState(true);
  const [activityOpen, setActivityOpen] = useState(true);
  const [log, setLog] = useState<{ id: string; text: string; error: string | null } | null>(null);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [review, setReview] = useState<string | null>(null);
  const filterRef = useRef<HTMLInputElement>(null);

  // Conversational orchestration state
  const [conversations, setConversations] = useState<ConversationSummary[]>([]);
  const [activeConv, setActiveConv] = useState<Conversation | null>(null);
  const [convSearch, setConvSearch] = useState("");
  const [convProjectOnly, setConvProjectOnly] = useState(true);
  const [picked, setPicked] = useState<AgentPick | null>(null);
  const [connect, setConnect] = useState<ConnectStart | null>(null);
  /** "Sign in or connect" is open. */
  const [ways, setWays] = useState(false);
  const [selectedLeadAgent, setSelectedLeadAgent] = useState("lead");
  const [selectedMode, setSelectedMode] = useState<AgentMode>("manual");
  const [chatError, setChatError] = useState<ChatError | null>(null);
  const [proposalsById, setProposalsById] = useState<Record<number, AiProposal>>({});
  const [stepStates, setStepStates] = useState<StepStates>({});
  const [busyStepId, setBusyStepId] = useState<number | null>(null);
  const [chatEvents, setChatEvents] = useState<ActivityItem[]>([]);
  const [streaming, setStreaming] = useState<StreamingState>(IDLE);
  const [selectedOrchTask, setSelectedOrchTask] = useState<OrchestratedTask | null>(null);

  const agentsReady = useReadiness(active, (end) => setNotice({ ok: end.phase !== "failed", text: end.kind === "provider" ? `${end.label}: ${end.detail}` : end.detail }));
  const { readiness, recheck } = agentsReady;
  const summary = activeConv?.summary;
  const pick = choosePick(
    readiness,
    picked,
    summary?.provider_id && activeConv?.messages.length ? { backend: summary.provider_id, model: summary.model ?? "" } : null,
    lastPick(),
  );
  const backend = backendOf(readiness, pick?.backend);
  const model = modelOf(backend, pick);
  const failChat = (e: unknown, retry = false) => setChatError({ text: message(e), retry });

  const loadProject = useCallback(async () => {
    if (!projectId) {
      setWeft(null);
      setQueue([]);
      setConflicts([]);
      setActivity([]);
      setReadErrors([]);
      return;
    }
    const [w, q, c, a] = await Promise.allSettled([api.weftState(), api.weftEngineerQueue(), api.weftConflicts(), api.activityTimeline()]);
    const errors: string[] = [];
    // A failed read shows its error and no stale list as if it were current.
    if (w.status === "fulfilled") {
      setWeft(w.value);
    } else {
      setWeft(null);
      errors.push(`Agent messages: ${message(w.reason)}`);
    }
    if (q.status === "fulfilled") {
      setQueue(Array.isArray(q.value) ? q.value : []);
    } else {
      setQueue([]);
      errors.push(`Review queue: ${message(q.reason)}`);
    }
    if (c.status === "fulfilled") {
      setConflicts(Array.isArray(c.value) ? c.value : []);
    } else {
      setConflicts([]);
      errors.push(`Conflicts: ${message(c.reason)}`);
    }
    if (a.status === "fulfilled") {
      setActivity(Array.isArray(a.value) ? a.value : []);
    } else {
      setActivity([]);
      errors.push(`Activity: ${message(a.reason)}`);
    }
    setReadErrors(errors);
  }, [projectId]);

  const loadSessions = useCallback(async () => {
    try {
      const s = await api.agentSessions();
      setSessions(Array.isArray(s) ? s : []);
      setSessionsError(null);
    } catch (e) {
      setSessions([]);
      setSessionsError(message(e));
    }
    // A session index EAK could not write is said, not hidden (ADR-0058).
    try {
      setIndexError((await api.agentSessionIndexError()) ?? null);
    } catch (e) {
      setIndexError(`EAK could not check its session index: ${message(e)}`);
    }
  }, []);

  const loadConversations = useCallback(async () => {
    try {
      const list = await api.chatListConversations(
        convProjectOnly && projectId ? projectId : null,
        convSearch.trim() || undefined,
      );
      const next = Array.isArray(list) ? list : [];
      setConversations(next);
      if (sel.kind === "conversation" && sel.id === null && next.length > 0) {
        try {
          const full = await api.chatGetConversation(next[0].id);
          setActiveConv(full);
          setSel({ kind: "conversation", id: full.summary.id });
          setSelectedLeadAgent(full.summary.lead_agent || "lead");
          setSelectedMode(full.summary.agent_mode || "manual");
        } catch {
          // Keep empty new conversation ready
        }
      }
    } catch {
      // Conversational IPC may be unmocked in legacy tests
    }
  }, [convProjectOnly, convSearch, projectId, sel]);

  const refresh = useCallback(async () => {
    await Promise.all([loadProject(), loadSessions(), loadConversations()]);
  }, [loadProject, loadSessions, loadConversations]);

  // Listen to real-time streaming and orchestration events from eak://chat-event
  useEffect(() => {
    if (!active) return undefined;
    let unlisten: (() => void) | undefined;
    void listen<ChatEventPayload>("eak://chat-event", (ev) => {
      const p = ev.payload;
      if (!p) return;
      if (projectId && p.project_id && p.project_id !== projectId) return;
      const k = p.event;
      const pushActivity = (kind: string, summary: string, actor = "agent:lead") => {
        setChatEvents((prev) => [
          ...prev.slice(-99),
          {
            ts_ms: Date.now(),
            source: "weft",
            actor,
            kind,
            summary,
            revision_before: null,
            revision_after: null,
            op_id: null,
            proposal_id: null,
            task_id: null,
            objects: [],
            errors: null,
            warnings: null,
          },
        ]);
      };
      setStreaming((s) => reduceStream(s, k));
      if (k.type === "run_started") {
        pushActivity("run_started", k.tasks.length > 0 ? `Working (${k.domain}): ${k.tasks.length} task(s)` : `Working (${k.domain})`);
      } else if (k.type === "tool_call_started") {
        pushActivity("tool_call", `Running ${k.name}`);
      } else if (k.type === "proposal_created") {
        setProposalsById((prev) => ({ ...prev, [k.proposal.id]: k.proposal }));
        pushActivity("proposal", `Proposed ${k.proposal.steps.length} step(s)`);
      } else if (k.type === "run_completed") {
        setActiveConv(k.conversation);
        setChatError(null);
        void loadConversations();
      } else if (k.type === "run_cancelled") {
        setActiveConv(k.conversation);
        pushActivity("cancelled", "Generation stopped by user");
        void loadConversations();
      } else if (k.type === "run_failed") {
        setActiveConv(k.conversation);
        // The answer to the send may already have said more than this.
        setChatError((prev) => (prev?.auth ? prev : { text: k.error, retry: true }));
        pushActivity("error", k.error);
        void loadConversations();
      }
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      if (unlisten) unlisten();
    };
  }, [active, projectId, loadConversations]);

  // Re-read while shown; nothing runs while another workspace is shown.
  useEffect(() => {
    if (!active) return undefined;
    let running = false;
    const tick = async () => {
      if (running) return;
      running = true;
      try {
        await refresh();
      } finally {
        running = false;
      }
    };
    void tick();
    const t = window.setInterval(() => void tick(), POLL_MS);
    return () => window.clearInterval(t);
  }, [active, refresh]);

  const selSession = sel.kind === "session" ? (sessions.find((s) => s.id === sel.id) ?? null) : null;
  const selSessionId = selSession?.id ?? null;
  const selRunning = selSession?.state === "running";
  // The selected session's log; a live tail while it runs.
  useEffect(() => {
    if (!selSessionId) return undefined;
    let live = true;
    const read = () =>
      api.agentSessionLog(selSessionId, 200).then(
        (text) => {
          if (live) setLog({ id: selSessionId, text, error: null });
        },
        (e) => {
          if (live) setLog({ id: selSessionId, text: "", error: message(e) });
        },
      );
    void read();
    const t = selRunning && active ? window.setInterval(() => void read(), POLL_MS) : null;
    return () => {
      live = false;
      if (t !== null) window.clearInterval(t);
    };
  }, [selSessionId, selRunning, active]);

  /** Run one action; its text (or error) is the notice, then everything is re-read. */
  const act = async (key: string, run: () => Promise<string>) => {
    setBusy(key);
    setNotice(null);
    try {
      setNotice({ ok: true, text: await run() });
    } catch (e) {
      setNotice({ ok: false, text: message(e) });
    } finally {
      setBusy(null);
      void refresh();
    }
  };

  // The engineer's answer goes to the proposal's author as an agent message, then the proposal is
  // discarded (weft::engineer_verdict, ADR-0053). Nothing here applies a proposal.
  const verdict = (id: string, v: "request_changes" | "reject", body: string, done: string) =>
    act(`verdict:${id}`, async () => {
      await api.weftEngineerVerdict(id, v, body, true);
      return done;
    });

  const revision = weft?.revision ?? null;
  const dir = weft?.project_dir ?? projectDir;
  const needs = needsYou(weft, queue, conflicts, sessions.filter((s) => inProject(s, dir)));
  const agents = (weft?.agents ?? []).filter((a) => matches(filter, a.card.id, a.card.name, a.card.tool, a.card.model));
  const taskTitles = (ids: string[]) => ids.map((id) => weft?.tasks.find((t) => t.task.id === id)?.task.title ?? id).join(", ");
  const tree = taskTree(weft?.tasks ?? []);
  const tasks = tree.filter((r) => matches(filter, r.task.task.id, r.task.task.title, r.task.task.owner, r.task.task.status));
  const shownSessions = sessions.filter((s) => (!thisProject || inProject(s, dir)) && matches(filter, s.id, s.label, s.tool, s.state, s.prompt));
  const messages = weft?.messages ?? [];
  const off = busy !== null;

  const select = (s: Selection) => {
    setSel(s);
    setNotice(null);
  };
  const isSel = (s: Selection) => selectionKey(s) === selectionKey(sel);
  const row = (s: Selection, body: ReactNode, label: string) => (
    <button type="button" className={isSel(s) ? "ag-row on" : "ag-row"} data-roster-row={selectionKey(s)} aria-current={isSel(s) ? "true" : undefined} aria-label={label} onClick={() => select(s)}>
      {body}
    </button>
  );

  // Keyboard: "/" focuses the filter, Escape goes back to the overview (or clears the filter),
  // ↑/↓ move between roster rows. Keys typed into a field stay there.
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (review || connect) return;
    const t = e.target as HTMLElement;
    const typing = t.tagName === "INPUT" || t.tagName === "TEXTAREA";
    if (typing) {
      if (e.key === "Escape" && t === filterRef.current && filter) setFilter("");
      return;
    }
    if (e.key === "/") {
      e.preventDefault();
      filterRef.current?.focus();
    } else if (e.key === "Escape") {
      select(OVERVIEW);
    } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && t.dataset.rosterRow) {
      const rows = [...e.currentTarget.querySelectorAll<HTMLButtonElement>("[data-roster-row]")];
      const next = rows[rows.indexOf(t as HTMLButtonElement) + (e.key === "ArrowDown" ? 1 : -1)];
      if (next) {
        e.preventDefault();
        next.focus();
      }
    }
  };

  const reviewActions = (pid: string) => (
    <span className="ag-actions">
      <button type="button" className="primary" disabled={off || !projectId} title={!projectId ? "Open the project first" : "Open EAK's review of this proposal (Apply is there)"} onClick={() => setReview(pid)}>
        Review proposal
      </button>
      <button
        type="button"
        disabled={off}
          title="Discard it and ask its agent to propose again on the current revision"
          onClick={() => void verdict(pid, "request_changes", `Propose again on revision ${revision ?? "now"}.`, `Proposal sent back: discarded, and its agent was asked to propose again.`)}
      >
        Request changes
      </button>
      <button type="button" disabled={off} title="Discard it and tell its agent" onClick={() => void verdict(pid, "reject", "Rejected by the engineer.", `Proposal rejected: discarded, and its agent was told.`)}>
        Reject
      </button>
    </span>
  );

  const needsRow = (n: NeedsYou) => (
    <li key={n.key} className="ag-need" data-need={n.kind}>
      <span className="ag-need-text">
        <strong>{n.title}</strong>
        <span className="muted">{n.detail}</span>
      </span>
      {n.proposalId && reviewActions(n.proposalId)}
      {n.select && !n.proposalId && (
        <button type="button" onClick={() => select(n.select!)}>
          Open
        </button>
      )}
    </li>
  );

  const thread = (ms: WeftMessageView[], empty: string) =>
    ms.length === 0 ? (
      <p className="muted">{empty}</p>
    ) : (
      <ol className="ag-thread" aria-label="Messages">
        {ms.map((m) => {
          const d = delivery(m, messages);
          return (
            <li key={m.seq} data-message={m.message.kind}>
              <div className="ag-msg-head">
                <Pill tone={m.message.kind === "blocker" ? "warn" : m.message.kind === "review_request" ? "info" : "neutral"}>{MESSAGE_KIND_LABEL[m.message.kind]}</Pill>
                <span>
                  {who(m.message.from)} → {who(m.message.to)}
                </span>
                <span className="muted">
                  {clock(m.ts_ms)} · r{m.revision}
                </span>
              </div>
              {m.message.body && <p className="ag-msg-body">{m.message.body}</p>}
              <div className="ag-msg-meta muted">
                {m.message.verdict && <span>verdict: {m.message.verdict.replace("_", " ")} · </span>}
                {m.message.status && <span>status: {TASK_STATUS_LABEL[m.message.status]} · </span>}
                {m.message.proposal_id && <span title={m.message.proposal_id}>with a proposal · </span>}
                <span data-delivery={d.answered === null ? "none" : d.answered ? "answered" : "awaiting"}>{d.text}</span>
              </div>
            </li>
          );
        })}
      </ol>
    );

  const taskRow = (id: string, title: string, extra: ReactNode) => <li key={id}>{row({ kind: "task", id }, <><span>{title}</span>{extra}</>, `Task ${title}`)}</li>;

  // ---- Conversational orchestration handlers -----------------------------------------------
  const openConversation = async (id: string) => {
    setChatError(null);
    setSelectedOrchTask(null);
    try {
      const conv = await api.chatGetConversation(id);
      setActiveConv(conv);
      setSel({ kind: "conversation", id: conv.summary.id });
      setPicked(null);
      setSelectedLeadAgent(conv.summary.lead_agent || "lead");
      setSelectedMode(conv.summary.agent_mode || "manual");
    } catch (e) {
      failChat(e);
    }
  };

  const handleNewConversation = async () => {
    setChatError(null);
    setSelectedOrchTask(null);
    try {
      const conv = await api.chatCreateConversation(null, pick?.backend ?? null, model || null);
      setPicked(null);
      setActiveConv(conv);
      setSel({ kind: "conversation", id: conv.summary.id });
      await loadConversations();
    } catch (e) {
      failChat(e);
    }
  };

  const handleAttachFiles = async (files: FileList | File[]): Promise<ChatAttachment[]> => {
    if (!projectId) return [];
    const added: ChatAttachment[] = [];
    for (const file of Array.from(files)) {
      const relName = ((file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name).replace(/^\/+/, "");
      const dest = `attachments/${relName}`;
      const buf = new Uint8Array(await file.arrayBuffer());
      await api.projectFileWriteBytes(projectId, dest, Array.from(buf));
      let textPreview: string | undefined;
      if (/^(text\/|application\/(json|xml|javascript|typescript|x-yaml))/.test(file.type) || /\.(md|txt|json|yaml|yml|csv|ts|tsx|rs|c|cpp|h|hpp|py|kicad_.*|toml|ini|cfg)$/i.test(file.name)) {
        try {
          const decoded = new TextDecoder("utf-8", { fatal: true }).decode(buf.slice(0, 8192));
          textPreview = decoded.length > 4000 ? `${decoded.slice(0, 4000)}\n...[truncated]` : decoded;
        } catch {
          /* binary */
        }
      }
      added.push({
        name: file.name,
        relPath: dest,
        size: file.size,
        mimeType: file.type || "application/octet-stream",
        textPreview,
      });
    }
    return added;
  };

  const renameConversation = async (id: string, title: string) => {
    try {
      const renamed = await api.chatRenameConversation(id, title);
      setActiveConv((c) => (c?.summary.id === id ? { ...c, summary: { ...c.summary, title: renamed.title } } : c));
      await loadConversations();
    } catch (e) {
      failChat(e);
    }
  };

  const deleteConversation = async (id: string) => {
    try {
      await api.chatDeleteConversation(id);
      if (activeConv?.summary.id === id) {
        setActiveConv(null);
        setPicked(null);
        setSel(CHAT);
      }
      await loadConversations();
    } catch (e) {
      failChat(e);
    }
  };

  /** Send with the chosen agent. False = nothing was sent, so the composer keeps the text. */
  const handleSendChat = async (text: string, attachments?: ChatAttachment[], withoutTools = false): Promise<boolean> => {
    setChatError(null);
    setSelectedOrchTask(null);
    let promptText = text;
    if (attachments && attachments.length > 0) {
      const attLines = attachments.map((a) => {
        const header = `- ${a.relPath || a.name} (${a.mimeType}, ${a.size} bytes)`;
        return a.textPreview ? `${header}\n\`\`\`\n${a.textPreview}\n\`\`\`` : `${header} — use read_project_file to inspect`;
      });
      promptText = `${text}\n\n[Attached project files]\n${attLines.join("\n")}`;
    }
    let convId = activeConv?.summary.id ?? (sel.kind === "conversation" ? sel.id : null);
    const tool = cliTool(pick?.backend);
    try {
      if (!convId) {
        const created = await api.chatCreateConversation(null, pick?.backend ?? null, model || null);
        convId = created.summary.id;
        if (selectedLeadAgent !== "lead") await api.chatSetLeadAgent(convId, selectedLeadAgent);
        setActiveConv(created);
        setSel({ kind: "conversation", id: convId });
      }
      setStreaming(WAITING);
      const res = await api.chatSendMessage(convId, promptText, pick?.backend ?? null, model || null, tool ? "manual" : selectedMode, tool !== null && !withoutTools && hasConsent(tool), withoutTools, tool !== null && usesOwnSignIn(tool));
      if (pick) rememberPick({ backend: pick.backend, model });
      setActiveConv(res.conversation);
      if (res.proposal) {
        const prop = res.proposal;
        setProposalsById((prev) => ({ ...prev, [prop.id]: prop }));
      }
      setStreaming((s) => ({ ...s, active: false }));
      if (res.auth_failure) setChatError({ text: res.run.error ?? "Sign-in refused", retry: true, auth: res.auth_failure });
      // A CLI that failed may have been signed out meanwhile.
      if (tool && res.run.status === "failed") void recheck(tool);
      await loadConversations();
      await loadProject();
      return true;
    } catch (e) {
      setStreaming((s) => ({ ...s, active: false }));
      // Was the message stored before it failed? Then it can be retried; else it goes back to the composer.
      const conv = convId ? await api.chatGetConversation(convId).catch(() => null) : null;
      const lastUser = [...(conv?.messages ?? [])].reverse().find((m) => m.role === "user");
      const stored = lastUser?.text.trim() === promptText.trim() && conv?.messages.length !== activeConv?.messages.length;
      if (conv) setActiveConv(conv);
      failChat(e, stored);
      if (tool) void recheck(tool);
      return stored;
    }
  };

  const handleStopChat = async () => {
    const convId = activeConv?.summary.id;
    if (!convId) return;
    try {
      await api.chatStopGeneration(convId);
    } catch (e) {
      failChat(e);
    }
  };

  const handleRetryChat = async () => {
    // Without agreement, the turn that is tried again was sent without EAK's tools.
    const cli = cliTool(pick?.backend ?? null);
    const withoutTools = cli !== null && canSendWithoutTools(cli) && !hasConsent(cli);
    const msgs = activeConv?.messages ?? [];
    const lastMsg = msgs[msgs.length - 1];
    const hadProgress =
      lastMsg?.role === "assistant" &&
      ((lastMsg.tool_calls?.length ?? 0) > 0 ||
        (lastMsg.revision_after ?? 0) > (lastMsg.revision_before ?? 0));
    if (hadProgress) {
      await handleSendChat(
        "Continue from where the interrupted turn left off without repeating already completed steps.",
        undefined,
        withoutTools,
      );
      return;
    }
    const lastUser = [...msgs].reverse().find((m) => m.role === "user");
    // Refused before it was sent: the message is still in the conversation, so it can be tried again.
    if (lastUser && !(await handleSendChat(lastUser.text, undefined, withoutTools))) setChatError((e) => e && { ...e, retry: true });
  };

  /** Again without the key variables. Signed out: the composer now offers the sign-in, and the card stays for the retry. */
  const retryWithSignIn = async () => {
    if (backendOf(readiness, pick?.backend)?.ready) await handleRetryChat();
  };

  const handlePick = async (next: AgentPick) => {
    setChatError(null);
    setPicked(next);
    rememberPick(next);
    if (activeConv) {
      try {
        const sum = await api.chatSetModel(activeConv.summary.id, next.backend, next.model || null);
        setActiveConv((c) => (c ? { ...c, summary: sum } : c));
      } catch (e) {
        failChat(e);
      }
    }
  };

  const signIn = (cli: CliRef) =>
    act(`login:${cli.tool}`, async () => {
      await agentsReady.signIn(cli);
      showWorkspace?.("terminal");
      return `${cli.label} sign-in opened in the Terminal workspace. Finish it there: EAK notices by itself when you are signed in.`;
    });

  const openInTerminal = (cli: CliRef) =>
    act(`terminal:${cli.tool}`, async () => {
      const v = await api.agentToolLaunch(cli.tool, "terminal", null);
      showWorkspace?.("terminal");
      return `${v.label} session ${v.id} started in a new tab of the Terminal workspace`;
    });

  const handleSelectLeadAgent = async (role: string) => {
    setSelectedLeadAgent(role);
    if (activeConv) {
      try {
        const sum = await api.chatSetLeadAgent(activeConv.summary.id, role);
        setActiveConv((c) => (c ? { ...c, summary: sum } : c));
      } catch (e) {
        failChat(e);
      }
    }
  };

  const handleSelectMode = async (mode: AgentMode) => {
    setSelectedMode(mode);
    if (activeConv) {
      try {
        const sum = await api.chatSetMode(activeConv.summary.id, mode);
        setActiveConv((c) => (c ? { ...c, summary: sum } : c));
      } catch (e) {
        failChat(e);
      }
    }
  };

  const handleAcceptStep = async (step: AiStep) => {
    setBusyStepId(step.id);
    try {
      const resp = await api.aiAccept(step.id);
      if (resp.accepted) {
        setStepStates((prev) => ({
          ...prev,
          [step.id]: {
            status: "applied",
            opId: resp.op_id,
            message: `Applied. The project is now at revision ${resp.revision_after}.`,
          },
        }));
        setNotice({ ok: true, text: `Change applied. The project is now at revision ${resp.revision_after}.` });
        await loadProject();
      } else {
        setStepStates((prev) => ({
          ...prev,
          [step.id]: {
            status: "error",
            message: resp.error ? `${resp.error.code}: ${JSON.stringify(resp.error.message)}` : "Rejected by engine",
          },
        }));
      }
    } catch (e) {
      setStepStates((prev) => ({
        ...prev,
        [step.id]: { status: "error", message: message(e) },
      }));
    } finally {
      setBusyStepId(null);
    }
  };

  const handleRejectStep = async (step: AiStep) => {
    setBusyStepId(step.id);
    try {
      await api.aiReject(step.id);
      setStepStates((prev) => ({
        ...prev,
        [step.id]: { status: "rejected", message: "Discarded; project unchanged" },
      }));
    } catch (e) {
      failChat(e);
    } finally {
      setBusyStepId(null);
    }
  };

  const handleRollbackStep = async (stepId: number, opId: string) => {
    setBusyStepId(stepId);
    try {
      const resp = await api.aiRollback(opId);
      if (resp.accepted) {
        setStepStates((prev) => ({
          ...prev,
          [stepId]: { status: "rejected", message: `Undone. The project is now at revision ${resp.revision_after}.` },
        }));
        setNotice({ ok: true, text: `Change undone. The project is now at revision ${resp.revision_after}.` });
        await loadProject();
      }
    } catch (e) {
      failChat(e);
    } finally {
      setBusyStepId(null);
    }
  };

  // ---- Work surface ------------------------------------------------------------------------
  const surfaceFor = (): ReactNode => {
    if (sel.kind === "conversation") {
      return (
        <ConversationPanel
          conversation={activeConv}
          projectId={projectId}
          projectName={projectName}
          projectDir={projectDir}
          projectRevision={revision}
          agents={agentsReady}
          pick={pick}
          selectedLeadAgent={selectedLeadAgent}
          selectedMode={selectedMode}
          streaming={streaming}
          error={chatError}
          proposalsById={proposalsById}
          stepStates={stepStates}
          busyStepId={busyStepId}
          onPick={(p) => void handlePick(p)}
          onSelectLeadAgent={(r) => void handleSelectLeadAgent(r)}
          onSelectMode={(m) => void handleSelectMode(m)}
          onSignIn={(c) => void signIn(c)}
          onConnect={setConnect}
          onOpenInTerminal={(c) => void openInTerminal(c)}
          showTerminal={showWorkspace && (() => showWorkspace("terminal"))}
          onReviewProposal={setReview}
          onAttachFiles={handleAttachFiles}
          onSend={handleSendChat}
          onStop={handleStopChat}
          onRetry={handleRetryChat}
          onRetryWithSignIn={retryWithSignIn}
          onAcceptStep={handleAcceptStep}
          onRejectStep={handleRejectStep}
          onRollbackStep={handleRollbackStep}
          onNewConversation={handleNewConversation}
        />
      );
    }
    if (sel.kind === "overview") {
      return (
        <>
          <h2>Overview</h2>
          {!projectId && <EmptyState title="No project open">{NO_PROJECT}</EmptyState>}
          <section className="ag-block" aria-label="Needs you now">
            <h3>Needs you</h3>
            {needs.length === 0 ? <p className="muted">Nothing waits on you: no review request, conflict, blocked task or failed session in this project.</p> : <ul className="ag-needs">{needs.map(needsRow)}</ul>}
          </section>
          <section className="ag-block" aria-label="Task graph">
            <h3>Task graph</h3>
            {tree.length === 0 ? (
              <p className="muted">No task in this project yet. Agents that work together hand tasks to each other; EAK does not invent tasks for them.</p>
            ) : (
              <table className="ag-table" aria-label="Tasks">
                <thead>
                  <tr>
                    <th>Task</th>
                    <th>Status</th>
                    <th>Owner</th>
                    <th>Waits on</th>
                    <th>Revision</th>
                  </tr>
                </thead>
                <tbody>
                  {tree.map(({ task: t, depth }) => (
                    <tr key={t.task.id} data-task={t.task.id}>
                      <td style={{ paddingLeft: `calc(${depth} * var(--s-2) + var(--s-1))` }}>
                        <button type="button" className="ag-link" onClick={() => select({ kind: "task", id: t.task.id })}>
                          {t.task.title}
                        </button>
                      </td>
                      <td>
                        <Pill tone={TASK_TONE[t.task.status]}>{TASK_STATUS_LABEL[t.task.status]}</Pill>
                        {t.ready && <span className="muted"> ready</span>}
                      </td>
                      <td>{who(t.task.owner)}</td>
                      <td>{t.waiting_on.length ? taskTitles(t.waiting_on) : "—"}</td>
                      <td className="muted">{revision === null ? `r${t.created_revision}` : revisionText(t.created_revision, revision)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
          <section className="ag-block" aria-label="Recent messages">
            <h3>Recent messages</h3>
            {thread(messages.slice(-8), "No agent message in this project yet.")}
          </section>
        </>
      );
    }
    if (sel.kind === "agent") {
      const a = weft?.agents.find((x) => x.card.id === sel.id) ?? null;
      const owned = (weft?.tasks ?? []).filter((t) => t.task.owner === sel.id);
      const delegated = (weft?.tasks ?? []).filter((t) => t.task.created_by === sel.id);
      const s = a ? sessionOf(a, sessions) : null;
      return (
        <>
          <h2>{who(sel.id)}</h2>
          {!a && <EmptyState title="Not registered in this project">{sel.id} sent or was named in a message but has no registration in the agent message log.</EmptyState>}
          {s && (
            <p>
              Started from EAK as session{" "}
              <button type="button" className="ag-link" onClick={() => select({ kind: "session", id: s.id })}>
                {s.id}
              </button>{" "}
              <Pill tone={SESSION_TONE[s.state]}>{SESSION_STATE_LABEL[s.state]}</Pill>
            </p>
          )}
          <section className="ag-block" aria-label="Tasks it owns">
            <h3>Owns</h3>
            {owned.length === 0 ? <p className="muted">No task delegated to it.</p> : <ul className="ag-list">{owned.map((t) => taskRow(t.task.id, t.task.title, <Pill tone={TASK_TONE[t.task.status]}>{TASK_STATUS_LABEL[t.task.status]}</Pill>))}</ul>}
          </section>
          <section className="ag-block" aria-label="Tasks it delegated">
            <h3>Delegated</h3>
            {delegated.length === 0 ? <p className="muted">It has not delegated a task.</p> : <ul className="ag-list">{delegated.map((t) => taskRow(t.task.id, t.task.title, <span className="muted">to {who(t.task.owner)}</span>))}</ul>}
          </section>
          <section className="ag-block" aria-label="Agent messages">
            <h3>Messages</h3>
            {thread(threadOf(sel, messages), "No message from or to this agent.")}
          </section>
        </>
      );
    }
    if (sel.kind === "task") {
      const t = weft?.tasks.find((x) => x.task.id === sel.id) ?? null;
      if (!t) return <EmptyState title="Task not found">No task {sel.id} in this project's agent message log.</EmptyState>;
      const children = (weft?.tasks ?? []).filter((x) => x.task.parent === t.task.id);
      const ms = threadOf(sel, messages);
      const proposals = [...new Set(ms.map((m) => m.message.proposal_id).filter((p): p is string => !!p))];
      const dep = (id: string) => weft?.tasks.find((x) => x.task.id === id);
      return (
        <>
          <h2>{t.task.title}</h2>
          <p>
            <Pill tone={TASK_TONE[t.task.status]}>{TASK_STATUS_LABEL[t.task.status]}</Pill> owned by{" "}
            <button type="button" className="ag-link" onClick={() => select({ kind: "agent", id: t.task.owner })}>
              {who(t.task.owner)}
            </button>
            , delegated by{" "}
            <button type="button" className="ag-link" onClick={() => select({ kind: "agent", id: t.task.created_by })}>
              {who(t.task.created_by)}
            </button>
          </p>
          <section className="ag-block" aria-label="Dependencies">
            <h3>Depends on</h3>
            {t.task.depends_on.length === 0 ? (
              <p className="muted">No dependency.</p>
            ) : (
              <ul className="ag-list">
                {t.task.depends_on.map((d) => {
                  const x = dep(d);
                  return taskRow(d, x?.task.title ?? d, x ? <Pill tone={TASK_TONE[x.task.status]}>{TASK_STATUS_LABEL[x.task.status]}</Pill> : null);
                })}
              </ul>
            )}
          </section>
          {children.length > 0 && (
            <section className="ag-block" aria-label="Sub-tasks">
              <h3>Sub-tasks</h3>
              <ul className="ag-list">{children.map((c) => taskRow(c.task.id, c.task.title, <Pill tone={TASK_TONE[c.task.status]}>{TASK_STATUS_LABEL[c.task.status]}</Pill>))}</ul>
            </section>
          )}
          {proposals.length > 0 && (
            <section className="ag-block" aria-label="Proposals">
              <h3>Proposals</h3>
              <ul className="ag-needs">
                {proposals.map((p) => (
                  <li key={p} className="ag-need">
                    <span className="ag-need-text">
                      <strong>{p}</strong>
                    </span>
                    <button type="button" disabled={off || !projectId} title={!projectId ? "Open the project first" : "Open EAK's review of this proposal"} onClick={() => setReview(p)}>
                      Review proposal
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          <section className="ag-block" aria-label="Task messages">
            <h3>Messages</h3>
            {thread(ms, "No message about this task.")}
          </section>
        </>
      );
    }
    if (sel.kind === "session") {
      const s = selSession;
      if (!s) return <EmptyState title="Session not found">No session {sel.id} in EAK's session index.</EmptyState>;
      const stop = stopBlocker(s);
      const shownLog = log?.id === s.id ? log : null;
      const terminalBlocker = !showWorkspace
        ? "The Terminal workspace is not available here"
        : s.from_earlier_run
          ? "Its terminal tab belonged to an earlier EAK run and closed with it"
          : s.state !== "running"
            ? "Its terminal tab is closed"
            : null;
      return (
        <>
          <h2>
            {s.label} · <code>{s.id}</code>
          </h2>
          <p>
            <Pill tone={SESSION_TONE[s.state]}>{SESSION_STATE_LABEL[s.state]}</Pill> <span className="muted">{s.detail}</span>
            {s.exit_code !== null && <span className="muted"> · exit {s.exit_code}</span>}
          </p>
          <section className="ag-block" aria-label="First message">
            <h3>First message</h3>
            <p className={s.prompt ? "ag-brief" : "muted"}>{s.prompt ?? "None: it started without a first message."}</p>
          </section>
          <div className="ag-actions">
            <button
              type="button"
              disabled={off || !!stop}
              title={stop ?? "Stop it: close its terminal tab or end its process"}
              onClick={() => void act(`stop:${s.id}`, async () => `${s.label} session: ${SESSION_STATE_LABEL[(await api.agentToolStop(s.id)).state]}`)}
            >
              Stop
            </button>
            <button
              type="button"
              disabled={off}
              title={s.state === "running" ? "Stop it and start it again with the same first message (a new session)" : "Start it again with the same agent, surface and first message (a new session)"}
              onClick={() =>
                void act(`restart:${s.id}`, async () => {
                  const v = await api.agentSessionRestart(s.id);
                  setSel({ kind: "session", id: v.id });
                  return `${v.label} started again as session ${v.id}`;
                })
              }
            >
              Restart
            </button>
            {s.surface === "terminal" && (
              <button type="button" disabled={!!terminalBlocker} title={terminalBlocker ?? "Show the Terminal workspace, where its tab runs"} onClick={() => showWorkspace?.("terminal")}>
                Show in Terminal
              </button>
            )}
          </div>
          <p className="muted">EAK cannot interrupt, resume or send a message to a session that is already running. To talk to an agent here, start a conversation.</p>
          <section className="ag-block" aria-label="Session events">
            <h3>Events</h3>
            {s.events.length === 0 ? (
              <p className="muted">{s.surface === "terminal" ? "A terminal session reports no parsed events; its output is in its tab." : "No event parsed from its stream yet."}</p>
            ) : (
              <ol className="ag-events">
                {s.events.map((e, i) => (
                  <li key={i}>{eventText(e)}</li>
                ))}
              </ol>
            )}
          </section>
          <section className="ag-block" aria-label="Session log">
            <h3>Log {s.state === "running" && <span className="muted">(live, every {POLL_MS / 1000} s)</span>}</h3>
            {shownLog?.error ? <p className="muted">{shownLog.error}</p> : <pre className="ag-log">{shownLog ? shownLog.text || "(no output yet)" : "Reading…"}</pre>}
          </section>
        </>
      );
    }
  };

  // ---- Inspector ---------------------------------------------------------------------------
  const inspectorFor = (): ReactNode => {
    if (sel.kind === "conversation") {
      const latestRun = activeConv?.runs.length ? activeConv.runs[activeConv.runs.length - 1] : null;
      const displayTasks = streaming.active && streaming.tasks.length > 0 ? streaming.tasks : (latestRun?.tasks ?? []);
      const pendingPropCount = Object.values(proposalsById).reduce(
        (acc, p) => acc + p.steps.filter((st) => (stepStates[st.id]?.status ?? "pending") === "pending").length,
        0,
      );
      return (
        <>
          {projectId && <MemoryPanel active={active} projectId={projectId} onSaved={() => setNotice({ ok: true, text: "Project memory saved" })} onError={failChat} />}
          <h3>Execution</h3>
          <Facts
            rows={[
              ["Project", projectName ? `${projectName} (r${revision ?? 0})` : "None open"],
              ["Agent", backend?.label ?? "—"],
              ["Model", model || (backend ? "its default" : "—")],
              ["Mode", AGENT_MODES.find((m) => m.id === (cliTool(pick?.backend) ? "manual" : selectedMode))?.label ?? selectedMode],
              ["Pending approvals", String(pendingPropCount + queue.length)],
              ...(conflicts.length > 0 ? [["Conflicts", String(conflicts.length)] as [string, string]] : []),
            ]}
          />
          {displayTasks.length > 0 && (
            <>
              <h3>Task graph</h3>
              <ul className="ag-list" aria-label="Orchestrated task graph">
                {displayTasks.map((t) => (
                  <li key={t.id}>
                    <button
                      type="button"
                      className={selectedOrchTask?.id === t.id ? "ag-row on" : "ag-row"}
                      onClick={() => setSelectedOrchTask(t)}
                      title={`${t.role} · write scope: ${t.write_scope}`}
                    >
                      <span>{t.title}</span>
                      <Pill tone={TASK_TONE_MAP[t.status]}>{t.status}</Pill>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          )}
          {selectedOrchTask && (
            <div className="ag-block">
              <h3>Task detail</h3>
              <Facts
                rows={[
                  ["ID", selectedOrchTask.id],
                  ["Role", selectedOrchTask.role],
                  ["Write scope", selectedOrchTask.write_scope],
                  ["Depends on", selectedOrchTask.depends_on.length ? selectedOrchTask.depends_on.join(", ") : "—"],
                  ["Revision", selectedOrchTask.revision_before != null ? `r${selectedOrchTask.revision_before}` : "—"],
                  ["Status", selectedOrchTask.status],
                ]}
              />
              {selectedOrchTask.error && <p className="ag-notice bad">{selectedOrchTask.error}</p>}
            </div>
          )}
        </>
      );
    }
    if (sel.kind === "agent") {
      const a = weft?.agents.find((x) => x.card.id === sel.id);
      if (!a) return <p className="muted">No registration to inspect.</p>;
      return (
        <>
          <h3>Agent card</h3>
          <Facts
            rows={[
              ["Agent id", <code key="id">{a.card.id}</code>],
              ["Program", a.card.tool || "not declared"],
              ["Model", a.card.model || "not declared"],
              ["Capabilities", a.card.capabilities.length ? a.card.capabilities.join(", ") : "none declared"],
              ["Registered", `${clock(a.registered_ms)} · r${a.registered_revision}`],
              ["Permissions", permissionText(sessionOf(a, sessions))],
            ]}
          />
          <p className="muted">Declared by its launcher; EAK does not verify the model or the capabilities.</p>
        </>
      );
    }
    if (sel.kind === "task") {
      const t = weft?.tasks.find((x) => x.task.id === sel.id);
      if (!t) return <p className="muted">No task to inspect.</p>;
      return (
        <>
          <h3>Task contract</h3>
          <Facts
            rows={[
              ["Task id", <code key="id">{t.task.id}</code>],
              ["Parent", t.task.parent ? taskTitles([t.task.parent]) : "none"],
              ["Owner", who(t.task.owner)],
              ["Delegated by", who(t.task.created_by)],
              ["Status", TASK_STATUS_LABEL[t.task.status]],
              ["Depends on", taskTitles(t.task.depends_on) || "nothing"],
              ["Waits on", taskTitles(t.waiting_on) || (t.ready ? "nothing: ready" : "nothing")],
              ["Revision", revision === null ? `r${t.created_revision}` : revisionText(t.created_revision, revision)],
              ["Created", clock(t.created_ms)],
              ["Last change", clock(t.updated_ms)],
            ]}
          />
          <h3>Not in the task contract yet</h3>
          <ul className="ag-gaps" aria-label="Not recorded">
            {CONTRACT_GAPS.map((g) => (
              <li key={g.field}>
                {g.field} <span className="muted">({g.goal})</span>
              </li>
            ))}
          </ul>
        </>
      );
    }
    if (sel.kind === "session") {
      const s = selSession;
      if (!s) return <p className="muted">No session to inspect.</p>;
      return (
        <>
          <h3>Session</h3>
          <Facts
            rows={[
              ["Agent", s.label],
              ["Where", s.surface === "terminal" ? "Terminal tab" : "Headless process"],
              ["Project folder", <code key="p">{s.project}</code>],
              ["Started", secs(s.started_at)],
              ["Process", s.pid !== null ? `pid ${s.pid}` : s.from_earlier_run ? "earlier run: not supervised" : "—"],
              ["Terminal tab", s.terminal_session !== null ? String(s.terminal_session) : "—"],
              ["Log file", s.log_file ? <code key="l">{s.log_file}</code> : "none"],
              ["Agent id", s.weft_id ? <code key="w">{s.weft_id}</code> : "not known"],
              ["Permissions", permissionText(s)],
            ]}
          />
          {s.from_earlier_run && <p className="muted">Restored from EAK's session index: this session ran before EAK last closed.</p>}
        </>
      );
    }
    return (
      <>
        <h3>Project</h3>
        <Facts
          rows={[
            ["Project", projectName ?? "none open"],
            ["Folder", dir ? <code key="d">{dir}</code> : "—"],
            ["Revision", revision === null ? "—" : `r${revision}`],
            ["Agent message log", weft ? `${weft.entries} entr${weft.entries === 1 ? "y" : "ies"}${weft.unreadable ? `, ${weft.unreadable} unreadable line(s) skipped` : ""}` : "not read"],
            ["Agents · tasks", weft ? `${weft.agents.length} · ${weft.tasks.length}` : "—"],
            ["Sessions here", String(sessions.filter((s) => inProject(s, dir)).length)],
          ]}
        />
        <p className="muted">Sessions started from EAK run in propose mode: agents create proposals; only you apply them.</p>
      </>
    );
  };

  // ---- Activity ----------------------------------------------------------------------------
  const activityFilter = (it: ActivityItem): boolean => {
    if (sel.kind === "agent") return it.actor === sel.id;
    if (sel.kind === "task") return it.task_id === sel.id;
    if (sel.kind === "session") return !!selSession?.weft_id && it.actor === selSession.weft_id;
    return true;
  };
  const shownActivity = [...activity, ...chatEvents]
    .sort((a, b) => a.ts_ms - b.ts_ms)
    .filter(activityFilter)
    .slice(-200);

  return (
    <div className="agents-ws" role="region" aria-label="Agents workspace" onKeyDown={onKey}>
      <header className="ag-context" aria-label="Agents context">
        <h1>Agents</h1>
        <span className="ag-project">{projectName ?? "No project open"}</span>
        {revision !== null && (
          <Pill tone="info" title="The project's current revision">
            r{revision}
          </Pill>
        )}
        {weft && weft.entries > 0 && (
          <span className="muted">Agent messages: {weft.entries}</span>
        )}
        <span className="spacer" />
        <button type="button" disabled={off} title="Read the journals and sessions again now" onClick={() => void refresh()}>
          Refresh
        </button>
        <button type="button" title="Sign in to another agent or model provider, without an API key" onClick={() => setWays(true)}>
          Sign in or connect…
        </button>
        {openModelSettings && (
          <button type="button" title="Model providers and models (Model settings)" onClick={openModelSettings}>
            Model settings
          </button>
        )}
      </header>
      {readErrors.length > 0 && (
        <div role="alert" className="ag-errors">
          {readErrors.map((e) => (
            <p key={e}>{e}</p>
          ))}
        </div>
      )}
      {notice && (
        <p role="status" className={notice.ok ? "ag-notice" : "ag-notice bad"}>
          {notice.text}
        </p>
      )}
      <div className="ag-body">
        <nav className="ag-roster" aria-label="Roster">
          <ConversationList
            conversations={conversations.length === 0 && activeConv ? [activeConv.summary] : conversations}
            selectedId={sel.kind === "conversation" ? sel.id : null}
            newBlocker={streaming.active ? "Wait for the answer, or stop it" : null}
            search={convSearch}
            projectOnly={convProjectOnly}
            onSearch={setConvSearch}
            onProjectOnly={setConvProjectOnly}
            onNew={() => void handleNewConversation()}
            onOpen={(id) => void openConversation(id)}
            onRename={renameConversation}
            onDelete={deleteConversation}
          />
          <details
            className="ag-roster-more"
            open={
              needs.length > 0 ||
              agents.length > 0 ||
              tasks.length > 0 ||
              shownSessions.length > 0 ||
              Boolean(indexError) ||
              sel.kind !== "conversation"
            }
          >
            <summary className="muted">Agent activity ({needs.length + agents.length + tasks.length + shownSessions.length})</summary>
            <input ref={filterRef} type="search" className="ag-filter" aria-label="Filter agents, tasks and sessions" placeholder="Filter  (/)" value={filter} onChange={(e) => setFilter(e.target.value)} />
            {row(OVERVIEW, <span>Overview</span>, "Overview")}
          <section aria-label="Needs you">
            <h3>
              Needs you <span className="count">{needs.length}</span>
            </h3>
            {needs.length === 0 ? (
              <p className="muted">Nothing waits on you.</p>
            ) : (
              <ul className="ag-list">
                {needs.map((n) => (
                  <li key={n.key}>{n.select ? row(n.select, <span>{n.title}</span>, n.title) : <span className="ag-static">{n.title}</span>}</li>
                ))}
              </ul>
            )}
          </section>
          <section aria-label="Agents">
            <h3>
              Agents <span className="count">{agents.length}</span>
            </h3>
            {!projectId ? (
              <p className="muted">Open a project to see its agents.</p>
            ) : agents.length === 0 ? (
              <p className="muted">No agent has worked on this project yet. An agent started from EAK appears here by itself.</p>
            ) : (
              <ul className="ag-list">
                {agents.map((a) => {
                  const open = (weft?.tasks ?? []).filter((t) => t.task.owner === a.card.id && t.task.status !== "done" && t.task.status !== "rejected").length;
                  return (
                    <li key={a.card.id}>
                      {row(
                        { kind: "agent", id: a.card.id },
                        <>
                          <span>{a.card.name}</span>
                          <span className="muted">{a.card.tool || "tool not declared"}</span>
                          {open > 0 && <span className="count">{open}</span>}
                        </>,
                        `Agent ${actorName(a.card.id)}`,
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
          <section aria-label="Tasks">
            <h3>
              Tasks <span className="count">{tasks.length}</span>
            </h3>
            {tasks.length === 0 ? (
              <p className="muted">{projectId ? "No task delegated yet." : "Open a project to see its tasks."}</p>
            ) : (
              <ul className="ag-list">
                {tasks.map(({ task: t, depth }) => (
                  <li key={t.task.id} style={{ paddingLeft: `calc(${depth} * var(--s-1h))` }}>
                    {row(
                      { kind: "task", id: t.task.id },
                      <>
                        <span>{t.task.title}</span>
                        <Pill tone={TASK_TONE[t.task.status]}>{TASK_STATUS_LABEL[t.task.status]}</Pill>
                      </>,
                      `Task ${t.task.title}`,
                    )}
                  </li>
                ))}
              </ul>
            )}
          </section>
          <section aria-label="Sessions">
            <h3>
              Sessions <span className="count">{shownSessions.length}</span>
            </h3>
            <label className="inline ag-toggle">
              <input type="checkbox" checked={thisProject} onChange={(e) => setThisProject(e.target.checked)} /> This project only
            </label>
            {sessionsError && <p className="muted">Could not list the sessions: {sessionsError}</p>}
            {indexError && (
              <p role="alert" className="ag-notice bad">
                {indexError}
              </p>
            )}
            {shownSessions.length === 0 ? (
              <p className="muted">No session started from EAK{thisProject ? " in this project" : ""}.</p>
            ) : (
              <ul className="ag-list">
                {shownSessions.map((s) => (
                  <li key={s.id}>
                    {row(
                      { kind: "session", id: s.id },
                      <>
                        <span>{s.label}</span>
                        <Pill tone={SESSION_TONE[s.state]}>{SESSION_STATE_LABEL[s.state]}</Pill>
                        {s.from_earlier_run && <span className="muted">earlier run</span>}
                      </>,
                      `Session ${s.id}`,
                    )}
                  </li>
                ))}
              </ul>
            )}
          </section>
          </details>
        </nav>
        <main className="ag-surface" aria-label="Work surface" data-selection={selectionKey(sel)}>
          {surfaceFor()}
        </main>
        <aside className="ag-inspector" aria-label="Inspector">
          {inspectorFor()}
        </aside>
      </div>
      <section className={activityOpen ? "ag-activity" : "ag-activity closed"} aria-label="Activity">
        <header>
          <h3>
            Activity <span className="count">{shownActivity.length}</span>
          </h3>
          <span className="muted">{sel.kind === "overview" ? "everything recorded in this project" : `for the selected ${sel.kind}`} · from the project journals</span>
          <span className="spacer" />
          <button type="button" aria-expanded={activityOpen} onClick={() => setActivityOpen((o) => !o)}>
            {activityOpen ? "Hide activity" : "Show activity"}
          </button>
        </header>
        {activityOpen &&
          (shownActivity.length === 0 ? (
            <p className="muted">{projectId ? "Nothing recorded for this selection yet." : "Open a project to see its activity."}</p>
          ) : (
            <ol className="ag-timeline">
              {shownActivity.map((it, i) => (
                <li key={`${it.source}-${it.ts_ms}-${i}`} data-activity={it.source} data-kind={it.kind}>
                  <span className="muted">{clock(it.ts_ms)}</span> <Pill>{it.source === "weft" ? "agents" : it.source}</Pill> <span>{actorName(it.actor)}</span> <strong>{kindLabel(it)}</strong> <span>{it.summary}</span>
                  {it.revision_after !== null && <span className="muted"> r{it.revision_after}</span>}
                  {it.source === "check" && it.errors !== null && <span className="muted"> · {it.errors} error(s)</span>}
                </li>
              ))}
            </ol>
          ))}
      </section>
      {review && (
        <ProposalReviewDialog
          revision={revision ?? 0}
          initialId={review}
          busy={false}
          onApplied={(out) => {
            setReview(null);
            setNotice({ ok: true, text: `Proposal applied as one undo step. The project is now at revision ${out.response.revision_after}.` });
            void refresh();
          }}
          onClose={() => setReview(null)}
        />
      )}
      {ways && (
        <SignInDialog
          agents={agentsReady}
          onClose={() => setWays(false)}
          onConnect={(start) => {
            setWays(false);
            setConnect(start);
          }}
          showTerminal={
            showWorkspace &&
            (() => {
              setWays(false);
              showWorkspace("terminal");
            })
          }
          onOpenInTerminal={
            projectDir
              ? (c) => {
                  setWays(false);
                  void openInTerminal(c);
                }
              : undefined
          }
        />
      )}
      {connect && (
        <ModelSettings
          start={connect}
          onClose={() => {
            setConnect(null);
            void recheck();
          }}
        />
      )}
    </div>
  );
}
