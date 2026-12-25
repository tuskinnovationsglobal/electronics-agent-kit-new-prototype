// Smooth outlines of an engine zone fill (ADR-0086). The engine hands a fill over as rectangles on a
// square raster; drawn as they are, every slanted pour edge is a staircase. This joins the midpoints
// of the raster's boundary edges (marching squares), so steps become straight slopes while no point
// moves by more than half a cell. Drawing only: DRC keeps reading the cells.

type Rect = readonly [number, number, number, number];
/** Largest raster traced (cells); a bigger one is drawn from its rectangles. */
const MAX_CELLS = 6_000_000;

/** Closed loops as flat [x, y, ...] lists (even-odd fill), or null when the rectangles are not on the raster. */
export function fillContours(rects: readonly Rect[], pitch: number): number[][] | null {
  if (rects.length === 0) return [];
  if (!(pitch > 0)) return null;
  let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const r of rects) {
    x0 = Math.min(x0, r[0]);
    y0 = Math.min(y0, r[1]);
    x1 = Math.max(x1, r[2]);
    y1 = Math.max(y1, r[3]);
  }
  const nx = Math.round((x1 - x0) / pitch);
  const ny = Math.round((y1 - y0) / pitch);
  if (nx < 1 || ny < 1 || nx * ny > MAX_CELLS) return null;
  // Cells with a one-cell empty border, so every boundary closes.
  const w = nx + 2;
  const cells = new Uint8Array(w * (ny + 2));
  const off = (v: number) => Math.abs(v - Math.round(v)) > 0.02;
  for (const r of rects) {
    const [a, b, c, d] = [(r[0] - x0) / pitch, (r[1] - y0) / pitch, (r[2] - x0) / pitch, (r[3] - y0) / pitch];
    if (off(a) || off(b) || off(c) || off(d)) return null;
    for (let j = Math.round(b); j < Math.round(d); j++) cells.fill(1, (j + 1) * w + Math.round(a) + 1, (j + 1) * w + Math.round(c) + 1);
  }
  // Raster corners are (i, j) with i in 0..nx, j in 0..ny. Edge ids: 2 * corner for the edge towards
  // +x, 2 * corner + 1 for the edge towards +y. Every boundary edge gets one link per end corner.
  const cw = nx + 1;
  const links = new Int32Array(cw * (ny + 1) * 4).fill(-1);
  const link = (a: number, b: number) => {
    links[2 * a + (links[2 * a] < 0 ? 0 : 1)] = b;
    links[2 * b + (links[2 * b] < 0 ? 0 : 1)] = a;
  };
  for (let j = 0; j <= ny; j++) {
    for (let i = 0; i <= nx; i++) {
      const at = j * w + i;
      const a = cells[at];
      const b = cells[at + 1];
      const c = cells[at + w];
      const d = cells[at + w + 1];
      const sum = a + b + c + d;
      if (sum === 0 || sum === 4) continue;
      const corner = j * cw + i;
      const right = 2 * corner;
      const up = right + 1;
      const left = right - 2;
      const down = up - 2 * cw;
      if (sum === 2 && a === d) {
        // Two cells touching at a corner stay two separate pieces.
        link(a ? left : down, a ? down : right);
        link(a ? right : left, up);
        continue;
      }
      const ends: number[] = [];
      if (a !== c) ends.push(left);
      if (b !== d) ends.push(right);
      if (a !== b) ends.push(down);
      if (c !== d) ends.push(up);
      link(ends[0], ends[1]);
    }
  }
  const out: number[][] = [];
  const seen = new Uint8Array(links.length / 2);
  for (let start = 0; start < seen.length; start++) {
    if (seen[start] || links[2 * start] < 0) continue;
    const loop: number[] = [];
    let prev = -1;
    let cur = start;
    let [lx, ly, dx, dy] = [0, 0, 0, 0];
    while (cur >= 0 && !seen[cur]) {
      seen[cur] = 1;
      const corner = cur >> 1;
      const i = corner % cw;
      const j = (corner - i) / cw;
      const x = i + (cur % 2 === 0 ? 0.5 : 0);
      const y = j + (cur % 2 === 0 ? 0 : 0.5);
      // Drop the middle of straight runs.
      if (loop.length >= 4 && x - lx === dx && y - ly === dy) loop.length -= 2;
      [dx, dy, lx, ly] = [x - lx, y - ly, x, y];
      loop.push(x0 + x * pitch, y0 + y * pitch);
      const next: number = links[2 * cur] !== prev ? links[2 * cur] : links[2 * cur + 1];
      prev = cur;
      cur = next;
    }
    out.push(loop);
  }
  return out;
}
