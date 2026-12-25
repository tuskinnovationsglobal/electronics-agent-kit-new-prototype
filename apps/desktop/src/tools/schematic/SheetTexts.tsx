// Texts and drawing frame of a sheet as the engine lays them out (`geometry.texts`,
// `geometry.frames`; ADR-0084). The exported PDF and SVG use the same layout, so a designator,
// label or title block is in the same place on the canvas and on paper.
import type { CSSProperties } from "react";
import type { LabelOrientation, NetLabel, SheetFrame, SheetText } from "../../types";

/** One engine text in view coordinates (mm, Y down). */
export function TextSvg({ t, className, shift }: { t: SheetText; className?: string; shift?: string }) {
  const turn = t.upright ? `rotate(-90 ${t.x} ${-t.y})` : "";
  const style: CSSProperties = { textAnchor: t.anchor, fontSize: t.size, fontWeight: t.bold ? 600 : undefined, fontStyle: t.italic ? "italic" : undefined };
  return (
    <text className={className} data-field={t.field ?? undefined} x={t.x} y={-t.y} transform={[shift, turn].filter(Boolean).join(" ") || undefined} style={style}>
      {t.text}
    </text>
  );
}

/** Border, reference zones and title block of the sheet; drawing only, never clickable. */
export function SheetFrameSvg({ frame }: { frame: SheetFrame }) {
  return (
    <g className="sheet-frame" pointerEvents="none">
      {frame.lines.map(([x1, y1, x2, y2, width], i) => (
        <line key={`l${i}`} x1={x1} y1={-y1} x2={x2} y2={-y2} style={{ strokeWidth: width }} />
      ))}
      {frame.texts.map((t, i) => (
        <TextSvg key={`t${i}`} t={t} />
      ))}
    </g>
  );
}

/** The way a label's name runs: as the engine drew it, else as stored, else to the right. */
export function labelRuns(l: NetLabel, t: SheetText | undefined): LabelOrientation {
  if (!t) return l.orientation ?? "right";
  if (t.upright) return t.anchor === "end" ? "down" : "up";
  return t.anchor === "end" ? "left" : "right";
}
