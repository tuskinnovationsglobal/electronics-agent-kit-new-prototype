// Net highlight on the canvas: every render object of one net, on every drawn layer, redrawn at full
// opacity over a veil that dims the rest. It is an overlay, so it neither rebuilds the scene nor
// redraws a cached layer, and the inactive-layer dimming never applies to the lit net.
import type { Snapshot } from "../types";
import type { OverlayItem, RenderObject, Scene } from "./types";

/** Opacity of the canvas-coloured veil over everything that is not on the highlighted net. */
export const NET_VEIL_ALPHA = 0.6;

/** Opacity of a lit solid pour: its extent shows, and so does the route it surrounds. */
export const LIT_POUR_ALPHA = 0.3;

/** The scene objects of `net`: pours, tracks, pads, vias, their holes, and airwires. */
export function netObjects(scene: Scene, s: Snapshot, net: string): RenderObject[] {
  const { pcb } = s.project;
  const keys = new Set<string>();
  for (const z of Object.values(pcb.zones)) if (z.net === net) keys.add(`zone:${z.id}`);
  for (const t of Object.values(pcb.tracks)) if (t.net === net) keys.add(`track:${t.id}`);
  for (const f of s.geometry.footprints) for (const p of f.pads) if (p.net === net) keys.add(`pad:${f.id}:${p.number}`).add(`paddrill:${f.id}:${p.number}`);
  for (const v of Object.values(pcb.vias)) if (v.net === net) keys.add(`via:${v.id}`).add(`viadrill:${v.id}`);
  const airwire = (key: string) => key.startsWith("airwire:") && key.slice(key.indexOf(":", 8) + 1) === net;
  const order = new Map(scene.layers.map((l) => [l.key, l.order]));
  return scene.objects
    .filter((o) => keys.has(o.key) || airwire(o.key))
    .sort((a, b) => (order.get(a.layerKey) ?? 0) - (order.get(b.layerKey) ?? 0))
    .map((o) =>
      // A solid fill at full strength would hide the route; a hatch does not.
      o.ref?.kind === "zone" ? { ...o, ops: o.ops.map((op) => (op.t === "pour" && op.hatch === undefined ? { ...op, alpha: LIT_POUR_ALPHA } : op)) } : o,
    );
}

/** Bright marks over the lit objects: a core line on tracks and airwires, a rim on pads, vias and zones. */
export function netMarks(objects: RenderObject[]): OverlayItem[] {
  return objects.flatMap((o): OverlayItem[] => {
    if (o.key.startsWith("airwire:")) {
      const seg = o.ops[0];
      return seg?.t === "seg" ? [{ pts: [seg.a, seg.b], closed: false, colour: "--accent", px: 1.5, dash: [5, 4] }] : [];
    }
    const pts = o.selPoly ?? o.pathPts;
    if (!pts) return [];
    return [{ pts, closed: o.ref?.kind !== "track", colour: "--accent", px: 1.5 }];
  });
}
