// Shown when no agent can answer yet: at most three ways to start, then the advanced path.
import { useState, type ReactNode } from "react";
import { api } from "../api";
import { resultSummary, type ConnectStart } from "../ModelSettings";
import type { CliRef, Readiness } from "./readiness";

interface Props {
  readiness: Readiness;
  checking: boolean;
  signingIn: CliRef | null;
  onSignIn: (cli: CliRef) => void;
  onConnect: (start: ConnectStart) => void;
  onRecheck: () => Promise<void>;
}

function Card({ title, children, actions }: { title: string; children: ReactNode; actions: ReactNode }) {
  return (
    <section className="ag-setup-card" aria-label={title}>
      <h3>{title}</h3>
      <p className="muted">{children}</p>
      <div className="ag-actions">{actions}</div>
    </section>
  );
}

export function AgentSetup({ readiness, checking, signingIn, onSignIn, onConnect, onRecheck }: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const clis = readiness.signed_out;
  const locals = readiness.local_detected;

  // Set the local server up with its default address; the test picks a model that answers.
  const setUpLocal = async (provider: string) => {
    setBusy(true);
    setError(null);
    try {
      const spec = (await api.modelCatalog()).find((s) => s.id === provider);
      if (!spec) throw new Error(`EAK does not know the provider ${provider}`);
      const saved = await api.saveProvider({ id: null, label: spec.name, provider, kind: spec.kind, base_url: null, model: null, org_id: null, project_id: null }, null);
      const r = await api.testConnection(saved.id);
      if (!r.ok) setError(resultSummary(r));
      await onRecheck();
    } catch (e) {
      setError(String(e instanceof Error ? e.message : e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="ag-setup" role="group" aria-label="Choose how to start">
      <h2>Choose an agent to start</h2>
      {error && (
        <p role="alert" className="ag-notice bad">
          {error}
        </p>
      )}
      <div className="ag-setup-cards">
        {clis.length > 0 && (
          <Card
            title={`Sign in to ${clis.map((c) => c.label).join(" or ")}`}
            actions={clis.map((c, i) => (
              <button
                key={c.tool}
                type="button"
                className={i === 0 ? "primary" : undefined}
                disabled={signingIn?.tool === c.tool}
                title={signingIn?.tool === c.tool ? "Its sign-in is open in the Terminal workspace" : `Run ${c.label}'s own sign-in in the Terminal workspace`}
                onClick={() => onSignIn(c)}
              >
                {signingIn?.tool === c.tool ? "Waiting for sign-in…" : clis.length > 1 ? `Sign in to ${c.label}` : "Sign in"}
              </button>
            ))}
          >
            Already installed on this computer. It works with your own subscription or account, and EAK never sees its password or key.
          </Card>
        )}
        {locals.length > 0 && (
          <Card
            title={`Use a local model (${locals.map((l) => l.label).join(", ")} detected)`}
            actions={locals.map((l) => (
              <button
                key={l.provider}
                type="button"
                disabled={busy || l.models === 0}
                title={l.models === 0 ? `${l.label} has no model yet: download one in ${l.label} first` : busy ? "Trying the model…" : `Use a model that ${l.label} runs`}
                onClick={() => void setUpLocal(l.provider)}
              >
                {busy ? "Connecting…" : `Use ${l.label}`}
              </button>
            ))}
          >
            Runs on this computer and needs no account. Small models can make more mistakes with design tools.
          </Card>
        )}
        <Card
          title="Paste an API key"
          actions={
            <button type="button" onClick={() => onConnect("key")}>
              Paste an API key…
            </button>
          }
        >
          For an Anthropic, OpenAI or Google account. The key is kept in this computer's password store.
        </Card>
      </div>
      <p className="ag-setup-more">
        <button type="button" className="ag-link" onClick={() => onConnect("other")}>
          Other provider…
        </button>
        <button type="button" className="ag-link" disabled={checking} title={checking ? "Checking…" : "Look for agents and local models on this computer again"} onClick={() => void onRecheck()}>
          {checking ? "Checking…" : "Check again"}
        </button>
      </p>
    </div>
  );
}
