// One conversation: its messages, the answer being streamed, and the composer with its one agent
// chip (ADR-0075). When no agent can answer yet the composer's place to start is `SignInList`.
import { useEffect, useRef, useState, type ClipboardEvent, type DragEvent, type KeyboardEvent } from "react";
import { commandLabel } from "../api";
import { EmptyState, Pill } from "../design/ui";
import type { ConnectStart } from "../ModelSettings";
import type { AiProposal, AiStep } from "../types";
import { AgentPicker } from "./AgentPicker";
import { SignInList } from "./SignInList";
import type { StreamingState } from "./chatStream";
import type { AgentMode, AuthFailure, ChatAttachment, Conversation, ConversationMessage, OrchestratedTaskStatus } from "./chatTypes";
import { anyReady, backendOf, canSendWithoutTools, cliTool, CONNECT_CHANGES, fixFor, giveConsent, hasConsent, modelOf, setOwnSignIn, usesOwnSignIn, type AgentPick, type CliRef } from "./readiness";
import type { ReadinessApi } from "./useReadiness";

export const LEAD_AGENTS = [
  { id: "lead", label: "Lead / Planning" },
  { id: "schematic", label: "Schematic Engineering" },
  { id: "component_research", label: "Component Research" },
  { id: "requirements", label: "Requirements" },
  { id: "placement", label: "Component Placement" },
  { id: "routing", label: "PCB Routing" },
  { id: "erc_review", label: "ERC Review" },
  { id: "drc_review", label: "DRC Review" },
  { id: "dfm_review", label: "Manufacturing Review" },
] as const;

export const AGENT_MODES: { id: AgentMode; label: string; detail: string }[] = [
  { id: "manual", label: "Propose (manual apply)", detail: "Agent previews changes; you approve and apply every step" },
  { id: "assisted", label: "Assisted", detail: "Each command requires explicit approval" },
  { id: "autonomous", label: "Autonomous (scoped)", detail: "Pre-authorized non-destructive steps only" },
];

export const TASK_TONE_MAP: Record<OrchestratedTaskStatus, "neutral" | "info" | "warn" | "ok" | "bad"> = {
  pending: "neutral",
  running: "info",
  completed: "ok",
  failed: "bad",
  cancelled: "warn",
  interrupted: "warn",
  invalidated: "warn",
  blocked: "warn",
};

function renderFormattedText(text: string) {
  const blocks = text.split(/```/);
  return (
    <div className="ag-chat-formatted">
      {blocks.map((block, idx) => {
        if (idx % 2 === 1) {
          const firstNl = block.indexOf("\n");
          const lang = firstNl > 0 && firstNl < 20 ? block.slice(0, firstNl).trim() : "";
          const code = lang ? block.slice(firstNl + 1) : block;
          return (
            <pre className="ag-chat-code" key={idx} data-lang={lang || undefined}>
              <code>{code.trimEnd()}</code>
            </pre>
          );
        }
        return (
          <div className="ag-chat-prose" key={idx}>
            {block.split("\n").map((line, li) => (
              <p key={li} className={line.trim() === "" ? "ag-chat-blank" : undefined}>
                {line}
              </p>
            ))}
          </div>
        );
      })}
    </div>
  );
}

interface ProposalCardProps {
  proposal: AiProposal;
  projectRevision: number | null;
  stepStates: StepStates;
  onAcceptStep: (step: AiStep) => Promise<void>;
  onRejectStep: (step: AiStep) => Promise<void>;
  onRollbackStep: (stepId: number, opId: string) => Promise<void>;
  busyStepId: number | null;
}

function ProposalCard({
  proposal,
  projectRevision,
  stepStates,
  onAcceptStep,
  onRejectStep,
  onRollbackStep,
  busyStepId,
}: ProposalCardProps) {
  const stale = projectRevision !== null && projectRevision !== proposal.revision;
  return (
    <div className="ag-proposal-card" role="region" aria-label={`Proposal ${proposal.id}`}>
      <header className="ag-proposal-head">
        <strong>Proposed design changes</strong>
        <span className="muted">base r{proposal.revision}</span>
        {stale && <Pill tone="warn">Revision moved (r{projectRevision})</Pill>}
      </header>
      <ul className="ag-proposal-steps">
        {proposal.steps.map((step) => {
          const st = stepStates[step.id] ?? { status: "pending" };
          const isBusy = busyStepId === step.id;
          const cmdType = (step.command as { type?: string }).type ?? "Command";
          return (
            <li key={step.id} className="ag-proposal-step" data-step-id={step.id}>
              <div className="ag-proposal-step-head">
                <strong>{commandLabel(cmdType)}</strong>
                <Pill tone={step.class === "destructive" ? "warn" : "info"}>{step.class}</Pill>
                {st.status === "applied" && <Pill tone="ok">Applied</Pill>}
                {st.status === "rejected" && <Pill tone="neutral">Rejected</Pill>}
                {st.status === "error" && <Pill tone="bad">Rejected by engine</Pill>}
              </div>
              <pre className="ag-proposal-cmd">{JSON.stringify(step.command, null, 2)}</pre>
              <div className="ag-proposal-meta muted">
                <span>
                  Preview: {step.preview.created.length} created · {step.preview.affected.length} affected
                  {step.preview.warnings.length > 0 ? ` · ${step.preview.warnings.length} warning(s)` : ""}
                </span>
                {step.checks_to_run.length > 0 && <span> · Checks: {step.checks_to_run.join(", ")}</span>}
              </div>
              {st.message && <p className={st.status === "error" ? "ag-notice bad" : "ag-notice"}>{st.message}</p>}
              <div className="ag-actions">
                {st.status === "pending" && (
                  <>
                    <button
                      type="button"
                      className="primary"
                      disabled={isBusy}
                      title={isBusy ? "Applying step…" : "Apply this validated step via Engine::execute"}
                      onClick={() => void onAcceptStep(step)}
                    >
                      {isBusy ? "Applying…" : "Apply step"}
                    </button>
                    <button
                      type="button"
                      disabled={isBusy}
                      title={isBusy ? "Working…" : "Discard this pending step without modifying the project"}
                      onClick={() => void onRejectStep(step)}
                    >
                      Reject
                    </button>
                  </>
                )}
                {st.status === "applied" && st.opId && (
                  <button
                    type="button"
                    disabled={isBusy}
                    title="Undo this applied step while it is the latest change"
                    onClick={() => void onRollbackStep(step.id, st.opId!)}
                  >
                    Rollback
                  </button>
                )}
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function ToolStepRow({
  name,
  status,
  inputPreview,
  summary,
}: {
  name: string;
  status: "running" | "done" | "error";
  inputPreview?: string;
  summary?: string;
}) {
  const glyph = status === "running" ? "●" : status === "done" ? "✓" : "✗";
  const statusLabel = status === "running" ? "running…" : status === "done" ? "done" : "failed";
  const hasDetail = Boolean((inputPreview && inputPreview.trim()) || (summary && summary.trim()));
  if (!hasDetail) {
    return (
      <div className={`ag-step-row ag-step-${status}`}>
        <div className="ag-step-summary">
          <span className="ag-step-glyph" aria-hidden="true">
            {glyph}
          </span>
          <code className="ag-step-name">{name}</code>
          <span className="ag-step-status muted">{statusLabel}</span>
        </div>
      </div>
    );
  }
  return (
    <details className={`ag-step-row ag-step-${status}`}>
      <summary className="ag-step-summary">
        <span className="ag-step-glyph" aria-hidden="true">
          {glyph}
        </span>
        <code className="ag-step-name">{name}</code>
        {inputPreview && <span className="ag-step-preview muted">{inputPreview}</span>}
        <span className="ag-step-status muted">{statusLabel}</span>
      </summary>
      <div className="ag-step-detail">
        {inputPreview && (
          <div className="ag-step-detail-block">
            <span className="muted">Input</span>
            <pre className="ag-step-io">{inputPreview}</pre>
          </div>
        )}
        {summary && (
          <div className="ag-step-detail-block">
            <span className="muted">Result</span>
            <pre className="ag-step-io">{summary}</pre>
          </div>
        )}
      </div>
    </details>
  );
}

export type StepStates = Record<number, { status: "pending" | "applied" | "rejected" | "error"; opId?: string; message?: string }>;

/** Why the last message failed. `retry`: it is in the conversation and can be sent again. */
export interface ChatError {
  text: string;
  retry: boolean;
  /** A CLI's key or sign-in was refused. */
  auth?: AuthFailure;
}

interface ConversationPanelProps {
  conversation: Conversation | null;
  projectId: string | null;
  projectName: string | null;
  projectDir: string | null;
  projectRevision: number | null;
  agents: ReadinessApi;
  pick: AgentPick | null;
  selectedLeadAgent: string;
  selectedMode: AgentMode;
  streaming: StreamingState;
  error: ChatError | null;
  proposalsById: Record<number, AiProposal>;
  stepStates: StepStates;
  busyStepId: number | null;
  onPick: (pick: AgentPick) => void;
  onSelectLeadAgent: (role: string) => void;
  onSelectMode: (mode: AgentMode) => void;
  onSignIn: (cli: CliRef) => void;
  onConnect: (start: ConnectStart) => void;
  onOpenInTerminal: (cli: CliRef) => void;
  /** Shows the Terminal workspace, when the shell offers it. */
  showTerminal?: () => void;
  onReviewProposal: (id: string) => void;
  onAttachFiles: (files: FileList | File[]) => Promise<ChatAttachment[]>;
  /** False when nothing was sent: the composer then keeps the text. */
  onSend: (prompt: string, attachments: ChatAttachment[], withoutTools?: boolean) => Promise<boolean>;
  onStop: () => Promise<void>;
  onRetry: () => Promise<void>;
  /** The CLI's own sign-in was chosen over a key variable: retry with it. */
  onRetryWithSignIn: () => Promise<void>;
  onAcceptStep: (step: AiStep) => Promise<void>;
  onRejectStep: (step: AiStep) => Promise<void>;
  onRollbackStep: (stepId: number, opId: string) => Promise<void>;
  onNewConversation: () => Promise<void>;
}

/** What to do when a CLI's key or sign-in was refused. */
function AuthCard({ failure, text, onRetry, onRetryWithSignIn, onOpenInTerminal }: { failure: AuthFailure; text: string; onRetry: () => void; onRetryWithSignIn: () => void; onOpenInTerminal: (cli: CliRef) => void }) {
  const { tool, label, key_variables: names, own_sign_in: own } = failure;
  const overridden = names.length > 0 && !own;
  return (
    <section className="ag-consent" role="alert" aria-label={`${label} could not sign in`}>
      <strong>{label} could not sign in, so there is no answer</strong>
      <p>It said: {text}</p>
      <p>
        {overridden
          ? `${names.join(", ")} is set in this computer's environment. ${label} uses that instead of your own sign-in, and it was refused. EAK does not read its value.`
          : `${label}'s own sign-in was refused. Open it in a terminal to sign in again, then retry.`}
      </p>
      {overridden && <p className="muted">Retrying with your sign-in leaves the variable out for {label} in EAK only, from now on. Your computer's settings stay as they are. Undo it under Advanced.</p>}
      <div className="ag-actions">
        <button type="button" className="primary" onClick={overridden ? onRetryWithSignIn : onRetry}>
          {overridden ? `Retry using my ${label} sign-in` : "Retry"}
        </button>
        <button type="button" onClick={() => onOpenInTerminal({ tool, label })}>
          Open {label} in a terminal
        </button>
      </div>
    </section>
  );
}

export function ConversationPanel({
  conversation,
  projectId,
  projectName,
  projectDir,
  projectRevision,
  agents,
  pick,
  selectedLeadAgent,
  selectedMode,
  streaming,
  error,
  proposalsById,
  stepStates,
  busyStepId,
  onPick,
  onSelectLeadAgent,
  onSelectMode,
  onSignIn,
  onConnect,
  onOpenInTerminal,
  showTerminal,
  onReviewProposal,
  onAttachFiles,
  onSend,
  onStop,
  onRetry,
  onRetryWithSignIn,
  onAcceptStep,
  onRejectStep,
  onRollbackStep,
  onNewConversation,
}: ConversationPanelProps) {
  const [draft, setDraft] = useState("");
  const [attachments, setAttachments] = useState<ChatAttachment[]>([]);
  const [attaching, setAttaching] = useState(false);
  /** The CLI whose first message waits for the person's agreement. */
  const [asking, setAsking] = useState<string | null>(null);
  const [, redraw] = useState(0);
  const endRef = useRef<HTMLDivElement>(null);
  const attachFileRef = useRef<HTMLInputElement>(null);
  const attachFolderRef = useRef<HTMLInputElement>(null);

  const { readiness, signingIn } = agents;
  const backend = backendOf(readiness, pick?.backend);
  const model = modelOf(backend, pick);
  const tool = cliTool(backend?.id);
  const cli: CliRef | null = backend && tool ? { tool, label: backend.label } : null;
  const fix = backend ? fixFor(backend) : null;
  const ownSignIn = tool !== null && usesOwnSignIn(tool);
  const chooseSignIn = (id: string, own: boolean) => {
    setOwnSignIn(id, own);
    redraw((n) => n + 1);
  };
  const setup = readiness !== null && !anyReady(readiness);
  const consent = cli !== null && asking === cli.tool ? cli : null;
  const terminalOnly = readiness?.terminal_only ?? [];
  const sendBlocker = streaming.active
    ? "Generation is in progress"
    : !readiness
      ? agents.error
        ? "EAK could not check which agents are ready"
        : "Checking which agents are ready…"
      : !backend
        ? "Choose an agent first"
        : fix
          ? fix.text
          : cli && !projectDir
            ? `Open a saved project first: ${cli.label} works in the project's folder`
            : draft.trim().length === 0 && attachments.length === 0
              ? "Type an engineering instruction or attach a file"
              : null;

  useEffect(() => {
    if (typeof endRef.current?.scrollIntoView === "function") {
      endRef.current.scrollIntoView({ block: "end" });
    }
  }, [conversation?.messages.length, streaming.text, streaming.timeline.length]);

  const addFiles = async (files: FileList | File[] | null) => {
    if (!files || (Array.isArray(files) ? files.length === 0 : files.length === 0)) return;
    setAttaching(true);
    try {
      const added = await onAttachFiles(files);
      if (added.length > 0) {
        setAttachments((prev) => [...prev, ...added]);
      }
    } finally {
      setAttaching(false);
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const files = e.clipboardData?.files;
    if (files && files.length > 0) {
      e.preventDefault();
      void addFiles(files);
    }
  };

  const onDrop = (e: DragEvent<HTMLElement>) => {
    const files = e.dataTransfer?.files;
    if (files && files.length > 0) {
      e.preventDefault();
      void addFiles(files);
    }
  };

  const send = async (withoutTools = false) => {
    const text = draft.trim() || `Review attached ${attachments.length} file(s).`;
    const attached = attachments;
    setDraft("");
    setAttachments([]);
    if (!(await onSend(text, attached, withoutTools))) {
      setDraft((d) => d || text);
      setAttachments((a) => (a.length ? a : attached));
    }
  };

  const submit = async () => {
    if (sendBlocker) return;
    if (cli && !hasConsent(cli.tool)) {
      setAsking(cli.tool);
      return;
    }
    await send();
  };

  const agree = async (to: CliRef) => {
    giveConsent(to.tool);
    setAsking(null);
    if (!sendBlocker) await send();
  };

  const sendWithout = async () => {
    setAsking(null);
    if (!sendBlocker) await send(true);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void submit();
    } else if (e.key === "Escape" && streaming.active) {
      e.preventDefault();
      void onStop();
    }
  };

  const messages: ConversationMessage[] = conversation?.messages ?? [];

  return (
    <div className="ag-chat">
      <header className="ag-chat-header">
        <div className="ag-chat-title">
          <h2>{conversation ? conversation.summary.title : "New engineering conversation"}</h2>
          <span className="muted">
            {projectName ? `${projectName} · r${projectRevision ?? 0}` : "No project open (general Q&A)"}
          </span>
        </div>
        <div className="ag-chat-controls">
          <button type="button" onClick={() => void onNewConversation()} disabled={streaming.active} title={streaming.active ? "Wait for the answer, or stop it" : "Start a new conversation"}>
            New chat
          </button>
        </div>
      </header>

      <div className="ag-chat-messages" role="log" aria-label="Conversation messages">
        {messages.length === 0 && !streaming.active ? (
          setup && readiness ? null : (
            <EmptyState title={readiness ? "Ready for engineering instructions" : agents.error ? "EAK could not check your agents" : "Checking your agents…"}>
              {readiness
                ? "Ask about the schematic, inspect nets, run ERC/DRC checks, compare components, or request a PCB placement/routing proposal."
                : (agents.error ? "Use Check again below." : "Looking for coding agents and local models on this computer. This happens once, when EAK starts.")}
            </EmptyState>
          )
        ) : (
          messages.map((m) => (
            <article
              key={m.id}
              className={`ag-chat-msg ag-chat-msg-${m.role}`}
              data-role={m.role}
            >
              <header className="ag-msg-head">
                <strong>{m.role === "user" ? "Engineer" : `EAK (${m.agent_role || "lead"})`}</strong>
                {m.role === "assistant" && cliTool(m.provider_id) && <span className="muted">{backendOf(readiness, m.provider_id)?.label ?? cliTool(m.provider_id)}</span>}
                {m.model && <span className="muted">{m.model}</span>}
                {m.revision_before != null && m.revision_after != null && (
                  <span className="muted">
                    r{m.revision_before}
                    {m.revision_after !== m.revision_before ? ` → r${m.revision_after}` : ""}
                  </span>
                )}
                {m.outcome && (
                  <Pill tone={m.outcome === "completed" ? "ok" : m.outcome === "cancelled" ? "warn" : "bad"}>
                    {m.outcome}
                  </Pill>
                )}
              </header>
              <div className="ag-msg-body">{renderFormattedText(m.text)}</div>
              {m.tool_calls.length > 0 && (
                <details
                  className="ag-steps-group"
                  open={m.tool_calls.length <= 4}
                  aria-label="Tool calls"
                >
                  <summary className="muted">
                    Execution steps ({m.tool_calls.length})
                  </summary>
                  <div className="ag-timeline">
                    {m.tool_calls.map((tc) => (
                      <ToolStepRow
                        key={tc.id}
                        name={tc.name}
                        status={tc.is_error ? "error" : "done"}
                        inputPreview={tc.input_preview}
                        summary={tc.summary}
                      />
                    ))}
                  </div>
                </details>
              )}
              {m.proposal_ids.map((pid) => {
                const prop = proposalsById[pid];
                if (!prop) return null;
                return (
                  <ProposalCard
                    key={pid}
                    proposal={prop}
                    projectRevision={projectRevision}
                    stepStates={stepStates}
                    onAcceptStep={onAcceptStep}
                    onRejectStep={onRejectStep}
                    onRollbackStep={onRollbackStep}
                    busyStepId={busyStepId}
                  />
                );
              })}
              {(m.agent_proposals ?? []).length > 0 && (
                <ul className="ag-needs" aria-label="Proposals to review">
                  {(m.agent_proposals ?? []).map((id) => (
                    <li key={id} className="ag-need">
                      <span className="ag-need-text">
                        <strong>Proposed design change</strong>
                        <span className="muted">Nothing changes until you apply it</span>
                      </span>
                      <button type="button" disabled={!projectId} title={projectId ? "Open EAK's review of this proposal (Apply is there)" : "Open the project first"} onClick={() => onReviewProposal(id)}>
                        Review proposal
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              {m.error && m.error !== m.text && <p className="ag-notice bad">{m.error}</p>}
            </article>
          ))
        )}

        {setup && readiness && (
          <div className="ag-setup">
            <h2>Connect an agent to start</h2>
            <SignInList readiness={readiness} checking={agents.checking} onRecheck={() => agents.recheck()} onConnect={onConnect} showTerminal={showTerminal} onOpenInTerminal={projectDir ? onOpenInTerminal : undefined} />
          </div>
        )}

        {streaming.active && (
          <article className="ag-chat-msg ag-chat-msg-assistant ag-chat-streaming" aria-live="polite">
            <header className="ag-msg-head">
              <strong>EAK ({selectedLeadAgent})</strong>
              <Pill tone="info">Streaming</Pill>
              {streaming.domain && <span className="muted">{streaming.domain}</span>}
            </header>
            {streaming.thinking && (
              <details className="ag-chat-thinking">
                <summary className="muted">Reasoning…</summary>
                <pre>{streaming.thinking}</pre>
              </details>
            )}
            {streaming.tasks.length > 0 && (
              <div className="ag-plan-steps" aria-label="Execution plan">
                {streaming.tasks.map((t) => (
                  <div key={t.id} className={`ag-plan-step ag-plan-step-${t.status}`}>
                    <span className="ag-step-glyph" aria-hidden="true">
                      {t.status === "completed"
                        ? "✓"
                        : t.status === "running"
                          ? "●"
                          : t.status === "failed"
                            ? "✗"
                            : "○"}
                    </span>
                    <span className="ag-plan-step-title">{t.title}</span>
                  </div>
                ))}
              </div>
            )}
            <div className="ag-msg-body ag-timeline">
              {streaming.timeline.length > 0 ? (
                streaming.timeline.map((entry, idx) =>
                  entry.kind === "text" ? (
                    <div key={`txt-${idx}`}>{renderFormattedText(entry.text)}</div>
                  ) : (
                    <ToolStepRow
                      key={entry.id}
                      name={entry.name}
                      status={entry.status}
                      inputPreview={entry.inputPreview}
                      summary={entry.summary}
                    />
                  ),
                )
              ) : (
                <p className="muted">Thinking…</p>
              )}
            </div>
          </article>
        )}

        {error?.auth && !streaming.active && (
          <AuthCard
            failure={error.auth}
            text={error.text}
            onRetry={() => void onRetry()}
            onRetryWithSignIn={() => {
              if (error.auth) chooseSignIn(error.auth.tool, true);
              void onRetryWithSignIn();
            }}
            onOpenInTerminal={onOpenInTerminal}
          />
        )}
        {error && !error.auth && (
          <div className="ag-chat-error" role="alert">
            <span>{error.text}</span>
            {error.retry && !streaming.active && (
              <button type="button" onClick={() => void onRetry()}>
                Retry
              </button>
            )}
          </div>
        )}
        <div ref={endRef} />
      </div>

      <footer
        className="ag-chat-composer"
        onDragOver={(e) => e.preventDefault()}
        onDrop={onDrop}
      >
        {attachments.length > 0 && (
          <div className="ag-attach-list" aria-label="Attached files">
            {attachments.map((att, idx) => (
              <span key={`${att.name}-${idx}`} className="ag-attach-chip">
                <span>{att.relPath || att.name}</span>
                <button
                  type="button"
                  className="ag-icon-btn"
                  aria-label={`Remove ${att.name}`}
                  onClick={() => setAttachments((prev) => prev.filter((_, i) => i !== idx))}
                >
                  ×
                </button>
              </span>
            ))}
          </div>
        )}
        {!readiness && agents.error && (
          <p className="ag-fix" role="alert">
            <span>EAK could not check your agents: {agents.error}</span>
            <button type="button" disabled={agents.checking} title={agents.checking ? "Checking…" : undefined} onClick={() => void agents.recheck()}>
              Check again
            </button>
          </p>
        )}
        {fix && !setup && backend && (
          <p className="ag-fix" role="status">
            <span>{signingIn && signingIn.tool === tool ? `Waiting for ${backend.label}: finish the sign-in in the Terminal workspace.` : fix.text}</span>
            {fix.action === "sign-in" && cli && (
              <button type="button" disabled={signingIn?.tool === tool} title={signingIn?.tool === tool ? "Its sign-in is open in the Terminal workspace" : `Run ${cli.label}'s own sign-in in the Terminal workspace`} onClick={() => onSignIn(cli)}>
                Sign in
              </button>
            )}
            {fix.action === "settings" && (
              <button type="button" onClick={() => onConnect({ profile: backend.id })}>
                Open its settings…
              </button>
            )}
            {fix.action === "check" && (
              <button type="button" disabled={agents.checking} title={agents.checking ? "Checking…" : undefined} onClick={() => void agents.recheck()}>
                Check again
              </button>
            )}
          </p>
        )}
        {cli && backend && backend.ready && !error?.auth && !ownSignIn && backend.own_sign_in !== false && (backend.key_variables?.length ?? 0) > 0 && (
          <p className="ag-fix">
            <span>
              {backend.key_variables?.join(", ")} is set on this computer, so {cli.label} uses it instead of your sign-in.
            </span>
            <button type="button" title="In EAK only. Undo it under Advanced." onClick={() => chooseSignIn(cli.tool, true)}>
              Use my sign-in
            </button>
          </p>
        )}
        {consent && (
          <section className="ag-consent" aria-label={`Connect ${consent.label} to EAK`}>
            <strong>{consent.label} needs EAK's tools to work on this project</strong>
            {CONNECT_CHANGES[consent.tool] && (
              <p>
                One file changes: <code>{CONNECT_CHANGES[consent.tool].file}</code> in your home folder. {consent.label}'s own command adds one entry there, named eak, that starts EAK's tool server (eak-mcp).{" "}
                {CONNECT_CHANGES[consent.tool].scope}
              </p>
            )}
            <p>
              {consent.label} can then read this design, and every change it wants to make comes back as a proposal: nothing changes until you
              apply it. Your messages and what it reads go to {consent.label}'s provider, under your own account.
            </p>
            <p className="muted">EAK asks this once. You can undo it at any time: Disconnect in Settings › AI tools removes the entry.</p>
            <div className="ag-actions">
              <button type="button" className="primary" onClick={() => void agree(consent)}>
                Connect and send
              </button>
              {canSendWithoutTools(consent.tool) && (
                <button type="button" title="Changes no settings. It cannot see or change the design and answers from this conversation only." onClick={() => void sendWithout()}>
                  Send without EAK's tools
                </button>
              )}
              <button type="button" onClick={() => setAsking(null)}>
                Cancel
              </button>
            </div>
          </section>
        )}
        <textarea
          aria-label="Engineering instruction"
          rows={3}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          placeholder={
            projectName
              ? `Ask about ${projectName}, attach PDFs/screenshots/files, or propose a schematic/PCB change… (Enter to send)`
              : "Ask an electronics engineering question or open a project to edit… (Enter to send)"
          }
          disabled={streaming.active}
        />
        <div className="ag-chat-composer-bar">
          <AgentPicker readiness={readiness} pick={pick} model={model} disabled={streaming.active} onPick={onPick} />
          <div className="ag-actions">
            <button
              type="button"
              disabled={streaming.active || attaching || !projectId}
              title={projectId ? "Attach PDFs, screenshots, datasheets, or code files" : "Open a project to attach files"}
              onClick={() => attachFileRef.current?.click()}
            >
              {attaching ? "Attaching…" : "+ Attach"}
            </button>
            <button
              type="button"
              disabled={streaming.active || attaching || !projectId}
              title={projectId ? "Attach a folder into the project" : "Open a project to attach folders"}
              onClick={() => attachFolderRef.current?.click()}
            >
              + Folder
            </button>
            <input
              ref={attachFileRef}
              type="file"
              multiple
              hidden
              aria-hidden="true"
              onChange={(e) => {
                void addFiles(e.target.files);
                e.target.value = "";
              }}
            />
            <input
              ref={attachFolderRef}
              type="file"
              multiple
              hidden
              aria-hidden="true"
              {...({ webkitdirectory: "" } as Record<string, string>)}
              onChange={(e) => {
                void addFiles(e.target.files);
                e.target.value = "";
              }}
            />
            {streaming.active ? (
              <button type="button" className="danger" onClick={() => void onStop()}>
                Stop generation
              </button>
            ) : (
              !consent && (
                <button type="button" className="primary" disabled={Boolean(sendBlocker)} title={sendBlocker ?? "Send instruction to EAK"} onClick={() => void submit()}>
                  Send
                </button>
              )
            )}
          </div>
        </div>
        <details className="ag-chat-advanced">
          <summary className="muted">Advanced</summary>
          {cli && backend && (backend.key_variables?.length ?? 0) > 0 && (
            <label className="row">
              <input
                type="checkbox"
                checked={ownSignIn}
                onChange={(e) => chooseSignIn(cli.tool, e.target.checked)}
              />{" "}
              Use my {cli.label} sign-in, not {backend.key_variables?.join(", ")} (in EAK only)
            </label>
          )}
          <div className="ag-chat-controls">
            <label className="ag-chat-select-label">
              <span>Role</span>
              <select aria-label="Lead agent" value={selectedLeadAgent} onChange={(e) => onSelectLeadAgent(e.target.value)} disabled={streaming.active}>
                {LEAD_AGENTS.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="ag-chat-select-label">
              <span>Changes</span>
              <select
                aria-label="Agent mode"
                title={cli ? `${cli.label} always proposes: you apply every change yourself` : AGENT_MODES.find((m) => m.id === selectedMode)?.detail}
                value={cli ? "manual" : selectedMode}
                onChange={(e) => onSelectMode(e.target.value as AgentMode)}
                disabled={streaming.active || cli !== null}
              >
                {AGENT_MODES.map((m) => (
                  <option key={m.id} value={m.id} title={m.detail}>
                    {m.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          {terminalOnly.length > 0 && (
            <p className="ag-fix">
              <span className="muted">Also installed. EAK cannot chat with these here, only open them in a terminal:</span>
              {terminalOnly.map((t) => (
                <button key={t.tool} type="button" disabled={!projectDir} title={projectDir ? `Start ${t.label} on this project in the Terminal workspace` : "Open a saved project first"} onClick={() => onOpenInTerminal(t)}>
                  Open {t.label} in a terminal
                </button>
              ))}
            </p>
          )}
        </details>
      </footer>
    </div>
  );
}
