// Impedance figures for the Layer Stack dialog and the net-class editor (ADR-0082). The numbers
// come from eak-engineering through the read-only `stackup_impedance` IPC; the UI computes none.
import { useEffect, useState } from "react";
import { api } from "../api";
import type { ImpedanceQuery, ImpedanceSizing, LayerEstimate } from "../types";

export interface ImpedanceState {
  /** One entry per signal layer; null while computing, after an error, or with no query. */
  layers: LayerEstimate[] | null;
  error: string | null;
}
const EMPTY: ImpedanceState = { layers: null, error: null };

/** The engine's impedances for `query` at `revision`; a null query asks for nothing. */
export function useImpedance(query: ImpedanceQuery | null, revision: number): ImpedanceState {
  const key = query ? JSON.stringify([revision, query]) : "";
  const [state, setState] = useState<ImpedanceState & { key: string }>({ ...EMPTY, key: "" });
  useEffect(() => {
    if (!key) return;
    let live = true;
    const [, q] = JSON.parse(key) as [number, ImpedanceQuery];
    api
      .stackupImpedance(q)
      .then((r) => live && setState({ key, layers: r.layers, error: null }))
      .catch((e: unknown) => live && setState({ key, layers: null, error: String(e) }));
    return () => {
      live = false;
    };
  }, [key]);
  return key && state.key === key ? state : EMPTY;
}

/** Millimetres for a field, without trailing zeros; "" when absent. */
export const toMm = (nm: number | null | undefined): string => (nm === null || nm === undefined ? "" : String(+(nm / 1e6).toFixed(4)));

/** A positive number from a form field: null = empty, undefined = invalid. */
export function positive(s: string): number | null | undefined {
  if (s.trim() === "") return null;
  const v = Number(s);
  return Number.isFinite(v) && v > 0 ? v : undefined;
}

/** "0.345 mm (50.1 Ω)", or why there is no value. */
export function sizingText(s: ImpedanceSizing): string {
  return s.state === "known" ? `${toMm(s.value)} mm (${s.achieved_ohm.toFixed(1)} Ω)` : `not computed: needs ${s.missing}`;
}
