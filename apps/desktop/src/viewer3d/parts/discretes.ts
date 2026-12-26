// Diodes, transistors with a tab, TO cases and LEDs. Outline dimensions are the JEDEC/EIAJ nominal ones.
import { leadLayout, ledColour, namedBody } from "../classify";
import type { MaterialKey } from "../materials";
import { roundedRect } from "../solid";
import * as THREE from "three";
import { alongPads, area, axisOf, clamp, CLEAR, fitted, foot, HALF, icBody, lead, leadWidth, M, mean, padBox, pinOne, pitchOf, turned, type Ctx } from "./kit";

interface TwoLead {
  body: [number, number];
  /** Lead tip to lead tip. */
  tips: number;
  lead: number;
  /** Length of the soldered part. */
  foot: number;
  /** Leads folded under the body instead of spread away from it. */
  under: boolean;
}
const TWO_LEAD: [RegExp, TwoLead][] = [
  [/SOD.?523/i, { body: [1.2, 0.8], tips: 1.6, lead: 0.3, foot: 0.25, under: false }],
  [/SOD.?323/i, { body: [1.7, 1.25], tips: 2.5, lead: 0.3, foot: 0.3, under: false }],
  [/SOD.?123/i, { body: [2.7, 1.6], tips: 3.7, lead: 0.55, foot: 0.4, under: false }],
  [/SMA|214AC/i, { body: [4.3, 2.6], tips: 5.2, lead: 1.45, foot: 1.1, under: true }],
  [/SMB|214AA/i, { body: [4.4, 3.6], tips: 5.4, lead: 2.05, foot: 1.1, under: true }],
  [/SMC|214AB/i, { body: [6.9, 5.9], tips: 7.9, lead: 3, foot: 1.2, under: true }],
  [/3216/, { body: [3, 1.6], tips: 3.2, lead: 1.2, foot: 0.7, under: true }],
  [/3528/, { body: [3.3, 2.8], tips: 3.5, lead: 2.2, foot: 0.7, under: true }],
  [/6032/, { body: [5.8, 3.2], tips: 6, lead: 2.2, foot: 1.2, under: true }],
  [/7343/, { body: [7.1, 4.3], tips: 7.3, lead: 2.4, foot: 1.2, under: true }],
];

/** Moulded two-lead body: SOD and SMx diodes, tantalum and polymer capacitors. */
export function moulded(c: Ctx, body: MaterialKey) {
  const { s, p, h } = c;
  const { span, padW, padL } = alongPads(c);
  const [inner, outer] = [span / 2 - padL / 2, span / 2 + padL / 2];
  const known = TWO_LEAD.find(([re]) => re.test(p.footprint))?.[1];
  const fits = known && known.tips / 2 <= outer && known.tips / 2 - known.foot >= inner - 0.02;
  const small = /SOD|SC/i.test(p.footprint);
  const spec: TwoLead = fits
    ? known
    : {
        body: [small ? Math.max(span - padL * 0.6, span * 0.62) : span + padL * 0.12, clamp(padW * (small ? 1.5 : 1.35), 0.6, 2 * Math.min(p.halfH, p.halfW))],
        tips: small ? span + padL * 0.7 : span + padL * 0.3,
        lead: padW * 0.7,
        foot: padL * 0.5,
        under: !small,
      };
  const [L, W] = spec.body;
  const z0 = CLEAR + 0.02;
  const mid = z0 + (h - z0) * 0.45;
  const draft = Math.min(0.12, h * 0.08);
  s.prism(body, 0, 0, z0, mid, [L - draft, W - draft], [L, W]);
  s.prism(body, 0, 0, mid, h, [L, W], [L - draft * 1.6, W - draft * 1.6]);
  const t = clamp(h * 0.09, 0.08, 0.2);
  const tip = spec.tips / 2;
  for (const angle of [Math.PI, 0]) {
    const line: [number, number][] = spec.under
      ? [[L / 2 - 0.1, mid], [tip - t / 2, mid], [tip - t / 2, t / 2], [tip - spec.foot, t / 2]]
      : [[L / 2 - 0.1, mid], [L / 2 + (tip - L / 2) * 0.12, mid], [Math.max(tip - spec.foot, L / 2 + 0.02), t / 2], [tip, t / 2]];
    s.strip(M("tin"), line, t, Math.min(spec.lead, padW * 0.94), 0, 0, angle);
  }
  // Pin 1 is the marked end: diode cathode, tantalum anode.
  s.prism(body === "tantalum" ? M("polarity") : M("band"), -L * 0.33, 0, h - 0.02, h + 0.006, [L * 0.13, W - draft * 1.7]);
  s.mark({ text: "part", x: L * 0.08, y: 0, z: h, w: L * 0.6, h: W * 0.3, angle: 0, ink: body === "tantalum" ? "dark" : "laser" });
}

interface TabCase {
  /** Plastic along the leads and across them. */
  body: [number, number];
  /** Lead tip to tab end. */
  overall: number;
  /** Tab width, and how far it reaches past the plastic. */
  tab: [number, number];
  tabT: number;
  lead: number;
  foot: number;
}
const TAB_CASES: [RegExp, TabCase][] = [
  [/LFPAK|669/i, { body: [4.2, 5], overall: 6.15, tab: [4.1, 0.45], tabT: 0.25, lead: 0.45, foot: 0.6 }],
  [/SOT.?89/i, { body: [2.5, 4.5], overall: 4.1, tab: [1.6, 0.5], tabT: 0.4, lead: 0.45, foot: 0.9 }],
  [/D2.?PAK|263/i, { body: [9, 10.2], overall: 15.3, tab: [8, 1.3], tabT: 1.27, lead: 0.8, foot: 2.3 }],
  [/DPAK|252/i, { body: [6.1, 6.6], overall: 9.9, tab: [5.3, 1.05], tabT: 0.5, lead: 0.76, foot: 1.5 }],
];

/** Power case lying on its tab, with formed leads on the other side (DPAK, D2PAK, SOT-89, LFPAK). */
export function tabbed(c: Ctx) {
  const big = c.p.pads.reduce((a, b) => (area(b) > area(a) ? b : a));
  const rest = c.p.pads.filter((q) => q !== big && area(q) < area(big) * 0.6);
  const [dx, dy] = [big.x - mean(rest.map((q) => q.x)), big.y - mean(rest.map((q) => q.y))];
  const t = turned(c, Math.abs(dx) >= Math.abs(dy) ? (dx >= 0 ? 0 : 2 * HALF) : dy >= 0 ? HALF : -HALF);
  const { s, h } = t;
  const tabPad = t.p.pads.reduce((a, b) => (area(b) > area(a) ? b : a));
  const leads = t.p.pads.filter((q) => q !== tabPad && area(q) < area(tabPad) * 0.6 && q.x < tabPad.x);
  const [x0, , x1] = padBox(t.p.pads);
  const k = TAB_CASES.find(([re]) => re.test(t.p.footprint))?.[1] ?? {
    body: [(x1 - x0) * 0.6, tabPad.sy * 1.1] as [number, number], overall: x1 - x0 - 0.7, tab: [tabPad.sy * 0.85, 0.5] as [number, number], tabT: 0.4, lead: leads[0] ? leads[0].sy * 0.7 : 0.6, foot: 0.8,
  };
  const mid = (x0 + x1) / 2;
  const [tip, end] = [mid - k.overall / 2, mid + k.overall / 2];
  const [bx1, bx0] = [end - k.tab[1], end - k.tab[1] - k.body[0]];
  const flat = tabPad.x - tabPad.sx / 2 + 0.1;
  // The tab: its underside is the solder face, its end shows past the plastic.
  s.prism(M("tin"), (Math.max(bx0 + 0.3, flat) + end) / 2, tabPad.y, 0, k.tabT, [end - Math.max(bx0 + 0.3, flat), Math.min(k.tab[0], tabPad.sy * 0.96)]);
  const [cx, w, d] = [(bx0 + bx1) / 2, k.body[0], k.body[1]];
  const z0 = CLEAR;
  const zm = Math.max(h * 0.45, k.tabT + 0.1);
  const draft = clamp(h * 0.06, 0.04, 0.25);
  s.prism(M("epoxy"), cx, 0, z0, zm, [w - draft, d - draft], [w, d]);
  s.prism(M("epoxy"), cx, 0, zm, h, [w, d], [w - 2 * draft, d - 2 * draft]);
  s.mark({ text: "part", x: cx, y: 0, z: h, w: d * 0.72, h: clamp(w * 0.16, 0.3, 1.5), angle: HALF, ink: "laser" });
  const thick = clamp(h * 0.12, 0.15, 0.5);
  const run = (y: number, width: number) =>
    s.strip(M("tin"), [[-bx0 - 0.15, zm], [-bx0 + (bx0 - tip - k.foot) * 0.35, zm], [-tip - k.foot, thick / 2], [-tip, thick / 2]], thick, width, 0, y, Math.PI);
  for (const q of leads) run(q.y, Math.min(k.lead, q.sy * 0.8));
  // The cut middle lead of the two-lead cases.
  if (leads.length === 2 && k.body[1] > 6) s.prism(M("tin"), bx0 - 0.35, 0, zm - thick / 2, zm + thick / 2, [0.9, k.lead]);
  if (h < 1.6 && k.overall > 5) {
    const one = t.p.pads.find((q) => q.number === "1");
    if (one) s.cylinder(M("dimple"), bx0 + 0.7, clamp(one.y, -d / 2 + 0.6, d / 2 - 0.6), h - 0.02, 0.25, 0.024, 0.25, 20);
  }
}

/** Standing or lying TO-220 / TO-247: leads in a row, metal tab with its hole behind the plastic. */
export function tabTht(c: Ctx) {
  const [a, b] = [c.p.pads[0], c.p.pads[c.p.pads.length - 1]];
  const lying = /HORIZONTAL|TABDOWN|TAB_?DOWN/i.test(c.p.footprint);
  const wide = Math.abs(b.x - a.x) >= Math.abs(b.y - a.y);
  // Leads 1..n run left to right seen from the front, which faces -y here.
  const t = turned(c, wide ? (b.x >= a.x ? 0 : 2 * HALF) : b.y >= a.y ? HALF : -HALF);
  const { s } = t;
  const big = /247|264|3P/i.test(c.p.footprint) || Math.abs(b.x - a.x) + Math.abs(b.y - a.y) > 10;
  const [w, back, front, hole] = big ? [15.9, 2.4, -2.6, 3.6] : [10.1, 2.5, -2, 3.8];
  const tall = big ? 20.9 : 15.6;
  const h = lying ? tall + 4 : Math.max(t.h, tall + 2);
  const z1 = h - tall;
  const row = mean(t.p.pads.map((q) => q.y));
  const [cx, pins] = [mean(t.p.pads.map((q) => q.x)), t.p.pads];
  const body = () => {
    const plate = roundedRect(0, z1 + tall / 2, w - (big ? 1.6 : 0), tall - (big ? 1.4 : 0), 0.3);
    const plastic = roundedRect(0, big ? z1 + tall / 2 : z1 + 4.6, w, big ? tall : 9.2, 0.25);
    const at = big ? h - 6.1 : h - 2.8;
    for (const shape of big ? [plate, plastic] : [plate]) {
      const bore = new THREE.Path();
      bore.absarc(0, at, hole / 2, 0, 2 * Math.PI, true);
      shape.holes.push(bore);
    }
    s.extrudeY(M("tin"), plate, back - 1.3, back);
    s.extrudeY(M("epoxy"), plastic, front, big ? back - 0.4 : back - 1.2);
    for (const q of pins) {
      const x = q.x - cx;
      const pw = big ? 1.2 : 0.75;
      s.prism(M("tin"), x, 0, z1 - (big ? 2.2 : 2.6), z1 + 0.3, [pw * 1.7, 0.5]);
      s.prism(M("tin"), x, 0, 0.1, z1 - (big ? 2 : 2.4), [pw, 0.5]);
    }
  };
  if (!lying) {
    s.within(new THREE.Matrix4().makeTranslation(cx, row, 0), body);
    for (const q of pins) lead(t, q, M("tin"), 0.2, big ? 1.2 : 0.75, true);
    return;
  }
  // Tab down: the body lies on the side the courtyard reaches to, its leads bent down into the holes.
  const away = Math.abs(t.p.halfH - row) >= Math.abs(t.p.halfH + row) ? 1 : -1;
  const turn = new THREE.Matrix4().set(away, 0, 0, cx, 0, 0, away, row, 0, -1, 0, back + CLEAR, 0, 0, 0, 1);
  s.within(turn, body);
  for (const q of pins) {
    s.strip(M("tin"), [[2, back + CLEAR], [0, back + CLEAR], [0, 0.1]], 0.5, big ? 1.2 : 0.75, q.x, q.y, away * HALF);
    lead(t, q, M("tin"), 0.2, big ? 1.2 : 0.75, true);
  }
}

/** TO-92: a half-round body on three leads. */
export function to92(c: Ctx) {
  const { pads } = c.p;
  const [a, b] = [pads[0], pads[2]];
  const wide = Math.abs(b.x - a.x) >= Math.abs(b.y - a.y);
  const t = turned(c, wide ? (b.x >= a.x ? 0 : 2 * HALF) : b.y >= a.y ? HALF : -HALF);
  const { s, h } = t;
  const [cx, cy] = [mean(t.p.pads.map((q) => q.x)), mean(t.p.pads.map((q) => q.y))];
  const body = new THREE.Shape();
  // The flat faces the reader (-y) with lead 1 at the left.
  body.absarc(cx, cy, 2.4, -0.62, Math.PI + 0.62, false);
  const z0 = Math.max(h - 4.7, 1.5);
  s.extrude(M("epoxy"), body, z0, h - z0);
  for (const q of t.p.pads) lead(t, q, M("tin"), z0 + 0.2, 0.45, true);
}

export function ledTht(c: Ctx) {
  const { s, p, h } = c;
  const said = /D(\d+(?:\.\d+)?)mm/i.exec(p.footprint);
  const r = said ? clamp(Number(said[1]) / 2, 0.9, 5) : clamp(Math.min(p.halfW, p.halfH) * 0.8, 1.45, 2.5);
  const lens = `lens:${ledColour(p).toString(16).padStart(6, "0")}` as MaterialKey;
  const top = Math.max(h, r * 2.6);
  const n = 8;
  const dome = Array.from({ length: n + 1 }, (_, i): [number, number] => [r * Math.cos((i * HALF) / n), top - r + r * Math.sin((i * HALF) / n)]);
  const [x, y] = [mean(p.pads.map((q) => q.x)), mean(p.pads.map((q) => q.y))];
  s.lathe(lens, x, y, [[0, 0.6], [r * 1.16, 0.6], [r * 1.16, 1.5], [r, 1.5], ...dome.slice(0, -1), [0, top]]);
  for (const pad of p.pads) lead(c, pad, M("tin"), top * 0.45, leadWidth(pad, 0.5), true);
  // The cathode (pin 1) carries the reflector cup.
  s.cylinder(M("tin"), p.pads[0].x + (x - p.pads[0].x) * 0.6, p.pads[0].y + (y - p.pads[0].y) * 0.6, top * 0.42, r * 0.3, top * 0.12, r * 0.45, 12);
}

/** PLCC LED: white cup with a round window and two or three leads a side. */
export function ledMulti(c: Ctx) {
  const { s, p, h } = c;
  if (p.pads.some((q) => q.drill !== null)) {
    ledTht(c);
    return;
  }
  const [x0, y0, x1, y1] = padBox(p.pads);
  const layout = leadLayout(p.pads);
  const [w, d] = fitted(namedBody(p.footprint) ?? [Math.max(x1 - x0 - 0.4, 1), Math.max(y1 - y0 + 0.2, 1)], p.pads);
  s.prism(M("white"), 0, 0, CLEAR, h, [w, d], [w * 0.97, d * 0.97]);
  const r = Math.min(w, d) * 0.4;
  s.cylinder(M("tape"), 0, 0, h, r, 0.004, r, 28);
  s.cylinder(`lens:${ledColour(p).toString(16).padStart(6, "0")}` as MaterialKey, 0, 0, h + 0.004, r, 0.03, r * 0.96, 28);
  pinOne(c, w, d, layout);
  for (const l of layout.leads) {
    const { along, across, len, wid } = axisOf(l);
    const body = (l.dir % 2 === 0 ? w : d) / 2;
    const [from, to] = [along - len / 2 + 0.05, Math.min(along + len / 2 - 0.05, Math.max(body + 0.08, along))];
    s.strip(M("tin"), [[from, 0.08], [to, 0.08], [to, h * 0.45]], 0.14, Math.min(wid * 0.8, pitchOf(layout.leads) * 0.7), l.dir % 2 === 0 ? 0 : across, l.dir % 2 === 0 ? across : 0, l.dir * HALF);
  }
}

/** Unknown part: a plain moulded body inside the courtyard with its leads at the pads. Listed in the side panel. */
export function generic(c: Ctx) {
  const { p } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  // Never larger than the courtyard; a courtyard much larger than the pads says nothing about the body.
  const w = Math.max(Math.min(2 * p.halfW * 0.85, 2 * Math.max(-x0, x1) + 4), 0.4);
  const d = Math.max(Math.min(2 * p.halfH * 0.85, 2 * Math.max(-y0, y1) + 4), 0.4);
  icBody(c, w, d, 0.1, null);
  for (const pad of p.pads) foot(c, pad, M("tin"), 0.14, 0.8, 1);
}
