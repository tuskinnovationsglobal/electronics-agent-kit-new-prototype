// Picking from the render-object table: coarse grid lookup on `bbox`, then the object's precise
// `hit`. It replaces DOM hit-testing (`closest("[data-footprint-id]")`) when the PCB is drawn on
// a canvas, and returns what the SVG view's topmost element would have been:
//   vias > footprints (and their pads) > tracks > zones,
// the stacking order of the SVG markup, ties broken by draw order (later wins). With an active layer,
// a footprint on another layer ranks under the active layer's tracks (they are drawn over it) and
// still over zones, so parts stay pickable over a board-wide pour.
import { boxOfPts, GridIndex } from "./geometry";
import type { PickHit, PickKind, PickOptions, RenderObject, Scene } from "./types";

const PRIORITY: Record<PickKind, number> = { airwire: 0, zone: 1, track: 2, footprint: 3, via: 4, graphic: 1, pad: 3, pin: 4 };
/** Between a zone and a track. */
const OFF_SIDE_FOOTPRINT = 1.5;

export class PickIndex {
  private readonly items: RenderObject[];
  private readonly rank: number[];
  private readonly grid: GridIndex;

  constructor(scene: Scene) {
    const order = new Map(scene.layers.map((l) => [l.key, l.order]));
    const indexed = scene.objects
      .map((o, i) => ({ o, i }))
      .filter(({ o }) => o.ref !== null)
      .map(({ o, i }) => ({ o, r: (order.get(o.layerKey) ?? 0) * 1e7 + i }));
    this.items = indexed.map((x) => x.o);
    this.rank = indexed.map((x) => x.r);
    this.grid = new GridIndex(this.items.map((o) => o.bbox));
  }

  pick(x: number, y: number, opts: PickOptions = {}): PickHit | null {
    const tol = opts.tol ?? 0;
    let best: { hit: PickHit; p: number; r: number } | null = null;
    for (const i of this.grid.query({ minX: x - tol, minY: y - tol, maxX: x + tol, maxY: y + tol })) {
      const o = this.items[i];
      const ref = o.ref;
      // An airwire is no object of the design: the tools that ask for one object never get it.
      if (!ref || (ref.kind === "airwire" && !opts.kinds)) continue;
      if (opts.kinds && !opts.kinds.includes(ref.kind)) continue;
      if (opts.activeLayer !== undefined && o.pickLayers && !o.pickLayers.includes(opts.activeLayer)) continue;
      if (!o.hit(x, y, tol)) continue;
      const offSide = opts.activeLayer !== undefined && o.sideLayer !== undefined && o.sideLayer !== opts.activeLayer;
      const p = offSide ? OFF_SIDE_FOOTPRINT : PRIORITY[ref.kind];
      const r = this.rank[i];
      if (!best || p > best.p || (p === best.p && r > best.r)) best = { hit: { ref, object: o }, p, r };
    }
    return best?.hit ?? null;
  }

  /**
   * Everything under (x, y), best first: what a click of the Select tool picks, and what further
   * clicks at the same place cycle through. Unlike `pick` it tells pads from their footprint and
   * does not stop at the active layer; it prefers it. The order (ADR-0037, amended 2026-12-27):
   *   1. copper of the active layer under the pointer: pad, via, track;
   *   2. such copper, or the end of an airwire, within half of `tol`: the nearest;
   *   3. a part too small on screen to aim at; copper within `tol`, the nearest;
   *   4. the part whose pad is under the pointer; an airwire;
   *   5. copper of the other layers, then the parts of their pads;
   *   6. pours of the active layer (outline or visible fill), then part bodies on its side;
   *   7. pours of the other layers, then part bodies on the other side; always the smallest first.
   * So no pour, courtyard or body ever hides copper. A pad of a few pixels stands for its part.
   */
  stack(x: number, y: number, opts: Pick<PickOptions, "tol" | "activeLayer"> = {}): PickHit[] {
    const tol = opts.tol ?? 0;
    const found: Found[] = [];
    const parts = new Map<string, Found>();
    const pads: Found[] = [];
    for (const i of this.grid.query({ minX: x - tol, minY: y - tol, maxX: x + tol, maxY: y + tol })) {
      const o = this.items[i];
      const ref = o.ref;
      if (!ref || !o.hit(x, y, tol)) continue;
      // A part's `bbox` also covers its designator; its selection box is the body.
      const box = o.selPoly ? boxOfPts(o.selPoly) : o.bbox;
      const w = box.maxX - box.minX;
      const h = box.maxY - box.minY;
      const layers = o.sideLayer !== undefined ? [o.sideLayer] : o.pickLayers;
      const off = opts.activeLayer !== undefined && !!layers && !layers.includes(opts.activeLayer);
      const d = o.dist?.(x, y) ?? 0;
      const f: Found = { hit: { ref, object: o }, tier: 0, dist: 0, kind: KIND[ref.kind] ?? 0, area: w * h, r: this.rank[i], off, small: Math.max(w, h) < TINY_PAD * tol };
      found.push(f);
      if (ref.kind === "zone") f.tier = off ? T.offZone : T.zone;
      else if (ref.kind === "footprint" && o.pad === undefined) {
        f.tier = off ? T.offBody : Math.min(w, h) < TINY_PART * tol ? T.tinyPart : T.body;
        parts.set(ref.id, f);
      } else {
        const end = ref.kind === "airwire" ? Math.min(...(o.pathPts ?? []).map(([px, py]) => Math.hypot(x - px, y - py))) : d;
        f.dist = ref.kind === "airwire" && end <= tol / 2 ? end : d;
        if (ref.kind === "airwire") f.tier = end <= tol / 2 ? T.near : d <= tol / 2 ? T.airwire : T.airwireNear;
        else if (off) f.tier = d === 0 ? T.offExact : d <= tol / 2 ? T.offNear : T.offMiss;
        else f.tier = d === 0 ? T.exact : d <= tol / 2 ? T.near : T.miss;
        if (o.pad !== undefined) {
          f.kind = PAD;
          pads.push(f);
        }
      }
    }
    // A pad lifts its part over the pours; one too small to aim at gives it its own place instead.
    for (const p of pads) {
      const part = parts.get(p.hit.ref.id);
      if (!part) continue;
      if (p.small) {
        if (p.tier < part.tier || (p.tier === part.tier && p.dist < part.dist)) Object.assign(part, { tier: p.tier, dist: p.dist, kind: PAD });
        p.tier = T.tinyPad;
      } else if (p.dist === 0) part.tier = Math.min(part.tier, p.off ? T.offPadsPart : T.padsPart);
    }
    // Where copper is under the pointer, the end of an airwire on it adds nothing: it waits its turn.
    if (found.some((f) => f.tier === T.exact)) for (const f of found) if (f.hit.ref.kind === "airwire" && f.tier === T.near) f.tier = T.airwire;
    return found.sort((a, b) => a.tier - b.tier || a.dist - b.dist || b.kind - a.kind || a.area - b.area || b.r - a.r).map((f) => f.hit);
  }
}

interface Found {
  hit: PickHit;
  tier: number;
  /** Distance from the pointer, for copper and airwires. */
  dist: number;
  kind: number;
  area: number;
  r: number;
  off: boolean;
  /** Smaller on screen than can be aimed at (pads). */
  small: boolean;
}
const TIERS = ["exact", "near", "tinyPart", "miss", "padsPart", "airwire", "offExact", "offNear", "airwireNear", "offPadsPart", "zone", "body", "offZone", "offBody", "offMiss", "tinyPad"] as const;
const T = Object.fromEntries(TIERS.map((k, i) => [k, i])) as Record<(typeof TIERS)[number], number>;
/** At one distance: pad, via, track, airwire. */
const KIND: Partial<Record<PickKind, number>> = { via: 3, track: 2, airwire: 1 };
const PAD = 4;
/** In pick tolerances (3 px each): a part narrower than this, a pad smaller than this. */
const TINY_PART = 8;
const TINY_PAD = 2.5;

/** Map a DOM pick attribute (as `PcbView` asks for it) to a pick kind. */
export const ATTR_KIND: Record<string, PickKind> = {
  "data-footprint-id": "footprint",
  "data-track-id": "track",
  "data-via-id": "via",
  "data-zone-id": "zone",
};
