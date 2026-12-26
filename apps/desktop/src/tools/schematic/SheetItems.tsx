// The objects of a sheet as the schematic editor draws them: wire, symbol, net label. Each is
// memoised on plain props, so a pick, a highlight or a pointer move on a sheet with hundreds of
// parts redraws only the objects whose look changed.
import { memo, useMemo } from "react";
import { powerPortShape, powerStyleOf, symbolDrawing, type DrawableSymbol } from "../../render/symbolDraw";
import type { LabelOrientation, NetLabel, SheetText, SymbolField, SymbolGeom, SymbolInstance, Wire } from "../../types";
import { boundsOf, mm, toView } from "../../viewport";
import { labelRuns, TextSvg } from "./SheetTexts";
import { SymbolSvg } from "./SymbolSvg";

const classes = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(" ") || undefined;

export const WireItem = memo(function WireItem({ w, selected, hi, moving }: { w: Wire; selected: boolean; hi: boolean; moving: boolean }) {
  const [x1, y1] = toView(w.a);
  const [x2, y2] = toView(w.b);
  return (
    <g data-wire-id={w.id} className={classes(selected && "selected", hi && "net-hi", moving && "moving")}>
      <line className="wire" x1={x1} y1={y1} x2={x2} y2={y2} />
      <line className="hit" x1={x1} y1={y1} x2={x2} y2={y2} />
    </g>
  );
});

interface SymbolProps {
  s: SymbolGeom;
  inst: SymbolInstance | undefined;
  def: DrawableSymbol | undefined;
  selected: boolean;
  aiPreview: boolean;
  /** Pin numbers on the highlighted net, joined with a line feed; "" = none. */
  hiPins: string;
  activePin: string | null;
  /** The engine's field texts of this part; undefined = the snapshot has none (older fixtures). */
  texts: SheetText[] | undefined;
  /** SVG shift of the whole part, and of one field text, while they are dragged. */
  shift?: string;
  fieldShift?: { field: SymbolField | null; by: string };
}
export const SymbolItem = memo(function SymbolItem({ s, inst, def, selected, aiPreview, hiPins, activePin, texts, shift, fieldShift }: SymbolProps) {
  const [x, y] = toView(s.position);
  const hw = mm(s.half_w);
  const hh = mm(s.half_h);
  const drawing = useMemo(() => symbolDrawing(def, { position: s.position, rotation: inst?.rotation ?? "R0", mirror: inst?.mirror }, s), [def, inst, s]);
  const hi = useMemo(() => (hiPins ? new Set(hiPins.split("\n")) : undefined), [hiPins]);
  return (
    <g data-symbol-id={s.id} data-refdes={s.refdes} transform={shift} className={classes("symbol", selected && "selected", hiPins && "net-on", aiPreview && "ai-preview")}>
      <title>{`${s.refdes} ${s.value}`}</title>
      {/* Whole-body area: the pointer cursor and the tools that pick by element. */}
      <rect className="sym-hit" x={x - hw} y={y - hh} width={2 * hw} height={2 * hh} />
      <SymbolSvg drawing={drawing} activePin={activePin} hiPins={hi} />
      {selected && <SelectionBox s={s} />}
      {texts ? (
        texts.map((t) => <TextSvg key={t.field} t={t} className={t.field ?? undefined} shift={fieldShift?.field === t.field ? fieldShift.by : undefined} />)
      ) : (
        <>
          <text className="refdes" x={x} y={y - hh - 1}>
            {s.refdes}
          </text>
          <text className="value" x={x} y={y + hh + 2.5}>
            {s.value}
          </text>
        </>
      )}
    </g>
  );
});

/** Dashed boundary around a selected symbol's body and pins. */
function SelectionBox({ s }: { s: SymbolGeom }) {
  const pts: [number, number][] = [
    [mm(s.position.x - s.half_w), -mm(s.position.y - s.half_h)],
    [mm(s.position.x + s.half_w), -mm(s.position.y + s.half_h)],
    ...s.pins.map((p) => toView(p.position)),
  ];
  const b = boundsOf(pts)!;
  const pad = 0.8;
  return <rect className="sel-box" x={b.minX - pad} y={b.minY - pad} width={b.maxX - b.minX + 2 * pad} height={b.maxY - b.minY + 2 * pad} />;
}

/** Turn (degrees, SVG) of an off-page outline drawn to the right, for each way a name can run. */
const LABEL_TURN: Record<LabelOrientation, number> = { right: 0, left: 180, up: -90, down: 90 };

/** Off-page connector outline at view point (x, y): a pentagon arrow around the net name. */
function offPageShape(x: number, y: number, name: string): string {
  const w = Math.max(2, name.length + 0.8);
  return `M${x} ${y}L${x + 1} ${y - 1.2}H${x + 1 + w}L${x + 2 + w} ${y}L${x + 1 + w} ${y + 1.2}H${x + 1}Z`;
}

export const LabelItem = memo(function LabelItem({ l, text, selected, hi, shift }: { l: NetLabel; text: SheetText | undefined; selected: boolean; hi: boolean; shift?: string }) {
  const [x, y] = toView(l.position);
  const style = l.kind === "power" ? powerStyleOf(l.name, l.power_style) : null;
  const port = style ? powerPortShape(style, x, y) : null;
  const runs = labelRuns(l, text);
  const along = LABEL_TURN[runs];
  const upright = runs === "up" || runs === "down";
  const turn = upright ? `rotate(-90 ${x} ${y})` : undefined;
  const anchor = { textAnchor: runs === "left" || runs === "down" ? ("end" as const) : ("start" as const) };
  const side = runs === "left" || runs === "down" ? -1 : 1;
  const name = (dx: number, dy: number) =>
    text ? (
      <TextSvg t={text} />
    ) : (
      <text x={x + side * dx} y={y + dy} transform={turn} style={anchor}>
        {l.name}
      </text>
    );
  return (
    <g
      data-label-id={l.id}
      data-power-style={style ?? undefined}
      data-scope={l.kind === "net" ? (l.scope ?? "global") : undefined}
      className={classes("label", l.kind, l.kind === "net" && l.scope === "local" && "local", selected && "selected", hi && "net-hi")}
      transform={shift}
    >
      <circle cx={x} cy={y} r={0.5} />
      {port ? (
        <>
          <path className="power-port" d={port.d} />
          <text x={port.text.x} y={port.text.y} style={{ textAnchor: "middle" }}>
            {l.name}
          </text>
        </>
      ) : l.scope === "off_page" ? (
        <>
          <path className="port-shape" d={offPageShape(x, y, l.name)} transform={along ? `rotate(${along} ${x} ${y})` : undefined} />
          {name(1.6, 0.55)}
        </>
      ) : (
        name(1, -0.8)
      )}
    </g>
  );
});
