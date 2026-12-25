// The composer's choices (ADR-0075): which agent is shown, its options, and what fixes one that is
// not ready. Also the reduction of the streamed answer.
import { afterEach, describe, expect, it } from "vitest";
import { IDLE, reduceStream } from "./chatStream";
import type { ChatEventKind } from "./chatTypes";
import { choosePick, cliTool, fixFor, forgetConsent, giveConsent, hasConsent, modelOf, optionsOf, optionValue, parseOption, type Backend, type Readiness } from "./readiness";

const info = (id: string) => ({ id, name: null, context_window: null, max_output_tokens: null, tools: null, vision: null, source: "catalog" as const });
const backend = (over: Partial<Backend> = {}): Backend => ({ id: "cli:claude", kind: "cli", label: "Claude Code", status: "signed in", ready: true, failed: false, model: null, models: [info("opus")], ...over });
const api = backend({ id: "p1", kind: "api", label: "OpenAI", status: "connected", model: "gpt", models: [info("gpt"), info("gpt-mini")] });
const all = (over: Partial<Readiness> = {}): Readiness => ({ checked_at_ms: 1, backends: [backend(), api], suggested: "cli:claude", suggested_model: null, signed_out: [], local_detected: [], terminal_only: [], ...over });

afterEach(() => forgetConsent());

describe("which agent the composer shows", () => {
  it("what was picked, else the conversation's, else the suggested one", () => {
    const conversation = { pick: { backend: "p1", model: "gpt-mini" }, answered: true };
    expect(choosePick(null, null, null)).toBeNull();
    expect(choosePick(all(), null, null)).toEqual({ backend: "cli:claude", model: "" });
    expect(choosePick(all({ suggested_model: "opus" }), null, null)).toEqual({ backend: "cli:claude", model: "opus" });
    expect(choosePick(all(), null, conversation)).toEqual(conversation.pick);
    expect(choosePick(all(), { backend: "cli:claude", model: "opus" }, conversation)).toEqual({ backend: "cli:claude", model: "opus" });
  });

  it("skips one that is gone, and one that is not ready unless it already answered here", () => {
    const r = all({ backends: [backend(), { ...api, ready: false, status: "API key needed" }] });
    const pick = { backend: "p1", model: "" };
    expect(choosePick(r, { backend: "removed", model: "" }, null)?.backend).toBe("cli:claude");
    expect(choosePick(r, null, { pick, answered: false })?.backend).toBe("cli:claude");
    expect(choosePick(r, null, { pick, answered: true })?.backend).toBe("p1");
    expect(choosePick(all({ suggested: null }), null, null)).toBeNull();
  });

  it("offers a CLI's default first, and a provider's configured model first", () => {
    expect(optionsOf(backend(), "").map((o) => o.text)).toEqual(["Claude Code · signed in", "Claude Code · opus"]);
    expect(optionsOf(api, "gpt").map((o) => o.text)).toEqual(["OpenAI · gpt", "OpenAI · gpt-mini"]);
    // A model that is no longer listed stays visible while it is the chosen one.
    expect(optionsOf(api, "gpt-old").map((o) => o.value)).toEqual(["p1|gpt", "p1|gpt-mini", "p1|gpt-old"]);
    expect(modelOf(api, { backend: "p1", model: "" })).toBe("gpt");
    expect(modelOf(backend(), { backend: "cli:claude", model: "" })).toBe("");
    expect(parseOption(optionValue("p1", "org/model|x"))).toEqual({ backend: "p1", model: "org/model|x" });
    expect(parseOption("")).toBeNull();
    expect(cliTool("cli:codex")).toBe("codex");
    expect(cliTool("p1")).toBeNull();
  });

  it("says what fixes an agent that cannot answer", () => {
    expect(fixFor(backend())).toBeNull();
    expect(fixFor(backend({ ready: false, status: "signed out" }))).toEqual({ text: "Claude Code is signed out.", action: "sign-in" });
    expect(fixFor(backend({ ready: false, status: "sign-in unknown" }))?.text).toContain("could not confirm");
    expect(fixFor({ ...api, ready: false, status: "API key needed" })?.action).toBe("settings");
    expect(fixFor({ ...api, kind: "local", ready: false, status: "not running" })?.action).toBe("check");
  });

  it("remembers the agreement per CLI", () => {
    expect(hasConsent("claude")).toBe(false);
    giveConsent("claude");
    expect(hasConsent("claude")).toBe(true);
    expect(hasConsent("codex")).toBe(false);
  });
});

describe("the streamed answer", () => {
  it("keeps text and tool calls in order and ends with the run", () => {
    const events: ChatEventKind[] = [
      { type: "run_started", domain: "schematic", tasks: [] },
      { type: "text_delta", text: "Read" },
      { type: "text_delta", text: "ing" },
      { type: "tool_call_started", id: "t1", name: "design_report" },
      { type: "tool_call_input", call_id: "t1", name: "design_report", input_preview: "{}" },
      { type: "tool_call_output", call_id: "t1", name: "design_report", is_error: false, summary: "4 sheets" },
      { type: "tool_executed", call_id: "t1", name: "design_report", is_error: false },
      { type: "text_delta", text: "Done" },
    ];
    const s = events.reduce(reduceStream, IDLE);
    expect(s.active).toBe(true);
    expect(s.text).toBe("ReadingDone");
    expect(s.timeline).toEqual([
      { kind: "text", text: "Reading" },
      { kind: "tool", id: "t1", name: "design_report", inputPreview: "{}", summary: "4 sheets", status: "done" },
      { kind: "text", text: "Done" },
    ]);
  });
});
