// Pure schematic tool reducers: selection, marquee, and the command lists for moving,
// rotating, deleting and pasting a selection. They only compute typed engine commands; the
// caller submits them as one `Batch` (ADR-0013), so a multi-object edit is one revision and
// one undo step. The engine snapshot stays the only design model.
import type { Bus, BusEntry, Command, FieldPlacement, FlipAxis, Graphic, Id, LabelOrientation, NetScope, Point, PowerStyle, Rotation, SchematicGroup, SheetGraphic, Snapshot, SymbolField, SymbolGeom, SymbolInstance } from "../../types";
import { dragCommands, type DragPart } from "./orthoDrag";
import { onSegment } from "./placeTools";

/** "drawn" is a bus, a bus entry or a sheet drawing (line, shape, text). */
export type Kind = "symbol" | "wire" | "label" | "drawn";
export interface Selection {
  symbols: Id[];
  wires: Id[];
  labels: Id[];
  /** Buses, bus entries and sheet drawings; absent = none. */
  drawn?: Id[];
}
export const EMPTY: Selection = { symbols: [], wires: [], labels: [] };

const listOf = (k: Kind): keyof Selection => (k === "symbol" ? "symbols" : k === "wire" ? "wires" : k === "label" ? "labels" : "drawn");
const drawnOf = (s: Selection): Id[] => s.drawn ?? [];
/** `drawn` only when there is any, so a selection without drawings keeps its three lists. */
const withDrawn = (s: Selection, drawn: Id[]): Selection => (drawn.length ? { ...s, drawn } : s);

export const count = (s: Selection) => s.symbols.length + s.wires.length + s.labels.length + drawnOf(s).length;
export const isEmpty = (s: Selection) => count(s) === 0;
export const has = (s: Selection, k: Kind, id: Id) => (s[listOf(k)] ?? []).includes(id);

/** How a click combines with the current selection: plain replaces, Shift adds, Ctrl/Cmd toggles. */
export type PickMode = "replace" | "add" | "toggle";
export const pickMode = (e: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }): PickMode =>
  e.ctrlKey || e.metaKey ? "toggle" : e.shiftKey ? "add" : "replace";

/** Click selects exactly one object; Shift adds it to the selection; Ctrl/Cmd toggles it. */
export function pick(s: Selection, k: Kind, id: Id, mode: PickMode): Selection {
  if (mode === "replace") return { ...EMPTY, [listOf(k)]: [id] };
  const l = s[listOf(k)] ?? [];
  if (l.includes(id)) return mode === "add" ? s : { ...s, [listOf(k)]: l.filter((x) => x !== id) };
  return { ...s, [listOf(k)]: [...l, id] };
}

/** Union of two selections (shift-marquee adds to the selection). */
export function union(a: Selection, b: Selection): Selection {
  const u = (x: Id[], y: Id[]) => [...x, ...y.filter((i) => !x.includes(i))];
  return withDrawn({ symbols: u(a.symbols, b.symbols), wires: u(a.wires, b.wires), labels: u(a.labels, b.labels) }, u(drawnOf(a), drawnOf(b)));
}

/** Drop ids that no longer exist (after undo, delete, or a change by another actor). */
export function prune(s: Selection, snap: Snapshot): Selection {
  const { symbols, wires, labels } = snap.project.schematic;
  const next = withDrawn(
    {
      symbols: s.symbols.filter((i) => i in symbols),
      wires: s.wires.filter((i) => i in wires),
      labels: s.labels.filter((i) => i in labels),
    },
    drawnOf(s).filter((i) => isDrawn(snap, i)),
  );
  return count(next) === count(s) ? s : next;
}

export interface Rect {
  min: Point;
  max: Point;
}
export const rectOf = (a: Point, b: Point): Rect => ({
  min: { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y) },
  max: { x: Math.max(a.x, b.x), y: Math.max(a.y, b.y) },
});
const inside = (r: Rect, p: Point) => p.x >= r.min.x && p.x <= r.max.x && p.y >= r.min.y && p.y <= r.max.y;

const sheetWires = (snap: Snapshot, sheet: Id) => Object.values(snap.project.schematic.wires).filter((w) => w.sheet_id === sheet);
const sheetLabels = (snap: Snapshot, sheet: Id) => Object.values(snap.project.schematic.labels).filter((l) => l.sheet_id === sheet);
const sheetSymbols = (snap: Snapshot, sheet: Id) => snap.geometry.symbols.filter((s) => s.sheet_id === sheet);
/** Buses, bus entries and sheet drawings of the project (older snapshots may leave them out). */
function drawnStores(snap: Snapshot): { buses: Record<Id, Bus>; entries: Record<Id, BusEntry>; graphics: Record<Id, SheetGraphic> } {
  const sch = snap.project.schematic;
  return { buses: sch.buses ?? {}, entries: sch.bus_entries ?? {}, graphics: sch.graphics ?? {} };
}
const sheetBuses = (snap: Snapshot, sheet: Id) => Object.values(drawnStores(snap).buses).filter((b) => b.sheet_id === sheet);
const sheetEntries = (snap: Snapshot, sheet: Id) => Object.values(drawnStores(snap).entries).filter((e) => e.sheet_id === sheet);
const sheetGraphics = (snap: Snapshot, sheet: Id) => Object.values(drawnStores(snap).graphics).filter((g) => g.sheet_id === sheet);
const isDrawn = (snap: Snapshot, id: Id): boolean => {
  const { buses, entries, graphics } = drawnStores(snap);
  return id in buses || id in entries || id in graphics;
};

/** Points that bound a sheet drawing (a text counts by its anchor). */
function graphicPoints(g: Graphic): Point[] {
  switch (g.kind) {
    case "line":
      return [g.a, g.b];
    case "polyline":
    case "polygon":
      return g.points;
    case "arc":
    case "circle":
      return [
        { x: g.center.x - g.radius, y: g.center.y - g.radius },
        { x: g.center.x + g.radius, y: g.center.y + g.radius },
      ];
    case "rectangle":
      return [g.min, g.max];
    case "text":
      return [g.position];
  }
}

/** The drawing moved by `d`. */
function shifted(g: Graphic, d: Point): Graphic {
  switch (g.kind) {
    case "line":
      return { ...g, a: add(g.a, d), b: add(g.b, d) };
    case "polyline":
    case "polygon":
      return { ...g, points: g.points.map((p) => add(p, d)) };
    case "arc":
    case "circle":
      return { ...g, center: add(g.center, d) };
    case "rectangle":
      return { ...g, min: add(g.min, d), max: add(g.max, d) };
    case "text":
      return { ...g, position: add(g.position, d) };
  }
}

/** Objects entirely inside the marquee: symbol bodies and pins, both wire ends, label anchors, buses and drawings. */
export function marquee(snap: Snapshot, sheet: Id, r: Rect): Selection {
  const symInside = (s: SymbolGeom) =>
    inside(r, { x: s.position.x - s.half_w, y: s.position.y - s.half_h }) &&
    inside(r, { x: s.position.x + s.half_w, y: s.position.y + s.half_h }) &&
    s.pins.every((p) => inside(r, p.position));
  return withDrawn(
    {
      symbols: sheetSymbols(snap, sheet).filter(symInside).map((s) => s.id),
      wires: sheetWires(snap, sheet).filter((w) => inside(r, w.a) && inside(r, w.b)).map((w) => w.id),
      labels: sheetLabels(snap, sheet).filter((l) => inside(r, l.position)).map((l) => l.id),
    },
    [
      ...sheetBuses(snap, sheet).filter((b) => b.points.every((p) => inside(r, p))),
      ...sheetEntries(snap, sheet).filter((e) => inside(r, e.bus_point) && inside(r, e.wire_point)),
      ...sheetGraphics(snap, sheet).filter((g) => graphicPoints(g.graphic).every((p) => inside(r, p))),
    ].map((o) => o.id),
  );
}

const add = (p: Point, d: Point): Point => ({ x: p.x + d.x, y: p.y + d.y });
const same = (a: Point, b: Point) => a.x === b.x && a.y === b.y;

/** Where the parts of a drag go; `quarter` when the maps turn their bodies a quarter. */
type Maps = Map<Id, (p: Point) => Point>;
const shiftBy = (d: Point) => (p: Point): Point => add(p, d);

/**
 * Wire and label commands for parts that move by their maps and, for a drag, whole wires and
 * labels: wires stay horizontal and vertical and stay joined (see orthoDrag.ts).
 */
function follow(snap: Snapshot, sheet: Id, maps: Maps, o: { quarter?: boolean; wires?: Id[]; labels?: Id[]; delta?: Point } = {}): Command[] {
  const parts: DragPart[] = [
    ...sheetSymbols(snap, sheet).map((g) => ({
      center: g.position,
      half_w: g.half_w,
      half_h: g.half_h,
      pins: g.pins.map((p) => p.position),
      map: maps.get(g.id),
      quarter: !!o.quarter && maps.has(g.id),
    })),
    ...sheetEntries(snap, sheet).map((e) => ({ center: e.wire_point, half_w: 0, half_h: 0, pins: [e.wire_point], map: maps.get(e.id) })),
  ];
  return dragCommands({
    sheet,
    wires: sheetWires(snap, sheet),
    labels: sheetLabels(snap, sheet),
    parts,
    selWires: new Set(o.wires),
    selLabels: new Set(o.labels),
    delta: o.delta ?? { x: 0, y: 0 },
  });
}

/** A bus entry moved on its own keeps its foot on the bus: the largest part of `d` that does. */
function alongBus(bus: Bus | undefined, foot: Point, d: Point): Point {
  const onBus = (p: Point) => !!bus && bus.points.some((q, i) => i > 0 && onSegment(p, bus.points[i - 1], q));
  const tries: Point[] = [d, { x: d.x, y: 0 }, { x: 0, y: d.y }];
  return tries.find((t) => onBus(add(foot, t))) ?? { x: 0, y: 0 };
}

/**
 * Commands that move the selection by `delta`. Attached wires follow and stay orthogonal, labels
 * follow their pin or wire, and a moved bus takes its entries (and the wires on them) along.
 */
export function moveCommands(snap: Snapshot, sheet: Id, sel: Selection, delta: Point): Command[] {
  if ((delta.x === 0 && delta.y === 0) || isEmpty(sel)) return [];
  const { symbols } = snap.project.schematic;
  const drawn = new Set(drawnOf(sel));
  const maps: Maps = new Map(sel.symbols.map((id) => [id, shiftBy(delta)]));
  const buses = sheetBuses(snap, sheet).filter((b) => drawn.has(b.id));
  const entries = sheetEntries(snap, sheet).flatMap((e) => {
    const whole = buses.some((b) => b.id === e.bus_id);
    if (!whole && !drawn.has(e.id)) return [];
    const by = whole ? delta : alongBus(snap.project.schematic.buses?.[e.bus_id], e.bus_point, delta);
    return by.x === 0 && by.y === 0 ? [] : [{ e, by }];
  });
  for (const { e, by } of entries) maps.set(e.id, shiftBy(by));
  const out = follow(snap, sheet, maps, { wires: sel.wires, labels: sel.labels, delta });
  for (const b of buses) out.push({ type: "MoveBus", bus_id: b.id, points: b.points.map((p) => add(p, delta)) });
  for (const { e, by } of entries) out.push({ type: "MoveBusEntry", entry_id: e.id, bus_point: add(e.bus_point, by), wire_point: add(e.wire_point, by) });
  for (const g of sheetGraphics(snap, sheet)) if (drawn.has(g.id)) out.push({ type: "MoveSheetGraphic", graphic_id: g.id, by: delta });
  for (const id of sel.symbols) {
    const s = symbols[id];
    if (s) out.push({ type: "MoveSymbol", symbol_id: id, position: add(s.position, delta) });
  }
  return out;
}

/**
 * Move symbols to new origins, each by its own delta (Inspector X/Y on several parts), dragging
 * attached wires and pin labels like `moveCommands`; for one symbol it is `moveCommands` with the
 * delta to its target. Wire edits come first, the moves last.
 */
export function moveSymbolsTo(snap: Snapshot, targets: { id: Id; position: Point }[]): Command[] {
  const { symbols } = snap.project.schematic;
  const moves = targets.flatMap((t) => {
    const s = symbols[t.id];
    return s && !same(s.position, t.position) ? [{ id: t.id, sheet: s.sheet_id, delta: { x: t.position.x - s.position.x, y: t.position.y - s.position.y } }] : [];
  });
  const out: Command[] = [];
  for (const sheet of [...new Set(moves.map((m) => m.sheet))]) out.push(...follow(snap, sheet, new Map(moves.filter((m) => m.sheet === sheet).map((m) => [m.id, shiftBy(m.delta)]))));
  for (const m of moves) out.push({ type: "MoveSymbol", symbol_id: m.id, position: add(symbols[m.id].position, m.delta) });
  return out;
}

const ORDER: Rotation[] = ["R0", "R90", "R180", "R270"];
/** A quarter turn counter-clockwise about `about` (EAK-IR's R90). */
const quarter = (p: Point, about: Point): Point => ({ x: about.x - (p.y - about.y), y: about.y + (p.x - about.x) });

/** Rotate each selected symbol a quarter turn about its origin; attached wires and labels follow. */
export function rotateCommands(snap: Snapshot, sheet: Id, sel: Selection): Command[] {
  const { symbols } = snap.project.schematic;
  const maps: Maps = new Map();
  const out: Command[] = [];
  for (const g of sheetSymbols(snap, sheet).filter((g) => sel.symbols.includes(g.id))) {
    maps.set(g.id, (p) => quarter(p, g.position));
    const s = symbols[g.id];
    if (s) out.push({ type: "RotateSymbol", symbol_id: s.id, rotation: ORDER[(ORDER.indexOf(s.rotation) + 1) % 4] });
  }
  return out.length ? [...follow(snap, sheet, maps, { quarter: true }), ...out] : [];
}

/** Mirror point `p` about the vertical (horizontal flip) or horizontal axis through `about`. */
const mirror = (p: Point, about: Point, axis: FlipAxis): Point =>
  axis === "horizontal" ? { x: 2 * about.x - p.x, y: p.y } : { x: p.x, y: 2 * about.y - p.y };

/**
 * Flip each selected symbol about its own origin (`FlipSymbol`, ADR-0016); attached wires and pin
 * labels follow to the mirrored pins. Wire edits come first, the flips last.
 */
export function flipCommands(snap: Snapshot, sheet: Id, sel: Selection, axis: FlipAxis): Command[] {
  const maps: Maps = new Map();
  const out: Command[] = [];
  for (const g of sheetSymbols(snap, sheet).filter((g) => sel.symbols.includes(g.id))) {
    maps.set(g.id, (p) => mirror(p, g.position, axis));
    out.push({ type: "FlipSymbol", symbol_id: g.id, axis });
  }
  return out.length ? [...follow(snap, sheet, maps), ...out] : [];
}

/**
 * Drag a reference designator, value or other field text of a placed part by `delta`:
 * `SetFieldPlacement` with the middle of the text relative to the part's origin (ADR-0084).
 */
export function moveFieldCommand(s: SymbolInstance, text: { field: SymbolField; middle: Point; upright: boolean }, delta: Point): Command | null {
  if (delta.x === 0 && delta.y === 0) return null;
  const at = add(text.middle, delta);
  const placement: FieldPlacement = { offset: { x: at.x - s.position.x, y: at.y - s.position.y }, ...(text.upright ? { rotation: "R90" as const } : {}) };
  return { type: "SetFieldPlacement", symbol_id: s.id, field: text.field, placement };
}

/** Delete everything selected. A selected bus takes its entries with it. */
export function deleteCommands(snap: Snapshot, sel: Selection): Command[] {
  const { buses, entries, graphics } = drawnStores(snap);
  const drawn = drawnOf(sel);
  return [
    ...drawn.filter((id) => id in graphics).map((id): Command => ({ type: "DeleteSheetGraphic", graphic_id: id })),
    ...drawn.filter((id) => id in entries && !drawn.includes(entries[id].bus_id)).map((id): Command => ({ type: "DeleteBusEntry", entry_id: id })),
    ...drawn.filter((id) => id in buses).map((id): Command => ({ type: "DeleteBus", bus_id: id })),
    ...sel.labels.map((id): Command => ({ type: "DeleteNetLabel", label_id: id })),
    ...sel.wires.map((id): Command => ({ type: "DeleteWire", wire_id: id })),
    ...sel.symbols.map((id): Command => ({ type: "DeleteSymbol", symbol_id: id })),
  ];
}

/** Clipboard: what the selection is, by value, so it can be pasted after the originals change. */
export interface Clip {
  /** With `mirror` and the pins marked no-connect, so a pasted part has its pins where the copied wires end. */
  symbols: { component_id: string; position: Point; rotation: Rotation; value: string; mirror?: true; no_connects?: string[] }[];
  wires: { a: Point; b: Point }[];
  /** Labels keep their scope, power style and text direction, so a paste on another sheet joins the same nets by label only. */
  labels: { name: string; kind: "net" | "power"; position: Point; scope?: NetScope; power_style?: PowerStyle; orientation?: LabelOrientation }[];
  /** Buses with their entries, each as its bus point and wire point. */
  buses?: { name: string; points: Point[]; entries: [Point, Point][] }[];
  graphics?: Graphic[];
}

export function copy(snap: Snapshot, sel: Selection): Clip | null {
  const { symbols, wires, labels, no_connects } = snap.project.schematic;
  const { buses, entries, graphics } = drawnStores(snap);
  const drawn = drawnOf(sel);
  const busClips = drawn.flatMap((id) => {
    const b = buses[id];
    if (!b) return [];
    const on = Object.values(entries).filter((e) => e.bus_id === id);
    return [{ name: b.name, points: b.points, entries: on.map((e): [Point, Point] => [e.bus_point, e.wire_point]) }];
  });
  const drawings = drawn.flatMap((id) => (graphics[id] ? [graphics[id].graphic] : []));
  const clip: Clip = {
    symbols: sel.symbols.flatMap((id) => {
      const s = symbols[id];
      if (!s) return [];
      const marked = Object.values(no_connects)
        .filter((n) => n.symbol_id === id)
        .map((n) => n.pin)
        .sort();
      return [{ component_id: s.component_id, position: s.position, rotation: s.rotation, value: s.tolerance_pct ? `${s.value} ${s.tolerance_pct}%` : s.value, ...(s.mirror ? { mirror: true as const } : {}), ...(marked.length ? { no_connects: marked } : {}) }];
    }),
    wires: sel.wires.flatMap((id) => (wires[id] ? [{ a: wires[id].a, b: wires[id].b }] : [])),
    labels: sel.labels.flatMap((id) => {
      const l = labels[id];
      return l
        ? [
            {
              name: l.name,
              kind: l.kind,
              position: l.position,
              ...(l.scope ? { scope: l.scope } : {}),
              ...(l.power_style ? { power_style: l.power_style } : {}),
              ...(l.orientation ? { orientation: l.orientation } : {}),
            },
          ]
        : [];
    }),
    ...(busClips.length ? { buses: busClips } : {}),
    ...(drawings.length ? { graphics: drawings } : {}),
  };
  return clip.symbols.length + clip.wires.length + clip.labels.length + busClips.length + drawings.length ? clip : null;
}

/** Paste a clip onto `sheet`, offset by `delta`. New symbols get fresh reference designators. */
export function pasteCommands(clip: Clip, sheet: Id, delta: Point): Command[] {
  return [
    ...clip.symbols.map(
      (s): Command => ({
        type: "PlaceSymbol",
        sheet_id: sheet,
        component_id: s.component_id,
        position: add(s.position, delta),
        rotation: s.rotation,
        refdes: null,
        value: s.value,
        ...(s.mirror ? { mirror: true } : {}),
        ...(s.no_connects ? { no_connects: s.no_connects } : {}),
      }),
    ),
    ...(clip.buses ?? []).map(
      (b): Command => ({
        type: "AddBus",
        sheet_id: sheet,
        name: b.name,
        points: b.points.map((p) => add(p, delta)),
        ...(b.entries.length ? { entries: b.entries.map(([p, q]): [Point, Point] => [add(p, delta), add(q, delta)]) } : {}),
      }),
    ),
    ...clip.wires.map((w): Command => ({ type: "AddWire", sheet_id: sheet, a: add(w.a, delta), b: add(w.b, delta) })),
    ...clip.labels.map(
      (l): Command => ({
        type: "AddNetLabel",
        sheet_id: sheet,
        name: l.name,
        kind: l.kind,
        position: add(l.position, delta),
        ...(l.scope ? { scope: l.scope } : {}),
        ...(l.power_style ? { power_style: l.power_style } : {}),
        ...(l.orientation ? { orientation: l.orientation } : {}),
      }),
    ),
    ...(clip.graphics ?? []).map((g): Command => ({ type: "AddSheetGraphic", sheet_id: sheet, graphic: shifted(g, delta) })),
  ];
}

/** One engine command for a list: the single command itself, or an atomic `Batch`. */
export function asBatch(commands: Command[], label: string): Command | null {
  if (!commands.length) return null;
  return commands.length === 1 ? commands[0] : { type: "Batch", commands, label };
}

/**
 * Where a paste lands: the clip's top-left anchor moves to the cursor (snapped to the grid);
 * without a cursor position it is offset by four grid steps so it never covers the original.
 */
export function pasteOffset(clip: Clip, at: Point | null, grid: number): Point {
  const pts = [
    ...clip.symbols.map((s) => s.position),
    ...clip.wires.flatMap((w) => [w.a, w.b]),
    ...clip.labels.map((l) => l.position),
    ...(clip.buses ?? []).flatMap((b) => b.points),
    ...(clip.graphics ?? []).flatMap(graphicPoints),
  ];
  if (!at || !pts.length) return { x: 4 * grid, y: 4 * grid };
  const anchor = { x: Math.min(...pts.map((p) => p.x)), y: Math.min(...pts.map((p) => p.y)) };
  const d = { x: Math.round((at.x - anchor.x) / grid) * grid, y: Math.round((at.y - anchor.y) / grid) * grid };
  return d.x === 0 && d.y === 0 ? { x: 4 * grid, y: 4 * grid } : d;
}

// ---- Slice B3: arrange (align, distribute), array, find similar, selection filter ----------

/**
 * Move several symbols, each by its own delta, in one command list: attached wire ends and pin
 * labels follow (rubber-banding), wire edits first, the symbol moves last.
 */
export function moveEachCommands(snap: Snapshot, sheet: Id, deltas: Map<Id, Point>): Command[] {
  const { symbols } = snap.project.schematic;
  const moves = [...deltas].filter(([, d]) => d.x !== 0 || d.y !== 0);
  const out = follow(snap, sheet, new Map(moves.map(([id, d]) => [id, shiftBy(d)])));
  for (const [id, d] of moves) {
    const s = symbols[id];
    if (s) out.push({ type: "MoveSymbol", symbol_id: id, position: add(s.position, d) });
  }
  return out;
}

/** Edge or centre line the selected parts are aligned to (EAK-IR is Y up: "top" is the largest y). */
export type Align = "left" | "right" | "top" | "bottom" | "center-x" | "center-y";

const selectedGeoms = (snap: Snapshot, sheet: Id, sel: Selection) => sheetSymbols(snap, sheet).filter((g) => sel.symbols.includes(g.id));

/**
 * Align the selected parts' bodies to the outermost edge (or the common centre line) of the
 * selection. Needs two or more parts; wires and labels on their pins follow.
 */
export function alignCommands(snap: Snapshot, sheet: Id, sel: Selection, how: Align): Command[] {
  const gs = selectedGeoms(snap, sheet, sel);
  if (gs.length < 2) return [];
  const left = Math.min(...gs.map((g) => g.position.x - g.half_w));
  const right = Math.max(...gs.map((g) => g.position.x + g.half_w));
  const bottom = Math.min(...gs.map((g) => g.position.y - g.half_h));
  const top = Math.max(...gs.map((g) => g.position.y + g.half_h));
  const deltas = new Map<Id, Point>();
  for (const g of gs) {
    const { x, y } = g.position;
    const d =
      how === "left" ? { x: left - (x - g.half_w), y: 0 }
      : how === "right" ? { x: right - (x + g.half_w), y: 0 }
      : how === "bottom" ? { x: 0, y: bottom - (y - g.half_h) }
      : how === "top" ? { x: 0, y: top - (y + g.half_h) }
      : how === "center-x" ? { x: Math.round((left + right) / 2) - x, y: 0 }
      : { x: 0, y: Math.round((bottom + top) / 2) - y };
    deltas.set(g.id, d);
  }
  return moveEachCommands(snap, sheet, deltas);
}

/**
 * Space the selected parts evenly along an axis: the two outermost stay, the others move so
 * their origins are equally spaced between them (whole nanometres). Needs three or more parts.
 */
export function distributeCommands(snap: Snapshot, sheet: Id, sel: Selection, axis: "x" | "y"): Command[] {
  const gs = selectedGeoms(snap, sheet, sel).sort((a, b) => a.position[axis] - b.position[axis] || a.id.localeCompare(b.id));
  if (gs.length < 3) return [];
  const first = gs[0].position[axis];
  const span = gs[gs.length - 1].position[axis] - first;
  const deltas = new Map<Id, Point>();
  gs.forEach((g, i) => {
    const d = Math.round(first + (span * i) / (gs.length - 1)) - g.position[axis];
    deltas.set(g.id, axis === "x" ? { x: d, y: 0 } : { x: 0, y: d });
  });
  return moveEachCommands(snap, sheet, deltas);
}

/** Largest array the editor sends in one Batch. */
export const MAX_ARRAY_COPIES = 400;

/**
 * Paste `cols` x `rows` copies of a clip on a grid of `step` (the original is the cell at 0,0
 * and is not copied again). Each copy gets fresh ids and designators from the engine.
 */
export function arrayCommands(clip: Clip, sheet: Id, cols: number, rows: number, step: Point): Command[] {
  const out: Command[] = [];
  for (let r = 0; r < rows; r++)
    for (let c = 0; c < cols; c++) if (r !== 0 || c !== 0) out.push(...pasteCommands(clip, sheet, { x: c * step.x, y: r * step.y }));
  return out;
}

/**
 * Objects like `id` on the sheet (EasyEDA's "Find similar objects", in EAK terms): parts of the
 * same library component, net labels of the same name and kind, every wire, or every bus / bus entry / drawing.
 */
export function similar(snap: Snapshot, sheet: Id, kind: Kind, id: Id): Selection {
  const { symbols, labels } = snap.project.schematic;
  if (kind === "symbol") {
    const c = symbols[id]?.component_id;
    return { ...EMPTY, symbols: Object.values(symbols).filter((s) => s.sheet_id === sheet && s.component_id === c).map((s) => s.id) };
  }
  if (kind === "label") {
    const l = labels[id];
    return { ...EMPTY, labels: l ? sheetLabels(snap, sheet).filter((x) => x.name === l.name && x.kind === l.kind).map((x) => x.id) : [] };
  }
  if (kind === "drawn") {
    const { buses, entries } = drawnStores(snap);
    const like = id in buses ? sheetBuses(snap, sheet) : id in entries ? sheetEntries(snap, sheet) : sheetGraphics(snap, sheet);
    return { ...EMPTY, drawn: like.map((o) => o.id) };
  }
  return { ...EMPTY, wires: sheetWires(snap, sheet).map((w) => w.id) };
}

/** Which object kinds a click, a box or Select all may pick (the selection filter). */
export type Filter = Record<Exclude<Kind, "drawn">, boolean> & { drawn?: boolean };
export const ALL_KINDS: Filter = { symbol: true, wire: true, label: true, drawn: true };
/** Whether the filter lets a kind be picked (buses and drawings unless switched off). */
export const allows = (f: Filter, k: Kind): boolean => f[k] !== false;

/** Drop the kinds the filter excludes. */
export function filtered(s: Selection, f: Filter): Selection {
  if (f.symbol && f.wire && f.label && f.drawn !== false) return s;
  return withDrawn({ symbols: f.symbol ? s.symbols : [], wires: f.wire ? s.wires : [], labels: f.label ? s.labels : [] }, f.drawn === false ? [] : drawnOf(s));
}

// ---- Groups (ADR-0045) ------------------------------------------------------------------------
// A group is engine state (`Group` / `Ungroup` commands). The editor treats it as one object: a
// click or a box that touches a member selects every member, so move, copy and delete act on the
// whole group through the same commands as any multi-selection.

const groupsOf = (snap: Snapshot): SchematicGroup[] => Object.values(snap.project.schematic.groups ?? {});

/** The group `id` belongs to, if any. */
export const groupOf = (snap: Snapshot, id: Id): SchematicGroup | undefined => groupsOf(snap).find((g) => g.members.includes(id));

const kindOf = (snap: Snapshot, id: Id): Kind | null => {
  const { symbols, wires, labels } = snap.project.schematic;
  return id in symbols ? "symbol" : id in wires ? "wire" : id in labels ? "label" : null;
};
const ids = (s: Selection): Id[] => [...s.symbols, ...s.wires, ...s.labels, ...drawnOf(s)];

/** The existing objects among `members`, as a selection. */
export function selectionOf(snap: Snapshot, members: readonly Id[]): Selection {
  const of = (k: Kind) => members.filter((m) => kindOf(snap, m) === k);
  return { symbols: of("symbol"), wires: of("wire"), labels: of("label") };
}

/** `s` widened to every member of each group it touches. */
export function withGroups(snap: Snapshot, s: Selection): Selection {
  const chosen = new Set(ids(s));
  const touched = groupsOf(snap).filter((g) => g.members.some((m) => chosen.has(m)));
  return touched.reduce((acc, g) => union(acc, selectionOf(snap, g.members)), s);
}

/** A click on a grouped object acts on its whole group: plain and Shift select it, Ctrl/Cmd toggles it. */
export function pickGrouped(snap: Snapshot, s: Selection, k: Kind, id: Id, mode: PickMode): Selection {
  const g = groupOf(snap, id);
  if (!g) return pick(s, k, id, mode);
  const members = selectionOf(snap, g.members);
  if (mode === "replace") return members;
  if (mode === "toggle" && has(s, k, id)) {
    const drop = new Set(ids(members));
    return withDrawn({ symbols: s.symbols.filter((i) => !drop.has(i)), wires: s.wires.filter((i) => !drop.has(i)), labels: s.labels.filter((i) => !drop.has(i)) }, drawnOf(s));
  }
  return union(s, members);
}

/** The groups the selection touches. */
export const groupsIn = (snap: Snapshot, s: Selection): SchematicGroup[] => {
  const chosen = new Set(ids(s));
  return groupsOf(snap).filter((g) => g.members.some((m) => chosen.has(m)));
};

/** `Group` for the selection, or why it cannot be grouped. */
export function groupCommand(snap: Snapshot, s: Selection): Command | string {
  const members = ids(s);
  if (drawnOf(s).length) return "Buses and drawings cannot be grouped: select parts, wires and labels only";
  if (members.length < 2) return "Select two or more objects first";
  const g = groupsIn(snap, s)[0];
  if (g) return `${g.name} is already a group: ungroup it first`;
  return { type: "Group", members, name: null };
}

/** `Ungroup` for every group the selection touches (one `Batch` when there are several). */
export const ungroupCommands = (snap: Snapshot, s: Selection): Command[] => groupsIn(snap, s).map((g): Command => ({ type: "Ungroup", group_id: g.id }));
