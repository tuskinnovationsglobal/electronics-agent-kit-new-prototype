// Pin headers, wire-to-board connectors and cable receptacles. Edge connectors are drawn with the
// cable mouth at -y (`mouthDown`). Shell sizes are the interface standards' receptacle envelopes.
import * as THREE from "three";
import { leadLayout, type LocalPad } from "../classify";
import type { MaterialKey } from "../materials";
import { roundedRect } from "../solid";
import { area, clamp, CLEAR, foot, gridPitch, HALF, hexagon, lead, leadWidth, M, mean, mouthDown, outline, padBox, spread, thread, turned, wideRow, type Ctx } from "./kit";

/** Square plan with cut corners around one pin. */
function cell(x: number, y: number, pitch: number): THREE.Shape {
  const [q, k] = [pitch / 2 - 0.02, pitch * 0.16];
  return outline(([[-q + k, -q], [q - k, -q], [q, -q + k], [q, q - k], [q - k, q], [-q + k, q], [-q, q - k], [-q, -q + k]] as const).map(([u, v]) => [x + u, y + v] as const));
}
/** Square post thickness for a pitch: 0.64 mm at 2.54, 0.5 at 2.0, 0.4 at 1.27. */
const post = (pitch: number) => (pitch > 2.2 ? 0.64 : pitch > 1.6 ? 0.5 : 0.4);

export function header(c: Ctx) {
  const { s, p, h, kind } = c;
  const pitch = gridPitch(p.pads);
  const w = post(pitch);
  const female = kind === "socket";
  if (female) {
    // One block over all contacts.
    const [xs, ys] = [p.pads.map((q) => q.x), p.pads.map((q) => q.y)];
    s.prism(M("plastic"), mean([Math.min(...xs), Math.max(...xs)]), mean([Math.min(...ys), Math.max(...ys)]), CLEAR, h, [spread(xs) + pitch - 0.04, spread(ys) + pitch - 0.04]);
  }
  for (const pad of p.pads) {
    if (!female) s.extrude(M("plastic"), cell(pad.x, pad.y, pitch), CLEAR, pitch - CLEAR);
    else {
      s.prism(M("cavity"), pad.x, pad.y, h, h + 0.006, [w * 1.7, w * 1.7]);
      lead(c, pad, M("gold"), 0.2, w, true);
      continue;
    }
    const top = Math.max(h, pitch * 1.6);
    lead(c, pad, M("gold"), top - 0.4, w, true);
    const q = Math.min(w, (pad.drill ?? 1) * 0.69);
    s.prism(M("gold"), pad.x, pad.y, top - 0.4, top, [q, q], [q * 0.5, q * 0.5]);
  }
}

/** Surface-mount pin header: upright posts whose tails turn outwards onto the pads. */
export function headerSmd(c: Ctx) {
  const t = leadLayout(c.p.pads).axis === "y" ? turned(c, HALF) : c;
  const { s, p, h } = t;
  const ys = [...new Set(p.pads.map((q) => Math.round(q.y * 100) / 100))].sort((a, b) => a - b);
  const pitch = Math.min(2.54, ...ys.slice(1).map((y, i) => y - ys[i]));
  const twoRows = ys.length * 2 <= p.pads.length + 1 && ys.length < p.pads.length;
  const w = post(pitch);
  const z0 = Math.max(0.35, w * 0.9);
  for (const pad of p.pads) {
    const dir = pad.x >= 0 ? 1 : -1;
    const x = twoRows ? (dir * pitch) / 2 : 0;
    if (twoRows) s.extrude(M("plastic"), cell(x, pad.y, pitch), z0, pitch);
    else s.extrude(M("plastic"), outline([[-pitch / 2, pad.y - pitch / 2], [pitch / 2, pad.y - pitch / 2], [pitch / 2, pad.y + pitch / 2], [-pitch / 2, pad.y + pitch / 2]]), z0, pitch);
    s.prism(M("gold"), x, pad.y, z0 - 0.05, h - 0.3, [w, w]);
    s.prism(M("gold"), x, pad.y, h - 0.3, h, [w, w], [w * 0.5, w * 0.5]);
    const [inner, outer] = [Math.abs(pad.x) - pad.sx / 2, Math.abs(pad.x) + pad.sx / 2];
    const sole = Math.max(inner + 0.05, Math.abs(x) + w * 0.4);
    const tail = w * 0.5;
    s.strip(M("gold"), [[Math.abs(x), z0 + 0.1], [sole, z0 + 0.1], [sole + 0.12, tail / 2 + 0.005], [Math.max(outer - 0.45, sole + 0.4), tail / 2 + 0.005]], tail, Math.min(w, pad.sy * 0.8), 0, pad.y, dir > 0 ? 0 : Math.PI);
  }
}

/** Right-angle header: posts rise out of the board, turn and run out over its edge. */
export function headerAngled(c: Ctx) {
  const t = mouthDown(c);
  const { s, p } = t;
  const pitch = gridPitch(p.pads);
  const w = post(pitch);
  const rows = [...new Set(p.pads.map((q) => Math.round(q.y * 10) / 10))].sort((a, b) => a - b);
  const front = rows[0] - pitch * 0.6;
  const deep = rows.length > 1 && rows.length * 1.01 < p.pads.length;
  for (const pad of p.pads) {
    const level = deep ? rows.indexOf(Math.round(pad.y * 10) / 10) : 0;
    const z = pitch * (level + 0.5);
    s.prism(M("plastic"), pad.x, front - pitch / 2, z - pitch / 2 + (level ? 0 : CLEAR), z + pitch / 2, [pitch - 0.04, pitch]);
    s.strip(M("gold"), [[0, 0.1], [0, z], [pad.y - front + pitch + 6, z]], w, w, pad.x, pad.y, -HALF);
    lead(t, pad, M("gold"), 0.2, w, true);
  }
}

/** Shrouded header (IDC, JTAG): walls around the posts with the key slot at the pin 1 side. */
export function boxHeader(c: Ctx) {
  const quarter = wideRow(c.p.pads) ? HALF : 0;
  let t = turned(c, quarter);
  const first = t.p.pads.find((q) => q.number === "1");
  if (first && first.x > mean(t.p.pads.map((q) => q.x)) + 0.01) t = turned(c, quarter + 2 * HALF);
  const { s, p, h } = t;
  const pitch = gridPitch(p.pads);
  const w = post(pitch);
  const [x0, y0, x1, y1] = [Math.min(...p.pads.map((q) => q.x)), Math.min(...p.pads.map((q) => q.y)), Math.max(...p.pads.map((q) => q.x)), Math.max(...p.pads.map((q) => q.y))];
  const [cx, cy] = [(x0 + x1) / 2, (y0 + y1) / 2];
  const W = pitch > 2.2 ? 8.9 : pitch > 1.6 ? 6.3 : 5;
  const L = y1 - y0 + (pitch > 2.2 ? 10.2 : pitch > 1.6 ? 7.5 : 6.2);
  const [k, slot] = [pitch > 1.6 ? 1.1 : 0.8, pitch > 2.2 ? 4.5 : pitch > 1.6 ? 3.6 : 2.4];
  const floor = 2.2;
  s.prism(M("plastic"), cx, cy, CLEAR, floor, [W, L]);
  const wall = (x: number, y: number, a: number, b: number) => s.prism(M("plastic"), x, y, floor - 0.05, h, [a, b]);
  wall(cx + W / 2 - k / 2, cy, k, L);
  for (const d of [-1, 1]) {
    wall(cx, cy + d * (L / 2 - k / 2), W, k);
    wall(cx - W / 2 + k / 2, cy + d * (slot / 2 + (L - slot) / 4), k, (L - slot) / 2);
  }
  // Pin 1 triangle on the rim.
  const one = p.pads.find((q) => q.number === "1");
  if (one) s.extrude(M("white"), outline([[cx - W / 2 + 0.15, one.y - 0.5], [cx - W / 2 + k - 0.15, one.y], [cx - W / 2 + 0.15, one.y + 0.5]]), h, 0.01);
  for (const pad of p.pads) {
    lead(t, pad, M("gold"), h - 1.2, w, true);
    const q = Math.min(w, (pad.drill ?? 1) * 0.69);
    s.prism(M("gold"), pad.x, pad.y, h - 1.2, h - 0.8, [q, q], [q * 0.5, q * 0.5]);
  }
}

/** Open-topped wire-to-board header around its pins (JST PH, XH). */
export function shrouded(c: Ctx) {
  // Pins along x, the open latch side at -y.
  const t = turned(c, c.p.pads.length < 2 || wideRow(c.p.pads) ? 0 : HALF);
  const { s, p, h } = t;
  const pitch = gridPitch(p.pads);
  const row = mean(p.pads.map((q) => q.y));
  const span = Math.max(...p.pads.map((q) => q.x)) - Math.min(...p.pads.map((q) => q.x));
  const w = Math.min(2 * p.halfW - 0.5, span + 2 * Math.max(1.95, pitch * 0.98));
  const d = Math.min(2 * p.halfH - 0.5, 5.75);
  const k = 0.6;
  const cy = clamp(0, row - d / 2 + 1, row + d / 2 - 1);
  const cx = mean(p.pads.map((q) => q.x));
  s.prism(M("housing"), cx, cy, CLEAR, h * 0.3, [w, d]);
  const wall = (x: number, y: number, a: number, b: number) => s.prism(M("housing"), x, y, h * 0.28, h, [a, b]);
  for (const e of [-1, 1]) wall(cx + e * (w / 2 - k / 2), cy, k, d);
  wall(cx, cy + d / 2 - k / 2, w, k);
  // The latch side is open between two posts.
  const gap = Math.min(1, w * 0.12);
  for (const e of [-1, 1]) wall(cx + e * (w * 0.32), cy - d / 2 + k / 2, w * 0.36 - gap, k);
  for (const pad of p.pads) {
    if (pad.drill !== null) lead(t, pad, M("tin"), h * 0.82, Math.min(0.64, leadWidth(pad, 0.64)), true);
    else foot(t, pad, M("tin"), 0.15, 0.8);
  }
}

/** Signal pads and the larger mounting pads of a connector. */
function split(pads: LocalPad[]): { signals: LocalPad[]; mounts: LocalPad[] } {
  const surface = pads.filter((q) => q.drill === null);
  const base = surface.length >= 2 && surface.length < pads.length ? surface : pads;
  const small = Math.min(...base.map(area));
  const signals = base.filter((q) => area(q) < 2.2 * small);
  return { signals, mounts: pads.filter((q) => !signals.includes(q)) };
}

/** Side-entry wire-to-board connector (JST SH/GH/PH side entry): the cable goes in at -y. */
export function sideEntry(c: Ctx) {
  const t = mouthDown(c);
  const { s, p, h } = t;
  const { signals, mounts } = split(p.pads);
  const [w, d] = [2 * p.halfW - 0.7, 2 * p.halfH - 0.9];
  const pitch = gridPitch(signals);
  const cx = mean(signals.map((q) => q.x));
  const [y0, y1] = [-d / 2, Math.min(d / 2, mean(signals.map((q) => q.y)) + (signals[0].drill === null ? -0.2 : 1.2))];
  const ring = outline([[-w / 2, CLEAR], [w / 2, CLEAR], [w / 2, h], [-w / 2, h]]);
  const [iw, k] = [Math.min(w - 1, Math.max(...signals.map((q) => Math.abs(q.x - cx))) * 2 + pitch * 1.6), h * 0.17];
  ring.holes.push(outline([[-iw / 2, k], [iw / 2, k], [iw / 2, h - k], [-iw / 2, h - k]]));
  const back = y0 + (y1 - y0) * 0.7;
  s.extrudeY(M("housing"), ring, y0, back);
  s.prism(M("housing"), 0, (back + y1) / 2, CLEAR, h, [w, y1 - back]);
  for (const q of signals) {
    const size = Math.min(0.5, pitch * 0.35);
    s.prism(M("tin"), q.x, (y0 + 0.8 + back) / 2, h / 2 - size / 2, h / 2 + size / 2, [size, back - y0 - 0.8]);
    if (q.drill === null) s.strip(M("tin"), [[y1 - 0.1, h * 0.35], [Math.max(y1 + 0.05, q.y - q.sy / 2 + 0.05), h * 0.35], [Math.max(y1 + 0.12, q.y - q.sy / 2 + 0.12), 0.08], [q.y + q.sy / 2 - 0.1, 0.08]], 0.15, Math.min(q.sx * 0.7, pitch * 0.4), q.x, 0, HALF);
    else {
      if (q.y > y1) s.strip(M("tin"), [[y1 - 0.1, h / 2], [q.y, h / 2], [q.y, 0.1]], size, size, q.x, 0, HALF);
      lead(t, q, M("tin"), 0.3, size, true);
    }
  }
  for (const q of mounts) foot(t, q, M("tin"), Math.min(0.5, h * 0.2), 0.8);
}

/** Flat-cable (FFC/FPC) connector: a low housing with a dark actuator bar over the slot. */
export function ffc(c: Ctx) {
  const t = mouthDown(c);
  const { s, p, h } = t;
  const { signals, mounts } = split(p.pads);
  const [w, d] = [2 * p.halfW - 0.6, 2 * p.halfH - 0.8];
  const back = Math.min(d / 2, mean(signals.map((q) => q.y)) - 0.1);
  const front = -d / 2;
  const mid = front + (back - front) * 0.42;
  s.prism(M("housing"), 0, (mid + back) / 2, CLEAR, h, [w, back - mid]);
  s.prism(M("housing"), 0, (front + mid) / 2, CLEAR, h * 0.3, [w, mid - front]);
  for (const e of [-1, 1]) s.prism(M("housing"), e * (w / 2 - 0.6), (front + mid) / 2, CLEAR, h * 0.85, [1.2, mid - front]);
  s.prism(M("plastic"), 0, (front + mid) / 2 + 0.1, h * 0.52, h * 0.96, [w - 1.4, mid - front - 0.1]);
  for (const q of signals) {
    s.prism(M("gold"), q.x, (front + 0.3 + mid) / 2, h * 0.3, h * 0.36, [q.sx * 0.6, mid - front - 0.4]);
    s.strip(M("tin"), [[back - 0.1, 0.25], [back + 0.04, 0.25], [Math.max(back + 0.1, q.y - q.sy / 2 + 0.05), 0.06], [q.y + q.sy / 2 - 0.08, 0.06]], 0.11, q.sx * 0.7, q.x, 0, HALF);
  }
  for (const q of mounts) foot(t, q, M("tin"), 0.25, 0.8);
}

export function screwTerminal(c: Ctx) {
  const { s, p, h } = c;
  const [w, d] = [2 * p.halfW - 0.5, 2 * p.halfH - 0.5];
  const alongX = p.pads.length < 2 || Math.abs(p.pads[1].x - p.pads[0].x) >= Math.abs(p.pads[1].y - p.pads[0].y);
  // Drawn with the pins along x and the wire entry at -y.
  const [L, D] = alongX ? [w, d] : [d, w];
  s.place(0, 0, alongX ? 0 : HALF);
  const green: MaterialKey = /PLUG|MSTB|PHOENIX|MKDS|TERMINAL/i.test(p.footprint) ? "terminal" : "blue";
  const pitch = gridPitch(p.pads);
  const hole = { w: Math.min(pitch * 0.62, 6), z0: h * 0.1, z1: h * 0.1 + Math.min(h * 0.4, pitch * 0.75) };
  const us = p.pads.map((q) => (alongX ? q.x : q.y));
  // Wire entries are real openings in the front 40 % of the block.
  const front = outline([[-L / 2, CLEAR], [L / 2, CLEAR], [L / 2, h * 0.62], [-L / 2, h * 0.62]]);
  for (const u of us) front.holes.push(outline([[u - hole.w / 2, hole.z0], [u + hole.w / 2, hole.z0], [u + hole.w / 2, hole.z1], [u - hole.w / 2, hole.z1]]));
  s.extrudeY(green, front, -D / 2, -D / 2 + D * 0.3);
  s.prism(green, 0, D * 0.15, CLEAR, h * 0.62, [L, D * 0.7]);
  s.prism(green, 0, D * 0.04, h * 0.62, h, [L, D * 0.92], [L, D * 0.62]);
  const r = Math.min(pitch * 0.33, D * 0.24);
  for (const u of us) {
    s.prism(M("steel"), u, -D / 2 + D * 0.24, hole.z0, hole.z0 + 0.25, [hole.w * 0.9, D * 0.1]);
    s.cylinder(M("cavity"), u, D * 0.04, h, r * 1.12, 0.004);
    s.cylinder(M("steel"), u, D * 0.04, h - 0.02, r, 0.1);
    s.prism(M("cavity"), u, D * 0.04, h + 0.08, h + 0.084, [r * 1.8, r * 0.26]);
  }
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 0.2, leadWidth(pad, 1));
}

/** Board tails of a shell: signals flat behind it, mounting legs through or on the board. */
function tails(t: Ctx, signals: LocalPad[], mounts: LocalPad[], shell: MaterialKey, legTop: number, side = Infinity) {
  for (const q of signals) foot(t, q, M("tin"), 0.12, 0.72);
  for (const q of mounts) {
    if (q.drill !== null) lead(t, q, shell, legTop, leadWidth(q, 1.2), true);
    else {
      t.s.prism(shell, q.x, q.y, 0, 0.3, [q.sx * 0.7, q.sy * 0.7]);
      // A mounting ear beside the shell is folded out of it.
      const gap = Math.abs(q.x) - side;
      if (gap > 0) t.s.prism(shell, Math.sign(q.x) * (side + gap / 2 - 0.05), q.y, CLEAR, 0.3, [gap + 0.1, q.sy * 0.7]);
    }
  }
}

interface Shell {
  w: number;
  h: number;
  d: number;
  /** Opening outline (x, z) for a shell of this size, inset by `k`. */
  shape: (w: number, h: number, k: number) => THREE.Shape;
  tongue: { w: number; h: number; z: number; mat: MaterialKey };
  contacts: number;
  both: boolean;
}
const rounded = (r: number) => (w: number, h: number, k: number) => roundedRect(0, h / 2, w - 2 * k, h - 2 * k, Math.max(r - k, 0.05));
/** Rectangle with cut lower corners (micro USB, HDMI). */
const keyed = (cut: number, rise: number) => (w: number, h: number, k: number) => {
  const [a, z0, z1] = [w / 2 - k, k, h - k];
  return outline([[-a + cut, z0], [a - cut, z0], [a, z0 + rise], [a, z1], [-a, z1], [-a, z0 + rise]]);
};
const SHELLS: Record<string, Shell> = {
  "usb-c": { w: 8.94, h: 3.2, d: 7.3, shape: rounded(1.4), tongue: { w: 6.7, h: 0.7, z: 1.6, mat: "plastic" }, contacts: 12, both: true },
  "usb-micro": { w: 7.5, h: 2.5, d: 5, shape: keyed(1, 0.9), tongue: { w: 4.6, h: 0.5, z: 1.55, mat: "plastic" }, contacts: 5, both: false },
  "usb-mini": { w: 7.7, h: 3.8, d: 9, shape: keyed(0.6, 1.3), tongue: { w: 4.8, h: 0.9, z: 2.4, mat: "plastic" }, contacts: 5, both: false },
  "usb-a": { w: 13.1, h: 5.7, d: 14, shape: rounded(0.25), tongue: { w: 11.1, h: 1.9, z: 4, mat: "white" }, contacts: 4, both: false },
  hdmi: { w: 14.5, h: 5.6, d: 11.5, shape: keyed(1.6, 1.7), tongue: { w: 11, h: 1.1, z: 3.1, mat: "plastic" }, contacts: 10, both: true },
};

/** Metal-shelled receptacle (USB, HDMI): open mouth at -y, tongue with its contacts, legs and tails. */
export function shell(c: Ctx) {
  const t = mouthDown(c);
  const { s, p } = t;
  const k = SHELLS[c.kind] ?? SHELLS["usb-c"];
  const { signals, mounts } = split(p.pads);
  const cx = mean([Math.min(...p.pads.map((q) => q.x)), Math.max(...p.pads.map((q) => q.x))]);
  const surface = signals[0].drill === null;
  // Surface tails leave the shell at its back; pins of a leaded one are under it.
  const back = surface ? Math.min(...signals.map((q) => q.y - q.sy / 2)) + 0.45 : Math.min(p.halfH - 0.4, Math.max(...signals.map((q) => q.y)) + 2.5);
  const y0 = back - k.d;
  s.within(new THREE.Matrix4().makeTranslation(cx, 0, CLEAR), () => {
    const wall = 0.3;
    const ring = k.shape(k.w, k.h, 0);
    ring.holes.push(k.shape(k.w, k.h, wall));
    s.extrudeY(M("steel"), ring, y0, back);
    s.extrudeY(M("plastic"), k.shape(k.w, k.h, wall), back - 1.4, back - 0.3);
    // The shell folds shut at the back, so only the mouth looks open.
    s.extrudeY(M("steel"), k.shape(k.w, k.h, wall * 0.8), back - 0.3, back - 0.05);
    const g = k.tongue;
    const [ty0, ty1] = [y0 + Math.min(0.9, k.d * 0.12), back - 1.2];
    s.prism(g.mat, 0, (ty0 + ty1) / 2, g.z - g.h / 2, g.z + g.h / 2, [g.w, ty1 - ty0]);
    const step = (g.w * 0.86) / k.contacts;
    for (let i = 0; i < k.contacts; i++) {
      const x = (i - (k.contacts - 1) / 2) * step;
      for (const z of k.both ? [g.z - g.h / 2 - 0.02, g.z + g.h / 2] : [g.z - g.h / 2 - 0.02]) s.prism(M("gold"), x, ty0 + 0.4 + (ty1 - ty0) * 0.25, z, z + 0.02, [step * 0.5, (ty1 - ty0) * 0.5]);
    }
  });
  tails(t, signals, mounts, M("steel"), Math.min(1.2, k.h * 0.4), k.w / 2);
}

/** Block connector with a shaped mouth: USB-B, RJ45, barrel jack, 3.5 mm jack. */
export function block(c: Ctx) {
  const t = mouthDown(c);
  const { s, p, kind, h } = t;
  const { signals, mounts } = kind === "rj45" ? split(p.pads) : { signals: p.pads, mounts: [] as LocalPad[] };
  const room = { w: 2 * p.halfW - 0.5, d: 2 * p.halfH - 0.5 };
  const [w0, d0] = kind === "rj45" ? [16.2, 21.5] : kind === "usb-b" ? [12, 16.2] : kind === "barrel" ? [9, 14.4] : [6.4, 14];
  const [w, d] = [Math.min(room.w, w0), Math.min(room.d, d0)];
  // A jack's threaded nose reaches past its body.
  const y0 = -p.halfH + (kind === "audio" ? 1.4 : 0.25);
  const y1 = y0 + d;
  const deep = Math.min(d * 0.7, 10);
  const mat: MaterialKey = kind === "rj45" || kind === "usb-b" ? "steel" : "plastic";
  const z0 = CLEAR;
  const front = outline([[-w / 2, z0], [w / 2, z0], [w / 2, h], [-w / 2, h]]);
  const zc = kind === "barrel" ? h * 0.58 : h / 2;
  if (kind === "rj45") {
    // Mouth with the latch slot at the board side.
    const [a, b, e] = [5.95, 3.2, 1.7];
    const [m0, m1, m2] = [h - 9.9, h - 8.6, h - 2];
    front.holes.push(outline([[-e, m0], [e, m0], [e, m0 + 0.7], [b, m0 + 0.7], [b, m1], [a, m1], [a, m2], [-a, m2], [-a, m1], [-b, m1], [-b, m0 + 0.7], [-e, m0 + 0.7]]));
  } else if (kind === "usb-b") front.holes.push(outline([[-4.2, zc - 3.9], [4.2, zc - 3.9], [4.2, zc + 2.2], [2.7, zc + 3.9], [-2.7, zc + 3.9], [-4.2, zc + 2.2]]));
  else {
    const bore = new THREE.Path();
    bore.absarc(0, zc, kind === "barrel" ? Math.min(3.2, w * 0.36) : 1.8, 0, 2 * Math.PI, false);
    front.holes.push(bore);
  }
  s.extrudeY(mat, front, y0, y0 + deep);
  s.prism(mat, 0, (y0 + deep + y1) / 2, z0, h, [w, y1 - y0 - deep]);
  s.prism(M("cavity"), 0, y0 + deep - 0.02, h * 0.12, h * 0.9, [w * 0.8, 0.03]);
  if (kind === "rj45") {
    for (let i = 0; i < 8; i++) s.strip(M("gold"), [[0.6, h - 2.4], [3.4, h - 5], [6.5, h - 5.4]], 0.25, 0.45, (i - 3.5) * 1.02, y0, HALF);
    // Link and activity lights in the lower corners of the face.
    for (const [e, lens] of [[-1, "lens:35c759"], [1, "lens:f2c200"]] as const) s.prism(lens, e * (w / 2 - 1.7), y0 - 0.02, h - 12.4 > 0 ? h - 12.4 : 0.4, h - 10.3, [2.6, 0.06]);
  } else if (kind === "usb-b") {
    s.prism(M("white"), 0, y0 + deep / 2, zc - 1.3, zc + 1.5, [5.6, deep - 1]);
    for (const x of [-1.25, 1.25]) for (const z of [zc - 1.34, zc + 1.5]) s.prism(M("gold"), x, y0 + deep * 0.45, z, z + 0.04, [1, deep * 0.6]);
  } else if (kind === "barrel") s.lying(0, y0 + deep, zc, () => s.lathe(M("tin"), 0, 0, [[1.05, 0], [1.05, deep - 1.2], [0.7, deep - 0.6], [0, deep - 0.6]], 16));
  else s.lying(0, y0 + 0.02, zc, () => s.lathe(M("tin"), 0, 0, [[2.35, 0], [2.35, 1.2], [1.8, 1.2], [1.8, 0]], 24));
  if (kind === "barrel" || kind === "audio") for (const q of signals) foot(t, q, M("tin"), 0.3, 0.75, 1);
  else tails(t, signals, mounts, "steel", 1.5);
}

/** SD and microSD socket: a low metal cover over a black base with the card slot at -y. */
export function sdCard(c: Ctx) {
  const t = mouthDown(c);
  const { s, p, h } = t;
  const { signals, mounts } = split(p.pads);
  const micro = /MICRO|TF/i.test(`${p.footprint} ${p.component}`);
  const [w, d] = [Math.min(2 * p.halfW - 0.8, micro ? 14.6 : 28), Math.min(2 * p.halfH - 0.8, micro ? 15.2 : 27)];
  s.prism(M("plastic"), 0, 0, CLEAR, h * 0.32, [w, d]);
  const cover = outline([[-w / 2, CLEAR], [w / 2, CLEAR], [w / 2, h], [-w / 2, h]]);
  cover.holes.push(outline([[-w / 2 + 0.2, h * 0.3], [w / 2 - 0.2, h * 0.3], [w / 2 - 0.2, h - 0.2], [-w / 2 + 0.2, h - 0.2]]));
  s.extrudeY(M("steel"), cover, -d / 2, d / 2 - 0.3);
  s.prism(M("plastic"), 0, d / 2 - 0.4, CLEAR, h - 0.02, [w - 0.4, 0.8]);
  for (const x of [-0.25, 0.25]) s.prism(M("cavity"), x * w, 0, h, h + 0.004, [w * 0.16, d * 0.06]);
  tails(t, signals, mounts, "steel", 0.6);
}

/** M.2 edge socket. */
export function m2(c: Ctx) {
  const t = mouthDown(c);
  const { s, p, h } = t;
  const { signals, mounts } = split(p.pads);
  const w = Math.min(2 * p.halfW - 0.6, 21.9);
  const [, y0, , y1] = padBox(signals);
  const row = signals.every((q) => Math.abs(q.y - signals[0].y) < 0.5);
  const back = row ? y0 + 0.2 : y1 - 0.9;
  const d = Math.min(2 * p.halfH - 0.8, 7.9);
  const front = back - d;
  const face = outline([[-w / 2, CLEAR], [w / 2, CLEAR], [w / 2, h], [-w / 2, h]]);
  face.holes.push(outline([[-w / 2 + 0.9, h * 0.5], [w / 2 - 0.9, h * 0.5], [w / 2 - 0.9, h * 0.78], [-w / 2 + 0.9, h * 0.78]]));
  s.extrudeY(M("plastic"), face, front, front + d * 0.7);
  s.prism(M("plastic"), 0, back - d * 0.15, CLEAR, h, [w, d * 0.3]);
  for (const q of signals) {
    s.prism(M("gold"), clamp(q.x, -w / 2 + 1.1, w / 2 - 1.1), front + d * 0.35, h * 0.5, h * 0.54, [q.sx * 0.7, d * 0.5]);
    foot(t, q, M("tin"), 0.14, 0.72);
  }
  for (const q of mounts) foot(t, q, M("tin"), 0.3, 0.8);
}

/** SMA family: vertical with four legs, right-angle, or clamped on the board edge. */
export function sma(c: Ctx) {
  const [x0, y0, x1, y1] = padBox(c.p.pads);
  const { halfW, halfH } = c.p;
  const drilled = c.p.pads.every((q) => q.drill !== null);
  const gaps = [halfW - x1, halfH - y1, halfW + x0, halfH + y0];
  const upright = /VERTICAL/i.test(c.p.footprint) || (drilled && Math.max(...gaps) - Math.min(...gaps) < 2);
  const edge = !drilled || /EDGE/i.test(c.p.footprint);
  if (upright) {
    const { s, p } = c;
    const [cx, cy] = [(x0 + x1) / 2, (y0 + y1) / 2];
    s.prism(M("gold"), cx, cy, 0.25, 2, [6.35, 6.35]);
    coax(c, cx, cy, 2, 9.5);
    for (const q of p.pads) lead(c, q, M("gold"), 0.4, Math.hypot(q.x - cx, q.y - cy) < 0.5 ? 0.9 : 1.2, Math.hypot(q.x - cx, q.y - cy) >= 0.5);
    return;
  }
  const t = mouthDown(c);
  const { s, p } = t;
  const cx = mean([Math.min(...p.pads.map((q) => q.x)), Math.max(...p.pads.map((q) => q.x))]);
  const front = Math.min(...p.pads.map((q) => q.y - q.sy / 2));
  // On an edge-launch part the axis is in the middle of the board; the flange stands against its edge.
  const axis = edge ? -t.board / 2 : 3.4;
  const face = edge ? front - 0.15 : front - 0.3;
  if (edge) s.prism(M("gold"), cx, face - 0.8, axis - 3.2, axis + 3.2, [9.5, 1.6]);
  else s.prism(M("gold"), cx, face + 3.2, 0.25, axis + 3.2, [6.4, 6.4]);
  s.lying(cx, edge ? face - 1.6 : face, axis, () => coax(t, 0, 0, 0, edge ? 8 : 9));
  for (const q of p.pads) {
    const centre = Math.abs(q.x - cx) < 0.4;
    if (q.drill !== null) {
      lead(t, q, M("gold"), 0.4, centre ? 0.9 : 1.2, !centre);
      continue;
    }
    // Centre contact and ground legs: bars on the pads, joined to the flange.
    const wide = Math.min(centre ? 0.8 : 1.1, q.sx * 0.75);
    const top = centre ? 0.5 : 0.9;
    const [a, b] = [q.y - q.sy / 2 + 0.1, q.y + q.sy / 2 - 0.4];
    s.prism(M("gold"), q.x, (a + b) / 2, 0, top, [wide, b - a]);
    s.prism(M("gold"), q.x, (face + a) / 2, CLEAR, top, [wide, a - face + 0.02]);
    if (!centre) s.prism(M("gold"), q.x, (face + b) / 2, axis * 2 - 0.9, axis * 2 - 0.06, [wide, b - face]);
  }
}

/** Threaded coax barrel along +z with its insulator and centre contact. */
function coax(c: Ctx, cx: number, cy: number, z0: number, z1: number) {
  const { s } = c;
  thread(c, M("gold"), cx, cy, z0, z1, 3.18, 2.3);
  s.cylinder(M("white"), cx, cy, z1 - 2.05, 2.28, 1.1, 2.28, 24);
  s.cylinder(M("gold"), cx, cy, z1 - 1.2, 0.62, 0.7, 0.62, 12);
}

/** Right-angle or upright BNC jack: body block, barrel, two bayonet lugs. */
export function bnc(c: Ctx) {
  const upright = /VERTICAL/i.test(c.p.footprint);
  const t = upright ? c : mouthDown(c);
  const { s, p, h } = t;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const cx = (x0 + x1) / 2;
  const barrel = (len: number) => {
    s.cylinder(M("steel"), 0, 0, 0, 6.3, 1.6, 6.3, 32);
    s.lathe(M("steel"), 0, 0, [[4.8, 1.6], [4.8, len], [4.1, len], [4.1, len - 6], [0, len - 6]], 32);
    s.lathe(M("white"), 0, 0, [[2.4, len - 6], [2.4, len - 1.4], [0.9, len - 1.4], [0.9, len - 3]], 24);
    s.cylinder(M("gold"), 0, 0, len - 6, 0.7, 4.2, 0.7, 12);
    // Bayonet lugs, 5 mm behind the rim.
    for (const e of [-1, 1]) s.rod(M("steel"), e > 0 ? 4.6 : -5.6, e > 0 ? 5.6 : -4.6, 0, len - 5, 0.95, 12);
  };
  const size = 14.2;
  if (upright) {
    s.prism(M("steel"), cx, (y0 + y1) / 2, 0.3, 3, [size, size]);
    s.within(new THREE.Matrix4().makeTranslation(cx, (y0 + y1) / 2, 3), () => barrel(12));
  } else {
    const top = Math.max(h, size);
    const back = Math.min(p.halfH - 0.3, y1 + 1.5);
    const face = Math.max(back - size, -p.halfH + 6);
    s.rounded(M("plastic"), cx, (back + face) / 2, 0.3, size, back - face, top - 0.3, 0.6);
    const len = clamp(face + p.halfH - 0.3, 12, 21);
    s.lying(cx, face, top / 2, () => barrel(len));
  }
  for (const q of p.pads) foot(t, q, M("tin"), 0.5, 0.75, 1.6);
}

/** U.FL / MHF micro coax receptacle. */
export function coaxMini(c: Ctx) {
  const { s, p, h } = c;
  const signal = p.pads.reduce((a, b) => (area(b) < area(a) ? b : a));
  const rest = p.pads.filter((q) => q !== signal);
  const [cx, cy] = [mean(rest.map((q) => q.x)), mean(rest.map((q) => q.y))];
  s.prism(M("white"), cx, cy, CLEAR, h * 0.3, [2.6, 2.6]);
  s.lathe(M("gold"), cx, cy, [[1, h * 0.28], [1, h], [0.82, h], [0.82, h * 0.3]], 28);
  s.cylinder(M("gold"), cx, cy, h * 0.28, 0.25, h * 0.55, 0.22, 12);
  for (const q of p.pads) foot(c, q, M("gold"), 0.12, 0.8);
}

/** Wire-loop test point in its coloured bead. */
export function testpoint(c: Ctx) {
  const { s, p, h } = c;
  const [cx, cy] = [mean(p.pads.map((q) => q.x)), mean(p.pads.map((q) => q.y))];
  s.cylinder(/BLACK|5001/i.test(`${p.footprint} ${p.value}`) ? M("epoxy") : M("red"), cx, cy, 0.1, 1.25, 1.4, 1.1, 20);
  s.extrudeY(M("tin"), arch(cx, 1.4, 0.9, h - 1.4), cy - 0.2, cy + 0.2);
  for (const q of p.pads) foot(c, q, M("tin"), 0.3, 0.7, 0.8);
}
/** Inverted U of wire in (x, z). */
function arch(cx: number, z0: number, r: number, height: number): THREE.Shape {
  const s = new THREE.Shape();
  const top = z0 + Math.max(height - r, 0.1);
  s.moveTo(cx - r, z0);
  s.lineTo(cx - r + 0.4, z0);
  s.lineTo(cx - r + 0.4, top);
  s.absarc(cx, top, r - 0.4, Math.PI, 0, true);
  s.lineTo(cx + r - 0.4, z0);
  s.lineTo(cx + r, z0);
  s.lineTo(cx + r, top);
  s.absarc(cx, top, r, 0, Math.PI, false);
  return s;
}

/** Cable-lug terminal: bolt, washer and nut in a plated hole. */
export function lug(c: Ctx) {
  const { s, p, h } = c;
  const [q] = p.pads;
  const d = (q.drill ?? 3) * 0.93;
  const washer = Math.min(q.sx * 0.95, d * 2.1);
  s.cylinder(M("tin"), q.x, q.y, 0, washer / 2, 0.6, washer / 2, 32);
  s.cylinder(M("brass"), q.x, q.y, 0.6, d * 0.95, 0.9, d * 0.95, 32);
  s.extrude(M("steel"), hexagon(q.x, q.y, d * 1.75), 1.5, Math.max(d * 0.7, 1.5));
  const end = c.board + 0.8 * d + 1.6;
  s.cylinder(M("steel"), q.x, q.y, -end, d * 0.46, end + Math.max(h, 1.6 + d * 0.7), d * 0.46, 20);
  s.extrude(M("steel"), hexagon(q.x, q.y, d * 1.75), -c.board - 0.05 - 0.8 * d, 0.8 * d);
}

/** Threaded standoff soldered into or onto the board. */
export function standoff(c: Ctx) {
  const { s, p, h } = c;
  const [cx, cy] = [mean(p.pads.map((q) => q.x)), mean(p.pads.map((q) => q.y))];
  const bore = p.pads[0].drill ?? 3;
  const wall = Math.min(2 * Math.min(p.halfW, p.halfH) - 0.4, bore * 1.9);
  const hex = hexagon(cx, cy, wall);
  const hole = new THREE.Path();
  hole.absarc(cx, cy, bore * 0.38, 0, 2 * Math.PI, true);
  hex.holes.push(hole);
  s.extrude(M("brass"), hex, 0, h);
}
