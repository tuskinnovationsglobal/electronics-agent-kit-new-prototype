// Ways to connect an agent, the easy ones first (ADR-0087): sign in with an account, then models on
// this computer, and an API key only behind "Use an API key instead". The Agents workspace shows it
// when nothing can answer yet and under "Sign in or connect"; Settings › AI tools shows the same list.
import { useState, type ReactNode } from "react";
import { api } from "../api";
import { resultSummary } from "../connectionText";
import { Pill } from "../design/ui";
import { WebPage } from "../ExternalUrl";
import { KEY_PAGES, LOCAL_PROGRAMS } from "../links";
import type { ConnectStart } from "../ModelSettings";
import type { ToolStatus } from "../settings/aiTools";
import type { CliRef, Readiness } from "./readiness";
import { cancelProvider, running, startAgent, startProvider, useProgress, type Progress } from "./signIn";
import { agentState, answersInEak, providerState, savedProvider, type RowState } from "./signInModel";
import "./signin.css";

const OPENROUTER = { id: "openrouter", label: "OpenRouter" };
/** The companies most people have a key from; the rest are under "Other provider". */
const KEY_COMPANIES = [
  { id: "anthropic", label: "Anthropic" },
  { id: "openai", label: "OpenAI" },
  { id: "google", label: "Google" },
];

interface Props {
  readiness: Readiness;
  checking: boolean;
  onRecheck: () => Promise<void>;
  onConnect: (start: ConnectStart) => void;
  /** Shows the Terminal workspace, where an agent's install and sign-in run. */
  showTerminal?: () => void;
  onOpenInTerminal?: (cli: CliRef) => void;
}

const message = (e: unknown) => String(e instanceof Error ? e.message : e).replace(/^Error: /, "");

function Row({ id, name, state, children, below }: { id: string; name: string; state: RowState; children: ReactNode; below?: ReactNode }) {
  return (
    <li className="si-row" data-connect={id} aria-label={name}>
      <div className="si-text">
        <span className="si-name">
          <strong>{name}</strong> <Pill tone={state.tone}>{state.text}</Pill>
        </span>
        {state.detail && (
          <span className={state.tone === "bad" ? "si-detail error" : "si-detail muted"} role={state.tone === "bad" ? "alert" : undefined}>
            {state.detail}
          </span>
        )}
        {below}
      </div>
      <div className="si-actions">{children}</div>
    </li>
  );
}

function AgentRow({ tool, progress, showTerminal, onOpenInTerminal }: { tool: ToolStatus; progress?: Progress; showTerminal?: () => void; onOpenInTerminal?: (cli: CliRef) => void }) {
  const [copied, setCopied] = useState(false);
  const state = agentState(tool, progress);
  const start = async (kind: "install" | "sign_in") => {
    try {
      await startAgent(kind, tool, tool.own_sign_in === true);
      showTerminal?.();
    } catch {
      // The row shows why.
    }
  };
  if (progress && running(progress)) {
    return (
      <Row id={tool.id} name={tool.label} state={state} below={progress.kind === "sign_in" && tool.sign_in_note ? <span className="si-detail muted">{tool.sign_in_note}</span> : null}>
        {showTerminal && (
          <button type="button" onClick={showTerminal}>
            Show the terminal
          </button>
        )}
      </Row>
    );
  }
  if (!tool.binary) {
    const command = tool.install_command;
    return (
      <Row
        id={tool.id}
        name={tool.label}
        state={state}
        below={
          command ? (
            <span className="si-command">
              <code>{command}</code>
              <button
                type="button"
                className="web-page"
                aria-label={`Copy the ${tool.label} install command`}
                onClick={() =>
                  void navigator.clipboard.writeText(command).then(
                    () => setCopied(true),
                    () => setCopied(false),
                  )
                }
              >
                {copied ? "Copied" : "Copy"}
              </button>
            </span>
          ) : null
        }
      >
        {command && (
          <button type="button" title="Runs the command shown here, in the Terminal workspace" onClick={() => void start("install")}>
            Install {tool.label}
          </button>
        )}
        <WebPage url={tool.install_url} label={`${tool.label} install page`} text="Install page" />
      </Row>
    );
  }
  const connected = tool.own_sign_in === true;
  return (
    <Row id={tool.id} name={tool.label} state={state}>
      <button type="button" className={connected ? undefined : "primary"} title={`Starts ${tool.label}'s own sign-in, which opens your browser`} onClick={() => void start("sign_in")}>
        {connected ? "Sign in again" : `Sign in with ${tool.label}`}
      </button>
      {!answersInEak(tool) && onOpenInTerminal && (
        <button type="button" onClick={() => onOpenInTerminal({ tool: tool.id, label: tool.label })}>
          Open in terminal
        </button>
      )}
    </Row>
  );
}

/** Sign in with OpenRouter on its own page. Also used by Model settings. */
export function OpenRouterRow({ readiness, onConnect }: { readiness: Readiness; onConnect: (start: ConnectStart) => void }) {
  const progress = useProgress()[OPENROUTER.id];
  const saved = savedProvider(readiness, OPENROUTER.id);
  const state = providerState(saved, progress, "One account for models from many companies. You pay OpenRouter for what you use.");
  const profile = progress?.profile ?? saved?.id;
  return (
    <Row id={OPENROUTER.id} name={OPENROUTER.label} state={state} below={<OpenRouterWait progress={progress} />}>
      <OpenRouterButton progress={progress} again={state.tone === "ok"} />
      {!running(progress) && profile && state.tone !== "neutral" && (
        <button type="button" onClick={() => onConnect({ profile })}>
          {state.text === "Choose a model" || progress?.phase === "unverified" ? "Choose a model…" : "Settings…"}
        </button>
      )}
    </Row>
  );
}

export function OpenRouterButton({ progress, again = false }: { progress?: Progress; again?: boolean }) {
  if (progress?.phase === "waiting") {
    return (
      <button type="button" onClick={() => void cancelProvider(OPENROUTER.id)}>
        Cancel
      </button>
    );
  }
  return (
    <button type="button" className={again ? undefined : "primary"} disabled={running(progress)} title={running(progress) ? "Testing the connection…" : "Opens the OpenRouter sign-in page in your browser"} onClick={() => void startProvider(OPENROUTER.id, OPENROUTER.label)}>
      {again ? "Sign in again" : "Sign in with OpenRouter"}
    </button>
  );
}

/** The address of the sign-in page while EAK waits for the browser. */
export function OpenRouterWait({ progress }: { progress?: Progress }) {
  if (progress?.phase !== "waiting" || !progress.url) return null;
  const url = progress.url;
  return (
    <span className="si-command">
      {progress.opened === false ? <code>{url}</code> : <span className="muted">Did no page open?</span>}
      <button type="button" className="web-page" onClick={() => void navigator.clipboard.writeText(url).catch(() => undefined)}>
        Copy the address
      </button>
    </span>
  );
}

export function SignInList({ readiness, checking, onRecheck, onConnect, showTerminal, onOpenInTerminal }: Props) {
  const progress = useProgress();
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<{ provider: string; text: string } | null>(null);
  const tools = readiness.tools ?? [];
  const others = tools.filter((t) => !answersInEak(t));
  const agent = (t: ToolStatus) => <AgentRow key={t.id} tool={t} progress={progress[t.id]} showTerminal={showTerminal} onOpenInTerminal={onOpenInTerminal} />;

  // Set the local server up with its default address; the test picks a model that answers.
  const setUpLocal = async (provider: string) => {
    setBusy(provider);
    setError(null);
    try {
      const spec = (await api.modelCatalog()).find((s) => s.id === provider);
      if (!spec) throw new Error(`EAK does not know the provider ${provider}`);
      const saved = await api.saveProvider({ id: null, label: spec.name, provider, kind: spec.kind, base_url: null, model: null, org_id: null, project_id: null }, null);
      const r = await api.testConnection(saved.id);
      if (!r.ok) setError({ provider, text: resultSummary(r) });
      await onRecheck();
    } catch (e) {
      setError({ provider, text: message(e) });
    } finally {
      setBusy(null);
    }
  };

  const local = ({ provider, label, url }: (typeof LOCAL_PROGRAMS)[number]) => {
    const saved = savedProvider(readiness, provider);
    const found = readiness.local_detected.find((l) => l.provider === provider);
    const state: RowState =
      error?.provider === provider
        ? { tone: "bad", text: "Failed", detail: error.text }
        : saved && saved.status !== "not running"
          ? providerState(saved, undefined, "")
          : found
            ? { tone: "info", text: "Running", detail: found.models === 0 ? `It has no model yet: download one in ${label} first.` : `${found.models} model${found.models === 1 ? "" : "s"} on this computer.` }
            : { tone: "neutral", text: "Not running", detail: "If it is installed, start it and press Check again." };
    return (
      <Row key={provider} id={provider} name={label} state={state}>
        {saved ? (
          <button type="button" onClick={() => onConnect({ profile: saved.id })}>
            Settings…
          </button>
        ) : found ? (
          <button type="button" className="primary" disabled={busy !== null || found.models === 0} title={found.models === 0 ? `Download a model in ${label} first` : busy ? "Trying the model…" : `Use a model that ${label} runs`} onClick={() => void setUpLocal(provider)}>
            {busy === provider ? "Connecting…" : `Use ${label}`}
          </button>
        ) : (
          <WebPage url={url} label={`Get ${label}`} />
        )}
      </Row>
    );
  };

  return (
    <div className="si" role="group" aria-label="Choose how to start">
      <section aria-label="Sign in with your account">
        <h3>Sign in with your account</h3>
        <p className="muted">Your browser opens the company's own sign-in page. EAK never sees your password.</p>
        <ul className="si-list">
          {tools.filter(answersInEak).map(agent)}
          <OpenRouterRow readiness={readiness} onConnect={onConnect} />
        </ul>
        {others.length > 0 && (
          <details className="si-more">
            <summary>More agents, which open in a terminal ({others.map((t) => t.label).join(", ")})</summary>
            <ul className="si-list">{others.map(agent)}</ul>
          </details>
        )}
      </section>
      <section aria-label="Models on this computer">
        <h3>
          Models on this computer <Pill>No sign-in needed</Pill>
        </h3>
        <ul className="si-list">{LOCAL_PROGRAMS.map(local)}</ul>
      </section>
      <details className="si-more si-key" onToggle={(e) => e.currentTarget.open && e.currentTarget.scrollIntoView?.({ block: "nearest" })}>
        <summary>Use an API key instead</summary>
        <p className="muted">These companies let other programs in only with an API key. To use a Claude or ChatGPT plan, sign in with Claude Code or Codex above. A key is kept in this computer's password store.</p>
        <div className="si-actions">
          <button type="button" onClick={() => onConnect("key")}>
            Paste an API key…
          </button>
          <button type="button" onClick={() => onConnect("other")}>
            Other provider…
          </button>
          {KEY_COMPANIES.map((c) => (
            <WebPage key={c.id} url={KEY_PAGES[c.id]} label={`Get a key from ${c.label}`} />
          ))}
        </div>
      </details>
      <p>
        <button type="button" className="web-page" disabled={checking} title={checking ? "Checking…" : "Look for agents, sign-ins and local models again"} onClick={() => void onRecheck()}>
          {checking ? "Checking…" : "Check again"}
        </button>
      </p>
    </div>
  );
}
