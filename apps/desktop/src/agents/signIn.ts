// The installs and sign-ins in progress (ADR-0089). Kept outside the components: a sign-in goes on
// while the person is in the browser, in the Terminal workspace or has closed Settings.
//
// A coding agent runs its own install or login command in a terminal tab; the backend then asks the
// agent itself how it went. A model provider signs in on its own web page; "connected" is said only
// after a connection test got a reply.
import { useSyncExternalStore } from "react";
import { api } from "../api";
import { resultSummary } from "../connectionText";

/** How often a running install or sign-in is checked. */
export const SIGN_IN_POLL_MS = 5000;
const GIVE_UP_MS = 10 * 60_000;

export interface Progress {
  /** Tool id, or provider id. */
  id: string;
  label: string;
  kind: "install" | "sign_in" | "provider";
  /** `unverified`: it ended well, but nothing confirmed that it is ready. */
  phase: "waiting" | "checking" | "done" | "unverified" | "failed";
  detail: string;
  /** The provider's page, to open by hand when EAK could not start the browser. */
  url?: string;
  opened?: boolean;
  /** The saved provider. */
  profile?: string;
}

const message = (e: unknown) => String(e instanceof Error ? e.message : e).replace(/^Error: /, "");

let all: Readonly<Record<string, Progress>> = {};
const views = new Set<() => void>();
const enders = new Set<(p: Progress) => void>();
/** The newest run of each id; an older one that is still checking stops. */
const runs = new Map<string, number>();
let count = 0;

const put = (next: Readonly<Record<string, Progress>>) => {
  all = next;
  views.forEach((f) => f());
};
const set = (p: Progress) => put({ ...all, [p.id]: p });
const end = (p: Progress) => {
  set(p);
  enders.forEach((f) => f(p));
};
const begin = (id: string): (() => boolean) => {
  const run = ++count;
  runs.set(id, run);
  return () => runs.get(id) === run;
};

export const running = (p: Progress | undefined): boolean => p?.phase === "waiting" || p?.phase === "checking";

const subscribe = (f: () => void) => {
  views.add(f);
  return () => {
    views.delete(f);
  };
};

export function useProgress(): Readonly<Record<string, Progress>> {
  return useSyncExternalStore(subscribe, () => all);
}

/** Hear how each install or sign-in ends. Returns the way to stop. */
export function onEnd(f: (p: Progress) => void): () => void {
  enders.add(f);
  return () => {
    enders.delete(f);
  };
}

/** Forget what has ended ("check again" was pressed). */
export function clearEnded(): void {
  put(Object.fromEntries(Object.entries(all).filter(([, p]) => running(p))));
}

/**
 * Start an agent's own install or login command in a terminal tab and follow it. Resolves when the
 * tab is open; `already` = it was signed in before, so the check waits for the command to end.
 */
export async function startAgent(kind: "install" | "sign_in", tool: { id: string; label: string }, already = false): Promise<void> {
  const mine = begin(tool.id);
  const base = { id: tool.id, label: tool.label, kind };
  set({ ...base, phase: "waiting", detail: kind === "install" ? "Starting the installer…" : "Opening the sign-in…" });
  let session: number;
  try {
    session = (await (kind === "install" ? api.agentToolInstall(tool.id) : api.agentToolLogin(tool.id))).id;
  } catch (e) {
    if (mine()) end({ ...base, phase: "failed", detail: message(e) });
    throw e;
  }
  set({ ...base, phase: "waiting", detail: kind === "install" ? "Installing. The Terminal workspace shows the progress." : "Finish the sign-in in your browser. EAK notices when it is done." });
  const started = Date.now();
  const look = async () => {
    if (!mine()) return;
    try {
      const s = await api.agentSetupCheck(tool.id, session, kind, already);
      if (!mine()) return;
      if (s.state !== "waiting") return end({ ...base, phase: s.state, detail: s.detail });
    } catch (e) {
      if (mine()) end({ ...base, phase: "failed", detail: `EAK could not check ${tool.label}: ${message(e)}` });
      return;
    }
    if (Date.now() - started >= GIVE_UP_MS) {
      return end({ ...base, phase: "failed", detail: `EAK stopped waiting for ${tool.label} after 10 minutes. If you have finished, press Check again.` });
    }
    window.setTimeout(() => void look(), SIGN_IN_POLL_MS);
  };
  window.setTimeout(() => void look(), SIGN_IN_POLL_MS);
}

/** Sign in to a model provider on its own web page, then test the connection. Never throws. */
export async function startProvider(id: string, label: string): Promise<void> {
  const mine = begin(id);
  const base = { id, label, kind: "provider" as const };
  set({ ...base, phase: "waiting", detail: `Opening ${label} in your browser…` });
  let profile: string | undefined;
  try {
    const { url, opened } = await api.providerSignInStart(id);
    if (!mine()) return;
    set({ ...base, phase: "waiting", url, opened, detail: opened ? `Finish the sign-in on the ${label} page in your browser. EAK is waiting for it.` : `EAK could not open your browser. Open this address to sign in to ${label}:` });
    profile = (await api.providerSignInFinish(id)).id;
    if (!mine()) return;
    set({ ...base, phase: "checking", profile, detail: "Signed in. Testing the connection…" });
    const r = await api.testConnection(profile);
    if (!mine()) return;
    if (r.ok) end({ ...base, phase: "done", profile, detail: resultSummary(r) });
    else if (r.state === "authenticated") end({ ...base, phase: "unverified", profile, detail: "Signed in. Now choose a model." });
    else end({ ...base, phase: "failed", profile, detail: resultSummary(r) });
  } catch (e) {
    if (mine()) end({ ...base, phase: "failed", profile, detail: message(e) });
  }
}

/** Stop waiting for the browser. */
export async function cancelProvider(id: string): Promise<void> {
  runs.delete(id);
  const { [id]: _gone, ...rest } = all;
  put(rest);
  await api.providerSignInCancel().catch(() => undefined);
}

/** For tests. */
export function resetSignIns(): void {
  runs.clear();
  put({});
}
