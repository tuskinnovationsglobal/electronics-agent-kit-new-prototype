// Hit-testing of the schematic canvas (Select tool). Geometry, not the DOM: the SVG element under
// the pointer depends on drawing order (a symbol's transparent body rectangle lies over the wires
// and pins next to it) and on stroke widths in sheet millimetres (a wire's hit line shrinks to a
// pixel or two on a dense sheet seen whole). Here the tolerance is in screen pixels, small things
// win over the big things around them, and everything under the pointer is returned in order, so a
// repeated click can step through the stack. Pure: run once per press or click, never per move.
import { inBox, segDist } from "../../render/geometry";
import { arcPoints, powerPortShape, powerStyleOf, symbolDrawing } from "../../render/symbolDraw";
import type { Box, Pt } from "../../render/types";
import type { Graphic, Id, SheetText, Snapshot } from "../../types";
import { mm, toView } from "../../viewport";
import type { Kind } from "./selection";

/** One thing under the pointer. A pin is picked on its own; it belongs to `symbol`. */
export type PickItem = { kind: "pin"; symbol: Id; pin: string } | { kind: Kind; id: Id };

/** How far from a wire, pin or label a click still takes it, in screen pixels at any zoom. */
export const PICK_PX = 6;

/** Identity of a pick ("symbolId/pin" for a pin, as the net groups key their pins). */
export const itemKey = (i: PickItem): string => (i.kind === "pin" ? `${i.symbol}/${i.pin}` : i.id);
/** The object a pick selects when pins cannot be selected (Shift/Ctrl clicks, the context menu). */
export const asObject = (i: PickItem): [Kind, Id] => (i.kind === "pin" ? ["symbol", i.symbol] : [i.kind, i.id]);

interface Shape {
  lines: Pt[][];
  boxes: Box[];
}
interface Entry extends Shape {
  item: PickItem;
}
/** What can be picked on one sheet, in view millimetres (Y down). */
export interface PickIndex {
  pins: Entry[];
  /** Wires, net labels, buses and bus entries. */
  nets: Entry[];
  /** Designator, value and other field texts of parts. */
  fields: Entry[];
  bodies: { id: Id; box: Box; area: number; half: number }[];
  drawings: Entry[];
}

/** Box of a text drawn from (x, y): estimated from its length, as the engine's layout does. */
function textBox(x: number, y: number, text: string, size: number, anchor: "start" | "middle" | "end", upright = false): Box {
  const w = Math.max(1, text.length) * size * 0.6;
  const from = anchor === "start" ? 0 : anchor === "end" ? -w : -w / 2;
  const [up, down] = [size * 0.8, size * 0.2];
  return upright ? { minX: x - up, maxX: x + down, minY: y - from - w, maxY: y - from } : { minX: x + from, maxX: x + from + w, minY: y - up, maxY: y + down };
}
const sheetTextBox = (t: SheetText): Box => textBox(t.x, -t.y, t.text, t.size, t.anchor, t.upright);

function graphicShape(g: Graphic): Shape {
  const lines = (...l: Pt[][]): Shape => ({ lines: l, boxes: [] });
  const filled = (l: Pt[], fill: boolean | undefined): Shape => {
    const xs = l.map((p) => p[0]);
    const ys = l.map((p) => p[1]);
    return { lines: [l], boxes: fill ? [{ minX: Math.min(...xs), minY: Math.min(...ys), maxX: Math.max(...xs), maxY: Math.max(...ys) }] : [] };
  };
  switch (g.kind) {
    case "line":
      return lines([toView(g.a), toView(g.b)]);
    case "polyline":
      return lines(g.points.map(toView));
    case "polygon":
      return filled([...g.points, ...g.points.slice(0, 1)].map(toView), g.fill);
    case "arc":
      return lines(arcPoints(g.center, g.radius, g.start_deg, g.end_deg).map(toView));
    case "circle":
      return filled(arcPoints(g.center, g.radius, 0, 360).map(toView), g.fill);
    case "rectangle": {
      const [x1, y1] = toView(g.min);
      const [x2, y2] = toView(g.max);
      return filled([[x1, y1], [x2, y1], [x2, y2], [x1, y2], [x1, y1]], g.fill);
    }
    case "text": {
      const [x, y] = toView(g.position);
      return { lines: [], boxes: [textBox(x, y, g.text, mm(g.size), "start", g.rotation === "R90" || g.rotation === "R270")] };
    }
  }
}

export function buildPickIndex(snap: Snapshot, sheet: Id): PickIndex {
  const sch = snap.project.schematic;
  const ix: PickIndex = { pins: [], nets: [], fields: [], bodies: [], drawings: [] };
  const on = <T extends { sheet_id: Id }>(r: Record<Id, T> | undefined) => Object.values(r ?? {}).filter((o) => o.sheet_id === sheet);
  const symbols = snap.geometry.symbols.filter((s) => s.sheet_id === sheet);
  const here = new Set(symbols.map((s) => s.id));
  const labelText = new Map<Id, SheetText>();
  for (const t of snap.geometry.texts ?? []) {
    if (t.field === null) labelText.set(t.object, t);
    else if (here.has(t.object)) ix.fields.push({ item: { kind: "symbol", id: t.object }, lines: [], boxes: [sheetTextBox(t)] });
  }
  for (const s of symbols) {
    const inst = sch.symbols[s.id];
    const [x, y] = toView(s.position);
    const [hw, hh] = [mm(s.half_w), mm(s.half_h)];
    ix.bodies.push({ id: s.id, box: { minX: x - hw, maxX: x + hw, minY: y - hh, maxY: y + hh }, area: 4 * hw * hh, half: Math.min(hw, hh) });
    const drawing = symbolDrawing(inst ? snap.project.library?.[inst.component_id]?.symbol : undefined, { position: s.position, rotation: inst?.rotation ?? "R0", mirror: inst?.mirror }, s);
    for (const p of drawing.pins) ix.pins.push({ item: { kind: "pin", symbol: s.id, pin: p.number }, lines: [[p.inner, p.at]], boxes: [] });
  }
  for (const w of on(sch.wires)) ix.nets.push({ item: { kind: "wire", id: w.id }, lines: [[toView(w.a), toView(w.b)]], boxes: [] });
  for (const l of on(sch.labels)) {
    const [x, y] = toView(l.position);
    const boxes: Box[] = [];
    const t = labelText.get(l.id);
    if (l.kind === "power") {
      const style = powerStyleOf(l.name, l.power_style);
      const at = powerPortShape(style, x, y).text;
      boxes.push(style === "rail" ? { minX: x - 1.27, maxX: x + 1.27, minY: y - 1.27, maxY: y } : { minX: x - 1.27, maxX: x + 1.27, minY: y, maxY: y + 2.23 });
      boxes.push(textBox(at.x, at.y, l.name, 1.6, "middle"));
    } else if (t) boxes.push(sheetTextBox(t));
    else {
      const runs = l.orientation ?? "right";
      const upright = runs === "up" || runs === "down";
      boxes.push(textBox(upright ? x - 0.8 : x, upright ? y : y - 0.8, l.name, 1.6, runs === "left" || runs === "down" ? "end" : "start", upright));
    }
    ix.nets.push({ item: { kind: "label", id: l.id }, lines: [[[x, y], [x, y]]], boxes });
  }
  for (const b of on(sch.buses)) ix.nets.push({ item: { kind: "drawn", id: b.id }, lines: [b.points.map(toView)], boxes: [] });
  for (const e of on(sch.bus_entries)) ix.nets.push({ item: { kind: "drawn", id: e.id }, lines: [[toView(e.bus_point), toView(e.wire_point)]], boxes: [] });
  for (const g of on(sch.graphics)) ix.drawings.push({ item: { kind: "drawn", id: g.id }, ...graphicShape(g.graphic) });
  return ix;
}

/** Distance from (x, y) to a shape: 0 inside one of its boxes, else to its nearest line. */
function distance(s: Shape, x: number, y: number): number {
  if (s.boxes.some((b) => inBox(b, x, y))) return 0;
  let d = Infinity;
  for (const l of s.lines) for (let i = 1; i < l.length; i++) d = Math.min(d, segDist(x, y, l[i - 1], l[i]));
  return d;
}

/**
 * Everything at view point (x, y), best first, within `tol` millimetres (PICK_PX at the current
 * zoom): pins, wires, labels and buses by distance; then the field texts and the smallest body
 * around the point; then a body just missed; then sheet drawings (a function frame counts only on
 * its outline and title, unless filled). Inside a body the reach of a pin or wire is limited to a
 * part of the body, so a small part seen from far away can still be picked by its middle.
 */
export function pickStack(ix: PickIndex, x: number, y: number, tol: number): PickItem[] {
  const around = ix.bodies.filter((b) => inBox(b.box, x, y)).sort((a, b) => a.area - b.area);
  const reach = around.length ? Math.min(tol, 0.35 * around[0].half) : tol;
  const near = (list: Entry[], r: number, bias = 0) => list.map((e) => ({ item: e.item, d: distance(e, x, y) - bias })).filter((e) => e.d + bias <= r);
  // At a connection point the pin, the wire end and a label anchor meet: the pin comes first.
  const small = [...near(ix.pins, reach, reach * 0.15), ...near(ix.nets, reach)].sort((a, b) => a.d - b.d);
  const missed = near(
    ix.bodies.filter((b) => !around.includes(b)).map(({ id, box: b }): Entry => ({ item: { kind: "symbol", id }, boxes: [b], lines: [[[b.minX, b.minY], [b.maxX, b.minY], [b.maxX, b.maxY], [b.minX, b.maxY], [b.minX, b.minY]]] })),
    tol,
  ).sort((a, b) => a.d - b.d);
  const out = [
    ...small.map((e) => e.item),
    ...near(ix.fields, 0).map((e) => e.item),
    ...around.map((b): PickItem => ({ kind: "symbol", id: b.id })),
    ...missed.map((e) => e.item),
    ...near(ix.drawings, reach).sort((a, b) => a.d - b.d).map((e) => e.item),
  ];
  const seen = new Set<string>();
  return out.filter((i) => {
    const k = itemKey(i);
    return seen.has(k) ? false : (seen.add(k), true);
  });
}
