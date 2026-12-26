// @vitest-environment jsdom
// Agents workspace (M2.1/M2.2, ADR-0058) against a mocked Tauri IPC: the roster, task graph,
// needs-you and messages come from `weft_state` and the review queue only; a session restored from
// an earlier run cannot be stopped and says why; a verdict goes to the proposal's agent; nothing is
// read while the workspace is hidden; the composer opens with the best ready agent, asks once before
// it connects a CLI, and offers ways to start when nothing is ready (ADR-0075). The
// backend is covered by src-tauri/tests/agents.rs and eak-agents; the real window by
// e2e/scenarios/m2-agents.json.
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IPC_COMMANDS } from "../api";
import type { AgentSession, ToolStatus } from "../settings/aiTools";
import { forgetConsent, hasConsent, type Backend, type Readiness } from "./readiness";
import type { Conversation, ConversationSummary } from "./chatTypes";
import { AgentsWorkspace } from "./AgentsWorkspace";
import { resetSignIns } from "./signIn";
import type { WeftView } from "./weft";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

const PLAN = "agent:planner@s1";
const LAYOUT = "agent:layout@s2";
const view: WeftView = {
  project_dir: "/p/demo",
  revision: 4,
  entries: 6,
  unreadable: 0,
  agents: [
    { card: { id: PLAN, name: "planner", session_id: "s1", tool: "codex", model: "", capabilities: ["plan"] }, registered_ms: 1000, registered_revision: 2 },
    { card: { id: LAYOUT, name: "layout", session_id: "s2", tool: "claude-code", model: "", capabilities: [] }, registered_ms: 1100, registered_revision: 2 },
  ],
  tasks: [
    { task: { id: "t1", title: "Input decoupling", owner: LAYOUT, created_by: PLAN, depends_on: [], parent: null, status: "in_progress" }, created_ms: 1200, created_revision: 2, updated_ms: 1400, waiting_on: [], ready: false },
    { task: { id: "t2", title: "Route the rails", owner: LAYOUT, created_by: PLAN, depends_on: ["t1"], parent: null, status: "pending" }, created_ms: 1300, created_revision: 2, updated_ms: 1300, waiting_on: ["t1"], ready: false },
  ],
  messages: [
    { seq: 3, ts_ms: 1200, revision: 2, message: { id: "m1", kind: "delegate", from: PLAN, to: LAYOUT, task_id: "t1", proposal_id: null, body: "", verdict: null, status: null } },
    { seq: 5, ts_ms: 1400, revision: 2, message: { id: "m2", kind: "status", from: LAYOUT, to: "*", task_id: "t1", proposal_id: null, body: "", verdict: null, status: "in_progress" } },
    { seq: 6, ts_ms: 1500, revision: 2, message: { id: "m3", kind: "review_request", from: LAYOUT, to: "engineer", task_id: null, proposal_id: "prop-1", body: "please review", verdict: null, status: null } },
  ],
};
const restored: AgentSession = {
  id: "claude-9-1",
  tool: "claude",
  label: "Claude Code",
  surface: "terminal",
  project: "/p/demo",
  prompt: "review the rails",
  started_at: 1,
  state: "unknown",
  detail: "EAK closed while this session was running; it is not supervised any more and its outcome was not recorded",
  exit_code: null,
  pid: null,
  terminal_session: null,
  log_file: null,
  events: [],
  weft_id: "agent:claude-code@4",
  from_earlier_run: true,
};
const nim: Backend = {
  id: "mock_nim",
  kind: "api",
  label: "NVIDIA NIM",
  status: "connected",
  ready: true,
  failed: false,
  model: "nvidia/nemotron-3-ultra-550b-a55b",
  models: ["nvidia/nemotron-3-ultra-550b-a55b", "nvidia/nemotron-3.5-lightning-30b-a3b"].map((id) => ({ id, name: null, context_window: null, max_output_tokens: null, tools: null, vision: null, source: "discovered" as const })),
};
const claude: Backend = { id: "cli:claude", kind: "cli", label: "Claude Code", status: "signed in", ready: true, failed: false, model: null, models: ["opus", "sonnet"].map((id) => ({ id, name: null, context_window: null, max_output_tokens: null, tools: null, vision: null, source: "catalog" as const })) };
/** A coding agent as `agent_readiness` lists it: installed and signed out unless told otherwise. */
const cliRow = (id: string, label: string, over: Partial<ToolStatus> = {}): ToolStatus => ({
  id,
  label,
  install_url: `https://example.invalid/${id}`,
  install_command: `install-${id}`,
  sign_in_note: null,
  reports_sign_in: true,
  binary: `/opt/${id}`,
  version: "1.0.0",
  available: false,
  reason: { kind: "not_signed_in" },
  signed_in: false,
  auth_detail: null,
  own_sign_in: false,
  connected: null,
  connection_detail: null,
  connection_scope: null,
  can_connect: true,
  can_login: true,
  surfaces: ["terminal", "headless"],
  ...over,
});
const ready = (over: Partial<Readiness> = {}): Readiness => ({ checked_at_ms: 1, backends: [nim], suggested: "mock_nim", signed_out: [], local_detected: [], terminal_only: [], ...over });

let readiness: Readiness;
/** Set: `chat_send_message` is refused with this text and stores nothing. */
let refusal: string | null;
/** Set: a CLI that is started with its key variable is refused. */
let keyRefused = false;
let indexError: string | null = null;
let calls: { cmd: string; args: Record<string, unknown> }[];
let conversationsMap: Record<string, Conversation>;
beforeEach(() => {
  calls = [];
  indexError = null;
  conversationsMap = {};
  readiness = ready();
  refusal = null;
  keyRefused = false;
  forgetConsent();
  resetSignIns();
  mockIPC((cmd, payload) => {
    const args = (payload ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args });
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown ${cmd}`);
    switch (cmd) {
      case "weft_state":
        return view;
      case "weft_engineer_queue":
        return [{ seq: 6, proposal_id: "prop-1", from: LAYOUT, body: "please review", title: "Input decoupling", base_revision: 2 }];
      case "weft_conflicts":
        return [];
      case "activity_timeline":
        return [{ ts_ms: 1200, source: "weft", actor: PLAN, kind: "delegate", summary: "delegated t1", revision_before: null, revision_after: 2, op_id: null, proposal_id: null, task_id: "t1", objects: [], errors: null, warnings: null }];
      case "agent_sessions":
        return [restored];
      case "agent_readiness":
        return readiness;
      case "agent_tool_login":
        return { id: 7 };
      case "agent_session_index_error":
        return indexError;
      case "agent_session_log":
        return Promise.reject(new Error("this session ran before EAK last closed and has no log file: a terminal tab's output is not kept after EAK closes"));
      case "agent_session_restart":
        return { ...restored, id: "claude-10-1", state: "running", from_earlier_run: false, detail: "running in a terminal tab", terminal_session: 2 };
      case "weft_engineer_verdict":
        return {};
      case "model_providers":
        return [
          {
            id: "mock_nim",
            label: "NVIDIA NIM",
            provider: "nvidia_nim",
            base_url: "https://integrate.api.nvidia.com/v1",
            model: "nvidia/nemotron-3-ultra-550b-a55b",
            needs_key: true,
            has_key: true,
            is_default: true,
            extra_headers: [],
            models: [
              { id: "nvidia/nemotron-3-ultra-550b-a55b", name: null, context_window: null, max_output_tokens: null, tools: null, vision: null, source: "discovered" },
              { id: "nvidia/nemotron-3.5-lightning-30b-a3b", name: null, context_window: null, max_output_tokens: null, tools: null, vision: null, source: "discovered" },
            ],
            status: { state: "connected", detail: "Connected", checked_at: 1000, latency_ms: 120 },
          },
        ];
      case "project_memory_get":
        return {
          project_id: String(args.project_id ?? "prj_1"),
          objectives: "STM32 dev board",
          requirements: [],
          decisions: [],
          progress: [],
          key_files: [],
          notes: "",
          updated_at_ms: 0,
        };
      case "project_memory_save":
        return args.memory;
      case "project_file_write_bytes":
        return { rel: String(args.rel), name: "file", is_dir: false, size: 0, protected: false, role: "other", modified_ms: null };
      case "project_file_read_data_url":
        return "data:text/plain;base64,";
      case "chat_list_conversations": {
        const list: ConversationSummary[] = Object.values(conversationsMap).map((c) => c.summary);
        return list;
      }
      case "chat_create_conversation": {
        const id = `conv_${Object.keys(conversationsMap).length + 1}`;
        const conv: Conversation = {
          summary: {
            id,
            title: "New engineering conversation",
            project_id: "prj_1",
            project_name: "Fixture board",
            project_dir: "/p/demo",
            provider_id: (args.provider_id as string) ?? "mock_nim",
            model: (args.model as string) ?? "nvidia/nemotron-3-ultra-550b-a55b",
            agent_mode: "manual",
            lead_agent: "lead",
            created_at_ms: 1000,
            updated_at_ms: 1000,
            message_count: 0,
            active_run_id: null,
            last_revision: 4,
          },
          messages: [],
          runs: [],
        };
        conversationsMap[id] = conv;
        return conv;
      }
      case "chat_get_conversation":
        return conversationsMap[args.id as string];
      case "chat_rename_conversation": {
        const c = conversationsMap[args.id as string];
        c.summary = { ...c.summary, title: args.title as string };
        return c.summary;
      }
      case "chat_delete_conversation": {
        delete conversationsMap[args.id as string];
        return null;
      }
      case "chat_set_model": {
        const c = conversationsMap[args.id as string];
        c.summary = { ...c.summary, provider_id: (args.provider_id as string) ?? null, model: (args.model as string) ?? null };
        return c.summary;
      }
      case "chat_set_mode": {
        const c = conversationsMap[args.id as string];
        c.summary = { ...c.summary, agent_mode: args.mode as "manual" | "assisted" | "autonomous" };
        return c.summary;
      }
      case "chat_set_lead_agent": {
        const c = conversationsMap[args.id as string];
        c.summary = { ...c.summary, lead_agent: args.lead_agent as string };
        return c.summary;
      }
      case "chat_send_message": {
        if (refusal) return Promise.reject(new Error(refusal));
        const cid = args.conversation_id as string;
        const c = conversationsMap[cid];
        const prompt = args.prompt as string;
        const userMsg = {
          id: `u_${c.messages.length + 1}`,
          role: "user" as const,
          text: prompt,
          timestamp_ms: 1001,
          tool_calls: [],
          proposal_ids: [],
        };
        if (keyRefused && !args.own_sign_in) {
          const text = "Invalid API key · Fix external API key";
          const failed = { ...userMsg, id: `a_${c.messages.length + 2}`, role: "assistant" as const, text, outcome: "failed", error: text };
          const failedRun = { run_id: "run_0", conversation_id: cid, project_id: "prj_1", base_revision: 4, status: "failed" as const, domain: "general", tasks: [], started_at_ms: 1001, finished_at_ms: 1002, error: text };
          c.messages.push(userMsg, failed);
          return { conversation: { ...c, messages: [...c.messages] }, message: failed, proposal: null, run: failedRun, auth_failure: { tool: "claude", label: "Claude Code", key_variables: ["ANTHROPIC_API_KEY"], own_sign_in: false } };
        }
        const assistantMsg = {
          id: `a_${c.messages.length + 2}`,
          role: "assistant" as const,
          text: "Checked design summary and prepared SetProjectName proposal.",
          timestamp_ms: 1002,
          provider_id: "mock_nim",
          model: "nvidia/nemotron-3-ultra-550b-a55b",
          agent_role: "lead",
          tool_calls: [
            {
              id: "tc1",
              name: "get_design_summary",
              is_error: false,
              input_preview: "{}",
              summary: "Fixture board: 4 sheets, 12 nets",
            },
          ],
          proposal_ids: [101],
          outcome: "completed",
          revision_before: 4,
          revision_after: 4,
        };
        const run = {
          run_id: "run_1",
          conversation_id: cid,
          project_id: "prj_1",
          base_revision: 4,
          status: "completed" as const,
          domain: "schematic",
          tasks: [
            {
              id: "t1_lead",
              title: "Schematic engineering task",
              role: "schematic_generation",
              write_scope: "schematic",
              depends_on: [],
              status: "completed" as const,
              revision_before: 4,
              revision_after: 4,
            },
          ],
          started_at_ms: 1001,
          finished_at_ms: 1002,
        };
        c.messages.push(userMsg, assistantMsg);
        c.runs.push(run);
        c.summary = { ...c.summary, title: prompt.slice(0, 40), message_count: c.messages.length };
        const proposal = {
          id: 101,
          provider: "NVIDIA NIM",
          outcome: { outcome: "completed" as const },
          text: assistantMsg.text,
          revision: 4,
          steps: [
            {
              id: 201,
              proposal_id: 101,
              command: { type: "SetProjectName", name: "Updated Board" },
              class: "Normal" as const,
              checks_to_run: ["erc"],
              preview: {
                accepted: true,
                op_id: "op_preview",
                revision_before: 4,
                revision_after: 5,
                created: [],
                affected: ["project"],
                warnings: [],
                error: null,
                validation_note: null,
              },
            },
          ],
        };
        return { conversation: c, message: assistantMsg, proposal, run };
      }
      case "ai_accept":
        return {
          accepted: true,
          op_id: "op_201",
          revision_before: 4,
          revision_after: 5,
          created: [],
          affected: ["project"],
          warnings: [],
          error: null,
          validation_note: null,
        };
      default:
        throw new Error(`unmocked ${cmd}`);
    }
  });
});
afterEach(() => {
  cleanup();
  clearMocks();
});

const mount = (over: Partial<Parameters<typeof AgentsWorkspace>[0]> = {}) =>
  render(<AgentsWorkspace active projectId="prj_1" projectName="Fixture board" projectDir="/p/demo" {...over} />);
const roster = () => within(screen.getByRole("navigation", { name: "Roster" }));
const inspector = () => within(screen.getByRole("complementary", { name: "Inspector" }));

describe("Agents workspace", () => {
  it("shows the roster, task graph, needs-you and messages from the agent message log only", async () => {
    mount();
    fireEvent.click(await roster().findByRole("button", { name: "Overview" }));
    await within(screen.getByRole("region", { name: "Agents" })).findByRole("button", { name: "Agent planner (session s1)" });
    expect(roster().getByRole("button", { name: "Agent layout (session s2)" })).toBeTruthy();
    expect(roster().getByRole("button", { name: "Task Input decoupling" })).toBeTruthy();
    expect(roster().getByRole("button", { name: "Task Route the rails" })).toBeTruthy();
    expect(screen.getAllByText("r4").length).toBeGreaterThan(0);
    const graph = within(screen.getByRole("table", { name: "Tasks" }));
    expect(graph.getAllByRole("row")).toHaveLength(3);
    expect(graph.getByText("Input decoupling", { selector: "td" })).toBeTruthy(); // Route the rails waits on it
    const needs = within(screen.getByRole("region", { name: "Needs you now" }));
    expect(needs.getByText("Review: Input decoupling")).toBeTruthy();
    expect(await needs.findByText(/Claude Code session outcome unknown/)).toBeTruthy();
    // The review request is recorded and awaits an answer; reads are never claimed.
    const recent = within(screen.getByRole("region", { name: "Recent messages" }));
    expect(recent.getByText("recorded · awaiting answer · read not tracked")).toBeTruthy();
    expect(recent.getAllByText("recorded · answered · read not tracked")).toHaveLength(1); // the delegation, answered by its owner's status
    expect(await within(screen.getByRole("region", { name: "Activity" })).findByText("delegated t1")).toBeTruthy();
  });

  it("a task shows its contract, revision binding and the fields EAK does not record yet; Escape returns to the overview", async () => {
    mount();
    fireEvent.click(await roster().findByRole("button", { name: "Task Route the rails" }));
    expect(screen.getByRole("heading", { name: "Route the rails", level: 2 })).toBeTruthy();
    expect(inspector().getByText("created at r2 · project now r4")).toBeTruthy();
    expect(inspector().getAllByText("Input decoupling", { selector: "dd" })).toHaveLength(2); // depends on, waits on
    expect(within(inspector().getByRole("list", { name: "Not recorded" })).getByText(/Acceptance criteria/)).toBeTruthy();
    fireEvent.click(within(screen.getByRole("main", { name: "Work surface" })).getByRole("button", { name: "Task Input decoupling" }));
    expect(screen.getByRole("heading", { name: "Input decoupling", level: 2 })).toBeTruthy();
    fireEvent.keyDown(screen.getByRole("main", { name: "Work surface" }), { key: "Escape" });
    expect(screen.getByRole("heading", { name: "Overview", level: 2 })).toBeTruthy();
  });

  it("a session from an earlier run cannot be stopped and says why; Restart starts a new one", async () => {
    mount();
    fireEvent.click(await roster().findByRole("button", { name: "Session claude-9-1" }));
    const stop = screen.getByRole("button", { name: "Stop" }) as HTMLButtonElement;
    expect(stop.disabled).toBe(true);
    expect(stop.title).toMatch(/no longer supervises its process/);
    expect((screen.getByRole("button", { name: "Show in Terminal" }) as HTMLButtonElement).disabled).toBe(true);
    await screen.findByText(/terminal tab's output is not kept/);
    expect(inspector().getByText("earlier run: not supervised")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Restart" }));
    await screen.findByText("Claude Code started again as session claude-10-1");
    expect(calls.filter((c) => c.cmd === "agent_session_restart")[0].args).toEqual({ id: "claude-9-1" });
    expect(calls.some((c) => c.cmd === "agent_tool_stop")).toBe(false);
  });

  it("Request changes answers the agent and discards the proposal (nothing is applied)", async () => {
    mount();
    fireEvent.click(await roster().findByRole("button", { name: "Overview" }));
    const needs = within(await screen.findByRole("region", { name: "Needs you now" }));
    fireEvent.click(await needs.findByRole("button", { name: "Request changes" }));
    await screen.findByText(/Proposal sent back/);
    const sent = calls.filter((c) => c.cmd === "weft_engineer_verdict");
    expect(sent).toHaveLength(1);
    expect(sent[0].args).toMatchObject({ proposal_id: "prop-1", verdict: "request_changes", discard: true });
    expect(calls.some((c) => c.cmd === "proposal_apply")).toBe(false);
  });

  it("with no project it reads no journal and says so; hidden, it reads nothing", async () => {
    const { unmount } = mount({ projectId: null, projectName: null, projectDir: null });
    expect((await screen.findAllByText("No project open")).length).toBeGreaterThan(0);
    await waitFor(() => expect(calls.some((c) => c.cmd === "agent_sessions")).toBe(true));
    expect(calls.some((c) => c.cmd === "weft_state")).toBe(false);
    unmount();
    calls = [];
    mount({ active: false });
    await new Promise((r) => setTimeout(r, 50));
    expect(calls).toEqual([]);
  });

  it("supports chat-first conversation, tool execution, proposal approval, rename and delete", async () => {
    mount();
    const box = await screen.findByRole("textbox", { name: "Engineering instruction" });
    fireEvent.change(box, { target: { value: "Rename project to Updated Board" } });
    await waitFor(() => expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await screen.findByText(/Checked design summary and prepared SetProjectName proposal/);
    expect(screen.getByText("Execution steps (1)")).toBeTruthy();
    expect(screen.getByText("get_design_summary")).toBeTruthy();
    expect(screen.getByText("Fixture board: 4 sheets, 12 nets")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Proposal 101" })).toBeTruthy();
    expect(inspector().getByText("Schematic engineering task")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Apply step" }));
    await screen.findByText(/^Applied\. The project is now at revision 5/);
    expect(calls.some((c) => c.cmd === "ai_accept" && c.args.step_id === 201)).toBe(true);

    const convSection = within(screen.getByRole("region", { name: "Conversations" }));
    fireEvent.click(convSection.getByTitle("Rename conversation"));
    const renameInput = convSection.getByRole("textbox", { name: "Rename conversation" });
    fireEvent.change(renameInput, { target: { value: "Power review chat" } });
    fireEvent.click(convSection.getByRole("button", { name: "Save" }));
    await convSection.findByText("Power review chat");

    fireEvent.click(convSection.getByTitle("Delete conversation"));
    fireEvent.click(convSection.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(Object.keys(conversationsMap)).toHaveLength(0));
  });
});

describe("Agents workspace: starting to work (ADR-0075)", () => {
  const chip = () => screen.getByRole("combobox", { name: "Agent and model" }) as HTMLSelectElement;
  const shown = () => chip().selectedOptions[0].textContent;
  const type = (text: string) => fireEvent.change(screen.getByRole("textbox", { name: "Engineering instruction" }), { target: { value: text } });
  const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
  const sent = () => calls.filter((c) => c.cmd === "chat_send_message");

  it("opens with the best ready agent chosen, one chip, and Propose and Lead under Advanced", async () => {
    readiness = ready({ backends: [claude, nim], suggested: "cli:claude" });
    mount();
    await waitFor(() => expect(shown()).toBe("Claude Code · signed in"));
    expect([...chip().options].map((o) => o.textContent)).toEqual([
      "Claude Code · signed in",
      "Claude Code · opus",
      "Claude Code · sonnet",
      "NVIDIA NIM · nvidia/nemotron-3-ultra-550b-a55b",
      "NVIDIA NIM · nvidia/nemotron-3.5-lightning-30b-a3b",
    ]);
    expect(screen.queryByRole("group", { name: "Choose how to start" })).toBeNull();
    expect((screen.getByLabelText("Lead agent") as HTMLSelectElement).value).toBe("lead");
    const mode = screen.getByLabelText("Agent mode") as HTMLSelectElement;
    expect(mode.value).toBe("manual");
    expect(mode.disabled).toBe(true);
    expect(mode.title).toContain("Claude Code always proposes");
    // Opening the panel reads the saved check; it probes nothing again.
    expect(calls.filter((c) => c.cmd === "agent_readiness").every((c) => c.args.refresh === false)).toBe(true);
    expect(calls.some((c) => c.cmd === "agent_tools")).toBe(false);
  });

  it("the first message to a CLI agent explains what connecting does and is sent only after the person agrees; it asks once", async () => {
    readiness = ready({ backends: [claude, nim], suggested: "cli:claude" });
    mount();
    await waitFor(() => expect(shown()).toBe("Claude Code · signed in"));
    type("Check the rails");
    fireEvent.click(button("Send"));
    const ask = within(await screen.findByRole("region", { name: "Connect Claude Code to EAK" }));
    expect(ask.getByText(/nothing changes until you\s+apply it/)).toBeTruthy();
    expect(ask.getByText("~/.claude.json")).toBeTruthy();
    expect(ask.getByText(/Disconnect in Settings › AI tools removes the entry/)).toBeTruthy();
    fireEvent.click(ask.getByRole("button", { name: "Cancel" }));
    expect(sent()).toHaveLength(0);
    expect((screen.getByRole("textbox", { name: "Engineering instruction" }) as HTMLTextAreaElement).value).toBe("Check the rails");

    fireEvent.click(button("Send"));
    fireEvent.click(await screen.findByRole("button", { name: "Connect and send" }));
    await waitFor(() => expect(sent()).toHaveLength(1));
    expect(sent()[0].args).toMatchObject({ prompt: "Check the rails", provider_id: "cli:claude", model: null, mode: "manual", connect_tools: true });

    await screen.findByText(/Checked design summary/);
    type("And the ground plane");
    fireEvent.click(button("Send"));
    await waitFor(() => expect(sent()).toHaveLength(2));
    expect(screen.queryByRole("region", { name: "Connect Claude Code to EAK" })).toBeNull();
  });

  it("declining still lets the message go, without EAK's tools and without agreeing", async () => {
    readiness = ready({ backends: [claude], suggested: "cli:claude" });
    mount();
    await waitFor(() => expect(shown()).toBe("Claude Code · signed in"));
    type("What is a via?");
    fireEvent.click(button("Send"));
    fireEvent.click(await screen.findByRole("button", { name: "Send without EAK's tools" }));
    await waitFor(() => expect(sent()).toHaveLength(1));
    expect(sent()[0].args).toMatchObject({ prompt: "What is a via?", connect_tools: false, without_tools: true });
    expect(hasConsent("claude")).toBe(false);
  });

  it("a refused key variable is explained, and the retry uses the CLI's own sign-in from then on", async () => {
    const status = "signed in · an API key variable is also set and will be used instead";
    readiness = ready({ backends: [{ ...claude, status, key_variables: ["ANTHROPIC_API_KEY"] }], suggested: "cli:claude" });
    keyRefused = true;
    mount();
    await waitFor(() => expect(shown()).toBe(`Claude Code · ${status}`));
    type("What is a via?");
    fireEvent.click(button("Send"));
    fireEvent.click(await screen.findByRole("button", { name: "Send without EAK's tools" }));
    const card = within(await screen.findByRole("alert", { name: "Claude Code could not sign in" }));
    expect(card.getByText(/ANTHROPIC_API_KEY is set in this computer's environment/)).toBeTruthy();
    expect(card.getByRole("button", { name: "Open Claude Code in a terminal" })).toBeTruthy();
    fireEvent.click(card.getByRole("button", { name: "Retry using my Claude Code sign-in" }));
    await waitFor(() => expect(sent()).toHaveLength(2));
    expect(sent().map((c) => c.args.own_sign_in)).toEqual([false, true]);
    expect(sent()[1].args).toMatchObject({ prompt: "What is a via?", without_tools: true });
    await waitFor(() => expect(screen.queryByRole("alert", { name: "Claude Code could not sign in" })).toBeNull());
    expect(chip().options[0].textContent).toBe("Claude Code · own sign-in, without the API key variable");
  });

  it("the retry with the CLI's own sign-in asks for that sign-in first when there is none", async () => {
    const status = "uses an API key variable · its own sign-in is not confirmed";
    const keyed = { ...claude, status, key_variables: ["ANTHROPIC_API_KEY"], own_sign_in: false };
    readiness = ready({ backends: [keyed], suggested: "cli:claude" });
    keyRefused = true;
    mount();
    await waitFor(() => expect(shown()).toBe(`Claude Code · ${status}`));
    // Without a sign-in to use, the composer does not suggest it.
    expect(screen.queryByRole("button", { name: "Use my sign-in" })).toBeNull();
    type("What is a via?");
    fireEvent.click(button("Send"));
    fireEvent.click(await screen.findByRole("button", { name: "Send without EAK's tools" }));
    fireEvent.click(await screen.findByRole("button", { name: "Retry using my Claude Code sign-in" }));
    expect(await screen.findByText("Claude Code is signed out.")).toBeTruthy();
    expect(button("Sign in").disabled).toBe(false);
    expect(sent()).toHaveLength(1);
    // Signed in meanwhile: the card is still there, and its retry goes out.
    readiness = ready({ backends: [{ ...keyed, own_sign_in: true }], suggested: "cli:claude" });
    await waitFor(() => expect(screen.queryByText("Claude Code is signed out.")).toBeNull(), { timeout: 4000 });
    fireEvent.click(button("Retry using my Claude Code sign-in"));
    await waitFor(() => expect(sent()).toHaveLength(2));
    expect(sent()[1].args).toMatchObject({ prompt: "What is a via?", own_sign_in: true });
  });

  it("a chosen agent is preselected again the next time", async () => {
    readiness = ready({ backends: [claude, nim], suggested: "cli:claude" });
    mount();
    await waitFor(() => expect(shown()).toBe("Claude Code · signed in"));
    fireEvent.change(chip(), { target: { value: "mock_nim|nvidia/nemotron-3-ultra-550b-a55b" } });
    await waitFor(() => expect(shown()).toContain("NVIDIA NIM"));
    cleanup();
    mount();
    await waitFor(() => expect(shown()).toContain("NVIDIA NIM"));
  });

  it("lists chat models only, with a way to see the rest", async () => {
    const embed = { ...nim.models[0], id: "nvidia/nv-embedqa-e5-v5" };
    readiness = ready({ backends: [{ ...nim, models: [...nim.models, embed] }] });
    mount();
    await waitFor(() => expect(shown()).toContain("NVIDIA NIM"));
    const texts = () => [...chip().options].map((o) => o.textContent);
    expect(texts().some((t) => t?.includes("embedqa"))).toBe(false);
    fireEvent.change(chip(), { target: { value: "show-all:mock_nim" } });
    await waitFor(() => expect(texts()).toContain("NVIDIA NIM · nvidia/nv-embedqa-e5-v5"));
    expect(shown()).toContain("nemotron-3-ultra");
  });

  it("a refused message is not lost: the reason is shown and the text returns to the composer", async () => {
    readiness = ready({ backends: [claude], suggested: "cli:claude" });
    refusal = "Nothing was sent: EAK could not give Claude Code its tools (eak-mcp was not found beside the app or on PATH).";
    mount();
    await waitFor(() => expect(shown()).toBe("Claude Code · signed in"));
    type("Check the rails");
    fireEvent.click(button("Send"));
    fireEvent.click(await screen.findByRole("button", { name: "Connect and send" }));
    expect(await screen.findByText(/could not give Claude Code its tools/)).toBeTruthy();
    await waitFor(() => expect((screen.getByRole("textbox", { name: "Engineering instruction" }) as HTMLTextAreaElement).value).toBe("Check the rails"));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("with nothing ready it offers sign-in first, a key last, and signing in opens the Terminal workspace", async () => {
    const out = { ...claude, status: "signed out", ready: false };
    const opencode = cliRow("opencode", "OpenCode", { signed_in: null, own_sign_in: null, reason: null, reports_sign_in: false, surfaces: ["terminal"] });
    readiness = ready({
      backends: [out],
      suggested: null,
      signed_out: [{ tool: "claude", label: "Claude Code" }],
      local_detected: [{ provider: "ollama", label: "Ollama", models: 2 }],
      terminal_only: [{ tool: "opencode", label: "OpenCode" }],
      tools: [cliRow("claude", "Claude Code"), opencode],
    });
    const showWorkspace = vi.fn();
    mount({ showWorkspace });
    const setup = within(await screen.findByRole("group", { name: "Choose how to start" }));
    expect(setup.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Sign in with your account", "Models on this computer No sign-in needed"]);
    // The key is behind a closed disclosure, after every way to sign in.
    const key = setup.getByText("Use an API key instead").closest("details") as HTMLDetailsElement;
    expect(key.open).toBe(false);
    expect(button("Send").disabled).toBe(true);
    expect(button("Send").title).toBe("Choose an agent first");
    // An agent EAK cannot chat with is only offered in a terminal.
    expect((screen.getByText("Open OpenCode in a terminal") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(setup.getByRole("button", { name: "Sign in with Claude Code" }));
    await waitFor(() => expect(showWorkspace).toHaveBeenCalledWith("terminal"));
    expect(calls.find((c) => c.cmd === "agent_tool_login")?.args).toEqual({ tool: "claude" });
    expect(await setup.findByText("Signing in…")).toBeTruthy();
    expect(setup.queryByRole("button", { name: "Sign in with Claude Code" })).toBeNull();
  });

  it("another agent can be signed in to while one is ready", async () => {
    readiness = ready({ tools: [cliRow("claude", "Claude Code")] });
    mount();
    await waitFor(() => expect(shown()).toContain("NVIDIA NIM"));
    fireEvent.click(button("Sign in or connect…"));
    const dialog = within(await screen.findByRole("dialog", { name: "Sign in or connect" }));
    expect(dialog.getByRole("button", { name: "Sign in with Claude Code" })).toBeTruthy();
    expect(dialog.getByRole("button", { name: "Sign in with OpenRouter" })).toBeTruthy();
  });

  it("a chosen agent that is signed out says so in the composer, with Sign in", async () => {
    const out = { ...claude, status: "signed out", ready: false };
    readiness = ready({ backends: [out, nim], signed_out: [{ tool: "claude", label: "Claude Code" }] });
    mount();
    await waitFor(() => expect(shown()).toContain("NVIDIA NIM"));
    fireEvent.change(chip(), { target: { value: "cli:claude|" } });
    expect(await screen.findByText("Claude Code is signed out.")).toBeTruthy();
    expect(button("Sign in").disabled).toBe(false);
    type("hello");
    expect(button("Send").disabled).toBe(true);
    expect(button("Send").title).toBe("Claude Code is signed out.");
  });
});

describe("Agents workspace session index", () => {
  it("says so when EAK could not write its session index, instead of hiding it", async () => {
    indexError = "EAK could not record session claude-9-1 in its session index /data/sessions.jsonl: Permission denied";
    mount();
    const sessions = within(await screen.findByRole("region", { name: "Sessions" }));
    expect((await sessions.findByRole("alert")).textContent).toContain("could not record session claude-9-1");
  });
});
