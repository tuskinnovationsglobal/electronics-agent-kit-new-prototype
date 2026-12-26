// Cross-probing between the schematic and the PCB: what an editor has selected, as the thing the
// other editor can show. View state only; nothing here changes the design. The link between the two
// editors is the engine's: a footprint carries its `symbol_id`, and a net has one name in both.
//
// How it is wired (Workspace.tsx): each editor publishes its selection with
// `publishEditorContext` (the selection-changed signal). `probeOf` reads the active editor's as a
// target; the workspace shares it with the other editor (`selected` for a part, `probeNet` for a
// net), brings it into view there when both are shown (Split), and offers "Show on PCB" / "Show in
// schematic" otherwise.
import { focusBounds } from "../pcbFocus";
import type { Id, Snapshot } from "../types";
import type { Bounds } from "../viewport";
import { pcbObjects } from "./designManagerData";
import { selectionSize, type EditorContext } from "./inspectorModel";

/** A part (by its schematic symbol; from a PCB pad also the pad's net) or a net (by its engine name). */
export type ProbeTarget = { kind: "part"; symbolId: Id; net?: string } | { kind: "net"; name: string };

export const probeKey = (t: ProbeTarget | null): string => (!t ? "" : t.kind === "part" ? `part:${t.symbolId}:${t.net ?? ""}` : `net:${t.name}`);

/** What the editor's selection means to the other editor: exactly one part or one net, else null. */
export function probeOf(s: Snapshot, ctx: EditorContext | null): ProbeTarget | null {
  if (!ctx) return null;
  const sel = ctx.selection;
  const { pcb, schematic } = s.project;
  if (selectionSize(sel) === 1) {
    if (sel.symbols.length) return schematic.symbols[sel.symbols[0]] ? { kind: "part", symbolId: sel.symbols[0] } : null;
    const fp = pcb.footprints[sel.footprints[0]];
    if (fp) return schematic.symbols[fp.symbol_id] ? { kind: "part", symbolId: fp.symbol_id } : null;
  }
  if (sel.pads.length === 1) {
    const cut = sel.pads[0].indexOf(":");
    const f = s.geometry.footprints.find((g) => g.id === sel.pads[0].slice(0, cut));
    const net = f?.pads.find((p) => p.number === sel.pads[0].slice(cut + 1))?.net;
    if (f && schematic.symbols[f.symbol_id]) return { kind: "part", symbolId: f.symbol_id, ...(net ? { net } : {}) };
  }
  if (sel.nets.length === 1) return { kind: "net", name: sel.nets[0] };
  if (ctx.net?.name) return { kind: "net", name: ctx.net.name };
  const copper = [...sel.tracks.map((id) => pcb.tracks[id]?.net), ...sel.vias.map((id) => pcb.vias[id]?.net), ...sel.zones.map((id) => pcb.zones[id]?.net)];
  const nets = new Set(copper.filter((n): n is string => !!n));
  return nets.size === 1 && sel.footprints.length === 0 ? { kind: "net", name: [...nets][0] } : null;
}

/** Footprints of a symbol: normally one, none before Update PCB, several only in a damaged project. */
export const footprintsOf = (s: Snapshot, symbolId: Id): Id[] =>
  Object.values(s.project.pcb.footprints)
    .filter((f) => f.symbol_id === symbolId)
    .map((f) => f.id);

/** The PCB objects of a target: every footprint of the part, or the net's copper and its pads' footprints. */
export const pcbIdsOf = (s: Snapshot, t: ProbeTarget): Id[] => (t.kind === "part" ? footprintsOf(s, t.symbolId) : pcbObjects(s, t));

/** The box to zoom the PCB to, or null when the target has nothing on the board. */
export function pcbPlace(s: Snapshot, t: ProbeTarget): Bounds | null {
  const ids = pcbIdsOf(s, t);
  return ids.length ? focusBounds(s, ids, null) : null;
}

export const probeName = (s: Snapshot, t: ProbeTarget): string => (t.kind === "net" ? `Net ${t.name}` : (s.project.schematic.symbols[t.symbolId]?.refdes ?? t.symbolId));

/** Whether "Show on PCB" can run for this target, or why not. */
export function onPcb(s: Snapshot, t: ProbeTarget | null): true | string {
  if (!t) return "Select one part, wire, pin or net label first";
  if (pcbIdsOf(s, t).length) return true;
  return t.kind === "part" ? `${probeName(s, t)} has no footprint on the PCB (run Update PCB first)` : `${probeName(s, t)} is not on the PCB (run Update PCB first)`;
}

/** A pin of the engine netlist ("U3.7") with where it is. */
export interface PinPlace {
  symbolId: Id;
  sheetId: Id;
  refdes: string;
  pin: string;
  /** Pin name, or null when it says nothing ("~", empty, or the number again). */
  name: string | null;
}

/**
 * The placed pins an engine pin reference names. The netlist names pins by designator, so two parts
 * with one designator (not annotated yet) both answer to it: every match is returned.
 */
export function pinPlaces(s: Snapshot, refs: readonly string[]): PinPlace[] {
  const byRef = new Map<string, Snapshot["geometry"]["symbols"]>();
  for (const g of s.geometry.symbols) byRef.set(g.refdes, [...(byRef.get(g.refdes) ?? []), g]);
  return refs.flatMap((ref) => {
    const dot = ref.lastIndexOf(".");
    const pin = ref.slice(dot + 1);
    return (byRef.get(ref.slice(0, dot)) ?? []).flatMap((g) => {
      const p = g.pins.find((q) => q.number === pin);
      return p ? [{ symbolId: g.id, sheetId: g.sheet_id, refdes: g.refdes, pin, name: p.name && p.name !== "~" && p.name !== pin ? p.name : null }] : [];
    });
  });
}
