// QA page of the PCB layer view: the real PCB editor and the real Layers panel, sharing one layer
// view as they do in the workspace, on the synthetic 6-layer board. Driven by real clicks from
// `e2e/render-qa.mjs`. `DeleteZone` is applied to the snapshot here (there is no engine in this
// page), so the canvas shows what follows a deletion.
import { useEffect, useMemo, useState } from "react";
import type { EditCtx } from "../../EditContext";
import { useLayerView } from "../../layerView";
import { PcbView } from "../../PcbView";
import { LayerManager } from "../../shell/LayerManager";
import type { Command, Snapshot } from "../../types";
import { sixLayerAirwires, sixLayerBoard, sixLayerFills, type SixLayerStage } from "../sixLayer";

function apply(s: Snapshot, c: Command): Snapshot {
  if (c.type !== "DeleteZone") return s;
  const zones = { ...s.project.pcb.zones };
  delete zones[c.zone_id];
  return { ...s, project: { ...s.project, revision: s.project.revision + 1, pcb: { ...s.project.pcb, zones } } };
}

export function LayerViewPage({ stage, onExecute }: { stage: SixLayerStage; onExecute: (run: EditCtx["execute"]) => void }) {
  const [snapshot, setSnapshot] = useState(() => sixLayerBoard(stage));
  const view = useLayerView(null);
  const execute = async (c: Command | Command[]) => setSnapshot((s) => (Array.isArray(c) ? c : [c]).reduce(apply, s));
  const edit: EditCtx = { execute, busy: false, library: [], notify: (m) => console.info(`notify: ${m}`) };
  useEffect(() => onExecute(execute), []);
  const airwires = useMemo(() => sixLayerAirwires(snapshot), [snapshot]);
  // Before routing no fill has been computed.
  const fills = useMemo(() => (stage === "routed" ? sixLayerFills(snapshot) : null), [snapshot, stage]);
  return (
    <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) 340px", width: 1600, height: 1000 }}>
      <PcbView snapshot={snapshot} selected={null} onSelect={() => {}} edit={edit} layerView={view} airwires={airwires} zoneFills={fills} />
      <aside aria-label="Right panel" style={{ overflow: "auto", background: "var(--bg-panel)" }}>
        <LayerManager snapshot={snapshot} view={view} unrouted={airwires.length} edit={execute} busy={false} fills={fills} />
      </aside>
    </div>
  );
}
