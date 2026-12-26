// What the inspector says about a schematic pick beyond its editable fields: a part's ratings and
// pin table, one pin, and a net. Read from the project library, the engine's netlist and the
// PCB's net model (pcbNet.ts); a value the project does not hold is left out, never made up.
import type { NetHighlight, NetRow } from "../tools/schematic/nets";
import { lengthText, netInfo, routedText, type Airwires } from "../pcbNet";
import type { Id, Snapshot } from "../types";
import { mm } from "../viewport";
import { pinPlaces, type PinPlace } from "./crossProbe";
import { defOf, type PropField, type PropModel } from "./inspectorModel";
import { sheetsInOrder } from "./sheets";

export interface PinRow {
  number: string;
  name: string;
  /** Electrical type of the library pin ("power in"), or empty when the library gives none. */
  type: string;
  /** Net name when the pin is on a net with anything else on it. */
  net: string | null;
  /** What the net column says without a net. */
  note: string;
}

const byNumber = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true });
const words = (s: string) => s.replace(/_/g, " ");

/** Every pin of a part with its type and net. `rows` undefined = the engine netlist is still being read, null = not available. */
export function pinRows(s: Snapshot, symbolId: Id, rows: readonly NetRow[] | null | undefined): PinRow[] {
  const inst = s.project.schematic.symbols[symbolId];
  const g = s.geometry.symbols.find((x) => x.id === symbolId);
  if (!inst || !g) return [];
  const def = new Map((s.project.library?.[inst.component_id]?.symbol.pins ?? []).map((p) => [p.number, p]));
  const net = new Map<string, NetRow>();
  for (const r of rows ?? []) for (const p of r.pins) if (p.startsWith(`${g.refdes}.`)) net.set(p.slice(g.refdes.length + 1), r);
  const marked = new Set(Object.values(s.project.schematic.no_connects).filter((n) => n.symbol_id === symbolId).map((n) => n.pin));
  return g.pins
    .map((p): PinRow => {
      const r = net.get(p.number);
      // The engine gives a lone, unlabelled pin a net of its own; to the reader it is unconnected.
      const joined = r && (r.pins.length > 1 || r.label_names.length > 0) ? r.name : null;
      const type = def.get(p.number)?.electrical_type;
      return {
        number: p.number,
        name: p.name === "~" ? "" : p.name,
        type: type ? words(type) : "",
        net: joined,
        note: joined ? "" : marked.has(p.number) ? "no connect" : rows ? "not connected" : rows === null ? "unknown (engine netlist unavailable)" : "…",
      };
    })
    .sort((a, b) => byNumber(a.number, b.number));
}

/** Read-only rows about the library part: name, category, datasheet and its ratings with their source. */
export function specFields(s: Snapshot, symbolId: Id): PropField[] {
  const inst = s.project.schematic.symbols[symbolId];
  const def = inst && defOf(s, inst.component_id);
  if (!def) return [];
  const text = (id: string, label: string, value: string | null | undefined): PropField[] => (value ? [{ id, label, value }] : []);
  return [
    ...text("part-name", "Part", def.name),
    ...text("category", "Category", def.category),
    ...text("tolerance", "Value tolerance", inst.tolerance_pct === undefined ? null : `${inst.tolerance_pct} %`),
    ...(def.ratings ?? []).map((r, i): PropField => ({ id: `rating-${i}`, label: words(r.name), value: `${r.value} ${r.unit}${r.verified ? "" : " (not verified)"}` })),
    ...text("datasheet", "Datasheet", def.datasheet),
  ];
}

/** Rows for one selected pin. */
export function pinModel(s: Snapshot, symbolId: Id, pin: string, rows: readonly NetRow[] | null | undefined): PropModel | null {
  const inst = s.project.schematic.symbols[symbolId];
  const row = pinRows(s, symbolId, rows).find((p) => p.number === pin);
  if (!inst || !row) return null;
  return {
    title: `Pin ${inst.refdes}.${pin}`,
    fields: [
      { id: "pin-number", label: "Pin number", value: row.number },
      { id: "pin-name", label: "Pin name", value: row.name || "unnamed" },
      { id: "pin-type", label: "Electrical type", value: row.type || "not given by the library" },
      { id: "pin-net", label: "Net", value: row.net ?? row.note },
      { id: "pin-part", label: "Component", value: `${inst.refdes} ${inst.value}`.trim() },
    ],
  };
}

export interface NetDetails {
  name: string;
  fields: PropField[];
  pins: PinPlace[];
}

/** A net: its sheets, pins, declared class / voltage / current, and what the PCB says about it. */
export function netDetails(s: Snapshot, h: NetHighlight, airwires: Airwires | null): NetDetails {
  const sch = s.project.schematic;
  const pins = pinPlaces(s, h.pins).sort((a, b) => byNumber(a.refdes, b.refdes) || byNumber(a.pin, b.pin));
  const on = new Set(pins.map((p) => p.sheetId));
  const seedSheet = sch.wires[h.seed]?.sheet_id ?? sch.labels[h.seed]?.sheet_id;
  if (seedSheet) on.add(seedSheet);
  // A label alone does not prove the net: two sheets may use one local name.
  for (const l of Object.values(sch.labels)) if (h.labelNames.includes(l.name) && l.scope !== "local") on.add(l.sheet_id);
  const fields: PropField[] = [
    { id: "net-name", label: "Net name", value: h.name ?? "unnamed" },
    { id: "net-sheets", label: "Sheets", value: sheetsInOrder(sch).filter((x) => on.has(x.id)).map((x) => x.name).join(", ") || "none" },
  ];
  const c = s.project.constraints;
  if (h.name !== null) {
    const name = h.name;
    const cls = c?.net_classes?.find((k) => k.nets.includes(name)) ?? c?.default_class;
    if (cls) fields.push({ id: "net-class", label: "Net class", value: `${cls.name} (${mm(cls.track_width)} mm track, ${mm(cls.clearance)} mm clearance)` });
    const v = c?.net_voltages_v?.[name];
    if (v !== undefined) fields.push({ id: "net-voltage", label: "Declared voltage", value: `${v} V` });
    const a = c?.net_currents_a?.[name];
    if (a !== undefined) fields.push({ id: "net-current", label: "Declared current", value: `${a} A` });
    const pcb = netInfo(s, name, airwires);
    if (pcb) fields.push({ id: "net-length", label: "Routed length", value: `${lengthText(pcb.lengthNm)} (tracks only)` });
    fields.push({ id: "net-status", label: "On the PCB", value: pcb ? routedText(pcb) : "not on the PCB yet" });
  }
  return { name: h.name ?? "unnamed", fields, pins };
}
