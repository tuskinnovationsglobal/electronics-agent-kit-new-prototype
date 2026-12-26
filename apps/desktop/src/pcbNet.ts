// What the PCB knows about one net: routed length, copper, layers, connected pads and open
// connections. Pure and derived from the snapshot plus the engine's airwires (`connectivity` IPC);
// nothing here is stored and nothing decides connectivity itself.
import { layerKey, layerName, stackLayers, viaLayers } from "./layers";
import { validSweep } from "./render/pcbObjects";
import type { Id, Point, Snapshot, Track } from "./types";
import { boundsOf, mm, toView, type Bounds } from "./viewport";

/** Unrouted connections of the engine's connectivity report: [net, from, to]. */
export type Airwires = [string, Point, Point][];

export interface NetPad {
  footprintId: Id;
  refdes: string;
  pad: string;
}
export interface NetInfo {
  name: string;
  /** Sum of the track segment lengths in nm, arcs along the arc. Via height is not counted. */
  lengthNm: number;
  tracks: number;
  vias: number;
  zones: number;
  /** Names of the copper layers that carry a track or zone of the net, top first. */
  layers: string[];
  pads: NetPad[];
  /** Open connections (airwires); null while the engine's connectivity is not known. */
  open: number | null;
  netClass: string | null;
  currentA: number | null;
  voltageV: number | null;
}

/** Length of one track in nm: the arc length of an arc track, else the distance of its ends. */
export function trackLengthNm(t: Pick<Track, "a" | "b" | "arc_deg">): number {
  const chord = Math.hypot(t.b.x - t.a.x, t.b.y - t.a.y);
  if (!validSweep(t.arc_deg) || chord === 0) return chord;
  const sweep = (Math.abs(t.arc_deg) * Math.PI) / 180;
  return (chord / 2 / Math.sin(sweep / 2)) * sweep;
}

const byText = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true });

/** Everything about net `name`, or null when nothing on the board belongs to it. */
export function netInfo(s: Snapshot, name: string, airwires: Airwires | null | undefined): NetInfo | null {
  const { pcb, constraints } = s.project;
  const tracks = Object.values(pcb.tracks).filter((t) => t.net === name);
  const vias = Object.values(pcb.vias).filter((v) => v.net === name);
  const zones = Object.values(pcb.zones).filter((z) => z.net === name);
  const pads = new Map<string, NetPad>();
  for (const f of s.geometry.footprints) for (const p of f.pads) if (p.net === name) pads.set(`${f.id}:${p.number}`, { footprintId: f.id, refdes: f.refdes, pad: p.number });
  if (!tracks.length && !vias.length && !zones.length && !pads.size) return null;
  const used = new Set([...tracks, ...zones].map((o) => layerKey(o.layer)));
  const cls = constraints?.net_classes?.find((c) => c.nets.includes(name)) ?? constraints?.default_class;
  return {
    name,
    lengthNm: tracks.reduce((sum, t) => sum + trackLengthNm(t), 0),
    tracks: tracks.length,
    vias: vias.length,
    zones: zones.length,
    layers: stackLayers(pcb.board.stackup)
      .map((l) => l.layer)
      .filter((l) => used.has(layerKey(l)))
      .map(layerName),
    pads: [...pads.values()].sort((a, b) => byText(a.refdes, b.refdes) || byText(a.pad, b.pad)),
    open: airwires ? airwires.filter(([n]) => n === name).length : null,
    netClass: cls?.name ?? null,
    currentA: constraints?.net_currents_a?.[name] ?? null,
    voltageV: constraints?.net_voltages_v?.[name] ?? null,
  };
}

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
export const lengthText = (nm: number) => `${mm(nm).toFixed(2)} mm`;

/** Routed state in words; says so when the engine's connectivity is not known yet. */
export function routedText(n: NetInfo): string {
  if (n.open === null) return "not known yet: the connectivity of this revision is being computed";
  if (n.open > 0) return `unrouted: ${count(n.open, "open connection")}`;
  return n.pads.length < 2 ? "nothing to route: fewer than two pads" : "routed: no open connection";
}

/** One line for the status bar. */
export function netShort(n: NetInfo): string {
  const open = n.open === null ? "" : n.open > 0 ? ` · ${n.open} open` : n.pads.length < 2 ? "" : " · routed";
  return `Net ${n.name} · ${lengthText(n.lengthNm)} · ${n.layers.join(", ") || "no copper layer"} · ${count(n.pads.length, "pad")}${open}`;
}

const MIN_SPAN_MM = 8;
/** View box of points, never closer than a few millimetres. */
function span(pts: [number, number][]): Bounds | null {
  const b = boundsOf(pts);
  if (!b) return null;
  const px = Math.max(0, (MIN_SPAN_MM - (b.maxX - b.minX)) / 2);
  const py = Math.max(0, (MIN_SPAN_MM - (b.maxY - b.minY)) / 2);
  return { minX: b.minX - px, minY: b.minY - py, maxX: b.maxX + px, maxY: b.maxY + py };
}

/** View box of a net: its pads, tracks and vias; its zones only when it has nothing else. */
export function netBounds(s: Snapshot, name: string): Bounds | null {
  const { pcb } = s.project;
  const pts: Point[] = s.geometry.footprints.flatMap((f) => f.pads.filter((p) => p.net === name).map((p) => p.position));
  for (const t of Object.values(pcb.tracks)) if (t.net === name) pts.push(t.a, t.b);
  for (const v of Object.values(pcb.vias)) if (v.net === name) pts.push(v.position);
  if (!pts.length) for (const z of Object.values(pcb.zones)) if (z.net === name) pts.push(...z.outline);
  return span(pts.map(toView));
}

/** View box around one pad. */
export function padBounds(s: Snapshot, footprintId: Id, pad: string): Bounds | null {
  const at = s.geometry.footprints.find((f) => f.id === footprintId)?.pads.filter((p) => p.number === pad) ?? [];
  return span(at.map((p) => toView(p.position)));
}

/** Names of the copper layers a via joins, top first. */
export function viaLayerNames(s: Snapshot, v: { from?: Parameters<typeof layerName>[0]; to?: Parameters<typeof layerName>[0] }): string[] {
  const order = stackLayers(s.project.pcb.board.stackup).map((l) => l.layer);
  return viaLayers(order, v.from ?? "top", v.to ?? "bottom").map(layerName);
}
