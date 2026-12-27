// PCB Layer Manager: the copper layers of the engine's stackup grouped top / inner / bottom, and
// the mechanical layer (board outline), each with active-layer, show / hide, lock and colour
// controls and colour presets (all display state); the stackup itself (StackupEditor, and the Layer
// Stack dialog for the rest of it, ADR-0082), edited only through engine commands; and the zones
// with the engine's fill of each and StitchZones per net (slice E5).
import { useState } from "react";
import { createPortal } from "react-dom";
import { activeLayerOf, layerCountOptions, layerKey, layerName, stackLayers } from "../layers";
import { COLOUR_PRESETS, type LayerView } from "../layerView";
import { pourArea, pourOf } from "../render/pour";
import type { Command, CopperLayer, FillView, Snapshot } from "../types";
import { LayerStackDialog } from "./LayerStackDialog";
import { stitchBlocked, zoneNets } from "./planes";
import { StackupEditor } from "./StackupEditor";

interface Props {
  snapshot: Snapshot;
  view: LayerView;
  unrouted: number | null;
  edit: (c: Command | Command[]) => Promise<void>;
  busy: boolean;
  /** Engine zone fills of this revision; null while they are computed, absent where unknown. */
  fills?: FillView[] | null;
}

/** Copper group of a layer for the panel's headings. */
export const layerGroup = (l: CopperLayer): "Top" | "Inner" | "Bottom" => (l === "top" ? "Top" : l === "bottom" ? "Bottom" : "Inner");

export function LayerManager({ snapshot, view, unrouted, edit, busy, fills = null }: Props) {
  const [stackOpen, setStackOpen] = useState(false);
  const zones = Object.values(snapshot.project.pcb.zones);
  const stack = stackLayers(snapshot.project.pcb.board.stackup);
  const st = snapshot.project.pcb.board.stackup;
  const order = stack.map((s) => s.layer);
  const activeKey = layerKey(activeLayerOf(order, view.active));
  return (
    <div className="panel-body layer-manager">
      <h3>Copper layers</h3>
      <label className="row">
        <span className="muted">Layer count</span>
        <select
          aria-label="Layer count"
          value={stack.length}
          disabled={busy}
          onChange={(e) => void edit({ type: "SetLayerCount", count: Number(e.target.value), board_thickness: null })}
        >
          {layerCountOptions(stack.length).map((n) => (
            <option key={n} value={n}>{n} layers</option>
          ))}
        </select>
      </label>
      <ul className="layer-list" aria-label="Layers">
        {stack.map((s, i) => {
          const k = layerKey(s.layer);
          const name = layerName(s.layer);
          const active = activeKey === k;
          const locked = view.locked.has(k);
          const group = layerGroup(s.layer);
          const head = i === 0 || layerGroup(stack[i - 1].layer) !== group;
          return [
            head && (
              <li key={`group-${group}`} role="presentation" className="layer-group">
                {group}
              </li>
            ),
            <li key={k} className={`layer-row${active ? " active" : ""}${locked ? " locked" : ""}`} data-layer={k} aria-current={active ? "true" : undefined}>
              <span className="layer-marker" aria-hidden="true" title={active ? "Active layer" : undefined}>{active ? "✎" : ""}</span>
              <input type="radio" name="active-layer" aria-label={`Active layer ${name}`} checked={active} onChange={() => view.setActive(s.layer)} title="Active layer: new tracks, zones and picks use it" />
              <input type="checkbox" aria-label={`Show ${name}`} checked={!view.hidden.has(k)} onChange={() => view.toggle(s.layer)} title="Show / hide" />
              <input type="checkbox" className="lock" aria-label={`Lock ${name}`} checked={locked} onChange={() => view.toggleLock(s.layer)} title="Lock: objects on this layer cannot be selected or edited" />
              <input type="color" aria-label={`Colour ${name}`} value={view.colourOf(s.layer)} onChange={(e) => view.setColour(s.layer, e.target.value)} title="Layer colour (display only)" />
              <span className="grow layer-name" onClick={() => view.setActive(s.layer)} title="Make it the active layer">
                {name}
                {locked && <span className="tab-flag" role="img" aria-label="locked" title="Locked layer">🔒</span>}
              </span>
              <span className="tag plain">{s.kind}</span>
            </li>,
          ];
        })}
      </ul>
      <h3>Mechanical</h3>
      <ul className="layer-list" aria-label="Mechanical layers">
        <li className={`layer-row${view.locked.has("outline") ? " locked" : ""}`} data-layer="outline">
          <span className="layer-marker" aria-hidden="true" />
          <input type="checkbox" aria-label="Show Board outline" checked={!view.hidden.has("outline")} onChange={() => view.toggle("outline")} title="Show / hide" />
          <input type="checkbox" className="lock" aria-label="Lock Board outline" checked={view.locked.has("outline")} onChange={() => view.toggleLock("outline")} title="Lock: the outline cannot be edited" />
          <span className="grow">Board outline (Edge.Cuts)</span>
        </li>
      </ul>
      <label className="row">
        <span className="muted">Colour preset</span>
        <select aria-label="Colour preset" value="" onChange={(e) => e.target.value && view.applyPreset(e.target.value, order)}>
          <option value="">Apply a preset…</option>
          {COLOUR_PRESETS.map((p) => (
            <option key={p.id} value={p.id}>{p.label}</option>
          ))}
        </select>
      </label>
      <label className="row">
        <input type="checkbox" checked={view.airwires} onChange={(e) => view.setAirwires(e.target.checked)} />
        <span>Show airwires</span>
        <span className="muted">{unrouted === null ? "connectivity unavailable" : `${unrouted} unrouted`}</span>
      </label>

      <h3>Stackup</h3>
      <StackupEditor snapshot={snapshot} busy={busy} edit={edit} />
      {st && (
        <button type="button" onClick={() => setStackOpen(true)} title="Templates, core and prepreg, impedance per layer, via spans and differential pairs">
          Edit layer stack…
        </button>
      )}
      {stackOpen && createPortal(<LayerStackDialog snapshot={snapshot} busy={busy} edit={edit} onClose={() => setStackOpen(false)} />, document.body)}

      <h3>Zones and fills</h3>
      {zones.length === 0 ? (
        <p className="empty-state">No copper zones. Draw one with the Zone tool, or give a plane layer a net above.</p>
      ) : (
        <>
          <ul className="layer-list zone-list" aria-label="Zones">
            {zones.map((z) => {
              const f = fills?.find((x) => x.zone_id === z.id);
              return (
                <li
                  key={z.id}
                  className="zone-row"
                  data-zone-row={z.id}
                  data-layer={layerKey(z.layer)}
                  data-fill-area={f ? pourArea(pourOf(f)).toFixed(1) : undefined}
                  data-islands={f ? (f.polygons ?? []).length : undefined}
                  data-removed={f ? f.removed_islands : undefined}
                >
                  <button type="button" className="grow" title="Select this zone in the PCB editor and make its layer active" onClick={() => view.pickZone(z.id, z.layer)}>
                    {`${z.net} · ${layerName(z.layer)}`}
                  </button>
                  <span className="muted">
                    {fills === null
                      ? "fill not computed yet"
                      : f
                        ? `${pourArea(pourOf(f)).toFixed(1)} mm² · ${(f.polygons ?? []).length} island(s)${f.removed_islands ? ` · ${f.removed_islands} dead removed` : ""}`
                        : "no fill (zone outline unusable)"}
                  </span>
                </li>
              );
            })}
          </ul>
          <div className="row" role="group" aria-label="Stitch zones">
            {zoneNets(snapshot).map(({ net }) => {
              const why = stitchBlocked(snapshot, net);
              return (
                <button key={net} type="button" disabled={busy || why !== null} title={why ?? `Join the ${net} pours on every layer with stitching vias (StitchZones)`} onClick={() => void edit({ type: "StitchZones", net })}>
                  {`Stitch ${net}`}
                </button>
              );
            })}
          </div>
          <p className="muted hint">
            Fills are the copper DRC checks, with thermal reliefs and dead islands removed; they are recomputed for each revision.
          </p>
        </>
      )}
    </div>
  );
}
