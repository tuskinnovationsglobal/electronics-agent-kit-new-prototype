// Layer Stack dialog (ADR-0082): the layer count and its template, the full stack-up table with the
// dielectric type and an impedance per signal layer, the blind / buried via spans the board allows,
// and the differential pairs. Every change is one typed engine command (SetLayerCount, SetStackup,
// SetViaSpans, SetDiffPair, DeleteDiffPair); the engine validates it and computes every impedance.
import { useState } from "react";
import { mmToNm } from "../editing";
import { layerCountOptions, layerKey, layerName, sameLayer, viaKind } from "../layers";
import type { Command, Constraints, CopperLayer, DiffPairRule, Snapshot, Stackup, ViaSpanRule } from "../types";
import { positive, sizingText, toMm, useImpedance } from "./impedance";
import { netNames } from "./panels";
import { Impedance, StackupEditor } from "./StackupEditor";
import { useEscape } from "./useEscape";

type Edit = (c: Command | Command[]) => Promise<void>;
interface Props {
  snapshot: Snapshot;
  busy: boolean;
  edit: Edit;
  onClose: () => void;
}

const TABS = [
  { id: "stackup", label: "Stackup" },
  { id: "spans", label: "Via spans" },
  { id: "pairs", label: "Differential pairs" },
] as const;
type TabId = (typeof TABS)[number]["id"];

/** Finished thicknesses (mm) offered for a layer count: 1.6, and thicker for 12 layers and up. */
export const thicknessOptions = (count: number, currentMm: number): number[] =>
  [...new Set([1.6, ...(count >= 12 ? [2.0, 2.4] : []), currentMm])].sort((a, b) => a - b);

/** The layers a board of `count` layers would lose, and how many copper objects are on them. */
export function removedCopper(s: Snapshot, count: number): { layers: string[]; objects: number } {
  const st = s.project.pcb.board.stackup;
  const gone = (l: CopperLayer | undefined) => l !== undefined && typeof l !== "string" && l.inner > count - 2;
  const { tracks, zones, vias, regions } = s.project.pcb;
  const objects =
    Object.values(tracks).filter((t) => gone(t.layer)).length +
    Object.values(zones).filter((z) => gone(z.layer)).length +
    Object.values(vias).filter((v) => gone(v.from) || gone(v.to)).length +
    Object.values(regions ?? {}).filter((r) => r.layers?.length && r.layers.every(gone)).length;
  return { layers: (st?.layers ?? []).filter((l) => gone(l.layer)).map((l) => layerName(l.layer)), objects };
}

/** Why a via span cannot be declared on this stack-up, or null when it can. */
export function spanProblem(st: Stackup, spans: ViaSpanRule[], span: ViaSpanRule): string | null {
  const at = (l: CopperLayer) => st.layers.findIndex((x) => sameLayer(x.layer, l));
  const [from, to] = [at(span.from), at(span.to)];
  if (from < 0 || to < 0) return "Both layers must be in the stackup.";
  if (from === to) return "A span joins two different layers.";
  if (from > to) return "List the upper layer first.";
  if (from === 0 && to === st.layers.length - 1) return "Through vias are always allowed; declare only blind or buried spans.";
  const same = (a: ViaSpanRule, b: ViaSpanRule) => sameLayer(a.from, b.from) && sameLayer(a.to, b.to);
  if (spans.some((x) => same(x, span) || same({ ...x, from: x.to, to: x.from }, span))) return "This span is already declared.";
  if (!(span.drill > 0)) return "The drill must be a positive number (mm).";
  if (span.diameter <= span.drill) return "The via diameter must be larger than its drill.";
  return null;
}

export function LayerStackDialog({ snapshot, busy, edit, onClose }: Props) {
  const [tab, setTab] = useState<TabId>("stackup");
  useEscape(onClose);
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal rules layer-stack" role="dialog" aria-modal="true" aria-label="Layer stack" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>Layer stack</h2>
          <button type="button" onClick={onClose}>Close</button>
        </div>
        <div className="tabs" role="tablist" aria-label="Layer stack sections">
          {TABS.map((t) => (
            <button key={t.id} type="button" role="tab" aria-selected={tab === t.id} className={tab === t.id ? "tab on" : "tab"} onClick={() => setTab(t.id)}>
              {t.label}
            </button>
          ))}
        </div>
        {tab === "stackup" && <StackupTab snapshot={snapshot} busy={busy} edit={edit} />}
        {tab === "spans" && <SpansTab snapshot={snapshot} busy={busy} edit={edit} />}
        {tab === "pairs" && <PairsTab snapshot={snapshot} busy={busy} edit={edit} />}
      </div>
    </div>
  );
}

type TabProps = Omit<Props, "onClose">;

function StackupTab({ snapshot, busy, edit }: TabProps) {
  const st = snapshot.project.pcb.board.stackup;
  const [width, setWidth] = useState(() => toMm(snapshot.project.constraints?.default_class.track_width ?? 250_000));
  /** A smaller layer count waiting for the user to accept losing copper. */
  const [confirm, setConfirm] = useState<number | null>(null);
  const w = positive(width);
  const z = useImpedance(w ? { width: mmToNm(w) } : null, snapshot.project.revision);
  if (!st) return <StackupEditor snapshot={snapshot} busy={busy} edit={edit} />;
  const count = st.layers.length;
  const mm = st.board_thickness / 1e6;
  const setCount = (n: number) => {
    if (removedCopper(snapshot, n).objects > 0) return setConfirm(n);
    setConfirm(null);
    void edit({ type: "SetLayerCount", count: n, board_thickness: null });
  };
  const loss = confirm === null ? null : removedCopper(snapshot, confirm);
  return (
    <section aria-label="Stackup editor">
      <div className="row">
        <label>
          Layers
          <select aria-label="Stack layer count" value={count} disabled={busy} onChange={(e) => setCount(Number(e.target.value))}>
            {layerCountOptions(count).map((n) => (
              <option key={n} value={n}>{n} layers</option>
            ))}
          </select>
        </label>
        <label>
          Finished thickness
          <select
            aria-label="Finished thickness"
            value={mm}
            disabled={busy}
            onChange={(e) => void edit({ type: "SetLayerCount", count, board_thickness: mmToNm(Number(e.target.value)) })}
          >
            {thicknessOptions(count, mm).map((t) => (
              <option key={t} value={t}>{t.toFixed(2)} mm</option>
            ))}
          </select>
        </label>
        <label>
          Track width for Z0 (mm)
          <input aria-label="Track width for Z0 (mm)" inputMode="decimal" value={width} onChange={(e) => setWidth(e.target.value)} />
        </label>
        <button
          type="button"
          disabled={busy}
          title="Drop every stackup edit and take the template for this layer count and thickness"
          onClick={() => void edit({ type: "SetLayerCount", count, board_thickness: null, reset: true })}
        >
          Reset to template
        </button>
      </div>
      {confirm !== null && loss && loss.objects > 0 && (
        <div role="alert" className="row">
          <span className="error">
            {confirm} layers would remove {loss.layers.join(", ")} and delete {loss.objects} object(s) on them.
          </span>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setConfirm(null);
              void edit({ type: "SetLayerCount", count: confirm, board_thickness: null, force: true });
            }}
          >
            Delete them and change
          </button>
          <button type="button" onClick={() => setConfirm(null)}>Keep {count} layers</button>
        </div>
      )}
      <p className="muted hint">
        Changing the layer count keeps your edits and copper. Template thicknesses and εr are nominal FR-4 values, not a fabricator's verified stack: confirm them with your
        fabricator before ordering controlled impedance.
      </p>
      {w === undefined && <p role="alert" className="error">The track width must be a positive number (mm).</p>}
      {z.error && <p role="alert" className="error">Impedance unavailable: {z.error}</p>}
      <StackupEditor snapshot={snapshot} busy={busy} edit={edit} full={{ widthMm: w ?? 0, layers: w ? z.layers : [] }} />
    </section>
  );
}

function SpansTab({ snapshot, busy, edit }: TabProps) {
  const st = snapshot.project.pcb.board.stackup;
  const c = snapshot.project.constraints;
  const spans = c?.via_spans ?? [];
  const [from, setFrom] = useState("top");
  const [to, setTo] = useState("in1");
  const [drill, setDrill] = useState(() => toMm(c?.default_class.via_drill));
  const [diameter, setDiameter] = useState(() => toMm(c?.default_class.via_diameter));
  const [error, setError] = useState<string | null>(null);
  if (!st || st.layers.length < 4) return <p className="empty-state">Blind and buried vias need inner layers. This board has only through vias.</p>;
  const layerOf = (key: string) => st.layers.find((l) => layerKey(l.layer) === key)?.layer;
  const add = () => {
    const [a, b] = [layerOf(from), layerOf(to)];
    if (!a || !b) return setError("Both layers must be in the stackup.");
    const span: ViaSpanRule = { from: a, to: b, drill: mmToNm(positive(drill) ?? 0), diameter: mmToNm(positive(diameter) ?? 0) };
    const why = spanProblem(st, spans, span);
    setError(why);
    if (!why) void edit({ type: "SetViaSpans", spans: [...spans, span] });
  };
  const used = (s: ViaSpanRule) =>
    Object.values(snapshot.project.pcb.vias).filter(
      ({ from: a, to: b }) => a && b && ((sameLayer(a, s.from) && sameLayer(b, s.to)) || (sameLayer(a, s.to) && sameLayer(b, s.from))),
    ).length;
  const pick = (label: string, value: string, set: (v: string) => void) => (
    <label>
      {label}
      <select aria-label={label} value={value} onChange={(e) => set(e.target.value)}>
        {st.layers.map((l) => (
          <option key={layerKey(l.layer)} value={layerKey(l.layer)}>{layerName(l.layer)}</option>
        ))}
      </select>
    </label>
  );
  return (
    <section aria-label="Via spans">
      <p className="muted hint">Through vias are always allowed. Declare a blind or buried span only if your fabricator offers it: each one adds a drilling or lamination step.</p>
      {error && <p role="alert" className="error">{error}</p>}
      {spans.length === 0 ? (
        <p className="empty-state">No blind or buried spans declared.</p>
      ) : (
        <table className="bom" aria-label="Declared via spans">
          <thead>
            <tr>
              <th>Span</th>
              <th>Kind</th>
              <th>Drill mm</th>
              <th>Diameter mm</th>
              <th>Vias</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {spans.map((s, i) => {
              const name = `${layerName(s.from)} – ${layerName(s.to)}`;
              return (
                <tr key={name}>
                  <td>{name}</td>
                  <td>{viaKind(s.from, s.to)}</td>
                  <td>{toMm(s.drill)}</td>
                  <td>{toMm(s.diameter)}</td>
                  <td>{used(s)}</td>
                  <td>
                    <button
                      type="button"
                      aria-label={`Remove span ${name}`}
                      disabled={busy}
                      title={used(s) ? "DRC reports the vias that use this span once it is removed" : undefined}
                      onClick={() => void edit({ type: "SetViaSpans", spans: spans.filter((_, k) => k !== i) })}
                    >
                      Remove
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <div className="grid2">
        {pick("Span from", from, setFrom)}
        {pick("Span to", to, setTo)}
        <label>
          Drill (mm)
          <input aria-label="Span drill (mm)" inputMode="decimal" value={drill} onChange={(e) => setDrill(e.target.value)} />
        </label>
        <label>
          Diameter (mm)
          <input aria-label="Span diameter (mm)" inputMode="decimal" value={diameter} onChange={(e) => setDiameter(e.target.value)} />
        </label>
      </div>
      <button type="button" className="primary" disabled={busy} onClick={add}>Add via span</button>
    </section>
  );
}

const PAIR_FIELDS = [
  { id: "width", label: "Pair track width (mm)" },
  { id: "gap", label: "Pair gap (mm)" },
  { id: "zdiff", label: "Target Zdiff (Ω)" },
  { id: "tolerance", label: "Zdiff tolerance (%)" },
  { id: "skew", label: "Max skew (mm)" },
] as const;
type PairForm = Record<"positive" | "negative" | (typeof PAIR_FIELDS)[number]["id"], string>;

/** The SetDiffPair rule a filled form describes, or what is wrong with it. An empty figure stays undeclared. */
export function pairRule(f: PairForm): { rule: DiffPairRule } | { error: string } {
  if (!f.positive || !f.negative || f.positive === f.negative) return { error: "A differential pair needs two different nets." };
  const bad = PAIR_FIELDS.find((p) => positive(f[p.id]) === undefined);
  if (bad) return { error: `${bad.label} must be a positive number, or empty to leave it undeclared.` };
  const [width, gap, zdiff, tolerance, skew] = PAIR_FIELDS.map((p) => positive(f[p.id]) ?? null);
  return {
    rule: {
      positive: f.positive,
      negative: f.negative,
      ...(width !== null && { width: mmToNm(width) }),
      ...(gap !== null && { gap: mmToNm(gap) }),
      ...(zdiff !== null && { target_zdiff_ohm: zdiff }),
      ...(tolerance !== null && { zdiff_tolerance_pct: tolerance }),
      ...(skew !== null && { max_skew: mmToNm(skew) }),
    },
  };
}

const formOf = (d: DiffPairRule): PairForm => ({
  positive: d.positive,
  negative: d.negative,
  width: toMm(d.width),
  gap: toMm(d.gap),
  zdiff: d.target_zdiff_ohm === undefined ? "" : String(d.target_zdiff_ohm),
  tolerance: d.zdiff_tolerance_pct === undefined ? "" : String(d.zdiff_tolerance_pct),
  skew: toMm(d.max_skew),
});

/** The width the router uses for a pair that declares none: its positive net's class width. */
const classWidth = (c: Constraints | undefined, net: string): number | null =>
  (c?.net_classes?.find((n) => n.nets.includes(net)) ?? c?.default_class)?.track_width ?? null;

function PairsTab({ snapshot, busy, edit }: TabProps) {
  const c = snapshot.project.constraints;
  const pairs = c?.diff_pairs ?? [];
  const nets = [...new Set([...netNames(snapshot), ...pairs.flatMap((d) => [d.positive, d.negative])])].sort();
  const [form, setForm] = useState<PairForm>({ positive: "", negative: "", width: "", gap: "", zdiff: "", tolerance: "10", skew: "" });
  const [error, setError] = useState<string | null>(null);
  const [gap, target] = [positive(form.gap), positive(form.zdiff)];
  const typed = positive(form.width);
  const width = typed ? mmToNm(typed) : typed === null && form.positive ? classWidth(c, form.positive) : null;
  const z = useImpedance(width && (gap || target) ? { width, gap: gap ? mmToNm(gap) : null, target_zdiff_ohm: target ?? null } : null, snapshot.project.revision);
  const save = () => {
    const r = pairRule(form);
    if ("error" in r) return setError(r.error);
    setError(null);
    void edit({ type: "SetDiffPair", rule: r.rule });
  };
  const pick = (k: "positive" | "negative", label: string) => (
    <label>
      {label}
      <select aria-label={label} value={form[k]} onChange={(e) => setForm({ ...form, [k]: e.target.value })}>
        <option value="">Pick a net…</option>
        {nets.map((n) => (
          <option key={n} value={n}>{n}</option>
        ))}
      </select>
    </label>
  );
  return (
    <section aria-label="Differential pairs">
      <p className="muted hint">The router couples a declared pair where both members fit side by side, and routes the rest as single tracks. DRC checks its gap, skew and impedance, and warns when less than 60 % of it runs coupled. A figure left empty is undeclared, so its check says unknown.</p>
      {error && <p role="alert" className="error">{error}</p>}
      {pairs.length === 0 ? (
        <p className="empty-state">No differential pairs declared.</p>
      ) : (
        <ul className="tree" aria-label="Declared differential pairs">
          {pairs.map((d) => (
            <li key={d.positive} className="row">
              <button type="button" onClick={() => setForm(formOf(d))}>
                {d.positive} / {d.negative}{" "}
                <span className="muted">
                  {d.target_zdiff_ohm ? `${d.target_zdiff_ohm} Ω` : "no target"}, {d.gap ? `${toMm(d.gap)} mm gap` : "gap from the target"}
                </span>
              </button>
              <button type="button" aria-label={`Remove pair ${d.positive} / ${d.negative}`} disabled={busy} onClick={() => void edit({ type: "DeleteDiffPair", net: d.positive })}>
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="grid2">
        {pick("positive", "Positive net")}
        {pick("negative", "Negative net")}
        {PAIR_FIELDS.map((p) => (
          <label key={p.id}>
            {p.label}
            <input
              aria-label={p.label}
              inputMode="decimal"
              value={form[p.id]}
              placeholder={p.id === "width" && width ? `${toMm(width)} (net class)` : undefined}
              onChange={(e) => setForm({ ...form, [p.id]: e.target.value })}
            />
          </label>
        ))}
      </div>
      {z.error && <p role="alert" className="error">Impedance unavailable: {z.error}</p>}
      {z.layers && (
        <table className="bom" aria-label="Pair impedance per layer">
          <thead>
            <tr>
              <th>Layer</th>
              <th>Zdiff at this gap</th>
              <th>Gap for the target</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {z.layers.map((l) => {
              const g = l.gap_for_target;
              return (
                <tr key={layerKey(l.layer)}>
                  <td>{layerName(l.layer)}</td>
                  <td>{l.zdiff ? <Impedance value={l.zdiff} /> : <span className="muted">—</span>}</td>
                  <td>{g ? <span className={g.state === "known" ? undefined : "muted"}>{sizingText(g)}</span> : <span className="muted">—</span>}</td>
                  <td>
                    {g?.state === "known" && (
                      <button type="button" aria-label={`Use the ${layerName(l.layer)} gap`} onClick={() => setForm({ ...form, gap: toMm(g.value) })}>
                        Use
                      </button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <button type="button" className="primary" disabled={busy} onClick={save}>Save differential pair</button>
    </section>
  );
}
