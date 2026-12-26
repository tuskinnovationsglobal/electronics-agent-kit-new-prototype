// @vitest-environment jsdom
// Ways to connect an agent (ADR-0088) against a mocked Tauri IPC: every state a row can have, that
// "Connected" needs a check, the wait for an agent's own login, and the browser sign-in to OpenRouter.
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IPC_COMMANDS } from "../api";
import type { ToolStatus } from "../settings/aiTools";
import type { Backend, Readiness } from "./readiness";
import { onEnd, resetSignIns, SIGN_IN_POLL_MS, startAgent, type Progress } from "./signIn";
import { SignInList } from "./SignInList";
import { agentState, providerState } from "./signInModel";

const tool = (over: Partial<ToolStatus> = {}): ToolStatus => ({
  id: "claude",
  label: "Claude Code",
  install_url: "https://code.claude.com/docs/en/setup",
  install_command: "curl -fsSL https://claude.ai/install.sh | bash",
  sign_in_note: "Works with a paid Claude plan or a Claude Console account.",
  reports_sign_in: true,
  binary: "/opt/claude",
  version: "2.1.0",
  available: true,
  reason: null,
  signed_in: false,
  auth_detail: null,
  key_variables: [],
  own_sign_in: false,
  connected: null,
  connection_detail: null,
  connection_scope: null,
  can_connect: true,
  can_login: true,
  surfaces: ["terminal", "headless"],
  ...over,
});
const missing = tool({ binary: null, version: null, signed_in: null, own_sign_in: null, reason: { kind: "missing_binary" } });
const readiness = (over: Partial<Readiness> = {}): Readiness => ({ checked_at_ms: 1, backends: [], suggested: null, signed_out: [], local_detected: [], terminal_only: [], tools: [], ...over });
const router = (over: Partial<Backend> = {}): Backend => ({ id: "or-1", kind: "api", provider: "openrouter", label: "OpenRouter", status: "connected", ready: true, failed: false, model: "vendor/model", models: [], ...over });

let calls: { cmd: string; args: Record<string, unknown> }[];
let answers: Record<string, unknown>;
const list = (r: Readiness, over: Partial<Parameters<typeof SignInList>[0]> = {}) => render(<SignInList readiness={r} checking={false} onRecheck={async () => {}} onConnect={vi.fn()} {...over} />);
const row = (name: string) => within(screen.getByRole("listitem", { name }));

beforeEach(() => {
  resetSignIns();
  calls = [];
  answers = {
    agent_tool_login: { id: 7 },
    agent_tool_install: { id: 8 },
    open_web_page: null,
    provider_sign_in_cancel: null,
    provider_sign_in_start: { url: "https://openrouter.ai/auth?state=x", opened: true },
    provider_sign_in_finish: { id: "or-1" },
  };
  mockIPC((cmd, payload) => {
    calls.push({ cmd, args: (payload ?? {}) as Record<string, unknown> });
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown ${cmd}`);
    if (!(cmd in answers)) throw new Error(`unexpected ${cmd}`);
    const a = answers[cmd];
    return typeof a === "function" ? (a as () => unknown)() : a;
  });
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
  clearMocks();
});

describe("what a row says", () => {
  it("an agent is Connected only when its own status command said so", () => {
    const text = (t: ToolStatus, p?: Progress) => agentState(t, p).text;
    expect(text(missing)).toBe("Not installed");
    expect(text(tool())).toBe("Not signed in");
    expect(text(tool({ signed_in: true, own_sign_in: true }))).toBe("Connected");
    expect(text(tool({ signed_in: null, own_sign_in: null }))).toBe("Not confirmed");
    // No status command: never Connected, also not after a login that ended well.
    const gemini = tool({ label: "Gemini CLI", reports_sign_in: false, signed_in: null, own_sign_in: null });
    expect(text(gemini)).toBe("Installed");
    expect(text(gemini, { id: "gemini", label: "Gemini CLI", kind: "sign_in", phase: "unverified", detail: "x" })).toBe("Not confirmed");
    expect(text(tool({ reason: { kind: "other", detail: "it crashed" } }))).toBe("Failed");
  });

  it("a key variable is named and is not taken for a sign-in", () => {
    const keyed = tool({ signed_in: true, own_sign_in: false, key_variables: ["ANTHROPIC_API_KEY"] });
    expect(agentState(keyed)).toMatchObject({ text: "Uses a key variable", tone: "warn" });
    expect(agentState(keyed).detail).toContain("ANTHROPIC_API_KEY is set");
    expect(agentState({ ...keyed, own_sign_in: true })).toMatchObject({ text: "Connected" });
    expect(agentState({ ...keyed, own_sign_in: true }).detail).toContain("instead of a sign-in");
  });

  it("a provider is Connected only after a connection test", () => {
    const text = (b: Backend | null) => providerState(b, undefined, "").text;
    expect(text(null)).toBe("Not signed in");
    expect(text(router({ status: "configured" }))).toBe("Not tested yet");
    expect(text(router({ status: "choose a model", ready: false }))).toBe("Choose a model");
    expect(text(router({ status: "last test failed", failed: true }))).toBe("Failed");
    expect(text(router())).toBe("Connected");
  });
});

describe("the list", () => {
  it("offers to install what is missing, with the vendor's command and page; a key comes last and closed", async () => {
    const onConnect = vi.fn();
    list(readiness({ tools: [missing, tool({ id: "gemini", label: "Gemini CLI", surfaces: ["terminal"] })] }), { onConnect });
    const claude = row("Claude Code");
    expect(claude.getByText("Not installed")).toBeTruthy();
    expect(claude.getByText("curl -fsSL https://claude.ai/install.sh | bash")).toBeTruthy();
    fireEvent.click(claude.getByRole("button", { name: "Claude Code install page" }));
    await waitFor(() => expect(calls[0]).toEqual({ cmd: "open_web_page", args: { url: "https://code.claude.com/docs/en/setup" } }));
    expect(row("Ollama").getByText("Not running")).toBeTruthy();
    expect(screen.getByText("No sign-in needed")).toBeTruthy();
    const key = screen.getByText("Use an API key instead").closest("details") as HTMLDetailsElement;
    expect(key.open).toBe(false);
    fireEvent.click(within(key).getByText("Paste an API key…"));
    expect(onConnect).toHaveBeenCalledWith("key");
    // Agents that only run in a terminal are folded away too.
    expect((screen.getByText(/More agents, which open in a terminal/).closest("details") as HTMLDetailsElement).open).toBe(false);
  });

  it("Install runs in the Terminal workspace", async () => {
    const showTerminal = vi.fn();
    list(readiness({ tools: [missing] }), { showTerminal });
    fireEvent.click(screen.getByRole("button", { name: "Install Claude Code" }));
    await waitFor(() => expect(showTerminal).toHaveBeenCalledTimes(1));
    expect(calls).toEqual([{ cmd: "agent_tool_install", args: { tool: "claude" } }]);
    expect(await row("Claude Code").findByText("Installing…")).toBeTruthy();
  });

  it("a page that cannot be opened shows its address to copy", async () => {
    answers.open_web_page = () => {
      throw new Error("no browser");
    };
    list(readiness({ tools: [missing] }));
    fireEvent.click(screen.getByRole("button", { name: "Claude Code install page" }));
    expect(await row("Claude Code").findByText("https://code.claude.com/docs/en/setup")).toBeTruthy();
  });

  it("signs in to OpenRouter in the browser and says Connected only after the test", async () => {
    let finish: (v: unknown) => void = () => {};
    answers.provider_sign_in_finish = () => new Promise((r) => (finish = r));
    answers.model_test_connection = { state: "connected", ok: true, latency_ms: 1, message: "", error_class: null, stages: [], models: [] };
    const ended: Progress[] = [];
    const stop = onEnd((p) => ended.push(p));
    list(readiness());
    fireEvent.click(screen.getByRole("button", { name: "Sign in with OpenRouter" }));
    expect(await row("OpenRouter").findByText(/Finish the sign-in on the OpenRouter page/)).toBeTruthy();
    expect(row("OpenRouter").getByRole("button", { name: "Cancel" })).toBeTruthy();
    expect(screen.queryByText("Connected")).toBeNull();
    finish({ id: "or-1" });
    await waitFor(() => expect(ended.map((p) => p.phase)).toEqual(["done"]));
    expect(calls.map((c) => c.cmd)).toEqual(["provider_sign_in_start", "provider_sign_in_finish", "model_test_connection"]);
    stop();
  });

  it("a declined sign-in says why and can be tried again; the address is shown when no browser opened", async () => {
    answers.provider_sign_in_start = { url: "https://openrouter.ai/auth?state=x", opened: false };
    let refuse: (e: unknown) => void = () => {};
    answers.provider_sign_in_finish = () => new Promise((_, r) => (refuse = r));
    list(readiness());
    fireEvent.click(screen.getByRole("button", { name: "Sign in with OpenRouter" }));
    expect(await screen.findByText("https://openrouter.ai/auth?state=x")).toBeTruthy();
    refuse("The sign-in was declined on the OpenRouter page.");
    expect((await screen.findByRole("alert")).textContent).toContain("declined");
    expect(row("OpenRouter").getByText("Failed")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Sign in with OpenRouter" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("Cancel stops waiting", async () => {
    answers.provider_sign_in_finish = () => new Promise(() => {});
    list(readiness());
    fireEvent.click(screen.getByRole("button", { name: "Sign in with OpenRouter" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("Not signed in")).toBeTruthy();
    expect(calls.at(-1)?.cmd).toBe("provider_sign_in_cancel");
  });
});

describe("an agent's own login", () => {
  it("is followed with the agent's own check until it ends", async () => {
    vi.useFakeTimers();
    const states = [
      { state: "waiting", detail: "" },
      { state: "done", detail: "Claude Code is signed in." },
    ];
    answers.agent_setup_check = () => states.shift();
    const ended: Progress[] = [];
    const stop = onEnd((p) => ended.push(p));
    await startAgent("sign_in", { id: "claude", label: "Claude Code" }, true);
    await vi.advanceTimersByTimeAsync(SIGN_IN_POLL_MS);
    expect(ended).toEqual([]);
    await vi.advanceTimersByTimeAsync(SIGN_IN_POLL_MS);
    expect(ended).toMatchObject([{ id: "claude", phase: "done", detail: "Claude Code is signed in." }]);
    expect(calls.at(-1)).toEqual({ cmd: "agent_setup_check", args: { tool: "claude", session: 7, kind: "sign_in", already: true } });
    await vi.advanceTimersByTimeAsync(SIGN_IN_POLL_MS * 3);
    expect(calls.filter((c) => c.cmd === "agent_setup_check").length).toBe(2);
    stop();
  });

  it("that cannot start says why", async () => {
    answers.agent_tool_login = () => {
      throw new Error("no terminal");
    };
    list(readiness({ tools: [tool()] }));
    fireEvent.click(screen.getByRole("button", { name: "Sign in with Claude Code" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no terminal");
  });
});
