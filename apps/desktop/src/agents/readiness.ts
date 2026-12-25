// What can answer in the Agents panel (ADR-0075): the shapes `agent_readiness` returns
// (src-tauri/src/readiness.rs) and the pure choices the composer makes from them. An agent is
// called ready only when the backend said so.
import type { ModelInfo } from "../types";

/** One entry of the "Agent and model" picker. Must match `readiness::Backend`. */
export interface Backend {
  /** `cli:<tool>`, or the id of a provider set up in Model settings. */
  id: string;
  kind: "cli" | "api" | "local";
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
  suggested_model: string | null;
  signed_out: CliRef[];
  local_detected: { provider: string; label: string; models: number }[];
  /** Installed agents EAK can only open in a terminal. */
  terminal_only: CliRef[];
}

/** The chosen agent; an empty model is the agent's default. */
export interface AgentPick {
  backend: string;
  model: string;
}

const CLI_PREFIX = "cli:";

/** "cli:claude" → "claude"; null for a model provider. */
export const cliTool = (backend: string | null | undefined): string | null => (backend?.startsWith(CLI_PREFIX) ? backend.slice(CLI_PREFIX.length) : null);

export const backendOf = (r: Readiness | null, id: string | null | undefined): Backend | null => r?.backends.find((b) => b.id === id) ?? null;

export const anyReady = (r: Readiness): boolean => r.backends.some((b) => b.ready);

/**
 * The agent the composer shows: what the person picked, else the open conversation's, else the
 * best ready one. An agent that is gone is skipped. One that is not ready is kept only when it was
 * picked or already answered here (the composer then says how to fix it).
 */
export function choosePick(r: Readiness | null, picked: AgentPick | null, conversation: { pick: AgentPick; answered: boolean } | null): AgentPick | null {
  if (!r) return null;
  if (picked && backendOf(r, picked.backend)) return picked;
  const own = conversation && backendOf(r, conversation.pick.backend);
  if (own && (own.ready || conversation.answered)) return conversation.pick;
  return r.suggested ? { backend: r.suggested, model: r.suggested_model ?? "" } : null;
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

/** The choices of one agent: its default first, then its models. `current` is never missing. */
export function optionsOf(b: Backend, current: string): PickOption[] {
  const state = b.ready && b.kind !== "cli" && !b.failed ? "" : ` · ${b.status}`;
  const first = b.kind === "cli" ? "" : (b.model ?? "");
  const ids = [first, ...b.models.map((m) => m.id), current].filter((id, i, all) => all.indexOf(id) === i && (id !== "" || i === 0));
  return ids.map((id) => ({
    value: optionValue(b.id, id),
    text: id === "" ? `${b.label}${state || ` · ${b.status}`}` : `${b.label} · ${b.models.find((m) => m.id === id)?.name ?? id}${b.kind === "cli" ? "" : state}`,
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

/** For tests. */
export function forgetConsent(): void {
  for (const t of agreed) {
    try {
      localStorage.removeItem(consentKey(t));
    } catch {
      // Nothing was stored.
    }
  }
  agreed.clear();
}
