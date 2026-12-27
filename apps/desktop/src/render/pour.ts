// The copper of a filled zone, as the engine's raster gives it (`FillView`): a cell mask for picking.
import type { FillView } from "../types";

/** The filled cells of one fill: `cells[row * cols + col]` is 1 where there is copper (rows grow with board Y). */
export interface CellMask {
  x0: number;
  y0: number;
  pitch: number;
  cols: number;
  rows: number;
  cells: Uint8Array;
}

const masks = new WeakMap<FillView, CellMask>();

/** The mask of a fill, built once: the engine sends a new `FillView` for every revision. */
export function maskOf(f: FillView): CellMask {
  const known = masks.get(f);
  if (known) return known;
  let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const r of f.rects) {
    if (r[0] < x0) x0 = r[0];
    if (r[1] < y0) y0 = r[1];
    if (r[2] > x1) x1 = r[2];
    if (r[3] > y1) y1 = r[3];
  }
  const cols = f.rects.length ? Math.round((x1 - x0) / f.pitch) : 0;
  const rows = f.rects.length ? Math.round((y1 - y0) / f.pitch) : 0;
  const cells = new Uint8Array(cols * rows);
  for (const r of f.rects) {
    const c0 = Math.round((r[0] - x0) / f.pitch);
    const c1 = Math.round((r[2] - x0) / f.pitch);
    for (let row = Math.round((r[1] - y0) / f.pitch); row < Math.round((r[3] - y0) / f.pitch); row++) cells.fill(1, row * cols + c0, row * cols + c1);
  }
  const m = { x0, y0, pitch: f.pitch, cols, rows, cells };
  masks.set(f, m);
  return m;
}

/** Is there copper of this fill at view point (x, y) (mm, Y down)? */
export function filledAt(f: FillView, x: number, y: number): boolean {
  const m = maskOf(f);
  const c = Math.floor((x * 1e6 - m.x0) / m.pitch);
  const r = Math.floor((-y * 1e6 - m.y0) / m.pitch);
  return c >= 0 && r >= 0 && c < m.cols && r < m.rows && m.cells[r * m.cols + c] === 1;
}
