// PCB scene builder: snapshot -> render-object table + layer draw-order stack. Pure, so the
// same table drives the Canvas2D backend, picking and the parity tests.
//
// Draw order, back to front (re-implemented from the EasyEDA viewer's PCB stack; EAK has no mask,
// paste or assembly layers yet, so those slots are empty):
//   the inactive copper layers, from the bottom of the board up, each dimmed to `INACTIVE_ALPHA`
//   < vias that do not reach the active layer (blind, buried), dimmed
//   < the ACTIVE copper layer, opaque
//   < multi-layer (through-hole pads, vias reaching the active layer) < multi-layer pad numbers
//   < board outline < ratsnest < drill holes on top.
// Within one copper layer: zone < copper (tracks, SMD pads) < net names < pad numbers < silk
// (courtyard, refdes; outer layers only).
// Colour: tracks, SMD pads and zones use their layer's colour from the Layers panel (`colourOf`).
// Objects on every layer (through-hole pads, vias) use one multi-layer colour, `--c-via`, so they
// are never mistaken for copper of one layer. Silkscreen keeps its own colour.
// Net names and pad numbers are drawn live over the composited copper (`canvas2d.ts`), so only the
// active layer's are built: a buried layer's text must not sit on top of the active copper.
import { layerKey, padSide, viaLayers } from "../layers";
import type { CopperLayer, FillView, Point, SilkStroke, Snapshot, Zone } from "../types";
import { mm, toView } from "../viewport";
import { boxDist, boxOfPts, grow, inBox, inRings, polyEdgeDist, rectPoly, segDist, union } from "./geometry";
import type { Box, DrawOp, Pt, RenderLayer, RenderObject, Scene } from "./types";
import { dimensionDrawing, outlinePath, trackPath } from "./pcbObjects";
import { filledAt } from "./pour";

export interface PcbSceneOptions {
  /** Copper layers in stack order, top first. */
  order: CopperLayer[];
  /**
   * Hidden layer keys: copper layers (their zones, tracks and net names are left out, as in the SVG
   * view) and "outline" (the board edge).
   */
  hidden: Set<string>;
  colourOf: (l: CopperLayer) => string;
  /** Active copper layer key: drawn last (on top) and opaque; the other copper layers are dimmed. */
  activeLayer: string;
  /** Unrouted connections to draw as ratsnest, or null to hide them. */
  airwires: [string, Point, Point][] | null;
  /** Outline view (slice C1): tracks, pads, vias and zones drawn as outlines, not filled. */
  outlineView?: boolean;
  /**
   * Engine zone fills for this revision (slice E5): the copper the engine fill leaves (the DRC
   * raster), drawn for the zones of the active layer only (`drawnFill`). Absent or null (not
   * computed yet): every zone is its outline alone.
   */
  fills?: FillView[] | null;
  /**
   * The engine silkscreen legend for this revision (ADR-0052: the legend DRC and the Gerber use).
   * When present it is drawn on each side's silk in place of the plain refdes label; absent or
   * null: the refdes label is drawn as before.
   */
  silk?: { top: SilkStroke[]; bottom: SilkStroke[] } | null;
}

/** Outline-view line width in view mm. */
export const OUTLINE_VIEW_MM = 0.05;

/** The outline-view form of a drawing op: fills become strokes, a track its rectangle outline. */
export function outlineOp(op: DrawOp): DrawOp {
  switch (op.t) {
    case "seg": {
      const [ax, ay] = op.a;
      const [bx, by] = op.b;
      const len = Math.hypot(bx - ax, by - ay) || 1;
      const h = op.width / 2;
      const ux = ((bx - ax) / len) * h;
      const uy = ((by - ay) / len) * h;
      const pts: Pt[] = [
        [ax - ux - uy, ay - uy + ux],
        [bx + ux - uy, by + uy + ux],
        [bx + ux + uy, by + uy - ux],
        [ax - ux + uy, ay - uy - ux],
      ];
      return { t: "poly", pts, stroke: op.colour, lineWidth: OUTLINE_VIEW_MM, alpha: op.alpha };
    }
    case "poly":
      return { ...op, fill: undefined, stroke: op.stroke ?? op.fill, lineWidth: OUTLINE_VIEW_MM };
    case "rect":
    case "circle":
      return op.fill ? { ...op, fill: undefined, stroke: op.fill, lineWidth: OUTLINE_VIEW_MM } : op;
    default:
      return op;
  }
}

/** Pad-number and net-name size in screen pixels. */
export const ANNOTATION_PX = 10;
/** Every copper layer but the active one is drawn at this opacity. */
export const INACTIVE_ALPHA = 0.35;
/** Colour of copper that is on every layer: through-hole pads and vias. */
export const MULTI_LAYER_COLOUR = "--c-via";

/** Copper layer keys back to front: from the bottom of the board up, the active layer last. */
export function copperDrawOrder(order: CopperLayer[], activeLayer: string): string[] {
  const keys = order.map(layerKey).reverse();
  return keys.includes(activeLayer) ? [...keys.filter((k) => k !== activeLayer), activeLayer] : keys;
}

/** The layer stack for a board with these copper layers (top first). */
export function pcbLayers(order: CopperLayer[], activeLayer: string): RenderLayer[] {
  const layers: RenderLayer[] = [];
  const push = (key: string, alpha: number, annotation?: boolean) => layers.push({ key, order: layers.length, alpha, annotation });
  const stack = copperDrawOrder(order, activeLayer);
  for (const [i, k] of stack.entries()) {
    const alpha = k === activeLayer ? 1 : INACTIVE_ALPHA;
    if (i === stack.length - 1) push("multi:off", INACTIVE_ALPHA);
    push(`${k}:zone`, alpha);
    push(`${k}:copper`, alpha);
    push(`${k}:netNames`, alpha, true);
    if (k === "top" || k === "bottom") {
      push(`${k}:padNumbers`, alpha, true);
      push(`${k}:silk`, alpha);
    }
  }
  push("multi", 1);
  push("multi:padNumbers", 1, true);
  push("outline", 1);
  push("ratsnest", 1);
  push("drill", 1);
  return layers;
}

/** Zone outline width in view mm. */
export const ZONE_LINE_MM = 0.08;

/**
 * The fill a zone is drawn with, or null when only its outline is drawn. Both renderers use it: a
 * pour is solid only on the active copper layer, only once the engine has filled it, and never in
 * outline view. An unfilled zone, and any zone of another layer (an inner plane under the layer
 * being routed), leaves the board clear.
 */
export function drawnFill(z: Zone, o: { activeLayer: string; outlineView?: boolean; fills?: FillView[] | null }): FillView | null {
  if (o.outlineView || layerKey(z.layer) !== o.activeLayer) return null;
  const f = o.fills?.find((x) => x.zone_id === z.id);
  return f && f.rects.length > 0 ? f : null;
}

/** A fill rectangle `[x0, y0, x1, y1]` (board nm) as its four view corners. */
export function rectPts([x0, y0, x1, y1]: [number, number, number, number]): Pt[] {
  return [toView({ x: x0, y: y0 }), toView({ x: x1, y: y0 }), toView({ x: x1, y: y1 }), toView({ x: x0, y: y1 })];
}

/** A fill rectangle as a view box. */
function rectBox(r: [number, number, number, number]): Box {
  return boxOfPts(rectPts(r));
}

/** A fill as one SVG path (one subpath per rectangle), in view mm. */
export function fillPath(f: FillView): string {
  return f.rects
    .map((r) => {
      const [[ax, ay], , [cx, cy]] = rectPts(r);
      return `M${ax} ${ay}H${cx}V${cy}H${ax}Z`;
    })
    .join("");
}

/** Content signature of a fill (rectangle count plus a running hash of the corners). */
function fillSig(f: FillView): string {
  let h = 0;
  for (const r of f.rects) for (const v of r) h = (h * 31 + v / f.pitch) | 0;
  return `${f.pitch}:${f.rects.length}:${h}`;
}

/** Text that reads left to right: track angle folded into (-90°, 90°]. */
function readableAngle(a: Pt, b: Pt): number {
  let ang = Math.atan2(b[1] - a[1], b[0] - a[0]);
  if (ang > Math.PI / 2) ang -= Math.PI;
  if (ang <= -Math.PI / 2) ang += Math.PI;
  return ang;
}

export function buildPcbScene(s: Snapshot, o: PcbSceneOptions): Scene {
  const { pcb } = s.project;
  const layers = pcbLayers(o.order, o.activeLayer);
  const objects: RenderObject[] = [];
  const shown = (l: CopperLayer) => !o.hidden.has(layerKey(l));
  const allCopper = o.order.map(layerKey);

  // Zones (pours sit under the copper of their layer). A zone is its outline; its engine fill is
  // drawn, and picked, only where `drawnFill` says so, so nothing else ever tints the board. Off the
  // active layer the outline is dimmed with the rest of its layer (`INACTIVE_ALPHA`).
  for (const z of Object.values(pcb.zones)) {
    if (!shown(z.layer)) continue;
    const pts = z.outline.map(toView);
    const c = o.colourOf(z.layer);
    const lk = layerKey(z.layer);
    const fill = drawnFill(z, o);
    const rects = (fill?.rects ?? []).map(rectBox);
    const ops: DrawOp[] = [];
    if (rects.length) ops.push({ t: "rects", rects, fill: c });
    ops.push({ t: "poly", pts, stroke: c, lineWidth: ZONE_LINE_MM, alpha: 1 });
    objects.push({
      key: `zone:${z.id}`,
      ref: { kind: "zone", id: z.id },
      layerKey: `${lk}:zone`,
      // Everything drawn is inside the box (the raster may pass the outline by under one cell), so
      // the dirty rectangle of a removed zone clears all of it.
      bbox: boxOfPts(pts, Math.max(ZONE_LINE_MM / 2, fill ? mm(fill.pitch) : 0)),
      hit: (x, y, tol) => polyEdgeDist(pts, x, y) <= tol || (fill !== null && filledAt(fill, x, y)),
      pathPts: pts,
      pickLayers: [lk],
      ops,
      sig: `${pts.join(";")}|${c}|fill:${fill ? fillSig(fill) : "none"}`,
    });
  }

  // Tracks and their net names.
  for (const t of Object.values(pcb.tracks)) {
    if (!shown(t.layer)) continue;
    const a = toView(t.a);
    const b = toView(t.b);
    const w = mm(t.width);
    const c = o.colourOf(t.layer);
    const lk = layerKey(t.layer);
    // An arc track (schema v4) is drawn and picked as its chords.
    const path = trackPath(t).map(toView);
    const segs = path.slice(1).map((q, i): [Pt, Pt] => [path[i], q]);
    const dist = (x: number, y: number) => Math.max(0, segs.reduce((d, [p, q]) => Math.min(d, segDist(x, y, p, q)), Infinity) - w / 2);
    objects.push({
      key: `track:${t.id}`,
      ref: { kind: "track", id: t.id },
      layerKey: `${lk}:copper`,
      bbox: boxOfPts(path, w / 2),
      hit: (x, y, tol) => dist(x, y) <= tol,
      dist,
      pathPts: path,
      pickLayers: [lk],
      ops: segs.map(([p, q]): DrawOp => ({ t: "seg", a: p, b: q, width: w, colour: c })),
      sig: `${path.join(";")}|${w}|${c}`,
    });
    if (t.net && lk === o.activeLayer) {
      const len = Math.hypot(b[0] - a[0], b[1] - a[1]);
      const mid: Pt = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
      objects.push({
        key: `netname:${t.id}`,
        ref: null,
        layerKey: `${lk}:netNames`,
        bbox: boxOfPts([a, b], w / 2),
        hit: () => false,
        ops: [{ t: "label", x: mid[0], y: mid[1], text: t.net, px: ANNOTATION_PX, colour: "--c-text", fitW: len, fitH: w, angle: readableAngle(a, b) }],
        sig: `${mid}|${t.net}|${len}|${w}`,
      });
    }
  }

  // Footprints: courtyard + refdes on the side's silk, pads on copper (SMD) or multi-layer (THT).
  // A pad picks its footprint, as clicking a pad inside the SVG footprint group does. A real courtyard
  // (ADR-0121) is drawn and picked as its own shape: the hollow of a ring belongs to what stands in it.
  for (const f of s.geometry.footprints) {
    const [x, y] = toView(f.position);
    const hw = mm(f.half_w);
    const hh = mm(f.half_h);
    const court: Box = { minX: x - hw, minY: y - hh, maxX: x + hw, maxY: y + hh };
    const rings = f.courtyard?.length ? f.courtyard.map((r) => r.map(toView)) : null;
    const inCourt = (hx: number, hy: number, tol: number) => inBox(court, hx, hy, tol) && (!rings || inRings(rings, hx, hy, tol));
    const fside = f.side === "bottom" ? "bottom" : "top";
    const padBoxes: Box[] = [];
    for (const p of f.pads) {
      const [px, py] = toView(p.position);
      const w = mm(p.size_x);
      const h = mm(p.size_y);
      const tht = p.kind === "tht";
      const pside = tht ? fside : padSide(f, p);
      // A bare hole (NPTH) has no copper: it is picked like a pad but only its hole is drawn.
      const bare = p.plated === false;
      // Hidden layers: an SMD pad goes with the side it is on, a through-hole pad with the last copper layer.
      if (tht ? !bare && !o.order.some(shown) : !shown(pside)) continue;
      const r = p.shape === "rect" ? 0 : Math.min(w, h) / 2;
      const pb: Box = { minX: px - w / 2, minY: py - h / 2, maxX: px + w / 2, maxY: py + h / 2 };
      // A pad on the board's other side is picked there, never through the part's body.
      if (pside === fside) padBoxes.push(pb);
      const fill = tht ? MULTI_LAYER_COLOUR : o.colourOf(pside);
      const op: DrawOp = { t: "rect", x: pb.minX, y: pb.minY, w, h, radius: r, fill };
      objects.push({
        key: `pad:${f.id}:${p.number}`,
        ref: { kind: "footprint", id: f.id },
        pad: p.number,
        layerKey: tht ? "multi" : `${pside}:copper`,
        bbox: pb,
        hit: (hx, hy, tol) => inBox(pb, hx, hy, tol),
        dist: (hx, hy) => boxDist(pb, hx, hy),
        selPoly: rectPoly(pb),
        pickLayers: tht ? allCopper : [pside],
        owner: f.id,
        ops: bare ? [] : [op],
        sig: `${pb.minX},${pb.minY},${w},${h},${r},${fill}${bare ? ",npth" : ""}`,
      });
      if (p.drill !== null) {
        const dr = mm(p.drill) / 2;
        const [[ax, ay], [bx, by]] = p.slot ? [toView(p.slot[0]), toView(p.slot[1])] : [[px, py], [px, py]];
        const hb: Box = { minX: Math.min(ax, bx) - dr, minY: Math.min(ay, by) - dr, maxX: Math.max(ax, bx) + dr, maxY: Math.max(ay, by) + dr };
        const edge = bare ? { stroke: "--c-edge", lineWidth: 0.05 } : {};
        const hole: DrawOp = p.slot
          ? { t: "rect", x: hb.minX, y: hb.minY, w: hb.maxX - hb.minX, h: hb.maxY - hb.minY, radius: dr, fill: "--bg-canvas", ...edge }
          : { t: "circle", cx: px, cy: py, r: dr, fill: "--bg-canvas", ...edge };
        objects.push({
          key: `paddrill:${f.id}:${p.number}`,
          ref: null,
          layerKey: "drill",
          bbox: hb,
          hit: () => false,
          owner: f.id,
          ops: [hole],
          sig: `${px},${py},${dr}${p.slot ? `,${hb.minX},${hb.minY}` : ""}${bare ? ",npth" : ""}`,
        });
      }
      if (!tht && pside !== o.activeLayer) continue;
      objects.push({
        key: `padnum:${f.id}:${p.number}`,
        ref: null,
        layerKey: tht ? "multi:padNumbers" : `${pside}:padNumbers`,
        bbox: pb,
        hit: () => false,
        owner: f.id,
        ops: [{ t: "label", x: px, y: py, text: p.number, px: ANNOTATION_PX, colour: "--bg-canvas", fitW: w, fitH: h, angle: 0 }],
        sig: `${px},${py},${w},${h},${p.number}`,
      });
    }
    objects.push({
      key: `footprint:${f.id}`,
      ref: { kind: "footprint", id: f.id },
      layerKey: `${fside}:silk`,
      bbox: padBoxes.reduce<Box>((acc, b) => union(acc, b), { ...court, minY: court.minY - 1.4 }),
      hit: (hx, hy, tol) => inCourt(hx, hy, tol) || padBoxes.some((b) => inBox(b, hx, hy, tol)),
      selPoly: rectPoly(grow(court, 0.3)),
      ...(rings ? { area: rings } : {}),
      sideLayer: fside,
      owner: f.id,
      ops: [
        ...(rings
          ? rings.map((pts): DrawOp => ({ t: "poly", pts, stroke: "--c-courtyard", lineWidth: 0.05 }))
          : [{ t: "rect", x: court.minX, y: court.minY, w: 2 * hw, h: 2 * hh, radius: 0, stroke: "--c-courtyard", lineWidth: 0.05 } as DrawOp]),
        ...(o.silk ? [] : [{ t: "text", x, y: court.minY - 0.5, text: f.refdes, size: 0.9, colour: "--c-text", minPx: 5 } as DrawOp]),
      ],
      sig: `${x},${y},${hw},${hh},${f.refdes}${o.silk ? ",legend" : ""}${rings ? `|${rings.map((r) => r.join(";")).join("|")}` : ""}`,
    });
  }

  // The engine silkscreen legend (outlines, pin-1 marks, stroke-font refdes, mask-clipped): one
  // decoration object per side on that side's silk.
  for (const side of ["top", "bottom"] as const) {
    const strokes = o.silk?.[side] ?? [];
    if (!strokes.length) continue;
    const ops: DrawOp[] = strokes.map((st) => ({ t: "seg", a: toView(st.a), b: toView(st.b), width: mm(st.width), colour: "--c-text" }));
    const pts = strokes.flatMap((st) => [toView(st.a), toView(st.b)]);
    let h = 0;
    for (const st of strokes) h = (h * 31 + st.a.x + 7 * st.a.y + 13 * st.b.x + 17 * st.b.y + st.width) | 0;
    objects.push({ key: `silk:${side}`, ref: null, layerKey: `${side}:silk`, bbox: boxOfPts(pts, mm(strokes[0].width)), hit: () => false, ops, sig: `${strokes.length}:${h}` });
  }

  // Vias: barrel on the multi-layer, hole on the drill layer; pickable on every layer they span. A
  // blind or buried via that does not reach the active layer is dimmed under it, hole included.
  for (const v of Object.values(pcb.vias)) {
    const span = viaLayers(o.order, v.from ?? "top", v.to ?? "bottom");
    if (!span.some(shown)) continue;
    const reaches = span.some((l) => layerKey(l) === o.activeLayer);
    const [x, y] = toView(v.position);
    const r = mm(v.diameter) / 2;
    const dr = mm(v.drill) / 2;
    const bb: Box = { minX: x - r, minY: y - r, maxX: x + r, maxY: y + r };
    objects.push({
      key: `via:${v.id}`,
      ref: { kind: "via", id: v.id },
      layerKey: reaches ? "multi" : "multi:off",
      bbox: bb,
      hit: (hx, hy, tol) => Math.hypot(hx - x, hy - y) <= r + tol,
      dist: (hx, hy) => Math.max(0, Math.hypot(hx - x, hy - y) - r),
      selPoly: rectPoly(bb),
      pickLayers: span.map(layerKey),
      ops: [{ t: "circle", cx: x, cy: y, r, fill: MULTI_LAYER_COLOUR }],
      sig: `${x},${y},${r}`,
    });
    objects.push({
      key: `viadrill:${v.id}`,
      ref: null,
      layerKey: reaches ? "drill" : "multi:off",
      bbox: { minX: x - dr, minY: y - dr, maxX: x + dr, maxY: y + dr },
      hit: () => false,
      ops: [{ t: "circle", cx: x, cy: y, r: dr, fill: "--bg-canvas" }],
      sig: `${x},${y},${dr}`,
    });
  }

  // Schema v4 drawing objects (ADR-0042): decoration only, not pickable. Silk text sits on its
  // side's silk; documentation text, dimensions, regions and cut-outs sit with the outline.
  const drawLayer = (l: string) => (l === "top_silk" ? "top:silk" : l === "bottom_silk" ? "bottom:silk" : "outline");
  const drawColour = (l: string) => (l === "documentation" ? "--c-courtyard" : "--c-text");
  for (const r of Object.values(pcb.regions ?? {})) {
    const pts = r.outline.map(toView);
    const keepout = (r.forbid ?? []).length > 0;
    objects.push({
      key: `region:${r.id}`,
      ref: null,
      layerKey: "outline",
      bbox: boxOfPts(pts, 0.1),
      hit: () => false,
      pathPts: pts,
      ops: [{ t: "poly", pts, fill: "--c-violation", stroke: "--c-violation", lineWidth: 0.1, alpha: keepout ? 0.12 : 0.05 }],
      sig: `${pts.join(";")}|${keepout}`,
    });
  }
  for (const cut of Object.values(pcb.cutouts ?? {})) {
    const pts = cut.outline.map(toView);
    objects.push({
      key: `cutout:${cut.id}`,
      ref: null,
      layerKey: "outline",
      bbox: boxOfPts(pts, 0.1),
      hit: () => false,
      pathPts: pts,
      ops: [{ t: "poly", pts, fill: "--bg-canvas", stroke: "--c-edge", lineWidth: 0.15 }],
      sig: pts.join(";"),
    });
  }
  for (const tx of Object.values(pcb.texts ?? {})) {
    const [x, y] = toView(tx.position);
    const size = mm(tx.size);
    const w = size * 0.8 * tx.text.length;
    objects.push({
      key: `text:${tx.id}`,
      ref: null,
      layerKey: drawLayer(tx.layer),
      bbox: { minX: x - w / 2, minY: y - size, maxX: x + w / 2, maxY: y },
      hit: () => false,
      ops: [{ t: "text", x, y, text: tx.text, size, colour: drawColour(tx.layer), minPx: 4 }],
      sig: `${x},${y},${size},${tx.text},${tx.layer}`,
    });
  }
  for (const d of Object.values(pcb.dimensions ?? {})) {
    const g = dimensionDrawing(d);
    const colour = drawColour(d.layer);
    const ops: DrawOp[] = g.lines.map(([p, q]) => ({ t: "seg", a: toView(p), b: toView(q), width: 0.15, colour }));
    const [lx, ly] = toView(g.labelAt);
    ops.push({ t: "text", x: lx, y: ly, text: g.label, size: mm(g.textSize), colour, minPx: 4 });
    const pts = g.lines.flat().map(toView);
    objects.push({
      key: `dimension:${d.id}`,
      ref: null,
      layerKey: drawLayer(d.layer),
      bbox: boxOfPts([...pts, [lx, ly]], mm(g.textSize)),
      hit: () => false,
      ops,
      sig: `${pts.join(";")}|${g.label}|${d.layer}`,
    });
  }

  // Board edge (the board fill stays in the SVG underlay, under the grid); arc edges flattened.
  const outline = outlinePath(pcb.board.outline, pcb.board.outline_arcs).map(toView);
  if (outline.length && !o.hidden.has("outline")) {
    objects.push({
      key: "outline",
      ref: null,
      layerKey: "outline",
      bbox: boxOfPts(outline, 0.1),
      hit: () => false,
      pathPts: outline,
      ops: [{ t: "poly", pts: outline, stroke: "--c-edge", lineWidth: 0.15 }],
      sig: outline.join(";"),
    });
  }

  // Ratsnest.
  (o.airwires ?? []).forEach(([n, p, q], i) => {
    const a = toView(p);
    const b = toView(q);
    objects.push({
      key: `airwire:${i}:${n}`,
      ref: { kind: "airwire", id: n },
      layerKey: "ratsnest",
      bbox: boxOfPts([a, b], 0.1),
      hit: (x, y, tol) => segDist(x, y, a, b) <= tol,
      dist: (x, y) => segDist(x, y, a, b),
      pathPts: [a, b],
      ops: [{ t: "seg", a, b, width: 0.12, colour: "--c-airwire", alpha: 0.7 }],
      sig: `${a}|${b}`,
    });
  });

  // Outline view: copper objects keep their geometry and picking, drawn as outlines. Holes are
  // left out (their background fill would otherwise hide the pad outline under them).
  const drawn = o.outlineView
    ? objects
        .filter((ob) => !/^(pad|via)drill:/.test(ob.key))
        .map((ob) => (ob.ref && ob.ref.kind !== "airwire" ? { ...ob, ops: ob.ops.map(outlineOp), sig: `outline|${ob.sig}` } : ob))
    : objects;
  let bounds: Box | null = null;
  for (const ob of drawn) bounds = union(bounds, ob.bbox);
  return { layers, objects: drawn, bounds };
}
