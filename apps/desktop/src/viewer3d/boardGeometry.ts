// Board solids for the 3D viewer (ADR-0086): faces, routed and drilled walls, mask openings and their
// lips, pads and silkscreen, all merged. Input is PCB millimetres (y up); output is viewer world space
// (x, height, -y).
import * as THREE from "three";
import { cutPlates, signedArea, wound, type Loop, type Plate } from "./boardCut";
import type { Bounds } from "./boardPaint";
import type { SceneHole, ScenePad, SceneSilk } from "./scene";

export type { Loop } from "./boardCut";

function geometry(position: number[], normal: number[], uv?: number[], color?: number[]): THREE.BufferGeometry {
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute(position, 3));
  g.setAttribute("normal", new THREE.Float32BufferAttribute(normal, 3));
  if (uv) g.setAttribute("uv", new THREE.Float32BufferAttribute(uv, 2));
  if (color) g.setAttribute("color", new THREE.Float32BufferAttribute(color, 3));
  return g;
}

const convex = (l: Loop) =>
  l.every(([ax, ay], i) => {
    const [bx, by] = l[(i + 1) % l.length];
    const [cx, cy] = l[(i + 2) % l.length];
    return (bx - ax) * (cy - by) - (by - ay) * (cx - bx) >= -1e-12;
  });

/** Counter-clockwise triangles of flat shapes, as x, y pairs. */
export function triangulate(plates: readonly Plate[]): number[] {
  const out: number[] = [];
  for (const { outline, holes } of plates) {
    if (holes.length === 0 && convex(outline)) {
      for (let i = 1; i < outline.length - 1; i++) out.push(outline[0][0], outline[0][1], outline[i][0], outline[i][1], outline[i + 1][0], outline[i + 1][1]);
      continue;
    }
    const rings = [wound(outline, true), ...holes.map((l) => wound(l, false))];
    const pts = rings.flat();
    const [contour, ...inner] = rings.map((r) => r.map(([x, y]) => new THREE.Vector2(x, y)));
    for (const [a, b, c] of THREE.ShapeUtils.triangulateShape(contour, inner)) {
      // The triangulator gives no winding guarantee.
      for (const i of signedArea([pts[a], pts[b], pts[c]]) > 0 ? [a, b, c] : [a, c, b]) out.push(pts[i][0], pts[i][1]);
    }
  }
  return out;
}

const uvOf = ([x0, y0, x1, y1]: Bounds, x: number, y: number) => [(x - x0) / Math.max(x1 - x0, 1e-6), (y1 - y) / Math.max(y1 - y0, 1e-6)];

/** Triangles as a flat mesh at height `h`, looking up or down. UVs span `bounds`, first texture row = upper edge. */
export function flatGeometry(tris: readonly number[], bounds: Bounds | null, h: number, up: boolean): THREE.BufferGeometry {
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];
  const order = up ? [0, 1, 2] : [0, 2, 1];
  for (let t = 0; t < tris.length; t += 6)
    for (const k of order) {
      const [x, y] = [tris[t + 2 * k], tris[t + 2 * k + 1]];
      position.push(x, h, -y);
      normal.push(0, up ? 1 : -1, 0);
      if (bounds) uv.push(...uvOf(bounds, x, y));
    }
  return geometry(position, normal, bounds ? uv : undefined);
}

/** A flat face with its holes open. */
export const faceGeometry = (outline: Loop, holes: readonly Loop[], bounds: Bounds, h: number, up: boolean) =>
  flatGeometry(triangulate([{ outline, holes: holes.filter((l) => l.length >= 3) }]), bounds, h, up);

export interface Wall {
  points: Loop;
  outward: boolean;
  y0: number;
  y1: number;
  /** Light left halfway down a hole, 0 to 1: a narrow deep one is dark inside. */
  dim?: number;
}
/** How much light reaches the middle of a hole of width `d` through a board of thickness `t`. */
export const holeLight = (d: number, t: number) => d / (d + 0.6 * t);

/**
 * Vertical walls along closed loops. A counter-clockwise loop faces outward (board edge), a clockwise
 * one inward (cut-outs and drilled holes). Shallow corners are shaded smooth. V runs bottom to top,
 * U is millimetres along the loop. With `shaded`, vertex colours darken holes towards their middle.
 */
export function wallGeometry(loops: readonly Wall[], shaded = false): THREE.BufferGeometry {
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];
  const color: number[] = [];
  for (const { points, outward, y0, y1, dim = 1 } of loops) {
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
    const rim = Math.min(1, dim + 0.4);
    const mid = (y0 + y1) / 2;
    const rows = shaded ? [[y0, mid, rim, dim], [mid, y1, dim, rim]] : [[y0, y1, 1, 1]];
    let u = 0;
    l.forEach(([ax, ay], i) => {
      const [bx, by] = l[(i + 1) % n];
      const na = corner(i, (i + n - 1) % n);
      const nb = corner(i, (i + 1) % n);
      const v = u + face[i][2];
      for (const [h0, h1, c0, c1] of rows)
        for (const [x, y, high, m, s] of [[ax, ay, 0, na, u], [bx, by, 0, nb, v], [bx, by, 1, nb, v], [ax, ay, 0, na, u], [bx, by, 1, nb, v], [ax, ay, 1, na, u]] as [number, number, number, number[], number][]) {
          const h = high ? h1 : h0;
          position.push(x, h, -y);
          normal.push(m[0], 0, -m[1]);
          uv.push(s, (h - y0) / (y1 - y0 || 1));
          if (shaded) color.push(...Array<number>(3).fill(high ? c1 : c0));
        }
      u = v;
    });
  }
  return geometry(position, normal, uv, shaded ? color : undefined);
}

/** Corners a circle needs so that none of its sides strays more than 2 µm: round at any zoom. */
export const segmentsFor = (r: number) => Math.min(96, Math.max(12, 4 * Math.ceil(Math.PI / Math.acos(1 - Math.min(0.002 / Math.max(r, 1e-6), 1)) / 4)));

export function circle(x: number, y: number, r: number, segments = segmentsFor(r)): [number, number][] {
  return Array.from({ length: segments }, (_, i) => [x + r * Math.cos((2 * Math.PI * i) / segments), y + r * Math.sin((2 * Math.PI * i) / segments)]);
}

/**
 * Counter-clockwise outline of a pad: rectangles get a small corner radius, ovals become stadiums.
 * `inset` moves it inwards and keeps the number of points, so two insets of a pad pair up.
 */
export function padLoop(p: Omit<ScenePad, "layer">, inset = 0): [number, number][] {
  const [hx, hy] = [p.sx / 2 - inset, p.sy / 2 - inset];
  const half = Math.min(p.sx, p.sy) / 2;
  if (p.shape === "circle") return circle(p.x, p.y, Math.min(hx, hy), segmentsFor(half));
  const r = Math.max((p.shape === "oval" ? half : Math.min(0.06, half * 0.3)) - inset, 0);
  const n = p.shape === "oval" ? segmentsFor(half) / 4 : 4;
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

/**
 * Heights above the outer copper surface, mm. The mask face is at 0; what a fab adds or uncovers lies in
 * this order, so ink under a mask opening is hidden by the opening, as it is clipped on a real board.
 */
export const LIP_RISE = 0.004;
export const SILK_RISE = 0.008;
export const OPEN_RISE = 0.013;
export const PAD_RISE = 0.02;

/** Joins non-indexed geometries of the same layout. */
function join(gs: readonly THREE.BufferGeometry[]): THREE.BufferGeometry {
  const read = (name: string, size: number) => {
    const parts = gs.map((g) => g.getAttribute(name).array as Float32Array);
    const all = new Float32Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
      all.set(p, at);
      at += p.length;
    }
    return new THREE.BufferAttribute(all, size);
  };
  const out = new THREE.BufferGeometry();
  out.setAttribute("position", read("position", 3));
  out.setAttribute("normal", read("normal", 3));
  if (gs.every((g) => g.hasAttribute("uv"))) out.setAttribute("uv", read("uv", 2));
  return out;
}

export interface Edge {
  loop: Loop;
  /** Width of the slope, mm: outwards from the loop, or inwards when negative. */
  width: number;
  /** Slope at the loop itself, away from it when positive; the far side is level. */
  lean: number;
  /** The strip's other side, point for point with a counter-clockwise `loop`, where a plain offset would cross itself. */
  far?: Loop;
}
/**
 * Rounded edges as flat strips with leaning normals: they catch the light like a slope but have no
 * height, because a 20 µm wall seen edge-on flickers through the board.
 */
export function edgeGeometry(edges: readonly Edge[], bounds: Bounds | null, h: number, up: boolean): THREE.BufferGeometry {
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];
  for (const { loop, width, lean, far: other } of edges) {
    // Cleaning the loop would drop points that `far` still has.
    const l = other ? loop : wound(loop, true);
    const n = l.length;
    const out = l.map(([x, y], i) => {
      const [p, q] = [l[(i + n - 1) % n], l[(i + 1) % n]];
      const d = Math.hypot(q[0] - p[0], q[1] - p[1]) || 1;
      return [(q[1] - p[1]) / d, -(q[0] - p[0]) / d, x, y];
    });
    const k = Math.hypot(lean, 1);
    const put = (i: number, far: boolean) => {
      const [nx, ny, x, y] = out[i];
      const [px, py] = !far ? [x, y] : other ? other[i] : [x + nx * width, y + ny * width];
      position.push(px, h, -py);
      if (far) normal.push(0, up ? 1 : -1, 0);
      else normal.push((nx * lean) / k, (up ? 1 : -1) / k, (-ny * lean) / k);
      if (bounds) uv.push(...uvOf(bounds, px, py));
    };
    for (let i = 0; i < n; i++) {
      const j = (i + 1) % n;
      const quad: [number, boolean][] = [[i, false], [i, true], [j, true], [i, false], [j, true], [j, false]];
      if (width > 0 !== up) for (const t of [0, 3]) [quad[t + 1], quad[t + 2]] = [quad[t + 2], quad[t + 1]];
      for (const [v, far] of quad) put(v, far);
    }
  }
  return geometry(position, normal, bounds ? uv : undefined);
}

/** Solder-mask openings of one side at their true (fabricated) size, with every drill open. */
export function openingGeometry(openings: readonly Omit<ScenePad, "layer">[], voids: readonly Loop[], bounds: Bounds, surface: number, up: boolean): THREE.BufferGeometry | null {
  if (openings.length === 0) return null;
  const tris = triangulate(cutPlates(openings.map((o) => padLoop(o)), voids));
  return tris.length ? flatGeometry(tris, bounds, surface + (up ? OPEN_RISE : -OPEN_RISE), up) : null;
}

/** How far the mask slopes at an opening and at a tented via, mm. */
const LIP = 0.04;
const DIMPLE = 0.09;
/** The mask's own edges: down into every opening, and the dimple it leaves over a via. */
export function lipGeometry(openings: readonly Omit<ScenePad, "layer">[], vias: readonly SceneHole[], bounds: Bounds, surface: number, up: boolean): THREE.BufferGeometry | null {
  if (openings.length + vias.length === 0) return null;
  const edges = [...openings.map((o) => ({ loop: padLoop(o), width: LIP, lean: -0.7 })), ...vias.map((v) => ({ loop: holeLoop(v), width: DIMPLE, lean: -0.8 }))];
  return edgeGeometry(edges, bounds, surface + (up ? LIP_RISE : -LIP_RISE), up);
}

/** How a finish rounds a pad: a hairline on flat plating, a dome on hot-air levelled solder. */
export interface PadEdge { bevel: number; lean: number }

/** Exposed pads of one side as metal faces with rounded edges and every drill in them open; null when there are none. */
export function padGeometry(pads: readonly ScenePad[], holes: readonly SceneHole[], surface: number, up: boolean, edge: PadEdge = { bevel: 0, lean: 0 }, cutouts: readonly Loop[] = []): THREE.BufferGeometry | null {
  // An unplated hole has eaten its pad.
  const eaten = new Set(holes.filter((h) => !h.plated).map((h) => `${h.x.toFixed(3)},${h.y.toFixed(3)}`));
  const kept = pads.filter((p) => !eaten.has(`${p.x.toFixed(3)},${p.y.toFixed(3)}`));
  const plates = cutPlates(kept.map((p) => padLoop(p)), [...holes.map(holeLoop), ...cutouts]);
  if (plates.length === 0) return null;
  const h = surface + (up ? PAD_RISE : -PAD_RISE);
  const face = flatGeometry(triangulate(plates), null, h, up);
  if (edge.bevel <= 0) return face;
  const drills = new Map(holes.map((d) => [`${d.x.toFixed(3)},${d.y.toFixed(3)}`, d]));
  const slopes = edgeGeometry(
    kept.map((p) => {
      // The slope stays on the annular ring.
      const d = drills.get(`${p.x.toFixed(3)},${p.y.toFixed(3)}`);
      const ring = d ? Math.min(p.sx - (d.slot?.[0] ?? d.d), p.sy - (d.slot?.[1] ?? d.d)) / 2 : Infinity;
      const w = Math.max(Math.min(edge.bevel, Math.min(p.sx, p.sy) * 0.3, ring * 0.9), 0);
      return { loop: padLoop(p), width: -w, lean: edge.lean, far: padLoop(p, w) };
    }),
    null,
    h + (up ? 0.002 : -0.002),
    up,
  );
  const out = join([face, slopes]);
  face.dispose();
  slopes.dispose();
  return out;
}

/** Silkscreen strokes of one side as flat round-ended ink at their true width, never bridging a hole; null when there are none. */
export function silkGeometry(strokes: readonly SceneSilk[], surface: number, up: boolean, voids: readonly Loop[] = []): THREE.BufferGeometry | null {
  if (strokes.length === 0) return null;
  const loops = strokes.map((s) => {
    const r = s.width / 2;
    const a = Math.atan2(s.by - s.ay, s.bx - s.ax);
    // Round enough at any zoom; thin text keeps fewer points because there is a lot of it.
    const caps = s.width > 0.25 ? 14 : 8;
    const loop: [number, number][] = [];
    for (const [x, y, from] of [[s.bx, s.by, a - Math.PI / 2], [s.ax, s.ay, a + Math.PI / 2]])
      for (let i = 0; i <= caps; i++) loop.push([x + r * Math.cos(from + (i * Math.PI) / caps), y + r * Math.sin(from + (i * Math.PI) / caps)]);
    return loop;
  });
  const tris = triangulate(cutPlates(loops, voids));
  return tris.length ? flatGeometry(tris, null, surface + (up ? SILK_RISE : -SILK_RISE), up) : null;
}
