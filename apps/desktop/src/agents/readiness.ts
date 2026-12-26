// What can answer in the Agents panel (ADR-0075): the shapes `agent_readiness` returns
// (src-tauri/src/readiness.rs) and the pure choices the composer makes from them. An agent is
// called ready only when the backend said so.
import type { ToolStatus } from "../settings/aiTools";
import type { ModelInfo } from "../types";

/** One entry of the "Agent and model" picker. Must match `readiness::Backend`. */
export interface Backend {
  /** `cli:<tool>`, or the id of a provider set up in Model settings. */
  id: string;
  kind: "cli" | "api" | "local";
  /** Catalog provider id; null for a CLI. */
  provider?: string | null;
  label: string;
  /** "signed in", "configured", "not running"… */
  status: string;
  /** It can take a message now. */
  ready: boolean;
  /** Its last connection test failed. */
  failed: boolean;
  /** null = the agent's own default. */
  model: string | null;
  models: ModelInfo[];
  /** Names of the set variables a CLI uses instead of its own sign-in. */
  key_variables?: string[];
  /** Signed in when those variables are left out; null = the CLI cannot tell. */
  own_sign_in?: boolean | null;
}

export interface CliRef {
  tool: string;
  label: string;
}

/** Must match `readiness::Readiness`. */
export interface Readiness {
  checked_at_ms: number;
  backends: Backend[];
  suggested: string | null;
  signed_out: CliRef[];
  local_detected: { provider: string; label: string; models: number }[];
  /** Installed agents EAK can only open in a terminal. */
  terminal_only: CliRef[];
  /** Every agent EAK knows, also those that are not installed. */
  tools?: ToolStatus[];
}

/** The chosen agent; an empty model is the agent's default. */
export interface AgentPick {
  backend: string;
  model: string;
}

const CLI_PREFIX = "cli:";

/** "cli:claude" → "claude"; null for a model provider. */
export const cliTool = (backend: string | null | undefined): string | null => (backend?.startsWith(CLI_PREFIX) ? backend.slice(CLI_PREFIX.length) : null);

export const backendOf = (r: Readiness | null, id: string | null | undefined): Backend | null => {
  const b = r?.backends.find((x) => x.id === id);
  return b ? inUse(b) : null;
};

export const anyReady = (r: Readiness): boolean => r.backends.some((b) => b.ready);

/**
 * The agent the composer shows: what the person picked, else the one that answered in the open
 * conversation, else the one used last if it is ready, else the best ready one (a signed-in CLI
 * before a model provider). An agent that is gone is skipped. One that is not ready is kept only
 * when it was picked or already answered here (the composer then says how to fix it).
 */
export function choosePick(r: Readiness | null, picked: AgentPick | null, answered: AgentPick | null, last: AgentPick | null): AgentPick | null {
  if (!r) return null;
  if (picked && backendOf(r, picked.backend)) return picked;
  if (answered && backendOf(r, answered.backend)) return answered;
  const used = last && backendOf(r, last.backend);
  if (used && used.ready && !used.failed) return last;
  return r.suggested ? { backend: r.suggested, model: "" } : null;
}

const LAST_KEY = "eak.agents.last";

/** The agent the person chose or sent a message to last, on this computer. */
export function lastPick(): AgentPick | null {
  try {
    const v = JSON.parse(localStorage.getItem(LAST_KEY) ?? "null") as Partial<AgentPick> | null;
    return typeof v?.backend === "string" && typeof v.model === "string" ? { backend: v.backend, model: v.model } : null;
  } catch {
    return null;
  }
}

export function rememberPick(pick: AgentPick): void {
  try {
    localStorage.setItem(LAST_KEY, JSON.stringify(pick));
  } catch {
    // Not remembered: the best ready agent is preselected next time.
  }
}

/** Words in the names of models that do not hold a conversation: embeddings, speech, music, images, video, safety filters, finding personal data, completing code. */
const NOT_CHAT =
  /(^|[^a-z])(embed\w*|embedqa|embedcode|nv-?embed\w*|bge|e5|gte|rerank\w*|retriever|whisper|parakeet|canary|asr|stt|tts|fastpitch|speech|voice|audio|music|lyria|riva|transcri\w*|diffusion|sdxl|flux|dall-e|imagen|image|images|veo|sora|video|cosmos|clip|nvclip|ocr\w*|ocdrnet|segformer|moderation|guard|shieldgemma|\w*guard|safety|jailbreak\w*|reward|pii|ner|gliner\w*|starcoder\w*|santacoder|genie|nano[- ]?banana|davinci|babbage)(?![a-z])/i;

/** Can it be an agent's model? Not when the provider says no, and not when its name says it does something else. */
export function isChatModel(m: ModelInfo): boolean {
  return m.chat !== false && !NOT_CHAT.test(m.id) && !NOT_CHAT.test(m.name ?? "");
}

/** The model that is sent: the picked one, else the agent's configured one ("" = its default). */
export const modelOf = (b: Backend | null, pick: AgentPick | null): string => pick?.model || b?.model || "";

const SEP = "|";
export const optionValue = (backend: string, model: string): string => `${backend}${SEP}${model}`;
export function parseOption(value: string): AgentPick | null {
  const at = value.indexOf(SEP);
  return at < 0 ? null : { backend: value.slice(0, at), model: value.slice(at + 1) };
}

export interface PickOption {
  value: string;
  text: string;
}

/** How many of an agent's models are left out of its choices because they do not chat. */
export const leftOut = (b: Backend): number => b.models.filter((m) => !isChatModel(m) && m.id !== b.model).length;

/** The choices of one agent: its default first, then its chat models (`all`: every model). `current` is never missing. */
export function optionsOf(b: Backend, current: string, all = false): PickOption[] {
  const { ready, status } = inUse(b);
  const state = ready && b.kind !== "cli" && !b.failed ? "" : ` · ${status}`;
  const first = b.kind === "cli" ? "" : (b.model ?? "");
  const ids = [first, ...b.models.filter((m) => all || isChatModel(m)).map((m) => m.id), current].filter((id, i, ids) => ids.indexOf(id) === i && (id !== "" || i === 0));
  return ids.map((id) => ({
    value: optionValue(b.id, id),
    text: id === "" ? `${b.label}${state || ` · ${status}`}` : `${b.label} · ${b.models.find((m) => m.id === id)?.name ?? id}${b.kind === "cli" ? "" : state}`,
  }));
}

export type Fix = "sign-in" | "settings" | "check";

/** Why the chosen agent cannot answer and what fixes it; null when it can. */
export function fixFor(b: Backend): { text: string; action: Fix } | null {
  if (b.ready) return null;
  if (b.kind === "cli") {
    return {
      text: b.status === "signed out" ? `${b.label} is signed out.` : `EAK could not confirm that ${b.label} is signed in.`,
      action: "sign-in",
    };
  }
  if (b.status === "not running") return { text: `${b.label} is not running. Start it on this computer, then check again.`, action: "check" };
  if (b.status === "API key needed") return { text: `${b.label} needs its API key.`, action: "settings" };
  if (b.status === "choose a model") return { text: `${b.label} has no model chosen.`, action: "settings" };
  return { text: `${b.label}: ${b.status}.`, action: "settings" };
}

/** What connecting changes, for the person to read before agreeing. Must match each adapter's `connect`. */
export const CONNECT_CHANGES: Record<string, { file: string; scope: string }> = {
  claude: { file: "~/.claude.json", scope: "It is used only in this project's folder." },
  codex: { file: "~/.codex/config.toml", scope: "Every Codex session on this computer then sees it, for one EAK project at a time; an entry named eak for another project is replaced." },
};

/** CLIs that have a documented way to run one message without any tools. */
export const canSendWithoutTools = (tool: string): boolean => tool === "claude";

const signInKey = (tool: string) => `eak.agents.own-sign-in.${tool}`;

/** Did the person choose the CLI's own sign-in over a key variable that is set? Kept per CLI. */
export function usesOwnSignIn(tool: string): boolean {
  try {
    return localStorage.getItem(signInKey(tool)) === "yes";
  } catch {
    return false;
  }
}

export function setOwnSignIn(tool: string, on: boolean): void {
  try {
    if (on) localStorage.setItem(signInKey(tool), "yes");
    else localStorage.removeItem(signInKey(tool));
  } catch {
    // Not remembered: EAK offers the choice again.
  }
}

/** The agent after the person's choice between its sign-in and a key variable: without the variable, only its own sign-in counts. */
export function inUse(b: Backend): Backend {
  const tool = cliTool(b.id);
  if (!tool || !b.ready || !b.key_variables?.length || !usesOwnSignIn(tool)) return b;
  return b.own_sign_in === false ? { ...b, ready: false, status: "signed out" } : { ...b, status: "own sign-in, without the API key variable" };
}

const consentKey = (tool: string) => `eak.agents.connect.${tool}`;
const agreed = new Set<string>();

/** Did the person agree that EAK gives this CLI its tools? Asked once per CLI. */
export function hasConsent(tool: string): boolean {
  if (agreed.has(tool)) return true;
  try {
    return localStorage.getItem(consentKey(tool)) === "yes";
  } catch {
    return false;
  }
}

export function giveConsent(tool: string): void {
  agreed.add(tool);
  try {
    localStorage.setItem(consentKey(tool), "yes");
  } catch {
    // Kept for this run only; EAK asks again next time.
  }
}

/** For tests: forget the agreements and the last used agent. */
export function forgetConsent(): void {
  try {
    localStorage.removeItem(LAST_KEY);
    for (const t of ["claude", "codex"]) localStorage.removeItem(signInKey(t));
  } catch {
    // Nothing was stored.
  }
  for (const t of agreed) {
    try {
      localStorage.removeItem(consentKey(t));
    } catch {
      // Nothing was stored.
    }
  }
  agreed.clear();
}
