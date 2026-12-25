// Board solids for the 3D viewer (ADR-0086): faces, routed and drilled walls, pads and silkscreen, all
// merged. Input is PCB millimetres (y up); output is viewer world space (x, height, -y).
import * as THREE from "three";
import type { Bounds } from "./boardPaint";
import type { SceneHole, ScenePad, SceneSilk } from "./scene";

export type Loop = readonly (readonly [number, number])[];

const area = (l: Loop) => l.reduce((a, [x, y], i) => a + x * l[(i + 1) % l.length][1] - l[(i + 1) % l.length][0] * y, 0) / 2;
/** Without repeated points (the triangulator needs that) and wound counter-clockwise or clockwise. */
function wound(l: Loop, ccw: boolean): [number, number][] {
  const c = l.filter(([x, y], i) => Math.hypot(x - l[(i + 1) % l.length][0], y - l[(i + 1) % l.length][1]) > 1e-6).map(([x, y]): [number, number] => [x, y]);
  return area(c) > 0 === ccw ? c : c.reverse();
}

function geometry(position: number[], normal: number[], uv?: number[]): THREE.BufferGeometry {
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute(position, 3));
  g.setAttribute("normal", new THREE.Float32BufferAttribute(normal, 3));
  if (uv) g.setAttribute("uv", new THREE.Float32BufferAttribute(uv, 2));
  return g;
}

/** A flat face at height `h`, looking up or down. UVs span `bounds`, first texture row = upper edge. */
export function faceGeometry(outline: Loop, holes: readonly Loop[], bounds: Bounds, h: number, up: boolean): THREE.BufferGeometry {
  const rings = [wound(outline, true), ...holes.filter((l) => l.length >= 3).map((l) => wound(l, false))];
  const pts = rings.flat();
  const [contour, ...inner] = rings.map((r) => r.map(([x, y]) => new THREE.Vector2(x, y)));
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];
  const [x0, y0, x1, y1] = bounds;
  for (const [a, b, c] of THREE.ShapeUtils.triangulateShape(contour, inner)) {
    // The triangulator gives no winding guarantee; order every triangle for the wanted side.
    const ccw = area([pts[a], pts[b], pts[c]]) > 0;
    for (const i of ccw === up ? [a, b, c] : [a, c, b]) {
      const [x, y] = pts[i];
      position.push(x, h, -y);
      normal.push(0, up ? 1 : -1, 0);
      uv.push((x - x0) / Math.max(x1 - x0, 1e-6), (y1 - y) / Math.max(y1 - y0, 1e-6));
    }
  }
  return geometry(position, normal, uv);
}

/**
 * Vertical walls along closed loops. A counter-clockwise loop faces outward (board edge), a clockwise
 * one inward (cut-outs and drilled holes). Shallow corners are shaded smooth. V runs bottom to top,
 * U is millimetres along the loop.
 */
export function wallGeometry(loops: readonly { points: Loop; outward: boolean; y0: number; y1: number }[]): THREE.BufferGeometry {
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];
  for (const { points, outward, y0, y1 } of loops) {
    const l = wound(points, outward);
    const n = l.length;
    const face = l.map(([x, y], i) => {
      const [dx, dy] = [l[(i + 1) % n][0] - x, l[(i + 1) % n][1] - y];
      const d = Math.hypot(dx, dy) || 1;
      return [dy / d, -dx / d, d];
    });
    const corner = (i: number, j: number) => {
      // Normal at the joint of faces i and j, as seen from face i.
      const [a, b] = [face[i], face[j]];
      if (a[0] * b[0] + a[1] * b[1] < 0.7) return a;
      const d = Math.hypot(a[0] + b[0], a[1] + b[1]) || 1;
      return [(a[0] + b[0]) / d, (a[1] + b[1]) / d];
    };
    let u = 0;
    l.forEach(([ax, ay], i) => {
      const [bx, by] = l[(i + 1) % n];
      const na = corner(i, (i + n - 1) % n);
      const nb = corner(i, (i + 1) % n);
      const v = u + face[i][2];
      for (const [x, y, h, m, s] of [[ax, ay, y0, na, u], [bx, by, y0, nb, v], [bx, by, y1, nb, v], [ax, ay, y0, na, u], [bx, by, y1, nb, v], [ax, ay, y1, na, u]] as [number, number, number, number[], number][]) {
        position.push(x, h, -y);
        normal.push(m[0], 0, -m[1]);
        uv.push(s, h === y1 ? 1 : 0);
      }
      u = v;
    });
  }
  return geometry(position, normal, uv);
}

export function circle(x: number, y: number, r: number, segments = r > 0.4 ? 32 : 16): [number, number][] {
  return Array.from({ length: segments }, (_, i) => [x + r * Math.cos((2 * Math.PI * i) / segments), y + r * Math.sin((2 * Math.PI * i) / segments)]);
}

/** Outline of a pad: rectangles get a small corner radius, ovals become stadiums. */
export function padLoop(p: Omit<ScenePad, "layer">): [number, number][] {
  const [hx, hy] = [p.sx / 2, p.sy / 2];
  if (p.shape === "circle") return circle(p.x, p.y, Math.min(hx, hy), 32);
  const r = p.shape === "oval" ? Math.min(hx, hy) : Math.min(0.06, hx * 0.3, hy * 0.3);
  const n = p.shape === "oval" ? 10 : 3;
  const out: [number, number][] = [];
  ([[1, 1], [-1, 1], [-1, -1], [1, -1]] as const).forEach(([sx, sy], q) => {
    for (let i = 0; i <= n; i++) {
      const a = (q + i / n) * (Math.PI / 2);
      out.push([p.x + sx * (hx - r) + r * Math.cos(a), p.y + sy * (hy - r) + r * Math.sin(a)]);
    }
  });
  return out;
}

/** Edge of a drilled hole or routed slot. */
export const holeLoop = (h: SceneHole): Loop => (h.slot ? padLoop({ shape: "oval", x: h.x, y: h.y, sx: h.slot[0], sy: h.slot[1] }) : circle(h.x, h.y, h.d / 2));

/** Joins non-indexed geometries of the same layout. */
function join(gs: THREE.BufferGeometry[]): THREE.BufferGeometry {
  const read = (name: "position" | "normal") => gs.flatMap((g) => Array.from(g.getAttribute(name).array));
  const out = geometry(read("position"), read("normal"));
  gs.forEach((g) => g.dispose());
  return out;
}

/** Height of the plated finish above the solder mask, and of the ink above it, mm. */
export const PAD_RISE = 0.02;
export const SILK_RISE = 0.015;

/** Exposed pads of one side as thin metal plates with their drills open; null when there are none. */
export function padGeometry(pads: readonly ScenePad[], holes: readonly SceneHole[], surface: number, up: boolean): THREE.BufferGeometry | null {
  if (pads.length === 0) return null;
  const drilled = new Map(holes.filter((h) => !h.via).map((h) => [`${h.x.toFixed(3)},${h.y.toFixed(3)}`, h]));
  const top = surface + (up ? PAD_RISE : -PAD_RISE);
  const none: Bounds = [0, 0, 1, 1];
  const parts: THREE.BufferGeometry[] = [];
  const rims: { points: Loop; outward: boolean; y0: number; y1: number }[] = [];
  for (const p of pads) {
    const hole = drilled.get(`${p.x.toFixed(3)},${p.y.toFixed(3)}`);
    // An unplated hole has eaten its pad.
    if (hole && !hole.plated) continue;
    const loop = padLoop(p);
    parts.push(faceGeometry(loop, hole ? [holeLoop(hole)] : [], none, top, up));
    rims.push({ points: loop, outward: true, y0: Math.min(surface, top), y1: Math.max(surface, top) });
  }
  if (parts.length === 0) return null;
  return join([...parts, wallGeometry(rims)]);
}

/** Silkscreen strokes of one side as flat round-ended ink at their true width; null when there are none. */
export function silkGeometry(strokes: readonly SceneSilk[], surface: number, up: boolean): THREE.BufferGeometry | null {
  if (strokes.length === 0) return null;
  const h = surface + (up ? SILK_RISE : -SILK_RISE);
  const position: number[] = [];
  const normal: number[] = [];
  const caps = 6;
  for (const s of strokes) {
    const r = s.width / 2;
    const a = Math.atan2(s.by - s.ay, s.bx - s.ax);
    const loop: [number, number][] = [];
    for (const [x, y, from] of [[s.bx, s.by, a - Math.PI / 2], [s.ax, s.ay, a + Math.PI / 2]])
      for (let i = 0; i <= caps; i++) loop.push([x + r * Math.cos(from + (i * Math.PI) / caps), y + r * Math.sin(from + (i * Math.PI) / caps)]);
    for (let i = 1; i < loop.length - 1; i++)
      for (const [x, y] of up ? [loop[0], loop[i], loop[i + 1]] : [loop[0], loop[i + 1], loop[i]]) {
        position.push(x, h, -y);
        normal.push(0, up ? 1 : -1, 0);
      }
  }
  return geometry(position, normal);
}
