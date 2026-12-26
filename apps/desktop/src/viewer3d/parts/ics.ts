// Integrated-circuit packages: gull-wing, leadless, ball and land grids, DIP and RF modules.
import * as THREE from "three";
import { leadLayout, namedBody } from "../classify";
import { area, axisOf, clamp, CLEAR, fitted, HALF, icBody, land, lead, M, mean, padBox, pinOne, pitchOf, spread, turned, wideRow, type Ctx } from "./kit";

/** Bodies whose land pattern says little about the plastic: [lead-axis width, length]. */
const SOT_BODY: [RegExp, [number, number]][] = [
  [/T?SOT.?23|SC.?59/i, [1.6, 2.9]],
  [/SOT.?(323|353|363)|SC.?70|SC.?88/i, [1.25, 2]],
  [/SOT.?(523|723)/i, [0.8, 1.6]],
  [/SOT.?563|SOT.?553/i, [1.2, 1.6]],
  [/SOT.?223/i, [3.5, 6.5]],
  [/SOT.?143/i, [1.3, 2.9]],
];

export function gullwing(c: Ctx) {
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
  const z0 = clamp(h * 0.07, CLEAR, 0.12);
  icBody(c, 2 * hw, 2 * hd, z0, layout);
  // The exposed pad of a PowerPAD package comes down to the board.
  for (const pad of layout.thermal) land(c, pad, M("tin"), 2 * hw - 0.4, 2 * hd - 0.4, z0 + 0.02);
  const t = clamp(h * 0.1, 0.1, 0.25);
  const zm = z0 + (h - z0) * 0.5;
  for (const l of leads) {
    const { along, across, len, wid } = axisOf(l);
    const body = l.dir % 2 === 0 ? hw : hd;
    const toe = Math.min(Math.max(body + 0.35, along + len / 2 - Math.min(0.42, len * 0.28)), along + len / 2 - 0.03);
    const reach = toe - body;
    const width = wid > 1.2 ? wid * 0.88 : Math.min(wid * 0.75, pitch * 0.42);
    // The sole starts inside the pad, whatever the body is.
    const heel = Math.max(body + reach * 0.42, along - len / 2 + 0.03);
    s.strip(M("tin"), [[body - 0.15, zm], [body + (heel - body) * 0.5, zm], [heel, t / 2 + 0.005], [toe, t / 2 + 0.005]], t, width, l.dir % 2 === 0 ? 0 : across, l.dir % 2 === 0 ? across : 0, l.dir * HALF);
  }
}

export function noLead(c: Ctx) {
  const { s, p, h } = c;
  const layout = leadLayout(p.pads);
  const [x0, y0, x1, y1] = padBox(p.pads);
  const has = (a: number) => layout.leads.some((l) => l.dir % 2 === a);
  const said = namedBody(p.footprint);
  const [w, d] = said ? fitted(said, p.pads) : [Math.max(has(0) ? x1 - x0 - 0.7 : x1 - x0 + 0.3, 0.6), Math.max(has(1) ? y1 - y0 - 0.7 : y1 - y0 + 0.3, 0.6)];
  icBody(c, w, d, 0.02, layout);
  for (const pad of p.pads) land(c, pad, M("tin"), w - 0.02, d - 0.02);
  const typical = [...layout.leads].map((l) => axisOf(l).wid).sort((a, b) => a - b)[Math.floor(layout.leads.length / 2)] ?? 0.3;
  const pitch = pitchOf(layout.leads);
  const zl = Math.min(0.22, h * 0.3);
  /** Exposed end of the lead frame, flush with the moulding. */
  const end = (dir: number, across: number, width: number) => {
    const at = ((dir % 2 === 0 ? w : d) / 2 - 0.12) * (dir < 2 ? 1 : -1);
    if (dir % 2 === 0) s.prism(M("tin"), at, across, 0, zl, [0.26, width]);
    else s.prism(M("tin"), across, at, 0, zl, [width, 0.26]);
  };
  for (const l of layout.leads) {
    const { along, across, len, wid } = axisOf(l);
    const body = (l.dir % 2 === 0 ? w : d) / 2;
    if (along + len / 2 < body - 0.02 || along - len / 2 > body - 0.25) continue;
    if (wid > 2 * typical && wid > 2 * pitch) {
      // One drain land that takes the row of leads opposite the source and gate leads.
      const n = Math.max(2, Math.floor((wid - typical * 0.8 + 0.05) / pitch) + 1);
      for (let i = 0; i < n; i++) end(l.dir, across + (i - (n - 1) / 2) * pitch, typical * 0.8);
    } else end(l.dir, across, wid * 0.8);
  }
}

export function bga(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const said = namedBody(p.footprint);
  const [w, d] = said ? fitted(said, p.pads) : [x1 - x0 + 0.8, y1 - y0 + 0.8];
  const r = Math.min(...p.pads.map((q) => Math.min(q.sx, q.sy))) * 0.56;
  const zb = Math.min(r * 1.5, h * 0.35);
  // Every ball is there up to 400 of them; beyond that only the outer rings can ever be seen.
  const rim = p.pads.length > 400 ? 3.2 * pitchOf(leadLayout(p.pads).leads) : Infinity;
  for (const q of p.pads) if (Math.min(q.x - x0, x1 - q.x, q.y - y0, y1 - q.y) <= rim) s.sphere(M("solder"), q.x, q.y, zb / 2, r, zb / (2 * r), p.pads.length > 64);
  if (/CSP/i.test(p.footprint)) {
    // A chip-scale package is the bare die with its balls.
    s.prism(M("silicon"), 0, 0, zb, h, [w, d]);
    pinOne(c, w, d, null);
    s.mark({ text: "part", x: 0, y: 0, z: h, w: w * 0.8, h: d * 0.2, angle: 0, ink: "laser" });
    return;
  }
  const zs = zb + (h - zb) * 0.3;
  s.prism(M("substrate"), 0, 0, zb, zs, [w, d]);
  icBody(c, w * 0.94, d * 0.94, zs, null);
}

/** Land grid: flat lands under a moulded body on its substrate. */
export function lga(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const said = namedBody(p.footprint);
  const [w, d] = said ? fitted(said, p.pads) : [x1 - x0 + 0.4, y1 - y0 + 0.4];
  for (const pad of p.pads) land(c, pad, M("gold"), w, d);
  s.prism(M("substrate"), 0, 0, 0.02, h * 0.3, [w, d]);
  icBody(c, w, d, h * 0.3, null);
}

export function dip(c: Ctx) {
  const pads = c.p.pads;
  const lines = (v: number[]) => new Set(v.map((x) => Math.round(x * 5))).size;
  const [columns, rowsOf] = [lines(pads.map((q) => q.x)), lines(pads.map((q) => q.y))];
  // Two columns of leads with pin 1 at the top left.
  const upright = columns === 2 && (rowsOf !== 2 || wideRow(pads));
  let t = turned(c, upright ? 0 : HALF);
  const one = t.p.pads.find((q) => q.number === "1");
  if (one && one.y < 0) t = turned(c, (upright ? 0 : HALF) + 2 * HALF);
  const { s, h } = t;
  const row = spread(t.p.pads.map((q) => q.x)) / 2;
  const rows = pads.length / 2;
  const [w, d] = [row > 5 ? 2 * row - 1.5 : 6.35, (rows - 1) * 2.54 + (rows <= 2 ? 2.1 : 2.2)];
  const z0 = Math.min(0.5, h * 0.12);
  const zm = z0 + (h - z0) * 0.5;
  s.prism(M("epoxy"), 0, 0, z0, zm, [w - 0.3, d - 0.3], [w, d]);
  // The top half has the pin 1 end notch cut out of it.
  const top = new THREE.Shape();
  top.moveTo(-w / 2, -d / 2);
  top.lineTo(w / 2, -d / 2);
  top.lineTo(w / 2, d / 2);
  top.lineTo(0.8, d / 2);
  top.absarc(0, d / 2, 0.8, 0, -Math.PI, true);
  top.lineTo(-w / 2, d / 2);
  s.extrude(M("epoxy"), top, zm, h - zm);
  pinOne(t, w, d, leadLayout(t.p.pads));
  s.mark({ text: "part", x: 0, y: -0.2, z: h, w: Math.max(w, d) * 0.72, h: 1.4, angle: d > w * 1.05 ? HALF : 0, ink: "laser" });
  for (const q of t.p.pads) {
    const out = Math.abs(q.x);
    // Wide shoulder down to the seating plane, narrow pin through the board.
    s.strip(M("tin"), [[w / 2 - 0.15, zm], [out, zm], [out, 0.55]], 0.25, 1.5, 0, q.y, q.x >= 0 ? 0 : Math.PI);
    lead(t, q, M("tin"), 0.7, 0.48, true);
  }
}

/** Boards whose outline is not the courtyard less its clearance: [width, depth]. */
const MODULE_BODY: [RegExp, [number, number]][] = [
  [/WROOM.?32/i, [18, 25.5]],
  [/WROVER/i, [18, 31.4]],
  [/C3.?MINI/i, [13.2, 16.6]],
];

/** RF module: board, castellations, shield can and the bare antenna end. */
export function rfModule(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const [w, d] = MODULE_BODY.find(([re]) => re.test(p.footprint))?.[1] ?? [2 * p.halfW - 0.5, 2 * p.halfH - 0.5];
  const pcb = 0.8;
  s.prism(M("modulePcb"), 0, 0, 0.02, pcb, [w, d]);
  for (const pad of p.pads) land(c, pad, M("gold"), w, d);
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
  const typical = mean(p.pads.map(area));
  for (const { pad, dir } of leadLayout(p.pads).leads) {
    const edge = dir % 2 === 0 ? w / 2 : d / 2;
    const reach = dir % 2 === 0 ? Math.abs(pad.x) + pad.sx / 2 : Math.abs(pad.y) + pad.sy / 2;
    if (reach < edge || area(pad) > 4 * typical) continue;
    const at = (edge - 0.02) * (dir < 2 ? 1 : -1);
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
