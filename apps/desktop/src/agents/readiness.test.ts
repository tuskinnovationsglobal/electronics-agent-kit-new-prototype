// The composer's choices (ADR-0075): which agent is shown, its options, and what fixes one that is
// not ready. Also the reduction of the streamed answer.
import { afterEach, describe, expect, it } from "vitest";
import { IDLE, reduceStream } from "./chatStream";
import type { ChatEventKind } from "./chatTypes";
import { backendOf, choosePick, cliTool, fixFor, forgetConsent, giveConsent, hasConsent, isChatModel, lastPick, leftOut, modelOf, optionsOf, optionValue, parseOption, rememberPick, setOwnSignIn, usesOwnSignIn, type Backend, type Readiness } from "./readiness";

const info = (id: string) => ({ id, name: null, context_window: null, max_output_tokens: null, tools: null, vision: null, source: "catalog" as const });
const backend = (over: Partial<Backend> = {}): Backend => ({ id: "cli:claude", kind: "cli", label: "Claude Code", status: "signed in", ready: true, failed: false, model: null, models: [info("opus")], ...over });
const api = backend({ id: "p1", kind: "api", label: "OpenAI", status: "connected", model: "gpt", models: [info("gpt"), info("gpt-mini")] });
const all = (over: Partial<Readiness> = {}): Readiness => ({ checked_at_ms: 1, backends: [backend(), api], suggested: "cli:claude", signed_out: [], local_detected: [], terminal_only: [], ...over });

afterEach(() => forgetConsent());

describe("which agent the composer shows", () => {
  it("what was picked, else what answered here, else the last used one, else the suggested one", () => {
    const answered = { backend: "p1", model: "gpt-mini" };
    expect(choosePick(null, null, null, null)).toBeNull();
    // A signed-in CLI is suggested before a connected provider.
    expect(choosePick(all(), null, null, null)).toEqual({ backend: "cli:claude", model: "" });
    expect(choosePick(all(), null, null, answered)).toEqual(answered);
    expect(choosePick(all(), null, answered, { backend: "cli:claude", model: "" })).toEqual(answered);
    expect(choosePick(all(), { backend: "cli:claude", model: "opus" }, answered, null)).toEqual({ backend: "cli:claude", model: "opus" });
  });

  it("skips an agent that is gone, and a last used one that is not ready", () => {
    const r = all({ backends: [backend(), { ...api, ready: false, status: "API key needed" }] });
    const pick = { backend: "p1", model: "" };
    expect(choosePick(r, { backend: "removed", model: "" }, null, null)?.backend).toBe("cli:claude");
    expect(choosePick(r, null, null, pick)?.backend).toBe("cli:claude");
    expect(choosePick(r, null, pick, null)?.backend).toBe("p1");
    expect(choosePick(all({ backends: [backend(), { ...api, failed: true }] }), null, null, pick)?.backend).toBe("cli:claude");
    expect(choosePick(all({ suggested: null }), null, null, null)).toBeNull();
  });

  it("says which sign-in a CLI uses when a key variable is set", () => {
    const status = "signed in · an API key variable is also set and will be used instead";
    const b = backend({ status, key_variables: ["ANTHROPIC_API_KEY"] });
    expect(optionsOf(b, "")[0].text).toBe(`Claude Code · ${status}`);
    setOwnSignIn("claude", true);
    expect(optionsOf(b, "")[0].text).toBe("Claude Code · own sign-in, without the API key variable");
    // Chosen, but signed out: not ready, so the composer offers the sign-in.
    const out = { ...b, own_sign_in: false };
    expect(optionsOf(out, "")[0].text).toBe("Claude Code · signed out");
    expect(fixFor(backendOf(all({ backends: [out] }), "cli:claude")!)?.action).toBe("sign-in");
    setOwnSignIn("claude", false);
    expect(backendOf(all({ backends: [out] }), "cli:claude")?.ready).toBe(true);
    expect(usesOwnSignIn("claude")).toBe(false);
  });

  it("remembers the last used agent, and ignores a damaged record", () => {
    expect(lastPick()).toBeNull();
    rememberPick({ backend: "p1", model: "gpt" });
    expect(lastPick()).toEqual({ backend: "p1", model: "gpt" });
    localStorage.setItem("eak.agents.last", "{");
    expect(lastPick()).toBeNull();
  });

  it("leaves out models that do not chat, by what the provider says or else by a plain name", () => {
    const chats = (id: string, over = {}) => isChatModel({ ...info(id), ...over });
    for (const id of ["nvidia/nv-embedqa-e5-v5", "baai/bge-m3", "text-embedding-3-small", "nomic-embed-text:latest", "nvidia/llama-3.2-nv-rerankqa-1b-v2", "openai/whisper-large-v3", "nvidia/parakeet-ctc-1.1b-asr", "nvidia/magpie-tts-multilingual", "gpt-4o-mini-tts", "google/lyria-3-pro", "stabilityai/stable-diffusion-3-medium", "black-forest-labs/flux.1-dev", "dall-e-3", "gpt-image-1", "omni-moderation-latest", "meta/llama-guard-4-12b", "nvidia/nvclip", "bigcode/starcoder2-15b", "nvidia/gliner-pii", "nvidia/gliner2-pii", "nvidia/llama-3.1-nemotron-safety-guard-8b-v3", "nvidia/nemotron-3-content-safety", "genie-4", "nano-banana-pro-preview"])
      expect(chats(id), id).toBe(false);
    for (const id of ["nvidia/nemotron-3.5-lightning-30b-a3b", "gpt-5.1", "claude-opus-5-5", "gemini-2.5-pro", "qwen3:8b", "meta/llama-3.2-90b-vision-instruct", "mistralai/mixtral-8x22b-instruct-v0.1", "deepseek-chat", "qwen/qwen3-coder-480b-a35b-instruct", "openai/gpt-oss-120b", "x"])
      expect(chats(id), id).toBe(true);
    // A provider's "it writes text" does not make a filter or an image model an agent.
    expect(chats("nvidia/nemotron-content-safety-reasoning-4b", { chat: true, tools: true })).toBe(false);
    expect(chats("gemini-3-pro", { name: "Nano Banana Pro" })).toBe(false);
    expect(chats("gpt-x", { chat: false })).toBe(false);
    // The configured model is always offered, and "all" offers everything.
    const b = { ...api, model: "whisper-1", models: [info("whisper-1"), info("gpt"), info("tts-1")] };
    expect(optionsOf(b, "").map((o) => o.value)).toEqual(["p1|whisper-1", "p1|gpt"]);
    expect(leftOut(b)).toBe(1);
    expect(optionsOf(b, "", true)).toHaveLength(3);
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
