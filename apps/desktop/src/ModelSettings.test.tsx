// Model provider settings against a mocked Tauri IPC: the three-step connect flow (choose a
// provider from a short list, paste the key, Connect = save + staged test), picking the model
// from the provider's own list, plain failure reasons, write-only keys, the Advanced fields,
// default provider, and export/import without secrets.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { IPC_COMMANDS } from "./api";
import { App } from "./App";
import { resetSignIns } from "./agents/signIn";
import { ModelSettings } from "./ModelSettings";
import type { ConnectionReport, ModelInfo, ProviderSpec, ProviderView } from "./types";

type Call = { cmd: string; args: Record<string, any> };
let calls: Call[];
let providers: ProviderView[];
let modelListFails: boolean;
// When true, `performance_settings` fails (S21: the Performance section must say so, with Retry).
let performanceFails: boolean;
let nextReport: ConnectionReport;
/** The model the backend's test picks when none is chosen (`ModelSettings::test_connection`). */
let pickedModel: string | null;
const SECRET = "sk-ui-secret-123";

const model = (id: string, extra: Partial<ModelInfo> = {}): ModelInfo => ({
  id,
  name: null,
  context_window: null,
  max_output_tokens: null,
  tools: null,
  vision: null,
  source: "discovered",
  ...extra,
});

const spec = (s: Partial<ProviderSpec> & Pick<ProviderSpec, "id" | "name">): ProviderSpec => ({
  group: "cloud",
  kind: "open_ai_compatible",
  base_url: null,
  base_url_editable: false,
  auth: "api_key",
  org_project: false,
  discovery: true,
  implemented: true,
  note: null,
  models: [],
  ...s,
});

const CATALOG: ProviderSpec[] = [
  spec({ id: "openai", name: "OpenAI", base_url: "https://api.openai.com/v1", org_project: true }),
  spec({
    id: "anthropic",
    name: "Anthropic",
    kind: "anthropic",
    base_url: "https://api.anthropic.com",
    models: [model("claude-opus-5-5", { name: "Claude Opus 5.5", tools: true, source: "catalog" })],
  }),
  spec({ id: "openrouter", name: "OpenRouter", base_url: "https://openrouter.ai/api/v1" }),
  spec({ id: "groq", name: "Groq", base_url: "https://api.groq.com/openai/v1" }),
  spec({ id: "ollama", name: "Ollama (local)", group: "local", kind: "ollama", base_url: "http://localhost:11434", base_url_editable: true, auth: "optional_api_key" }),
  spec({
    id: "openai-compatible",
    name: "Custom OpenAI-compatible endpoint",
    group: "custom",
    base_url_editable: true,
    auth: "optional_api_key",
    note: "Any server implementing the OpenAI /chat/completions API.",
  }),
  spec({ id: "amazon-bedrock", name: "Amazon Bedrock", implemented: false, discovery: false, note: "Needs AWS SigV4 request signing." }),
];

const BIG = model("gpt-big", { name: "GPT Big", context_window: 200000, max_output_tokens: 8192, tools: true, vision: false });

const connected: ConnectionReport = {
  state: "connected",
  ok: true,
  latency_ms: 42,
  message: "Connected to anthropic:claude-opus-5-5; streamed 1 chunk(s); the model replied: OK",
  error_class: null,
  stages: [
    { stage: "configuration", ok: true, message: "endpoint https://api.anthropic.com" },
    { stage: "authentication", ok: true, message: "credentials accepted; 1 model(s) listed" },
    { stage: "model", ok: true, message: "claude-opus-5-5 is offered" },
    { stage: "invocation", ok: true, message: "streamed" },
  ],
  models: [],
};

const authenticated: ConnectionReport = {
  state: "authenticated",
  ok: false,
  latency_ms: 30,
  message: "Authenticated. Choose a model to finish the connection test.",
  error_class: null,
  stages: [
    { stage: "configuration", ok: true, message: "endpoint https://api.openai.com/v1" },
    { stage: "authentication", ok: true, message: "credentials accepted; 1 model(s) listed" },
    { stage: "model", ok: null, message: "no model chosen" },
  ],
  models: [BIG],
};

function view(p: Record<string, any>, hasKey: boolean): ProviderView {
  const s = CATALOG.find((x) => x.id === p.provider)!;
  return {
    id: p.id ?? "prov-1",
    label: p.label,
    provider: p.provider,
    kind: p.kind,
    base_url: p.base_url ?? null,
    model: p.model ?? null,
    org_id: p.org_id ?? null,
    project_id: p.project_id ?? null,
    models: [],
    status: { state: "untested", error_class: null, message: null, checked_at_ms: null, model: null },
    provider_name: s.name,
    endpoint: p.base_url ?? s.base_url ?? "",
    has_key: hasKey,
    needs_key: s.auth === "api_key",
    key_error: null,
    is_default: true,
  };
}

beforeEach(() => {
  calls = [];
  resetSignIns();
  providers = [];
  modelListFails = false;
  performanceFails = false;
  nextReport = connected;
  pickedModel = null;
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, any>;
    calls.push({ cmd, args });
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown command ${cmd}`);
    switch (cmd) {
      case "recent_projects":
        return [];
      case "performance_settings":
        if (performanceFails) throw "settings file unreadable";
        return { mode: "balanced", custom: { analysis_jobs: 2, background_jobs: 1, cache_budget_mb: 256, pixel_ratio_cap: 2, antialias: true, scrollback_lines: 5000 } };
      case "model_catalog":
        return CATALOG;
      case "model_providers":
        return providers;
      case "model_save_provider": {
        const prev = providers.find((x) => x.id === args.profile.id);
        const v = view(args.profile, Boolean(args.api_key) || (prev?.has_key ?? false));
        providers = [...providers.filter((x) => x.id !== v.id), v];
        return v;
      }
      case "open_web_page":
        return null;
      case "provider_sign_in_start":
        return { url: "https://openrouter.ai/auth?state=x", opened: true };
      case "provider_sign_in_finish": {
        const v = view({ id: "or-1", label: "OpenRouter", provider: "openrouter", kind: "open_ai_compatible" }, true);
        providers = [v];
        return v;
      }
      case "model_list_models":
        if (modelListFails) throw "Invalid base URL: HTTP 404";
        return [BIG];
      case "model_test_connection": {
        providers = providers.map((x) => (x.id === args.id ? { ...x, model: x.model ?? pickedModel, status: { ...x.status, state: nextReport.state, error_class: nextReport.error_class } } : x));
        return nextReport;
      }
      case "model_set_default":
        providers = providers.map((x) => ({ ...x, is_default: x.id === args.id }));
        return providers;
      case "model_remove_provider":
        providers = providers.filter((x) => x.id !== args.id);
        return null;
      case "model_clear_key":
        providers = providers.map((x) => (x.id === args.id ? { ...x, has_key: false } : x));
        return providers.find((x) => x.id === args.id);
      case "model_export_config":
        return JSON.stringify({ format: "eak-model-providers", version: 1, providers: providers.map((p) => ({ id: p.id, label: p.label, provider: p.provider })) });
      case "model_import_config":
        return providers;
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
});

afterEach(() => {
  cleanup();
  clearMocks();
});

async function openPanel() {
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  fireEvent.click(screen.getByRole("button", { name: "AI tools" }));
  fireEvent.click(screen.getByRole("button", { name: "Model settings…" }));
  await screen.findByRole("dialog", { name: "Model settings" });
}

const choose = async (name: string) => fireEvent.click(await screen.findByRole("radio", { name }));
const connectButton = () => screen.getByRole("button", { name: "Connect" }) as HTMLButtonElement;
const saves = () => calls.filter((c) => c.cmd === "model_save_provider");

describe("model provider sign-in", () => {
  it("opens on the connect form when nothing is connected, with a short provider list", async () => {
    await openPanel();
    expect(screen.getByRole("heading", { name: "AI models (optional)" })).toBeTruthy();
    expect(screen.getByText(/terminal agents work without it/)).toBeTruthy();
    const form = await screen.findByRole("form", { name: "Connect a model" });
    const radios = within(form).getAllByRole("radio") as HTMLInputElement[];
    // The short list comes first in its own order, then "Other".
    expect(radios.map((r) => r.closest("label")!.textContent)).toEqual([
      "OpenRouter: sign in, no API key needed",
      "Anthropic (Claude)",
      "OpenAI (GPT)",
      "Ollama: a model on this computer",
      "Other provider or server",
    ]);
    // Nothing is pre-selected, and Connect says why it is disabled.
    expect(radios.some((r) => r.checked)).toBe(false);
    expect(connectButton().disabled).toBe(true);
    expect(connectButton().title).toBe("Choose a provider first.");
  });

  // Regression (unrun): Escape must close the dialog even when focus is outside it.
  it("Escape closes the dialog", async () => {
    await openPanel();
    fireEvent.keyDown(document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Model settings" })).toBeNull());
  });

  it("asks only for the key; where to get one is shown; endpoint and IDs are under Advanced", async () => {
    await openPanel();
    await choose("Anthropic (Claude)");
    expect(connectButton().title).toBe("Paste your API key first.");
    fireEvent.click(screen.getByRole("button", { name: "Get a key from Anthropic" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "open_web_page")?.args).toEqual({ url: "https://console.anthropic.com/settings/keys" }));
    expect(screen.queryByLabelText("Server address")).toBeNull();
    expect(screen.queryByLabelText(/^3\. Model/)).toBeNull();
    fireEvent.click(screen.getByText("Advanced"));
    expect(screen.getByLabelText("Endpoint").textContent).toContain("https://api.anthropic.com (set by EAK)");
    // OpenAI offers organization / project ids (under Advanced); Anthropic does not.
    expect(screen.queryByLabelText("Organization ID (optional)")).toBeNull();
    await choose("OpenAI (GPT)");
    expect(screen.getByLabelText("Organization ID (optional)")).toBeTruthy();
  });

  it("OpenRouter signs in on its web page: no key is asked, and Connected follows the test", async () => {
    pickedModel = "vendor/model";
    await openPanel();
    await choose("OpenRouter: sign in, no API key needed");
    expect(connectButton().title).toBe("Sign in first, or paste an API key.");
    expect((screen.getByLabelText("Paste your API key").closest("details") as HTMLDetailsElement).open).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Sign in with OpenRouter" }));
    await waitFor(() => expect(screen.getByLabelText("Status of OpenRouter").textContent).toBe("Connected"));
    expect(calls.map((c) => c.cmd).filter((c) => /sign_in|test_conn/.test(c))).toEqual(["provider_sign_in_start", "provider_sign_in_finish", "model_test_connection"]);
    expect(saves()).toEqual([]);
  });

  it("Connect saves and tests in one step: key sent once, never rendered back, plain result", async () => {
    await openPanel();
    await choose("Anthropic (Claude)");
    fireEvent.change(screen.getByLabelText(/Paste your API key/), { target: { value: SECRET } });
    expect(connectButton().disabled).toBe(false);
    fireEvent.click(connectButton());
    const status = await screen.findByRole("status");
    expect(status.textContent).toContain("Connected. The model answered a test message.");
    expect(status.textContent).toContain("✓ invocation");

    expect(saves().map((c) => c.args)).toEqual([
      {
        profile: { id: null, label: "Anthropic", provider: "anthropic", kind: "anthropic", base_url: null, model: null, org_id: null, project_id: null },
        api_key: SECRET,
      },
    ]);
    expect(calls.find((c) => c.cmd === "model_test_connection")!.args).toEqual({ id: "prov-1" });
    const key = screen.getByLabelText(/Paste your API key/) as HTMLInputElement;
    expect(key.value).toBe("");
    expect(key.placeholder).toContain("Saved on this computer");
    expect(document.body.innerHTML).not.toContain(SECRET);
    await waitFor(() => expect(screen.getByLabelText("Status of Anthropic").textContent).toBe("Connected"));
    // The model step offers the catalog suggestion, labelled as not checked.
    fireEvent.change(screen.getByLabelText("3. Model"), { target: { value: "claude-opus-5-5" } });
    expect((await screen.findByLabelText("Model details")).textContent).toContain("suggested by EAK (not checked)");
  });

  it("key accepted without a model: the model is picked from the provider's list, which saves and tests again", async () => {
    nextReport = authenticated;
    await openPanel();
    await choose("OpenAI (GPT)");
    fireEvent.change(screen.getByLabelText(/Paste your API key/), { target: { value: SECRET } });
    fireEvent.click(connectButton());
    expect((await screen.findByRole("status")).textContent).toContain("Key accepted. Now choose a model.");
    await waitFor(() => expect(screen.getByLabelText("Status of OpenAI").textContent).toBe("Key accepted: choose a model"));

    nextReport = { ...connected, models: [BIG] };
    const select = screen.getByLabelText("3. Model") as HTMLSelectElement;
    expect([...select.options].map((o) => o.textContent)).toEqual(["Choose a model…", "GPT Big"]);
    fireEvent.change(select, { target: { value: "gpt-big" } });
    await waitFor(() => expect(screen.getByLabelText("Status of OpenAI").textContent).toBe("Connected"));
    expect(saves().length).toBe(2);
    expect(saves()[1].args).toMatchObject({ profile: { id: "prov-1", model: "gpt-big" }, api_key: null });
    expect(calls.filter((c) => c.cmd === "model_test_connection").length).toBe(2);
    const details = screen.getByLabelText("Model details").textContent!;
    expect(details).toContain("listed by the provider");
    expect(details).toContain("200k");
    expect(details).toContain("8k");
  });

  it("Connect is enough: the model the test picked is shown in the form and the list", async () => {
    nextReport = { ...connected, models: [BIG] };
    pickedModel = "gpt-big";
    await openPanel();
    await choose("OpenAI (GPT)");
    fireEvent.change(screen.getByLabelText(/Paste your API key/), { target: { value: SECRET } });
    fireEvent.click(connectButton());
    await waitFor(() => expect((screen.getByLabelText("3. Model") as HTMLSelectElement).value).toBe("gpt-big"));
    expect(screen.getByLabelText("Status of OpenAI").textContent).toBe("Connected");
    expect(saves().length).toBe(1);
  });

  it("opens on a new form or on one saved provider when the Agents panel asks for it", async () => {
    providers = [view({ id: "p1", label: "Claude", provider: "anthropic", kind: "anthropic", model: "m" }, false)];
    const first = render(<ModelSettings start="other" onClose={() => {}} />);
    expect(await screen.findByLabelText("Other provider")).toBeTruthy();
    first.unmount();
    render(<ModelSettings start={{ profile: "p1" }} onClose={() => {}} />);
    expect(await screen.findByRole("heading", { name: "Change Claude" })).toBeTruthy();
    expect(connectButton().title).toBe("Paste your API key first.");
  });

  it("a failed test says why and what to do, and the provider row shows the failure", async () => {
    nextReport = {
      ...connected,
      state: "failed",
      ok: false,
      error_class: "invalid_api_key",
      message: "Invalid API key: provider rejected the credentials (HTTP 401)",
      stages: [{ stage: "authentication", ok: false, message: "HTTP 401" }],
    };
    await openPanel();
    await choose("Anthropic (Claude)");
    fireEvent.change(screen.getByLabelText(/Paste your API key/), { target: { value: SECRET } });
    fireEvent.click(connectButton());
    const status = await screen.findByRole("status");
    expect(status.textContent).toContain("Could not connect: Invalid API key. The provider did not accept this key.");
    expect(status.textContent).toContain("✗ authentication");
    await waitFor(() => expect(screen.getByLabelText("Status of Anthropic").textContent).toBe("Failed: Invalid API key"));
  });

  it("a saved but untested provider is never shown as connected", async () => {
    providers = [view({ id: "p1", label: "Claude", provider: "anthropic", kind: "anthropic", model: "m" }, true)];
    await openPanel();
    expect((await screen.findByLabelText("Status of Claude")).textContent).toBe("Not tested yet");
    // With a provider saved, the form stays closed until asked for.
    expect(screen.queryByRole("form", { name: "Connect a model" })).toBeNull();
    expect(screen.getByRole("button", { name: "Connect a model" })).toBeTruthy();
  });

  it("refreshes the model list under Advanced, and falls back to typing a model name", async () => {
    nextReport = { ...connected, models: [] };
    await openPanel();
    await choose("OpenAI (GPT)");
    fireEvent.change(screen.getByLabelText(/Paste your API key/), { target: { value: SECRET } });
    fireEvent.click(connectButton());
    await screen.findByRole("status");
    // No list from the test and no catalog suggestion: a model name field.
    expect(screen.getByLabelText("3. Model name")).toBeTruthy();
    fireEvent.click(screen.getByText("Advanced"));
    fireEvent.click(screen.getByRole("button", { name: "Refresh model list" }));
    await screen.findByText(/The provider listed 1 model/);
    expect(screen.getByLabelText("3. Model")).toBeTruthy();

    modelListFails = true;
    fireEvent.click(screen.getByRole("button", { name: "Refresh model list" }));
    await screen.findByText(/did not list its models/);
    fireEvent.change(screen.getByLabelText("3. Model name"), { target: { value: "typed-model" } });
    expect((screen.getByLabelText("3. Model name") as HTMLInputElement).value).toBe("typed-model");
  });

  it("a local model needs no key; its address and an optional key are under Advanced", async () => {
    await openPanel();
    await choose("Ollama: a model on this computer");
    expect(screen.queryByLabelText(/Paste your API key/)).toBeNull();
    expect(screen.getByText(/Start Ollama on this computer first/)).toBeTruthy();
    expect(connectButton().disabled).toBe(false);
    fireEvent.click(screen.getByText("Advanced"));
    expect((screen.getByLabelText("Server address") as HTMLInputElement).placeholder).toBe("http://localhost:11434");
    expect(screen.getByLabelText("API key (only if your server needs one)")).toBeTruthy();
    fireEvent.click(connectButton());
    await screen.findByRole("status");
    expect(saves()[0].args).toMatchObject({ profile: { provider: "ollama", kind: "ollama", base_url: null }, api_key: null });
  });

  it("other providers and custom servers are one choice away; a custom server asks for its address", async () => {
    await openPanel();
    await choose("Other provider or server");
    const other = screen.getByLabelText("Other provider") as HTMLSelectElement;
    expect([...other.options].map((o) => o.textContent)).toEqual(["Choose…", "Groq", "Custom OpenAI-compatible endpoint", "Amazon Bedrock (not available yet)"]);
    const bedrock = screen.getByRole("option", { name: "Amazon Bedrock (not available yet)" }) as HTMLOptionElement;
    expect(bedrock.disabled).toBe(true);
    expect(bedrock.title).toContain("SigV4");

    fireEvent.change(other, { target: { value: "openai-compatible" } });
    expect(screen.getByText(/chat\/completions/)).toBeTruthy();
    expect(connectButton().title).toBe("Enter the server address first.");
    fireEvent.change(screen.getByLabelText("2. Server address"), { target: { value: "http://10.0.0.5:8000/v1" } });
    fireEvent.click(screen.getByText("Advanced"));
    fireEvent.change(screen.getByLabelText("Name in your list"), { target: { value: "My vLLM" } });
    fireEvent.click(connectButton());
    await screen.findByRole("status");
    expect(saves()[0].args).toMatchObject({
      profile: { provider: "openai-compatible", kind: "open_ai_compatible", base_url: "http://10.0.0.5:8000/v1", label: "My vLLM" },
      api_key: null,
    });
  });

  it("changes a saved provider and forgets its key", async () => {
    providers = [{ ...view({ id: "p1", label: "Groq", provider: "groq", kind: "open_ai_compatible", model: "m" }, true), models: [BIG] }];
    await openPanel();
    fireEvent.click(await screen.findByRole("button", { name: "Change Groq" }));
    expect(screen.getByRole("heading", { name: "Change Groq" })).toBeTruthy();
    // A provider outside the short list opens on "Other" with its entry selected.
    expect((screen.getByLabelText("Other provider") as HTMLSelectElement).value).toBe("groq");
    expect((screen.getByLabelText(/Paste your API key/) as HTMLInputElement).placeholder).toContain("Saved on this computer");
    expect(connectButton().disabled).toBe(false);
    fireEvent.click(screen.getByText("Advanced"));
    fireEvent.click(screen.getByRole("button", { name: "Forget saved key" }));
    await screen.findByText(/Saved key deleted/);
    expect(calls.find((c) => c.cmd === "model_clear_key")!.args).toEqual({ id: "p1" });
    expect(connectButton().title).toBe("Paste your API key first.");
  });

  it("sets the default provider and removes a provider after confirmation", async () => {
    providers = [
      view({ id: "p1", label: "Groq", provider: "openai", kind: "open_ai_compatible", model: "m" }, true),
      { ...view({ id: "p2", label: "Local", provider: "ollama", kind: "ollama", model: "llama3" }, false), is_default: false },
    ];
    window.confirm = () => true;
    await openPanel();
    expect(screen.queryByRole("button", { name: "Make Groq the default" })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "Make Local the default" }));
    await screen.findByRole("button", { name: "Make Groq the default" });
    expect(calls.some((c) => c.cmd === "model_set_default" && c.args.id === "p2")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Remove Groq" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "model_remove_provider")?.args).toEqual({ id: "p1" }));
  });

  it("exports without keys and imports through the backend", async () => {
    providers = [view({ id: "p1", label: "Claude", provider: "anthropic", kind: "anthropic", model: "m" }, true)];
    await openPanel();
    fireEvent.click(screen.getByText("Copy settings to another computer"));
    fireEvent.click(await screen.findByRole("button", { name: "Export (no keys)" }));
    const out = (await screen.findByLabelText("Exported provider configuration")) as HTMLTextAreaElement;
    expect(out.value).toContain("eak-model-providers");
    fireEvent.click(screen.getByRole("button", { name: "Import" }));
    fireEvent.change(screen.getByLabelText("Provider configuration to import"), { target: { value: '{"format":"eak-model-providers"}' } });
    fireEvent.click(screen.getByRole("button", { name: "Import providers" }));
    await screen.findByText(/Paste the API keys again/);
    expect(calls.find((c) => c.cmd === "model_import_config")!.args.json).toContain("eak-model-providers");
  });

  it("shows backend errors from a failed save", async () => {
    await openPanel();
    await choose("Other provider or server");
    fireEvent.change(screen.getByLabelText("Other provider"), { target: { value: "openai-compatible" } });
    fireEvent.change(screen.getByLabelText("2. Server address"), { target: { value: "not a url" } });
    mockIPC((cmd) => {
      if (cmd === "model_save_provider") throw "Custom OpenAI-compatible endpoint needs a valid base URL";
      return [];
    });
    fireEvent.click(connectButton());
    expect((await screen.findByRole("alert")).textContent).toContain("needs a valid base URL");
  });
});

// S21: the Performance section vanished silently when its settings could not be read.
describe("Performance settings read error", () => {
  it("shows why the settings could not be read and reads them again on Retry", async () => {
    performanceFails = true;
    await openPanel();
    const perf = await screen.findByRole("region", { name: "Performance" });
    expect((await within(perf).findByRole("alert")).textContent).toContain("settings file unreadable");
    performanceFails = false;
    fireEvent.click(within(perf).getByRole("button", { name: "Retry" }));
    expect(await screen.findByLabelText(/Performance mode/)).toBeTruthy();
    expect(calls.filter((c) => c.cmd === "performance_settings").length).toBe(2);
  });
});
