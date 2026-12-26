// Switches, relays, buzzers, battery and fuse holders, transformers, chokes, trimmers, heat sinks, shield cans.
import * as THREE from "three";
import { boxOfPts, inPoly, polyEdgeDist } from "../../render/geometry";
import { namedBody, SHEET } from "../classify";
import { roundedRect } from "../solid";
import { alongPads, area, clamp, CLEAR, fitted, foot, HALF, lead, leadWidth, M, mean, outline, padBox, spread, turned, wideRow, type Ctx } from "./kit";

/** Body plan of a box-like part: the size in the name, else the courtyard less its clearance. */
const plan = (c: Ctx): [number, number] => {
  const said = namedBody(c.p.footprint);
  const room: [number, number] = [2 * c.p.halfW - 0.5, 2 * c.p.halfH - 0.5];
  if (!said) return [Math.max(room[0], 1), Math.max(room[1], 1)];
  const [a, b] = fitted(said, c.p.pads);
  return [Math.min(a, Math.max(room[0], 1)), Math.min(b, Math.max(room[1], 1))];
};

export function tactile(c: Ctx) {
  const { s, p, h } = c;
  const said = namedBody(p.footprint) ?? (/(\d(?:\.\d+)?)x(\d(?:\.\d+)?)/i.exec(p.footprint)?.slice(1, 3).map(Number) as [number, number] | undefined);
  const w = said && said[0] >= 2 ? said[0] : clamp(2 * Math.min(p.halfW, p.halfH) * 0.9, 2.5, 12);
  const base = Math.min(3.4, h * 0.72);
  s.rounded(M("plastic"), 0, 0, CLEAR, w, w, base - 0.1 - CLEAR, 0.15);
  s.prism(M("steel"), 0, 0, base - 0.12, base + 0.08, [w * 0.97, w * 0.97]);
  for (const x of [-1, 1]) for (const y of [-1, 1]) s.sphere(M("steel"), x * w * 0.37, y * w * 0.37, base + 0.08, w * 0.055, 0.5);
  s.cylinder(M("plastic"), 0, 0, base, w * 0.29, Math.max(h - base, 0.4), w * 0.28, 32);
  const alongX = spread(p.pads.map((q) => Math.abs(q.x))) <= spread(p.pads.map((q) => Math.abs(q.y))) ? Math.abs(p.pads[0].x) >= Math.abs(p.pads[0].y) : false;
  for (const pad of p.pads) {
    // Leads leave the side of the case and turn down to the pad.
    const [out, side, angle] = alongX ? [Math.abs(pad.x), pad.y, pad.x >= 0 ? 0 : Math.PI] : [Math.abs(pad.y), pad.x, pad.y >= 0 ? HALF : -HALF];
    const [len, wid] = alongX ? [pad.sx, pad.sy] : [pad.sy, pad.sx];
    const at = (line: [number, number][], width: number) => s.strip(M("tin"), line, 0.2, width, alongX ? 0 : side, alongX ? side : 0, angle);
    const width = Math.min(0.7, wid * 0.7);
    if (pad.drill !== null) {
      if (out > w / 2 - 0.1) at([[w / 2 - 0.15, 0.9], [out, 0.9], [out, 0.1]], width);
      lead(c, pad, M("tin"), 0.3, 0.7, true);
    } else {
      const [heel, toe] = [Math.max(out - len / 2 + 0.05, w / 2 + 0.15), out + len / 2 - 0.12];
      if (toe - heel > 0.2) at([[w / 2 - 0.15, 0.8], [Math.max(w / 2 + 0.05, heel - 0.2), 0.8], [heel, 0.105], [toe, 0.105]], width);
      else foot(c, pad, M("tin"), 0.2, 0.7);
    }
  }
}

/** Slide or toggle switch: metal can with its actuator in a slot. */
export function slideSwitch(c: Ctx) {
  const t = turned(c, wideRow(c.p.pads) ? 0 : HALF);
  const { s, p, h } = t;
  const [w, d] = plan(t);
  const can = h * 0.72;
  s.prism(M("plastic"), 0, 0, CLEAR, 0.6, [w * 0.98, d * 0.98]);
  s.rounded(M("steel"), 0, 0, 0.4, w, d, can - 0.4, 0.15);
  s.prism(M("cavity"), 0, 0, can, can + 0.004, [w * 0.5, d * 0.42]);
  s.prism(M("plastic"), -w * 0.12, 0, can, h, [w * 0.22, d * 0.36]);
  for (const q of p.pads) foot(t, q, M("tin"), 0.45, 0.75, 0.9);
}

/** DIP switch: a coloured block with one slider per position. */
export function dipSwitch(c: Ctx) {
  // Positions run along x once the two rows of pins are above and below.
  const rows = new Set(c.p.pads.map((q) => Math.round(q.y * 5))).size;
  const u = turned(c, rows <= 2 ? 0 : HALF);
  const { s, p } = u;
  const h = c.h - 0.5;
  const n = Math.max(1, Math.round(p.pads.length / 2));
  const xs = [...new Set(p.pads.map((q) => Math.round(q.x * 100) / 100))].sort((a, b) => a - b);
  const pitch = xs.length > 1 ? (xs[xs.length - 1] - xs[0]) / (xs.length - 1) : 2.54;
  const [w, d] = [n * pitch + 0.8, Math.min(2 * p.halfH - 0.6, 7.6 + 2)];
  s.prism(M(/BLUE/i.test(p.footprint) ? "blue" : "red"), 0, 0, Math.max(CLEAR, 0.3), h, [w, d]);
  for (const x of xs) {
    s.prism(M("cavity"), x, 0, h, h + 0.004, [pitch * 0.45, d * 0.42]);
    s.prism(M("white"), x, -d * 0.1, h - 0.1, h + 0.5, [pitch * 0.38, d * 0.18]);
  }
  for (const q of p.pads) foot(u, q, M("tin"), 0.4, 0.75, 0.6);
}

/** Sealed box part standing on its pins: relay, or a transformer without a known core. */
export function relay(c: Ctx) {
  const { s, p, h } = c;
  const [w, d] = plan(c);
  s.rounded(M(/SONGLE|SRD|BLUE/i.test(`${p.footprint} ${p.component}`) ? "blue" : "plastic"), 0, 0, 0.3, w, d, h - 0.3, 0.4);
  for (const x of [-1, 1]) for (const y of [-1, 1]) s.prism(M("plastic"), x * (w / 2 - 1), y * (d / 2 - 1), CLEAR, 0.4, [1, 1]);
  s.mark({ text: "part", x: 0, y: 0, z: h, w: Math.max(w, d) * 0.7, h: Math.min(w, d) * 0.16, angle: d > w ? HALF : 0, ink: "white" });
  for (const q of p.pads) foot(c, q, M("tin"), 0.5, 0.75, 0.9);
}

export function buzzer(c: Ctx) {
  const { s, p, h } = c;
  const r = Math.min(p.halfW, p.halfH) - 0.3;
  const round = p.pads.every((q) => q.drill !== null);
  if (round) s.lathe(M("plastic"), 0, 0, [[0, 0.3], [r, 0.3], [r, h - 0.4], [r - 0.4, h], [1.2, h], [1.2, h - 0.5], [0, h - 0.5]], 40);
  else {
    const [w, d] = plan(c);
    s.rounded(M("plastic"), 0, 0, CLEAR, w, d, h - CLEAR, 0.3);
    s.cylinder(M("cavity"), 0, 0, h, Math.min(w, d) * 0.1, 0.004);
  }
  const plus = p.pads[0];
  // Polarity mark over pin 1.
  const k = Math.min(1, r * 0.2);
  const [x, y] = [clamp(plus.x, -r * 0.6, r * 0.6), clamp(plus.y, -r * 0.6, r * 0.6)];
  if (round && Math.hypot(x, y) > 1.8) {
    s.prism(M("white"), x, y, h, h + 0.006, [2 * k, 0.4 * k]);
    s.prism(M("white"), x, y, h, h + 0.006, [0.4 * k, 2 * k]);
  }
  for (const q of p.pads) foot(c, q, M("tin"), 0.5, 0.75, 0.7);
}

/** Coin-cell holder with its cell in place. */
export function battery(c: Ctx) {
  const { s, p, h } = c;
  const said = /CR ?(\d\d)(\d\d)/i.exec(`${p.footprint} ${p.component}`.replace(/[_-]/g, " "));
  const room = Math.min(2 * p.halfW, 2 * p.halfH) - 1.2;
  const r = Math.min(said ? Number(said[1]) / 2 : 10, room / 2);
  const cell = said ? Number(said[2]) / 10 : 3.2;
  const ring = new THREE.Shape();
  ring.absarc(0, 0, r + 1, 0, 2 * Math.PI, false);
  const bore = new THREE.Path();
  bore.absarc(0, 0, r + 0.15, 0, 2 * Math.PI, true);
  ring.holes.push(bore);
  s.cylinder(M("plastic"), 0, 0, CLEAR, r + 1, 0.9, r + 1, 48);
  s.extrude(M("plastic"), ring, 0.9, Math.max(h - 1.4, 1.5));
  s.lathe(M("steel"), 0, 0, [[0, 1], [r - 0.6, 1], [r, 1.5], [r, 1 + cell - 0.2], [r - 0.2, 1 + cell], [0, 1 + cell]], 48);
  // Spring contact over the cell, from the side of pad 1.
  const one = p.pads[0];
  const angle = Math.atan2(one.y, one.x);
  s.strip(M("steel"), [[r + 0.9, 0.5], [r + 0.9, cell + 1.35], [r * 0.35, cell + 1.15]], 0.25, Math.min(4, r * 0.5), 0, 0, angle);
  for (const q of p.pads) {
    const [at, along] = [Math.hypot(q.x, q.y), Math.abs(q.x) >= Math.abs(q.y)];
    const [len, wid] = along ? [q.sx, q.sy] : [q.sy, q.sx];
    const inner = at - len / 2;
    foot(c, q, M("tin"), 0.35, 0.7, 1.2);
    // Solder tab out of the holder's side, down onto its pad.
    if (q.drill === null && inner > r + 1) s.strip(M("tin"), [[r + 0.7, 0.6], [inner + 0.15, 0.6], [inner + 0.6, 0.2], [at, 0.2]], 0.3, wid * 0.7, 0, 0, Math.atan2(q.y, q.x));
  }
}

/** Leaded fuse: a 5 x 20 mm glass tube in clips, or a moulded holder. */
export function fuseTht(c: Ctx) {
  if (2 * Math.max(c.p.halfW, c.p.halfH) < 16 && c.p.pads.length === 2) {
    radialFuse(c);
    return;
  }
  const wide = wideRow(c.p.pads);
  const t = turned(c, wide ? 0 : HALF);
  const { s, p } = t;
  const [w, d] = [2 * p.halfW - 0.5, 2 * p.halfH - 0.5];
  const y = mean(p.pads.map((q) => q.y));
  const L = Math.min(20, w - 0.5);
  const r = Math.min(2.6, d * 0.4);
  const z = r + 1.4;
  s.prism(M("plastic"), 0, y, CLEAR, 1, [w, Math.min(d, 2 * r + 2)]);
  s.rod(M("glass"), -L / 2 + 4, L / 2 - 4, y, z, r * 0.94);
  s.rod(M("copper"), -L / 2 + 4, L / 2 - 4, y, z, 0.08, 6);
  for (const e of [-1, 1]) {
    s.rod(M("tin"), e > 0 ? L / 2 - 5 : -L / 2, e > 0 ? L / 2 : -L / 2 + 5, y, z, r);
    for (const side of [-1, 1]) s.prism(M("brass"), e * (L / 2 - 2.6), y + side * (r + 0.2), 0.9, z + r * 0.8, [3.4, 0.35]);
    s.prism(M("brass"), e * (L / 2 - 2.6), y, 0.95, 1.2, [3.4, 2 * r + 0.7]);
  }
  for (const q of p.pads) foot(t, q, M("tin"), 1, 0.75, 1.2);
}

/** A closed outline, counter-clockwise and without doubled corners, moved outwards by `d` (mitred). */
export function grown(ring: readonly (readonly [number, number])[], d: number): [number, number][] {
  const pts = ring.filter(([x, y], i) => Math.hypot(x - ring[(i + 1) % ring.length][0], y - ring[(i + 1) % ring.length][1]) > 1e-6);
  const area2 = pts.reduce((sum, [x, y], i) => sum + x * pts[(i + 1) % pts.length][1] - pts[(i + 1) % pts.length][0] * y, 0);
  if (area2 < 0) pts.reverse();
  const normal = ([ax, ay]: readonly [number, number], [bx, by]: readonly [number, number]) => {
    const l = Math.hypot(bx - ax, by - ay);
    return [(by - ay) / l, (ax - bx) / l];
  };
  return pts.map((p, i) => {
    const m = normal(pts[(i + pts.length - 1) % pts.length], p);
    const n = normal(p, pts[(i + 1) % pts.length]);
    const k = d / Math.max(1 + m[0] * n[0] + m[1] * n[1], 0.25);
    return [p[0] + (m[0] + n[0]) * k, p[1] + (m[1] + n[1]) * k];
  });
}

/**
 * A sheet-metal can or frame: a wall around each room, on the middle of the wall lands, and a lid of
 * its own material unless the top is open. The parts inside stay free.
 */
export function shield(c: Ctx) {
  const { s, p, h } = c;
  let rooms = p.cavity?.rooms ?? [];
  if (!rooms.length) {
    // No room stated: the wall follows the pad centres.
    const [xs, ys] = [p.pads.map((q) => q.x), p.pads.map((q) => q.y)];
    const [cx, cy] = [(Math.min(...xs) + Math.max(...xs)) / 2, (Math.min(...ys) + Math.max(...ys)) / 2];
    const [w, d] = [Math.max(spread(xs) - SHEET, 1) / 2, Math.max(spread(ys) - SHEET, 1) / 2];
    rooms = [[[cx - w, cy - d], [cx + w, cy - d], [cx + w, cy + d], [cx - w, cy + d]]];
  }
  const clear = p.cavity?.clear ?? 0;
  const top = p.openTop ? h : clear > 0 && clear < h ? clear : h - SHEET;
  const lands = p.pads.filter((q) => !rooms.some((r) => inPoly(r, q.x, q.y)));
  for (const room of rooms) {
    const box = boxOfPts(room);
    // From the room to the middle of the nearest land, but never out of the courtyard.
    const spare = Math.min(p.halfW - box.maxX, p.halfW + box.minX, p.halfH - box.maxY, p.halfH + box.minY) - SHEET;
    const gap = clamp(Math.min(...lands.map((q) => polyEdgeDist(room, q.x, q.y))) - SHEET / 2, 0, Math.max(spare, 0));
    const outer = grown(room, gap + SHEET);
    const wall = outline(outer);
    wall.holes.push(outline(grown(room, gap)));
    s.extrude(M("steel"), wall, CLEAR, top - CLEAR);
    if (!p.openTop) s.extrude(M("lid"), outline(outer), top, h - top);
  }
  // The rim that is soldered: one strip along each land.
  for (const q of lands) {
    if (q.drill !== null) foot(c, q, M("steel"), 0.3);
    else s.prism(M("steel"), q.x, q.y, 0, 0.3, q.sx >= q.sy ? [q.sx * 0.9, Math.min(SHEET, q.sy * 0.6)] : [Math.min(SHEET, q.sx * 0.6), q.sy * 0.9]);
  }
}

/** Extruded heat sink: base plate and fins. */
export function heatsink(c: Ctx) {
  const { s, p, h } = c;
  const [w, d] = [2 * p.halfW - 0.5, 2 * p.halfH - 0.5];
  const base = clamp(h * 0.18, 1, 3);
  s.prism(M("aluminium"), 0, 0, CLEAR, base, [w, d]);
  const n = clamp(Math.round(w / 2.6), 3, 24);
  for (let i = 0; i < n; i++) s.prism(M("aluminium"), -w / 2 + 0.5 + ((w - 1) * i) / (n - 1), 0, base, h, [0.9, d]);
  for (const q of p.pads) foot(c, q, M("tin"), base * 0.5, 0.75, 1.5);
}

/** Bobbin transformer: ferrite E cores around a taped winding. */
export function transformer(c: Ctx) {
  // Pin rows above and below; the core legs run along x.
  const rows = new Set(c.p.pads.map((q) => Math.round(q.y * 5))).size;
  const columns = new Set(c.p.pads.map((q) => Math.round(q.x * 5))).size;
  const t = turned(c, rows <= columns ? 0 : HALF);
  const { s, p, h } = t;
  const [w, d] = [2 * p.halfW - 0.6, 2 * p.halfH - 0.6];
  s.prism(M("plastic"), 0, 0, 0.3, h * 0.2, [w * 0.94, d]);
  s.rounded(M("tape"), 0, 0, h * 0.2, w * 0.72, d * 0.86, h * 0.62, 0.8);
  const core = outline([[-w / 2, h * 0.2], [w / 2, h * 0.2], [w / 2, h], [-w / 2, h]]);
  core.holes.push(outline([[-w * 0.37, h * 0.26], [w * 0.37, h * 0.26], [w * 0.37, h * 0.83], [-w * 0.37, h * 0.83]]));
  s.extrudeY(M("ferrite"), core, -d * 0.27, d * 0.27);
  s.mark({ text: "part", x: 0, y: 0, z: h, w: w * 0.8, h: d * 0.14, angle: 0, ink: "white" });
  for (const q of p.pads) foot(t, q, M("tin"), h * 0.1, 0.75, 0.8);
}

/** Common-mode choke: square core with two windings side by side. */
export function choke(c: Ctx) {
  const t = turned(c, wideRow(c.p.pads) ? 0 : HALF);
  const { s, p, h } = t;
  const [w, d] = plan(t);
  const k = h * 0.2;
  s.rounded(M("ferrite"), 0, 0, CLEAR, w, d, k, 0.1);
  s.rounded(M("ferrite"), 0, 0, h - k, w, d, k, 0.1);
  for (const e of [-1, 1]) s.rounded(M("ferrite"), e * (w / 2 - w * 0.07), 0, k * 0.8, w * 0.14, d, h - 1.6 * k, 0.05);
  const n = 5;
  for (const e of [-1, 1]) for (let i = 0; i < n; i++) s.rounded(M("copper"), 0, e * d * 0.23 + (i - (n - 1) / 2) * d * 0.075, k * 0.9, w * 0.7, d * 0.065, h - 1.8 * k, d * 0.03);
  for (const q of p.pads) foot(t, q, M("tin"), Math.min(0.3, k), 0.75, 0.8);
}

/** Multi-turn or single-turn trimmer. */
export function trimmer(c: Ctx) {
  const { s, p, h } = c;
  const [w, d] = plan(c);
  s.rounded(M("blue"), 0, 0, Math.max(CLEAR, 0.2), w, d, h - 0.2, 0.2);
  const long = Math.max(w, d) > 1.6 * Math.min(w, d);
  const r = long ? Math.min(w, d) * 0.22 : Math.min(w, d) * 0.3;
  const [x, y] = long ? (w > d ? [w / 2 - r - 0.5, 0] : [0, d / 2 - r - 0.5]) : [0, 0];
  s.cylinder(M(long ? "brass" : "white"), x, y, h - 0.05, r, long ? 0.8 : 0.15, r, 24);
  s.prism(M("cavity"), x, y, h + (long ? 0.75 : 0.1), h + (long ? 0.754 : 0.104), [r * 1.6, r * 0.28]);
  for (const q of p.pads) foot(c, q, M("tin"), 0.4, 0.75, 0.6);
}

/** Rotary encoder or shaft potentiometer: metal case, threaded bush and shaft. */
export function encoder(c: Ctx) {
  const { s, p, h } = c;
  const [x0, y0, x1, y1] = padBox(p.pads);
  const size = clamp(Math.min(2 * p.halfW, 2 * p.halfH) - 1, 9, 12.4);
  const big = p.pads.filter((q) => area(q) > 1.4 * Math.min(...p.pads.map(area)));
  const [cx, cy] = big.length === 2 ? [mean(big.map((q) => q.x)), mean(big.map((q) => q.y))] : [(x0 + x1) / 2, (y0 + y1) / 2];
  s.rounded(M("plastic"), cx, cy, 0.2, size, size, 4, 0.3);
  s.rounded(M("steel"), cx, cy, 3.6, size + 0.1, size + 0.1, 2.9, 0.3);
  s.cylinder(M("steel"), cx, cy, 6.4, 3.5, 5, 3.5, 28);
  const shaft = new THREE.Shape();
  shaft.absarc(cx, cy, 3, -0.93, Math.PI + 0.93, false);
  s.extrude(M("aluminium"), shaft, 11.4, Math.max(h - 11.4, 5));
  for (const q of p.pads) foot(c, q, M("tin"), 0.5, 0.75, 1);
}

/** Radial (resettable) fuse: a flat disc on two leads. */
function radialFuse(c: Ctx) {
  const { s, p, h } = c;
  alongPads(c);
  const r = clamp((h - 1) / 2, 1.5, 8);
  s.within(new THREE.Matrix4().makeTranslation(0, 0, 1), () => s.extrudeY(M("tape"), roundedRect(0, r, 2 * r, 2 * r, r * 0.6), -1.4, 1.4));
  s.place(0, 0, 0);
  for (const q of p.pads) lead(c, q, M("tin"), 1.6, leadWidth(q, 0.7));
}
