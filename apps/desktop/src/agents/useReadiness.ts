// Reads what can answer in the Agents panel. The slow checks ran once when the app started; a read
// here returns that answer, and only "check again" or a sign-in in progress (./signIn.ts) asks the
// agents anew.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { CliRef, Readiness } from "./readiness";
import { clearEnded, onEnd, running, startAgent, useProgress, type Progress } from "./signIn";

/** How often the saved answer is re-read while the panel is shown (starts no agent). */
const READ_MS = 2000;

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

/** `onSignIn` hears how an install or a sign-in ended. */
export function useReadiness(active: boolean, onSignIn?: (end: Progress) => void): ReadinessApi {
  const [readiness, setReadiness] = useState<Readiness | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const open = Object.values(useProgress()).find((p) => p.kind === "sign_in" && running(p));
  const signingIn = useMemo(() => (open ? { tool: open.id, label: open.label } : null), [open?.id, open?.label]);
  const latest = useRef(readiness);
  latest.current = readiness;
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
      if (tool === null) clearEnded();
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
  useEffect(
    () =>
      onEnd((p) => {
        void read(false, null).then(() => done.current?.(p));
      }),
    [read],
  );

  const signIn = useCallback(async (cli: CliRef) => {
    const already = latest.current?.tools?.find((t) => t.id === cli.tool)?.own_sign_in === true;
    await startAgent("sign_in", { id: cli.tool, label: cli.label }, already);
  }, []);

  return { readiness, error, checking, recheck, signingIn, signIn };
}
