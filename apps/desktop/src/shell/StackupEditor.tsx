// The stack-up table and its board-wide fields (slice E5, ADR-0082), shared by the Layers panel and
// the Layer Stack dialog, which adds the dielectric type and an impedance per signal layer. Every
// edit is a SetStackup (or, for a plane's net, AddZone / EditZone) command the engine validates.
import { useEffect, useState } from "react";
import { layerKey, layerName, sameLayer } from "../layers";
import type { Command, CopperLayer, DielectricType, ImpedanceEstimate, LayerEstimate, Snapshot, Stackup, StackupLayer } from "../types";
import { netNames } from "./panels";
import { assignPlaneNet, buildUpUm, planeNet, withThickness } from "./planes";

/** A full engine Stackup with one layer replaced; fields the engine did not report keep defaults. */
export function withLayer(s: Snapshot, layer: CopperLayer, patch: Partial<StackupLayer>): Stackup | null {
  const st = s.project.pcb.board.stackup;
  if (!st) return null;
  return { ...st, layers: st.layers.map((l) => (layerKey(l.layer) === layerKey(layer) ? { ...l, ...patch } : l)) };
}

interface Props {
  snapshot: Snapshot;
  busy: boolean;
  edit: (c: Command | Command[]) => Promise<void>;
  /** Show the dialog's extra columns, with the impedances for this track width (null = not computed yet). */
  full?: { widthMm: number; layers: LayerEstimate[] | null };
}

/** An impedance, or "unknown" with the missing input as its tooltip; never a guessed number. */
export function Impedance({ value }: { value: ImpedanceEstimate | null }) {
  if (!value) return <span className="muted">…</span>;
  if (value.state === "unknown") return <span className="muted" title={`Not computed. Needs ${value.missing}`}>unknown</span>;
  return <span title={`Estimate. ${value.formula}`}>{`${value.ohm.toFixed(1)} Ω`}</span>;
}

export function StackupEditor({ snapshot, busy, edit, full }: Props) {
  const st = snapshot.project.pcb.board.stackup;
  if (!st) return <p className="empty-state">This project has no explicit stackup: it is treated as a 2-layer board (top and bottom copper).</p>;
  const outline = snapshot.project.pcb.board.outline;
  const zones = Object.values(snapshot.project.pcb.zones);
  // Plane-net choices: every net of the design, and the nets the zones already carry.
  const nets = [...new Set([...netNames(snapshot), ...zones.map((z) => z.net)])].sort();
  const entries = st.layers;
  return (
    <>
      <div className="table-scroll">
      <table className="bom stackup" aria-label="Stackup">
        <thead>
          <tr>
            <th>Layer</th>
            <th>Type</th>
            <th title="Copper weight, oz/ft²">Cu oz</th>
            <th title="Dielectric thickness below this layer, µm">Gap µm</th>
            {full && <th title="Core (cured, copper on both faces) or prepreg (bonds cores and foils) below this layer">Dielectric</th>}
            <th title="Relative permittivity of the dielectric below this layer">εr</th>
            {full && <th title={`Estimated single-ended impedance of a ${full.widthMm} mm track`}>Z0</th>}
            <th title="Net of the plane layer's copper (its zones)">Plane net</th>
          </tr>
        </thead>
        <tbody>
          {entries.map((l, i) => {
            const name = layerName(l.layer);
            const set = (patch: Partial<StackupLayer>) => {
              const next = withLayer(snapshot, l.layer, patch);
              if (next) void edit({ type: "SetStackup", stackup: next });
            };
            const last = i === entries.length - 1;
            const pn = l.kind === "plane" ? planeNet(snapshot, l.layer) : "";
            return (
              <tr key={layerKey(l.layer)} data-layer={layerKey(l.layer)}>
                <td>{name}</td>
                <td>
                  <select aria-label={`Type ${name}`} value={l.kind ?? "signal"} disabled={busy} onChange={(e) => set({ kind: e.target.value as "signal" | "plane" })}>
                    <option value="signal">signal</option>
                    <option value="plane">plane</option>
                  </select>
                </td>
                <td>
                  <NumField label={`Copper oz ${name}`} value={l.copper_oz} step={0.5} disabled={busy} onCommit={(v) => set({ copper_oz: v })} />
                </td>
                <td>{last ? "—" : <NumField label={`Gap µm ${name}`} value={l.dielectric_after_um} step={10} disabled={busy} onCommit={(v) => set({ dielectric_after_um: Math.round(v) })} />}</td>
                {full && (
                  <td>
                    {last ? (
                      "—"
                    ) : (
                      <select
                        aria-label={`Dielectric ${name}`}
                        value={l.dielectric_type ?? ""}
                        disabled={busy}
                        onChange={(e) => set({ dielectric_type: e.target.value === "" ? undefined : (e.target.value as DielectricType) })}
                      >
                        <option value="">not recorded</option>
                        <option value="core">core</option>
                        <option value="prepreg">prepreg</option>
                      </select>
                    )}
                  </td>
                )}
                <td>{last ? "—" : <NumField label={`εr ${name}`} value={l.er} step={0.1} disabled={busy} onCommit={(v) => set({ er: v })} />}</td>
                {full && (
                  <td data-z0={layerKey(l.layer)}>
                    {l.kind === "plane" ? <span className="muted">—</span> : <Impedance value={full.layers?.find((x) => sameLayer(x.layer, l.layer))?.z0 ?? null} />}
                  </td>
                )}
                <td>
                  {l.kind === "plane" ? (
                    <select
                      aria-label={`Plane net ${name}`}
                      value={pn ?? "__mixed"}
                      disabled={busy || (pn === "" && outline.length < 3)}
                      title={pn === "" && outline.length < 3 ? "Draw a board outline first: a new plane zone covers the outline" : `${pn ? `${pn}. ` : ""}Zones on this layer move to the net (EditZone); with none, one zone over the board outline is added (AddZone)`}
                      onChange={(e) => {
                        const cmd = e.target.value ? assignPlaneNet(snapshot, l.layer, e.target.value, outline) : null;
                        if (cmd) void edit(cmd);
                      }}
                    >
                      {pn === "" && <option value="">none</option>}
                      {pn === null && <option value="__mixed">mixed</option>}
                      {nets.map((n) => (
                        <option key={n} value={n}>{n}</option>
                      ))}
                    </select>
                  ) : (
                    <span className="muted">—</span>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      </div>
      <label className="row">
        <span className="muted">Board thickness (mm)</span>
        <NumField
          label="Board thickness mm"
          value={Number((st.board_thickness / 1e6).toFixed(3))}
          step={0.1}
          disabled={busy}
          title="Finished thickness: the dielectric gaps are scaled so the build-up totals it (copper kept); sent as SetStackup"
          onCommit={(v) => void edit({ type: "SetStackup", stackup: withThickness(st, Math.round(v * 1e6)) })}
        />
      </label>
      <label className="row">
        <span className="muted">Dielectric</span>
        <TextField label="Dielectric material" value={st.dielectric} disabled={busy} onCommit={(v) => void edit({ type: "SetStackup", stackup: { ...st, dielectric: v } })} />
      </label>
      <p className="muted hint" data-build-up-um={Math.round(buildUpUm(st))}>
        Build-up {Math.round(buildUpUm(st))} µm against the declared {Math.round(st.board_thickness / 1000)} µm (the engine refuses more than ±10 % apart). EAK checks every edit
        before it applies. Solder mask, silkscreen and paste layers are not in the engine stackup yet, so they are not listed.
      </p>
    </>
  );
}

/** A number cell that sends on Enter or blur, and only a changed, finite value. */
function NumField({ label, value, step, disabled, title, onCommit }: { label: string; value: number; step: number; disabled: boolean; title?: string; onCommit: (v: number) => void }) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = () => {
    const v = Number(text);
    setText(String(value));
    if (text.trim() !== "" && Number.isFinite(v) && v !== value) onCommit(v);
  };
  return (
    <input
      type="number"
      aria-label={label}
      value={text}
      step={step}
      disabled={disabled}
      title={title}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        else if (e.key === "Escape") setText(String(value));
      }}
    />
  );
}

/** A text field that sends a changed, non-empty value on Enter or blur. */
function TextField({ label, value, disabled, onCommit }: { label: string; value: string; disabled: boolean; onCommit: (v: string) => void }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  const commit = () => {
    const v = text.trim();
    setText(value);
    if (v && v !== value) onCommit(v);
  };
  return (
    <input
      type="text"
      aria-label={label}
      value={text}
      disabled={disabled}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        else if (e.key === "Escape") setText(value);
      }}
    />
  );
}
