// Resistors, capacitors, inductors, fuses and crystals. Body sizes are the EIA/JEDEC case sizes.
import * as THREE from "three";
import { chipSize, ledColour, namedBody, namedDiameter } from "../classify";
import type { MaterialKey } from "../materials";
import { roundedRect } from "../solid";
import { alongPads, clamp, CLEAR, fitted, HALF, land, lead, leadWidth, M, outline, padBox, sector, turned, wideRow, type Ctx } from "./kit";

/** Real chip bodies by imperial size code: [length, width]. */
const CHIP_BODY: Record<string, [number, number]> = {
  "01005": [0.4, 0.2], "0201": [0.6, 0.3], "0402": [1, 0.5], "0603": [1.6, 0.8], "0805": [2, 1.25], "1206": [3.2, 1.6],
  "1210": [3.2, 2.5], "1812": [4.5, 3.2], "2010": [5, 2.5], "2512": [6.3, 3.2],
};

export function chip(c: Ctx) {
  const { s, p, kind, h } = c;
  const { span, padW } = alongPads(c);
  const [L, W] = CHIP_BODY[chipSize(p) ?? ""] ?? [span + 0.1, padW * 0.88];
  const cap = clamp(L * 0.17, 0.1, 0.6);
  const e = 0.012;
  if (kind === "led") {
    s.prism(M("white"), 0, 0, 0.03, h * 0.42, [L * 0.98, W * 0.96]);
    for (const d of [-1, 1]) s.prism(M("gold"), (d * (L - cap)) / 2, 0, 0, h * 0.44, [cap, W]);
    // The die shows through the clear lens.
    s.prism(M("tape"), 0, 0, h * 0.42, h * 0.5, [L * 0.16, W * 0.26]);
    s.prism(`lens:${ledColour(p).toString(16).padStart(6, "0")}` as MaterialKey, 0, 0, h * 0.42, h, [L * 0.7, W * 0.94], [L * 0.6, W * 0.84]);
    s.prism(M("substrate"), -L * 0.42, 0, h * 0.42, h * 0.45, [L * 0.05, W * 0.6]);
    return;
  }
  for (const d of [-1, 1]) s.rounded(M("tin"), (d * (L - cap)) / 2, 0, 0, cap, W + e, h, Math.min(0.06, h * 0.12));
  if (kind === "resistor") {
    s.prism(M("alumina"), 0, 0, 0.03, h * 0.86, [L - cap, W * 0.99]);
    s.prism(M("resistive"), 0, 0, h * 0.86, h * 0.97, [L - 2 * cap, W * 0.98], [L - 2.2 * cap, W * 0.92]);
    if (L >= 1.5) s.mark({ text: "code", x: 0, y: 0, z: h * 0.97, w: (L - 2 * cap) * 0.86, h: W * 0.5, angle: 0, ink: "white" });
  } else if (kind === "fuse-chip") {
    s.rounded(M("substrate"), 0, 0, 0.03, L - cap, W * 0.97, h * 0.9, Math.min(0.06, h * 0.1));
    s.prism(M("white"), 0, 0, h * 0.92, h * 0.95, [L - 2.4 * cap, W * 0.5]);
  } else s.rounded(kind === "capacitor" ? M("mlcc") : M("ferrite"), 0, 0, 0.03, L - cap, W * 0.97, h * 0.96 - 0.02, Math.min(0.08, h * 0.15));
}

/** Metal strip shunt on a land with split ends: one terminal block covers a current and a sense pad. */
export function shunt(c: Ctx) {
  const t = turned(c, wideRow(c.p.pads) ? 0 : HALF);
  const { s, h } = t;
  const [x0, y0, x1, y1] = padBox(t.p.pads);
  const [L, W] = CHIP_BODY[chipSize(c.p) ?? ""] ?? [x1 - x0 - 1, y1 - y0 - 0.15];
  const inner = Math.min(...t.p.pads.map((p) => Math.abs(p.x) - p.sx / 2));
  const cap = L / 2 - inner - 0.1;
  for (const d of [-1, 1]) s.rounded(M("tin"), d * (L / 2 - cap / 2), 0, 0, cap, W, h * 0.9, 0.05);
  s.rounded(M("epoxy"), 0, 0, CLEAR, L - 1.4 * cap, W * 0.98, h - CLEAR, 0.08);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: (L - 1.4 * cap) * 0.86, h: W * 0.32, angle: 0, ink: "white" });
}

/** Cylinder with metal end caps lying on its pads. */
export function melf(c: Ctx) {
  const { s, p } = c;
  const { span, padW } = alongPads(c);
  const [L, d] = /MICRO|0102/i.test(p.footprint) ? [2.2, 1.1] : /MINI|0204/i.test(p.footprint) ? [3.5, 1.45] : span > 4 ? [5.8, 2.2] : [span + 0.3, Math.min(padW * 0.85, span * 0.45)];
  const r = d / 2;
  const cap = L * 0.17;
  const diode = /^D/i.test(p.refdes);
  s.rod(diode ? M("red") : M("beige"), -L / 2 + cap / 2, L / 2 - cap / 2, 0, r, r * 0.94);
  for (const k of [-1, 1]) s.rod(M("tin"), k > 0 ? L / 2 - cap : -L / 2, k > 0 ? L / 2 : -L / 2 + cap, 0, r, r);
  if (diode) s.rod(M("epoxy"), -L * 0.28, -L * 0.2, 0, r, r * 0.95);
  else for (const [x, mat] of [[-0.2, "bandBrown"], [-0.07, "epoxy"], [0.06, "bandRed"], [0.2, "gold"]] as const) s.rod(mat, L * x - L * 0.03, L * x + L * 0.03, 0, r, r * 0.95);
}

export function electrolytic(c: Ctx) {
  const { s, h } = c;
  const { span, padL, padW } = alongPads(c);
  const d = namedDiameter(c.p.footprint);
  const size = d ? d + 0.3 : (namedBody(c.p.footprint)?.[0] ?? Math.min(2 * Math.min(c.p.halfW, c.p.halfH) * 0.94, span + padL * 0.7));
  const [q, k] = [size / 2, size * 0.16];
  const zb = clamp(h * 0.14, 0.4, 1);
  // Two chamfered corners mark the anode end (pin 1).
  s.extrude(M("plastic"), outline([[q, -q], [q, q], [-q + k, q], [-q, q - k], [-q, -q + k], [-q + k, -q]]), CLEAR, zb);
  for (const e of [-1, 1]) s.prism(M("tin"), e * (span / 2), 0, 0, 0.18, [padL * 0.8, padW * 0.6]);
  const r = d ? d / 2 : size * 0.47;
  const top = Math.max(h, zb + 1.2);
  s.lathe(M("aluminium"), 0, 0, [[r, zb], [r, zb + 0.5], [r * 0.95, zb + 0.75], [r, zb + 1], [r, top - 0.3], [r * 0.93, top], [0, top]]);
  // Cathode mark: a filled segment on the lid at the pin 2 side.
  const seg = new THREE.Shape();
  seg.absarc(0, 0, r * 0.9, -0.9, 0.9, false);
  s.extrude(M("sleeve"), seg, top, 0.012);
  s.mark({ text: "value", x: -r * 0.12, y: 0, z: top + 0.004, w: r * 1.1, h: r * 0.45, angle: HALF, ink: "dark" });
}

export function radialCan(c: Ctx) {
  const { s, h } = c;
  const { span } = alongPads(c);
  const d = namedDiameter(c.p.footprint);
  const r = d ? d / 2 : Math.max(Math.min(c.p.halfW, c.p.halfH) * 0.94, span * 0.62);
  s.lathe(M("sleeve"), 0, 0, [[0, 0.12], [r * 0.92, 0.12], [r, 0.4], [r, 1.2], [r * 0.95, 1.5], [r, 1.8], [r, h - 0.3], [r * 0.9, h]]);
  s.cylinder(M("aluminium"), 0, 0, h - 0.06, r * 0.9, 0.05);
  for (const a of [0, HALF]) s.prism(M("dimple"), 0, 0, h - 0.02, h, a ? [r * 0.06, r * 1.3] : [r * 1.3, r * 0.06]);
  // Negative stripe on the pin 2 side.
  s.extrude(M("stripe"), sector(0, 0, r * 0.97, r * 1.006, -0.32, 0.32), 1.9, h - 2.4);
  s.place(0, 0, 0);
  for (const pad of c.p.pads) lead(c, pad, M("tin"), 0.4, leadWidth(pad, 0.8));
}

export function powerInductor(c: Ctx) {
  const { s, p, h } = c;
  const { span, padW, padL } = alongPads(c);
  const text = `${p.footprint} ${p.component}`;
  if (p.pads[0].drill !== null) {
    // Leaded drum core in a sleeve.
    const r = Math.max(Math.min(p.halfW, p.halfH) * 0.92, span * 0.62);
    s.cylinder(M("ferrite"), 0, 0, 0.15, r, 1.2, r, 32);
    s.cylinder(M("copper"), 0, 0, 1.3, r * 0.86, Math.max(h - 2.6, 1), r * 0.86, 32);
    s.cylinder(M("ferrite"), 0, 0, Math.max(h - 1.3, 2.3), r, 1.2, r, 32);
    s.place(0, 0, 0);
    for (const pad of p.pads) lead(c, pad, M("tin"), 0.4, leadWidth(pad, 0.9));
    return;
  }
  const [L, W] = namedBody(p.footprint) ?? namedBody(p.component) ?? [span + padL * 0.55, clamp(Math.max(padW * 1.1, (span + padL * 0.55) * 0.95), 0.8, 2 * Math.max(p.halfH, p.halfW) * 0.95)];
  const outer = Math.min(L / 2 + 0.06, span / 2 + padL / 2 - 0.02);
  for (const d of [-1, 1]) {
    s.prism(M("tin"), d * (span / 2 - 0.02), 0, 0, 0.12, [padL * 0.82, padW * 0.85]);
    s.prism(M("tin"), d * (outer - 0.06), 0, 0, h * 0.4, [0.12, padW * 0.7]);
  }
  if (Math.min(L, W) < 3.8 || /SRP|IHLP|XAL|XEL|MOU?LDED|L[_ ]POWER/i.test(text)) {
    // Moulded metal powder block.
    s.rounded(M("ferrite"), 0, 0, 0.08, L, W, h - 0.08, Math.min(L, W) * 0.06);
  } else {
    // Drum core in a square shield: the round core and the air gap around it show from above.
    const r = Math.min(L, W) * 0.4;
    const shell = roundedRect(0, 0, L, W, Math.min(L, W) * 0.18);
    const bore = new THREE.Path();
    bore.absarc(0, 0, r + Math.min(L, W) * 0.035, 0, 2 * Math.PI, false);
    shell.holes.push(bore);
    s.extrude(M("ferrite"), shell, 0.1, h - 0.2);
    s.cylinder(M("copper"), 0, 0, 0.12, r * 0.94, h * 0.72, r * 0.94, 32);
    s.lathe(M("ferrite"), 0, 0, [[r, h * 0.76], [r, h - 0.05], [r - 0.1, h], [0, h]]);
  }
  s.mark({ text: "value", x: 0, y: 0, z: h, w: L * 0.6, h: W * 0.26, angle: 0, ink: "white" });
}

export function axial(c: Ctx) {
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
  const w = leadWidth(p.pads[0], 0.8) * 0.9;
  for (const angle of [0, Math.PI]) s.strip(M("tin"), [[L / 2 - 0.1, z], [span / 2, z], [span / 2, 0.1]], w * 0.7, w * 0.7, 0, 0, angle);
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 0.2, w);
}

export function disc(c: Ctx) {
  const { s, p, h } = c;
  const { span } = alongPads(c);
  // A round tablet standing on edge between its leads.
  const r = clamp((h - 0.8) / 2, 1.2, 6);
  const t = clamp(r * 0.6, 0.9, 2.6);
  s.lying(0, t / 2, 0.8 + r, () => s.lathe(M("disc"), 0, 0, [[0, 0], [r * 0.82, 0], [r * 0.95, t * 0.15], [r, t * 0.35], [r, t * 0.65], [r * 0.95, t * 0.85], [r * 0.82, t], [0, t]], 32));
  // The leads rise beside the disc and bend into it at half its height.
  const wire = Math.min(...p.pads.map((q) => leadWidth(q, 0.7)));
  for (const angle of [0, Math.PI]) s.strip(M("tin"), [[span / 2, 1.3], [span / 2, 0.8 + r * 0.7], [r * 0.6, 0.8 + r]], wire * 0.8, wire * 0.8, 0, 0, angle);
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 1.4, leadWidth(pad, 0.7));
}

/** Box film capacitor. */
export function film(c: Ctx) {
  const { s, p, h } = c;
  const { span } = alongPads(c);
  const [long, short] = [2 * Math.max(p.halfW, p.halfH) - 0.5, 2 * Math.min(p.halfW, p.halfH) - 0.5];
  const L = Math.max(long, span + 1.5);
  s.rounded(M("tape"), 0, 0, 0.3, L, short, h - 0.3, 0.2);
  s.prism(M("tape"), 0, 0, CLEAR, 0.4, [L * 0.9, short * 0.5]);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: L * 0.7, h: short * 0.4, angle: 0, ink: "dark" });
  s.place(0, 0, 0);
  for (const pad of p.pads) lead(c, pad, M("tin"), 0.5, leadWidth(pad, 0.8));
}

/** Ceramic crystal or oscillator with a metal lid. */
export function crystalSmd(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const code = /\b(\d)(\d)(\d)(\d)\b/.exec(p.footprint.replace(/[^0-9A-Za-z]+/g, " "));
  const said = namedBody(p.footprint) ?? (code ? ([Number(`${code[1]}.${code[2]}`), Number(`${code[3]}.${code[4]}`)] as [number, number]) : null);
  const [w, d] = said ? fitted(said, p.pads) : [x1 - x0 - 0.1, y1 - y0 - 0.1];
  s.prism(M("alumina"), 0, 0, 0.03, h * 0.7, [w, d]);
  s.prism(M("gold"), 0, 0, h * 0.7, h * 0.76, [w * 0.95, d * 0.94]);
  s.rounded(M("steel"), 0, 0, h * 0.72, w * 0.9, d * 0.88, h * 0.28, 0.05);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: w * 0.7, h: d * 0.24, angle: d > w ? HALF : 0, ink: "dark" });
  const one = p.pads.find((q) => q.number === "1");
  if (one && p.pads.length > 2) s.cylinder(M("dimple"), Math.sign(one.x) * w * 0.34, Math.sign(one.y) * d * 0.3, h - 0.01, Math.min(w, d) * 0.05, 0.014, Math.min(w, d) * 0.05, 16);
  // Terminals are castellated: they show on the side of the body as well as under it.
  for (const pad of p.pads) {
    const [tw, td] = [Math.min(w * 0.36, pad.sx * 0.9), Math.min(p.pads.length === 2 ? d * 0.8 : d * 0.34, pad.sy * 0.9)];
    s.prism(M("gold"), clamp(pad.x, -w / 2 + tw / 2 - 0.01, w / 2 - tw / 2 + 0.01), clamp(pad.y, -d / 2 + td / 2 - 0.01, d / 2 - td / 2 + 0.01), 0.04, h * 0.3, [tw, td]);
    land(c, pad, M("gold"), w, d);
  }
}

/** HC-49 metal can, leaded or on the plastic base of its surface-mount version. */
export function crystalCan(c: Ctx) {
  const { s, p, h } = c;
  const { span, padL, padW } = p.pads.length === 2 ? alongPads(c) : { span: 0, padL: 0, padW: 0 };
  const surface = p.pads[0].drill === null;
  const flat = p.pads.length !== 2 || p.halfW >= p.halfH;
  const hc49 = /HC.?49/i.test(p.footprint);
  const L = hc49 ? 11.05 : 2 * (flat ? p.halfW : p.halfH) * 0.9;
  const W = hc49 ? 4.65 : Math.min(2 * (flat ? p.halfH : p.halfW) * 0.9, 4.7);
  const z0 = surface ? 0.75 : 0.1;
  if (surface) {
    s.prism(M("plastic"), 0, 0, CLEAR, z0, [L + 0.35, W + 0.1]);
    for (const d of [-1, 1]) s.prism(M("tin"), d * (span / 2 + padL * 0.1), 0, 0, 0.15, [padL * 0.7, Math.min(1, padW * 0.6)]);
  }
  s.extrude(M("steel"), roundedRect(0, 0, L, W, W / 2), z0, 0.45);
  s.rounded(M("steel"), 0, 0, z0 + 0.2, L * 0.93, W * 0.82, h - z0 - 0.2, W * 0.4);
  s.mark({ text: "value", x: 0, y: 0, z: h, w: L * 0.6, h: W * 0.26, angle: 0, ink: "dark" });
  s.place(0, 0, 0);
  if (!surface) for (const pad of p.pads) lead(c, pad, M("tin"), 0.3, leadWidth(pad, 0.5));
}
