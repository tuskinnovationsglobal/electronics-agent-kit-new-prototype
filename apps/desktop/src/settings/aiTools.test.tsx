// Settings › AI tools rows against a mocked Tauri IPC (remap W2-E): a tool that is not installed
// reads "Not found" with every action unavailable and a reason; an installed tool shows its
// version and the sign-in state its own command reported ("unknown" stays "unknown"); Connect
// calls exactly the registered agent command; the ways to sign in come first (ADR-0089); Model
// settings opens from here.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetSignIns } from "../agents/signIn";
import { IPC_COMMANDS } from "../api";
import { AiToolsSettings } from "./AiToolsSettings";
import { connectedText, foundText, reasonText, signedInText, type ToolStatus } from "./aiTools";

const row = (t: Partial<ToolStatus> & Pick<ToolStatus, "id" | "label">): ToolStatus => ({
  install_url: `https://example.invalid/${t.id}`,
  binary: null,
  version: null,
  available: false,
  reason: { kind: "missing_binary" },
  signed_in: null,
  auth_detail: null,
  connected: null,
  connection_detail: `${t.label} is not installed`,
  connection_scope: "scope text",
  can_connect: true,
  can_login: true,
  surfaces: ["terminal", "headless"],
  ...t,
});

const claudeFound = row({
  id: "claude",
  label: "Claude Code",
  binary: "/home/u/.local/bin/claude",
  version: "2.1.3",
  available: true,
  reason: null,
  signed_in: true,
  auth_detail: "signed in with a claude.ai account",
  own_sign_in: true,
  connected: false,
  connection_detail: "EAK is not registered with Claude Code for this project",
});
const codexMissing = row({ id: "codex", label: "Codex" });
const geminiUnknown = row({
  id: "gemini",
  label: "Gemini CLI",
  binary: "/usr/bin/gemini",
  version: "0.9.0",
  available: true,
  reason: null,
  signed_in: null,
  auth_detail: "this tool has no sign-in status command EAK can read",
  connected: null,
  connection_detail: "EAK cannot register its MCP server with this tool yet",
  can_connect: false,
  can_login: false,
  surfaces: ["terminal"],
});

type Call = { cmd: string; args: Record<string, any> };
let calls: Call[];

beforeEach(() => {
  calls = [];
  resetSignIns();
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, any>;
    calls.push({ cmd, args });
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown command ${cmd}`);
    switch (cmd) {
      case "current_project":
        return { project: { id: "p1" } };
      case "agent_tools":
        return [claudeFound, codexMissing, geminiUnknown];
      case "agent_readiness":
        return { checked_at_ms: 1, backends: [], suggested: null, signed_out: [], local_detected: [], terminal_only: [], tools: [claudeFound, codexMissing, geminiUnknown] };
      case "agent_tool_connect":
        return { ...claudeFound, connected: true, connection_detail: "registered: Local config" };
      case "agent_tool_login":
        return { id: 7 };
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
});
afterEach(() => {
  cleanup();
  clearMocks();
});

describe("AI tool row facts", () => {
  it("never says yes for a state the tool did not report", () => {
    expect(foundText(codexMissing)).toBe("Not found");
    expect(signedInText(codexMissing)).toBe("—");
    expect(reasonText(codexMissing)).toContain("Not installed");
    expect(foundText(claudeFound)).toBe("Found · v2.1.3");
    expect(signedInText(geminiUnknown)).toBe("unknown");
    expect(connectedText(geminiUnknown)).toBe("not supported");
  });
});

describe("Settings › AI tools", () => {
  const rowOf = async (label: string) => within((await screen.findByRole("rowheader", { name: label })).closest("tr") as HTMLElement);

  it("shows found / version / signed in / connected and disables what cannot run, with a reason", async () => {
    render(<AiToolsSettings onModel={vi.fn()} />);
    const codex = await rowOf("Codex");
    expect(codex.getByText("Not found")).toBeTruthy();
    for (const name of ["Connect", "Disconnect"]) {
      const b = codex.getByRole("button", { name }) as HTMLButtonElement;
      expect(b.disabled, name).toBe(true);
      expect(b.title, name).not.toBe("");
    }
    const claude = await rowOf("Claude Code");
    expect(claude.getByText("Found · v2.1.3")).toBeTruthy();
    expect(claude.getByText("yes")).toBeTruthy();
    expect(claude.getByText("no")).toBeTruthy();
    const gemini = await rowOf("Gemini CLI");
    expect(gemini.getByText("unknown")).toBeTruthy();
  });

  it("Connect registers through the IPC and the row turns connected", async () => {
    render(<AiToolsSettings onModel={vi.fn()} />);
    const claude = await rowOf("Claude Code");
    await waitFor(() => expect((claude.getByRole("button", { name: "Connect" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(claude.getByRole("button", { name: "Connect" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "agent_tool_connect" && c.args.tool === "claude")).toBe(true));
    await waitFor(() => expect((claude.getByRole("button", { name: "Disconnect" }) as HTMLButtonElement).disabled).toBe(false));
    expect((claude.getByRole("button", { name: "Connect" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("the ways to sign in come first; signing in opens the tool's own login in the Terminal workspace", async () => {
    const onTerminal = vi.fn();
    render(<AiToolsSettings onModel={vi.fn()} onTerminal={onTerminal} />);
    const list = within(await screen.findByRole("group", { name: "Choose how to start" }));
    expect(list.getByText("Connected")).toBeTruthy();
    fireEvent.click(list.getByRole("button", { name: "Sign in again" }));
    await waitFor(() => expect(onTerminal).toHaveBeenCalledTimes(1));
    expect(calls.find((c) => c.cmd === "agent_tool_login")?.args).toEqual({ tool: "claude" });
  });

  it("Model settings opens from the same page", async () => {
    const onModel = vi.fn();
    render(<AiToolsSettings onModel={onModel} />);
    fireEvent.click(screen.getByRole("button", { name: "Model settings…" }));
    expect(onModel).toHaveBeenCalledTimes(1);
    await rowOf("Codex");
  });

  it("an IPC failure is shown, not hidden", async () => {
    mockIPC((cmd) => {
      if (cmd === "agent_tools") throw "probe exploded";
      if (cmd === "agent_readiness") throw "not checked";
      if (cmd === "current_project") throw "no project is open";
      throw new Error(`unexpected ${cmd}`);
    });
    render(<AiToolsSettings onModel={vi.fn()} />);
    expect((await screen.findByRole("alert")).textContent).toContain("probe exploded");
  });
});
