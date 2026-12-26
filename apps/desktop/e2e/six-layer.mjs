// Builds the synthetic 6-layer board (`src/render/sixLayerScope.json`) in the open project with
// typed engine commands, so its nets, airwires and zone fills are the engine's own.
import { SPEC } from "./layer-view.mjs";

const nm = (v) => Math.round(v * 1e6);
const pt = ([x, y]) => ({ x: nm(x), y: nm(y) });

/**
 * `execute(command)` runs one engine command at the current revision and throws when it is refused;
 * `project()` returns the current snapshot. Stage `placement`: schematic, stack-up, placed parts and
 * zones. Stage `routing`: tracks and vias on top of it.
 */
export async function buildSixLayer(stage, execute, project) {
  if (stage === "routing") {
    const pads = new Map();
    for (const f of (await project()).geometry.footprints) for (const p of f.pads) pads.set(`${f.refdes}.${p.number}`, p.position);
    const at = (p) => {
      if (typeof p !== "string") return pt(p);
      if (!pads.has(p)) throw new Error(`no pad ${p}`);
      return pads.get(p);
    };
    const tracks = SPEC.routes.flatMap((r) =>
      r.path.slice(1).map((q, i) => ({ type: "AddTrack", layer: r.layer, a: at(r.path[i]), b: at(q), width: nm(r.width), net: r.net })),
    );
    const vias = SPEC.vias.map((v) => ({ type: "AddVia", position: pt(v.at), net: v.net }));
    await execute({ type: "Batch", commands: [...tracks, ...vias], label: "Partial routing" });
    return `${tracks.length} track segments and ${vias.length} vias`;
  }
  const [w, h] = SPEC.size;
  await execute({ type: "SetBoardOutline", points: [[0, 0], [w, 0], [w, h], [0, h]].map(pt) });
  await execute({ type: "SetLayerCount", count: SPEC.stack.length, board_thickness: null });
  const { stackup } = (await project()).project.pcb.board;
  await execute({ type: "SetStackup", stackup: { ...stackup, layers: stackup.layers.map((l, i) => ({ ...l, kind: SPEC.stack[i][1] })) } });
  const sheet = Object.keys((await project()).project.schematic.sheets)[0];
  await execute({ type: "SetSheetSize", sheet_id: sheet, width: nm(1100), height: nm(800) });
  await execute({
    type: "Batch",
    label: "Place symbols",
    commands: SPEC.parts.map((p, i) => ({
      type: "PlaceSymbol",
      sheet_id: sheet,
      component_id: p.component,
      position: pt([101.6 + (i % 8) * 127, 101.6 + Math.floor(i / 8) * 114.3]),
      refdes: p.ref,
    })),
  });
  const symbols = new Map(Object.values((await project()).project.schematic.symbols).map((s) => [s.refdes, s.id]));
  await execute({
    type: "Batch",
    label: "Name nets",
    commands: SPEC.parts.flatMap((p) => Object.entries(p.nets).map(([pin, name]) => ({ type: "LabelPin", symbol_id: symbols.get(p.ref), pin, name }))),
  });
  await execute({ type: "SyncSchematicToPcb" });
  const footprints = new Map(Object.values((await project()).project.pcb.footprints).map((f) => [f.refdes, f.id]));
  const missing = SPEC.parts.filter((p) => !footprints.has(p.ref)).map((p) => p.ref);
  if (missing.length) throw new Error(`not on the board after the sync: ${missing.join(", ")}`);
  await execute({
    type: "Batch",
    label: "Place footprints",
    commands: SPEC.parts.map((p) => ({ type: "MoveFootprint", footprint_id: footprints.get(p.ref), position: pt([p.x, p.y]), side: p.side })),
  });
  await execute({
    type: "Batch",
    label: "Zones",
    commands: SPEC.zones.map((z) => ({ type: "AddZone", layer: z.layer, net: z.net, outline: z.outline.map(pt), clearance: null })),
  });
  return `${SPEC.parts.length} parts, ${SPEC.zones.length} zones on ${SPEC.stack.length} copper layers`;
}
