// 3D board scene. Pure data, no three.js: the viewer renders it and it is never electrical truth.
// Copper, zone fills, holes, outline, cut-outs, silkscreen and bodies come from the engine's board
// geometry (`board_geometry`, ADR-0052: the geometry DRC checks); until the geometry of the
// snapshot's revision arrives they are derived from the snapshot as before. A part without a body
// height in its library definition is listed in `missing`: the viewer draws it at a nominal height
// and says so (ADR-0086); that height never leaves the viewer.
// Scene coordinates are PCB millimetres, Y up, exactly like the IR; the viewer's world is (x, height, -y).
import { layerColour, layerKey, layerName, stackLayers } from "../layers";
import type { BoardGeometry, ComponentDef, CopperLayer, CopperShape, FootprintGeom, ModelQuality, ModelRef, Point, Snapshot } from "../types";
import { outlinePath } from "../render/pcbObjects";
import type { Cavity, LocalPad, PackageInput } from "./classify";

const MM = 1e6;
const toMm = (nm: number) => nm / MM;
/** Solder-mask expansion per side when the project states none (the engine default), mm. */
const MASK_EXPANSION_MM = 0.05;

/** Copper thickness per ounce, in mm. */
const OZ_MM = 0.035;

export interface SceneLayer {
  layer: CopperLayer;
  key: string;
  name: string;
  colour: string;
  /** Slab centre height in mm; the board is centred on y = 0, top surface at +thickness/2. */
  y: number;
  /** Copper slab thickness in mm. */
  thickness: number;
}
export interface SceneTrack { layer: string; ax: number; ay: number; bx: number; by: number; width: number }
export interface ScenePad { layer: string; shape: "rect" | "circle" | "oval"; x: number; y: number; sx: number; sy: number }
export interface SceneVia { x: number; y: number; diameter: number; drill: number; yTop: number; yBottom: number }
export interface SceneZone { layer: string; outline: [number, number][] }
/**
 * One zone's engine fill on a layer, in mm. `loops` are the engine's polygons, outer edges and holes, as
 * flat [x, y, ...] lists (even-odd fill); an older host sends only the rectangles of its raster.
 */
export interface SceneFill { layer: string; zoneId: string; pitch: number; rects: [number, number, number, number][]; loops?: number[][] }
/** One solder-mask opening, mm. */
export interface SceneOpening { side: "top" | "bottom"; shape: ScenePad["shape"]; x: number; y: number; sx: number; sy: number }
/** One drilled hole through the board, mm. `via` holes are tented (no mask opening); `slot` is the full size of an oblong hole. */
export interface SceneHole { x: number; y: number; d: number; plated: boolean; via: boolean; slot?: [number, number] }
/** One silkscreen legend stroke (the fabricated, mask-clipped legend), mm. */
export interface SceneSilk { side: "top" | "bottom"; ax: number; ay: number; bx: number; by: number; width: number }
export interface SceneBody { footprintId: string; refdes: string; side: "top" | "bottom"; x: number; y: number; sx: number; sy: number; height: number }
/** Every placed part and its library model reference (null = no model attached). */
export interface ScenePart { footprintId: string; refdes: string; componentId: string; side: "top" | "bottom"; x: number; y: number; rotationDeg: number; model: ModelRef | null; pkg: PackageInput }

/** Shown per part: a declared quality, UNCLASSIFIED (model attached, trust not declared) or GENERATED (drawn from the footprint; never presented as a real model). */
export type ModelStatus = ModelQuality | "UNCLASSIFIED" | "GENERATED";
export function modelStatus(model: ModelRef | null, loaded: boolean): ModelStatus {
  if (!model || !loaded) return "GENERATED";
  return model.quality ?? "UNCLASSIFIED";
}

export interface SceneCourtyard { side: "top" | "bottom"; x: number; y: number; hw: number; hh: number }

export interface BoardScene {
  outline: [number, number][];
  thickness: number;
  layers: SceneLayer[];
  tracks: SceneTrack[];
  pads: ScenePad[];
  vias: SceneVia[];
  zones: SceneZone[];
  /** Engine zone fills (empty until the board geometry arrives). */
  fills: SceneFill[];
  /** Engine silkscreen legend (empty until the board geometry arrives). */
  silk: SceneSilk[];
  /** Solder-mask openings of both sides. */
  openings: SceneOpening[];
  /** Every drilled hole. */
  holes: SceneHole[];
  /** Board cut-outs (holes through the slab), mm. */
  cutouts: [number, number][][];
  /** "engine": drawn from the board geometry DRC checks; "snapshot": geometry not loaded yet. */
  source: "engine" | "snapshot";
  bodies: SceneBody[];
  parts: ScenePart[];
  courtyards: SceneCourtyard[];
  /** Reference designators whose library definition has no body height (drawn at a nominal one). */
  missing: string[];
  /** Bounding box of everything (mm): [minX, minY, maxX, maxY]. */
  bounds: [number, number, number, number];
}

const rotDeg = (r: unknown) => ({ R90: 90, R180: 180, R270: 270 } as Record<string, number>)[String(r)] ?? 0;
const pt = (p: Point): [number, number] => [toMm(p.x), toMm(p.y)];

/** Outline of a round hole or slot of radius `r` between the end centres a and b (mm). */
export function holeRing(ax: number, ay: number, bx: number, by: number, r: number): [number, number][] {
  const dir = Math.atan2(by - ay, bx - ax);
  const half = (cx: number, cy: number, from: number) =>
    Array.from({ length: 25 }, (_, i): [number, number] => [cx + r * Math.cos(from + (i * Math.PI) / 24), cy + r * Math.sin(from + (i * Math.PI) / 24)]);
  return [...half(bx, by, dir - Math.PI / 2), ...half(ax, ay, dir + Math.PI / 2)];
}

/**
 * Centre heights per copper layer: outer layers sit on the surfaces; inner ones at their depth in the
 * stack-up (copper plus the dielectric gap after each layer, as `SetStackup` sets them, scaled to the
 * board thickness), spread evenly when no gaps are given. `colourOf` is the PCB layer manager's
 * colour (user override or default), so 3D and PCB agree.
 */
export function layerHeights(layers: CopperLayer[], thickness: number, copper: number[], colourOf: (l: CopperLayer) => string = layerColour, gaps: number[] = []): SceneLayer[] {
  const n = layers.length;
  const ct = layers.map((_, i) => Math.max(copper[i] ?? OZ_MM, 0.02));
  const stack = ct.reduce((a, b) => a + b, 0) + gaps.slice(0, n - 1).reduce((a, b) => a + Math.max(b, 0), 0);
  // Without declared dielectric gaps (older stack-ups) the inner layers are spread evenly.
  const useGaps = gaps.length >= n - 1 && gaps.slice(0, n - 1).some((g) => g > 0) && stack > 0;
  let depth = 0;
  return layers.map((l, i) => {
    let y: number;
    if (i === 0) y = thickness / 2 + ct[i] / 2;
    else if (i === n - 1) y = -thickness / 2 - ct[i] / 2;
    else if (useGaps) y = thickness / 2 - ((depth + ct[i] / 2) * thickness) / stack;
    else y = thickness / 2 - (thickness * i) / (n - 1);
    depth += ct[i] + Math.max(gaps[i] ?? 0, 0);
    return { layer: l, key: layerKey(l), name: layerName(l), colour: colourOf(l), y, thickness: ct[i] };
  });
}

/** Height of a side's outer copper face, where parts sit and the mask is drawn. */
export function surfaceOf(sc: Pick<BoardScene, "layers">, side: "top" | "bottom"): number {
  const l = side === "top" ? sc.layers[0] : sc.layers[sc.layers.length - 1];
  return side === "top" ? l.y + l.thickness / 2 : l.y - l.thickness / 2;
}

/** Gap (mm) between neighbouring copper layers at full explode. */
export const EXPLODE_GAP_MM = 4;

/**
 * The scene with its copper layers pulled apart symmetrically about the board centre: `factor` 0 is
 * the real stack-up, 1 separates neighbouring layers by `EXPLODE_GAP_MM`. Vias stretch with the
 * layers they join; parts, silkscreen and courtyards follow the outer layers. View only.
 */
export function explodeScene(sc: BoardScene, factor: number): BoardScene {
  const f = Math.min(Math.max(factor, 0), 1);
  if (f === 0 || sc.layers.length < 2) return sc;
  const mid = (sc.layers.length - 1) / 2;
  const shift = sc.layers.map((_, i) => f * EXPLODE_GAP_MM * (mid - i));
  const near = (y: number) => {
    let best = 0;
    sc.layers.forEach((l, i) => {
      if (Math.abs(l.y - y) < Math.abs(sc.layers[best].y - y)) best = i;
    });
    return shift[best];
  };
  return {
    ...sc,
    layers: sc.layers.map((l, i) => ({ ...l, y: l.y + shift[i] })),
    vias: sc.vias.map((v) => ({ ...v, yTop: v.yTop + near(v.yTop), yBottom: v.yBottom + near(v.yBottom) })),
  };
}

/** An engine pad or opening shape: polygon = rectangle, disc = circle, stadium = oval. */
function shapeOf(i: { shape: CopperShape }): Omit<ScenePad, "layer"> {
  const r = toMm(i.shape.radius);
  if ("polygon" in i.shape.core) {
    const xs = i.shape.core.polygon.map((q) => toMm(q.x));
    const ys = i.shape.core.polygon.map((q) => toMm(q.y));
    const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
    return { shape: "rect", x: (x0 + x1) / 2, y: (y0 + y1) / 2, sx: x1 - x0 + 2 * r, sy: y1 - y0 + 2 * r };
  }
  const [a, b] = i.shape.core.segment;
  const [ax, ay, bx, by] = [toMm(a.x), toMm(a.y), toMm(b.x), toMm(b.y)];
  const round = ax === bx && ay === by;
  return { shape: round ? "circle" : "oval", x: (ax + bx) / 2, y: (ay + by) / 2, sx: Math.abs(bx - ax) + 2 * r, sy: Math.abs(by - ay) + 2 * r };
}

/** The footprint's pads back in its own frame: unrotated and seen from its own side. */
function localPads(fp: FootprintGeom, rotationDeg: number): LocalPad[] {
  const turned = rotationDeg % 180 !== 0;
  // Bare locating holes carry no lead, and pads on the board's other side none that is drawn.
  return fp.pads.filter((q) => q.plated !== false && (q.side ?? fp.side) === fp.side).map((pad) => {
    const [dx, dy] = [toMm(pad.position.x - fp.position.x), toMm(pad.position.y - fp.position.y)];
    const [x, y] = rotationDeg === 90 ? [dy, -dx] : rotationDeg === 180 ? [-dx, -dy] : rotationDeg === 270 ? [-dy, dx] : [dx, dy];
    const [sx, sy] = [toMm(pad.size_x), toMm(pad.size_y)];
    return { number: pad.number, x: fp.side === "bottom" ? -x : x, y, sx: turned ? sy : sx, sy: turned ? sx : sy, round: pad.shape === "circle", drill: pad.kind === "tht" ? toMm(pad.drill ?? 0) || null : null };
  });
}

/** The room in a hollow part, as `FootprintDef::cavity` finds it: the stated outlines, else the holes of the courtyard. */
function cavityOf(def: ComponentDef | undefined): Cavity | undefined {
  const stated = def?.footprint?.body_cavity;
  const loops = stated?.outlines?.length ? stated.outlines : (def?.footprint?.courtyard ?? []).flatMap((r) => r.holes ?? []);
  if (!loops.length) return undefined;
  return { rooms: loops.map((l) => outlinePath(l.points, l.arcs).map(pt)), clear: stated?.clear_height ? toMm(stated.clear_height) : null, stated: !!stated };
}

/**
 * The 3D scene of a snapshot. `g` is the engine board geometry; it is used when it belongs to the
 * snapshot's revision (a stale one is ignored, never mixed with a newer snapshot).
 */
export function buildScene(s: Snapshot, colourOf: (l: CopperLayer) => string = layerColour, g: BoardGeometry | null = null): BoardScene {
  const p = s.project;
  const geo = g && g.revision === p.revision ? g : null;
  const stackup = p.pcb.board.stackup;
  const order = stackLayers(stackup).map((l) => l.layer);
  const thickness = geo ? geo.thickness_mm : stackup && stackup.board_thickness > 0 ? toMm(stackup.board_thickness) : 1.6;
  const copper = order.map((l) => {
    const sl = stackup?.layers.find((x) => layerKey(x.layer) === layerKey(l));
    return (sl?.copper_oz ?? 1) * OZ_MM;
  });
  const gaps = order.map((l) => (stackup?.layers.find((x) => layerKey(x.layer) === layerKey(l))?.dielectric_after_um ?? 0) / 1000);
  const layers = layerHeights(order, thickness, copper, colourOf, stackup?.layers.length ? gaps : []);
  const byKey = new Map(layers.map((l) => [l.key, l]));
  const top = layers[0];
  const bottom = layers[layers.length - 1];
  const sideLayer = (side: "top" | "bottom") => (side === "top" ? top : bottom);

  // Engine copper: every track chord (arc tracks arrive flattened), pad and via barrel per layer.
  const items = (geo?.copper ?? []).filter((i) => byKey.has(layerKey(i.layer)));
  const tracks: SceneTrack[] = geo
    ? items.flatMap((i) => {
        if (i.kind !== "track" || !("segment" in i.shape.core)) return [];
        const [[ax, ay], [bx, by]] = i.shape.core.segment.map(pt);
        return [{ layer: layerKey(i.layer), ax, ay, bx, by, width: toMm(2 * i.shape.radius) }];
      })
    : Object.values(p.pcb.tracks)
        .filter((t) => byKey.has(layerKey(t.layer)))
        .map((t) => {
          const [ax, ay] = pt(t.a);
          const [bx, by] = pt(t.b);
          return { layer: layerKey(t.layer), ax, ay, bx, by, width: toMm(t.width) };
        });

  const pads: ScenePad[] = geo ? items.filter((i) => i.kind === "pad").map((i) => ({ layer: layerKey(i.layer), ...shapeOf(i) })) : [];
  const bodies: SceneBody[] = [];
  const courtyards: SceneCourtyard[] = [];
  const missing: string[] = geo ? [...geo.missing_models] : [];
  const parts: ScenePart[] = [];
  for (const fp of s.geometry.footprints) {
    const [cx, cy] = pt(fp.position);
    courtyards.push({ side: fp.side, x: cx, y: cy, hw: toMm(fp.half_w), hh: toMm(fp.half_h) });
    if (!geo)
      for (const pad of fp.pads.filter((q) => q.plated !== false)) {
        const [x, y] = pt(pad.position);
        const base = { shape: pad.shape, x, y, sx: toMm(pad.size_x), sy: toMm(pad.size_y) };
        // A through-hole pad is copper on both outer layers; an SMD pad on its footprint's side unless it says otherwise.
        if (pad.kind === "tht") {
          pads.push({ ...base, layer: top.key });
          pads.push({ ...base, layer: bottom.key });
        } else pads.push({ ...base, layer: sideLayer(pad.side ?? fp.side).key });
      }
    const inst = p.pcb.footprints[fp.id];
    const def = inst ? (p.library?.[inst.component_id] as unknown as ComponentDef | undefined) : undefined;
    const model = (def as unknown as { model3d?: { model_ref?: ModelRef | null } } | undefined)?.model3d?.model_ref ?? null;
    const rotationDeg = rotDeg(inst?.rotation);
    const turned = rotationDeg % 180 !== 0;
    const height = def?.footprint?.body_height;
    parts.push({
      footprintId: fp.id,
      refdes: fp.refdes,
      componentId: inst?.component_id ?? "",
      side: fp.side,
      x: cx,
      y: cy,
      rotationDeg,
      model,
      pkg: {
        footprint: def?.footprint?.name ?? inst?.component_id ?? "",
        component: `${inst?.component_id ?? ""} ${def?.name ?? ""}`,
        category: def?.category ?? "",
        refdes: fp.refdes,
        value: p.schematic?.symbols?.[fp.symbol_id]?.value ?? "",
        mpn: def?.mpn ?? null,
        height: height != null && height > 0 ? toMm(height) : null,
        halfW: toMm(turned ? fp.half_h : fp.half_w),
        halfH: toMm(turned ? fp.half_w : fp.half_h),
        openTop: def?.footprint?.body_cavity?.open_top ?? false,
        cavity: cavityOf(def),
        pads: localPads(fp, rotationDeg),
      },
    });
    if (geo) continue;
    const h = def?.footprint?.body_height;
    if (h == null || h <= 0) {
      missing.push(fp.refdes);
      continue;
    }
    // Body footprint approximated as 85 % of the courtyard (same rule as eak-engineering scene3d).
    bodies.push({ footprintId: fp.id, refdes: fp.refdes, side: fp.side, x: cx, y: cy, sx: toMm(fp.half_w) * 2 * 0.85, sy: toMm(fp.half_h) * 2 * 0.85, height: toMm(h) });
  }
  // Engine bodies (scene3d::build): a part whose library has no body height is in `missing`.
  for (const b of geo?.bodies ?? []) bodies.push({ footprintId: b.footprint_id, refdes: b.refdes, side: b.side, x: b.x, y: b.y, sx: b.sx, sy: b.sy, height: b.sz });

  const span = (keys: string[], x: number, y: number, diameter: number, drill: number): SceneVia => {
    const ls = keys.map((k) => byKey.get(k)).filter((l): l is SceneLayer => !!l);
    const hi = Math.max(...ls.map((l) => l.y + l.thickness / 2));
    const lo = Math.min(...ls.map((l) => l.y - l.thickness / 2));
    return { x, y, diameter, drill, yTop: hi, yBottom: lo };
  };
  let vias: SceneVia[];
  if (geo) {
    const barrels = new Map<string, { at: Point; d: number; keys: string[] }>();
    for (const i of items.filter((it) => it.kind === "via" && "segment" in it.shape.core)) {
      const at = (i.shape.core as { segment: [Point, Point] }).segment[0];
      const b = barrels.get(i.object_id) ?? { at, d: 2 * i.shape.radius, keys: [] };
      b.keys.push(layerKey(i.layer));
      barrels.set(i.object_id, b);
    }
    const drillOf = new Map(geo.holes.filter((h) => h.pad === "").map((h) => [h.object_id, h.drill]));
    vias = [...barrels].map(([id, b]) => span(b.keys, toMm(b.at.x), toMm(b.at.y), toMm(b.d), toMm(drillOf.get(id) ?? 0)));
  } else
    vias = Object.values(p.pcb.vias).map((v) => {
      const [x, y] = pt(v.position);
      const a = byKey.get(layerKey(v.from ?? "top")) ?? top;
      const b = byKey.get(layerKey(v.to ?? "bottom")) ?? bottom;
      return span([a.key, b.key], x, y, toMm(v.diameter), toMm(v.drill));
    });

  // Zone outlines from the IR; their copper is the engine fill (the polygons DRC checks).
  const zones: SceneZone[] = Object.values(p.pcb.zones)
    .filter((z) => byKey.has(layerKey(z.layer)))
    .map((z) => ({ layer: layerKey(z.layer), outline: z.outline.map(pt) }));
  const fills: SceneFill[] = (geo?.fill_views ?? [])
    .filter((f) => byKey.has(layerKey(f.layer)))
    .map((f) => ({ layer: layerKey(f.layer), zoneId: f.zone_id, pitch: toMm(f.pitch), rects: f.rects.map(([x0, y0, x1, y1]) => [toMm(x0), toMm(y0), toMm(x1), toMm(y1)] as [number, number, number, number]), loops: f.polygons?.flatMap((g) => [g.outer, ...g.holes].map((ring) => ring.flatMap(([x, y]) => [toMm(x), toMm(y)]))) }));
  const silk: SceneSilk[] = geo
    ? (["top", "bottom"] as const).flatMap((side) =>
        geo.silk[side].map((st) => {
          const [ax, ay] = pt(st.a);
          const [bx, by] = pt(st.b);
          return { side, ax, ay, bx, by, width: toMm(st.width) };
        }),
      )
    : [];

  // Mask openings as fabricated; without them (older host, or geometry still loading) each pad plus
  // the board expansion.
  const expansion = p.manufacturing ? toMm(p.manufacturing.mask_expansion) : MASK_EXPANSION_MM;
  const openings: SceneOpening[] = geo?.mask
    ? [...geo.mask.top.map((shape) => ({ side: "top" as const, ...shapeOf({ shape }) })), ...geo.mask.bottom.map((shape) => ({ side: "bottom" as const, ...shapeOf({ shape }) }))]
    : pads.flatMap(({ layer, ...q }) => {
        const side = layer === top.key ? ("top" as const) : layer === bottom.key ? ("bottom" as const) : null;
        return side ? [{ side, ...q, sx: q.sx + 2 * expansion, sy: q.sy + 2 * expansion }] : [];
      });

  const holes: SceneHole[] = vias.filter((v) => v.drill > 0).map((v) => ({ x: v.x, y: v.y, d: v.drill, plated: true, via: true }));
  for (const fp of s.geometry.footprints)
    for (const pad of fp.pads) {
      if (pad.kind !== "tht" || !pad.drill) continue;
      // The engine geometry's bare holes are cut-outs already (`bare` below).
      if (geo && pad.plated === false) continue;
      const [x, y] = pt(pad.position);
      const d = toMm(pad.drill);
      // A hole at least as wide as its pad has no copper left around it: unplated.
      const plated = pad.plated !== false && Math.min(pad.size_x, pad.size_y) > pad.drill;
      const slot = pad.slot ? { slot: [toMm(Math.abs(pad.slot[1].x - pad.slot[0].x)) + d, toMm(Math.abs(pad.slot[1].y - pad.slot[0].y)) + d] as [number, number] } : {};
      holes.push({ x, y, d, plated, via: false, ...slot });
    }

  const outline = (geo ? geo.outline : p.pcb.board.outline).map(pt);
  // Bare (non-plated) holes go through the slab like cut-outs; plated ones are in `holes`.
  const bare = (geo?.holes ?? []).filter((h) => h.plated === false).map((h) => holeRing(...pt(h.ends?.[0] ?? h.center), ...pt(h.ends?.[1] ?? h.center), toMm(h.drill) / 2));
  const cutouts = [...(geo?.cutouts ?? []).map((c) => c.map(pt)), ...bare];
  const xs: number[] = [];
  const ys: number[] = [];
  const add = (x: number, y: number) => {
    xs.push(x);
    ys.push(y);
  };
  outline.forEach(([x, y]) => add(x, y));
  if (outline.length < 3) {
    // No usable outline: frame the footprints and tracks instead (nothing is drawn for the slab).
    courtyards.forEach((c) => {
      add(c.x - c.hw, c.y - c.hh);
      add(c.x + c.hw, c.y + c.hh);
    });
    tracks.forEach((t) => {
      add(t.ax, t.ay);
      add(t.bx, t.by);
    });
  }
  const bounds: [number, number, number, number] = xs.length ? [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)] : [0, 0, 10, 10];
  return { outline, thickness, layers, tracks, pads, vias, zones, fills, silk, openings, holes, cutouts, source: geo ? "engine" : "snapshot", bodies, parts, courtyards, missing, bounds };
}
