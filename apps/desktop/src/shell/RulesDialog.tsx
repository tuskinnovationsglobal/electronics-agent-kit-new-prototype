// Design rules dialog (rebuilt in Phase 1 C5): a named-rule tree over board rules, net classes,
// net declarations, net-to-net clearances, the clearance matrix and the ERC / DRC rule tables.
// Every field maps to one typed engine command (SetDesignRules, UpsertNetClass, SetNetCurrent,
// SetNetVoltage, SetNetPairClearance, SetClearanceCell, SetRuleConfig); the engine validates and
// may reject, and DRC/ERC then use the stored values. Lengths are entered in mm.
import { useState } from "react";
import { netNames } from "./panels";
import { mmToNm } from "../editing";
import { layerKey, layerName } from "../layers";
import { positive as num, sizingText, toMm, useImpedance } from "./impedance";
import { ClearanceMatrix, NetPairs, RuleTable } from "./ruleTables";
import type { Command, Constraints, NetClass, Report, Snapshot } from "../types";

interface Props {
  snapshot: Snapshot;
  busy: boolean;
  apply: (c: Command | Command[]) => Promise<void>;
  onClose: () => void;
  /** The last ERC / DRC reports: their rule lists fill the rule tables. */
  reports?: { erc?: Report; drc?: Report };
  /** Run a check so its rule table can list the rules. */
  onRun?: (check: "erc" | "drc") => void;
}


const declared = (m: Record<string, number> | undefined, net: string) => (m?.[net] !== undefined ? String(m[net]) : "");

/**
 * The commands for "Apply net declaration": only the fields that differ from what the engine
 * stores for `net` (so an untouched field is never overwritten, and an empty field clears a
 * declaration only when the user emptied it), as ONE command (a `Batch` for current and
 * voltage together: one revision, one undo step, all-or-nothing).
 */
export function netDeclaration(c: Constraints | undefined, net: string, amps: string, volts: string): { command: Command } | { error: string } {
  const a = num(amps), v = num(volts);
  if (a === undefined || v === undefined) return { error: "Current and voltage must be positive numbers, or empty to clear the declaration." };
  const commands: Command[] = [];
  if ((c?.net_currents_a?.[net] ?? null) !== a) commands.push({ type: "SetNetCurrent", net, amps: a });
  if ((c?.net_voltages_v?.[net] ?? null) !== v) commands.push({ type: "SetNetVoltage", net, volts: v });
  if (!commands.length) return { error: `Nothing to apply: net ${net} already has these values.` };
  return { command: commands.length === 1 ? commands[0] : { type: "Batch", commands, label: `Declare net ${net}` } };
}

/** The named-rule tree: each group jumps to its section. */
const RULE_TREE = [
  { id: "rules-board", label: "Board rules" },
  { id: "rules-classes", label: "Net classes" },
  { id: "rules-nets", label: "Net current and voltage" },
  { id: "rules-net-pairs", label: "Net-to-net clearance" },
  { id: "rules-matrix", label: "Clearance matrix" },
  { id: "rules-erc", label: "ERC rules" },
  { id: "rules-drc", label: "DRC rules" },
];

/** "2 disabled, 1 overridden" for the rules of one family, or "" when none is configured. */
export function configured(c: Constraints | undefined, prefix: string): string {
  const rs = Object.entries(c?.rules ?? {}).filter(([id]) => id.startsWith(prefix));
  const off = rs.filter(([, r]) => !r.enabled).length;
  const over = rs.filter(([, r]) => r.enabled && r.severity).length;
  return [off && `${off} disabled`, over && `${over} overridden`].filter(Boolean).join(", ");
}

export function RulesDialog({ snapshot, busy, apply, onClose, reports, onRun }: Props) {
  const c = snapshot.project.constraints;
  const [rules, setRules] = useState({
    min_track_width: toMm(c?.min_track_width),
    min_clearance: toMm(c?.min_clearance),
    min_drill: toMm(c?.min_drill),
    min_annular_ring: toMm(c?.min_annular_ring),
    board_edge_clearance: toMm(c?.board_edge_clearance),
    default_track_width: toMm(c?.default_class.track_width),
    default_clearance: toMm(c?.default_class.clearance),
    temp_rise_c: c ? String(c.temp_rise_c) : "",
    max_component_height: toMm(c?.max_component_height),
  });
  const [error, setError] = useState<string | null>(null);
  const classes = c?.net_classes ?? [];
  const blank = { name: "", track_width: "", clearance: "", via_drill: "", via_diameter: "", target_z0: "", nets: "" };
  const [cls, setCls] = useState(blank);
  // The width that reaches the class's target impedance, per signal layer, from the engine.
  const target = num(cls.target_z0);
  const widths = useImpedance(target && c ? { width: c.default_class.track_width, target_z0_ohm: target } : null, snapshot.project.revision);
  const nets = netNames(snapshot);
  const [netSel, setNetSel] = useState(nets[0] ?? "");
  // Prefilled with the preselected net's stored declaration, so Apply never clears it unasked.
  const [amps, setAmps] = useState(() => declared(c?.net_currents_a, nets[0] ?? ""));
  const [volts, setVolts] = useState(() => declared(c?.net_voltages_v, nets[0] ?? ""));

  const loadClass = (n: NetClass) =>
    setCls({ name: n.name, track_width: toMm(n.track_width), clearance: toMm(n.clearance), via_drill: toMm(n.via_drill), via_diameter: toMm(n.via_diameter), target_z0: n.target_z0_ohm ? String(n.target_z0_ohm) : "", nets: n.nets.join(", ") });

  const mm = (s: string): number | null | undefined => {
    const v = num(s);
    return v === undefined ? undefined : v === null ? null : mmToNm(v);
  };
  const run = (cmds: Command[]) => {
    setError(null);
    void apply(cmds);
  };
  const one = (cmd: Command) => run([cmd]);

  const applyRules = () => {
    const f = Object.fromEntries(Object.entries(rules).map(([k, v]) => [k, k === "temp_rise_c" ? num(v) : mm(v)]));
    const bad = Object.entries(f).find(([, v]) => v === undefined);
    if (bad) return setError(`"${bad[0].replace(/_/g, " ")}" must be a positive number (mm, or °C for temperature rise).`);
    // A null field means "unchanged" to the engine, so emptying the optional height limit is an
    // explicit clear (ADR-0050); an empty field that had no limit stays a no-op.
    const clear = f.max_component_height === null && (c?.max_component_height ?? null) !== null;
    run([{ type: "SetDesignRules", ...(f as Record<string, number | null>), ...(clear ? { clear_max_component_height: true } : {}) } as Command]);
  };
  const applyClass = () => {
    const name = cls.name.trim();
    const tw = mm(cls.track_width), cl = mm(cls.clearance), vd = mm(cls.via_drill), vdi = mm(cls.via_diameter);
    if (!name) return setError("A net class needs a name.");
    if (!tw || !cl || !vd || !vdi) return setError("Track width, clearance, via drill and via diameter must all be positive numbers (mm).");
    if (target === undefined) return setError("The target Z0 must be a positive number (ohm), or empty for none.");
    // Start from the stored class, so a field this form does not show is sent back unchanged. The
    // engine keeps a stored target that is omitted, so emptying the field is an explicit clear.
    const { target_z0_ohm: storedTarget, ...stored }: Partial<NetClass> = classes.find((n) => n.name === name) ?? {};
    const next: NetClass = { ...stored, name, track_width: tw, clearance: cl, via_drill: vd, via_diameter: vdi, nets: cls.nets.split(",").map((n) => n.trim()).filter(Boolean) };
    if (target) next.target_z0_ohm = target;
    run([{ type: "UpsertNetClass", class: next, ...(!target && storedTarget ? { clear_target_z0: true } : {}) }]);
  };
  const applyNet = () => {
    if (!netSel) return setError("Pick a net first.");
    const d = netDeclaration(c, netSel, amps, volts);
    if ("error" in d) return setError(d.error);
    run([d.command]);
  };
  const pickNet = (n: string) => {
    setNetSel(n);
    setAmps(declared(c?.net_currents_a, n));
    setVolts(declared(c?.net_voltages_v, n));
  };

  const field = (k: keyof typeof rules, label: string) => (
    <label key={k}>
      {label}
      <input aria-label={label} inputMode="decimal" value={rules[k]} onChange={(e) => setRules({ ...rules, [k]: e.target.value })} />
    </label>
  );

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal rules" role="dialog" aria-modal="true" aria-label="Design rules" onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.key === "Escape" && onClose()}>
        <div className="modal-head">
          <h2>Design rules</h2>
          <button type="button" onClick={onClose}>Close</button>
        </div>
        <p className="muted hint">Each Apply sends one typed command to the engine, which validates it. DRC and ERC use these values; re-run them after changing rules.</p>
        {error && <p role="alert" className="error">{error}</p>}
        <nav aria-label="Rule tree" className="rule-tree">
          <ul className="tree">
            {RULE_TREE.map((g) => (
              <li key={g.id}>
                <button type="button" onClick={() => document.getElementById(g.id)?.scrollIntoView({ block: "start" })}>
                  {g.label}
                </button>
                {g.id === "rules-classes" && classes.length > 0 && (
                  <ul>
                    {classes.map((n) => (
                      <li key={n.name}>{n.name}</li>
                    ))}
                  </ul>
                )}
                {g.id === "rules-net-pairs" && (c?.net_pair_rules ?? []).length > 0 && (
                  <ul>
                    {(c?.net_pair_rules ?? []).map((r) => (
                      <li key={`${r.net_a}|${r.net_b}`}>
                        {r.net_a} / {r.net_b}
                      </li>
                    ))}
                  </ul>
                )}
                {(g.id === "rules-erc" || g.id === "rules-drc") && (
                  <span className="muted">
                    {" "}
                    {configured(c, g.id === "rules-erc" ? "ERC-" : "DRC-")}
                  </span>
                )}
              </li>
            ))}
          </ul>
        </nav>
        <section aria-label="Board rules" id="rules-board">
          <h3>Board rules</h3>
          <div className="grid2">
            {field("min_track_width", "Min track width (mm)")}
            {field("min_clearance", "Min clearance (mm)")}
            {field("min_drill", "Min drill (mm)")}
            {field("min_annular_ring", "Min annular ring (mm)")}
            {field("board_edge_clearance", "Board edge clearance (mm)")}
            {field("default_track_width", "Default track width (mm)")}
            {field("default_clearance", "Default clearance (mm)")}
            {field("temp_rise_c", "Allowed temperature rise (°C)")}
            {field("max_component_height", "Max component height (mm, empty = no limit)")}
          </div>
          <button type="button" className="primary" disabled={busy} onClick={applyRules}>Apply board rules</button>
        </section>
        <section aria-label="Net classes" id="rules-classes">
          <h3>Net classes</h3>
          {classes.length > 0 && (
            <ul className="tree">
              {classes.map((n) => (
                <li key={n.name}><button type="button" onClick={() => loadClass(n)}>{n.name} <span className="muted">{n.nets.length} net(s)</span></button></li>
              ))}
            </ul>
          )}
          <div className="grid2">
            {(["name", "track_width", "clearance", "via_drill", "via_diameter", "target_z0", "nets"] as const).map((k) => {
              const label = {
                name: "Class name",
                track_width: "Class track width (mm)",
                clearance: "Class clearance (mm)",
                via_drill: "Class via drill (mm)",
                via_diameter: "Class via diameter (mm)",
                target_z0: "Target Z0 (Ω, empty = none)",
                nets: "Nets (comma separated)",
              }[k];
              return (
                <label key={k}>
                  {label}
                  <input aria-label={label} value={cls[k]} onChange={(e) => setCls({ ...cls, [k]: e.target.value })} />
                </label>
              );
            })}
          </div>
          {widths.error && <p role="alert" className="error">Impedance unavailable: {widths.error}</p>}
          {widths.layers && (
            <ul className="tree" aria-label="Track width for the target Z0">
              {widths.layers.map((l) => {
                const w = l.width_for_target;
                if (!w) return null;
                return (
                  <li key={layerKey(l.layer)} className="row">
                    <span>{layerName(l.layer)}</span>
                    <span className="muted">
                      {sizingText(w)}
                      {w.state === "known" && c && w.value < c.min_track_width ? ", below the board's minimum track width" : ""}
                    </span>
                    {w.state === "known" && (
                      <button type="button" aria-label={`Use the ${layerName(l.layer)} width`} onClick={() => setCls({ ...cls, track_width: toMm(w.value) })}>
                        Use
                      </button>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
          <button type="button" className="primary" disabled={busy} onClick={applyClass}>Save net class</button>
        </section>
        <section aria-label="Net declarations" id="rules-nets">
          <h3>Net current and voltage</h3>
          {nets.length === 0 ? (
            <p className="empty-state">No nets yet: connect pins or add net labels first.</p>
          ) : (
            <>
              <div className="grid2">
                <label>
                  Net
                  <select aria-label="Declared net" value={netSel} onChange={(e) => pickNet(e.target.value)}>
                    {nets.map((n) => <option key={n}>{n}</option>)}
                  </select>
                </label>
                <label>
                  Continuous current (A)
                  <input aria-label="Net current (A)" inputMode="decimal" value={amps} onChange={(e) => setAmps(e.target.value)} />
                </label>
                <label>
                  Peak voltage (V)
                  <input aria-label="Net voltage (V)" inputMode="decimal" value={volts} onChange={(e) => setVolts(e.target.value)} />
                </label>
              </div>
              <button type="button" className="primary" disabled={busy} onClick={applyNet}>Apply net declaration</button>
            </>
          )}
        </section>
        <NetPairs constraints={c} busy={busy} run={one} setError={setError} nets={nets} />
        <ClearanceMatrix constraints={c} busy={busy} run={one} setError={setError} />
        <RuleTable constraints={c} busy={busy} run={one} setError={setError} check="ERC" report={reports?.erc} onRun={onRun && (() => onRun("erc"))} />
        <RuleTable constraints={c} busy={busy} run={one} setError={setError} check="DRC" report={reports?.drc} onRun={onRun && (() => onRun("drc"))} />
      </div>
    </div>
  );
}
