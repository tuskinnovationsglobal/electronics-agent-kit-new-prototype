// Paints where the copper is on one side of the board, from the engine's layer data (ADR-0086): white
// copper on black laminate, nothing else. `coverage.ts` turns that one map into solder mask with copper
// under it, or into bare finish inside a mask opening. Pure 2D-canvas calls on a context, so the painter
// is tested against a recorded one. Holes, mask openings, pads and silkscreen are geometry
// (`boardGeometry.ts`), so they stay sharp at any zoom.
import { fillContours } from "./fillContours";
import type { BoardScene, SceneFill, ScenePad } from "./scene";

export type Bounds = readonly [number, number, number, number];

/** Pixels per mm for a board: as sharp as asked, within the side and pixel limits of one texture. */
export function pixelsPerMm(b: Bounds, maxSide: number, wanted = 100): number {
  const [w, h] = [Math.max(b[2] - b[0], 0.1), Math.max(b[3] - b[1], 0.1)];
  return Math.min(wanted, maxSide / Math.max(w, h));
}

type Ctx = CanvasRenderingContext2D;

/** Adds a pad-like outline to the current path. All shapes wind the same way, so they can share one path. */
function trace(ctx: Ctx, p: Omit<ScenePad, "layer">) {
  const [hx, hy] = [p.sx / 2, p.sy / 2];
  if (p.shape === "rect") {
    ctx.rect(p.x - hx, p.y - hy, p.sx, p.sy);
    return;
  }
  const r = Math.min(hx, hy);
  if (p.shape === "circle" || Math.abs(hx - hy) < 1e-6) {
    ctx.moveTo(p.x + r, p.y);
    ctx.arc(p.x, p.y, r, 0, 2 * Math.PI);
  } else if (hx > hy) {
    ctx.moveTo(p.x + hx - r, p.y - r);
    ctx.arc(p.x + hx - r, p.y, r, -Math.PI / 2, Math.PI / 2);
    ctx.arc(p.x - hx + r, p.y, r, Math.PI / 2, (3 * Math.PI) / 2);
  } else {
    ctx.moveTo(p.x + r, p.y + hy - r);
    ctx.arc(p.x, p.y + hy - r, r, 0, Math.PI);
    ctx.arc(p.x, p.y - hy + r, r, Math.PI, 2 * Math.PI);
  }
  ctx.closePath();
}

const contourCache = new WeakMap<SceneFill, number[][] | null>();
function contoursOf(f: SceneFill) {
  let c = contourCache.get(f);
  if (c === undefined) {
    c = fillContours(f.rects, f.pitch);
    contourCache.set(f, c);
  }
  return c;
}

/** Every copper shape of one layer in one paint. */
export function paintCopper(ctx: Ctx, sc: BoardScene, key: string, paint: string) {
  ctx.fillStyle = paint;
  ctx.strokeStyle = paint;
  for (const f of sc.fills) {
    if (f.layer !== key) continue;
    const loops = contoursOf(f);
    ctx.beginPath();
    if (loops)
      for (const l of loops) {
        ctx.moveTo(l[0], l[1]);
        for (let i = 2; i < l.length; i += 2) ctx.lineTo(l[i], l[i + 1]);
        ctx.closePath();
      }
    else for (const [x0, y0, x1, y1] of f.rects) ctx.rect(x0, y0, x1 - x0, y1 - y0);
    ctx.fill("evenodd");
  }
  // One stroke call per width: boards have few widths and thousands of tracks.
  const byWidth = new Map<number, typeof sc.tracks>();
  for (const t of sc.tracks) {
    if (t.layer !== key) continue;
    const list = byWidth.get(t.width);
    if (list) list.push(t);
    else byWidth.set(t.width, [t]);
  }
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  byWidth.forEach((list, width) => {
    ctx.lineWidth = width;
    ctx.beginPath();
    for (const t of list) {
      ctx.moveTo(t.ax, t.ay);
      ctx.lineTo(t.bx, t.by);
    }
    ctx.stroke();
  });
  ctx.beginPath();
  for (const p of sc.pads) if (p.layer === key) trace(ctx, p);
  ctx.fill();
  const layer = sc.layers.find((l) => l.key === key);
  ctx.beginPath();
  if (layer) for (const v of sc.vias) if (v.yTop >= layer.y && v.yBottom <= layer.y) trace(ctx, { shape: "circle", x: v.x, y: v.y, sx: v.diameter, sy: v.diameter });
  ctx.fill();
}

/** Maps PCB millimetres (y up) onto the canvas: first row = the board's upper edge. */
function toBoard(ctx: Ctx, b: Bounds, ppm: number) {
  ctx.setTransform(ppm, 0, 0, -ppm, -b[0] * ppm, b[3] * ppm);
}

/** Copper coverage of one layer, over the whole canvas. */
export function paintCoverage(ctx: Ctx, sc: BoardScene, key: string, copper: boolean, ppm: number) {
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.fillStyle = "#000";
  ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  if (!copper) return;
  ctx.save();
  toBoard(ctx, sc.bounds, ppm);
  paintCopper(ctx, sc, key, "#fff");
  ctx.restore();
}

/** An inner copper layer on a clear ground (exploded view). */
export function paintInner(ctx: Ctx, sc: BoardScene, key: string, colour: string, ppm: number) {
  ctx.save();
  toBoard(ctx, sc.bounds, ppm);
  paintCopper(ctx, sc, key, colour);
  ctx.restore();
}
