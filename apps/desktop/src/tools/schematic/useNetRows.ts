// The engine's netlist (`netlist` IPC) of a snapshot, read once per snapshot however many views ask.
import { useEffect, useState } from "react";
import { api } from "../../api";
import type { Snapshot } from "../../types";
import type { NetRow } from "./nets";

const cache = new WeakMap<Snapshot, Promise<NetRow[] | null>>();

/** Resolves to null when the engine cannot answer; never rejects. */
export function netRows(snapshot: Snapshot): Promise<NetRow[] | null> {
  let p = cache.get(snapshot);
  if (!p) {
    p = Promise.resolve()
      .then(() => api.netlist())
      .then((r) => (Array.isArray(r) ? r : null))
      .catch(() => null);
    cache.set(snapshot, p);
  }
  return p;
}

/**
 * The rows: undefined until the engine has answered once, null when it cannot. After a change of the
 * design the rows read last stay until the new ones arrive, so a highlight does not flicker.
 */
export function useNetRows(snapshot: Snapshot, wanted: boolean): NetRow[] | null | undefined {
  const [got, setGot] = useState<{ project: string; rows: NetRow[] | null } | null>(null);
  const project = snapshot.project.id;
  useEffect(() => {
    if (!wanted) return;
    let live = true;
    void netRows(snapshot).then((rows) => live && setGot({ project: snapshot.project.id, rows }));
    return () => {
      live = false;
    };
  }, [snapshot, wanted]);
  return got?.project === project ? got.rows : undefined;
}
