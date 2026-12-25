// Reads what can answer in the Agents panel. The slow checks ran once when the app started; a read
// here returns that answer, and only "check again" or a sign-in in progress asks the agents anew.
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { CliRef, Readiness } from "./readiness";

/** How often the saved answer is re-read while the panel is shown (starts no agent). */
const READ_MS = 2000;
/** How often a CLI whose sign-in is open is asked whether it is signed in. */
export const SIGN_IN_POLL_MS = 5000;
const SIGN_IN_GIVE_UP_MS = 5 * 60_000;

const message = (e: unknown) => String(e instanceof Error ? e.message : e).replace(/^Error: /, "");

export interface ReadinessApi {
  readiness: Readiness | null;
  error: string | null;
  checking: boolean;
  /** Ask again: one CLI, or everything. */
  recheck: (tool?: string | null) => Promise<void>;
  /** The CLI whose sign-in is open in the Terminal workspace. */
  signingIn: CliRef | null;
  signIn: (cli: CliRef) => Promise<void>;
}

/** `onSignIn` hears how a sign-in ended. */
export function useReadiness(active: boolean, onSignIn: (cli: CliRef, ok: boolean) => void): ReadinessApi {
  const [readiness, setReadiness] = useState<Readiness | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [signingIn, setSigningIn] = useState<CliRef | null>(null);
  const reading = useRef(false);
  const done = useRef(onSignIn);
  done.current = onSignIn;

  const read = useCallback(async (refresh: boolean, tool: string | null): Promise<Readiness | null> => {
    try {
      const r = await api.agentReadiness(refresh, tool);
      if (!r?.backends) throw new Error("the app gave no answer");
      setReadiness(r);
      setError(null);
      return r;
    } catch (e) {
      setError(message(e));
      return null;
    }
  }, []);

  const recheck = useCallback(
    async (tool: string | null = null) => {
      setChecking(true);
      await read(true, tool);
      setChecking(false);
    },
    [read],
  );

  useEffect(() => {
    if (!active) return undefined;
    const tick = async () => {
      // The first read may wait for the check that runs at start-up.
      if (reading.current) return;
      reading.current = true;
      await read(false, null);
      reading.current = false;
    };
    void tick();
    const t = window.setInterval(() => void tick(), READ_MS);
    return () => window.clearInterval(t);
  }, [active, read]);

  // Also while the Terminal workspace is shown: that is where the sign-in runs.
  useEffect(() => {
    if (!signingIn) return undefined;
    const started = Date.now();
    let asking = false;
    let live = true;
    const t = window.setInterval(() => {
      if (asking) return;
      asking = true;
      void read(true, signingIn.tool).then((r) => {
        asking = false;
        if (!live) return;
        const ok = r?.backends.some((b) => b.id === `cli:${signingIn.tool}` && b.ready) ?? false;
        if (!ok && Date.now() - started < SIGN_IN_GIVE_UP_MS) return;
        setSigningIn(null);
        done.current(signingIn, ok);
      });
    }, SIGN_IN_POLL_MS);
    return () => {
      live = false;
      window.clearInterval(t);
    };
  }, [signingIn, read]);

  const signIn = useCallback(async (cli: CliRef) => {
    await api.agentToolLogin(cli.tool);
    setSigningIn(cli);
  }, []);

  return { readiness, error, checking, recheck, signingIn, signIn };
}
