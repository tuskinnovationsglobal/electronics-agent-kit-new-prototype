// Cuts drills, slots and cut-outs out of flat board shapes (outline, pads, mask openings, ink), so a hole
// is a hole in the mesh and not a painted disc. Plain polygons in PCB millimetres; no three.js here.

export type Loop = readonly (readonly [number, number])[];
type P = readonly [number, number];

/** A flat shape: its edge (counter-clockwise) and the holes that lie wholly inside it. */
export interface Plate {
  outline: Loop;
  holes: Loop[];
}

export const signedArea = (l: Loop) => l.reduce((a, [x, y], i) => a + x * l[(i + 1) % l.length][1] - l[(i + 1) % l.length][0] * y, 0) / 2;

/** Without repeated points (the triangulator needs that) and wound counter-clockwise or clockwise. */
export function wound(l: Loop, ccw: boolean): [number, number][] {
  const c = l.filter(([x, y], i) => Math.hypot(x - l[(i + 1) % l.length][0], y - l[(i + 1) % l.length][1]) > 1e-6).map(([x, y]): [number, number] => [x, y]);
  return signedArea(c) > 0 === ccw ? c : c.reverse();
}

export function inside([x, y]: P, l: Loop): boolean {
  let odd = false;
  for (let i = 0, j = l.length - 1; i < l.length; j = i++) {
    const [ax, ay] = l[i];
    const [bx, by] = l[j];
    if (ay > y !== by > y && x < ((bx - ax) * (y - ay)) / (by - ay) + ax) odd = !odd;
  }
  return odd;
}

/** Where edge `i` of the subject crosses edge `j` of the hole. */
interface Hit { i: number; t: number; j: number; u: number; at: [number, number]; enters: boolean; used: boolean }

function crossings(s: Loop, c: Loop): Hit[] {
  const out: Hit[] = [];
  for (let i = 0; i < s.length; i++) {
    const [ax, ay] = s[i];
    const [bx, by] = s[(i + 1) % s.length];
    const [dx, dy] = [bx - ax, by - ay];
    for (let j = 0; j < c.length; j++) {
      const [px, py] = c[j];
      const [qx, qy] = c[(j + 1) % c.length];
      const [ex, ey] = [qx - px, qy - py];
      const d = dx * ey - dy * ex;
      if (Math.abs(d) < 1e-15) continue;
      const t = ((px - ax) * ey - (py - ay) * ex) / d;
      const u = ((px - ax) * dy - (py - ay) * dx) / d;
      // The hole is counter-clockwise: its inside is on the left of its edges.
      if (t >= 0 && t < 1 && u >= 0 && u < 1) out.push({ i, t, j, u, at: [ax + t * dx, ay + t * dy], enters: ex * dy - ey * dx > 0, used: false });
    }
  }
  return out;
}

/**
 * `s` without `c`, both counter-clockwise, where their edges cross: one loop or several (a wide hole cuts
 * a thin stroke in two). Shapes that only touch are returned as they are.
 */
export function subtract(s: Loop, c: Loop): Loop[] {
  const hits = crossings(s, c);
  if (hits.length < 2 || hits.length % 2 === 1) return [s];
  const alongS = [...hits].sort((a, b) => a.i - b.i || a.t - b.t);
  const alongC = [...hits].sort((a, b) => a.j - b.j || a.u - b.u);
  const [n, m] = [s.length, c.length];
  const out: Loop[] = [];
  for (const start of alongS) {
    if (start.enters || start.used) continue;
    const loop: P[] = [];
    let leave = start;
    for (let guard = 0; guard <= hits.length; guard++) {
      leave.used = true;
      loop.push(leave.at);
      // Along the subject's own edge to where it runs into the hole...
      const enter = alongS[(alongS.indexOf(leave) + 1) % alongS.length];
      if (!enter.enters) return [s];
      const ahead = enter.i === leave.i && enter.t > leave.t ? 0 : (enter.i - leave.i + n) % n || n;
      for (let k = 1; k <= ahead; k++) loop.push(s[(leave.i + k) % n]);
      loop.push(enter.at);
      // ...then back along the hole's edge to where the subject comes out again.
      const next = alongC[(alongC.indexOf(enter) - 1 + alongC.length) % alongC.length];
      if (next.enters) return [s];
      const back = next.j === enter.j && next.u < enter.u ? 0 : (enter.j - next.j + m) % m || m;
      for (let k = 0; k < back; k++) loop.push(c[(enter.j - k + m) % m]);
      if (next === start) break;
      if (next.used) return [s];
      leave = next;
    }
    out.push(loop);
  }
  return out;
}

type Box = [number, number, number, number];
const boxes = new WeakMap<Loop, Box>();
function boxOf(l: Loop): Box {
  const known = boxes.get(l);
  if (known) return known;
  const b: Box = [Infinity, Infinity, -Infinity, -Infinity];
  for (const [x, y] of l) {
    if (x < b[0]) b[0] = x;
    if (y < b[1]) b[1] = y;
    if (x > b[2]) b[2] = x;
    if (y > b[3]) b[3] = y;
  }
  boxes.set(l, b);
  return b;
}
const apart = (a: Box, b: Box) => a[0] > b[2] || b[0] > a[2] || a[1] > b[3] || b[1] > a[3];

/** One hole against one plate. A hole that runs into another hole of the plate is left out: the other one stays. */
function cutOne(p: Plate, hole: Loop): Plate[] {
  if (crossings(p.outline, hole).length > 0) return subtract(p.outline, hole).map((outline) => ({ outline, holes: p.holes }));
  if (inside(p.outline[0], hole)) return [];
  if (!inside(hole[0], p.outline)) return [p];
  const box = boxOf(hole);
  const clash = p.holes.some((h) => !apart(boxOf(h), box) && (crossings(h, hole).length > 0 || inside(h[0], hole) || inside(hole[0], h)));
  return clash ? [p] : [{ outline: p.outline, holes: [...p.holes, hole] }];
}

/** Every shape with every hole that reaches it cut out. Shapes eaten whole disappear. */
export function cutPlates(shapes: readonly Loop[], holes: readonly Loop[]): Plate[] {
  const drills = holes
    .filter((h) => h.length >= 3)
    .map((h) => {
      const loop = wound(h, true);
      return { loop, box: boxOf(loop) };
    })
    .sort((a, b) => a.box[0] - b.box[0]);
  const widest = drills.reduce((w, d) => Math.max(w, d.box[2] - d.box[0]), 0);
  const out: Plate[] = [];
  for (const shape of shapes) {
    const outline = wound(shape, true);
    if (outline.length < 3) continue;
    const box = boxOf(outline);
    // First hole whose left edge could still reach the shape.
    let [lo, hi] = [0, drills.length];
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (drills[mid].box[0] < box[0] - widest) lo = mid + 1;
      else hi = mid;
    }
    const near: Loop[] = [];
    for (; lo < drills.length && drills[lo].box[0] <= box[2]; lo++) if (!apart(drills[lo].box, box)) near.push(drills[lo].loop);
    if (near.length === 0) {
      out.push({ outline, holes: [] });
      continue;
    }
    // Holes over the edge first: they may split the shape, and the others then fall into the right piece.
    const over = new Set(near.filter((h) => crossings(outline, h).length > 0));
    let plates: Plate[] = [{ outline, holes: [] }];
    for (const h of [...over, ...near.filter((x) => !over.has(x))]) plates = plates.flatMap((p) => cutOne(p, h));
    for (const p of plates) out.push(p);
  }
  return out;
}
