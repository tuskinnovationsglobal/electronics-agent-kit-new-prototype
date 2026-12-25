// Parametric package models generated from footprint data (ADR-0086): pad geometry, courtyard,
// package name and library height in, solids per material out. They are drawings of the package
// class, status GENERATED: never a vendor model and never used by export or clearance checks.
import * as THREE from "three";
import { chipSize, classify, drawnHeight, leadLayout, ledColour, namedBody, type Lead, type LeadLayout, type LocalPad, type PackageInput, type PackageKind } from "./classify";
import type { MaterialKey } from "./materials";
import { roundedRect, Solid, type PackageModel } from "./solid";

const HALF = Math.PI / 2;
const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

interface Ctx {
  s: Solid;
  p: PackageInput;
  kind: PackageKind;
  /** Drawn body height, mm. */
  h: number;
  /** Board thickness including outer copper, mm (through-hole leads reach past it). */
  board: number;
}
/** `Solid` methods take a plain string; this keeps the keys used here to real materials. */
const M = <K extends MaterialKey>(k: K): K => k;

/** Bounding box of the copper pads: [x0, y0, x1, y1]. */
function padBox(pads: LocalPad[]): [number, number, number, number] {
  return [
    Math.min(...pads.map((p) => p.x - p.sx / 2)),
    Math.min(...pads.map((p) => p.y - p.sy / 2)),
    Math.max(...pads.map((p) => p.x + p.sx / 2)),
    Math.max(...pads.map((p) => p.y + p.sy / 2)),
  ];
}

/** A straight through-hole lead with its solder cone on the far side. */
function lead(c: Ctx, pad: LocalPad, mat: MaterialKey, zTop: number, width: number, square = false) {
  const zEnd = -(c.board + 1.1);
  if (square) c.s.prism(mat, pad.x, pad.y, zEnd, zTop, [width * 0.7, width * 0.7], [width, width]);
  else c.s.cylinder(mat, pad.x, pad.y, zEnd, width / 2, zTop - zEnd, width / 2, 12);
  c.s.cylinder(M("solder"), pad.x, pad.y, -(c.board + 0.65), width * 0.62, 0.65, Math.min(pad.sx, pad.sy) * 0.45, 16);
}
const leadWidth = (pad: LocalPad, max: number) => clamp((pad.drill ?? 0.9) * 0.72, 0.35, max);

/** Two-pad parts are drawn along x with pin 1 at -x, then turned onto the pads. Returns the pad distance. */
function alongPads(c: Ctx): { span: number; padW: number; padL: number } {
  const [a, b] = c.p.pads;
  const angle = Math.atan2(b.y - a.y, b.x - a.x);
  c.s.place((a.x + b.x) / 2, (a.y + b.y) / 2, angle);
  const flat = Math.abs(Math.cos(angle)) > 0.7;
  return { span: Math.hypot(b.x - a.x, b.y - a.y), padW: flat ? a.sy : a.sx, padL: flat ? a.sx : a.sy };
}

/** Real chip bodies by imperial size code: [length, width]. */
const CHIP_BODY: Record<string, [number, number]> = {
  "01005": [0.4, 0.2], "0201": [0.6, 0.3], "0402": [1, 0.5], "0603": [1.6, 0.8], "0805": [2, 1.25], "1206": [3.2, 1.6],
  "1210": [3.2, 2.5], "1812": [4.5, 3.2], "2010": [5, 2.5], "2512": [6.3, 3.2],
};

function chip(c: Ctx) {
  const { s, p, kind, h } = c;
  const { span, padW } = alongPads(c);
  const [L, W] = CHIP_BODY[chipSize(p) ?? ""] ?? [span + 0.1, padW * 0.88];
  const cap = clamp(L * 0.17, 0.1, 0.6);
  const e = 0.012;
  if (kind === "led") {
    s.prism(M("alumina"), 0, 0, 0, h * 0.42, [L * 0.98, W * 0.96]);
    for (const d of [-1, 1]) s.prism(M("gold"), (d * (L - cap)) / 2, 0, 0, h * 0.44, [cap, W]);
    s.prism(`lens:${ledColour(p).toString(16).padStart(6, "0")}` as MaterialKey, 0, 0, h * 0.42, h, [L * 0.7, W * 0.94], [L * 0.6, W * 0.84]);
    s.prism(M("substrate"), -L * 0.42, 0, h * 0.42, h * 0.45, [L * 0.05, W * 0.6]);
    return;
  }
  for (const d of [-1, 1]) s.rounded(M("tin"), (d * (L - cap)) / 2, 0, 0, cap, W + e, h, Math.min(0.06, h * 0.12));
  if (kind === "resistor") {
    s.prism(M("alumina"), 0, 0, e, h * 0.86, [L - cap, W * 0.99]);
    s.prism(M("resistive"), 0, 0, h * 0.86, h * 0.97, [L - 2 * cap, W * 0.98], [L - 2.2 * cap, W * 0.92]);
    if (L >= 1.5) s.mark({ text: "code", x: 0, y: 0, z: h * 0.97, w: (L - 2 * cap) * 0.86, h: W * 0.5, angle: 0, ink: "white" });
  } else s.rounded(kind === "capacitor" ? M("mlcc") : M("ferrite"), 0, 0, e, L - cap, W * 0.97, h * 0.96, Math.min(0.08, h * 0.15));
}

/** Moulded two-lead body (tantalum, SMA/SOD diode) with J leads wrapped under it. */
function moulded(c: Ctx, body: MaterialKey) {
  const { s, p, h } = c;
  const { span, padW, padL } = alongPads(c);
  const small = /SOD|SC/i.test(p.footprint);
  const L = small ? Math.max(span - padL * 0.6, span * 0.62) : span + padL * 0.12;
  const W = clamp(padW * (small ? 1.5 : 1.35), 0.6, 2 * p.halfH);
  const z0 = 0.08;
  const mid = z0 + (h - z0) * 0.45;
  const draft = Math.min(0.12, h * 0.08);
  s.prism(body, 0, 0, z0, mid, [L - draft, W - draft], [L, W]);
  s.prism(body, 0, 0, mid, h, [L, W], [L - draft * 1.6, W - draft * 1.6]);
  const t = clamp(h * 0.09, 0.08, 0.2);
  for (const d of [0, 1]) {
    const angle = d === 0 ? Math.PI : 0;
    if (small) s.strip(M("tin"), [[L / 2 - 0.1, mid], [L / 2 + 0.12, mid], [L / 2 + 0.2, t / 2], [span / 2 + padL * 0.35, t / 2]], t, Math.min(padW * 0.65, W * 0.6), 0, 0, angle);
    else s.strip(M("tin"), [[L / 2 - 0.1, mid], [L / 2 + t * 0.7, mid], [L / 2 + t * 0.7, t / 2], [span / 2 - padL * 0.35, t / 2]], t, padW * 0.85, 0, 0, angle);
  }
  // Pin 1 is the marked end: diode cathode, tantalum anode.
  s.prism(body === "tantalum" ? M("polarity") : M("band"), -L * 0.33, 0, h - 0.02, h + 0.006, [L * 0.13, W - draft * 1.7]);
  s.mark({ text: "part", x: L * 0.08, y: 0, z: h, w: L * 0.6, h: W * 0.3, angle: 0, ink: body === "tantalum" ? "dark" : "laser" });
}

function electrolytic(c: Ctx) {
  const { s, h } = c;
  const { span, padL, padW } = alongPads(c);
  const size = namedBody(c.p.footprint)?.[0] ?? Math.min(2 * Math.min(c.p.halfW, c.p.halfH) * 0.94, span + padL * 0.7);
  const base = new THREE.Shape();
  const [q, k] = [size / 2, size * 0.16];
  // Two chamfered corners mark the anode end (pin 1).
  ([[q, -q], [q, q], [-q + k, q], [-q, q - k], [-q, -q + k], [-q + k, -q]] as const).forEach(([x, y], i) => (i ? base.lineTo(x, y) : base.moveTo(x, y)));
  const zb = clamp(h * 0.14, 0.4, 1);
  s.extrude(M("plastic"), base, 0.05, zb);
  for (const d of [-1, 1]) s.prism(M("tin"), d * (span / 2), 0, 0, 0.18, [padL * 0.8, padW * 0.6]);
  const r = size * 0.47;
  const top = Math.max(h, zb + 1);
  s.lathe(M("aluminium"), 0, 0, [[r, zb], [r, zb + 0.5], [r * 0.95, zb + 0.75], [r, zb + 1], [r, top - 0.3], [r * 0.93, top], [0, top]]);
  // Cathode mark: a filled segment on the lid at the pin 2 side.
  const seg = new THREE.Shape();
  seg.absarc(0, 0, r * 0.9, -0.9, 0.9, false);
  s.extrude(M("sleeve"), seg, top, 0.012);
  s.mark({ text: "value", x: -r * 0.12, y: 0, z: top + 0.004, w: r * 1.1, h: r * 0.45, angle: HALF, ink: "dark" });
}

function radialCan(c: Ctx) {
  const { s, h } = c;
  const { span } = alongPads(c);
  const r = Math.max(Math.min(c.p.halfW, c.p.halfH) * 0.94, span * 0.62);
  s.lathe(M("sleeve"), 0, 0, [[r * 0.92, 0.1], [r, 0.4], [r, 1.2], [r * 0.95, 1.5], [r, 1.8], [r, h - 0.3], [r * 0.9, h]]);
  s.cylinder(M("aluminium"), 0, 0, h - 0.06, r * 0.9, 0.05);
  for (const a of [0, HALF]) s.prism(M("dimple"), 0, 0, h - 0.02, h, a ? [r * 0.06, r * 1.3] : [r * 1.3, r * 0.06]);
  // Negative stripe on the pin 2 side.
  s.prism(M("stripe"), r * 0.985, 0, 1.9, h - 0.4, [r * 0.06, r * 0.5]);
  s.place(0, 0, 0);
  for (const pad of c.p.pads) lead(c, pad, M("tin"), 0.4, leadWidth(pad, 0.8));
}

function powerInductor(c: Ctx) {
  const { s, p, h } = c;
  const { span, padW, padL } = alongPads(c);
  const named = namedBody(p.footprint);
  const L = named?.[0] ?? span + padL * 0.55;
  const W = named?.[1] ?? clamp(Math.max(padW * 1.1, L * 0.95), 0.8, 2 * Math.max(p.halfH, p.halfW) * 0.95);
  for (const d of [-1, 1]) {
    s.prism(M("tin"), d * (span / 2), 0, 0, 0.12, [padL * 0.85, padW * 0.85]);
    s.prism(M("tin"), d * (L / 2 + 0.03), 0, 0, h * 0.45, [0.1, padW * 0.7]);
  }
  s.rounded(M("ferrite"), 0, 0, 0.08, L, W, h - 0.08, Math.min(L, W) * 0.08);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: L * 0.6, h: W * 0.26, angle: 0, ink: "white" });
}

function axial(c: Ctx) {
  const { s, p } = c;
  const { span } = alongPads(c);
  const diode = /^D/i.test(p.refdes);
  const r = clamp(Math.min(p.halfW, p.halfH) * 0.8, 0.7, 2.6);
  const L = Math.min(span * 0.62, r * 5.2);
  const z = r + 0.15;
  if (diode) s.rod(M("epoxy"), -L / 2, L / 2, 0, z, r);
  else {
    s.rod(M("beige"), -L / 2, L / 2, 0, z, r * 0.86);
    for (const d of [-1, 1]) s.rod(M("beige"), d > 0 ? L * 0.3 : -L / 2, d > 0 ? L / 2 : -L * 0.3, 0, z, r);
  }
  const bands: [number, MaterialKey, number][] = diode ? [[-0.34, M("band"), 1.004]] : [[-0.4, M("bandBrown"), 1.006], [-0.14, M("epoxy"), 0.87], [0.04, M("bandRed"), 0.87], [0.4, M("gold"), 1.006]];
  for (const [x, mat, k] of bands) s.rod(mat, L * x - L * 0.035, L * x + L * 0.035, 0, z, r * k);
  const w = leadWidth(p.pads[0], 0.8);
  for (const angle of [0, Math.PI]) s.strip(M("tin"), [[L / 2 - 0.1, z], [span / 2, z], [span / 2, -0.2]], w, w, 0, 0, angle);
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 0, w);
}

function disc(c: Ctx) {
  const { s, p, h } = c;
  const { span } = alongPads(c);
  const r = clamp(h / 2, 1.2, 6);
  s.rounded(M("disc"), 0, 0, 0.8, Math.max(2 * r, span * 1.1), clamp(r * 0.5, 0.9, 2.6), 2 * r, r * 0.7);
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 1.4, leadWidth(pad, 0.7));
}

/** Two-part moulded epoxy body with its parting line, pin 1 dimple and marking. */
function icBody(c: Ctx, w: number, d: number, z0: number, layout: LeadLayout | null) {
  const { s, p, h } = c;
  const draft = clamp(Math.min(w, d) * 0.035, 0.03, 0.16);
  const mid = z0 + (h - z0) * 0.5;
  s.prism(M("epoxy"), 0, 0, z0, mid, [w - draft, d - draft], [w, d]);
  s.prism(M("epoxy"), 0, 0, mid, h, [w, d], [w - draft * 1.6, d - draft * 1.6]);
  const short = Math.min(w, d);
  const one = p.pads.find((x) => x.number === "1" || x.number === "A1");
  if (one && short >= 1.2) {
    const m = clamp(short * 0.16, 0.22, 0.9);
    const r = clamp(short * 0.055, 0.08, 0.4);
    const side = (v: number, half: number) => (Math.abs(v) < half * 0.2 ? clamp(v, -half + m, half - m) : clamp(v > 0 ? half - m : -half + m, -half + m, half - m));
    s.cylinder(M("dimple"), side(one.x, w / 2), layout?.axis === "x" ? clamp(one.y, -d / 2 + m, d / 2 - m) : side(one.y, d / 2), h - 0.02, r, 0.024, r, 20);
  }
  if (short >= 1.1) s.mark({ text: "part", x: 0, y: 0, z: h, w: Math.max(w, d) * 0.72, h: clamp(short * 0.2, 0.3, 1.6), angle: d > w * 1.05 ? HALF : 0, ink: "laser" });
}

/** Per lead: distance along its direction, position across it, and the pad's sizes in those axes. */
const axisOf = ({ pad, dir }: Lead) => (dir % 2 === 0 ? { along: Math.abs(pad.x), across: pad.y, len: pad.sx, wid: pad.sy } : { along: Math.abs(pad.y), across: pad.x, len: pad.sy, wid: pad.sx });

/** Smallest distance between neighbouring leads on one side. */
function pitchOf(leads: Lead[]): number {
  let best = Infinity;
  for (const dir of [0, 1, 2, 3]) {
    const v = leads.filter((l) => l.dir === dir).map((l) => axisOf(l).across).sort((a, b) => a - b);
    for (let i = 1; i < v.length; i++) if (v[i] - v[i - 1] > 0.05) best = Math.min(best, v[i] - v[i - 1]);
  }
  return Number.isFinite(best) ? best : 1.27;
}

/** Bodies whose land pattern says little about the plastic: [lead-axis width, length]. */
const SOT_BODY: [RegExp, [number, number]][] = [
  [/T?SOT.?23|SC.?59/i, [1.6, 2.9]],
  [/SOT.?(323|353|363)|SC.?70|SC.?88/i, [1.25, 2]],
  [/SOT.?223/i, [3.5, 6.5]],
  [/SOT.?89/i, [2.5, 4.5]],
];

function gullwing(c: Ctx) {
  const { s, p, h } = c;
  const layout = leadLayout(p.pads);
  const { leads, axis } = layout;
  const pitch = pitchOf(leads);
  const named = SOT_BODY.find(([re]) => re.test(p.footprint))?.[1] ?? namedBody(p.footprint);
  /** Body half size towards the leads of the x (0) or y (1) sides. */
  const half = (a: 0 | 1): number => {
    const mine = leads.filter((l) => l.dir % 2 === a).map(axisOf);
    if (mine.length === 0) {
      const other = leads.map((l) => Math.abs(axisOf(l).across));
      const free = Math.max(...other) + pitch * 0.48;
      const lengthwise = named ? named[1] / 2 : free;
      return Math.min(lengthwise, (a === 0 ? p.halfW : p.halfH) || lengthwise);
    }
    const inner = Math.min(...mine.map((l) => l.along - l.len / 2));
    const outer = Math.max(...mine.map((l) => l.along + l.len / 2));
    const said = named ? named[axis === "quad" ? a : 0] / 2 : NaN;
    return said > inner - 0.6 && said < outer - 0.3 ? said : Math.max(inner + 0.07, 0.3);
  };
  const [hw, hd] = [half(0), half(1)];
  const z0 = clamp(h * 0.07, 0.05, 0.12);
  icBody(c, 2 * hw, 2 * hd, z0, layout);
  const t = clamp(h * 0.1, 0.1, 0.25);
  const zm = z0 + (h - z0) * 0.5;
  for (const l of leads) {
    const { along, across, len, wid } = axisOf(l);
    const body = l.dir % 2 === 0 ? hw : hd;
    const toe = Math.max(body + 0.35, along + len / 2 - Math.min(0.42, len * 0.28));
    const reach = toe - body;
    const width = wid > 1.2 ? wid * 0.88 : Math.min(wid * 0.75, pitch * 0.42);
    const line: [number, number][] = [[body - 0.15, zm], [body + reach * 0.2, zm], [body + reach * 0.42, t / 2 + 0.01], [toe, t / 2 + 0.01]];
    s.strip(M("tin"), line, t, width, l.dir % 2 === 0 ? 0 : across, l.dir % 2 === 0 ? across : 0, l.dir * HALF);
  }
}

function noLead(c: Ctx) {
  const { s, p, h } = c;
  const layout = leadLayout(p.pads);
  const [x0, y0, x1, y1] = padBox(p.pads);
  const named = namedBody(p.footprint);
  const has = (a: number) => layout.leads.some((l) => l.dir % 2 === a);
  const w = named?.[0] ?? (has(0) ? x1 - x0 - 0.35 : x1 - x0 + 0.3);
  const d = named?.[1] ?? (has(1) ? y1 - y0 - 0.35 : y1 - y0 + 0.3);
  icBody(c, Math.max(w, 0.6), Math.max(d, 0.6), 0.02, layout);
  for (const l of layout.leads) {
    const { across, wid } = axisOf(l);
    const body = (l.dir % 2 === 0 ? w : d) / 2;
    const at = (body - 0.12) * (l.dir < 2 ? 1 : -1);
    const size: [number, number] = [0.26, wid * 0.8];
    // Exposed end of the lead frame, flush with the moulding, over its solder.
    if (l.dir % 2 === 0) s.prism(M("tin"), at, across, 0, Math.min(0.22, h * 0.3), size);
    else s.prism(M("tin"), across, at, 0, Math.min(0.22, h * 0.3), [size[1], size[0]]);
  }
}

function bga(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const [w, d] = namedBody(p.footprint) ?? [x1 - x0 + 0.8, y1 - y0 + 0.8];
  const r = Math.min(...p.pads.map((q) => Math.min(q.sx, q.sy))) * 0.56;
  const zb = Math.min(r * 1.5, h * 0.35);
  // Balls far inside a big array cannot be seen: keep the outer three rings.
  const rim = p.pads.length > 160 ? 3.2 * pitchOf(leadLayout(p.pads).leads) : Infinity;
  for (const q of p.pads) if (Math.min(q.x - x0, x1 - q.x, q.y - y0, y1 - q.y) <= rim) s.sphere(M("solder"), q.x, q.y, zb / 2, r, zb / (2 * r));
  const zs = zb + (h - zb) * 0.3;
  s.prism(M("substrate"), 0, 0, zb, zs, [w, d]);
  icBody(c, w * 0.94, d * 0.94, zs, null);
}

/** RF module: board, castellations, shield can and the bare antenna end. */
function rfModule(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const [w, d] = [2 * p.halfW - 0.5, 2 * p.halfH - 0.5];
  const pcb = 0.8;
  s.prism(M("modulePcb"), 0, 0, 0.02, pcb, [w, d]);
  // The antenna is on the side where the module reaches furthest past its pads.
  const gaps = [w / 2 - x1, d / 2 - y1, x0 + w / 2, y0 + d / 2];
  const side = gaps.indexOf(Math.max(...gaps));
  const ant = gaps[side] > 2 ? gaps[side] : 0;
  const m = 0.6;
  const can = { x0: -w / 2 + m, x1: w / 2 - m, y0: -d / 2 + m, y1: d / 2 - m };
  if (ant) {
    if (side === 0) can.x1 = w / 2 - ant;
    else if (side === 1) can.y1 = d / 2 - ant;
    else if (side === 2) can.x0 = -w / 2 + ant;
    else can.y0 = -d / 2 + ant;
  }
  const [cw, cd] = [can.x1 - can.x0, can.y1 - can.y0];
  const [cx, cy] = [(can.x0 + can.x1) / 2, (can.y0 + can.y1) / 2];
  const top = Math.max(h, pcb + 0.6);
  s.rounded(M("steel"), cx, cy, pcb - 0.1, cw, cd, top - pcb + 0.1, 0.18);
  s.mark({ text: "part", x: cx, y: cy, z: top, w: cw * 0.8, h: Math.min(cd * 0.14, 1.5), angle: 0, ink: "dark" });
  for (const { pad, dir } of leadLayout(p.pads).leads) {
    const edge = dir % 2 === 0 ? w / 2 : d / 2;
    const at = edge * (dir < 2 ? 1 : -1);
    const reach = dir % 2 === 0 ? Math.abs(pad.x) + pad.sx / 2 : Math.abs(pad.y) + pad.sy / 2;
    if (reach < edge - 0.4) continue;
    if (dir % 2 === 0) s.prism(M("gold"), at, pad.y, 0, pcb + 0.01, [0.06, pad.sy * 0.7]);
    else s.prism(M("gold"), pad.x, at, 0, pcb + 0.01, [pad.sx * 0.7, 0.06]);
  }
  if (!ant) return;
  // Printed meander: fingers across the bare end, joined alternately.
  const vertical = side % 2 === 1;
  const sign = side < 2 ? 1 : -1;
  const reach = (vertical ? w : d) - 2 * m;
  const base = (vertical ? d : w) / 2 - ant;
  const n = Math.max(4, Math.round(reach / 1.3));
  const step = reach / n;
  const fin = ant - 1.4;
  const put = (u: number, v: number, su: number, sv: number) => (vertical ? s.prism(M("antenna"), u, sign * v, pcb, pcb + 0.03, [su, sv]) : s.prism(M("antenna"), sign * v, u, pcb, pcb + 0.03, [sv, su]));
  for (let i = 0; i <= n; i++) {
    const u = -reach / 2 + i * step;
    put(u, base + 0.7 + fin / 2, 0.35, fin);
    if (i < n) put(u + step / 2, base + 0.7 + (i % 2 === 0 ? fin - 0.17 : 0.17), step + 0.35, 0.35);
  }
}

function usbC(c: Ctx) {
  const { s, p } = c;
  const [w, hh, depth] = [8.94, 3.2, 7.3];
  // The signal pads sit behind the shell; the mouth faces the other way.
  const small = p.pads.filter((q) => q.drill === null);
  const rows = small.length ? small : p.pads;
  const cx = (Math.min(...rows.map((q) => q.x)) + Math.max(...rows.map((q) => q.x))) / 2;
  const back = rows.reduce((a, q) => a + q.y, 0) / rows.length;
  const others = p.pads.filter((q) => !rows.includes(q));
  const ref = others.length ? others.reduce((a, q) => a + q.y, 0) / others.length : 0;
  s.place(cx, back, back >= ref ? 0 : Math.PI);
  const y1 = -0.3;
  const ring = roundedRect(0, hh / 2, w, hh, 1.4);
  ring.holes.push(roundedRect(0, hh / 2, w - 0.6, hh - 0.6, 1.15));
  s.extrudeY(M("steel"), ring, y1 - depth, y1);
  s.extrudeY(M("plastic"), roundedRect(0, hh / 2, w - 0.6, hh - 0.6, 1.15), y1 - 1.4, y1 - 0.3);
  // The shell folds shut at the back, so only the mouth looks open.
  s.extrudeY(M("steel"), roundedRect(0, hh / 2, w - 0.5, hh - 0.5, 1.15), y1 - 0.3, y1 - 0.05);
  s.prism(M("plastic"), 0, y1 - depth / 2 - 0.4, hh / 2 - 0.35, hh / 2 + 0.35, [6.7, depth - 2]);
  for (let i = 0; i < 12; i++) {
    const x = -2.75 + i * 0.5;
    for (const z of [hh / 2 - 0.37, hh / 2 + 0.35]) s.prism(M("gold"), x, y1 - depth + 2.2, z, z + 0.02, [0.25, 2.6]);
  }
  s.place(0, 0, 0);
  for (const q of small) s.prism(M("tin"), q.x, q.y, 0, 0.12, [q.sx * 0.7, q.sy * 0.75]);
  for (const q of others) lead(c, q, M("steel"), 1.2, leadWidth(q, 0.9), true);
}

/** Pitch of a pin field: the smallest pad-to-pad distance. */
function gridPitch(pads: LocalPad[]): number {
  let best = Infinity;
  pads.forEach((a, i) => pads.slice(i + 1).forEach((b) => (best = Math.min(best, Math.hypot(a.x - b.x, a.y - b.y)))));
  return Number.isFinite(best) && best > 0.5 ? best : 2.54;
}

function header(c: Ctx) {
  const { s, p, h, kind } = c;
  const pitch = gridPitch(p.pads);
  const w = pitch * 0.25;
  const female = kind === "socket";
  const zb = female ? h : pitch;
  const k = pitch * 0.16;
  const q = pitch / 2 - 0.02;
  for (const pad of p.pads) {
    const cell = new THREE.Shape();
    ([[-q + k, -q], [q - k, -q], [q, -q + k], [q, q - k], [q - k, q], [-q + k, q], [-q, q - k], [-q, -q + k]] as const).forEach(([x, y], i) => (i ? cell.lineTo(pad.x + x, pad.y + y) : cell.moveTo(pad.x + x, pad.y + y)));
    s.extrude(M("plastic"), cell, 0.05, zb);
    if (female) s.prism(M("cavity"), pad.x, pad.y, zb + 0.05, zb + 0.06, [w * 1.7, w * 1.7]);
    const top = female ? 0.2 : Math.max(h, pitch * 1.6);
    lead(c, pad, M("gold"), top - 0.4, w, true);
    if (!female) s.prism(M("gold"), pad.x, pad.y, top - 0.4, top, [w, w], [w * 0.5, w * 0.5]);
  }
}

/** Open-topped shrouded connector around its pins. */
function shrouded(c: Ctx) {
  const { s, p, h } = c;
  const [w, d] = [2 * p.halfW * 0.94, 2 * p.halfH * 0.94];
  const t = clamp(Math.min(w, d) * 0.12, 0.4, 0.9);
  const wall = roundedRect(0, 0, w, d, 0.2);
  wall.holes.push(roundedRect(0, 0, w - 2 * t, d - 2 * t, 0.1));
  s.extrude(M("housing"), wall, 0.02, h - 0.02);
  s.prism(M("housing"), 0, 0, 0.02, h * 0.3, [w - 2 * t, d - 2 * t]);
  for (const pad of p.pads) {
    const inside = Math.abs(pad.x) < w / 2 - t && Math.abs(pad.y) < d / 2 - t;
    const z = inside ? h * 0.8 : h * 0.2;
    if (pad.drill !== null) lead(c, pad, M("tin"), z, leadWidth(pad, 0.64), true);
    else s.prism(M("tin"), pad.x, pad.y, 0, 0.15, [pad.sx * 0.8, pad.sy * 0.8]);
  }
}

function screwTerminal(c: Ctx) {
  const { s, p, h } = c;
  const [w, d] = [2 * p.halfW * 0.95, 2 * p.halfH * 0.95];
  const alongX = p.pads.length < 2 || Math.abs(p.pads[1].x - p.pads[0].x) >= Math.abs(p.pads[1].y - p.pads[0].y);
  // Drawn with the pins along x and the wire entry at -y.
  const [L, D] = alongX ? [w, d] : [d, w];
  s.place(0, 0, alongX ? 0 : HALF);
  s.prism(M("terminal"), 0, 0, 0.02, h * 0.62, [L, D]);
  s.prism(M("terminal"), 0, D * 0.04, h * 0.62, h, [L, D * 0.92], [L, D * 0.6]);
  const pitch = gridPitch(p.pads);
  for (const pad of p.pads) {
    const u = alongX ? pad.x : pad.y;
    s.prism(M("cavity"), u, -D / 2, h * 0.12, h * 0.48, [pitch * 0.62, 0.03]);
    s.prism(M("steel"), u, -D / 2, h * 0.16, h * 0.2, [pitch * 0.5, 0.05]);
    s.cylinder(M("steel"), u, D * 0.04, h - 0.02, Math.min(pitch * 0.33, D * 0.26), 0.12);
    s.prism(M("cavity"), u, D * 0.04, h + 0.1, h + 0.104, [Math.min(pitch * 0.56, D * 0.45), pitch * 0.09]);
  }
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 0.2, leadWidth(pad, 1));
}

function crystalSmd(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const code = /\b(\d)(\d)(\d)(\d)\b/.exec(p.footprint.replace(/[^0-9A-Za-z]+/g, " "));
  const [w, d] = namedBody(p.footprint) ?? (code ? [Number(`${code[1]}.${code[2]}`), Number(`${code[3]}.${code[4]}`)] : [x1 - x0 - 0.1, y1 - y0 - 0.1]);
  s.prism(M("alumina"), 0, 0, 0.02, h * 0.7, [w, d]);
  s.prism(M("gold"), 0, 0, h * 0.7, h * 0.76, [w * 0.95, d * 0.94]);
  s.rounded(M("steel"), 0, 0, h * 0.72, w * 0.9, d * 0.88, h * 0.28, 0.05);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: w * 0.7, h: d * 0.24, angle: 0, ink: "dark" });
  for (const pad of p.pads) s.prism(M("gold"), clamp(pad.x, -w / 2 + 0.3, w / 2 - 0.3), clamp(pad.y, -d / 2 + 0.25, d / 2 - 0.25), 0, h * 0.3, [0.62, 0.52]);
}

function crystalCan(c: Ctx) {
  const { s, p, h } = c;
  if (p.pads.length === 2) alongPads(c);
  const flat = p.pads.length !== 2 || p.halfW >= p.halfH;
  const L = 2 * (flat ? p.halfW : p.halfH) * 0.9;
  const W = Math.min(2 * (flat ? p.halfH : p.halfW) * 0.9, 4.7);
  s.extrude(M("steel"), roundedRect(0, 0, L, W, W / 2), 0.1, 0.45);
  s.rounded(M("steel"), 0, 0, 0.3, L * 0.93, W * 0.86, h - 0.3, W * 0.42);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: L * 0.6, h: W * 0.26, angle: 0, ink: "dark" });
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 0.3, leadWidth(pad, 0.5));
}

function tactile(c: Ctx) {
  const { s, p, h } = c;
  const w = namedBody(p.footprint)?.[0] ?? clamp(2 * Math.min(p.halfW, p.halfH) * 0.9, 2.5, 12);
  const base = Math.min(3.4, h * 0.72);
  s.rounded(M("plastic"), 0, 0, 0.05, w, w, base - 0.15, 0.15);
  s.prism(M("steel"), 0, 0, base - 0.12, base + 0.08, [w * 0.97, w * 0.97]);
  for (const x of [-1, 1]) for (const y of [-1, 1]) s.sphere(M("steel"), x * w * 0.37, y * w * 0.37, base + 0.08, w * 0.055, 0.5);
  s.cylinder(M("plastic"), 0, 0, base, w * 0.29, Math.max(h - base, 0.4), w * 0.28, 32);
  for (const pad of p.pads) {
    if (pad.drill !== null) lead(c, pad, M("tin"), 0.6, leadWidth(pad, 0.8), true);
    else s.prism(M("tin"), pad.x, pad.y, 0, 0.2, [pad.sx * 0.7, pad.sy * 0.7]);
  }
}

function ledTht(c: Ctx) {
  const { s, p, h } = c;
  const r = clamp(Math.min(p.halfW, p.halfH) * 0.8, 1.45, 2.5);
  const lens = `lens:${ledColour(p).toString(16).padStart(6, "0")}` as MaterialKey;
  const top = Math.max(h, r * 2.6);
  const n = 8;
  const dome = Array.from({ length: n + 1 }, (_, i): [number, number] => [r * Math.cos((i * HALF) / n), top - r + r * Math.sin((i * HALF) / n)]);
  const x = p.pads.reduce((a, q) => a + q.x, 0) / p.pads.length;
  const y = p.pads.reduce((a, q) => a + q.y, 0) / p.pads.length;
  s.lathe(lens, x, y, [[0, 0.6], [r * 1.16, 0.6], [r * 1.16, 1.5], [r, 1.5], ...dome.slice(0, -1), [0, top]]);
  for (const pad of p.pads) lead(c, pad, M("tin"), top * 0.45, leadWidth(pad, 0.5), true);
}

/** Unknown part: a plain moulded body inside the courtyard with its leads at the pads. */
function generic(c: Ctx) {
  const { s, p } = c;
  const [w, d] = [2 * p.halfW * 0.85, 2 * p.halfH * 0.85];
  icBody(c, Math.max(w, 0.4), Math.max(d, 0.4), 0.1, null);
  for (const pad of p.pads) {
    if (pad.drill !== null) lead(c, pad, M("tin"), 0.3, leadWidth(pad, 1));
    else s.prism(M("tin"), pad.x, pad.y, 0, 0.14, [pad.sx * 0.8, pad.sy * 0.8]);
  }
}

const BUILD: Record<Exclude<PackageKind, "none">, (c: Ctx) => void> = {
  resistor: chip,
  capacitor: chip,
  inductor: chip,
  led: chip,
  "led-tht": ledTht,
  tantalum: (c) => moulded(c, "tantalum"),
  diode: (c) => moulded(c, "epoxy"),
  electrolytic,
  "electrolytic-tht": radialCan,
  "power-inductor": powerInductor,
  axial,
  disc,
  gullwing,
  "quad-gullwing": gullwing,
  "no-lead": noLead,
  bga,
  module: rfModule,
  "usb-c": usbC,
  header,
  socket: header,
  jst: shrouded,
  terminal: screwTerminal,
  crystal: crystalSmd,
  "crystal-can": crystalCan,
  switch: tactile,
  generic,
};
/** Generators that read exactly two pads. */
const TWO_PADS = new Set<PackageKind>(["resistor", "capacitor", "inductor", "led", "tantalum", "diode", "electrolytic", "electrolytic-tht", "power-inductor", "axial", "disc"]);

/** The generator a part really uses: a two-pad drawing needs two pads. */
export function packageKind(p: PackageInput): PackageKind {
  const kind = classify(p);
  return TWO_PADS.has(kind) && p.pads.length !== 2 ? "generic" : kind;
}

/** Parts with equal keys share one model (and are instanced). */
export function packageKey(p: PackageInput, board: number): string {
  const kind = packageKind(p);
  const lens = kind === "led" || kind === "led-tht" ? ledColour(p) : 0;
  return JSON.stringify([kind, p.footprint, kind === "axial" ? p.refdes[0] : "", chipSize(p), p.height, p.halfW, p.halfH, board, lens, p.pads]);
}

/** The model of a part, or null for footprints without a body (mounting holes, fiducials, test points). */
export function buildPackage(p: PackageInput, board: number): PackageModel | null {
  const kind = packageKind(p);
  if (kind === "none") return null;
  const s = new Solid();
  BUILD[kind]({ s, p, kind, h: drawnHeight(p, kind), board });
  return s.build();
}
