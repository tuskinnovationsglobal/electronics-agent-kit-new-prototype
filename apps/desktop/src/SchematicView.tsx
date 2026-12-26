// Schematic editor: draws the active sheet from the engine snapshot and turns tool
// clicks into typed engine commands (place, wire, label, move, rotate, delete, edit).
// Slice B3 adds the editing set: clipboard across sheets, arrange, array, find/replace, find
// similar, net highlight, the selection filter and a canvas context menu generated from the
// action registry. Every multi-object edit is one Batch: one revision, one undo step.
import { useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import { api } from "./api";
import type { ContextItem } from "./actions/registry";
import type { CanvasTarget } from "./actions/types";
import { tip } from "./design/shortcuts";
import { CanvasContextMenu } from "./shell/CanvasContextMenu";
import { ArrayPanel } from "./tools/schematic/ArrayPanel";
import { clipboard, setClipboard } from "./tools/schematic/clipboard";
import { useSelectFilter } from "./tools/schematic/filter";
import { FindBar } from "./tools/schematic/FindBar";
import { takeFindPick, useFindPickSeq } from "./shell/findResults";
import { netAt, netMembers, netNamed, sheetGroups, type NetHighlight } from "./tools/schematic/nets";
import { asObject, buildPickIndex, itemKey, pickStack, PICK_PX, type PickItem } from "./tools/schematic/pick";
import { LabelItem, SymbolItem, WireItem } from "./tools/schematic/SheetItems";
import { useNetRows } from "./tools/schematic/useNetRows";
import { Canvas, type CanvasPoint, type DragHandler, type DropHandler } from "./Canvas";
import { getDraggedComponent, setDraggedComponent, EAK_COMPONENT_MIME } from "./dragState";
import { isTyping, type EditCtx } from "./EditContext";
import { mmToNm, snapPoint } from "./editing";
import { GridLayer, snapStepNm, useGridConfig } from "./grid";
import type { Command, FlipAxis, Id, Point, Rotation, SheetText, Snapshot, SymbolInstance } from "./types";
import { symbolDrawing, type DrawableSymbol } from "./render/symbolDraw";
import { SymbolSvg } from "./tools/schematic/SymbolSvg";
import { boundsOf, fromView, mm, toView } from "./viewport";
import { isActiveEditor, useDocId, useRegisterTools } from "./shell/viewState";
import { ToolOptionFields } from "./shell/Inspector";
import { NO_SELECTION, ROTATION_CHOICES, useHasInspector, usePublishEditorContext, type EditorOp, type OptionField } from "./shell/inspectorModel";
import { sheetNoConnects, toggleNoConnect } from "./tools/schematic/noConnect";
import * as S from "./tools/schematic/selection";
import { junctionPoints } from "./tools/schematic/junctions";
import { onSegment } from "./tools/schematic/placeTools";
import {
  ENTRY_DIR_LABELS,
  GRAPHIC_TOOLS,
  LABEL_SCOPE,
  WIRE_MODES,
  busAt,
  busEntryWirePoint,
  constrainAxis,
  graphicFrom,
  nextWireMode,
  powerPortCommand,
  wireLegs,
  type GraphicTool,
  type WireMode,
} from "./tools/schematic/placeTools";
import { GraphicShape, SheetGraphics } from "./tools/schematic/SheetGraphics";
import { SheetFrameSvg } from "./tools/schematic/SheetTexts";
import { powerPortProblem, usePowerPorts } from "./settings/powerPorts";
import { reportCanvas } from "./shell/viewState";
import "./tools/schematic/schematic.css";
import { sheetsInOrder } from "./shell/sheets";

interface Props {
  snapshot: Snapshot;
  /** The part selected in the workspace (here, on the PCB, in a list); null = none. */
  selected: Id | null;
  /** A pick here changed the selected part; null = a net, a pin, several objects or nothing. */
  onSelect: (symbolId: Id | null) => void;
  /** A net shown from elsewhere (the PCB, the Nets list), by its engine name. */
  probeNet?: string | null;
  /** The user cleared everything here (empty sheet, Esc): the net shown from elsewhere goes too. */
  onClearNet?: () => void;
  edit?: EditCtx;
  /** Symbols an AI proposal would touch; drawn dashed until the proposal is accepted or rejected. */
  aiPreview?: Id[];
  /** Arms the Place tool with a library part (Parts panel, quick open). */
  armPart?: { id: string; n: number } | null;
  /** Engine sheet id this document shows (from the document tab). */
  sheetId?: Id;
  /** Canvas context menu for a right-click target: the action registry's entries for it (slice B3). */
  contextMenu?: (target: CanvasTarget) => ContextItem[];
}

type Tool =
  | "select"
  | "place"
  | "wire"
  | "connect"
  | "label"
  | "move"
  | "delete"
  | "noconnect"
  | "pinlabel"
  | "bus"
  | "busentry"
  | "power"
  | "netport"
  | "offpage"
  | GraphicTool;
/** The tools with a digit key, 1-9 in this order; the toolbar and the Edit and Place menus arm them too. */
export const TOOLS: [Tool, string][] = [
  ["select", "Select"],
  ["place", "Place"],
  ["wire", "Wire"],
  ["connect", "Connect pins"],
  ["label", "Label"],
  ["move", "Move"],
  ["delete", "Delete"],
  ["noconnect", "No connect"],
  ["pinlabel", "Pin label"],
];
/**
 * Place tools of slice B4, armed from the main toolbar's split buttons and the Place menu (no
 * digit key): bus and bus entry, power ports from the Settings list, the sheet-local net port and
 * the off-page connector, and the sheet graphics and text.
 */
export const PLACE_TOOLS: [Tool, string][] = [
  ["bus", "Bus"],
  ["busentry", "Bus entry"],
  ["power", "Power port"],
  ["netport", "Net port"],
  ["offpage", "Off-page connector"],
  ["line", "Line"],
  ["rect", "Rectangle"],
  ["circle", "Circle"],
  ["text", "Text"],
];
const ALL_TOOLS = [...TOOLS, ...PLACE_TOOLS];
/** Tools that draw a leg from the last clicked point (corner modes, Shift lock). */
const LEG_TOOLS: Tool[] = ["wire", "bus"];
const isGraphicTool = (t: Tool): t is GraphicTool => (GRAPHIC_TOOLS as readonly string[]).includes(t);
/** Tools under which pressing on an object and dragging moves it (instead of panning the view). */
const MOVE_TOOLS: Tool[] = ["select", "place", "move"];
const CAPTURE = mmToNm(1.5);

const hit = (e: { target: EventTarget }, attr: string): string | null =>
  e.target instanceof Element ? (e.target.closest(`[${attr}]`)?.getAttribute(attr) ?? null) : null;

/** The schematic object under the pointer, if any. */
const objectAt = (e: { target: EventTarget }): [S.Kind, Id] | null => {
  const s = hit(e, "data-symbol-id");
  if (s) return ["symbol", s];
  const l = hit(e, "data-label-id");
  if (l) return ["label", l];
  const w = hit(e, "data-wire-id");
  if (w) return ["wire", w];
  const d = hit(e, "data-bus-entry-id") ?? hit(e, "data-bus-id") ?? hit(e, "data-graphic-id");
  return d ? ["drawn", d] : null;
};

/** Bus, bus entry or sheet drawing under the pointer (Delete tool). */
const drawnAt = (e: { target: EventTarget }): Command | null => {
  const be = hit(e, "data-bus-entry-id");
  if (be) return { type: "DeleteBusEntry", entry_id: be };
  const b = hit(e, "data-bus-id");
  if (b) return { type: "DeleteBus", bus_id: b };
  const g = hit(e, "data-graphic-id");
  return g ? { type: "DeleteSheetGraphic", graphic_id: g } : null;
};

const NO_IDS: Id[] = [];
const NO_COMMANDS: Command[] = [];
const NO_TEXTS: SheetText[] = [];
/** Two clicks this close (screen pixels) are on the same spot: the second takes the next thing under it. */
const SAME_SPOT_PX = 4;

type Drag = { mode: "move" | "marquee" | "field"; from: Point; to: Point; additive: boolean; text?: SheetText };

/** The one selected object, if exactly one is selected. */
const single = (s: S.Selection): [S.Kind, Id] | null =>
  S.count(s) !== 1 ? null : s.symbols.length ? ["symbol", s.symbols[0]] : s.wires.length ? ["wire", s.wires[0]] : s.labels.length ? ["label", s.labels[0]] : s.drawn ? ["drawn", s.drawn[0]] : null;

export function SchematicView({ snapshot, selected, onSelect: onSelectProp, probeNet = null, onClearNet, edit, aiPreview = NO_IDS, armPart, sheetId: docSheet, contextMenu }: Props) {
  const { schematic } = snapshot.project;
  const sheets = useMemo(() => sheetsInOrder(schematic), [schematic]);
  const [tool, setTool] = useState<Tool>("select");
  const [partId, setPartId] = useState("");
  const [placeRotation, setPlaceRotation] = useState<Rotation>("R0");
  const [externalDrag, setExternalDrag] = useState<{ componentId: string; name: string; at: Point } | null>(null);
  const [hi, setHi] = useState<NetHighlight | null>(null);
  const [finding, setFinding] = useState(false);
  const findPick = useFindPickSeq();
  const [arraying, setArraying] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; target: CanvasTarget; label: string } | null>(null);
  const filter = useSelectFilter();
  const [labelName, setLabelName] = useState("NET1");
  const [labelKind, setLabelKind] = useState<"net" | "power">("net");
  const [start, setStart] = useState<Point | null>(null);
  const [pin, setPin] = useState<{ symbol: Id; pin: string } | null>(null);
  const [picked, setPicked] = useState<Id | null>(null);
  // The pointer, for Paste; as state (a redraw per move) only while a tool draws something at it.
  const pointer = useRef<Point | null>(null);
  const [hover, setHover] = useState<Point | null>(null);
  const tracksPointer = tool !== "select" && tool !== "move";
  useEffect(() => {
    if (tracksPointer) setHover(pointer.current);
  }, [tracksPointer]);
  // The one pin picked with the Select tool (`sel` is then empty), and the wire, label or pin whose
  // net is highlighted because it was picked.
  const [pinSel, setPinSel] = useState<{ symbol: Id; pin: string } | null>(null);
  const [seed, setSeed] = useState<string | null>(null);
  // Last part reported to the workspace: a different `selected` was picked somewhere else.
  const reported = useRef<Id | null>(selected);
  const onSelect = (id: Id | null) => {
    reported.current = id;
    onSelectProp(id);
  };
  const [selRaw, setSel] = useState<S.Selection>(S.EMPTY);
  const [drag, setDrag] = useState<Drag | null>(null);
  // B4 place tools: leg mode and bend of wires and buses, the Shift axis lock, the bus being drawn,
  // the bus entry direction, the text tool's text and the power-port list entry armed.
  const [wireMode, setWireMode] = useState<WireMode>("90");
  const [bendFlip, setBendFlip] = useState(false);
  const [shiftDown, setShiftDown] = useState(false);
  const [busName, setBusName] = useState("D[0..7]");
  const [busPts, setBusPts] = useState<Point[]>([]);
  const [entryDir, setEntryDir] = useState(0);
  const [gfxText, setGfxText] = useState("Note");
  const [powerIdx, setPowerIdx] = useState(0);
  const ports = usePowerPorts();
  const port = ports[powerIdx];
  const [grid] = useGridConfig("schematic");
  // Grid step in nm; with snap off, points and moves land on whole nanometres.
  const step = mmToNm(grid.spacingMm);
  const GRID = snapStepNm(grid);
  const snapDelta = (from: Point, to: Point): Point => ({
    x: Math.round((to.x - from.x) / GRID) * GRID,
    y: Math.round((to.y - from.y) / GRID) * GRID,
  });

  const ROTATIONS: Rotation[] = ["R0", "R90", "R180", "R270"];
  const nextRotation = (r: Rotation): Rotation => {
    const idx = ROTATIONS.indexOf(r);
    return ROTATIONS[(idx + 1) % ROTATIONS.length];
  };

  // Object selected by the current press, so the click that ends it does not toggle it back.
  const pressed = useRef<string | null>(null);
  // The part of a pressed pin: a click selects the pin, a drag moves the part.
  const pressedPin = useRef<Id | null>(null);
  // Where the last click was and what it took, so a click on the same spot takes the next thing.
  const lastClick = useRef<{ x: number; y: number; key: string } | null>(null);
  // The last press began on an object (Place tool: a click there never places).
  const downOnObject = useRef(false);
  const sheet = sheets.find((s) => s.id === docSheet) ?? sheets[0];
  // A part or net picked elsewhere replaces what was picked here: an old selection never hides it.
  useEffect(() => {
    if (selected === reported.current) return;
    reported.current = selected;
    clearPick();
  }, [selected]);
  const lastProbe = useRef(probeNet);
  useEffect(() => {
    const was = lastProbe.current;
    lastProbe.current = probeNet;
    if (probeNet ? probeNet !== shownNet.current : was && pickedNet && shownNet.current === was) clearPick();
  }, [probeNet]);
  // Find Results (slice E4) and every other cross-probe (F7): an object picked elsewhere on this
  // sheet becomes the selection.
  useEffect(() => {
    if (!sheet) return;
    const h = takeFindPick(sheet.id);
    if (!h) return;
    setTool("select");
    clearPick();
    onSelect(h.kind === "symbol" && !h.pin ? h.id : null);
    if (h.pin) {
      setPinSel({ symbol: h.id, pin: h.pin });
      setSeed(`${h.id}/${h.pin}`);
    } else setSel({ symbols: h.kind === "symbol" ? [h.id] : [], wires: h.kind === "wire" ? [h.id] : [], labels: h.kind === "label" ? [h.id] : [] });
  }, [findPick, sheet?.id]);
  // The canvas selection, or the symbol selected elsewhere (explorer, findings) when it is on this sheet.
  const pruned = useMemo(() => S.prune(selRaw, snapshot), [selRaw, snapshot]);
  const pinned = pinSel && schematic.symbols[pinSel.symbol] ? pinSel : null;
  const elsewhere = !pinned && selected && S.isEmpty(pruned) && schematic.symbols[selected]?.sheet_id === sheet?.id ? selected : null;
  const sel = useMemo(() => (elsewhere ? { ...S.EMPTY, symbols: [elsewhere] } : pruned), [elsewhere, pruned]);
  const symbols = useMemo(() => snapshot.geometry.symbols.filter((s) => s.sheet_id === sheet?.id), [snapshot, sheet?.id]);
  const pins = useMemo(() => symbols.flatMap((s) => s.pins.map((p) => ({ symbol: s.id, number: p.number, at: p.position }))), [symbols]);
  const wires = useMemo(() => Object.values(schematic.wires).filter((w) => w.sheet_id === sheet?.id), [schematic, sheet?.id]);
  const labels = useMemo(() => Object.values(schematic.labels).filter((l) => l.sheet_id === sheet?.id), [schematic, sheet?.id]);
  const junctions = useMemo(() => junctionPoints(wires, pins.map((p) => p.at)), [wires, pins]);
  const pickIndex = useMemo(() => (sheet ? buildPickIndex(snapshot, sheet.id) : null), [snapshot, sheet?.id]);

  // The highlighted net: "Highlight net", else the picked wire's, label's or pin's, else the one
  // shown from elsewhere. Drawn at once from what is connected on this sheet; the engine's netlist
  // then names it and adds the parts of it that only labels join.
  const pickedNet = seed ?? (S.count(sel) === 1 ? (sel.wires[0] ?? sel.labels[0] ?? null) : null);
  const wantsNet = !!(hi || pickedNet || probeNet);
  const netRows = useNetRows(snapshot, wantsNet) ?? null;
  const groups = useMemo(() => (wantsNet && sheet ? sheetGroups(snapshot, sheet.id) : null), [wantsNet, snapshot, sheet?.id]);
  const net = useMemo((): NetHighlight | null => {
    if (!groups) return null;
    if (hi) return hi;
    if (pickedNet) {
      const h = netAt(groups, netRows, pickedNet);
      // A pin with nothing on it has no net to show.
      return h && pickedNet.includes("/") && h.pins.length <= 1 && h.labelNames.length === 0 ? null : h;
    }
    return probeNet && !elsewhere && S.isEmpty(pruned) && !pinned ? netNamed(netRows, probeNet) : null;
  }, [groups, netRows, hi, pickedNet, probeNet, elsewhere, pruned, pinned]);
  const shownNet = useRef<string | null>(null);
  shownNet.current = net?.name ?? null;
  const hiM = useMemo(() => (net && groups ? netMembers(groups, net) : null), [net, groups]);
  /** Nothing picked, nothing highlighted from here. */
  const clearPick = () => {
    setSel(S.EMPTY);
    setPinSel(null);
    setSeed(null);
    setHi(null);
    lastClick.current = null;
  };
  /** Empty click, Esc, Clear net highlight: nothing stays picked or highlighted, in either editor. */
  const clearAll = () => {
    clearPick();
    onSelect(null);
    onClearNet?.();
  };
  /** Replace the selection by one made in bulk (box, Select all, Find): no single pin or net seed. */
  const selectMany = (next: S.Selection) => {
    clearPick();
    setSel(next);
    onClearNet?.();
    onSelect(next.symbols.length === 1 && S.count(next) === 1 ? next.symbols[0] : null);
  };
  const sym = S.count(sel) === 1 ? schematic.symbols[sel.symbols[0]] : undefined;
  const part = edit?.library.find((c) => c.id === partId) ?? edit?.library[0];

  const reset = () => {
    setStart(null);
    setPin(null);
    setPicked(null);
    setBusPts([]);
  };
  const choose = (t: Tool) => {
    reset();
    setExternalDrag(null);
    setTool(t);
  };
  const docId = useDocId();
  useRegisterTools(docId, (t) => {
    // "power:<n>" arms the Power port tool with entry n of the Settings list.
    const m = /^power:(\d+)$/.exec(t);
    if (m) {
      setPowerIdx(Number(m[1]));
      choose("power");
      return true;
    }
    const hit = ALL_TOOLS.find(([id]) => id === t);
    if (hit) choose(hit[0]);
    return !!hit;
  });
  // Shift held: the next wire or bus point keeps to the dominant axis (EasyEDA behaviour).
  useEffect(() => {
    const down = (e: KeyboardEvent) => e.key === "Shift" && setShiftDown(true);
    const up = (e: KeyboardEvent) => e.key === "Shift" && setShiftDown(false);
    const blur = () => setShiftDown(false);
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
      window.removeEventListener("blur", blur);
    };
  }, []);
  // The canvas strip's dX / dY count from the last committed wire or bus point, so they show the
  // leg being drawn (the strip reads view coordinates: millimetres, Y down).
  const legFrom = tool === "bus" ? (busPts[busPts.length - 1] ?? null) : tool === "wire" || isGraphicTool(tool) ? start : null;
  useEffect(() => {
    if (legFrom) reportCanvas(docId, { anchor: { x: mm(legFrom.x), y: -mm(legFrom.y) } });
  }, [docId, legFrom?.x, legFrom?.y]);
  useEffect(() => {
    if (!armPart) return;
    setPartId(armPart.id);
    setStart(null);
    setPin(null);
    setPicked(null);
    setPlaceRotation("R0");
    setTool("place");
  }, [armPart]);

  /** Submit a multi-object edit as one engine command (a `Batch` when there are several). */
  const submit = (commands: Command[], label: string) => {
    const c = S.asBatch(commands, label);
    if (c && edit) void edit.execute(c);
  };
  const objects = (n: number) => `${n} object${n === 1 ? "" : "s"}`;
  /** Bus tool: send the vertices clicked so far as one AddBus. */
  const finishBus = () => {
    const pts = busPts;
    setBusPts([]);
    if (!sheet || !edit || pts.length < 2) return;
    const name = busName.trim();
    if (!name) return edit.notify("Enter a bus name first.");
    void edit.execute({ type: "AddBus", sheet_id: sheet.id, name, points: pts });
  };

  // Selection actions, shared by the keyboard shortcuts and the selection bar buttons. Each is
  // one engine command (a Batch for several objects).
  // Delete policy (one for every entry point: Edit menu, canvas context menu, Del / Backspace,
  // the selection bar, the Delete tool and Cut): a delete runs at once, without a prompt. It is
  // one engine command, so one undo step, and the status line says Ctrl+Z restores it.
  const actions = sheet && {
    rotate: () => submit(S.rotateCommands(snapshot, sheet.id, sel), `Rotate ${objects(sel.symbols.length)}`),
    flip: (axis: FlipAxis) => submit(S.flipCommands(snapshot, sheet.id, sel, axis), `Flip ${objects(sel.symbols.length)}`),
    remove: () => {
      if (S.isEmpty(sel)) return;
      submit(S.deleteCommands(snapshot, sel), `Delete ${objects(S.count(sel))}`);
      edit?.notify(`Deleted ${objects(S.count(sel))}: Ctrl+Z restores it.`);
      setSel(S.EMPTY);
    },
    copy: () => {
      const c = S.copy(snapshot, sel);
      if (c) {
        setClipboard(c);
        edit?.notify(`Copied ${objects(S.count(sel))}.`);
      }
      return c;
    },
    /** Copy, then delete the originals (one command, a Batch for several). */
    cut: () => {
      const c = S.copy(snapshot, sel);
      if (!c) return;
      setClipboard(c);
      edit?.notify(`Cut ${objects(S.count(sel))}.`);
      submit(S.deleteCommands(snapshot, sel), `Cut ${objects(S.count(sel))}`);
      setSel(S.EMPTY);
    },
    /** Pastes the window's clipboard (copied on any sheet) at the pointer: new objects, nets by label name only. */
    paste: () => {
      const c = clipboard();
      if (c) submit(S.pasteCommands(c, sheet.id, S.pasteOffset(c, pointer.current, step)), "Paste");
    },
    /** Copy-and-paste in one step, four grid steps up and right of the original. */
    duplicate: () => {
      const c = S.copy(snapshot, sel);
      if (c) submit(S.pasteCommands(c, sheet.id, S.pasteOffset(c, null, step)), `Duplicate ${objects(S.count(sel))}`);
    },
    selectAll: () => selectMany(S.filtered(S.marquee(snapshot, sheet.id, S.rectOf({ x: -1e15, y: -1e15 }, { x: 1e15, y: 1e15 })), filter)),
    similar: () => {
      const o = single(sel);
      if (!o) return;
      const found = S.filtered(S.similar(snapshot, sheet.id, o[0], o[1]), filter);
      selectMany(found);
      edit?.notify(`Find similar: ${objects(S.count(found))} selected on this sheet.`);
    },
    align: (how: S.Align) => {
      const c = S.alignCommands(snapshot, sheet.id, sel, how);
      if (c.length) submit(c, `Align ${objects(sel.symbols.length)}`);
      else edit?.notify("The selected parts are already aligned.");
    },
    distribute: (axis: "x" | "y") => {
      const c = S.distributeCommands(snapshot, sheet.id, sel, axis);
      if (c.length) submit(c, `Distribute ${objects(sel.symbols.length)}`);
      else edit?.notify("The selected parts are already evenly spaced.");
    },
    array: (cols: number, rows: number, stepXmm: number, stepYmm: number) => {
      const c = S.copy(snapshot, sel);
      if (!c) return;
      setArraying(false);
      submit(S.arrayCommands(c, sheet.id, cols, rows, { x: mmToNm(stepXmm), y: mmToNm(stepYmm) }), `Array ${cols}×${rows}: ${cols * rows - 1} copies`);
    },
    /** The engine places and wires the sheet again from its netlist; connections never change. */
    arrange: () => {
      // LayoutSchematic refuses sheets with buses (ADR-0076); those still get the older tidy.
      const buses = Object.values(schematic.buses ?? {}).some((b) => b.sheet_id === sheet.id);
      submit([{ type: buses ? "TidySheet" : "LayoutSchematic", sheet_id: sheet.id }], "Auto-arrange sheet");
    },
    /** Highlights the net of a wire or label: the engine netlist names it, the sheet's drawing shows it. */
    highlight: (id: string) => {
      const groups = sheetGroups(snapshot, sheet.id);
      const show = (rows: { name: string; pins: string[]; label_names: string[] }[] | null, note: string) => {
        const h = netAt(groups, rows, id);
        if (!h) return edit?.notify("Select a wire or net label to highlight its net.");
        setHi(h);
        const m = netMembers(groups, h);
        edit?.notify(`${h.name ? `Net ${h.name}` : "An unnamed net"} highlighted: ${m.wires.size} wire(s), ${m.pinKeys.size} pin(s), ${m.labels.size} label(s) on this sheet${note}.`);
      };
      api.netlist().then(
        (rows) => show(rows, ""),
        () => show(null, " (engine netlist unavailable: only what is drawn connected here)"),
      );
    },
  };

  // B3: the operations the action registry runs on this editor (menus, palette, canvas context
  // menu). Each state is true or the reason it cannot run; published with the editor context.
  const idle = (): true | string => (edit?.busy ? "Wait for the running command to finish" : true);
  const needSel = (): true | string => (S.isEmpty(sel) ? "Select something first" : idle());
  const needParts = (n: 1 | 2 | 3): true | string => (sel.symbols.length >= n ? idle() : n === 1 ? "Select a part first" : `Select ${n === 2 ? "two" : "three"} or more parts first`);
  const netSeed = pinned ? `${pinned.symbol}/${pinned.pin}` : sel.symbols.length === 0 && S.count(sel) === 1 ? (sel.wires[0] ?? sel.labels[0]) : null;
  // ADR-0045: Group / Ungroup are engine commands, one revision and one undo step each.
  const groupCmd = S.groupCommand(snapshot, sel);
  const ungroupCmds = S.ungroupCommands(snapshot, sel);
  const ops: Record<string, EditorOp> | undefined =
    edit && actions
      ? {
          rotate: { state: needParts(1), run: actions.rotate },
          "flip-h": { state: needParts(1), run: () => actions.flip("horizontal") },
          "flip-v": { state: needParts(1), run: () => actions.flip("vertical") },
          delete: { state: needSel(), run: actions.remove },
          cut: { state: needSel(), run: actions.cut },
          copy: { state: S.isEmpty(sel) ? "Select something first" : true, run: () => void actions.copy() },
          paste: { state: clipboard() ? idle() : "Nothing to paste: copy or cut first", run: actions.paste },
          duplicate: { state: needSel(), run: actions.duplicate },
          "select-all": { state: true, run: actions.selectAll },
          "find-similar": { state: single(sel) ? true : "Select exactly one object first", run: actions.similar },
          find: { state: true, run: () => setFinding(true) },
          "highlight-net": { state: netSeed ? true : "Select one wire or net label first", run: () => netSeed && actions.highlight(netSeed) },
          "clear-highlight": { state: net ? true : "No net is highlighted", run: clearAll },
          "align-left": { state: needParts(2), run: () => actions.align("left") },
          "align-right": { state: needParts(2), run: () => actions.align("right") },
          "align-top": { state: needParts(2), run: () => actions.align("top") },
          "align-bottom": { state: needParts(2), run: () => actions.align("bottom") },
          "align-center-x": { state: needParts(2), run: () => actions.align("center-x") },
          "align-center-y": { state: needParts(2), run: () => actions.align("center-y") },
          "distribute-x": { state: needParts(3), run: () => actions.distribute("x") },
          "distribute-y": { state: needParts(3), run: () => actions.distribute("y") },
          array: { state: needSel(), run: () => setArraying(true) },
          arrange: { state: idle(), run: actions.arrange },
          group: {
            state: typeof groupCmd === "string" ? groupCmd : idle(),
            run: () => {
              if (typeof groupCmd !== "string") submit([groupCmd], `Group ${objects(S.count(sel))}`);
            },
          },
          ungroup: {
            state: ungroupCmds.length ? idle() : "The selection is not part of a group",
            run: () => submit(ungroupCmds, `Ungroup ${ungroupCmds.length} groups`),
          },
        }
      : undefined;

  // Keyboard shortcuts act on the current selection through the same commands. Undo/redo
  // (Ctrl+Z, Ctrl+Shift+Z) are workspace-wide and handled by the workspace.
  const keys = useRef<(e: KeyboardEvent) => void>(() => {});
  keys.current = (e) => {
    if (!edit || !sheet || !actions || isTyping(e.target) || e.altKey || !isActiveEditor(docId)) return;
    const k = e.key.toLowerCase();
    if (e.ctrlKey || e.metaKey) {
      if (k === "g") {
        // Group / Ungroup (ADR-0045) run through the published ops, so they share the menu's state.
        e.preventDefault();
        const o = ops?.[e.shiftKey ? "ungroup" : "group"];
        if (o && o.state === true) o.run();
        else if (o && o.state !== true) edit.notify(o.state);
        return;
      }
      if (e.shiftKey) return;
      if (k === "c") actions.copy();
      else if (k === "x") actions.cut();
      else if (k === "v" && clipboard()) {
        e.preventDefault();
        actions.paste();
      } else if (k === "d") {
        e.preventDefault();
        actions.duplicate();
      } else if (k === "a") {
        e.preventDefault();
        actions.selectAll();
      } else if (k === "f") {
        e.preventDefault();
        setFinding(true);
      }
      return;
    }
    // Wire and bus legs: "/" cycles 90° / 45° / any angle, Space flips the bend; Enter finishes a bus.
    if (LEG_TOOLS.includes(tool) && (e.key === "/" || e.key === " ")) {
      e.preventDefault();
      if (e.key === "/") setWireMode((m) => nextWireMode(m));
      else setBendFlip((f) => !f);
      return;
    }
    if (tool === "bus" && e.key === "Enter") {
      e.preventDefault();
      finishBus();
      return;
    }
    const digit = Number(e.key);
    if (digit >= 1 && digit <= TOOLS.length) choose(TOOLS[digit - 1][0]);
    else if (e.key === "Escape") {
      reset();
      setDrag(null);
      setExternalDrag(null);
      clearAll();
      setMenu(null);
      setArraying(false);
      setTool("select");
    } else if (k === "w") choose("wire");
    else if (k === "r") {
      if (tool === "busentry") setEntryDir((d) => (d + 1) % 4);
      else if (tool === "place" || externalDrag) {
        setPlaceRotation((r) => nextRotation(r));
      } else {
        actions.rotate();
      }
    } else if (k === "x") actions.flip("horizontal");
    else if (k === "y") actions.flip("vertical");
    else if (e.key === "Delete" || e.key === "Backspace") actions.remove();
  };
  useEffect(() => {
    const h = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  // A5: the active tool's options, shown by the right dock's inspector (inline here when no
  // inspector is shown), and the selection the inspector edits.
  const options: OptionField[] = !edit
    ? []
    : tool === "place"
      ? [
          { kind: "select", name: "Part", label: "Part", value: part?.id ?? "", options: edit.library.map((c) => ({ value: c.id, label: `${c.name} (${c.id})` })), onChange: setPartId },
          { kind: "select", name: "Place rotation", label: "Rotation", value: placeRotation, options: ROTATION_CHOICES, onChange: (v) => setPlaceRotation(v as Rotation), title: "Rotation of the next placed part (R)" },
        ]
      : tool === "label" || tool === "pinlabel"
        ? [
            { kind: "text", name: "Net name", label: "Net name", value: labelName, onChange: setLabelName },
            {
              kind: "select",
              name: "Label kind",
              label: "Kind",
              value: labelKind,
              options: [
                { value: "net", label: "net label" },
                { value: "power", label: "power port" },
              ],
              onChange: (v) => setLabelKind(v as "net" | "power"),
            },
          ]
        : LEG_TOOLS.includes(tool)
          ? [
              ...(tool === "bus" ? [{ kind: "text" as const, name: "Bus name", label: "Bus name", value: busName, onChange: setBusName, placeholder: "D[0..7] or {SDA,SCL}", title: "Members: D[0..7] gives D0..D7; {SDA,SCL} lists them" }] : []),
              { kind: "select", name: "Wire corners", label: "Corners", value: wireMode, options: WIRE_MODES.map((m) => ({ value: m.id, label: m.label })), onChange: (v) => setWireMode(v as WireMode), title: "Corner mode of the next leg (/ cycles it)" },
              {
                kind: "select",
                name: "Wire bend",
                label: "Bend",
                value: bendFlip ? "flip" : "first",
                options: wireMode === "45" ? [{ value: "first", label: "diagonal first" }, { value: "flip", label: "straight first" }] : [{ value: "first", label: "horizontal first" }, { value: "flip", label: "vertical first" }],
                onChange: (v) => setBendFlip(v === "flip"),
                title: "Which leg comes first (Space flips it); Shift keeps the point on one axis",
              },
              ...(tool === "wire" ? [{ kind: "unavailable" as const, name: "Wire style", label: "Width, colour, line style", reason: "Not available yet: wires have one fixed style" }] : []),
            ]
          : tool === "busentry"
            ? [{ kind: "select", name: "Entry direction", label: "Direction", value: String(entryDir), options: ENTRY_DIR_LABELS.map((l, i) => ({ value: String(i), label: l })), onChange: (v) => setEntryDir(Number(v)), title: "Where the member wire leaves the bus (R turns it)" }]
            : tool === "power"
              ? [
                  {
                    kind: "select",
                    name: "Power port",
                    label: "Port",
                    value: String(powerIdx),
                    options: ports.map((p, i) => ({ value: String(i), label: `${p.name || "(unnamed)"} (${p.style})` })),
                    onChange: (v) => setPowerIdx(Number(v)),
                    title: "Entries of Settings › Power ports",
                  },
                ]
              : tool === "netport" || tool === "offpage"
                ? [{ kind: "text", name: "Net name", label: "Net name", value: labelName, onChange: setLabelName }]
                : tool === "text"
                  ? [{ kind: "text", name: "Text", label: "Text", value: gfxText, onChange: setGfxText }]
                  : [];
  usePublishEditorContext(docId, {
    editor: "schematic",
    tool,
    toolLabel: ALL_TOOLS.find(([t]) => t === tool)?.[1] ?? tool,
    options,
    selection: { ...NO_SELECTION, symbols: sel.symbols, wires: sel.wires, labels: sel.labels },
    sheetId: sheet?.id ?? null,
    pin: pinned ? { symbolId: pinned.symbol, pin: pinned.pin } : null,
    net,
    ops,
  });
  const inspector = useHasInspector();
  // Texts as the engine lays them out for this sheet and its exported page (ADR-0084).
  const texts = snapshot.geometry.texts ?? NO_TEXTS;
  const labelText = useMemo(() => new Map(texts.filter((t) => t.field === null).map((t) => [t.object, t] as const)), [texts]);
  const fieldTexts = useMemo(() => {
    const m = new Map<Id, SheetText[]>();
    for (const t of texts) if (t.field !== null) m.set(t.object, [...(m.get(t.object) ?? []), t]);
    return m;
  }, [texts]);
  const pinAt = useMemo(() => new Map(symbols.flatMap((s) => s.pins.map((p) => [`${s.id}/${p.number}`, p.position] as const))), [symbols]);
  /** Junction dots on the highlighted net: those on one of its wires. */
  const hiJunctions = useMemo(() => {
    const on = hiM ? wires.filter((w) => hiM.wires.has(w.id)) : [];
    return new Set(junctions.filter((p) => on.some((w) => onSegment(p, w.a, w.b))));
  }, [hiM, wires, junctions]);
  if (!sheet) return <p className="empty">This project has no schematic sheet.</p>;

  const frame = snapshot.geometry.frames?.find((f) => f.sheet_id === sheet.id);
  const bounds = boundsOf([
    [0, 0],
    [mm(sheet.width), -mm(sheet.height)],
  ])!;

  // Select tool: a click selects exactly the thing under the pointer (Shift adds, Ctrl/Cmd toggles):
  // a pin, wire, label or power port (its whole net lights up), else the part around it. Another
  // click on the same spot takes the next thing there (tools/schematic/pick.ts); a click on the empty
  // sheet clears. Pressing on an object and dragging moves the selection (one Batch, wires
  // rubber-banded) under the Select, Place and Move tools; pressing an unselected object first
  // makes it the selection, so only that object moves. A drag on empty sheet draws a marquee
  // (Select tool; Shift/Ctrl add) or pans (other tools). Middle-button drag always pans.
  // The selection filter (right dock > Filter): a kind switched off is not picked by a click, a
  // box, Select all or Find similar; the press then acts as on the empty sheet.
  const pickAt = (e: { target: EventTarget }): [S.Kind, Id] | null => {
    const o = objectAt(e);
    return o && S.allows(filter, o[0]) ? o : null;
  };
  /** Everything pickable under the pointer, best first; the drawn element decides only when geometry finds nothing. */
  const stackAt = (at: CanvasPoint | null, e: { target: EventTarget }): PickItem[] => {
    const all = at && pickIndex ? pickStack(pickIndex, at.x, at.y, PICK_PX / at.pxPerMm).filter((i) => S.allows(filter, asObject(i)[0])) : [];
    if (all.length) return all;
    const o = pickAt(e);
    return o ? [{ kind: o[0], id: o[1] }] : [];
  };
  /** Shift and Ctrl clicks collect whole objects: a pin stands for its part. */
  const wholeObjects = (stack: PickItem[]): PickItem[] => {
    const seen = new Set<Id>();
    return stack.flatMap((i): PickItem[] => {
      const [kind, id] = asObject(i);
      return seen.has(id) ? [] : (seen.add(id), [{ kind, id }]);
    });
  };
  const isPicked = (i: PickItem) => (i.kind === "pin" ? pinned?.symbol === i.symbol && pinned.pin === i.pin : S.has(sel, i.kind, i.id));
  const sameSpot = (e: { clientX: number; clientY: number }) => !!lastClick.current && Math.hypot(e.clientX - lastClick.current.x, e.clientY - lastClick.current.y) <= SAME_SPOT_PX;
  const take = (i: PickItem, mode: S.PickMode) => {
    setHi(null);
    if (i.kind === "pin") {
      setSel(S.EMPTY);
      setPinSel({ symbol: i.symbol, pin: i.pin });
      setSeed(itemKey(i));
      return onSelect(null);
    }
    setPinSel(null);
    setSeed(mode === "replace" && (i.kind === "wire" || i.kind === "label") ? i.id : null);
    const next = S.pickGrouped(snapshot, sel, i.kind, i.id, mode);
    setSel(next);
    if (i.kind === "symbol" && S.has(next, "symbol", i.id)) onSelect(i.id);
    else if (mode !== "add") onSelect(null);
  };
  /** The movable text of a placed part (designator, value, …) under the pointer. */
  const fieldAt = (e: { target: EventTarget }): SheetText | null => {
    const field = hit(e, "data-field");
    const id = hit(e, "data-symbol-id");
    return texts.find((t) => t.field !== null && t.field === field && t.object === id) ?? null;
  };
  const selectClick = (at: CanvasPoint, e: React.PointerEvent) => {
    const justPicked = pressed.current;
    pressed.current = null;
    pressedPin.current = null;
    const mode = S.pickMode(e);
    const stack = mode === "replace" ? stackAt(at, e) : wholeObjects(stackAt(at, e));
    if (!stack.length) {
      if (mode === "replace") clearAll();
      return;
    }
    const last = mode === "replace" && sameSpot(e) ? stack.findIndex((i) => itemKey(i) === lastClick.current?.key && isPicked(i)) : -1;
    const i = justPicked !== null ? stack.find((x) => itemKey(x) === justPicked) : stack[(last + 1) % stack.length];
    if (!i) return;
    lastClick.current = mode === "replace" ? { x: e.clientX, y: e.clientY, key: itemKey(i) } : null;
    if (justPicked === null) take(i, mode);
  };
  const dragHandler: DragHandler = {
    start: (x, y, e, pxPerMm) => {
      if (!edit) return false;
      const at = fromView(x, y);
      pressed.current = null;
      pressedPin.current = null;
      if (tool === "select") {
        const mode = S.pickMode(e);
        const found = stackAt({ x, y, pxPerMm }, e);
        const stack = mode === "replace" ? found : wholeObjects(found);
        // The thing a click here took last stays the one a drag moves.
        const o = (sameSpot(e) && stack.find((i) => itemKey(i) === lastClick.current?.key && isPicked(i))) || stack[0];
        downOnObject.current = !!o;
        const additive = mode !== "replace";
        if (!o) setDrag({ mode: "marquee", from: at, to: at, additive });
        else {
          if (o.kind === "pin") pressedPin.current = o.symbol;
          else if (!isPicked(o)) {
            pressed.current = itemKey(o);
            take(o, additive ? "add" : "replace");
          }
          // While a command runs a click still selects; only the move has to wait for it.
          const text = o.kind === "symbol" ? fieldAt(e) : null;
          if (!edit.busy) setDrag(text ? { mode: "field", from: at, to: at, additive: false, text } : { mode: "move", from: at, to: at, additive });
        }
        return true;
      }
      if (edit.busy) return false;
      const under = pickAt(e);
      // Buses and drawings are picked by the Select tool only: other tools work over them.
      const o = under && under[0] === "drawn" ? null : under;
      downOnObject.current = !!o;
      if (!o) return false;
      if (!S.has(sel, o[0], o[1])) {
        pressed.current = o[1];
        take({ kind: o[0], id: o[1] }, S.pickMode(e) === "replace" ? "replace" : "add");
      }
      setDrag({ mode: "move", from: at, to: at, additive: S.pickMode(e) !== "replace" });
      return true;
    },
    move: (x, y) => {
      // Dragging a pin moves its part.
      const owner = pressedPin.current;
      pressedPin.current = null;
      if (owner && !S.has(sel, "symbol", owner)) take({ kind: "symbol", id: owner }, "replace");
      setDrag((d) => d && { ...d, to: fromView(x, y) });
    },
    end: (x, y) => {
      const d = drag;
      setDrag(null);
      if (!d) return;
      const to = fromView(x, y);
      if (d.mode === "marquee") {
        const found = S.withGroups(snapshot, S.filtered(S.marquee(snapshot, sheet.id, S.rectOf(d.from, to)), filter));
        selectMany(d.additive ? S.union(sel, found) : found);
        return;
      }
      if (d.mode === "field") {
        const { text } = d;
        const owner = text && schematic.symbols[text.object];
        const c = text?.field && owner ? S.moveFieldCommand(owner, { field: text.field, middle: text.middle, upright: text.upright }, snapDelta(d.from, to)) : null;
        if (c) submit([c], "Move text");
        return;
      }
      submit(S.moveCommands(snapshot, sheet.id, sel, snapDelta(d.from, to)), `Move ${objects(S.count(sel))}`);
    },
    cancel: () => {
      pressedPin.current = null;
      setDrag(null);
    },
  };
  // Live preview of a move: the commands the drop would submit, drawn over the sheet.
  const movePreview = drag?.mode === "move" ? S.moveCommands(snapshot, sheet.id, sel, snapDelta(drag.from, drag.to)) : NO_COMMANDS;
  const dragDelta = drag?.mode === "move" ? snapDelta(drag.from, drag.to) : null;
  const moving = new Set(movePreview.flatMap((c) => (c.type === "MoveWire" || c.type === "DeleteWire" ? [c.wire_id] : [])));
  const shiftOf = (d: Point): string => `translate(${mm(d.x)} ${-mm(d.y)})`;
  const fieldDrag = drag?.mode === "field" && drag.text ? { id: drag.text.object, field: drag.text.field, by: shiftOf(snapDelta(drag.from, drag.to)) } : null;
  /** Preview shift of a bus, bus entry or sheet drawing that moves with the drag. */
  const drawnShift = (id: Id): string | undefined => {
    for (const c of movePreview) {
      if (c.type === "MoveBus" && c.bus_id === id && dragDelta) return shiftOf(dragDelta);
      if (c.type === "MoveSheetGraphic" && c.graphic_id === id) return shiftOf(c.by);
      const e = c.type === "MoveBusEntry" && c.entry_id === id ? schematic.bus_entries?.[id] : undefined;
      if (e && c.type === "MoveBusEntry") return shiftOf({ x: c.bus_point.x - e.bus_point.x, y: c.bus_point.y - e.bus_point.y });
    }
    return undefined;
  };
  const labelShift = (id: Id): string | undefined => {
    const c = movePreview.find((m) => m.type === "MoveNetLabel" && m.label_id === id);
    if (!c || c.type !== "MoveNetLabel") return undefined;
    const l = schematic.labels[id];
    return `translate(${mm(c.position.x - l.position.x)} ${-mm(c.position.y - l.position.y)})`;
  };

  // B3: right-click opens the canvas context menu the action registry generates for what was hit.
  // An unselected object becomes the selection first (a selected one keeps the whole selection).
  const onContext = (e: ReactMouseEvent<SVGSVGElement>, at: CanvasPoint | null) => {
    e.preventDefault();
    if (!edit || !contextMenu) return;
    const stack = wholeObjects(stackAt(at, e));
    const item = stack.find(isPicked) ?? stack[0];
    const o = item ? asObject(item) : null;
    if (item && !isPicked(item)) take(item, "replace");
    const label = !o ? `Sheet ${sheet.name}` : o[0] === "symbol" ? `Part ${schematic.symbols[o[1]]?.refdes ?? ""}`.trim() : o[0] === "label" ? `Net label ${schematic.labels[o[1]]?.name ?? ""}`.trim() : o[0] === "wire" ? "Wire" : schematic.buses?.[o[1]] ? `Bus ${schematic.buses[o[1]].name}` : schematic.bus_entries?.[o[1]] ? "Bus entry" : "Drawing";
    setMenu({ x: e.clientX, y: e.clientY, target: o ? o[0] : "sheet", label });
  };

  const dropTarget: DropHandler = {
    onDragEnter: (x, y, e) => {
      e.preventDefault();
      const dragged = getDraggedComponent();
      let compId = dragged?.id;
      let compName = dragged?.name ?? "";
      if (!compId) {
        try {
          const json = e.dataTransfer.getData(EAK_COMPONENT_MIME);
          if (json) {
            const parsed = JSON.parse(json);
            compId = parsed.id;
            compName = parsed.name ?? parsed.id;
          }
        } catch {}
      }
      if (!compId) {
        compId = e.dataTransfer.getData("text/plain");
        if (compId) compName = compId;
      }
      if (!compId) return;
      const pt = fromView(x, y);
      const snap = snapPoint(pt, GRID, pins.map((p) => p.at), 0);
      setExternalDrag({ componentId: compId, name: compName, at: snap.point });
    },
    onDragOver: (x, y, e) => {
      e.preventDefault();
      const dragged = getDraggedComponent();
      let compId = dragged?.id;
      let compName = dragged?.name ?? "";
      if (!compId) {
        try {
          const json = e.dataTransfer.getData(EAK_COMPONENT_MIME);
          if (json) {
            const parsed = JSON.parse(json);
            compId = parsed.id;
            compName = parsed.name ?? parsed.id;
          }
        } catch {}
      }
      if (!compId) {
        compId = e.dataTransfer.getData("text/plain");
        if (compId) compName = compId;
      }
      if (!compId) return;
      const pt = fromView(x, y);
      const snap = snapPoint(pt, GRID, pins.map((p) => p.at), 0);
      setExternalDrag({ componentId: compId, name: compName, at: snap.point });
    },
    onDragLeave: () => {
      setExternalDrag(null);
    },
    onDrop: (x, y, e) => {
      e.preventDefault();
      const dragged = getDraggedComponent();
      let compId = dragged?.id;
      if (!compId) {
        try {
          const json = e.dataTransfer.getData(EAK_COMPONENT_MIME);
          if (json) {
            const parsed = JSON.parse(json);
            compId = parsed.id;
          }
        } catch {}
      }
      if (!compId) {
        compId = e.dataTransfer.getData("text/plain");
      }
      setExternalDrag(null);
      setDraggedComponent(null);
      if (!compId || !sheet || !edit || edit.busy) return;
      const pt = fromView(x, y);
      const snap = snapPoint(pt, GRID, pins.map((p) => p.at), 0);
      void edit.execute({
        type: "PlaceSymbol",
        sheet_id: sheet.id,
        component_id: compId,
        position: snap.point,
        rotation: placeRotation,
        refdes: null,
        value: null,
      });
      // The engine's result (accepted with its revision, or the rejection) is the notice.
    },
  };

  /** Shift lock: the next leg keeps to the dominant axis from its start. */
  const legEnd = (from: Point, p: Point): Point => (shiftDown ? constrainAxis(from, p) : p);
  /** The grid point under view (x, y); buses and bus entries do not capture pins. */
  const gridAt = (x: number, y: number): Point => snapPoint(fromView(x, y), GRID, [], 0).point;
  const onPoint = (x: number, y: number, e: React.PointerEvent, pxPerMm: number) => {
    if (!edit) return;
    if (tool === "select") return selectClick({ x, y, pxPerMm }, e);
    if (edit.busy) return;
    const snap = snapPoint(
      fromView(x, y),
      GRID,
      pins.map((p) => p.at),
      CAPTURE,
    );
    const pinHit = snap.hit === null ? null : pins[snap.hit];
    const symId = hit(e, "data-symbol-id");
    const wireId = hit(e, "data-wire-id");
    const labelId = hit(e, "data-label-id");
    switch (tool) {
      case "place": {
        // A click on an existing symbol selects it (drag start); it never places on top. Decided
        // by what the press hit and by geometry (the target can be the ghost, not the body).
        const pressedObject = downOnObject.current;
        downOnObject.current = false;
        const at = fromView(x, y);
        if (pressedObject || symId || symbols.some((s) => Math.abs(at.x - s.position.x) <= s.half_w && Math.abs(at.y - s.position.y) <= s.half_h)) return;
        if (!part) return edit.notify("No library part available.");
        void edit.execute({
          type: "PlaceSymbol",
          sheet_id: sheet.id,
          component_id: part.id,
          position: snap.point,
          rotation: placeRotation,
          refdes: null,
          value: null,
        });
        return;
      }
      case "wire": {
        if (!start) return setStart(snap.point);
        const end = legEnd(start, snap.point);
        const legs = wireLegs(start, end, wireMode, bendFlip);
        setStart(end);
        // An L-shaped wire is two legs sent as ONE Batch: one revision, one undo, all-or-nothing.
        submit(legs.map(([a, b]) => ({ type: "AddWire" as const, sheet_id: sheet.id, a, b })), "Wire");
        return;
      }
      case "bus": {
        const p = gridAt(x, y);
        const last = busPts[busPts.length - 1];
        if (!last) return setBusPts([p]);
        const end = legEnd(last, p);
        // Clicking the last vertex again finishes the bus.
        if (end.x === last.x && end.y === last.y) return finishBus();
        setBusPts([...busPts, ...wireLegs(last, end, wireMode, bendFlip).map(([, b]) => b)]);
        return;
      }
      case "busentry": {
        const p = gridAt(x, y);
        const bus = busAt(snapshot, sheet.id, p);
        if (!bus) return edit.notify("Click on a bus: a bus entry starts on a bus (draw one with the Bus tool).");
        void edit.execute({ type: "AddBusEntry", bus_id: bus, bus_point: p, wire_point: busEntryWirePoint(p, entryDir) });
        return;
      }
      case "power": {
        if (!port) return edit.notify("The power-port list is empty: add entries in Settings › Power ports.");
        const bad = powerPortProblem(port);
        if (bad) return edit.notify(`${bad} for this power port (Settings › Power ports).`);
        void edit.execute(powerPortCommand(sheet.id, port, snap.point));
        return;
      }
      case "netport":
      case "offpage": {
        const name = labelName.trim();
        if (!name) return edit.notify("Enter a net name first.");
        void edit.execute({ type: "AddNetLabel", sheet_id: sheet.id, name, position: snap.point, kind: "net", scope: LABEL_SCOPE[tool] });
        return;
      }
      case "line":
      case "rect":
      case "circle":
      case "text": {
        if (tool !== "text" && !start) return setStart(snap.point);
        const g = graphicFrom(tool, start ?? snap.point, snap.point, gfxText);
        setStart(null);
        if (!g) return edit.notify(tool === "text" ? "Enter the text first." : "Click a second, different point.");
        void edit.execute({ type: "AddSheetGraphic", sheet_id: sheet.id, graphic: g });
        return;
      }
      case "connect": {
        if (!pinHit) return edit.notify("Click a pin.");
        if (!pin) return setPin({ symbol: pinHit.symbol, pin: pinHit.number });
        const a = pin;
        setPin(null);
        void edit.execute({
          type: "ConnectPins",
          a_symbol: a.symbol,
          a_pin: a.pin,
          b_symbol: pinHit.symbol,
          b_pin: pinHit.number,
        });
        return;
      }
      case "label": {
        const name = labelName.trim();
        if (!name) return edit.notify("Enter a net name first.");
        void edit.execute({
          type: "AddNetLabel",
          sheet_id: sheet.id,
          name,
          position: snap.point,
          kind: labelKind,
        });
        return;
      }
      case "move": {
        if (!picked) {
          if (symId) {
            setPicked(symId);
            onSelect(symId);
          }
          return;
        }
        const id = picked;
        setPicked(null);
        // Attached wire ends and pin labels follow (rubber-band), as a drag does: one Batch.
        const from = snapshot.project.schematic.symbols[id]?.position;
        if (from) submit(S.moveCommands(snapshot, sheet.id, { ...S.EMPTY, symbols: [id] }, { x: snap.point.x - from.x, y: snap.point.y - from.y }), `Move ${objects(1)}`);
        return;
      }
      case "noconnect": {
        if (!pinHit) return edit.notify("Click a pin to mark it as intentionally unconnected.");
        void edit.execute(toggleNoConnect(snapshot, pinHit.symbol, pinHit.number));
        return;
      }
      case "pinlabel": {
        if (!pinHit) return edit.notify("Click a pin to label its net.");
        const name = labelName.trim();
        if (!name) return edit.notify("Enter a net name first.");
        void edit.execute({ type: "LabelPin", symbol_id: pinHit.symbol, pin: pinHit.number, name, kind: labelKind });
        return;
      }
      case "delete": {
        // The delete policy of the selection actions: at once, one undo step, no prompt.
        const c: Command | null = symId
          ? { type: "DeleteSymbol", symbol_id: symId }
          : labelId
            ? { type: "DeleteNetLabel", label_id: labelId }
            : wireId
              ? { type: "DeleteWire", wire_id: wireId }
              : drawnAt(e);
        if (!c) return;
        void edit.execute(c);
        edit.notify(`Deleted ${objects(1)}: Ctrl+Z restores it.`);
        return;
      }
    }
  };

  // Live previews of the B4 tools at the snapped pointer: the wire or bus legs (in the corner mode,
  // with the Shift lock), the shape a graphic tool will draw, and where a bus entry would go.
  const gridOnly = tool === "bus" || tool === "busentry";
  const hoverSnap = hover ? snapPoint(hover, GRID, gridOnly ? [] : pins.map((p) => p.at), gridOnly ? 0 : CAPTURE).point : null;
  const legStart = tool === "wire" ? start : tool === "bus" ? (busPts[busPts.length - 1] ?? null) : null;
  const legTarget = hoverSnap && legStart ? legEnd(legStart, hoverSnap) : hoverSnap;
  const preview = legStart && legTarget ? wireLegs(legStart, legTarget, wireMode, bendFlip) : [];
  const gfxPreview = hoverSnap && isGraphicTool(tool) && tool !== "text" && start ? graphicFrom(tool, start, hoverSnap) : null;
  const entryPreview = hoverSnap && tool === "busentry" ? { a: hoverSnap, b: busEntryWirePoint(hoverSnap, entryDir), onBus: !!busAt(snapshot, sheet.id, hoverSnap) } : null;
  // Crosshair guides through the snapped pointer while a place tool is armed.
  const guide = edit && tool !== "select" && tool !== "move" ? legTarget : null;
  // The options strip floats over the foot of the canvas while a tool is armed or something is
  // selected, so neither ever resizes the canvas.
  const showOptions = !!edit && (tool !== "select" || !S.isEmpty(sel) || !!externalDrag);

  return (
    <section className="view" aria-label="Schematic view" data-tool={tool} data-wire-mode={wireMode}>
      {edit && finding && (
        <FindBar
          snapshot={snapshot}
          sheetId={sheet.id}
          busy={edit.busy}
          onSelect={(hits) => {
            setTool("select");
            selectMany(S.filtered({ symbols: hits.filter((h) => h.kind === "symbol").map((h) => h.id), wires: [], labels: hits.filter((h) => h.kind === "label").map((h) => h.id) }, filter));
          }}
          onReplace={submit}
          onClose={() => setFinding(false)}
        />
      )}
      {edit && arraying && actions && (
        <ArrayPanel stepMm={Math.round(8 * grid.spacingMm * 1000) / 1000} busy={edit.busy} onCreate={actions.array} onClose={() => setArraying(false)} />
      )}
      {edit && showOptions && (
        <div className="tool-options" role="group" aria-label="Tool options">
          {!inspector && <ToolOptionFields fields={options} layout="strip" />}
          {sym && !inspector && <SymbolFields key={`${sym.id}|${sym.refdes}|${sym.value}`} sym={sym} edit={edit} />}
          {actions && !S.isEmpty(sel) && (
            <span className="selection-bar" role="group" aria-label="Selection">
              <button type="button" title="Rotate 90° (R)" disabled={!sel.symbols.length} onClick={actions.rotate}>
                Rotate
              </button>
              <button type="button" title="Flip left/right (X)" disabled={!sel.symbols.length} onClick={() => actions.flip("horizontal")}>
                Flip H
              </button>
              <button type="button" title="Flip top/bottom (Y)" disabled={!sel.symbols.length} onClick={() => actions.flip("vertical")}>
                Flip V
              </button>
              <button type="button" title={tip("Duplicate", "Mod+D")} onClick={actions.duplicate}>
                Duplicate
              </button>
              <button type="button" title="Delete (Del)" onClick={actions.remove}>
                Delete
              </button>
            </span>
          )}
          <span className="muted hint">
            {tool === "select" && pinned && "pin selected · Esc clear"}
            {tool === "select" && !S.isEmpty(sel) && `${objects(S.count(sel))} selected · drag to move · R rotate · X/Y flip · Del delete · Esc clear`}
            {tool === "place" && `Click sheet to place · R rotate (${placeRotation}) · Esc cancel`}
            {externalDrag && `Drop component to place · R rotate (${placeRotation})`}
            {tool === "wire" && (start ? "Click to end the wire segment · Esc stops" : "Click a start point (pins snap)")}
            {tool === "connect" && (pin ? "Click the second pin" : "Click the first pin")}
            {tool === "label" && "Click to drop the label"}
            {tool === "move" && (picked ? "Click the new position" : "Drag a part, or click a symbol then its destination")}
            {tool === "delete" && "Click a symbol, wire or label"}
            {tool === "noconnect" && "Click a pin to mark it intentionally unconnected (clears the ERC \"unconnected pin\" error); click a marked pin to remove its marker"}
            {tool === "pinlabel" && "Click a pin to put the net label on it"}
            {LEG_TOOLS.includes(tool) &&
              `${tool === "bus" ? (busPts.length ? "Click the next vertex · click the last one again or Enter finishes" : "Click the bus start") : ""} · / corners (${WIRE_MODES.find((m) => m.id === wireMode)?.label}) · Space flips the bend · Shift locks the axis · Esc stops`}
            {tool === "busentry" && `Click on a bus to add an entry (${ENTRY_DIR_LABELS[entryDir]}; R turns it); draw the member wire from its free end and name it`}
            {tool === "power" && (port ? `Click to place power port ${port.name} · the list is in Settings › Power ports` : "The power-port list is empty: add entries in Settings › Power ports")}
            {tool === "netport" && "Click to drop a sheet-local net port (joins this sheet only)"}
            {tool === "offpage" && "Click to drop an off-page connector (joins every sheet)"}
            {(tool === "line" || tool === "rect" || tool === "circle") && (start ? "Click the second point" : `Click the first point of the ${tool === "rect" ? "rectangle" : tool === "circle" ? "circle (its centre)" : "line"}`)}
            {tool === "text" && "Click to put the text on the sheet"}
          </span>
        </div>
      )}
      <Canvas
        label="Schematic canvas"
        bounds={bounds}
        tool={!!edit && tool !== "select"}
        onPoint={edit ? onPoint : undefined}
        onHover={(x, y) => {
          pointer.current = fromView(x, y);
          if (tracksPointer) setHover(pointer.current);
        }}
        onDrag={edit && MOVE_TOOLS.includes(tool) ? dragHandler : undefined}
        onDropTarget={dropTarget}
        onContextMenu={edit ? onContext : undefined}
        // A quick second click on an object steps through what is under it; it must not move the view.
        fitOnDoubleClick={(at) => !pickIndex || pickStack(pickIndex, at.x, at.y, PICK_PX / at.pxPerMm).length === 0}
        underlay={(vb) => (
          <>
            <rect className="sheet" x={0} y={-mm(sheet.height)} width={mm(sheet.width)} height={mm(sheet.height)} />
            <GridLayer vb={vb} kind="schematic" cfg={grid} />
            {frame && <SheetFrameSvg frame={frame} />}
          </>
        )}
      >
        {/* Without an edit context (a read-only view) there are no pointer tools: the click itself selects. */}
        <g
          className={hiM && hiM.wires.size + hiM.labels.size + hiM.pinKeys.size > 0 ? "sheet-objects net-active" : "sheet-objects"}
          onClick={(e) => {
            const id = edit ? null : hit(e, "data-symbol-id");
            if (id) onSelect(id);
          }}
        >
        <SheetGraphics snapshot={snapshot} sheetId={sheet.id} selected={sel.drawn} shift={drawnShift} />
        {guide && (
          <g className="guides" data-guide="crosshair" pointerEvents="none">
            <line x1={0} y1={toView(guide)[1]} x2={mm(sheet.width)} y2={toView(guide)[1]} />
            <line x1={toView(guide)[0]} y1={-mm(sheet.height)} x2={toView(guide)[0]} y2={0} />
          </g>
        )}
        {wires.map((w) => (
          <WireItem key={w.id} w={w} selected={S.has(sel, "wire", w.id)} hi={!!hiM?.wires.has(w.id)} moving={moving.has(w.id)} />
        ))}
        {junctions.map((p) => {
          const [cx, cy] = toView(p);
          return <circle key={`j${p.x},${p.y}`} className={hiJunctions.has(p) ? "junction net-hi" : "junction"} cx={cx} cy={cy} r={0.45} />;
        })}
        {preview.map(([a, b], i) => {
          const [x1, y1] = toView(a);
          const [x2, y2] = toView(b);
          return <line key={i} className={`${tool === "bus" ? "bus" : "wire"} preview`} x1={x1} y1={y1} x2={x2} y2={y2} />;
        })}
        {busPts.length > 1 && <polyline className="bus preview" points={busPts.map((p) => toView(p).join(",")).join(" ")} />}
        {gfxPreview && (
          <g className="sheet-graphic preview" pointerEvents="none">
            <GraphicShape g={gfxPreview} />
          </g>
        )}
        {entryPreview && (
          <line
            className={`bus-entry preview${entryPreview.onBus ? "" : " off"}`}
            x1={toView(entryPreview.a)[0]}
            y1={toView(entryPreview.a)[1]}
            x2={toView(entryPreview.b)[0]}
            y2={toView(entryPreview.b)[1]}
          />
        )}
        {movePreview.flatMap((c, i) => {
          if (c.type !== "MoveWire" && c.type !== "AddWire") return [];
          const [x1, y1] = toView(c.a);
          const [x2, y2] = toView(c.b);
          return [<line key={`mv-${i}`} className="wire preview" x1={x1} y1={y1} x2={x2} y2={y2} />];
        })}
        {symbols.map((s) => {
          const inst = schematic.symbols[s.id];
          const picked = S.has(sel, "symbol", s.id);
          return (
            <SymbolItem
              key={s.id}
              s={s}
              inst={inst}
              def={inst ? libSymbol(snapshot, inst.component_id) : undefined}
              selected={picked}
              aiPreview={aiPreview.includes(s.id)}
              hiPins={hiM ? s.pins.filter((p) => hiM.pinKeys.has(`${s.id}/${p.number}`)).map((p) => p.number).join("\n") : ""}
              activePin={pin?.symbol === s.id ? pin.pin : pinned?.symbol === s.id ? pinned.pin : null}
              texts={snapshot.geometry.texts ? (fieldTexts.get(s.id) ?? NO_TEXTS) : undefined}
              shift={dragDelta && picked ? shiftOf(dragDelta) : undefined}
              fieldShift={fieldDrag?.id === s.id ? fieldDrag : undefined}
            />
          );
        })}
        {labels.map((l) => (
          <LabelItem key={l.id} l={l} text={labelText.get(l.id)} selected={S.has(sel, "label", l.id)} hi={!!hiM?.labels.has(l.id)} shift={labelShift(l.id)} />
        ))}
        {sheetNoConnects(snapshot, sheet.id).map((n) => {
          const at = pinAt.get(`${n.symbol_id}/${n.pin}`);
          if (!at) return null;
          const [x, y] = toView(at);
          return (
            <path key={n.id} className="no-connect" d={`M${x - 1} ${y - 1}L${x + 1} ${y + 1}M${x - 1} ${y + 1}L${x + 1} ${y - 1}`} />
          );
        })}
        {tool === "place" && hover && part && (
          <PlaceGhost
            snapshot={snapshot}
            componentId={part.id}
            name={part.name}
            at={snapPoint(hover, GRID, [], 0).point}
            rotation={placeRotation}
          />
        )}
        {externalDrag && (
          <PlaceGhost
            snapshot={snapshot}
            componentId={externalDrag.componentId}
            name={externalDrag.name}
            at={externalDrag.at}
            rotation={placeRotation}
          />
        )}
        {drag?.mode === "marquee" && <Marquee from={drag.from} to={drag.to} />}
        {start && <circle className="anchor" cx={toView(start)[0]} cy={toView(start)[1]} r={0.6} />}
        </g>
      </Canvas>
      {menu && contextMenu && <CanvasContextMenu key={`${menu.x},${menu.y},${menu.target}`} x={menu.x} y={menu.y} label={menu.label} items={contextMenu(menu.target)} onClose={() => setMenu(null)} />}
    </section>
  );
}

/** Value / reference editors for the selected symbol; each commit is one engine command. */
function SymbolFields({ sym, edit }: { sym: SymbolInstance; edit: EditCtx }) {
  const [value, setValue] = useState(sym.value);
  const [refdes, setRefdes] = useState(sym.refdes);
  return (
    <>
      <label>
        Ref
        <input
          aria-label="Reference"
          size={5}
          value={refdes}
          onChange={(e) => setRefdes(e.target.value)}
          onBlur={() => refdes !== sym.refdes && refdes.trim() && void edit.execute({ type: "SetRefdes", symbol_id: sym.id, refdes: refdes.trim() })}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        />
      </label>
      <label>
        Value
        <input
          aria-label="Value"
          size={8}
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onBlur={() => value !== sym.value && void edit.execute({ type: "SetSymbolValue", symbol_id: sym.id, value })}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        />
      </label>
    </>
  );
}

/**
 * Where the Place tool will drop the part: its symbol drawing at the snapped cursor, turned by
 * the place rotation exactly as the engine will place it, inside a dashed outline of its body
 * (when the definition or an existing instance gives the size), and a crosshair on the origin.
 */
function PlaceGhost({
  snapshot,
  componentId,
  name,
  at,
  rotation = "R0",
}: {
  snapshot: Snapshot;
  componentId: string;
  name: string;
  at: Point;
  rotation?: Rotation;
}) {
  const def = libSymbol(snapshot, componentId);
  const twin = Object.values(snapshot.project.schematic.symbols).find(
    (s) => s.component_id === componentId && (s.rotation === "R0" || s.rotation === "R180"),
  );
  const geom = twin && snapshot.geometry.symbols.find((g) => g.id === twin.id);
  const w0 = def?.body_half_w ?? geom?.half_w ?? 2_000_000;
  const h0 = def?.body_half_h ?? geom?.half_h ?? 1_500_000;
  const turned = rotation === "R90" || rotation === "R270";
  const [hw, hh] = turned ? [h0, w0] : [w0, h0];
  const [x, y] = toView(at);
  const full = def ? symbolDrawing(def, { position: at, rotation }, { half_w: hw, half_h: hh, pins: [] }) : null;
  // Without v3 graphics the dashed outline already is the body.
  const drawing = full && !def?.graphics?.length ? { ...full, body: [] } : full;

  return (
    <g className="place-ghost" data-place-ghost={componentId} style={{ pointerEvents: "none" }}>
      <rect
        x={x - mm(hw)}
        y={y - mm(hh)}
        width={2 * mm(hw)}
        height={2 * mm(hh)}
        fill="var(--accent)"
        fillOpacity={0.15}
        stroke="var(--accent)"
        strokeDasharray="2 2"
        strokeWidth={0.3}
      />
      <path d={`M${x - 1.27} ${y}H${x + 1.27}M${x} ${y - 1.27}V${y + 1.27}`} stroke="var(--accent)" strokeWidth={0.4} />
      {drawing && (
        <g className="ghost-symbol">
          <SymbolSvg drawing={drawing} />
        </g>
      )}
      <text x={x} y={y - mm(hh) - 1} textAnchor="middle" fontSize={1.8} fill="currentColor" fontWeight="bold">
        {name} {rotation !== "R0" ? `(${rotation})` : ""}
      </text>
    </g>
  );
}

/** A part's symbol definition in the project library (built-ins are copied in when placed). */
function libSymbol(snapshot: Snapshot, componentId: string): DrawableSymbol | undefined {
  return snapshot.project.library?.[componentId]?.symbol;
}

/** Marquee rectangle while dragging a selection box. */
function Marquee({ from, to }: { from: Point; to: Point }) {
  const [x1, y1] = toView(from);
  const [x2, y2] = toView(to);
  return <rect className="marquee" x={Math.min(x1, x2)} y={Math.min(y1, y2)} width={Math.abs(x2 - x1)} height={Math.abs(y2 - y1)} />;
}
