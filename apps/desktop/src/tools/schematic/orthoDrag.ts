// Orthogonal wire dragging (pure). When parts, wires or labels move, the wires attached to them
// follow and every segment that was horizontal or vertical stays so: a corner slides, a T slides
// along its trunk, and where neither is possible a corner or a Z is put in. What was joined
// stays joined: a moved pin that leaves an unmoved pin, bus entry or through wire behind gets a
// wire back to it. Collinear pieces are merged into one wire afterwards. The result is a list of
// typed wire and label commands; the engine applies them in one `Batch`.
import type { Command, Id, LabelOrientation, NetLabel, Point, Wire } from "../../types";
import { onInterior } from "./junctions";

/** A symbol (or a bus entry's wire point, with no body) and where it goes. */
export interface DragPart {
  center: Point;
  half_w: number;
  half_h: number;
  pins: Point[];
  /** Where a point fixed to this part goes; absent when the part stays. */
  map?: (p: Point) => Point;
  /** The map turns the body a quarter (half width and height swap). */
  quarter?: boolean;
}

export interface DragScene {
  sheet: Id;
  wires: Wire[];
  labels: NetLabel[];
  parts: DragPart[];
  /** Wires and labels that move as a whole by `delta`. */
  selWires: ReadonlySet<Id>;
  selLabels: ReadonlySet<Id>;
  delta: Point;
}

type Axis = "h" | "v" | "d";
interface Edge {
  a: Point;
  b: Point;
  ids: Id[];
  axis: Axis;
  sel: boolean;
  /** New path, a to b (one point or none left = the edge vanishes). */
  path: Point[];
}
interface Seg {
  a: Point;
  b: Point;
  ids: Id[];
  /** Made or changed by this drag. */
  fresh: boolean;
}

const GRID = 1_270_000;
/** A labelled wire end this close to its pin is the pin's label stub and moves with it. */
const STUB = 10_160_000;
const key = (p: Point) => `${p.x},${p.y}`;
const same = (a: Point, b: Point) => a.x === b.x && a.y === b.y;
const add = (p: Point, d: Point): Point => ({ x: p.x + d.x, y: p.y + d.y });
const sub = (p: Point, d: Point): Point => ({ x: p.x - d.x, y: p.y - d.y });
const axisOf = (a: Point, b: Point): Axis => (a.y === b.y ? "h" : a.x === b.x ? "v" : "d");
const dist = (a: Point, b: Point) => Math.abs(a.x - b.x) + Math.abs(a.y - b.y);
const on = (p: Point, s: { a: Point; b: Point }) => same(p, s.a) || same(p, s.b) || onInterior(p, s.a, s.b);
const push = <T>(m: Map<string, T[]>, k: string, v: T) => {
  const l = m.get(k);
  if (l) l.push(v);
  else m.set(k, [v]);
};

/** The path without repeated points and without a vertex in the middle of a straight run. */
function tidy(path: Point[]): Point[] {
  const out: Point[] = [];
  for (const p of path) {
    const last = out[out.length - 1];
    if (last && same(last, p)) continue;
    const before = out[out.length - 2];
    if (before && last && onInterior(last, before, p)) out.pop();
    out.push(p);
  }
  return out;
}
const segsOf = (path: Point[]) => path.slice(1).map((b, i) => ({ a: path[i], b }));

/** Length two collinear horizontal or vertical segments share: null when they do not even touch. */
function overlap(s: { a: Point; b: Point }, t: { a: Point; b: Point }): number | null {
  const ax = axisOf(s.a, s.b);
  if (ax === "d" || ax !== axisOf(t.a, t.b)) return null;
  const [u, w] = ax === "h" ? (["x", "y"] as const) : (["y", "x"] as const);
  if (s.a[w] !== t.a[w]) return null;
  const n = Math.min(Math.max(s.a[u], s.b[u]), Math.max(t.a[u], t.b[u])) - Math.max(Math.min(s.a[u], s.b[u]), Math.min(t.a[u], t.b[u]));
  return n < 0 ? null : n;
}

/** Point on the path nearest to `p`. */
function project(p: Point, path: Point[]): Point {
  let best = path[0] ?? p;
  for (const s of segsOf(path)) {
    const len2 = (s.b.x - s.a.x) ** 2 + (s.b.y - s.a.y) ** 2;
    const t = Math.min(1, Math.max(0, ((p.x - s.a.x) * (s.b.x - s.a.x) + (p.y - s.a.y) * (s.b.y - s.a.y)) / len2));
    const q = { x: Math.round(s.a.x + t * (s.b.x - s.a.x)), y: Math.round(s.a.y + t * (s.b.y - s.a.y)) };
    if (dist(p, q) < dist(p, best)) best = q;
  }
  return best;
}

/** Wire pieces between connection points, collinear pieces with nothing in between joined. */
function edgesOf(scene: DragScene, pins: ReadonlySet<string>): { edges: Edge[]; at: Map<string, Edge[]> } {
  const points = new Map<string, Point>();
  for (const w of scene.wires) for (const p of [w.a, w.b]) points.set(key(p), p);
  for (const part of scene.parts) for (const p of part.pins) points.set(key(p), p);
  const all = [...points.values()];
  const at = new Map<string, Edge[]>();
  const edges = new Set<Edge>();
  for (const w of scene.wires) {
    const cuts = all.filter((p) => onInterior(p, w.a, w.b)).sort((p, q) => dist(w.a, p) - dist(w.a, q));
    const stops = [w.a, ...cuts, w.b];
    for (const { a, b } of segsOf(stops)) {
      const e: Edge = { a, b, ids: [w.id], axis: axisOf(a, b), sel: scene.selWires.has(w.id), path: [a, b] };
      edges.add(e);
      push(at, key(a), e);
      push(at, key(b), e);
    }
  }
  for (const k of [...at.keys()]) {
    const here = at.get(k) ?? [];
    if (here.length !== 2 || pins.has(k)) continue;
    const [e, f] = here;
    if (e === f || e.axis === "d" || e.axis !== f.axis || e.sel !== f.sel) continue;
    const p = key(e.a) === k ? e.a : e.b;
    const end = same(f.a, p) ? f.b : f.a;
    const start = same(e.a, p) ? e.b : e.a;
    if (!onInterior(p, start, end)) continue;
    if (same(e.a, p)) e.a = end;
    else e.b = end;
    e.path = [e.a, e.b];
    e.ids = [...e.ids, ...f.ids.filter((i) => !e.ids.includes(i))];
    edges.delete(f);
    at.delete(k);
    at.set(
      key(end),
      (at.get(key(end)) ?? []).map((x) => (x === f ? e : x)),
    );
  }
  return { edges: [...edges], at };
}

interface Obstacles {
  segs: { a: Point; b: Point }[];
  /** Pins and wire ends a new wire must not run over. */
  points: Point[];
  bodies: { min: Point; max: Point }[];
  /** Way out of the pin at a point, as a unit step. */
  out: Map<string, Point>;
}

/** Extra cost of leaving a pin at `p` towards `q`: none outwards, a little sideways, more inwards. */
function leaving(p: Point, q: Point, o: Obstacles): number {
  const d = o.out.get(key(p));
  if (!d) return 0;
  const along = Math.sign((q.x - p.x) * d.x + (q.y - p.y) * d.y);
  return along > 0 ? 0 : along === 0 ? 6 : 40;
}

function cost(path: Point[], from: Point, to: Point, o: Obstacles): number {
  let c = (path.length - 2) * 3 + leaving(from, path[1], o) + leaving(to, path[path.length - 2], o);
  const mine = (s: { a: Point; b: Point }) => on(from, s) || on(to, s);
  for (const s of segsOf(path)) {
    c += dist(s.a, s.b) / 10_000_000;
    const lo = { x: Math.min(s.a.x, s.b.x), y: Math.min(s.a.y, s.b.y) };
    const hi = { x: Math.max(s.a.x, s.b.x), y: Math.max(s.a.y, s.b.y) };
    for (const p of o.points) if (!same(p, from) && !same(p, to) && on(p, s)) c += 1000;
    for (const b of o.bodies) if (lo.x < b.max.x && hi.x > b.min.x && lo.y < b.max.y && hi.y > b.min.y) c += 100;
    for (const t of o.segs) {
      if (mine(t)) continue;
      if ((overlap(s, t) ?? 0) > 0 || onInterior(t.a, s.a, s.b) || onInterior(t.b, s.a, s.b) || on(s.a, t) || on(s.b, t)) c += 1000;
      else if (axisOf(s.a, s.b) !== axisOf(t.a, t.b) && Math.min(t.a.x, t.b.x) <= hi.x && Math.max(t.a.x, t.b.x) >= lo.x && Math.min(t.a.y, t.b.y) <= hi.y && Math.max(t.a.y, t.b.y) >= lo.y) c += 1;
    }
  }
  return c;
}

/** The best orthogonal path between two points: a straight, one corner, or a Z. */
function route(from: Point, to: Point, o: Obstacles): Point[] {
  if (from.x === to.x || from.y === to.y) return [from, to];
  const paths: Point[][] = [
    [from, { x: to.x, y: from.y }, to],
    [from, { x: from.x, y: to.y }, to],
  ];
  const mids = (a: number, b: number): number[] => {
    const mid = Math.round((a + b) / 2 / GRID) * GRID;
    const inner = Array.from({ length: 41 }, (_, i) => mid + (i % 2 ? -1 : 1) * Math.ceil(i / 2) * GRID).filter((m) => m > Math.min(a, b) && m < Math.max(a, b));
    const outer = [2, 3, 4].flatMap((k) => [Math.min(a, b) - k * GRID, Math.max(a, b) + k * GRID]);
    return [...inner, ...outer];
  };
  for (const x of mids(from.x, to.x)) paths.push([from, { x, y: from.y }, { x, y: to.y }, to]);
  for (const y of mids(from.y, to.y)) paths.push([from, { x: from.x, y }, { x: to.x, y }, to]);
  let best = paths[0];
  let least = Infinity;
  paths.forEach((p, i) => {
    const c = cost(p, from, to, o) + i / 100;
    if (c < least) [best, least] = [p, c];
  });
  return best;
}

/** Join collinear touching or overlapping segments, keeping every connection. */
function merge(pool: Seg[], others: Wire[], pins: ReadonlySet<string>): Seg[] {
  const joinPair = (s: Seg, t: Seg, list: Seg[]): Seg | null => {
    const n = overlap(s, t);
    if (n === null) return null;
    const kin = s.ids.some((i) => t.ids.includes(i));
    const ends = [s.a, s.b, t.a, t.b].sort((p, q) => p.x - q.x || p.y - q.y);
    const [lo, hi] = [ends[0], ends[3]];
    for (const v of [ends[1], ends[2]]) {
      if (!onInterior(v, lo, hi)) continue;
      if (n === 0 && !kin && pins.has(key(v))) return null;
      // A wire passing through here is joined by this end only: keep it.
      const rest = [...list.filter((x) => x !== s && x !== t), ...others];
      const held = pins.has(key(v)) || rest.some((x) => same(x.a, v) || same(x.b, v));
      if (!held && rest.some((x) => onInterior(v, x.a, x.b))) return null;
    }
    const forward = s.a.x < s.b.x || (s.a.x === s.b.x && s.a.y < s.b.y);
    const ids = [...s.ids, ...t.ids.filter((i) => !s.ids.includes(i))];
    return { a: forward ? lo : hi, b: forward ? hi : lo, ids, fresh: s.fresh || t.fresh };
  };
  let list = pool;
  for (const kinFirst of [true, false]) {
    for (let again = true; again; ) {
      again = false;
      search: for (let i = 0; i < list.length; i++)
        for (let j = i + 1; j < list.length; j++) {
          if (kinFirst && !list[i].ids.some((x) => list[j].ids.includes(x))) continue;
          const m = joinPair(list[i], list[j], list);
          if (!m) continue;
          list = list.map((x, n) => (n === i ? m : x)).filter((_, n) => n !== j);
          again = true;
          break search;
        }
    }
  }
  return list;
}

const STEP: Record<LabelOrientation, Point> = { right: { x: 1, y: 0 }, left: { x: -1, y: 0 }, up: { x: 0, y: 1 }, down: { x: 0, y: -1 } };

/** Wire and label commands of a drag; the caller appends the moves of the parts themselves. */
export function dragCommands(scene: DragScene): Command[] {
  const { wires, labels, parts, selWires, selLabels, delta } = scene;
  const pinTo = new Map<string, { to: Point; map: (p: Point) => Point }>();
  const stuck = new Set<string>();
  const oldPins = new Set<string>();
  for (const part of parts)
    for (const p of part.pins) {
      oldPins.add(key(p));
      if (part.map) pinTo.set(key(p), { to: part.map(p), map: part.map });
      else stuck.add(key(p));
    }
  const { edges, at } = edgesOf(scene, oldPins);

  const farEnd = (e: Edge, k: string) => (key(e.a) === k ? e.b : e.a);
  /** Two unselected pieces run straight through this point: it cannot follow, only be joined. */
  const through = (k: string): boolean => {
    const here = (at.get(k) ?? []).filter((e) => !e.sel);
    return here.some((e, i) => here.some((f, j) => j > i && onInterior(key(e.a) === k ? e.a : e.b, farEnd(e, k), farEnd(f, k))));
  };
  const fixed = (k: string) => stuck.has(k) || through(k);

  // Where connection points go.
  const moved = new Map<string, Point>();
  const joins: [Point, Point][] = [];
  const setMoved = (p: Point, to: Point) => {
    if (same(p, to)) return;
    moved.set(key(p), to);
    if (fixed(key(p))) joins.push([p, to]);
  };
  for (const part of parts) for (const p of part.pins) if (part.map && !moved.has(key(p))) setMoved(p, part.map(p));
  for (const [k, here] of at) {
    if (pinTo.has(k)) continue;
    const p = key(here[0].a) === k ? here[0].a : here[0].b;
    const sel = here.filter((e) => e.sel);
    if (sel.length) {
      // At a point that stays, a wire is pushed sideways only: along itself it would just overshoot.
      const along = fixed(k) && sel.every((e) => e.axis === sel[0].axis) ? sel[0].axis : "d";
      setMoved(p, add(p, along === "h" ? { x: 0, y: delta.y } : along === "v" ? { x: delta.x, y: 0 } : delta));
    } else if (!fixed(k) && labels.some((l) => selLabels.has(l.id) && same(l.position, p))) setMoved(p, add(p, delta));
  }

  // Unselected wire ends that follow a neighbour: label stubs whole, loose ends and corners sideways.
  /** New place of a neighbour as an unselected wire sees it. */
  const seen = (p: Point): Point => (fixed(key(p)) ? p : (moved.get(key(p)) ?? p));
  const slid = new Map<string, Point>();
  const turned = new Map<string, (p: Point) => Point>();
  for (const [k, here] of at) {
    if (moved.has(k) || oldPins.has(k) || here.some((e) => e.sel || e.axis === "d")) continue;
    const p = key(here[0].a) === k ? here[0].a : here[0].b;
    if (here.length === 1) {
      const n = farEnd(here[0], k);
      const pin = pinTo.get(key(n));
      if (pin && !fixed(key(n)) && dist(p, n) <= STUB && labels.some((l) => same(l.position, p))) {
        slid.set(k, pin.map(p));
        turned.set(k, pin.map);
      } else slid.set(k, here[0].axis === "h" ? { x: p.x, y: seen(n).y } : { x: seen(n).x, y: p.y });
    } else if (here.length === 2 && here[0].axis !== here[1].axis) {
      const [h, v] = here[0].axis === "h" ? here : [here[1], here[0]];
      slid.set(k, { x: seen(farEnd(v, k)).x, y: seen(farEnd(h, k)).y });
    }
  }
  const goesTo = (p: Point): Point => (moved.has(key(p)) ? seen(p) : (slid.get(key(p)) ?? p));
  /** A branch whose other end moved may slide its T along the unmoved trunk. */
  const teeTo = (e: Edge, p: Point): Point | null => {
    const here = at.get(key(p)) ?? [];
    const n = farEnd(e, key(p));
    if (here.length !== 3 || oldPins.has(key(p)) || moved.has(key(p)) || same(goesTo(n), n)) return null;
    const pair = here.filter((x) => x !== e);
    if (pair.some((x) => x.sel || x.axis === "d" || x.axis === e.axis)) return null;
    const [f, g] = pair.map((x) => farEnd(x, key(p)));
    if (!same(goesTo(f), f) || !same(goesTo(g), g)) return null;
    const t = e.axis === "h" ? { x: p.x, y: goesTo(n).y } : { x: goesTo(n).x, y: p.y };
    if (!on(t, { a: f, b: g })) return null;
    return edges.some((x) => x !== e && !pair.includes(x) && on(t, x)) ? null : t;
  };
  const endOf = (e: Edge, p: Point): Point => {
    if (e.sel) return moved.get(key(p)) ?? p;
    if (e.axis !== "d") {
      const t = teeTo(e, p);
      if (t) return t;
    }
    return goesTo(p);
  };

  // New paths; what is no longer straight is routed after everything that is.
  const open: { from: Point; to: Point; edge?: Edge }[] = [];
  const segs: { a: Point; b: Point }[] = [];
  const extra: Point[][] = [];
  for (const e of edges) {
    const [a, b] = [endOf(e, e.a), endOf(e, e.b)];
    e.path = tidy([a, b]);
    if (e.axis !== "d" && axisOf(a, b) === "d") open.push({ from: a, to: b, edge: e });
    else if (e.path.length === 2) segs.push({ a, b });
  }
  for (const [from, to] of joins) {
    if (axisOf(from, to) === "d") open.push({ from, to });
    else {
      extra.push([from, to]);
      segs.push({ a: from, b: to });
    }
  }
  const newPins = new Set<string>();
  if (open.length) {
    const o: Obstacles = { segs, points: open.flatMap((r) => [r.from, r.to]), bodies: [], out: new Map() };
    for (const part of parts) {
      const [w, h] = part.quarter ? [part.half_h, part.half_w] : [part.half_w, part.half_h];
      const c = part.map ? part.map(part.center) : part.center;
      if (w > 0 && h > 0) o.bodies.push({ min: { x: c.x - w, y: c.y - h }, max: { x: c.x + w, y: c.y + h } });
      for (const old of part.pins) {
        const p = part.map ? part.map(old) : old;
        o.points.push(p);
        if (w === 0 || h === 0) continue;
        const d = sub(p, c);
        const sideways = Math.abs(d.x) - w >= Math.abs(d.y) - h;
        o.out.set(key(p), sideways ? { x: Math.sign(d.x), y: 0 } : { x: 0, y: Math.sign(d.y) });
      }
    }
    for (const r of open) {
      const path = tidy(route(r.from, r.to, o));
      if (r.edge) r.edge.path = path;
      else extra.push(path);
      o.segs.push(...segsOf(path));
    }
  }
  for (const part of parts) for (const p of part.pins) newPins.add(key(part.map ? part.map(p) : p));

  return [...wireCommands(scene, edges, extra, newPins), ...labelCommands()];

  function labelCommands(): Command[] {
    const out: Command[] = [];
    for (const l of labels) {
      const p = l.position;
      const k = key(p);
      const chosen = selLabels.has(l.id);
      const here = at.get(k);
      const rider = here ? undefined : edges.find((e) => onInterior(p, e.a, e.b));
      let to = p;
      let turn: ((q: Point) => Point) | undefined;
      const pin = pinTo.get(k);
      if (pin && !(fixed(k) && !chosen)) {
        to = pin.to;
        turn = pin.map;
      } else if (here?.some((e) => e.sel)) {
        if (chosen || !fixed(k)) to = moved.get(k) ?? p;
      } else if (here && (!chosen || moved.has(k))) {
        to = goesTo(p);
        turn = turned.get(k);
      } else if (rider && (rider.sel || !chosen)) {
        const [da, db] = [sub(rider.path[0] ?? rider.a, rider.a), sub(rider.path[rider.path.length - 1] ?? rider.b, rider.b)];
        to = project(rider.path.length === 2 && same(da, db) ? add(p, da) : p, rider.path);
      } else if (chosen) to = add(p, delta);
      if (!same(to, p)) out.push({ type: "MoveNetLabel", label_id: l.id, position: to });
      if (turn && l.orientation) {
        const d = sub(turn(add(p, STEP[l.orientation])), turn(p));
        const next = (Object.keys(STEP) as LabelOrientation[]).find((n) => same(STEP[n], d));
        if (next && next !== l.orientation) out.push({ type: "SetNetLabelOrientation", label_id: l.id, orientation: next });
      }
    }
    return out;
  }
}

/** MoveWire, DeleteWire and AddWire that turn the sheet's wires into the new paths. */
function wireCommands(scene: DragScene, edges: Edge[], extra: Point[][], pins: ReadonlySet<string>): Command[] {
  const isChanged = (e: Edge) => e.path.length !== 2 || !same(e.path[0], e.a) || !same(e.path[1], e.b);
  const touched = new Set<Id>(edges.filter(isChanged).flatMap((e) => e.ids));
  if (!touched.size && !extra.length) return [];
  for (let n = -1; n !== touched.size; ) {
    n = touched.size;
    for (const e of edges) if (e.ids.some((i) => touched.has(i))) e.ids.forEach((i) => touched.add(i));
  }
  const pool: Seg[] = [
    ...edges.filter((e) => touched.has(e.ids[0])).flatMap((e) => segsOf(e.path).map((s): Seg => ({ ...s, ids: e.ids, fresh: isChanged(e) }))),
    ...extra.flatMap((path) => segsOf(path).map((s): Seg => ({ ...s, ids: [], fresh: true }))),
  ];
  // An untouched wire a new piece lies on, or continues in a straight line, becomes one wire with it.
  for (let i = 0; i < pool.length; i++) {
    if (!pool[i].fresh) continue;
    for (const w of scene.wires) {
      if (touched.has(w.id)) continue;
      const n = overlap(pool[i], w);
      if (n === null || (n === 0 && [w.a, w.b].some((p) => pins.has(key(p)) && on(p, pool[i])))) continue;
      touched.add(w.id);
      pool.push({ a: w.a, b: w.b, ids: [w.id], fresh: false });
    }
  }
  const final = merge(
    pool,
    scene.wires.filter((w) => !touched.has(w.id)),
    pins,
  );
  const mine = new Map<Id, Seg>();
  const rest: Seg[] = [];
  for (const s of final) {
    const id = s.ids.find((i) => !mine.has(i));
    if (id) mine.set(id, s);
    else rest.push(s);
  }
  const out: Command[] = [];
  for (const w of scene.wires) {
    if (!touched.has(w.id)) continue;
    const s = mine.get(w.id);
    if (!s) out.push({ type: "DeleteWire", wire_id: w.id });
    else if (!(same(s.a, w.a) && same(s.b, w.b)) && !(same(s.a, w.b) && same(s.b, w.a))) out.push({ type: "MoveWire", wire_id: w.id, a: s.a, b: s.b });
  }
  return [...out, ...rest.map((s): Command => ({ type: "AddWire", sheet_id: scene.sheet, a: s.a, b: s.b }))];
}
