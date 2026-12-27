// Scene renderer contract (Phase 1 slice A4, architecture decision AD-4).
//
// A scene is a flat render-object table plus a layer draw-order stack. The same table feeds
// drawing (any `SceneRenderer` backend), picking (`pick.ts`) and, later, the object tree and the
// property panel. Coordinates are view millimetres with Y pointing down (`viewport.ts` `toView`),
// the same space the SVG canvas and the pointer contract (`onPoint`, `onHover`, `onDrag`) use.
//
// The object model follows the render-output design of the EasyEDA viewer (scene + flat pick table
// + layer order + constant-pixel annotations), re-implemented here; no code is taken from it.
import type { Id } from "../types";
import type { Pour } from "./pour";

/** Axis-aligned box in view millimetres. */
export interface Box {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

export type Pt = [number, number];

/** What a pick can return: the IR object a render object stands for. */
/** `pin`, `pad` and `graphic` are the symbol and footprint editors' objects (D2): a pin or pad number, a graphic index. */
/** `airwire` is an open connection; its id is the name of its net. */
export type PickKind = "footprint" | "track" | "via" | "zone" | "airwire" | "pin" | "pad" | "graphic";
export interface PickRef {
  kind: PickKind;
  id: Id;
}

/**
 * One drawing primitive. Colours are a CSS colour, or a design-token name starting with `--`
 * (resolved by the backend against the document, so the canvas follows the theme).
 */
export type DrawOp =
  | { t: "seg"; a: Pt; b: Pt; width: number; colour: string; alpha?: number }
  /** `alpha` is the opacity of the fill; of the stroke when there is no fill. */
  | { t: "poly"; pts: Pt[]; fill?: string; stroke?: string; lineWidth?: number; alpha?: number }
  /**
   * The copper of a filled zone: solid in `fill` at `alpha`, or, with `hatch` (degrees), thin parallel
   * lines of that colour cut off at the edge of the copper.
   */
  | { t: "pour"; pour: Pour; fill: string; alpha?: number; hatch?: number }
  | { t: "rect"; x: number; y: number; w: number; h: number; radius: number; fill?: string; stroke?: string; lineWidth?: number }
  | { t: "circle"; cx: number; cy: number; r: number; fill?: string; stroke?: string; lineWidth?: number }
  /** World-size text (scales with zoom), e.g. a reference designator. Hidden under `minPx` pixels. */
  | { t: "text"; x: number; y: number; text: string; size: number; colour: string; minPx: number }
  /**
   * Constant-pixel annotation: drawn at `px` screen pixels whatever the zoom, and only when it fits
   * inside `fitW` x `fitH` view millimetres (a pad, a track run). Pad numbers and net names.
   */
  | { t: "label"; x: number; y: number; text: string; px: number; colour: string; fitW: number; fitH: number; angle: number };

export interface RenderObject {
  /** Unique within the scene, stable across rebuilds (used for dirty-rect diffs). */
  key: string;
  /** The IR object this stands for when picked; null for decoration (outline, labels, airwires). */
  ref: PickRef | null;
  /** Render layer it is drawn on (see `RenderLayer.key`). */
  layerKey: string;
  /** Coarse pick and fit box. */
  bbox: Box;
  /** Precise pick: is view point (x, y) on the object within `tol` mm? */
  hit: (x: number, y: number, tol: number) => boolean;
  /** Copper and airwires: distance in mm from (x, y), 0 on the object. Of two near misses the nearer wins. */
  dist?: (x: number, y: number) => number;
  /** Selection outline that hugs the object's path (tracks, zones). */
  pathPts?: Pt[];
  /** Selection box polygon (footprints, pads). */
  selPoly?: Pt[];
  /** Footprints with a real courtyard: its closed lines, holes too. The selection tint fills only this. */
  area?: Pt[][];
  /** Copper layers it can be picked on; through-hole objects list every layer they span. */
  pickLayers?: string[];
  /**
   * Footprints: the outer copper layer they sit on. They stay pickable on every layer, but with
   * another layer active a track or via of that layer under the pointer is picked first.
   */
  sideLayer?: string;
  /** Pads: the pad number (`ref` is the footprint, so tools that act on parts need not know pads). */
  pad?: string;
  /** Footprint that owns it (pads, courtyard, refdes), for drag previews. */
  owner?: Id;
  ops: DrawOp[];
  /** Content signature: equal signatures draw identically (dirty-rect diff). */
  sig: string;
}

export interface RenderLayer {
  key: string;
  /** Draw order, back to front. */
  order: number;
  /** Layer opacity (the copper layers that are not active are dimmed). */
  alpha: number;
  /** Annotation layers are drawn live at constant pixel size and never cached. */
  annotation?: boolean;
}

export interface Scene {
  /** Sorted back to front. */
  layers: RenderLayer[];
  objects: RenderObject[];
  /** Extents of everything in the scene, or null when empty. */
  bounds: Box | null;
}

/** A view: world point (x0, y0) is the top-left pixel; `scale` CSS pixels per millimetre. */
export interface ViewTransform {
  x0: number;
  y0: number;
  scale: number;
  /** Pane size in CSS pixels. */
  width: number;
  height: number;
  /** Device pixel ratio. */
  dpr: number;
}

/** Dynamic, uncached drawing over the scene: selection, highlights, drag previews. */
export interface OverlayItem {
  pts: Pt[];
  closed: boolean;
  colour: string;
  /** Line width in screen pixels (constant whatever the zoom). */
  px: number;
  fill?: string;
  /** What `fill` covers (closed lines, even-odd) when it is not the inside of `pts`. */
  area?: Pt[][];
  dash?: number[];
}

export interface OverlayScene {
  /** A canvas-coloured veil of this opacity over the scene, under `lit` and `items` (net highlight). */
  veil?: number;
  /** Scene objects drawn again over the veil at full opacity, back to front. */
  lit?: RenderObject[];
  items: OverlayItem[];
  /** Footprints drawn translated by `delta` (view mm) while they are dragged. */
  moving?: { owners: Set<Id>; delta: Pt } | null;
}

export interface PickOptions {
  /** Pick tolerance in view mm (usually a few screen pixels / scale). */
  tol?: number;
  /** Only objects of these kinds. */
  kinds?: PickKind[];
  /**
   * Active-layer-exclusive picking: only objects pickable on this copper layer (`pickLayers`);
   * a miss is a miss and never falls through to other layers. Objects without `pickLayers`
   * (footprints) stay pickable, below the active layer's tracks when they sit on another layer.
   */
  activeLayer?: string;
}

export interface PickHit {
  ref: PickRef;
  object: RenderObject;
}

export interface RenderStats {
  /** Layers redrawn completely this frame. */
  fullLayers: number;
  /** Dirty rectangles redrawn this frame (pan strips and changed objects). */
  dirtyRects: number;
  /** Layers shown from the offscreen composite without redrawing any of it. */
  cachedLayers: number;
  /** Layers drawn straight to the screen (over the cache memory budget, or annotations). */
  directLayers: number;
  /** Annotation layers skipped because none of their labels fits at this zoom (level of detail). */
  lodLayers: number;
  /** Render objects drawn this frame. */
  drawn: number;
  /**
   * The frame shows the cache scaled while a zoom moves; it is redrawn sharp by a frame rendered
   * once the zoom has been still for `SETTLE_MS` (`canvas2d.ts`). The host must request that frame.
   */
  stale: boolean;
  ms: number;
}

/**
 * A scene backend. Canvas2D is the first (`canvas2d.ts`); the SVG markup in `PcbView.tsx` stays as
 * the fallback path behind the renderer flag (`flag.ts`), and SVG remains the export backend.
 */
export interface SceneRenderer {
  setScene(scene: Scene): void;
  setOverlay(overlay: OverlayScene): void;
  render(view: ViewTransform): RenderStats;
  pick(x: number, y: number, opts?: PickOptions): PickHit | null;
  /** Drop every cache (theme change, context loss). */
  invalidate(): void;
  dispose(): void;
}
