// Model providers: optional infrastructure for EAK-native AI features, configured only here.
// Nothing in the EDA tools or the terminal needs it; terminal agents (pi, opencode, claude…)
// keep their own sign-in and EAK never reads their credentials.
//
// The connect flow is three plain steps for an electronics engineer: choose a provider from a
// short list, sign in on its web page (ADR-0088; only OpenRouter offers that to other programs) or
// paste the API key, press Connect. Connect saves and runs the backend's staged
// test, which also lists the provider's models; the engineer then picks a model from that list
// (picking saves and tests again). Rarely needed fields sit under "Advanced". Provider types and
// their endpoints come from the backend catalog. Keys go straight to the OS credential store
// and are never shown again: the key field is write-only and this component only learns
// `has_key`. A provider shows "Connected" only after the backend's test streamed a real reply.
import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import { ERROR_TITLES, resultSummary } from "./connectionText";
import { WebPage } from "./ExternalUrl";
import { KEY_PAGES } from "./links";
import { PerformancePanel } from "./PerformancePanel";
import { confirmed } from "./confirm";
import { OpenRouterButton, OpenRouterWait } from "./agents/SignInList";
import { running, useProgress } from "./agents/signIn";
import { isChatModel } from "./agents/readiness";
import type { ConnectionReport, ModelInfo, ProfileInput, ProviderSpec, ProviderView, StatusState } from "./types";

interface Draft {
  id: string | null;
  /** Catalog id; "" while no provider is chosen yet. */
  provider: string;
  label: string;
  base_url: string;
  model: string;
  org_id: string;
  project_id: string;
  key: string;
  hasKey: boolean;
}

const STATUS_NAMES: Record<StatusState, string> = {
  untested: "Not tested yet",
  connected: "Connected",
  authenticated: "Key accepted: choose a model",
  failed: "Failed",
};

export function statusLabel(p: ProviderView): string {
  const s = p.status;
  if (s.state === "failed" && s.error_class) return `Failed: ${ERROR_TITLES[s.error_class]}`;
  return STATUS_NAMES[s.state];
}

/** The short list shown first, in this order; everything else is under "Other provider". */
const FEATURED: Record<string, string> = {
  openrouter: "OpenRouter: sign in, no API key needed",
  anthropic: "Anthropic (Claude)",
  openai: "OpenAI (GPT)",
  google: "Google Gemini",
  ollama: "Ollama: a model on this computer",
  lmstudio: "LM Studio: a model on this computer",
};
const FEATURED_ORDER = Object.keys(FEATURED);

const fmtTokens = (n: number | null) => (n == null ? "unknown" : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));
const yesNo = (b: boolean | null) => (b == null ? "unknown" : b ? "yes" : "no");

/** Catalog suggestions plus discovered models, discovered entries winning. */
export function mergeModels(spec: ProviderSpec | undefined, discovered: ModelInfo[]): ModelInfo[] {
  const byId = new Map<string, ModelInfo>();
  for (const m of spec?.models ?? []) byId.set(m.id, m);
  for (const m of discovered) byId.set(m.id, m);
  return [...byId.values()];
}

function draftFor(p: ProviderView): Draft {
  return {
    id: p.id,
    provider: p.provider,
    label: p.label,
    base_url: p.base_url ?? "",
    model: p.model ?? "",
    org_id: p.org_id ?? "",
    project_id: p.project_id ?? "",
    key: "",
    hasKey: p.has_key,
  };
}

/** What the dialog opens on: its list, a blank form (short list or every provider), or one saved provider. */
export type ConnectStart = "key" | "other" | { profile: string };

const blankDraft = (): Draft => ({ id: null, provider: "", label: "", base_url: "", model: "", org_id: "", project_id: "", key: "", hasKey: false });

export function ModelSettings({ onClose, start }: { onClose: () => void; start?: ConnectStart }) {
  const [catalog, setCatalog] = useState<ProviderSpec[]>([]);
  const [providers, setProviders] = useState<ProviderView[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  // "Other provider or server" is chosen: the full catalog dropdown is shown.
  const [otherOpen, setOtherOpen] = useState(start === "other");
  const [discovered, setDiscovered] = useState<ModelInfo[]>([]);
  const [report, setReport] = useState<ConnectionReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [allModels, setAllModels] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const [importText, setImportText] = useState<string | null>(null);

  const reload = useCallback(async () => {
    const list = await api.modelProviders();
    setProviders(list);
    return list;
  }, []);
  // Escape closes the dialog wherever focus is (a handler on the dialog element misses
  // presses while focus is on the page behind or on the backdrop).
  useEffect(() => {
    const esc = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [onClose]);

  useEffect(() => {
    Promise.all([api.modelCatalog(), reload()])
      .then(([specs, list]) => {
        setCatalog(specs);
        const saved = typeof start === "object" ? list.find((p) => p.id === start.profile) : undefined;
        if (saved) {
          setDiscovered(saved.models);
          setOtherOpen(!(saved.provider in FEATURED));
          setDraft((d) => d ?? draftFor(saved));
        } else if (list.length === 0 || typeof start === "string") {
          // Nothing connected yet, or asked for: open the connect form straight away.
          setDraft((d) => d ?? blankDraft());
        }
      })
      .catch((e) => setError(String(e)));
    // `start` is where the dialog opens; it does not move it afterwards.
  }, [reload]);

  const spec = useMemo(() => catalog.find((s) => s.id === draft?.provider), [catalog, draft?.provider]);
  const models = useMemo(() => mergeModels(spec, discovered), [spec, discovered]);
  const featured = useMemo(
    () => FEATURED_ORDER.map((id) => catalog.find((s) => s.id === id && s.implemented)).filter((s): s is ProviderSpec => !!s),
    [catalog],
  );
  const others = useMemo(() => catalog.filter((s) => !featured.includes(s)), [catalog, featured]);

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const reset = () => {
    setReport(null);
    setInfo(null);
    setError(null);
  };

  const startNew = () => {
    reset();
    setDiscovered([]);
    setOtherOpen(false);
    setDraft(blankDraft());
  };

  const edit = (p: ProviderView) => {
    reset();
    setDiscovered(p.models);
    setOtherOpen(!featured.some((s) => s.id === p.provider));
    setDraft(draftFor(p));
  };

  const chooseProvider = (id: string) => {
    const s = catalog.find((x) => x.id === id);
    setDiscovered([]);
    setReport(null);
    setDraft((d) => d && { ...d, provider: id, base_url: "", model: "", org_id: "", project_id: "", label: d.id ? d.label : (s?.name ?? "") });
  };

  const save = async (d: Draft): Promise<ProviderView> => {
    const s = catalog.find((x) => x.id === d.provider)!;
    const input: ProfileInput = {
      id: d.id,
      label: d.label.trim() || s.name,
      provider: s.id,
      kind: s.kind,
      base_url: s.base_url_editable ? d.base_url.trim() || null : null,
      model: d.model.trim() || null,
      org_id: s.org_project ? d.org_id.trim() || null : null,
      project_id: s.org_project ? d.project_id.trim() || null : null,
    };
    const saved = await api.saveProvider(input, d.key.trim() || null);
    setDraft(draftFor(saved));
    await reload();
    return saved;
  };

  // Connect = save, then the staged test (which also lists the provider's models).
  const connect = (d: Draft) =>
    run(async () => {
      const saved = await save(d);
      setReport(null);
      setInfo(null);
      const r = await api.testConnection(saved.id);
      setReport(r);
      if (r.models.length) setDiscovered(r.models);
      // With no model chosen, the test may have picked one that answers.
      const now = (await reload()).find((p) => p.id === saved.id);
      if (now) setDraft(draftFor(now));
    });

  // The browser sign-in saved the key and tested the connection: show what it found.
  const signIn = useProgress().openrouter;
  useEffect(() => {
    if (!signIn?.profile || running(signIn)) return;
    void reload()
      .then((list) => {
        const p = list.find((x) => x.id === signIn.profile);
        if (!p) return;
        setDraft((d) => (d?.provider === p.provider && (!d.id || d.id === p.id) ? draftFor(p) : d));
        setDiscovered(p.models);
      })
      .catch((e) => setError(String(e)));
  }, [signIn, reload]);

  // Picking a model from the provider's list saves it and tests again.
  const pickModel = (id: string) => {
    if (!draft) return;
    const d = { ...draft, model: id };
    setDraft(d);
    if (id) connect(d);
  };

  const refreshModels = () =>
    run(async () => {
      const saved = await save(draft!);
      setInfo(null);
      try {
        const list = await api.listModels(saved.id);
        setDiscovered(list);
        setInfo(`The provider listed ${list.length} model(s).`);
      } catch (e) {
        setDiscovered([]);
        setInfo(`The provider did not list its models (${String(e)}). Type the model name instead.`);
      }
      await reload();
    });

  const testRow = (p: ProviderView) =>
    run(async () => {
      const r = await api.testConnection(p.id);
      await reload();
      setInfo(`${p.label}: ${resultSummary(r)}`);
    });

  const makeDefault = (p: ProviderView) =>
    run(async () => {
      setProviders(await api.setDefaultProvider(p.id));
    });

  const remove = (p: ProviderView) =>
    run(async () => {
      if (!(await confirmed(`Remove ${p.label} and delete its saved key?`))) return;
      await api.removeProvider(p.id);
      if (draft?.id === p.id) setDraft(null);
      await reload();
    });

  const clearKey = () =>
    run(async () => {
      const v = await api.clearKey(draft!.id!);
      setDraft({ ...draft!, hasKey: v.has_key });
      await reload();
      setInfo("Saved key deleted from this computer's password store.");
    });

  const copyText = (text: string, what: string) =>
    run(async () => {
      await navigator.clipboard.writeText(text);
      setInfo(`${what} copied to the clipboard.`);
    });

  const doExport = () =>
    run(async () => {
      setImportText(null);
      setExported(await api.exportProviders());
    });

  const doImport = () =>
    run(async () => {
      setProviders(await api.importProviders(importText ?? ""));
      setImportText(null);
      setInfo("Imported. Paste the API keys again on this computer, then press Test for each provider.");
    });

  const keyRequired = spec?.auth === "api_key";
  const needsAddress = spec?.group === "custom";
  const keyPage = spec ? KEY_PAGES[spec.id] : undefined;
  const signsIn = spec?.id === "openrouter";
  const keyField = spec && draft && keyRequired && (
    <>
      <label>
        {signsIn ? "Paste your API key" : "2. Paste your API key"}
        <input
          type="password"
          autoComplete="off"
          value={draft.key}
          placeholder={draft.hasKey ? "Saved on this computer (leave empty to keep it)" : "Paste the key here"}
          onChange={(e) => setDraft({ ...draft, key: e.target.value })}
        />
      </label>
      {keyPage && (
        <p aria-label="Where to get a key">
          <span className="muted">No key yet? </span>
          <WebPage url={keyPage} label={`Get a key from ${spec.name}`} />
        </p>
      )}
    </>
  );
  // Connect stays disabled until the required inputs are there, and says why.
  const missing = !spec
    ? "Choose a provider first."
    : keyRequired && !draft?.key.trim() && !draft?.hasKey
      ? spec.id === "openrouter"
        ? "Sign in first, or paste an API key."
        : "Paste your API key first."
      : needsAddress && !draft?.base_url.trim()
        ? "Enter the server address first."
        : null;
  const chosen = models.find((m) => m.id === draft?.model);
  const listed = models.filter((m) => allModels || m === chosen || isChatModel(m));
  const someLeftOut = models.some((m) => !isChatModel(m));

  return (
    <div className="modal-backdrop">
      <div className="modal" role="dialog" aria-modal="true" aria-label="Model settings">
        <header className="modal-head">
          <h2>AI models (optional)</h2>
          <button type="button" onClick={onClose}>
            Close
          </button>
        </header>
        <p className="muted">
          Connect your own AI model account for EAK's AI features; the schematic, PCB and terminal agents work without it. Your key is kept in
          this computer's password store, never in project files, and is not shown again.
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        {info && <p className="muted">{info}</p>}
        <section aria-label="Providers">
          {providers.length > 0 && <h3>Your models</h3>}
          <ul className="providers">
            {providers.map((p) => (
              <li key={p.id}>
                <span>
                  <strong>{p.label}</strong> {p.is_default && <span className="badge">default</span>}{" "}
                  <span className="muted">{p.model ?? "no model chosen"}</span>
                  <br />
                  <span className={p.status.state === "connected" ? "ok" : p.status.state === "failed" ? "error" : "muted"} aria-label={`Status of ${p.label}`}>
                    {statusLabel(p)}
                  </span>
                  {p.key_error ? (
                    <span className="error"> · cannot read the saved key: {p.key_error}</span>
                  ) : (
                    p.needs_key && !p.has_key && <span className="muted"> · no key saved</span>
                  )}
                </span>
                <span className="row">
                  <button type="button" disabled={busy} onClick={() => edit(p)} aria-label={`Change ${p.label}`}>
                    Change
                  </button>
                  <button type="button" disabled={busy} onClick={() => testRow(p)} aria-label={`Test ${p.label}`}>
                    Test
                  </button>
                  {!p.is_default && (
                    <button type="button" disabled={busy} onClick={() => makeDefault(p)} aria-label={`Make ${p.label} the default`}>
                      Make default
                    </button>
                  )}
                  <button type="button" disabled={busy} onClick={() => remove(p)} aria-label={`Remove ${p.label}`}>
                    Remove
                  </button>
                </span>
              </li>
            ))}
          </ul>
          {!draft && (
            <button type="button" className="primary" disabled={busy || catalog.length === 0} onClick={startNew}>
              Connect a model
            </button>
          )}
        </section>
        {draft && (
          <form
            aria-label="Connect a model"
            onSubmit={(e) => {
              e.preventDefault();
              if (!missing) connect(draft);
            }}
          >
            <h3>{draft.id ? `Change ${draft.label}` : "Connect a model"}</h3>
            <fieldset className="provider-choice">
              <legend>1. Choose your AI provider</legend>
              {featured.map((s) => (
                <label key={s.id} className="inline">
                  <input
                    type="radio"
                    name="provider"
                    checked={!otherOpen && draft.provider === s.id}
                    onChange={() => {
                      setOtherOpen(false);
                      chooseProvider(s.id);
                    }}
                  />
                  {FEATURED[s.id]}
                </label>
              ))}
              <label className="inline">
                <input
                  type="radio"
                  name="provider"
                  checked={otherOpen}
                  onChange={() => {
                    setOtherOpen(true);
                    chooseProvider("");
                  }}
                />
                Other provider or server
              </label>
              {otherOpen && (
                <label>
                  Other provider
                  <select value={draft.provider} onChange={(e) => chooseProvider(e.target.value)}>
                    <option value="" disabled>
                      Choose…
                    </option>
                    {others
                      .filter((s) => s.implemented)
                      .map((s) => (
                        <option key={s.id} value={s.id}>
                          {s.name}
                        </option>
                      ))}
                    {others
                      .filter((s) => !s.implemented)
                      .map((s) => (
                        <option key={s.id} value={s.id} disabled title={s.note ?? undefined}>
                          {s.name} (not available yet)
                        </option>
                      ))}
                  </select>
                </label>
              )}
              {otherOpen && spec?.note && <p className="muted">{spec.note}</p>}
            </fieldset>
            {signsIn && (
              <div className="si" aria-label="Sign in with OpenRouter">
                <p>
                  <strong>2. Sign in</strong> <span className="muted">{signIn ? signIn.detail : "Your browser opens the OpenRouter page. One account gives you models from many companies; you pay OpenRouter for what you use."}</span>
                </p>
                <div className="row">
                  <OpenRouterButton progress={signIn} again={draft.hasKey} />
                  <OpenRouterWait progress={signIn} />
                </div>
              </div>
            )}
            {signsIn ? (
              <details className="advanced">
                <summary>Use an API key instead</summary>
                {keyField}
              </details>
            ) : (
              keyField
            )}
            {(spec?.id === "anthropic" || spec?.id === "openai") && (
              <p className="muted">
                {spec.name} lets other programs in only with an API key. To use your {spec.id === "anthropic" ? "Claude plan, sign in with Claude Code" : "ChatGPT plan, sign in with Codex"} in the Agents workspace instead.
              </p>
            )}
            {spec?.group === "local" && <p className="muted">Start {spec.name.replace(/ \(local\)$/, "")} on this computer first, then press Connect.</p>}
            {spec && needsAddress && (
              <label>
                {keyRequired ? "Server address" : "2. Server address"}
                <input value={draft.base_url} placeholder="https://host/v1" onChange={(e) => setDraft({ ...draft, base_url: e.target.value })} />
              </label>
            )}
            {spec && draft.id && (
              <div className="model-step">
                {models.length > 0 ? (
                  <label>
                    3. Model
                    <select value={draft.model} disabled={busy} onChange={(e) => pickModel(e.target.value)}>
                      <option value="">{spec.kind === "anthropic" ? "Provider's default" : "Choose a model…"}</option>
                      {draft.model && !chosen && <option value={draft.model}>{draft.model}</option>}
                      {listed.map((m) => (
                        <option key={m.id} value={m.id}>
                          {m.name ?? m.id}
                        </option>
                      ))}
                    </select>
                  </label>
                ) : (
                  <label>
                    3. Model name
                    <input value={draft.model} placeholder="as the provider names it" onChange={(e) => setDraft({ ...draft, model: e.target.value })} />
                  </label>
                )}
                {someLeftOut && (
                  <label className="row">
                    <input type="checkbox" checked={allModels} onChange={(e) => setAllModels(e.target.checked)} /> Show all models, also those that may not chat
                  </label>
                )}
                {chosen && (
                  <p className="muted" aria-label="Model details">
                    <code>{chosen.id}</code> · {chosen.source === "discovered" ? "listed by the provider" : "suggested by EAK (not checked)"} · context{" "}
                    {fmtTokens(chosen.context_window)} · max reply {fmtTokens(chosen.max_output_tokens)} · tools {yesNo(chosen.tools)} · images{" "}
                    {yesNo(chosen.vision)}
                  </p>
                )}
              </div>
            )}
            {spec && (
              <details className="advanced">
                <summary>Advanced</summary>
                <label>
                  Name in your list
                  <input value={draft.label} placeholder={spec.name} onChange={(e) => setDraft({ ...draft, label: e.target.value })} />
                </label>
                {spec.base_url_editable && !needsAddress && (
                  <label>
                    Server address
                    <input value={draft.base_url} placeholder={spec.base_url ?? ""} onChange={(e) => setDraft({ ...draft, base_url: e.target.value })} />
                  </label>
                )}
                {!spec.base_url_editable && (
                  <p className="muted" aria-label="Endpoint">
                    Server address: {spec.base_url} (set by EAK)
                  </p>
                )}
                {!keyRequired && (
                  <label>
                    API key (only if your server needs one)
                    <input
                      type="password"
                      autoComplete="off"
                      value={draft.key}
                      placeholder={draft.hasKey ? "Saved on this computer (leave empty to keep it)" : ""}
                      onChange={(e) => setDraft({ ...draft, key: e.target.value })}
                    />
                  </label>
                )}
                {spec.org_project && (
                  <div className="row">
                    <label>
                      Organization ID (optional)
                      <input value={draft.org_id} onChange={(e) => setDraft({ ...draft, org_id: e.target.value })} />
                    </label>
                    <label>
                      Project ID (optional)
                      <input value={draft.project_id} onChange={(e) => setDraft({ ...draft, project_id: e.target.value })} />
                    </label>
                  </div>
                )}
                {draft.id && (draft.hasKey || spec.discovery) && (
                  <div className="row">
                    {draft.hasKey && (
                      <button type="button" disabled={busy} onClick={clearKey}>
                        Forget saved key
                      </button>
                    )}
                    {spec.discovery && (
                      <button type="button" disabled={busy} onClick={refreshModels}>
                        Refresh model list
                      </button>
                    )}
                  </div>
                )}
              </details>
            )}
            <div className="row">
              <button type="submit" className="primary" disabled={busy || missing !== null} title={missing ?? undefined}>
                {busy ? "Connecting…" : "Connect"}
              </button>
              <button type="button" disabled={busy} onClick={() => setDraft(null)}>
                {draft.id ? "Done" : "Cancel"}
              </button>
            </div>
            {report && (
              <div role="status" className={report.ok ? "ok" : report.state === "authenticated" ? undefined : "error"}>
                <strong>{resultSummary(report)}</strong>
                <details>
                  <summary>Details</summary>
                  <p>
                    {report.message} ({report.latency_ms} ms)
                  </p>
                  <ul className="stages">
                    {report.stages.map((s) => (
                      <li key={s.stage}>
                        {s.ok === true ? "✓" : s.ok === false ? "✗" : "–"} {s.stage}: {s.message}
                      </li>
                    ))}
                  </ul>
                </details>
              </div>
            )}
          </form>
        )}
        <details className="transfer">
          <summary>Copy settings to another computer</summary>
          <div className="row">
            <button type="button" disabled={busy || providers.length === 0} onClick={doExport}>
              Export (no keys)
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setExported(null);
                setImportText("");
              }}
            >
              Import
            </button>
          </div>
          {exported !== null && (
            <div className="row">
              <textarea aria-label="Exported provider configuration" readOnly rows={6} value={exported} />
              <button type="button" disabled={busy} onClick={() => copyText(exported ?? "", "Export")}>
                Copy
              </button>
            </div>
          )}
          {importText !== null && (
            <div className="row">
              <textarea aria-label="Provider configuration to import" rows={6} value={importText} onChange={(e) => setImportText(e.target.value)} />
              <button type="button" disabled={busy || !importText.trim()} onClick={doImport}>
                Import providers
              </button>
            </div>
          )}
        </details>
        <PerformancePanel />
      </div>
    </div>
  );
}
