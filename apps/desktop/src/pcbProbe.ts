// Cross-probe between the PCB canvas and the rest of the app (schematic, Design manager, inspector).
//  * In: `requestPcbReveal` asks the PCB editor to select and show a component, pad or net. The
//    request waits until a PCB editor is mounted, so the caller may open the PCB tab in the same step.
//  * Out: the PCB editor publishes what it has selected; `usePcbSelection` / `onPcbSelection` follow
//    it. `origin` says who made the selection, so a follower can ignore its own echo.
// View state only: nothing here changes the design.
import { useSyncExternalStore } from "react";
import type { Id } from "./types";

export type PcbTarget =
  /** `ref`: a footprint id, a symbol id or a reference designator. */
  | { kind: "component"; ref: string }
  | { kind: "pad"; footprintId: Id; pad: string }
  | { kind: "net"; name: string };
export interface PcbReveal {
  target: PcbTarget;
  /** Pan and zoom to the target (default true). */
  zoom?: boolean;
}

export interface PcbSelection {
  /** Grows with every published change. */
  seq: number;
  /** "canvas": picked by the user on the PCB; "probe": a `requestPcbReveal`; "external": followed from the shared symbol selection. */
  origin: "canvas" | "probe" | "external";
  footprints: { id: Id; symbolId: Id; refdes: string }[];
  /** The selected pad, as `R12.1`. */
  pad: string | null;
  /** The highlighted net. */
  net: string | null;
  /** The selected zone in words, as `Zone GND · In1.Cu`. */
  zone?: string | null;
  /** The object picked is the `n`th of the `of` under the pointer; null unless there are several. */
  cycle?: { n: number; of: number } | null;
  /** Nothing at all is selected (a zone selection has neither footprint nor net). */
  empty: boolean;
}

let reveal: PcbReveal | null = null;
let revealSeq = 0;
let selection: PcbSelection | null = null;
let selSeq = 0;
const listeners = new Set<() => void>();
const emit = () => [...listeners].forEach((l) => l());
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** Select, highlight and (unless `zoom` is false) zoom to a component, pad or net on the PCB. */
export function requestPcbReveal(target: PcbTarget, zoom = true): void {
  reveal = { target, zoom };
  revealSeq += 1;
  emit();
}
/** The pending request, taken once (the PCB editor calls this). */
export function takePcbReveal(): PcbReveal | null {
  const r = reveal;
  reveal = null;
  return r;
}
export const usePcbRevealSeq = (): number => useSyncExternalStore(subscribe, () => revealSeq);

/** The PCB editor publishes its selection; null when the editor closes. */
export function publishPcbSelection(s: Omit<PcbSelection, "seq"> | null): void {
  if (!s && !selection) return;
  selection = s && { ...s, seq: ++selSeq };
  emit();
}
/** What the open PCB editor has selected; null when none is open. */
export const pcbSelection = (): PcbSelection | null => selection;
export const usePcbSelection = (): PcbSelection | null => useSyncExternalStore(subscribe, pcbSelection);
/** Calls `cb` on every change of the PCB selection; returns the unsubscribe function. */
export function onPcbSelection(cb: (s: PcbSelection | null) => void): () => void {
  let last = selection;
  return subscribe(() => {
    if (selection === last) return;
    last = selection;
    cb(last);
  });
}

/** Tests: forget the pending request and the published selection. */
export function resetPcbProbe(): void {
  reveal = null;
  selection = null;
  emit();
}
