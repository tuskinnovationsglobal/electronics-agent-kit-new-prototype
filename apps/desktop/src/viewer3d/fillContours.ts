// Smooth outlines of an engine zone fill (ADR-0086), for a host that does not send the polygons of the
// fill (ADR-0136). Such a host hands a fill over as rectangles on a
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

/** Passes of the smoothing below; together about one raster cell wide. */
const PASSES = 12;
/**
 * Rounds the ripple the raster leaves on curved and shallow pour edges: an even walk along the loop,
 * averaged over about one cell. Straight edges stay where they are, corners round by less than a cell.
 * A loop only a few cells long is left alone: it would shrink. Drawing only, like the tracing above.
 */
export function smoothLoop(loop: number[], pitch: number): number[] {
  const n = loop.length / 2;
  const step = pitch / 2;
  let walk: number[] = [];
  for (let i = 0; i < n; i++) {
    const j = (i + 1) % n;
    const [x, y] = [loop[2 * i], loop[2 * i + 1]];
    const [dx, dy] = [loop[2 * j] - x, loop[2 * j + 1] - y];
    const parts = Math.max(1, Math.round(Math.hypot(dx, dy) / step));
    for (let k = 0; k < parts; k++) walk.push(x + (dx * k) / parts, y + (dy * k) / parts);
  }
  if (walk.length < 2 * 32) return loop;
  const m = walk.length;
  for (let pass = 0; pass < PASSES; pass++) {
    const next = new Array<number>(m);
    for (let i = 0; i < m; i++) next[i] = walk[i] / 2 + (walk[(i + m - 2) % m] + walk[(i + 2) % m]) / 4;
    walk = next;
  }
  return thin(walk, pitch * 0.04);
}

/**
 * Keeps only the points a closed loop needs to stay within `tolerance` of itself: the walk has one every
 * half cell, far more than a canvas path should carry for a big pour.
 */
function thin(loop: number[], tolerance: number): number[] {
  const n = loop.length / 2;
  const out: number[] = [];
  const near = (a: number, b: number) => {
    const [ax, ay] = [loop[2 * a], loop[2 * a + 1]];
    const [dx, dy] = [loop[2 * (b % n)] - ax, loop[2 * (b % n) + 1] - ay];
    const d = Math.hypot(dx, dy) || 1;
    for (let i = a + 1; i < b; i++) if (Math.abs((loop[2 * i] - ax) * dy - (loop[2 * i + 1] - ay) * dx) / d > tolerance) return false;
    return true;
  };
  for (let i = 0; i < n; ) {
    out.push(loop[2 * i], loop[2 * i + 1]);
    let j = i + 1;
    while (j < n && j - i < 64 && near(i, j + 1)) j++;
    i = j;
  }
  return out;
}
