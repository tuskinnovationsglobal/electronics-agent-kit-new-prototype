// Shared primitives of the parametric package generators (ADR-0086): the drawing context, frames that
// follow the pads, leads that land on them, and the moulded IC body.
//
// Rule every generator keeps and `partCoverage.test.ts` checks: metal that touches the board stays inside
// a pad, and a metal pin that goes through it stays inside a drilled hole. Shells and bodies clear the
// surface by `CLEAR`.
import * as THREE from "three";
import type { Lead, LeadLayout, LocalPad, PackageInput, PackageKind } from "../classify";
import type { MaterialKey } from "../materials";
import type { Solid } from "../solid";

export const HALF = Math.PI / 2;
/** Smallest gap between the board and a body or a shell, mm. */
export const CLEAR = 0.06;
export const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

export interface Ctx {
  s: Solid;
  p: PackageInput;
  kind: PackageKind;
  /** Drawn body height, mm. */
  h: number;
  /** Board thickness including outer copper, mm (through-hole leads reach past it). */
  board: number;
}
/** `Solid` methods take a plain string; this keeps the keys used here to real materials. */
export const M = <K extends MaterialKey>(k: K): K => k;

/** Bounding box of the copper pads: [x0, y0, x1, y1]. */
export function padBox(pads: LocalPad[]): [number, number, number, number] {
  return [
    Math.min(...pads.map((p) => p.x - p.sx / 2)),
    Math.min(...pads.map((p) => p.y - p.sy / 2)),
    Math.max(...pads.map((p) => p.x + p.sx / 2)),
    Math.max(...pads.map((p) => p.y + p.sy / 2)),
  ];
}
export const area = (p: LocalPad) => p.sx * p.sy;
export const mean = (v: number[]) => v.reduce((a, b) => a + b, 0) / Math.max(v.length, 1);

/**
 * The same part in a frame turned by a multiple of 90 degrees: generators that have a front (a cable
 * mouth, a tab) are written for one direction and the pads are turned into it.
 */
export function turned(c: Ctx, angle: number): Ctx {
  const q = ((Math.round(angle / HALF) % 4) + 4) % 4;
  const pads = c.p.pads.map((p): LocalPad => {
    const [x, y] = q === 0 ? [p.x, p.y] : q === 1 ? [p.y, -p.x] : q === 2 ? [-p.x, -p.y] : [-p.y, p.x];
    return { ...p, x, y, sx: q % 2 ? p.sy : p.sx, sy: q % 2 ? p.sx : p.sy };
  });
  c.s.place(0, 0, q * HALF);
  const [halfW, halfH] = q % 2 ? [c.p.halfH, c.p.halfW] : [c.p.halfW, c.p.halfH];
  return { ...c, p: { ...c.p, pads, halfW, halfH } };
}

/** The part turned so that its cable mouth points to -y: the body reaches furthest past its pads there. */
export function mouthDown(c: Ctx): Ctx {
  const { pads, halfW, halfH } = c.p;
  const [x0, y0, x1, y1] = padBox(pads);
  const gap = [halfW - x1, halfH - y1, halfW + x0, halfH + y0];
  let side = gap.indexOf(Math.max(...gap));
  if (gap[side] - Math.min(gap[side], gap[(side + 2) % 4]) < 0.3) {
    // No overhang to go by: the small signal pads are at the back.
    const small = Math.min(...pads.map(area));
    const signals = pads.filter((p) => area(p) < 1.6 * small);
    const [dx, dy] = [mean(signals.map((p) => p.x)) - (x0 + x1) / 2, mean(signals.map((p) => p.y)) - (y0 + y1) / 2];
    side = Math.abs(dx) > Math.abs(dy) ? (dx > 0 ? 2 : 0) : dy >= 0 ? 3 : 1;
  }
  return turned(c, side * HALF + HALF);
}

export const spread = (v: number[]) => Math.max(...v) - Math.min(...v);
/** Whether the longer pad row runs along x. */
export const wideRow = (pads: LocalPad[]) => spread(pads.map((p) => p.x)) > spread(pads.map((p) => p.y)) + 0.01;

/** A straight through-hole lead with its solder cone on the far side. */
export function lead(c: Ctx, pad: LocalPad, mat: MaterialKey, zTop: number, width: number, square = false) {
  const zEnd = -(c.board + 1.1);
  // A square post must clear its round hole at the corners.
  const w = square ? Math.min(width, (pad.drill ?? 1) * 0.69) : width;
  if (square) c.s.prism(mat, pad.x, pad.y, zEnd, zTop, [w * 0.7, w * 0.7], [w, w]);
  else c.s.cylinder(mat, pad.x, pad.y, zEnd, w / 2, zTop - zEnd, w / 2, 12);
  c.s.cylinder(M("solder"), pad.x, pad.y, -(c.board + 0.65), w * 0.62, 0.65, Math.min(pad.sx, pad.sy) * 0.45, 12);
}
export const leadWidth = (pad: LocalPad, max: number) => clamp((pad.drill ?? 0.9) * 0.72, 0.35, max);

/** A flat metal foot on a surface pad, or a pin through a drilled one. */
export function foot(c: Ctx, pad: LocalPad, mat: MaterialKey, h = 0.15, fill = 0.75, pin = 0.9) {
  if (pad.drill !== null) lead(c, pad, mat, h, leadWidth(pad, pin), true);
  else c.s.prism(mat, pad.x, pad.y, 0, h, [pad.sx * fill, pad.sy * fill]);
}

/** The part of a pad that lies under a body of w x d centred on the origin, as a thin metal land. */
export function land(c: Ctx, pad: LocalPad, mat: MaterialKey, w: number, d: number, h = 0.025) {
  const x0 = Math.max(pad.x - pad.sx * 0.46, -w / 2);
  const x1 = Math.min(pad.x + pad.sx * 0.46, w / 2);
  const y0 = Math.max(pad.y - pad.sy * 0.46, -d / 2);
  const y1 = Math.min(pad.y + pad.sy * 0.46, d / 2);
  if (x1 - x0 > 0.02 && y1 - y0 > 0.02) c.s.prism(mat, (x0 + x1) / 2, (y0 + y1) / 2, 0, h, [x1 - x0, y1 - y0]);
}

/** Two-pad parts are drawn along x with pin 1 at -x, then turned onto the pads. Returns the pad distance. */
export function alongPads(c: Ctx): { span: number; padW: number; padL: number } {
  const [a, b] = c.p.pads;
  const angle = Math.atan2(b.y - a.y, b.x - a.x);
  c.s.place((a.x + b.x) / 2, (a.y + b.y) / 2, angle);
  const flat = Math.abs(Math.cos(angle)) > 0.7;
  return { span: Math.hypot(b.x - a.x, b.y - a.y), padW: flat ? a.sy : a.sx, padL: flat ? a.sx : a.sy };
}

/** Per lead: distance along its direction, position across it, and the pad's sizes in those axes. */
export const axisOf = ({ pad, dir }: Lead) => (dir % 2 === 0 ? { along: Math.abs(pad.x), across: pad.y, len: pad.sx, wid: pad.sy } : { along: Math.abs(pad.y), across: pad.x, len: pad.sy, wid: pad.sx });

/** Smallest distance between neighbouring leads on one side. */
export function pitchOf(leads: Lead[]): number {
  let best = Infinity;
  for (const dir of [0, 1, 2, 3]) {
    const v = leads.filter((l) => l.dir === dir).map((l) => axisOf(l).across).sort((a, b) => a - b);
    for (let i = 1; i < v.length; i++) if (v[i] - v[i - 1] > 0.05) best = Math.min(best, v[i] - v[i - 1]);
  }
  return Number.isFinite(best) ? best : 1.27;
}

/** Pitch of a pin field: the smallest pad-to-pad distance. */
export function gridPitch(pads: LocalPad[]): number {
  let best = Infinity;
  pads.forEach((a, i) => pads.slice(i + 1).forEach((b) => (best = Math.min(best, Math.hypot(a.x - b.x, a.y - b.y)))));
  return Number.isFinite(best) && best > 0.4 ? best : 2.54;
}

/** A body size read from a name, turned the way that fits the pads: names give it in either order. */
export function fitted([a, b]: [number, number], pads: LocalPad[]): [number, number] {
  const [x0, y0, x1, y1] = padBox(pads);
  const off = (w: number, d: number) => Math.abs(w - (x1 - x0)) + Math.abs(d - (y1 - y0));
  return off(b, a) < off(a, b) - 0.01 ? [b, a] : [a, b];
}

/** Two-part moulded epoxy body with its parting line, pin 1 dimple and marking. */
export function icBody(c: Ctx, w: number, d: number, z0: number, layout: LeadLayout | null, mat: MaterialKey = "epoxy") {
  const { s, h } = c;
  const draft = clamp(Math.min(w, d) * 0.035, 0.03, 0.16);
  const mid = z0 + (h - z0) * 0.5;
  s.prism(mat, 0, 0, z0, mid, [w - draft, d - draft], [w, d]);
  s.prism(mat, 0, 0, mid, h, [w, d], [w - draft * 1.6, d - draft * 1.6]);
  pinOne(c, w, d, layout);
  const short = Math.min(w, d);
  if (short >= 1.1) s.mark({ text: "part", x: 0, y: 0, z: h, w: Math.max(w, d) * 0.72, h: clamp(short * 0.2, 0.3, 1.6), angle: d > w * 1.05 ? HALF : 0, ink: "laser" });
}

/** The dimple in the corner of pin 1, on top of a body of w x d. */
export function pinOne(c: Ctx, w: number, d: number, layout: LeadLayout | null) {
  const { s, p, h } = c;
  const short = Math.min(w, d);
  const one = p.pads.find((x) => x.number === "1" || x.number === "A1");
  if (!one || short < 1.2) return;
  const m = clamp(short * 0.16, 0.22, 0.9);
  const r = clamp(short * 0.055, 0.08, 0.4);
  const side = (v: number, half: number) => (Math.abs(v) < half * 0.2 ? clamp(v, -half + m, half - m) : v > 0 ? half - m : -half + m);
  s.cylinder(M("dimple"), side(one.x, w / 2), layout?.axis === "x" ? clamp(one.y, -d / 2 + m, d / 2 - m) : side(one.y, d / 2), h - 0.02, r, 0.024, r, 20);
}

/** Closed polygon in plan or profile. */
export function outline(points: readonly (readonly [number, number])[]): THREE.Shape {
  const s = new THREE.Shape();
  points.forEach(([x, y], i) => (i ? s.lineTo(x, y) : s.moveTo(x, y)));
  return s;
}

/** Part of a ring between two radii, from angle a0 to a1. */
export function sector(cx: number, cy: number, r0: number, r1: number, a0: number, a1: number): THREE.Shape {
  const s = new THREE.Shape();
  s.absarc(cx, cy, r1, a0, a1, false);
  s.absarc(cx, cy, r0, a1, a0, true);
  return s;
}

/** Hexagon across flats `af`. */
export const hexagon = (cx: number, cy: number, af: number) => outline(Array.from({ length: 6 }, (_, i) => [cx + (af / Math.sqrt(3)) * Math.cos((i * Math.PI) / 3), cy + (af / Math.sqrt(3)) * Math.sin((i * Math.PI) / 3)] as const));

/** A threaded barrel standing on z0: a zigzag profile, not a helix. */
export function thread(c: Ctx, mat: MaterialKey, cx: number, cy: number, z0: number, z1: number, r: number, bore: number, pitch = 0.7) {
  const n = Math.max(2, Math.round((z1 - z0) / pitch));
  const profile: [number, number][] = [[r * 0.92, z0]];
  for (let i = 0; i < n; i++) profile.push([r, z0 + ((i + 0.5) * (z1 - z0)) / n], [r * 0.92, z0 + ((i + 1) * (z1 - z0)) / n]);
  profile.push([bore, z1], [bore, z1 - Math.min(2, (z1 - z0) * 0.5)], [0, z1 - Math.min(2, (z1 - z0) * 0.5)]);
  c.s.lathe(mat, cx, cy, profile, 24);
}
