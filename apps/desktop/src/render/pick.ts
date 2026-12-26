// Picking from the render-object table: coarse grid lookup on `bbox`, then the object's precise
// `hit`. It replaces DOM hit-testing (`closest("[data-footprint-id]")`) when the PCB is drawn on
// a canvas, and returns what the SVG view's topmost element would have been:
//   vias > footprints (and their pads) > tracks > zones,
// the stacking order of the SVG markup, ties broken by draw order (later wins). With an active layer,
// a footprint on another layer ranks under the active layer's tracks (they are drawn over it) and
// still over zones, so parts stay pickable over a board-wide pour.
import { boxOfPts, GridIndex } from "./geometry";
import type { PickHit, PickKind, PickOptions, RenderObject, Scene } from "./types";

const PRIORITY: Record<PickKind, number> = { zone: 1, track: 2, footprint: 3, via: 4, graphic: 1, pad: 3, pin: 4 };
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
      if (!ref) continue;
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
   * does not stop at the active layer; it prefers it. In order:
   *   1. vias, pads and tracks of the active layer: exactly under the pointer, then within `tol`;
   *   2. the part on the active side (the smallest first), whose body never hides 1;
   *   3. the same on the other layers;
   *   4. zones (outline or visible fill), active layer first.
   * Zoomed out, a pad or a part of a few pixels cannot be aimed at: such a pad ranks under its part,
   * and such a part over copper that is only near the pointer.
   */
  stack(x: number, y: number, opts: Pick<PickOptions, "tol" | "activeLayer"> = {}): PickHit[] {
    const tol = opts.tol ?? 0;
    const found: { hit: PickHit; tier: number; kind: number; area: number; r: number }[] = [];
    for (const i of this.grid.query({ minX: x - tol, minY: y - tol, maxX: x + tol, maxY: y + tol })) {
      const o = this.items[i];
      const ref = o.ref;
      if (!ref || !o.hit(x, y, tol)) continue;
      // A part's `bbox` also covers its designator; its selection box is the body.
      const box = o.selPoly ? boxOfPts(o.selPoly) : o.bbox;
      const w = box.maxX - box.minX;
      const h = box.maxY - box.minY;
      const layers = o.sideLayer !== undefined ? [o.sideLayer] : o.pickLayers;
      const off = opts.activeLayer !== undefined && !!layers && !layers.includes(opts.activeLayer) ? OFF_LAYER : 0;
      let tier: number;
      if (ref.kind === "zone") tier = off ? T_ZONE + 1 : T_ZONE;
      else if (ref.kind === "footprint" && o.pad === undefined) tier = off + (Math.min(w, h) < TINY_PART * tol ? T_TINY_PART : T_PART);
      else if (o.pad !== undefined && Math.max(w, h) < TINY_PAD * tol) tier = off + T_TINY_PAD;
      else tier = off + (o.hit(x, y, 0) ? T_EXACT : o.hit(x, y, tol / 2) ? T_NEAR : T_NEAR + 0.5);
      const kind = ref.kind === "via" ? 3 : o.pad !== undefined ? 2 : 1;
      found.push({ hit: { ref, object: o }, tier, kind, area: w * h, r: this.rank[i] });
    }
    return found.sort((a, b) => a.tier - b.tier || b.kind - a.kind || a.area - b.area || b.r - a.r).map((f) => f.hit);
  }
}

const T_EXACT = 0;
const T_TINY_PART = 1;
const T_NEAR = 2;
const T_PART = 3;
const T_TINY_PAD = 4;
const OFF_LAYER = 5;
const T_ZONE = 10;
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
