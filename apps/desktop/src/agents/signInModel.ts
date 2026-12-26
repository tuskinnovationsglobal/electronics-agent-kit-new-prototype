// What the sign-in list says about each agent and provider (ADR-0089). "Connected" is said only
// when the agent's own status command, or a connection test, said so.
import type { Tone } from "../design/ui";
import type { ToolStatus } from "../settings/aiTools";
import type { Backend, Readiness } from "./readiness";
import { running, type Progress } from "./signIn";

export interface RowState {
  tone: Tone;
  text: string;
  detail: string | null;
}

/** Agents that answer inside EAK; the others are opened in a terminal. */
export const answersInEak = (t: ToolStatus): boolean => t.surfaces.includes("headless");

export function agentState(t: ToolStatus, p?: Progress): RowState {
  if (p && running(p)) return { tone: "info", text: p.kind === "install" ? "Installing…" : "Signing in…", detail: p.detail };
  if (p?.phase === "failed") return { tone: "bad", text: "Failed", detail: p.detail };
  const note = t.sign_in_note ?? null;
  if (!t.binary) return { tone: "neutral", text: "Not installed", detail: note };
  if (t.reason?.kind === "other") return { tone: "bad", text: "Failed", detail: `${t.label} did not start: ${t.reason.detail}` };
  const keys = t.key_variables ?? [];
  const own = t.own_sign_in ?? null;
  const uses = `${keys.join(", ")} is set on this computer, so ${t.label} uses it instead of a sign-in.`;
  if (own === true) return { tone: "ok", text: "Connected", detail: keys.length > 0 ? uses : t.auth_detail };
  if (keys.length > 0 && t.signed_in === true) return { tone: "warn", text: "Uses a key variable", detail: uses };
  if (p?.phase === "unverified") return { tone: "warn", text: "Not confirmed", detail: p.detail };
  if (own === false) return { tone: "neutral", text: "Not signed in", detail: note };
  if (t.reports_sign_in) return { tone: "warn", text: "Not confirmed", detail: t.auth_detail };
  return { tone: "neutral", text: "Installed", detail: `${note ? `${note} ` : ""}EAK cannot check whether it is signed in.` };
}

/** The saved entry of a catalog provider: a connected one first. */
export function savedProvider(r: Readiness, provider: string): Backend | null {
  const own = r.backends.filter((b) => b.provider === provider);
  return own.find((b) => b.status === "connected") ?? own[0] ?? null;
}

export function providerState(b: Backend | null, p: Progress | undefined, idle: string): RowState {
  if (p && running(p)) return { tone: "info", text: p.phase === "checking" ? "Checking…" : "Signing in…", detail: p.detail };
  if (p?.phase === "failed") return { tone: "bad", text: "Failed", detail: p.detail };
  if (!b || b.status === "API key needed") return { tone: "neutral", text: "Not signed in", detail: idle };
  if (b.status === "connected") return { tone: "ok", text: "Connected", detail: b.model ? `Model: ${b.model}` : null };
  if (b.status === "choose a model") return { tone: "warn", text: "Choose a model", detail: "Signed in. Choose a model to start." };
  if (b.failed) return { tone: "bad", text: "Failed", detail: "The last connection test failed. Sign in again, or open its settings for the reason." };
  return { tone: "warn", text: "Not tested yet", detail: "It is saved, but EAK has not tested the connection yet." };
}
