// The copper of a filled zone as closed rings in view millimetres: what both renderers draw and what
// a click on a pour is tested against. The rings are the engine's own polygons (ADR-0136); nothing is
// smoothed here beyond a quarter of a screen pixel, so a clearance gap never closes on the way.
import type { FillView, Point } from "../types";
import { toView } from "../viewport";
import { boxOfPts, inBox, intersects } from "./geometry";
import type { Box, Pt } from "./types";

export interface PourRing {
  pts: Pt[];
  box: Box;
}

/** One fill, made ready for drawing and picking once per `FillView` (the engine sends new ones per revision). */
export interface Pour {
  /** Outer edges and cut-outs together: a point is copper when an odd number of rings surround it. */
  rings: PourRing[];
  /** Content signature: two fills of the same shape have the same one. */
  sig: string;
  /** The rings simplified for a zoom step (`zoomStep`). */
  steps: Map<number, PourRing[]>;
}

const pours = new WeakMap<FillView, Pour>();

export function pourOf(f: FillView): Pour {
  const known = pours.get(f);
  if (known) return known;
  const raw = (f.polygons ?? []).flatMap((p) => [p.outer, ...p.holes]);
  let h = 0;
  const rings = raw.map((r) => {
    for (const [x, y] of r) h = (Math.imul(h, 31) + x + Math.imul(y, 7)) | 0;
    h = (Math.imul(h, 31) + r.length) | 0;
    const pts = r.map(([x, y]) => toView({ x, y } as Point));
    return { pts, box: boxOfPts(pts) };
  });
  const p: Pour = { rings, sig: `${rings.length}:${h}`, steps: new Map() };
  pours.set(f, p);
  return p;
}

/** The copper area in mm²: outer edges turn one way, cut-outs the other, so the sum is what is left. */
export const pourArea = (p: Pour): number =>
  Math.abs(p.rings.reduce((t, { pts }) => t + pts.reduce((s, [x, y], i) => s + x * pts[(i + 1) % pts.length][1] - pts[(i + 1) % pts.length][0] * y, 0), 0)) / 2;

/** Is view point (x, y) on the copper of this pour? */
export function pourAt(p: Pour, x: number, y: number): boolean {
  let inside = false;
  for (const { pts, box } of p.rings) {
    if (!inBox(box, x, y)) continue;
    for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
      const [xi, yi] = pts[i];
      const [xj, yj] = pts[j];
      if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
    }
  }
  return inside;
}

/** Zoom steps are powers of two device pixels per mm; beyond these the rings do not change any more. */
const STEP_MIN = -2;
const STEP_MAX = 8;
/** The corners left out at a zoom step move an edge by at most this many device pixels. */
export const SIMPLIFY_PX = 0.25;

export const zoomStep = (pxPerMm: number): number => Math.min(STEP_MAX, Math.max(STEP_MIN, Math.ceil(Math.log2(pxPerMm))));

/** The rings to draw at `pxPerMm` device pixels per mm. Kept per zoom step, so a pan costs nothing. */
export function ringsAt(p: Pour, pxPerMm: number): PourRing[] {
  const step = zoomStep(pxPerMm);
  if (step === STEP_MAX) return p.rings;
  let out = p.steps.get(step);
  if (!out) {
    const tol = SIMPLIFY_PX / 2 ** step;
    out = p.rings.flatMap(({ pts, box }) => {
      const s = simplifyRing(pts, tol);
      return s.length > 2 ? [{ pts: s, box }] : [];
    });
    p.steps.set(step, out);
  }
  return out;
}

/** A closed ring without the corners that lie within `tol` of the line that replaces them (Douglas-Peucker). */
export function simplifyRing(pts: Pt[], tol: number): Pt[] {
  if (pts.length < 4) return pts;
  // Cut the ring at its first corner and the one farthest from it: two open lines.
  let far = 0;
  let best = -1;
  pts.forEach(([x, y], i) => {
    const d = (x - pts[0][0]) ** 2 + (y - pts[0][1]) ** 2;
    if (d > best) [best, far] = [d, i];
  });
  const n = pts.length;
  const keep = new Uint8Array(n);
  keep[0] = keep[far] = 1;
  const work: [number, number][] = [[0, far], [far, n]];
  for (let job = work.pop(); job; job = work.pop()) {
    const [a, b] = job;
    const [ax, ay] = pts[a];
    const [bx, by] = pts[b % n];
    const [dx, dy] = [bx - ax, by - ay];
    const len2 = dx * dx + dy * dy;
    let [at, worst] = [-1, tol * tol];
    for (let i = a + 1; i < b; i++) {
      const [x, y] = pts[i];
      const t = len2 ? Math.min(1, Math.max(0, ((x - ax) * dx + (y - ay) * dy) / len2)) : 0;
      const d = (x - ax - t * dx) ** 2 + (y - ay - t * dy) ** 2;
      if (d > worst) [worst, at] = [d, i];
    }
    if (at < 0) continue;
    keep[at] = 1;
    work.push([a, at], [at, b]);
  }
  return pts.filter((_, i) => keep[i]);
}

/** The path calls shared by a canvas and a `Path2D`. */
type PathSink = Pick<CanvasRenderingContext2D, "moveTo" | "lineTo" | "closePath">;

/**
 * Trace the rings that meet `region` (fill or clip with "evenodd"). A ring that does not meet it changes
 * nothing inside it, so the thin strip a pan exposes costs a few rings and not the whole plane.
 */
export function tracePour(ctx: PathSink, p: Pour, pxPerMm: number, region: Box): void {
  for (const { pts, box } of ringsAt(p, pxPerMm)) {
    if (!intersects(box, region)) continue;
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 1; i < pts.length; i++) ctx.lineTo(pts[i][0], pts[i][1]);
    ctx.closePath();
  }
}

/** The fill as one SVG path in view mm (`fill-rule: evenodd`). */
export const pourPath = (p: Pour): string => p.rings.map(({ pts }) => `M${pts.map(([x, y]) => `${x} ${y}`).join("L")}Z`).join("");

/**
 * Hatch direction of a copper layer in degrees, by its place in the stack: each of the first six has its
 * own, so two planes under one another are told apart by direction as well as colour. None is level or
 * upright, where the grid's lines are.
 */
const HATCH = [45, 135, 22.5, 112.5, 67.5, 157.5];
export const hatchAngle = (stackIndex: number): number => HATCH[Math.max(0, stackIndex) % HATCH.length];

/** Device pixels between hatch lines: between one and two times this, fixed to the board while panning. */
export const HATCH_PX = 14;

/** The hatch lines that cross `region`. */
export function hatchLines(angle: number, pxPerMm: number, region: Box): [Pt, Pt][] {
  const gap = HATCH_PX / 2 ** Math.floor(Math.log2(pxPerMm));
  const a = (angle * Math.PI) / 180;
  const [ux, uy] = [Math.cos(a), Math.sin(a)];
  const corners: Pt[] = [[region.minX, region.minY], [region.maxX, region.minY], [region.maxX, region.maxY], [region.minX, region.maxY]];
  const along = corners.map(([x, y]) => x * ux + y * uy);
  const across = corners.map(([x, y]) => y * ux - x * uy);
  const [t0, t1] = [Math.min(...along), Math.max(...along)];
  const out: [Pt, Pt][] = [];
  for (let k = Math.ceil(Math.min(...across) / gap); k * gap <= Math.max(...across); k++) {
    const c = k * gap;
    out.push([[t0 * ux - c * uy, t0 * uy + c * ux], [t1 * ux - c * uy, t1 * uy + c * ux]]);
  }
  return out;
}
