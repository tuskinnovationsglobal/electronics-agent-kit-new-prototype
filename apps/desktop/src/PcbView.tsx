// PCB editor: board outline, zones, tracks, vias and footprints from the snapshot, with
// tools that turn clicks into typed engine commands (outline, move, route, via, delete).
import { Fragment, useEffect, useMemo, useReducer, useRef, useState } from "react";
import { api } from "./api";
import { Canvas, type DragHandler } from "./Canvas";
import { isTyping, type EditCtx } from "./EditContext";
import { mmToNm, outlineFrom, samePoint, snapPoint } from "./editing";
import { GridLayer, Rulers, snapStepNm, useGridConfig } from "./grid";
import * as P from "./tools/pcb/selection";
import * as O from "./tools/pcb/outline";
import { OutlinePanel } from "./tools/pcb/OutlinePanel";
import * as D from "./tools/pcb/drawTools";
import { activeLayerOf, layerCountOptions, layerKey, layerName, padSide, planeFill, sameLayer, stackLayers, viaKind, viaLayers } from "./layers";
import { stepLayer, useLayerView, type LayerView } from "./layerView";
import { isLockKind, lockProblem, objectLocked, pickableOn } from "./layerLock";
import { focusBounds, type Focus } from "./pcbFocus";
import { netBounds, netInfo, netShort, padBounds } from "./pcbNet";
import { publishPcbSelection, takePcbReveal, usePcbRevealSeq, type PcbSelection } from "./pcbProbe";
import {
  draftLength,
  draftShoved,
  feedbackText,
  finishOn,
  loopTracks,
  mmText,
  netLengthText,
  netTrackLength,
  nextConnections,
  padAt,
  parseVia,
  ripUpAndReroute,
  routeBatch,
  routeReducer,
  routingFields,
  routingKey,
  saveRouting,
  startProblem,
  stepRequest,
  trackEdit,
  viaChoicesWith,
  widthFromMm,
  widthPresets,
  widthPresetValue,
  type RouteDraft,
} from "./routeTool";
import type { BendMode, BoardGeometry, Command, ConflictMode, CopperLayer, DrawLayer, FillView, FootprintGeom, Id, PadGeom, Point, RouteStepReport, Snapshot } from "./types";
import { canvasControls, isActiveEditor, useDocId, useRegisterTools } from "./shell/viewState";
import { ToolOptionFields } from "./shell/Inspector";
import { NO_SELECTION, useHasInspector, usePublishEditorContext, type OptionField } from "./shell/inspectorModel";
import { boundsOf, fromView, mm, toView, type Bounds } from "./viewport";
import { pcbRenderer } from "./render/flag";
import { buildPcbScene, copperDrawOrder, drawnFill, INACTIVE_ALPHA } from "./render/pcbScene";
import { hatchAngle, pourOf, pourPath } from "./render/pour";
import { dimensionDrawing, outlinePath, trackPath } from "./render/pcbObjects";
import { PcbSceneCanvas } from "./render/PcbSceneCanvas";
import { netMarks, netObjects, NET_VEIL_ALPHA } from "./render/netHighlight";
import { ATTR_KIND, PickIndex } from "./render/pick";
import { whenConfirmed } from "./confirm";
import type { OverlayItem, OverlayScene, RenderObject } from "./render/types";

/** Canvas picking tolerance in screen pixels. */
const PICK_PX = 3;
/** A click this close (px) to the last one is at the same place: it takes the next object there. */
const REPEAT_PX = 2;
/** A press released within this many pixels that moved nothing was a click by an unsteady hand. */
const JITTER_PX = 10;

/** One object a click can select. `pad`: a pad of footprint `id`. `airwire`: `id` is its net. */
interface Hit {
  kind: "footprint" | "track" | "via" | "zone" | "airwire";
  id: Id;
  pad?: string;
}
const hitKey = (h: Hit) => `${h.kind}:${h.id}:${h.pad ?? ""}`;
const ofPart = (h: Hit) => h.kind === "footprint";

interface Props {
  snapshot: Snapshot;
  selected: Id | null;
  /** The symbol whose footprint (or pad) was picked; null when the PCB selection holds no part. */
  onSelect: (symbolId: Id | null) => void;
  /** A net picked in another view, by name: highlighted here in place of what was selected. */
  probeNet?: string | null;
  edit?: EditCtx;
  /** Symbols an AI proposal would touch (their footprints are drawn dashed). */
  aiPreview?: Id[];
  /** Reports the active copper layer and grid for the status bar. */
  onStatus?: (s: { layer: CopperLayer; gridMm: number }) => void;
  /** Layer manager state (active layer, visibility, colours); the view keeps its own if absent. */
  layerView?: LayerView;
  /** Finding navigation: zoom to and highlight these objects / this location. */
  focus?: Focus | null;
  /** Unrouted connections from the engine's connectivity analysis: [net, from, to]. */
  airwires?: [string, Point, Point][] | null;
  /** Engine zone fills of this revision (slice E5); null while they are being computed. */
  zoneFills?: FillView[] | null;
}

type Tool = "select" | "outline" | "move" | "route" | "via" | "delete" | "zone" | "region" | "cutout" | "text" | "dimension";
/** The editor's tools; the first nine have digit keys (in this order). The toolbar and the Edit, Place and Route menus arm them too. */
export const TOOLS: [Tool, string][] = [
  ["select", "Select"],
  ["outline", "Board outline"],
  ["move", "Move"],
  ["route", "Route"],
  ["via", "Via"],
  ["delete", "Delete"],
  ["zone", "Zone"],
  ["region", "Keep-out"],
  ["cutout", "Cut-out"],
  ["text", "Text"],
  ["dimension", "Dimension"],
];
/** Hidden-layer key of a drawing layer (as the renderers file them). */
const drawKey = (l: string) => (l === "top_silk" ? "top:silk" : l === "bottom_silk" ? "bottom:silk" : "outline");
const CAPTURE = mmToNm(0.8);
/** Disabled state and title for a button: the reason it is disabled, else what it does (S17). */
const gate = (reason: string | null, title: string) => ({ disabled: reason !== null, title: reason ?? title });
/** Tools under which pressing on a footprint and dragging moves it (instead of panning). */
const MOVE_TOOLS: Tool[] = ["select", "move"];
/** `ids`: the footprints a move drags. */
type Drag = { mode: "move" | "marquee"; from: Point; to: Point; additive: boolean; ids: Id[] };
const poly = (pts: Point[]) => pts.map((p) => toView(p).join(",")).join(" ");

const hit = (e: { target: EventTarget }, attr: string): string | null =>
  e.target instanceof Element ? (e.target.closest(`[${attr}]`)?.getAttribute(attr) ?? null) : null;

/** `colour`: the layer colour of an SMD pad; absent for a through-hole pad (the multi-layer colour). */
function Pad({ pad, active, colour }: { pad: PadGeom; active?: boolean; colour?: string }) {
  const [x, y] = toView(pad.position);
  const w = mm(pad.size_x);
  const h = mm(pad.size_y);
  const r = pad.shape === "circle" ? Math.min(w, h) / 2 : pad.shape === "oval" ? Math.min(w, h) / 2 : 0;
  const bare = pad.plated === false;
  const dr = mm(pad.drill ?? 0) / 2;
  const [[ax, ay], [bx, by]] = pad.slot ? [toView(pad.slot[0]), toView(pad.slot[1])] : [[x, y], [x, y]];
  return (
    <g className={`pad ${pad.kind}${bare ? " npth" : ""}${active ? " net-active" : ""}`} data-pad={pad.number} style={colour ? { color: colour } : undefined}>
      <title>{`pad ${pad.number}${pad.net ? ` · ${pad.net}` : ""}`}</title>
      <rect x={x - w / 2} y={y - h / 2} width={w} height={h} rx={r} ry={r} />
      {pad.drill !== null && !pad.slot && <circle className="drill" cx={x} cy={y} r={dr} />}
      {pad.drill !== null && pad.slot && <rect className="drill" x={Math.min(ax, bx) - dr} y={Math.min(ay, by) - dr} width={Math.abs(bx - ax) + 2 * dr} height={Math.abs(by - ay) + 2 * dr} rx={dr} ry={dr} />}
    </g>
  );
}

export function pcbBounds(s: Snapshot): Bounds {
  const outline = s.project.pcb.board.outline.map(toView);
  const parts = s.geometry.footprints.flatMap((f) => {
    const [x, y] = toView(f.position);
    return [
      [x - mm(f.half_w), y - mm(f.half_h)],
      [x + mm(f.half_w), y + mm(f.half_h)],
    ] as [number, number][];
  });
  return boundsOf(outline.length ? outline : parts) ?? { minX: 0, minY: -80, maxX: 100, maxY: 0 };
}

/** A track drawn as its outline (outline view): the rectangle around the segment, square ends. */
function segOutline(x1: number, y1: number, x2: number, y2: number, w: number): string {
  const len = Math.hypot(x2 - x1, y2 - y1) || 1;
  const nx = (-(y2 - y1) / len) * (w / 2);
  const ny = ((x2 - x1) / len) * (w / 2);
  const ex = ((x2 - x1) / len) * (w / 2);
  const ey = ((y2 - y1) / len) * (w / 2);
  return [
    [x1 - ex + nx, y1 - ey + ny],
    [x2 + ex + nx, y2 + ey + ny],
    [x2 + ex - nx, y2 + ey - ny],
    [x1 - ex - nx, y1 - ey - ny],
  ]
    .map((p) => p.join(","))
    .join(" ");
}

export function PcbView({ snapshot, selected, onSelect, probeNet = null, edit: editProp, aiPreview = [], onStatus, layerView, focus, airwires, zoneFills = null }: Props) {
  const ownView = useLayerView(null);
  const lv = layerView ?? ownView;
  // Layer locks (C1): nothing on a locked layer can be selected, and no command that would change
  // a locked layer is sent (`layerLock.ts`); the user is told which layer to unlock.
  const locks = lv.locked;
  const edit: EditCtx | undefined =
    editProp && locks.size
      ? {
          ...editProp,
          execute: (c) => {
            for (const x of Array.isArray(c) ? c : [c]) {
              const why = lockProblem(snapshot, locks, x);
              if (why) {
                editProp.notify(why);
                return Promise.resolve();
              }
            }
            return editProp.execute(c);
          },
        }
      : editProp;
  const { pcb } = snapshot.project;
  const outline = pcb.board.outline;
  const [tool, setTool] = useState<Tool>("select");
  const [viaFrom, setViaFrom] = useState<CopperLayer>("top");
  const [viaTo, setViaTo] = useState<CopperLayer>("bottom");
  const stack = stackLayers(pcb.board.stackup);
  const order = stack.map((s) => s.layer);
  const shown = (l: CopperLayer) => !lv.hidden.has(layerKey(l));
  const edgeShown = !lv.hidden.has("outline");
  // SVG view: copper off the active layer (or on a locked one) lets the pointer through.
  const offLayer = (l: CopperLayer) => layerKey(l) !== activeKey || lv.locked.has(layerKey(l));
  // The active layer must exist in the current stackup (it may have been removed).
  const layer: CopperLayer = activeLayerOf(order, lv.active);
  const setLayer = lv.setActive;
  const layerColour = lv.colourOf;
  const [zoneClearance, setZoneClearance] = useState("");
  // C4 drawing tools (keep-out, cut-out, text, dimension): their options and the text being moved.
  const [regionForbid, setRegionForbid] = useState("all");
  const [regionLayer, setRegionLayer] = useState("all");
  const [regionName, setRegionName] = useState("");
  const [regionMin, setRegionMin] = useState("");
  const [regionMax, setRegionMax] = useState("");
  const [textLayer, setTextLayer] = useState<DrawLayer>("top_silk");
  const [dimLayer, setDimLayer] = useState<DrawLayer>("documentation");
  const [textValue, setTextValue] = useState("");
  const [textSize, setTextSize] = useState("");
  const [dimOffset, setDimOffset] = useState("");
  const [movingText, setMovingText] = useState<Id | null>(null);
  const highlighted = new Set(focus?.objects ?? []);
  const zoomTo = focus ? { bounds: focusBounds(snapshot, focus.objects, focus.location), n: focus.n } : null;
  const [net, setNet] = useState("");
  const [corners, setCorners] = useState<Point[]>([]);
  const cornersReason = corners.length < 2 ? `Click at least two points first (${corners.length} so far)` : null;
  // Board-outline vertex handle being dragged (index + current snapped position).
  const [vdrag, setVdrag] = useState<{ i: number; to: Point } | null>(null);
  const docId = useDocId();
  // Move tool click-then-click: the footprint picked up and the pointer point it was picked at,
  // so the second click moves it by the grid-snapped pointer delta (as a drag does) and never
  // snaps its origin onto another part's pad or track end.
  const [picked, setPicked] = useState<{ id: Id; from: Point } | null>(null);
  const [hover, setHover] = useState<Point | null>(null);
  // Interactive route: fixed steps (pure reducer) plus the engine's live proposal for the cursor.
  const [draft, dispatch] = useReducer(routeReducer, null);
  const [proposal, setProposal] = useState<RouteStepReport | null>(null);
  const stepSeq = useRef(0);
  // C3 routing options, saved with the board (schema v5, ADR-0044): they start from the board's
  // saved options and every change is saved back with `SetRoutingOptions`.
  const savedRouting = pcb.routing;
  const initial = routingFields(savedRouting);
  const [mode, setMode] = useState<BendMode>(initial.mode);
  // Track width for new routes (mm text; empty = net-class width).
  const [widthText, setWidthText] = useState(initial.widthText);
  // Via preset ("" = net class), obstacle handling and loop removal.
  const [viaChoice, setViaChoice] = useState(initial.viaChoice);
  const [conflict, setConflict] = useState<ConflictMode>(initial.conflict);
  const [removeLoops, setRemoveLoops] = useState(initial.removeLoops);
  const fields = { mode, widthText, viaChoice, conflict, removeLoops };
  const savedKey = routingKey(savedRouting);
  // The board's options changed (opened, undo, another window): show them.
  useEffect(() => {
    if (!saveRouting(savedRouting, fields)) return;
    const s = routingFields(savedRouting);
    setMode(s.mode);
    setWidthText(s.widthText);
    setViaChoice(s.viaChoice);
    setConflict(s.conflict);
    setRemoveLoops(s.removeLoops);
  }, [savedKey]);
  // A changed option is saved after a short pause, so typing a width sends one command.
  const pendingSave = edit ? saveRouting(savedRouting, fields) : null;
  const pendingKey = pendingSave && pendingSave.type === "SetRoutingOptions" ? routingKey(pendingSave.options) : "";
  useEffect(() => {
    if (!edit || !pendingSave) return;
    const t = setTimeout(() => void edit.execute(pendingSave), 600);
    return () => clearTimeout(t);
  }, [pendingKey, savedKey]);
  // Select tool: one committed track picked for editing (width, layer, delete).
  const [trackSel, setTrackSel] = useState<Id | null>(null);
  const [trackWidthText, setTrackWidthText] = useState("");
  // A track on a layer locked after it was picked drops out of the selection.
  const selTrack = trackSel && !objectLocked(snapshot, locks, "track", trackSel) ? pcb.tracks[trackSel] : undefined;
  // Select tool: one via or zone picked for the inspector (MoveVia / EditZone) or Delete (F2).
  const [copperSel, setCopperSel] = useState<{ kind: "via" | "zone"; id: Id } | null>(null);
  const selVia = copperSel?.kind === "via" && !objectLocked(snapshot, locks, "via", copperSel.id) ? pcb.vias[copperSel.id] : undefined;
  const selZone = copperSel?.kind === "zone" && !objectLocked(snapshot, locks, "zone", copperSel.id) ? pcb.zones[copperSel.id] : undefined;
  // Select tool: one pad, or a whole net (from the Design manager, the inspector or a cross-probe).
  const [padSel, setPadSel] = useState<{ footprint: Id; pad: string } | null>(null);
  const [netSel, setNetSel] = useState<string | null>(null);
  const padOwner = padSel && !objectLocked(snapshot, locks, "footprint", padSel.footprint) ? snapshot.geometry.footprints.find((f) => f.id === padSel.footprint) : undefined;
  const selPad = padOwner?.pads.find((p) => p.number === padSel?.pad);
  // Net highlight: a selected track, via or pad lights everything of its net, on every layer.
  const hiNet = (selTrack?.net ?? selVia?.net ?? selPad?.net ?? netSel) || null;
  const netHit = (net: string) => (hiNet !== null && net === hiNet ? " net-hit" : "");
  const routeNet = draft?.net ?? null;

  const { targets, nets } = useMemo(() => {
    const pads = snapshot.geometry.footprints.flatMap((f) => f.pads.map((p) => ({ at: p.position, net: p.net })));
    const trackEnds = Object.values(pcb.tracks).flatMap((t) => [
      { at: t.a, net: t.net },
      { at: t.b, net: t.net },
    ]);
    const targets = [...pads, ...trackEnds];
    return { targets, nets: [...new Set(targets.map((t) => t.net))].filter((n): n is string => !!n).sort() };
  }, [snapshot]);
  const [grid] = useGridConfig("pcb");
  // Snap step in nm; with snap off, points and moves land on whole nanometres.
  const GRID = snapStepNm(grid);
  const snapDelta = (from: Point, to: Point): Point => ({
    x: Math.round((to.x - from.x) / GRID) * GRID,
    y: Math.round((to.y - from.y) / GRID) * GRID,
  });
  // Footprint selection: the canvas selection, or the footprint of the symbol selected
  // elsewhere (explorer, schematic cross-probe, findings).
  const [selRaw, setSel] = useState<Id[]>([]);
  const [drag, setDrag] = useState<Drag | null>(null);
  // The unselected footprint a press landed on; it becomes the selection once the pointer drags it.
  const pressed = useRef<{ ids: Id[]; id: Id } | null>(null);
  // The shared symbol selection the user cleared here (Esc, a click on empty board): it no longer
  // stands in for a PCB selection, even while the rest of the app still holds it.
  const [dismissed, setDismissed] = useState<Id | null>(null);
  const footprint = selected !== null && selected !== dismissed ? snapshot.geometry.footprints.find((f) => f.symbol_id === selected) : undefined;
  const pruned = P.prune(selRaw, snapshot);
  const fpLocked = (id: Id) => objectLocked(snapshot, locks, "footprint", id);
  // A picked track, via or zone replaces the cross-probed footprint (Delete must not take it too).
  const sel = (pruned.length ? pruned : footprint && !trackSel && !copperSel && !padSel && !netSel ? [footprint.id] : []).filter((id) => !fpLocked(id));
  const one = sel.length === 1 ? snapshot.geometry.footprints.find((f) => f.id === sel[0]) : undefined;
  const lockedCount = sel.filter((id) => pcb.footprints[id]?.locked).length;
  // Footprint edits (R, F, the selection bar) belong to the Select and Move tools only.
  const footprintTool = MOVE_TOOLS.includes(tool);

  // Renderer: the Canvas2D scene, or SVG where no 2D canvas context exists or it fails to start.
  const [ctxFailed, setCtxFailed] = useState(false);
  const useCanvas = !ctxFailed && pcbRenderer() === "canvas";
  const activeKey = layerKey(layer);
  const hiddenKey = [...lv.hidden].sort().join(",");
  const colourKey = order.map((l) => lv.colourOf(l)).join(",");
  const sceneAirwires = lv.airwires ? (airwires ?? null) : null;
  // The engine legend of this revision (ADR-0052: the silkscreen DRC and the Gerber use).
  const revision = snapshot.project.revision;
  const [geometry, setGeometry] = useState<BoardGeometry | null>(null);
  useEffect(() => {
    // Only the Canvas2D scene draws the legend; the SVG fallback never asks for it.
    if (!useCanvas) return;
    let cancelled = false;
    api
      .boardGeometry()
      .then((g) => {
        if (!cancelled) setGeometry(g ?? null);
      })
      .catch(() => {
        if (!cancelled) setGeometry(null);
      });
    return () => {
      cancelled = true;
    };
  }, [revision, snapshot.project.id, useCanvas]);
  const silk = geometry && geometry.revision === revision ? geometry.silk : null;
  const scene = useMemo(
    () =>
      useCanvas
        ? buildPcbScene(snapshot, { order, hidden: lv.hidden, colourOf: lv.colourOf, activeLayer: activeKey, airwires: sceneAirwires, outlineView: lv.outline, fills: zoneFills, silk })
        : null,
    [useCanvas, snapshot, hiddenKey, colourKey, activeKey, sceneAirwires, lv.outline, zoneFills, silk],
  );
  const picker = useMemo(() => (scene ? new PickIndex(scene) : null), [scene]);
  const byKey = useMemo(() => new Map<string, RenderObject>((scene?.objects ?? []).map((o) => [o.key, o])), [scene]);
  // Pixels per millimetre of the last canvas frame, for a pick tolerance of a few screen pixels.
  const scaleRef = useRef(0);
  /**
   * What is under the pointer, as the attribute the SVG markup carries (`data-footprint-id`, …).
   * SVG: the event target's nearest element with that attribute. Canvas: the topmost pickable
   * render object at the view point (x, y), returned only when it is of the asked kind, which is
   * how the topmost SVG element behaves. Outline vertex handles stay SVG in both renderers.
   */
  // C1: picking is active-layer-exclusive (tracks and zones only on the active layer, vias on any
  // layer they span, footprints everywhere) and nothing on a locked layer is ever returned.
  const hitAt = (e: { target: EventTarget }, attr: string, x: number, y: number): string | null => {
    const pk = attr in ATTR_KIND ? ATTR_KIND[attr] : null;
    const kind = pk && isLockKind(pk) ? pk : null;
    let id: string | null;
    if (!picker || !kind) id = hit(e, attr);
    else {
      const s = scaleRef.current > 0 ? scaleRef.current : 10;
      const top = picker.pick(x, y, { tol: PICK_PX / s, activeLayer: activeKey });
      id = top && top.ref.kind === kind ? top.ref.id : null;
    }
    if (id === null || !kind) return id;
    return pickableOn(snapshot, kind, id, activeKey) && !objectLocked(snapshot, locks, kind, id) ? id : null;
  };

  const hasZone = (l: CopperLayer) => Object.values(pcb.zones).some((z) => sameLayer(z.layer, l));
  // One zone over the board outline for every plane layer that has none, on the chosen net:
  // one Batch, so it is one revision and one undo step, and all-or-nothing.
  const fillPlanes = () => {
    if (!edit || !outline.length || !net) return;
    const cmd = planeFill(stack, hasZone, net, outline);
    if (cmd) void edit.execute(cmd);
  };

  // Who made the selection (published for followers), the last symbol this view reported itself,
  // and the last click (a further click at the same place takes the next object under it).
  const origin = useRef<PcbSelection["origin"]>("external");
  const reported = useRef<Id | null>(selected);
  const [clicks, setClicks] = useState(0);
  const lastClick = useRef<{ x: number; y: number; stack: Hit[]; i: number; picker: PickIndex | null } | null>(null);
  /** Which of the objects under the pointer the last click took (the status bar says "n of m"). */
  const [cycle, setCycle] = useState<{ n: number; of: number } | null>(null);
  const report = (symbol: Id | null) => {
    reported.current = symbol;
    if (symbol !== null) setDismissed(null);
    onSelect(symbol);
  };
  /** Nothing but footprints stays selected. */
  const clearCopper = () => {
    lastClick.current = null;
    setCycle(null);
    setTrackSel(null);
    setCopperSel(null);
    setPadSel(null);
    setNetSel(null);
  };
  const clearSelection = () => {
    clearCopper();
    setSel([]);
    setDismissed(selected);
    report(null);
  };
  /** Select exactly this object. A part or pad is also the shared symbol selection. */
  const selectHit = (h: Hit) => {
    clearCopper();
    setSel(ofPart(h) && h.pad === undefined ? [h.id] : []);
    if (ofPart(h)) {
      if (h.pad !== undefined) setPadSel({ footprint: h.id, pad: h.pad });
      report(snapshot.geometry.footprints.find((g) => g.id === h.id)?.symbol_id ?? null);
      return;
    }
    if (h.kind === "airwire") setNetSel(h.id);
    else if (h.kind === "track") {
      setTrackSel(h.id);
      const t = pcb.tracks[h.id];
      if (t) setTrackWidthText((t.width / 1_000_000).toString());
    } else if (h.kind === "via" || h.kind === "zone") setCopperSel({ kind: h.kind, id: h.id });
    report(null);
  };
  // A symbol selected elsewhere replaces what is selected here; the echo of our own report does not.
  useEffect(() => {
    if (selected === reported.current) return;
    reported.current = selected;
    origin.current = "external";
    clearCopper();
    setSel([]);
    setDismissed(null);
  }, [selected]);
  // So does a net; when the other view drops the net it shared, the highlight goes too.
  const lastProbe = useRef<string | null>(null);
  useEffect(() => {
    const was = lastProbe.current;
    lastProbe.current = probeNet;
    if (probeNet === was || probeNet === (hiNet ?? selZone?.net ?? null)) return;
    if (probeNet === null) {
      if (netSel === was) setNetSel(null);
      return;
    }
    origin.current = "external";
    clearCopper();
    setSel([]);
    setDismissed(selected);
    setNetSel(probeNet);
  }, [probeNet]);

  const reset = () => {
    dispatch({ type: "cancel" });
    clearCopper();
    setProposal(null);
    setCorners([]);
    setPicked(null);
    setMovingText(null);
  };
  const choose = (t: Tool) => {
    reset();
    setTool(t);
  };
  // A zone picked in the Layers panel's zone list (its layer is made active there) is selected here.
  const zonePick = lv.zonePick;
  const seenPick = useRef(zonePick);
  useEffect(() => {
    if (!zonePick || seenPick.current === zonePick) return;
    seenPick.current = zonePick;
    choose("select");
    setSel([]);
    origin.current = "external"; // the user is working in the Layers panel: it stays in view
    setCopperSel({ kind: "zone", id: zonePick.id });
  }, [zonePick]);
  useRegisterTools(docId, (t) => {
    const hit = TOOLS.find(([id]) => id === t);
    if (hit) choose(hit[0]);
    return !!hit;
  });
  useEffect(() => {
    onStatus?.({ layer, gridMm: grid.spacingMm });
  }, [layer, onStatus, grid.spacingMm]);

  // Cross-probe in: select, highlight and zoom to what another view asked for (`pcbProbe.ts`).
  const revealSeq = usePcbRevealSeq();
  useEffect(() => {
    const r = takePcbReveal();
    if (!r) return;
    if (draft) return edit?.notify("Finish or cancel the current route first.");
    const t = r.target;
    const fp =
      t.kind === "component"
        ? snapshot.geometry.footprints.find((f) => f.id === t.ref || f.symbol_id === t.ref || f.refdes === t.ref)
        : t.kind === "pad"
          ? snapshot.geometry.footprints.find((f) => f.id === t.footprintId && f.pads.some((p) => p.number === t.pad))
          : undefined;
    const bounds = t.kind === "net" ? netBounds(snapshot, t.name) : !fp ? null : t.kind === "pad" ? padBounds(snapshot, fp.id, t.pad) : focusBounds(snapshot, [fp.id], null);
    if (!bounds) return edit?.notify(`${t.kind === "net" ? `Net ${t.name}` : t.kind === "pad" ? `Pad ${t.pad}` : t.ref} is not on the PCB.`);
    if (tool !== "select") choose("select");
    origin.current = "probe";
    if (fp) selectHit({ kind: "footprint", id: fp.id, pad: t.kind === "pad" ? t.pad : undefined });
    else if (t.kind === "net") {
      clearCopper();
      setSel([]);
      setNetSel(t.name);
      report(null);
    }
    if (r.zoom !== false) canvasControls(docId)?.zoomTo(bounds);
  }, [revealSeq]);
  // Cross-probe out: publish what is selected, and again on every click.
  const published: Omit<PcbSelection, "seq" | "origin"> = {
    footprints: (padOwner && selPad ? [padOwner.id] : sel).flatMap((id) => {
      const f = snapshot.geometry.footprints.find((g) => g.id === id);
      return f ? [{ id, symbolId: f.symbol_id, refdes: f.refdes }] : [];
    }),
    pad: padOwner && selPad ? `${padOwner.refdes}.${selPad.number}` : null,
    net: hiNet,
    zone: selZone ? `Zone ${selZone.net} · ${layerName(selZone.layer)}` : null,
    cycle,
    empty: !sel.length && !selTrack && !selVia && !selZone && !selPad && !netSel,
  };
  const publishedKey = JSON.stringify([published, selTrack?.id, copperSel, clicks]);
  useEffect(() => publishPcbSelection({ ...published, origin: origin.current }), [publishedKey]);
  useEffect(() => () => publishPcbSelection(null), []);

  /** Submit a selection edit as one engine command (a `Batch` when there are several). */
  const submit = (commands: Command[], label: string) => {
    if (!edit || !commands.length) return;
    void edit.execute(commands.length === 1 ? commands[0] : { type: "Batch", commands, label });
  };
  const fps = (n: number) => `${n} footprint${n === 1 ? "" : "s"}`;
  /** Warn when locked footprints were left out of a move-type edit. */
  const lockedNote = (ids = sel) => {
    const n = P.movable(snapshot, ids).locked;
    if (n && edit) edit.notify(`${fps(n)} locked; unlock to move.`);
  };
  // Selection actions, shared by the selection bar and the keyboard shortcuts.
  const actions = {
    rotate: () => (lockedNote(), submit(P.rotateCommands(snapshot, sel), `Rotate ${fps(sel.length)}`)),
    flip: () => (lockedNote(), submit(P.flipCommands(snapshot, sel), `Flip ${fps(sel.length)}`)),
    align: (how: P.Align) => (lockedNote(), submit(P.alignCommands(snapshot, sel, how), `Align ${how}`)),
    distribute: (axis: "x" | "y") => (lockedNote(), submit(P.distributeCommands(snapshot, sel, axis), `Distribute ${axis === "x" ? "horizontally" : "vertically"}`)),
    lock: (locked: boolean) => submit(P.lockCommands(snapshot, sel, locked), `${locked ? "Lock" : "Unlock"} ${fps(sel.length)}`),
  };

  const finishZone = () => {
    if (!edit) return;
    const pts = outlineFrom(corners);
    if (!pts) return edit.notify("A zone needs two opposite corners or at least three points.");
    if (!net) return edit.notify("Pick the net the zone belongs to first.");
    const cl = zoneClearance.trim() === "" ? null : mmToNm(Number(zoneClearance));
    if (cl !== null && !(cl >= 0)) return edit.notify("Zone clearance must be a number of millimetres.");
    setCorners([]);
    void edit.execute({ type: "AddZone", layer, net, outline: pts, clearance: cl });
  };

  const finishOutline = () => {
    const pts = outlineFrom(corners);
    if (!edit) return;
    if (!pts) return edit.notify("Outline needs two opposite corners or at least three points.");
    setCorners([]);
    void edit.execute({ type: "SetBoardOutline", points: pts });
  };

  /** Send a drawing-tool command, or tell the user why it cannot be sent. */
  const draw = (c: Command | string) => {
    if (!edit) return;
    if (typeof c === "string") return edit.notify(c);
    setCorners([]);
    void edit.execute(c);
  };
  const widthLimit = (t: string): number | null | string => {
    if (t.trim() === "") return null;
    const w = widthFromMm(t);
    return w === null || !(w > 0) ? "Region track-width limits must be positive millimetres." : w;
  };
  const finishRegion = () => {
    const min = widthLimit(regionMin);
    const max = widthLimit(regionMax);
    if (typeof min === "string" || typeof max === "string") return edit?.notify((typeof min === "string" ? min : max) as string);
    const l = regionLayer === "all" ? null : (order.find((o) => layerKey(o) === regionLayer) ?? null);
    draw(D.regionCommand(corners, { layer: l, forbid: D.forbidOf(regionForbid), name: regionName, minWidth: min, maxWidth: max }));
  };
  const finishCutout = () => draw(D.cutoutCommand(corners, outline));
  const rotateText = () => {
    const t = movingText ? pcb.texts?.[movingText] : undefined;
    if (t && edit) void edit.execute({ type: "MovePcbText", text_id: t.id, position: t.position, rotation: D.nextTextRotation(t.rotation) });
  };

  // The finished route as ONE Batch (one revision, one undo step), with the committed tracks it
  // makes redundant removed in the same Batch when loop removal is on.
  const routeCommand = (d: RouteDraft) =>
    routeBatch(d, removeLoops ? loopTracks(d, Object.values(pcb.tracks), Object.values(pcb.vias), snapshot.geometry.footprints) : [], snapshot.project.constraints?.via_spans);
  const finishRoute = () => {
    const cmd = draft ? routeCommand(draft) : null;
    dispatch({ type: "cancel" });
    setProposal(null);
    if (cmd && edit) void edit.execute(cmd);
  };

  const toggleMode = () => {
    setMode((m) => (m === "diagonal45" ? "orthogonal90" : "diagonal45"));
    dispatch({ type: "toggleMode" });
  };
  // Mid-route a layer change means "via here, continue on that layer" (the engine checks the via).
  const changeLayer = (next: CopperLayer) => {
    if (draft && locks.has(layerKey(next))) return edit?.notify(`${layerName(next)} is locked: unlock it in the Layers panel to route on it.`);
    setLayer(next);
    if (draft) dispatch({ type: "switchLayer", layer: next });
  };
  const changeWidth = (text: string) => {
    setWidthText(text);
    dispatch({ type: "setWidth", width: widthFromMm(text) });
  };
  const changeVia = (v: string) => {
    setViaChoice(v);
    dispatch({ type: "setVia", via: parseVia(v) });
  };
  const changeConflict = (c: ConflictMode) => {
    setConflict(c);
    dispatch({ type: "setConflict", conflict: c });
  };
  const startRoute = (n: string, at: Point) => {
    if (locks.has(layerKey(layer))) return edit?.notify(`${layerName(layer)} is locked: unlock it in the Layers panel, or make another layer active.`);
    setNet(n);
    clearCopper();
    dispatch({ type: "start", net: n, layer, at, mode, width: widthFromMm(widthText), conflict, via: parseVia(viaChoice) });
  };
  // F2: everything the PCB has selected (the picked track, via or zone and the footprints) is
  // deleted with the PCB's own commands as ONE command (a Batch: one revision, one undo step).
  // Locked footprints are left out with a note; the schematic symbol is never deleted from here.
  const deletion = (): { cmd: Command | null; footprints: number; locked: number } => {
    const free = sel.filter((id) => !pcb.footprints[id]?.locked);
    const cmds: Command[] = [
      ...(selTrack ? [{ type: "DeleteTrack" as const, track_id: selTrack.id }] : []),
      ...(selVia ? [{ type: "DeleteVia" as const, via_id: selVia.id }] : []),
      ...(selZone ? [{ type: "DeleteZone" as const, zone_id: selZone.id }] : []),
      ...free.map((footprint_id): Command => ({ type: "DeleteFootprint", footprint_id })),
    ];
    const n = cmds.length;
    return { cmd: n === 0 ? null : n === 1 ? cmds[0] : { type: "Batch", commands: cmds, label: `Delete ${n} PCB objects` }, footprints: free.length, locked: sel.length - free.length };
  };
  const deleteSelection = () => {
    const { cmd, footprints, locked } = deletion();
    if (!edit) return;
    if (!cmd) return edit.notify(locked ? `${fps(locked)} locked; unlock to delete.` : "Nothing is selected on the PCB.");
    const go = () => {
      if (locked) edit.notify(`${fps(locked)} locked; left in place.`);
      clearCopper();
      setSel([]);
      void edit.execute(cmd);
    };
    if (footprints) void whenConfirmed(`Delete ${fps(footprints)} from the PCB? This is a destructive change.`, go);
    else go();
  };
  // EditTrack keeps the track's id, so the edited track stays selected.
  const applyTrackEdit = (change: { width?: number; layer?: CopperLayer }) => {
    const board = { order, tracks: Object.values(pcb.tracks), vias: Object.values(pcb.vias), footprints: snapshot.geometry.footprints, viaSpans: snapshot.project.constraints?.via_spans };
    const cmd = selTrack ? trackEdit(selTrack, change, board) : null;
    if (cmd && "refuse" in cmd) return edit?.notify(cmd.refuse);
    if (cmd && edit) void edit.execute(cmd);
  };
  // Clearance and connectivity validation is eak-validation's DRC, never the route tool's guess.
  const checkRouting = () => {
    if (!edit) return;
    api
      .runCheck("drc")
      .then(({ report: r }) =>
        edit.notify(
          `DRC: ${r.errors} error(s), ${r.warnings} warning(s)` +
            `${r.not_implemented.length ? ` · ${r.not_implemented.length} check(s) not implemented` : ""}` +
            ` · ${(airwires ?? []).length} unrouted connection(s)`,
        ),
      )
      .catch((err) => edit.notify(`DRC failed: ${String(err)}`));
  };
  const unrouted = airwires ?? [];
  const queue = useMemo(() => nextConnections(airwires ?? [], snapshot.geometry.footprints, snapshot.project.constraints), [airwires, snapshot]);

  const keys = useRef<(e: KeyboardEvent) => void>(() => {});
  keys.current = (e) => {
    if (!edit || isTyping(e.target) || !isActiveEditor(docId)) return;
    const k = e.key.toLowerCase();
    if (e.ctrlKey || e.metaKey) {
      if (k === "a" && !e.shiftKey && !e.altKey) {
        e.preventDefault();
        setSel(snapshot.geometry.footprints.map((f) => f.id).filter((id) => !fpLocked(id)));
      }
      return;
    }
    if (e.altKey && (k === "t" || k === "b" || e.code === "KeyT" || e.code === "KeyB")) {
      e.preventDefault();
      changeLayer(k === "t" || e.code === "KeyT" ? (order[0] ?? "top") : (order[order.length - 1] ?? "bottom"));
      return;
    }
    if (e.key === "+" || e.key === "=" || e.key === "-") {
      e.preventDefault();
      changeLayer(stepLayer(order, layer, e.key === "-" ? -1 : 1));
      return;
    }
    const digit = Number(e.key);
    if (digit >= 1 && digit <= TOOLS.length) choose(TOOLS[digit - 1][0]);
    else if (e.key === "Escape") {
      reset();
      setDrag(null);
      setVdrag(null);
      origin.current = "canvas";
      clearSelection();
    }
    else if (e.key === "Enter" && tool === "route") finishRoute();
    else if (e.key === "Backspace" && tool === "route") dispatch({ type: "back" });
    else if (e.key === "/" && tool === "route") toggleMode();
    else if ((e.key === "Delete" || e.key === "Backspace") && tool === "select" && deletion().cmd) deleteSelection();
    else if (e.key === "Enter" && tool === "outline") finishOutline();
    else if (e.key === "Enter" && tool === "zone") finishZone();
    else if (e.key === "Enter" && tool === "region") finishRegion();
    else if (e.key === "Enter" && tool === "cutout") finishCutout();
    else if (k === "r" && footprintTool && sel.length) actions.rotate();
    else if (k === "f" && footprintTool && sel.length) actions.flip();
    else if (k === "l" && tool === "route") {
      const i = order.findIndex((o) => sameLayer(o, layer));
      changeLayer(order[(i + 1) % order.length]);
    }
  };
  useEffect(() => {
    const h = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  /**
   * Everything a click can select at the view point, best first (`PickIndex.stack`), without what is
   * on a locked layer. The SVG fallback knows only the element under the pointer, on the active layer.
   */
  const stackAt = (e: { target: EventTarget }, x: number, y: number): Hit[] => {
    const free = (h: Hit) => h.kind === "airwire" || !objectLocked(snapshot, locks, h.kind, h.id);
    if (picker) {
      const seen = new Set<string>();
      return picker
        .stack(x, y, { tol: PICK_PX / (scaleRef.current > 0 ? scaleRef.current : 10), activeLayer: activeKey })
        .flatMap(({ ref, object }): Hit[] => (isLockKind(ref.kind) || ref.kind === "airwire" ? [{ kind: ref.kind, id: ref.id, pad: object.pad }] : []))
        // Several airwires of one net are one choice.
        .filter((h) => free(h) && !seen.has(hitKey(h)) && seen.add(hitKey(h)));
    }
    const via = hit(e, "data-via-id");
    const track = hit(e, "data-track-id");
    const zone = hit(e, "data-zone-id");
    const part = hit(e, "data-footprint-id");
    const h: (Hit & { kind: "footprint" | "track" | "via" | "zone" }) | null = via
      ? { kind: "via", id: via }
      : track
        ? { kind: "track", id: track }
        : part
          ? { kind: "footprint", id: part, pad: hit(e, "data-pad") ?? undefined }
          : zone
            ? { kind: "zone", id: zone }
            : null;
    return h && free(h) && pickableOn(snapshot, h.kind, h.id, activeKey) ? [h] : [];
  };
  // Select tool: a click selects exactly the object under the pointer (a track, via or pad lights
  // its net); a further click at the same place takes the next object under it. Shift adds and
  // Ctrl/Cmd toggles footprints; an empty click clears. It never waits for a running command, since
  // it changes nothing in the design. Pressing on a footprint and dragging moves the selection (or
  // that footprint, when it was not selected); a drag from anywhere else draws a marquee.
  const selectClick = (e: { target: EventTarget; shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }, x: number, y: number) => {
    origin.current = "canvas";
    setClicks((n) => n + 1);
    const mode = P.pickMode(e);
    const last = lastClick.current;
    const near = REPEAT_PX / (scaleRef.current > 0 ? scaleRef.current : 10);
    // The same place in the same picture: go on through what was found there.
    const again = mode === "replace" && last !== null && last.picker === picker && picker !== null && Math.hypot(x - last.x, y - last.y) <= near;
    const stack = again ? last.stack : stackAt(e, x, y);
    if (mode !== "replace") {
      const part = stack.find(ofPart);
      if (!part) return;
      const next = P.pick(sel, part.id, mode);
      if (!next.length) return clearSelection();
      clearCopper();
      setSel(next);
      return report(snapshot.geometry.footprints.find((g) => g.id === next[next.length - 1])?.symbol_id ?? null);
    }
    if (!stack.length) return clearSelection();
    const i = again ? (last.i + 1) % stack.length : 0;
    selectHit(stack[i]);
    lastClick.current = { x: again ? last.x : x, y: again ? last.y : y, stack, i, picker };
    setCycle(stack.length > 1 ? { n: i + 1, of: stack.length } : null);
  };
  /**
   * The footprint a press would drag: the selected one under the pointer, else the best one, unless
   * copper of the active layer is picked before it. A pour, an airwire or copper of another layer,
   * which a click takes before a part's body, does not keep the part from being dragged.
   */
  const dragTarget = (e: { target: EventTarget }, x: number, y: number): Id | null => {
    const stack = stackAt(e, x, y);
    const chosen = stack.find((o) => ofPart(o) && sel.includes(o.id));
    if (chosen) return chosen.id;
    const h = stack.find((o) => ofPart(o) || ((o.kind === "track" || o.kind === "via") && pickableOn(snapshot, o.kind, o.id, activeKey)));
    return h && ofPart(h) ? h.id : null;
  };
  const dragHandler: DragHandler = {
    start: (x, y, e) => {
      if (!edit || edit.busy) return false;
      const at = fromView(x, y);
      if (tool === "outline") {
        const vi = hitAt(e, "data-outline-vertex", x, y);
        if (vi === null) return false;
        if (locks.has("outline")) {
          edit.notify("Board outline is locked: unlock it in the Layers panel to edit.");
          return false;
        }
        setVdrag({ i: Number(vi), to: snapPoint(at, GRID, [], CAPTURE).point });
        return true;
      }
      const id = tool === "select" ? dragTarget(e, x, y) : hitAt(e, "data-footprint-id", x, y);
      pressed.current = null;
      if (!id && tool !== "select") return false;
      const additive = P.pickMode(e) !== "replace";
      const ids = !id ? [] : sel.includes(id) ? sel : P.pick(sel, id, additive ? "add" : "replace");
      if (id && !sel.includes(id)) pressed.current = { ids, id };
      setDrag({ mode: id ? "move" : "marquee", from: at, to: at, additive, ids });
      return true;
    },
    move: (x, y) => {
      if (vdrag) return setVdrag({ ...vdrag, to: snapPoint(fromView(x, y), GRID, [], CAPTURE).point });
      // The press became a drag: the footprint it landed on is what is being moved.
      const p = pressed.current;
      if (p) {
        pressed.current = null;
        origin.current = "canvas";
        clearCopper();
        setSel(p.ids);
        report(snapshot.geometry.footprints.find((g) => g.id === p.id)?.symbol_id ?? null);
      }
      setDrag((d) => d && { ...d, to: fromView(x, y) });
    },
    end: (x, y, e) => {
      if (vdrag) {
        const v = vdrag;
        setVdrag(null);
        const to = snapPoint(fromView(x, y), GRID, [], CAPTURE).point;
        const next = O.moveVertex(outline, v.i, to);
        const bad = O.validateOutline(next);
        if (bad.length) edit?.notify(`Vertex move rejected: ${bad[0]}.`);
        else if (!samePoint(to, outline[v.i])) void edit?.execute({ type: "SetBoardOutline", points: next });
        return;
      }
      const d = drag;
      setDrag(null);
      if (!d) return;
      const to = fromView(x, y);
      const [fx, fy] = toView(d.from);
      const jitter = Math.hypot(x - fx, y - fy) * (scaleRef.current > 0 ? scaleRef.current : 10) < JITTER_PX;
      if (d.mode === "marquee") {
        const found = P.marquee(snapshot, P.rectOf(d.from, to)).filter((id) => !fpLocked(id));
        if (jitter && !found.length) return selectClick(e, fx, fy);
        origin.current = "canvas";
        if (!d.additive) {
          clearSelection();
          setSel(found);
        } else setSel([...sel, ...found.filter((f) => !sel.includes(f))]);
        return;
      }
      setPicked(null);
      const delta = snapDelta(d.from, to);
      if (tool === "select" && jitter && delta.x === 0 && delta.y === 0) return selectClick(e, fx, fy);
      lockedNote(d.ids);
      submit(P.moveCommands(snapshot, d.ids, delta), `Move ${fps(d.ids.length)}`);
    },
    cancel: () => (setDrag(null), setVdrag(null)),
  };
  const shownOutline = vdrag && outline[vdrag.i] ? O.moveVertex(outline, vdrag.i, vdrag.to) : outline;
  // The board shape as drawn: arc edges (schema v4) flattened; a vertex drag keeps the edge count.
  const boardShape = outlinePath(shownOutline, pcb.board.outline_arcs);
  const cutouts = Object.values(pcb.cutouts ?? {});
  const movingIds = drag?.mode === "move" ? new Set(P.movable(snapshot, drag.ids).ids) : null;
  const dragDelta = drag?.mode === "move" ? snapDelta(drag.from, drag.to) : null;

  // Only a shape or route being drawn follows the pointer. Everything else must not re-render the
  // editor (every pad and track end of the board) on each pointer move.
  const followsPointer = corners.length > 0 || (tool === "route" && draft !== null);

  /** Pick tolerance in nm: a few screen pixels at the last canvas scale (0.3 mm in SVG). */
  const tolNm = () => mmToNm(PICK_PX / (scaleRef.current > 0 ? scaleRef.current : 10));
  const shownDrawing = (l: string) => !lv.hidden.has(drawKey(l));
  const onPoint = (x: number, y: number, e: React.PointerEvent) => {
    if (tool === "select") return selectClick(e, x, y);
    if (!edit || edit.busy) return;
    if (!followsPointer) setHover(null); // an old pointer position must not start the preview
    const snap = snapPoint(
      fromView(x, y),
      GRID,
      targets.map((t) => t.at),
      CAPTURE,
    );
    const snapped = snap.hit === null ? null : targets[snap.hit];
    const fpId = hitAt(e, "data-footprint-id", x, y);
    switch (tool) {
      case "outline":
      case "zone":
      case "region":
      case "cutout":
        return setCorners((c) => [...c, snap.point]);
      case "dimension":
        if (!corners.length) return setCorners([snap.point]);
        return draw(D.dimensionCommand(corners[0], snap.point, dimLayer, dimOffset));
      case "text": {
        // Click a text to pick it up, then click where it goes; a click elsewhere places new text.
        if (movingText) {
          const t = pcb.texts?.[movingText];
          setMovingText(null);
          if (t && !samePoint(t.position, snap.point)) void edit.execute({ type: "MovePcbText", text_id: t.id, position: snap.point, rotation: null });
          return;
        }
        const h = D.drawingAt(pcb, fromView(x, y), tolNm(), shownDrawing);
        if (h?.kind === "text") return setMovingText(h.id);
        return draw(D.textCommand(snap.point, textValue, textLayer, textSize));
      }
      case "move": {
        if (!picked) {
          if (fpId) {
            setPicked({ id: fpId, from: fromView(x, y) });
            const f = snapshot.geometry.footprints.find((g) => g.id === fpId);
            if (f) report(f.symbol_id);
          }
          return;
        }
        const { id, from } = picked;
        setPicked(null);
        if (P.movable(snapshot, [id]).locked) return edit.notify(`${fps(1)} locked; unlock to move.`);
        submit(P.moveCommands(snapshot, [id], snapDelta(from, fromView(x, y))), `Move ${fps(1)}`);
        return;
      }
      case "route": {
        // A click anywhere on a pad's copper means that pad (its centre), not only near the centre.
        const pad = padAt(snapshot.geometry.footprints, fromView(x, y), 0, layer);
        if (!draft) {
          if (pad) {
            const why = startProblem(pad, outline);
            return why ? edit.notify(why) : startRoute(pad.net as string, pad.at);
          }
          const n = snapped?.net || net;
          if (!n) return edit.notify("Start on a pad or track end of a net, or pick the net first.");
          return startRoute(n, snap.point);
        }
        // Fix the engine's legal path to the clicked point; ending on copper of the net finishes,
        // a pad of another net is refused (it would short two nets).
        const d = draft;
        const verdict = finishOn(d, pad);
        if (verdict.kind === "refuse") return edit.notify(verdict.why);
        const to = verdict.kind === "finish" && pad ? pad.at : snap.point;
        const ends = verdict.kind === "finish" || (!pad && !!snapped && snapped.net === d.net && !samePoint(snap.point, d.anchor));
        void api
          .routeStep(stepRequest(d, to))
          .then((s) => {
            dispatch({ type: "fix", step: s });
            if (!s.reached) edit.notify(feedbackText(s));
            else if (ends) {
              const fixed = routeReducer(d, { type: "fix", step: s });
              const cmd = fixed ? routeCommand(fixed) : null;
              dispatch({ type: "cancel" });
              setProposal(null);
              if (cmd) void edit.execute(cmd);
            }
          })
          .catch((err) => edit.notify(`route step failed: ${String(err)}`));
        return;
      }
      case "via": {
        const n = snapped?.net ?? net;
        if (!n) return edit.notify("Pick the net for the via first.");
        void edit.execute({ type: "AddVia", position: snap.point, net: n, drill: null, diameter: null, from: viaFrom, to: viaTo });
        return;
      }
      case "delete": {
        const t = hitAt(e, "data-track-id", x, y);
        const v = hitAt(e, "data-via-id", x, y);
        const z = hitAt(e, "data-zone-id", x, y);
        const f = hitAt(e, "data-footprint-id", x, y);
        // Drawing objects (C4) are hit-tested by geometry, the same in both renderers.
        const dr = D.drawingAt(pcb, fromView(x, y), tolNm(), shownDrawing);
        const small = dr && (dr.kind === "text" || dr.kind === "dimension");
        if (v) void edit.execute({ type: "DeleteVia", via_id: v });
        else if (t) void edit.execute({ type: "DeleteTrack", track_id: t });
        else if (dr && small) void edit.execute(D.deleteDrawing(dr));
        // A footprint sits above the zone it is on; the engine refuses a locked one with the reason.
        else if (f) void edit.execute({ type: "DeleteFootprint", footprint_id: f });
        // A keep-out or cut-out sits above the copper zone it is drawn over.
        else if (dr) void edit.execute(D.deleteDrawing(dr));
        else if (z) void edit.execute({ type: "DeleteZone", zone_id: z });
        return;
      }
    }
  };

  // While routing, hovering a pad aims the live preview at the pad centre.
  const hoverPad = hover && tool === "route" && draft ? padAt(snapshot.geometry.footprints, hover, 0, layer) : null;
  const hoverSnap = hover ? (hoverPad?.at ?? snapPoint(hover, GRID, targets.map((t) => t.at), CAPTURE).point) : null;
  // Live route proposal from the engine, debounced at pointer rate; stale replies are dropped.
  const hx = hoverSnap?.x;
  const hy = hoverSnap?.y;
  useEffect(() => {
    if (tool !== "route" || !draft || hx === undefined || hy === undefined) return;
    const seq = ++stepSeq.current;
    const t = setTimeout(() => {
      api
        .routeStep(stepRequest(draft, { x: hx, y: hy }))
        .then((s) => {
          if (seq === stepSeq.current) setProposal(s);
        })
        .catch(() => {
          if (seq === stepSeq.current) setProposal(null);
        });
    }, 30);
    return () => clearTimeout(t);
  }, [tool, draft, hx, hy, snapshot.project.revision]);
  const live = draft && proposal && samePoint(proposal.segments[0]?.a ?? draft.anchor, draft.anchor) ? proposal : null;
  const fixedSegs = (draft?.steps ?? []).flatMap((s) => s.segments.map((g) => ({ ...g, layer: s.layer, width: s.width })));
  const liveSegs = live ? live.segments.map((g) => ({ ...g, layer: live.layer, width: live.width })) : [];
  const routeVias = [...(draft?.steps ?? []).flatMap((s) => (s.via ? [s.via] : [])), ...(live?.via ? [live.via] : [])];
  const shovedNow = new Map((draft ? draftShoved(draft) : []).map((s) => [s.id, s]));
  for (const s of live?.shoved ?? []) shovedNow.set(s.id, s);
  const shovedSegs = [...shovedNow.values()].flatMap((s) => s.points.slice(1).map((b, k) => ({ a: s.points[k], b, layer: s.layer, width: s.width })));

  // Canvas renderer: selection, finding and net highlights and the drag preview are an uncached
  // overlay drawn from the pick table's outlines (`selPoly` / `pathPts`), so they never force the
  // cached layers to redraw.
  const overlayKey = [
    sel.join(","),
    [...highlighted].join(","),
    hiNet ?? "",
    trackSel ?? "",
    copperSel ? `${copperSel.kind}:${copperSel.id}` : "",
    selPad && padSel ? `${padSel.footprint}:${padSel.pad}` : "",
    aiPreview.join(","),
    routeNet ?? "",
    movingIds ? [...movingIds].join(",") : "",
    dragDelta ? `${dragDelta.x},${dragDelta.y}` : "",
  ].join("|");
  const overlay = useMemo<OverlayScene>(() => {
    if (!scene) return { items: [] };
    const items: OverlayItem[] = [];
    const add = (key: string, colour: string, px: number, extra: Partial<OverlayItem> = {}) => {
      const o = byKey.get(key);
      const pts = o?.selPoly ?? o?.pathPts;
      if (o && pts) items.push({ pts, closed: !!o.selPoly || pts.length > 2, colour, px, ...(o.area ? { area: o.area } : {}), ...extra });
    };
    const fpOfSymbol = new Map(snapshot.geometry.footprints.map((f) => [f.symbol_id, f.id]));
    // The highlighted net: drawn again at full strength over a veil, on every layer that is shown.
    const lit = hiNet !== null ? netObjects(scene, snapshot, hiNet) : [];
    items.push(...netMarks(lit));
    if (selPad && padSel) add(`pad:${padSel.footprint}:${padSel.pad}`, "--accent", 3);
    if (trackSel) add(`track:${trackSel}`, "--accent", 4);
    if (copperSel) add(`${copperSel.kind}:${copperSel.id}`, "--accent", 3);
    if (routeNet)
      for (const f of snapshot.geometry.footprints) for (const p of f.pads) if (p.net === routeNet) add(`pad:${f.id}:${p.number}`, "--accent", 1.5);
    for (const f of snapshot.geometry.footprints) if (aiPreview.includes(f.symbol_id)) add(`footprint:${f.id}`, "--c-preview", 1.5, { dash: [4, 3] });
    for (const id of sel) add(`footprint:${id}`, "--accent", 2, { fill: "--accent-soft" });
    for (const id of highlighted) {
      const fp = fpOfSymbol.get(id) ?? id;
      for (const key of [`footprint:${fp}`, `track:${id}`, `via:${id}`, `zone:${id}`]) add(key, "--err", 2);
    }
    const moving = movingIds && dragDelta ? { owners: movingIds, delta: [mm(dragDelta.x), -mm(dragDelta.y)] as [number, number] } : null;
    return { items, moving, lit, veil: lit.length ? NET_VEIL_ALPHA : 0 };
    // Keyed on the overlay state; `scene` changes with the snapshot.
  }, [scene, byKey, overlayKey]);
  // A5: the active tool's options, shown by the right dock's inspector (inline here when no
  // inspector is shown), and the selection (footprints, the picked track) the inspector edits.
  const layerOpts = order.map((o) => ({ value: layerKey(o), label: `${layerName(o)}${stack.find((x) => sameLayer(x.layer, o))?.kind === "plane" ? " (plane)" : ""}` }));
  const layerNet: OptionField[] = [
    { kind: "select", name: "Layer", label: "Layer", value: layerKey(layer), options: layerOpts, onChange: (v) => changeLayer(order.find((o) => layerKey(o) === v) ?? "top") },
    { kind: "select", name: "Net", label: "Net", value: net, options: [{ value: "", label: "net…" }, ...nets.map((n) => ({ value: n, label: n }))], onChange: setNet },
  ];
  // C3: presets and the live net length follow the net being routed (else the picked net).
  const lengthNet = draft?.net ?? net;
  const widthChoices = widthPresets(snapshot.project.constraints, lengthNet, widthFromMm(widthText));
  const plainLayers = order.map((o) => ({ value: layerKey(o), label: layerName(o) }));
  const options: OptionField[] = !edit
    ? []
    : tool === "route"
      ? [
          ...layerNet,
          {
            kind: "select",
            name: "Width preset",
            label: "Width",
            value: widthPresetValue(widthChoices, widthFromMm(widthText)),
            options: widthChoices,
            onChange: (v) => {
              if (v !== "custom") changeWidth(v === "" ? "" : mmText(Number(v)));
            },
            title: "Track width: the net class, another class's width or a common width (or type one below)",
          },
          { kind: "text", name: "Track width", label: "Width (mm)", value: widthText, onChange: changeWidth, placeholder: "net class", title: "Track width for this route; empty uses the net-class width" },
          {
            kind: "select",
            name: "Via preset",
            label: "Via size",
            value: viaChoice,
            options: viaChoicesWith(snapshot.project.constraints, lengthNet, viaChoice),
            onChange: changeVia,
            title: "Drill / diameter of the via placed when the route changes layer",
          },
          {
            kind: "select",
            name: "Bend mode",
            label: "Corners",
            value: mode,
            options: [
              { value: "diagonal45", label: "45°" },
              { value: "orthogonal90", label: "90°" },
            ],
            onChange: (v) => v !== mode && toggleMode(),
            title: "45° or 90° corners (/)",
          },
          { kind: "unavailable", name: "Arc corners", label: "Arc corners", reason: "Unavailable: the route tool draws straight 45° / 90° segments only" },
          {
            kind: "select",
            name: "Obstacle mode",
            label: "Obstacles",
            value: conflict,
            options: [
              { value: "walkaround", label: "Walk around" },
              { value: "push", label: "Push (shove tracks)" },
              { value: "block", label: "Block (stop before)" },
            ],
            onChange: (v) => changeConflict(v === "block" || v === "push" ? v : "walkaround"),
            title: "Walk around other-net copper, push other-net tracks aside (pads and vias never move), or stop before it",
          },
          {
            kind: "select",
            name: "Remove loops",
            label: "Loops",
            value: removeLoops ? "on" : "off",
            options: [
              { value: "on", label: "Remove loops" },
              { value: "off", label: "Keep loops" },
            ],
            onChange: (v) => setRemoveLoops(v === "on"),
            title: "When a finished route joins two points its net already joins by an unbranched track chain, delete that chain in the same undo step",
          },
          {
            kind: "select",
            name: "Ratsnest",
            label: "Ratsnest",
            value: lv.airwires ? "shown" : "hidden",
            options: [
              { value: "shown", label: "Shown" },
              { value: "hidden", label: "Hidden" },
            ],
            onChange: (v) => lv.setAirwires(v === "shown"),
            title: "Show or hide the airwires of unrouted connections",
          },
          { kind: "info", name: "Net length", label: "Net length", value: lengthNet ? netLengthText(netTrackLength(Object.values(pcb.tracks), lengthNet), draftLength(draft, live)) : "pick a net or start a route" },
          { kind: "info", name: "Route via", label: "Via", value: "L or Via + switch layer; the via size above" },
        ]
      : tool === "via"
        ? [
            // F2 (S15): no Layer field here: a via spans From..To, the active layer plays no part.
            layerNet[1],
            { kind: "select", name: "Via from", label: "From", value: layerKey(viaFrom), options: plainLayers, onChange: (v) => setViaFrom(order.find((o) => layerKey(o) === v) ?? "top") },
            { kind: "select", name: "Via to", label: "To", value: layerKey(viaTo), options: plainLayers, onChange: (v) => setViaTo(order.find((o) => layerKey(o) === v) ?? "bottom") },
            { kind: "info", name: "Via kind", label: "Kind", value: `${viaKind(viaFrom, viaTo)} via` },
          ]
        : tool === "zone"
          ? [
              ...layerNet,
              { kind: "text", name: "Zone clearance", label: "Clearance (mm)", value: zoneClearance, onChange: setZoneClearance, placeholder: "rule default" },
              { kind: "unavailable", name: "Zone fill", label: "Fill method, islands, priority", reason: "Unavailable: every zone is filled solid, with thermal reliefs and dead islands removed; fill method, island and priority options do not exist yet" },
            ]
          : tool === "region"
            ? [
                { kind: "select", name: "Keep-out layers", label: "Layers", value: regionLayer, options: [{ value: "all", label: "All copper layers" }, ...plainLayers], onChange: setRegionLayer, title: "The copper layers the region applies to" },
                { kind: "select", name: "Keep out", label: "Keep out", value: regionForbid, options: D.FORBID_PRESETS.map(([value, label]) => ({ value, label })), onChange: setRegionForbid, title: "What may not be inside the region (DRC-021); pours are kept out of the fill" },
                { kind: "text", name: "Region name", label: "Name", value: regionName, onChange: setRegionName, placeholder: "optional" },
                { kind: "text", name: "Region min width", label: "Min track (mm)", value: regionMin, onChange: setRegionMin, placeholder: "none", title: "Narrowest track allowed inside (DRC-022)" },
                { kind: "text", name: "Region max width", label: "Max track (mm)", value: regionMax, onChange: setRegionMax, placeholder: "none", title: "Widest track allowed inside (DRC-022)" },
              ]
            : tool === "text" || tool === "dimension"
              ? [
                  { kind: "select", name: "Drawing layer", label: "Layer", value: tool === "text" ? textLayer : dimLayer, options: D.DRAW_LAYERS.map(([value, label]) => ({ value, label })), onChange: (v) => (tool === "text" ? setTextLayer : setDimLayer)(D.DRAW_LAYERS.find(([l]) => l === v)?.[0] ?? "documentation") },
                  ...(tool === "text"
                    ? ([
                        { kind: "text", name: "PCB text", label: "Text", value: textValue, onChange: setTextValue, placeholder: "type the text" },
                        { kind: "text", name: "Text height", label: "Height (mm)", value: textSize, onChange: setTextSize, placeholder: "1" },
                      ] as OptionField[])
                    : ([{ kind: "text", name: "Dimension offset", label: "Offset (mm)", value: dimOffset, onChange: setDimOffset, placeholder: "0", title: "Distance of the dimension line from the measured points (positive: to the left of A→B)" }] as OptionField[])),
                ]
              : [];
  usePublishEditorContext(docId, {
    editor: "pcb",
    tool,
    toolLabel: TOOLS.find(([t]) => t === tool)?.[1] ?? tool,
    options,
    selection: { ...NO_SELECTION, footprints: sel, tracks: selTrack ? [selTrack.id] : [], vias: selVia ? [selVia.id] : [], zones: selZone ? [selZone.id] : [], pads: selPad && padSel ? [`${padSel.footprint}:${padSel.pad}`] : [], nets: netSel ? [netSel] : [] },
    // F2 (S2): Edit › Delete, the toolbar and the context menu run the PCB's own delete, never DeleteSymbol.
    ops: edit
      ? { delete: { state: edit.busy ? "Wait for the running command to finish" : deletion().cmd ? true : sel.length ? `${fps(sel.length)} locked; unlock to delete` : "Select a track, via, zone or footprint first", run: deleteSelection } }
      : undefined,
  });
  const inspector = useHasInspector();
  // The options strip floats over the foot of the canvas while a tool is armed or something is
  // selected, so neither ever resizes the canvas.
  const cycleText = cycle ? `${cycle.n} of ${cycle.of} here · click again for the next` : null;
  const showOptions = tool !== "select" || !!selTrack || !!selVia || !!selZone || !!selPad || !!netSel || sel.length > 0;
  const hiInfo = useMemo(() => (hiNet ? netInfo(snapshot, hiNet, airwires) : null), [hiNet, snapshot, airwires]);
  // A click on a footprint selects its symbol (cross-probe), as the SVG footprint's onClick does.
  const canvasPoint = (x: number, y: number, e: React.PointerEvent) => {
    if (tool === "select") return selectClick(e, x, y);
    const id = hitAt(e, "data-footprint-id", x, y);
    const f = id ? snapshot.geometry.footprints.find((g) => g.id === id) : undefined;
    if (f) report(f.symbol_id);
    if (edit) onPoint(x, y, e);
  };

  // SVG fallback: the canvas scene's order, colours and dimming (`pcbScene.ts`). Copper is drawn layer
  // by layer with the active one last, then through-hole pads and vias. A selected or highlighted
  // object is never dimmed.
  const dim = (k: string, lit: boolean) => (k === activeKey || lit ? undefined : INACTIVE_ALPHA);
  const trackEls = (k: string) =>
    Object.values(pcb.tracks)
      .filter((t) => layerKey(t.layer) === k && shown(t.layer))
      .map((t) => {
        const [x1, y1] = toView(t.a);
        const [x2, y2] = toView(t.b);
        const lit = highlighted.has(t.id) || t.id === trackSel || netHit(t.net) !== "";
        const cls = `${highlighted.has(t.id) ? "finding-hit" : ""}${t.id === trackSel ? " selected-track" : ""}${netHit(t.net)}${offLayer(t.layer) ? " off-layer" : ""}` || undefined;
        if (t.arc_deg) {
          // Arc track (schema v4): drawn as its chords.
          const pts = poly(trackPath(t));
          return (
            <g key={t.id} data-track-id={t.id} className={cls} opacity={dim(k, lit)}>
              <polyline className={`track ${k}`} style={{ stroke: layerColour(t.layer), fill: "none" }} points={pts} strokeWidth={mm(t.width)}>
                <title>{`${t.net} (${layerName(t.layer)}, arc ${t.arc_deg}°)`}</title>
              </polyline>
              <polyline className="hit" points={pts} style={{ fill: "none" }} />
            </g>
          );
        }
        return (
          <g key={t.id} data-track-id={t.id} className={cls} opacity={dim(k, lit)}>
            {lv.outline ? (
              <polygon className={`track-outline ${k}`} style={{ stroke: layerColour(t.layer) }} points={segOutline(x1, y1, x2, y2, mm(t.width))}>
                <title>{`${t.net} (${layerName(t.layer)})`}</title>
              </polygon>
            ) : (
              <line className={`track ${k}`} style={{ stroke: layerColour(t.layer) }} x1={x1} y1={y1} x2={x2} y2={y2} strokeWidth={mm(t.width)}>
                <title>{`${t.net} (${layerName(t.layer)})`}</title>
              </line>
            )}
            <line className="hit" x1={x1} y1={y1} x2={x2} y2={y2} />
          </g>
        );
      });
  const sideOf = (f: FootprintGeom): "top" | "bottom" => (f.side === "bottom" ? "bottom" : "top");
  const dragShift = (f: FootprintGeom) => (dragDelta && movingIds?.has(f.id) ? `translate(${mm(dragDelta.x)} ${-mm(dragDelta.y)})` : undefined);
  const footprintEls = (k: string) =>
    snapshot.geometry.footprints
      .filter((f) => sideOf(f) === k)
      .map((f) => {
        const [x, y] = toView(f.position);
        const hw = mm(f.half_w);
        const hh = mm(f.half_h);
        const hot = highlighted.has(f.id) || highlighted.has(f.symbol_id);
        return (
          <g
            key={f.id}
            data-footprint-id={f.id}
            data-symbol-id={f.symbol_id}
            data-refdes={f.refdes}
            className={`footprint ${f.side}${hot ? " finding-hit" : ""}${sel.includes(f.id) ? " selected" : ""}${pcb.footprints[f.id]?.locked ? " locked" : ""}${aiPreview.includes(f.symbol_id) ? " ai-preview" : ""}`}
            opacity={dim(k, hot || sel.includes(f.id) || aiPreview.includes(f.symbol_id) || (hiNet !== null && f.pads.some((p) => p.net === hiNet)))}
            transform={dragShift(f)}
            onClick={(e) => (tool !== "select" || e.detail === 0) && report(f.symbol_id)}
          >
            {f.courtyard?.length ? (
              <path className="courtyard" fillRule="evenodd" d={f.courtyard.map((r) => `M${r.map((p) => toView(p).join(" ")).join("L")}Z`).join("")} />
            ) : (
              <rect className="courtyard" x={x - hw} y={y - hh} width={2 * hw} height={2 * hh} />
            )}
            {sel.includes(f.id) && <rect className="sel-box" x={x - hw - 0.3} y={y - hh - 0.3} width={2 * hw + 0.6} height={2 * hh + 0.6} />}
            {shown(sideOf(f)) &&
              f.pads
                .filter((p) => p.kind !== "tht" && padSide(f, p) === k)
                .map((p) => <Pad key={p.number} pad={p} active={p.net !== null && (p.net === routeNet || p.net === hiNet)} colour={layerColour(sideOf(f))} />)}
            <text className="refdes" x={x} y={y - hh - 0.5}>
              {f.refdes}
            </text>
          </g>
        );
      });
  /** SMD pads of the parts on the other side whose copper is on side `k` (ADR-0121). */
  const farPadEls = (k: string) =>
    snapshot.geometry.footprints.flatMap((f) => {
      const pads = f.pads.filter((p) => p.kind !== "tht" && sideOf(f) !== k && padSide(f, p) === k && shown(padSide(f, p)));
      return pads.length
        ? [
            <g key={`far-${f.id}`} className="multi-pads" data-footprint-id={f.id} data-refdes={f.refdes} opacity={dim(k, sel.includes(f.id) || (hiNet !== null && pads.some((p) => p.net === hiNet)))} transform={dragShift(f)} onClick={(e) => (tool !== "select" || e.detail === 0) && report(f.symbol_id)}>
              {pads.map((p) => (
                <Pad key={p.number} pad={p} active={p.net !== null && (p.net === routeNet || p.net === hiNet)} colour={layerColour(padSide(f, p))} />
              ))}
            </g>,
          ]
        : [];
    });
  /** Through-hole pads: on every copper layer, so over all of them; hidden with the last one. */
  const multiPadEls = () =>
    snapshot.geometry.footprints.flatMap((f) => {
      const pads = f.pads.filter((p) => p.kind === "tht" && (p.plated === false || order.some(shown)));
      return pads.length
        ? [
            <g key={f.id} className="multi-pads" data-footprint-id={f.id} data-refdes={f.refdes} transform={dragShift(f)} onClick={(e) => (tool !== "select" || e.detail === 0) && report(f.symbol_id)}>
              {pads.map((p) => (
                <Pad key={p.number} pad={p} active={p.net !== null && (p.net === routeNet || p.net === hiNet)} />
              ))}
            </g>,
          ]
        : [];
    });
  /** Vias that reach the active layer, or (dimmed, under it) the blind and buried ones that do not. */
  const viaEls = (reaching: boolean) =>
    Object.values(pcb.vias)
      .filter((v) => {
        const span = viaLayers(order, v.from ?? "top", v.to ?? "bottom");
        return span.some(shown) && span.some((l) => layerKey(l) === activeKey) === reaching;
      })
      .map((v) => {
        const [x, y] = toView(v.position);
        const lit = highlighted.has(v.id) || netHit(v.net) !== "";
        return (
          <g key={v.id} className={`${highlighted.has(v.id) ? "via finding-hit" : "via"}${netHit(v.net)}`} data-via-id={v.id} opacity={reaching || lit ? undefined : INACTIVE_ALPHA}>
            <title>{`${viaKind(v.from ?? "top", v.to ?? "bottom")} via ${v.net} (${layerName(v.from ?? "top")}→${layerName(v.to ?? "bottom")})`}</title>
            <circle cx={x} cy={y} r={mm(v.diameter) / 2} />
            <circle className="drill" cx={x} cy={y} r={mm(v.drill) / 2} />
          </g>
        );
      });
  return (
    <section className={`view pcb-view${lv.outline ? " outline-view" : ""}${hiNet ? " net-lit" : ""}`} data-net={hiNet ?? undefined} aria-label="PCB view" data-tool={tool} data-flip={lv.flip ? "true" : undefined} data-outline-view={lv.outline ? "true" : undefined} data-zone-fills={zoneFills ? zoneFills.length : undefined} data-regions={Object.keys(pcb.regions ?? {}).length} data-cutouts={cutouts.length} data-texts={Object.keys(pcb.texts ?? {}).length} data-dimensions={Object.keys(pcb.dimensions ?? {}).length}>
      {edit && showOptions && (
        <div className="tool-options" role="group" aria-label="Tool options">
          {!inspector && <ToolOptionFields fields={options} layout="strip" />}
          {tool === "route" && (
            <>
              {draft && (
                <>
                  <span className="route-net" aria-label="Active net">Routing {draft.net} · {layerName(draft.layer)}{draft.viaPending ? " · via next" : ""}</span>
                  <span className="route-net muted" aria-label="Live net length" title="Committed tracks of the net plus the route being drawn">{`net length ${netLengthText(netTrackLength(Object.values(pcb.tracks), draft.net), draftLength(draft, live))}`}</span>
                  <button type="button" title="Place a via here and continue on the next copper layer (L)" onClick={() => changeLayer(order[(order.findIndex((o) => sameLayer(o, layer)) + 1) % order.length])}>
                    Via + switch layer
                  </button>
                  <button type="button" {...gate(draft.steps.length ? null : "No fixed step to remove yet: click to fix a step first", "Remove the last fixed step (Backspace)")} onClick={() => dispatch({ type: "back" })}>
                    Undo step
                  </button>
                  <button type="button" title="Discard this route (Esc)" onClick={reset}>
                    Cancel
                  </button>
                </>
              )}
              <button
                type="button"
                onClick={finishRoute}
                {...gate(!draft ? "No route started: click a pad or track end first" : !draft.steps.length ? "The route has no fixed step yet: click to fix one" : null, "Commit the route as one undo step (Enter)")}
              >
                Finish route ({draft?.steps.length ?? 0} steps)
              </button>
              <button
                type="button"
                onClick={() => edit && net && void edit.execute(ripUpAndReroute(net))}
                {...gate(
                  !net ? "Pick a net in the Net field first" : !Object.values(pcb.tracks).some((t) => t.net === net) ? `Net ${net} has no tracks to rip up` : null,
                  "Remove this net's tracks and vias and re-route it with the EAK router (one undo step)",
                )}
              >
                Rip up &amp; re-route net
              </button>
              <button
                type="button"
                {...gate(
                  draft ? "Finish or cancel the current route first" : !queue.length ? "No unrouted connection is left" : null,
                  "Start routing the most constrained unrouted connection (power and high-current first, then shortest)",
                )}
                onClick={() => queue[0] && startRoute(queue[0][0], queue[0][1])}
              >
                Route next ({unrouted.length} unrouted)
              </button>
              <button type="button" title="Run DRC: clearance and connectivity" onClick={checkRouting}>
                Check routing
              </button>
            </>
          )}
          {tool === "zone" && (
            <>
              <button type="button" onClick={finishZone} {...gate(cornersReason, "Commit the shape (Enter)")}>
                Finish zone ({corners.length} pts)
              </button>
            </>
          )}
          {tool === "region" && (
            <button type="button" onClick={finishRegion} {...gate(cornersReason, "Commit the shape (Enter)")}>
              Finish keep-out ({corners.length} pts)
            </button>
          )}
          {tool === "cutout" && (
            <button type="button" onClick={finishCutout} {...gate(cornersReason, "Commit the shape (Enter)")}>
              Finish cut-out ({corners.length} pts)
            </button>
          )}
          {tool === "text" && movingText && (
            <span className="selection-bar" role="group" aria-label="Text selection">
              <span className="muted">{`text "${pcb.texts?.[movingText]?.text ?? ""}" picked`}</span>
              <button type="button" title="Turn the picked text 90°" onClick={rotateText}>
                Rotate 90°
              </button>
              <button type="button" title="Put the text down where it is (Esc)" onClick={() => setMovingText(null)}>
                Cancel move
              </button>
            </span>
          )}
          {tool === "outline" && edit && (
            <>
              <button type="button" onClick={finishOutline} {...gate(cornersReason, "Commit the shape (Enter)")}>
                Finish outline ({corners.length} pts)
              </button>
              <OutlinePanel edit={edit} outline={outline} arcs={pcb.board.outline_arcs ?? []} corners={corners} setCorners={setCorners} />
            </>
          )}
          {tool === "select" && selTrack && (
            <span className="selection-bar" role="group" aria-label="Track selection">
              <span className="muted">{`track ${selTrack.net} · ${layerName(selTrack.layer)}`}</span>
              {!inspector && (
                <>
                  <label>
                    Width (mm)
                    <input aria-label="Selected track width" inputMode="decimal" size={6} value={trackWidthText} onChange={(e) => setTrackWidthText(e.target.value)} />
                  </label>
                  <button type="button" {...gate(widthFromMm(trackWidthText) === null ? "Type a positive width in mm first" : null, "Set the track width")} onClick={() => applyTrackEdit({ width: widthFromMm(trackWidthText) ?? undefined })}>
                    Apply width
                  </button>
                  <select aria-label="Selected track layer" value={layerKey(selTrack.layer)} onChange={(e) => { const l = order.find((o) => layerKey(o) === e.target.value); if (l) applyTrackEdit({ layer: l }); }}>
                    {order.map((o) => (
                      <option key={layerKey(o)} value={layerKey(o)}>
                        {layerName(o)}
                      </option>
                    ))}
                  </select>
                </>
              )}
              <button type="button" title="Delete this track (Delete)" onClick={deleteSelection}>
                Delete track
              </button>
            </span>
          )}
          {tool === "select" && (selVia || selZone) && (
            <span className="selection-bar" role="group" aria-label={selVia ? "Via selection" : "Zone selection"}>
              <span className="muted">{selVia ? `via ${selVia.net}` : selZone ? `zone ${selZone.net} · ${layerName(selZone.layer)}` : ""}</span>
              {!inspector && <span className="muted">· position, net and layer are edited in the Properties panel</span>}
              <button type="button" title={`Delete this ${selVia ? "via" : "zone"} (Delete)`} onClick={deleteSelection}>
                {selVia ? "Delete via" : "Delete zone"}
              </button>
            </span>
          )}
          {tool === "select" && (selPad || netSel) && (
            <span className="selection-bar" role="group" aria-label={selPad ? "Pad selection" : "Net selection"}>
              <span className="muted">{[selPad ? `pad ${published.pad}` : "", hiInfo ? netShort(hiInfo) : selPad ? "no net" : `Net ${netSel}`].filter(Boolean).join(" · ")}</span>
            </span>
          )}
          {footprintTool && sel.length > 0 && (
            <span className="selection-bar" role="group" aria-label="Footprint selection">
              <span className="muted">
                {one ? `${one.refdes} · ${one.side}${lockedCount ? " · locked" : ""}` : `${fps(sel.length)}${lockedCount ? ` (${lockedCount} locked)` : ""}`}
              </span>
              <button type="button" title="Rotate 90° (R)" onClick={actions.rotate}>Rotate</button>
              <button type="button" title="Flip to the other board side (F)" onClick={actions.flip}>Flip</button>
              {sel.length >= 2 && (
                <>
                  <button type="button" title="Align left edges" onClick={() => actions.align("left")}>Align left</button>
                  <button type="button" title="Align right edges" onClick={() => actions.align("right")}>Align right</button>
                  <button type="button" title="Align top edges" onClick={() => actions.align("top")}>Align top</button>
                  <button type="button" title="Align bottom edges" onClick={() => actions.align("bottom")}>Align bottom</button>
                  <button type="button" title="Put centres on one horizontal line" onClick={() => actions.align("hcenter")}>Center H</button>
                  <button type="button" title="Put centres on one vertical line" onClick={() => actions.align("vcenter")}>Center V</button>
                  <button type="button" {...gate(sel.length < 3 ? "Select 3 or more footprints to distribute" : null, "Equal horizontal spacing")} onClick={() => actions.distribute("x")}>Distribute H</button>
                  <button type="button" {...gate(sel.length < 3 ? "Select 3 or more footprints to distribute" : null, "Equal vertical spacing")} onClick={() => actions.distribute("y")}>Distribute V</button>
                </>
              )}
              <button type="button" {...gate(lockedCount === sel.length ? "Every selected footprint is already locked" : null, "Lock: the footprint cannot be moved")} onClick={() => actions.lock(true)}>Lock</button>
              <button type="button" {...gate(lockedCount === 0 ? "No selected footprint is locked" : null, "Unlock")} onClick={() => actions.lock(false)}>Unlock</button>
            </span>
          )}
          {tool === "select" && cycleText && (
            <span className="muted" data-testid="pick-cycle">
              {cycleText}
            </span>
          )}
          <span className="muted hint">
            {tool === "outline" && "Pick a shape and type exact sizes, or click two opposite corners (3+ points = polygon) then Enter · drag a vertex handle to edit"}
            {tool === "select" && sel.length > 0 && `${fps(sel.length)} selected · drag to move · R rotate · F flip · Esc clear`}
            {tool === "move" && (picked ? "Click the new position" : "Drag a footprint, or click one then its destination")}
            {tool === "route" &&
              (draft
                ? `${feedbackText(live) || "Move to the target"} · click fixes · Enter commits · L layer (via) · / 45°/90° · Backspace undoes a step · Esc cancels`
                : "Click a pad (or track end) to start routing its net; airwires show what is still unrouted")}
            {tool === "select" && selTrack && `track ${selTrack.net} selected · Delete removes it`}
            {tool === "via" && "Click a pad, track end or point"}
            {tool === "delete" && "Click a track, via, footprint, zone, keep-out, cut-out, text or dimension"}
            {tool === "zone" && "Pick layer and net, click two opposite corners (or 3+ points), then Enter"}
            {tool === "region" && "Pick layers and what to keep out, click two opposite corners (or 3+ points), then Enter"}
            {tool === "cutout" && "Click two opposite corners (or 3+ points) inside the board, then Enter"}
            {tool === "text" && (movingText ? "Click where the text goes · Esc keeps it" : "Type the text, then click to place it · click a text to move it")}
            {tool === "dimension" && (corners.length ? "Click the second point" : "Click the first point to measure from")}
          </span>
        </div>
      )}
      <div className="tool-options layer-panel" role="group" aria-label="Layers">
        {edit && (
          <select
            aria-label="Copper layers"
            value={stack.length}
            disabled={edit.busy}
            onChange={(e) => void edit.execute({ type: "SetLayerCount", count: Number(e.target.value), board_thickness: null })}
          >
            {layerCountOptions(stack.length).map((n) => (
              <option key={n} value={n}>
                {n} copper layers
              </option>
            ))}
          </select>
        )}
        <div
          className="layer-tabs"
          role="tablist"
          aria-label="Active copper layer"
          onKeyDown={(e) => {
            if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
            e.preventDefault();
            e.stopPropagation();
            changeLayer(stepLayer(order, layer, e.key === "ArrowRight" ? 1 : -1));
          }}
        >
          {stack.map((s) => {
            const k = layerKey(s.layer);
            const on = k === activeKey;
            const isLocked = locks.has(k);
            const isHidden = !shown(s.layer);
            return (
              <button
                key={k}
                type="button"
                role="tab"
                aria-selected={on}
                tabIndex={on ? 0 : -1}
                data-layer={k}
                data-locked={isLocked ? "true" : undefined}
                data-hidden={isHidden ? "true" : undefined}
                className={`layer-tab${on ? " on" : ""}${isLocked ? " locked" : ""}${isHidden ? " off" : ""}`}
                title={`${layerName(s.layer)}: make it the active layer (+ / - step, Alt+T / Alt+B top / bottom)${isLocked ? " · locked" : ""}${isHidden ? " · hidden" : ""}`}
                onClick={() => changeLayer(s.layer)}
              >
                <span className="swatch" aria-hidden="true" style={{ background: layerColour(s.layer) }} />
                {layerName(s.layer)}
                {s.kind === "plane" ? " ▭" : ""}
                {isLocked && <span className="tab-flag" aria-hidden="true">🔒</span>}
              </button>
            );
          })}
        </div>
        <button
          type="button"
          aria-pressed={lv.flip}
          className={lv.flip ? "on" : ""}
          title="Flip board: view the board from the bottom (mirrored left to right)"
          onClick={() => lv.setFlip(!lv.flip)}
        >
          Flip board
        </button>
        <button
          type="button"
          aria-pressed={lv.outline}
          className={lv.outline ? "on" : ""}
          title="Outline view: draw tracks, pads, vias and zones as outlines"
          onClick={() => lv.setOutline(!lv.outline)}
        >
          Outline view
        </button>
        {edit && !stack.every((s) => s.kind !== "plane" || hasZone(s.layer)) && (
          <button
            type="button"
            onClick={fillPlanes}
            {...gate(
              !outline.length ? "Draw the board outline first" : !net ? "Pick a net in the Net field (Route, Via or Zone tool) first" : null,
              "Add one zone over the board outline on every plane layer that has none, on the chosen net (one undo step)",
            )}
          >
            Fill planes with net
          </button>
        )}
      </div>
      <Canvas
        label="PCB canvas"
        boxed
        bounds={pcbBounds(snapshot)}
        mirror={lv.flip}
        zoomTo={zoomTo && zoomTo.bounds ? { bounds: zoomTo.bounds, n: zoomTo.n } : null}
        tool={!!edit && tool !== "select"}
        onPoint={scene ? canvasPoint : onPoint}
        onHover={(x, y) => followsPointer && setHover(fromView(x, y))}
        fitOnDoubleClick={(x, y, e) => stackAt(e, x, y).length === 0}
        onDrag={edit && (MOVE_TOOLS.includes(tool) || tool === "outline") ? dragHandler : undefined}
        underlay={(vb) => (
          <>
            {outline.length > 0 && edgeShown && <polygon className="board" points={poly(boardShape)} />}
            {cutouts.map((c) => (
              <polygon key={c.id} className="board-cutout" data-cutout-id={c.id} points={poly(c.outline)} />
            ))}
            <GridLayer vb={vb} kind="pcb" cfg={grid} />
          </>
        )}
        overlay={(vb) => <Rulers vb={vb} kind="pcb" cfg={grid} />}
        scene={
          scene
            ? (vb, size) => {
                if (size.width > 0 && vb.w > 0) scaleRef.current = size.width / vb.w;
                return <PcbSceneCanvas scene={scene} overlay={overlay} vb={vb} size={size} onUnavailable={() => setCtxFailed(true)} />;
              }
            : undefined
        }
      >
        {!scene && outline.length > 0 && edgeShown && <polygon className="board-edge" points={poly(boardShape)} />}
        {!scene && <PcbDrawings pcb={pcb} />}
        {edit && tool === "outline" &&
          shownOutline.map((p, i) => {
            const [cx, cy] = toView(p);
            return <circle key={i} className="outline-handle" data-outline-vertex={i} cx={cx} cy={cy} r={0.9}><title>{`vertex ${i + 1}: drag to move`}</title></circle>;
          })}
        {!scene &&
          Object.values(pcb.zones)
          .filter((z) => shown(z.layer))
          .map((z) => {
            // The same rule as the canvas scene: the outline, plus the engine fill, solid on the
            // active layer and hatched on the others.
            const fill = drawnFill(z, { outlineView: lv.outline, fills: zoneFills });
            const off = offLayer(z.layer) ? " off-layer" : "";
            const active = layerKey(z.layer) === activeKey;
            const hatch = `hatch-${layerKey(z.layer)}`;
            return [
              <polygon
                key={z.id}
                data-zone-id={z.id}
                className={`zone ${layerKey(z.layer)}${fill ? " has-fill" : ""}${highlighted.has(z.id) ? " finding-hit" : ""}${netHit(z.net)}${off}`}
                style={{ stroke: layerColour(z.layer), strokeOpacity: active ? undefined : INACTIVE_ALPHA }}
                points={poly(z.outline)}
              >
                <title>{`zone ${z.net} (${layerName(z.layer)})`}</title>
              </polygon>,
              !off && <polygon key={`${z.id}-hit`} className="hit" data-zone-id={z.id} points={poly(z.outline)} />,
              fill && !active && (
                <pattern key={`${z.id}-hatch`} id={`${hatch}-${z.id}`} patternUnits="userSpaceOnUse" width={1.5} height={1.5} patternTransform={`rotate(${hatchAngle(order.findIndex((l) => layerKey(l) === layerKey(z.layer)))})`}>
                  <line x1={0} y1={0.75} x2={1.5} y2={0.75} style={{ stroke: layerColour(z.layer), strokeWidth: 0.08 }} />
                </pattern>
              ),
              fill && (
                <path
                  key={`${z.id}-fill`}
                  className={`zone-fill${off}`}
                  data-zone-id={z.id}
                  data-zone-fill={z.id}
                  fillRule="evenodd"
                  style={active ? { fill: layerColour(z.layer) } : { fill: `url("#${hatch}-${z.id}")`, fillOpacity: INACTIVE_ALPHA }}
                  d={pourPath(pourOf(fill))}
                />
              ),
            ];
          })}
        {!scene &&
          copperDrawOrder(order, activeKey).map((k) => (
            <Fragment key={k}>
              {k === activeKey && viaEls(false)}
              {trackEls(k)}
              {footprintEls(k)}
              {farPadEls(k)}
            </Fragment>
          ))}
        {!scene && multiPadEls()}
        {!scene && viaEls(true)}
        {[...fixedSegs.map((g) => ({ ...g, cls: "fixed" })), ...liveSegs.map((g) => ({ ...g, cls: "proposal" })), ...shovedSegs.map((g) => ({ ...g, cls: "shoved" }))].map((g, i) => {
          const [x1, y1] = toView(g.a);
          const [x2, y2] = toView(g.b);
          return (
            <line
              key={i}
              className={`track ${layerKey(g.layer)} preview ${g.cls}`}
              data-route-preview={g.cls}
              style={{ stroke: layerColour(g.layer) }}
              x1={x1}
              y1={y1}
              x2={x2}
              y2={y2}
              strokeWidth={mm(g.width)}
            />
          );
        })}
        {routeVias.map((v, i) => (
          <circle key={`rv${i}`} className="via preview" cx={toView(v.position)[0]} cy={toView(v.position)[1]} r={mm(v.diameter) / 2} />
        ))}
        {live && !live.reached && hoverSnap && (
          <line className="route-blocked" x1={toView(live.end)[0]} y1={toView(live.end)[1]} x2={toView(hoverSnap)[0]} y2={toView(hoverSnap)[1]}>
            <title>{feedbackText(live)}</title>
          </line>
        )}
        {!scene &&
          lv.airwires &&
          (airwires ?? []).map(([n, a, b], i) => {
            const [x1, y1] = toView(a);
            const [x2, y2] = toView(b);
            return (
              <line key={i} className={n === routeNet || n === hiNet ? "airwire active" : "airwire"} x1={x1} y1={y1} x2={x2} y2={y2}>
                <title>{`unrouted: ${n}`}</title>
              </line>
            );
          })}
        {focus?.location && (
          <circle className="finding-marker" cx={toView(focus.location)[0]} cy={toView(focus.location)[1]} r={1.6} />
        )}
        {corners.length > 0 && <polyline className="outline-draft" points={poly([...corners, ...(hoverSnap ? [hoverSnap] : [])])} />}
        {draft && <circle className="anchor" cx={toView(draft.anchor)[0]} cy={toView(draft.anchor)[1]} r={0.5} />}
        {drag?.mode === "marquee" && (
          <rect
            className="marquee"
            x={Math.min(toView(drag.from)[0], toView(drag.to)[0])}
            y={Math.min(toView(drag.from)[1], toView(drag.to)[1])}
            width={Math.abs(toView(drag.to)[0] - toView(drag.from)[0])}
            height={Math.abs(toView(drag.to)[1] - toView(drag.from)[1])}
          />
        )}
      </Canvas>
      {outline.length === 0 && tool !== "outline" && (
        <div className="pcb-empty" role="note" aria-label="No board outline">
          <strong>No board outline yet</strong>
          <p className="muted">
            The board edge defines the fabrication area, routing limits and copper zones.
            {Object.keys(pcb.footprints).length > 0 ? " Footprints are placed; the view is framed on them until an outline exists." : " Draw the outline first, then place footprints inside it."}
          </p>
          {edit ? (
            <button type="button" className="primary" onClick={() => choose("outline")}>Draw board outline</button>
          ) : (
            <span className="muted">This view is read-only: open the PCB in an editor to draw the outline.</span>
          )}
        </div>
      )}
    </section>
  );
}

/** Schema v4 drawing objects in the SVG renderer (ADR-0042): keep-out / constraint regions,
 *  cut-out edges, PCB text and dimensions. Decoration only; they are edited through commands. */
function PcbDrawings({ pcb }: { pcb: Snapshot["project"]["pcb"] }) {
  const cls = (layer: string) => `pcb-drawing ${layer}`;
  return (
    <g className="pcb-drawings">
      {Object.values(pcb.regions ?? {}).map((r) => (
        <polygon key={r.id} className={`pcb-region${(r.forbid ?? []).length ? " keepout" : ""}`} data-region-id={r.id} points={poly(r.outline)}>
          <title>{`${r.name || ((r.forbid ?? []).length ? "keep-out" : "constraint region")}${(r.forbid ?? []).length ? `: no ${(r.forbid ?? []).join(", ")}` : ""}`}</title>
        </polygon>
      ))}
      {Object.values(pcb.cutouts ?? {}).map((c) => (
        <polygon key={c.id} className="board-edge cutout-edge" points={poly(c.outline)} />
      ))}
      {Object.values(pcb.texts ?? {}).map((t) => {
        const [x, y] = toView(t.position);
        const turn = t.rotation === "R90" ? -90 : t.rotation === "R180" ? 180 : t.rotation === "R270" ? 90 : 0;
        return (
          <text key={t.id} className={cls(t.layer)} data-text-id={t.id} x={x} y={y} fontSize={mm(t.size)} transform={turn ? `rotate(${turn} ${x} ${y})` : undefined}>
            {t.text}
          </text>
        );
      })}
      {Object.values(pcb.dimensions ?? {}).map((d) => {
        const g = dimensionDrawing(d);
        const [lx, ly] = toView(g.labelAt);
        return (
          <g key={d.id} className={cls(d.layer)} data-dimension-id={d.id}>
            {g.lines.map(([a, b], i) => {
              const [x1, y1] = toView(a);
              const [x2, y2] = toView(b);
              return <line key={i} x1={x1} y1={y1} x2={x2} y2={y2} />;
            })}
            <text x={lx} y={ly} fontSize={mm(g.textSize)} transform={g.labelRotation ? `rotate(-90 ${lx} ${ly})` : undefined}>
              {g.label}
            </text>
          </g>
        );
      })}
    </g>
  );
}
