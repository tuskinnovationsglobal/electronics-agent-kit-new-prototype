// Paints one side of the board from the engine's layer data (ADR-0086): everything that lies under or
// in the solder mask. The same shapes are drawn once per channel with different paints:
//   colour   what the eye sees (sRGB), with drilled holes cut out through alpha
//   surface  R = clear coat, G = roughness, B = metalness (the channels three.js reads)
//   height   grey relief for the bump map: copper stands up under the mask
// Pure 2D-canvas calls on a context, so the painter is tested against a recorded one. Pads and
// silkscreen are real geometry on top (`boardGeometry.ts`), so they stay sharp at any zoom.
import { fillContours } from "./fillContours";
import type { BoardScene, SceneFill, SceneOpening, ScenePad } from "./scene";
import type { MaskLook } from "./view";

export type Channel = "colour" | "surface" | "height";
export type Bounds = readonly [number, number, number, number];

export interface PaintLayers {
  mask: boolean;
  copper: boolean;
}

export const LAMINATE = "#b5a36a";
/** Resin-tinted laminate seen in mask openings and under bare copper. */
const LAMINATE_SHADE = "#9c8c58";
export const BARE_COPPER = "#d08a55";

export interface Paints {
  base: string;
  /** Copper as covered by the mask (or bare when the mask is off). */
  copper: string;
  /** Laminate and copper inside mask openings. */
  openBase: string;
  openCopper: string;
}

const rgb = (r: number, g: number, b: number) => `rgb(${Math.round(r * 255)}, ${Math.round(g * 255)}, ${Math.round(b * 255)})`;

/** The four paints of a channel. `finish` is the exposed-copper colour. */
export function paints(channel: Channel, mask: MaskLook, finish: string, layers: PaintLayers): Paints {
  if (channel === "colour")
    return layers.mask
      ? { base: mask.laminate, copper: mask.copper, openBase: LAMINATE_SHADE, openCopper: finish }
      : { base: LAMINATE, copper: BARE_COPPER, openBase: LAMINATE, openCopper: finish };
  if (channel === "surface")
    return layers.mask
      ? { base: rgb(mask.clearcoat, mask.roughness, 0), copper: rgb(mask.clearcoat, mask.roughness * 0.9, 0.3), openBase: rgb(0, 0.85, 0), openCopper: rgb(0, 0.3, 1) }
      : { base: rgb(0, 0.8, 0), copper: rgb(0, 0.34, 1), openBase: rgb(0, 0.8, 0), openCopper: rgb(0, 0.3, 1) };
  return layers.mask
    ? { base: rgb(0.45, 0.45, 0.45), copper: rgb(0.75, 0.75, 0.75), openBase: rgb(0.3, 0.3, 0.3), openCopper: rgb(0.62, 0.62, 0.62) }
    : { base: rgb(0.35, 0.35, 0.35), copper: rgb(0.75, 0.75, 0.75), openBase: rgb(0.35, 0.35, 0.35), openCopper: rgb(0.75, 0.75, 0.75) };
}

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

function cutHoles(ctx: Ctx, sc: BoardScene) {
  ctx.globalCompositeOperation = "destination-out";
  ctx.fillStyle = "#000";
  ctx.beginPath();
  // Slightly under size: the drilled wall sits at the true radius, so no gap shows between them.
  for (const h of sc.holes) trace(ctx, { shape: h.slot ? "oval" : "circle", x: h.x, y: h.y, sx: (h.slot?.[0] ?? h.d) - 0.02, sy: (h.slot?.[1] ?? h.d) - 0.02 });
  ctx.fill();
  ctx.globalCompositeOperation = "source-over";
}

/** One channel of an outer side. */
export function paintSide(ctx: Ctx, sc: BoardScene, side: "top" | "bottom", channel: Channel, p: Paints, layers: PaintLayers, ppm: number) {
  const key = (side === "top" ? sc.layers[0] : sc.layers[sc.layers.length - 1]).key;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.fillStyle = p.base;
  ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  ctx.save();
  toBoard(ctx, sc.bounds, ppm);
  if (layers.copper) paintCopper(ctx, sc, key, p.copper);
  const open = sc.openings.filter((o: SceneOpening) => o.side === side);
  if (layers.mask && open.length) {
    // Inside an opening the mask is gone: laminate, and whatever copper reaches in, in the finish.
    ctx.save();
    ctx.beginPath();
    for (const o of open) trace(ctx, o);
    ctx.clip();
    ctx.fillStyle = p.openBase;
    const [x0, y0, x1, y1] = sc.bounds;
    ctx.fillRect(x0, y0, x1 - x0, y1 - y0);
    if (layers.copper) paintCopper(ctx, sc, key, p.openCopper);
    ctx.restore();
  }
  if (channel === "colour") cutHoles(ctx, sc);
  ctx.restore();
}

/** An inner copper layer on a clear ground (exploded view). */
export function paintInner(ctx: Ctx, sc: BoardScene, key: string, ppm: number) {
  ctx.save();
  toBoard(ctx, sc.bounds, ppm);
  paintCopper(ctx, sc, key, BARE_COPPER);
  cutHoles(ctx, sc);
  ctx.restore();
}
