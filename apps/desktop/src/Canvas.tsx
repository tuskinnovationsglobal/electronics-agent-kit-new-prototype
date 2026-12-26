// SVG canvas with wheel zoom (about the cursor) and drag pan. When `onPoint` is given a
// click (pointer released without dragging) reports the view-space point under it, and
// `onHover` tracks the cursor so editors can draw rubber-band previews.
import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type DragEvent as ReactDragEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { clientToView, fit, pan, visibleViewBox, zoomAt, type Bounds, type Size, type ViewBox } from "./viewport";
import { loadViewport, reportCanvas, saveViewport, useDocId, useRegisterCanvas } from "./shell/viewState";

interface Props {
  label: string;
  bounds: Bounds;
  children: ReactNode;
  /** `pxPerMm` is the scale on screen, so an editor can keep its pick tolerance in pixels. */
  onPoint?: (x: number, y: number, e: ReactPointerEvent<SVGSVGElement>, pxPerMm: number) => void;
  onHover?: (x: number, y: number) => void;
  /** Pointer cursor while an editing tool is active. */
  tool?: boolean;
  /** Zoom to these view-space bounds whenever `n` changes (finding navigation). */
  zoomTo?: { bounds: Bounds; n: number } | null;
  /**
   * Object drag (move, marquee). `start` is asked on a primary-button press; returning true
   * captures the gesture instead of panning. `move` and `end` follow only once the pointer has
   * moved past the click slop; a press released in place is still a click (`onPoint`).
   */
  onDrag?: DragHandler;
  /** Handling for external drag-and-drop onto the canvas (e.g. library component drop). */
  onDropTarget?: DropHandler;
  /** Drawn under the design (the grid), given the current view box. */
  underlay?: (vb: ViewBox) => ReactNode;
  /** Drawn over the design (rulers), given the current view box. */
  overlay?: (vb: ViewBox) => ReactNode;
  /**
   * Scene renderer layer (the Canvas2D PCB). When given, the design is painted by it between the
   * underlay and a transparent interactive SVG that keeps pan, zoom and the pointer contract;
   * `children` then hold only the live tool previews. Given the visible view box and pane size.
   */
  scene?: (vb: ViewBox, size: Size) => ReactNode;
  /**
   * Mirror the view left to right (the PCB's flip-board view). Everything drawn is mirrored on
   * screen; pointer positions are mapped back, so tools keep working in design coordinates.
   */
  mirror?: boolean;
  /**
   * Put the SVG in the same sized box (`.canvas-stack`) as the scene renderer uses, without the
   * scene. The PCB view needs it: as the view's grid item with an explicit row, the bare SVG's
   * `height: 100%` resolved against the whole view in WebKitGTK (399 px in a 257 px row), so its
   * lower part ran under the canvas strip and bottom panel (F6 `f6-canvas-fits`); the box, as in
   * the Canvas2D renderer, takes the row's height. The schematic keeps the bare SVG.
   */
  boxed?: boolean;
  /** Whether a double-click at this view point fits the drawing (default: always, outside tools). */
  fitOnDoubleClick?: (x: number, y: number, e: ReactMouseEvent<SVGSVGElement>, pxPerMm: number) => boolean;
  /** Right-click on the canvas (the editor opens its context menu; slice B3). */
  onContextMenu?: (e: ReactMouseEvent<SVGSVGElement>, at: CanvasPoint | null) => void;
}

/** A view-space point with the scale on screen (pixels per view millimetre). */
export interface CanvasPoint {
  x: number;
  y: number;
  pxPerMm: number;
}

export interface DragHandler {
  start: (x: number, y: number, e: ReactPointerEvent<SVGSVGElement>, pxPerMm: number) => boolean;
  move: (x: number, y: number) => void;
  end: (x: number, y: number, e: ReactPointerEvent<SVGSVGElement>) => void;
  cancel: () => void;
}

export interface DropHandler {
  onDragEnter?: (x: number, y: number, e: ReactDragEvent<SVGSVGElement>) => void;
  onDragOver?: (x: number, y: number, e: ReactDragEvent<SVGSVGElement>) => void;
  onDragLeave?: (e: ReactDragEvent<SVGSVGElement>) => void;
  onDrop?: (x: number, y: number, e: ReactDragEvent<SVGSVGElement>) => void;
}

const CLICK_SLOP_PX = 4;

interface PointerSample {
  clientX: number;
  clientY: number;
  buttons: number;
}

export function Canvas({ label, bounds, children, onPoint, onHover, tool, zoomTo, onDrag, onDropTarget, underlay, overlay, scene, onContextMenu, fitOnDoubleClick, mirror = false, boxed = false }: Props) {
  const mirrorRef = useRef(mirror);
  mirrorRef.current = mirror;
  /** Pane x of a client x: measured from the right edge while the view is mirrored. */
  const paneX = (clientX: number, r: DOMRect) => (mirrorRef.current ? r.right - clientX : clientX - r.left);
  const ref = useRef<SVGSVGElement>(null);
  const docId = useDocId();
  // A restored viewport (this tab's last zoom/pan, kept across tab closes and sessions) wins over fit.
  const restored = useRef<ViewBox | null>(docId ? loadViewport(docId) : null);
  const [vb, setVb] = useState<ViewBox>(() => restored.current ?? fit(bounds));
  const vbRef = useRef(vb);
  vbRef.current = vb;
  const drag = useRef<{ x: number; y: number } | null>(null);
  const down = useRef<{ x: number; y: number; moved: boolean; captured: boolean; middle: boolean } | null>(null);
  const key = `${bounds.minX},${bounds.minY},${bounds.maxX},${bounds.maxY}`;

  // Re-fit only when the drawing extents change, not on every re-render.
  useEffect(() => {
    if (restored.current) {
      restored.current = null; // first run after mount: keep the restored viewport
      return;
    }
    setVb(fit(bounds));
  }, [key]);
  useEffect(() => {
    if (docId) saveViewport(docId, vb);
  }, [docId, vb]);
  useRegisterCanvas(docId, {
    zoomBy: (f) => setVb((v) => zoomAt(v, f, v.x + v.w / 2, v.y + v.h / 2)),
    fit: () => setVb(fit(bounds)),
    zoomTo: (b) => setVb(fit(b, 0.4)),
  });
  useEffect(() => {
    if (zoomTo) setVb(fit(zoomTo.bounds, 0.4));
  }, [zoomTo?.n]);

  // Pane size in pixels, so the grid/rulers can cover the whole pane (not just the view box).
  const [size, setSize] = useState<Size>({ width: 0, height: 0 });
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      setSize((s) => (s.width === r.width && s.height === r.height ? s : { width: r.width, height: r.height }));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const visible = visibleViewBox(vb, size);
  // Scale for the canvas strip (A3): screen px per view mm of what the pane shows.
  useEffect(() => {
    if (size.width > 0 && visible.w > 0) reportCanvas(docId, { pxPerMm: size.width / visible.w });
  }, [docId, size.width, visible.w]);
  // A closed canvas leaves no stale pointer or anchor behind.
  useEffect(() => () => reportCanvas(docId, { at: null, anchor: null }), [docId]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    // Native listener: React's wheel handler is passive and cannot stop page scroll.
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) return;
      setVb((v) => {
        const [cx, cy] = clientToView(v, r, paneX(e.clientX, r), e.clientY - r.top);
        return zoomAt(v, e.deltaY > 0 ? 1.15 : 1 / 1.15, cx, cy);
      });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const toView = (e: { clientX?: number; clientY?: number }): [number, number] | null => {
    const el = ref.current;
    if (!el) return null;
    const r = el.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) return null;
    const cx = typeof e.clientX === "number" && !Number.isNaN(e.clientX) ? e.clientX : r.left + r.width / 2;
    const cy = typeof e.clientY === "number" && !Number.isNaN(e.clientY) ? e.clientY : r.top + r.height / 2;
    return clientToView(vbRef.current, r, paneX(cx, r), cy - r.top);
  };

  const pxPerMm = (): number => {
    const r = ref.current?.getBoundingClientRect();
    return r && r.width > 0 && r.height > 0 ? Math.min(r.width / vbRef.current.w, r.height / vbRef.current.h) : 1;
  };
  const pointAt = (e: { clientX: number; clientY: number }): CanvasPoint | null => {
    const p = toView(e);
    return p && { x: p[0], y: p[1], pxPerMm: pxPerMm() };
  };

  // Pointer moves: the first move of a frame is handled at once (no added latency); further
  // moves before the next frame are folded into one, handled in requestAnimationFrame, because
  // they cannot change what is drawn. Pointer-up flushes the pending move first, so a drag
  // always ends exactly where the pointer was released (PERFORMANCE_LEDGER.md L4).
  const handleMove = (m: PointerSample) => {
    const p = toView(m);
    if (p && onHover) onHover(p[0], p[1]);
    if (p) reportCanvas(docId, { at: { x: p[0], y: p[1] } });
    const d = drag.current;
    const el = ref.current;
    if (!d || !el || m.buttons === 0) return;
    const g = down.current;
    if (g && Math.hypot(m.clientX - g.x, m.clientY - g.y) > CLICK_SLOP_PX) g.moved = true;
    if (g?.captured) {
      if (g.moved && p) onDrag?.move(p[0], p[1]);
      return;
    }
    // Middle-button drag always pans; a left drag pans only when no tool or drag claimed it.
    if (tool && !g?.moved && !g?.middle) return;
    const r = el.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) return;
    setVb((v) => pan(v, r, (mirror ? -1 : 1) * (m.clientX - d.x), m.clientY - d.y));
    drag.current = { x: m.clientX, y: m.clientY };
  };
  const moveRef = useRef(handleMove);
  moveRef.current = handleMove;
  const frame = useRef<{ id: number; next: PointerSample | null } | null>(null);
  const flushMove = () => {
    const f = frame.current;
    if (!f) return;
    cancelAnimationFrame(f.id);
    frame.current = null;
    if (f.next) moveRef.current(f.next);
  };
  useEffect(
    () => () => {
      if (frame.current) cancelAnimationFrame(frame.current.id);
      frame.current = null;
    },
    [],
  );

  const flipStyle = mirror ? { transform: "scaleX(-1)" } : undefined;
  const svg = (
    <svg
      ref={ref}
      style={scene ? undefined : flipStyle}
      data-mirror={mirror ? "true" : undefined}
      className={`${tool ? "canvas tool" : "canvas"}${scene || boxed ? " canvas-top" : ""}`}
      role="img"
      aria-label={label}
      viewBox={`${vb.x} ${vb.y} ${vb.w} ${vb.h}`}
      preserveAspectRatio="xMidYMid meet"
      onPointerDown={(e) => {
        flushMove(); // a new gesture starts with its first move handled immediately
        drag.current = { x: e.clientX, y: e.clientY };
        const p = e.button === 0 && onDrag ? toView(e) : null;
        const captured = !!p && !!onDrag?.start(p[0], p[1], e, pxPerMm());
        down.current = { x: e.clientX, y: e.clientY, moved: false, captured, middle: e.button === 1 };
        // A primary press sets the dX / dY origin of the canvas strip.
        const a = e.button === 0 ? (p ?? toView(e)) : null;
        if (a) reportCanvas(docId, { anchor: { x: a[0], y: a[1] }, at: { x: a[0], y: a[1] } });
      }}
      onPointerMove={(e) => {
        const m: PointerSample = { clientX: e.clientX, clientY: e.clientY, buttons: e.buttons };
        if (frame.current) {
          frame.current.next = m;
          return;
        }
        handleMove(m);
        const slot: { id: number; next: PointerSample | null } = { id: 0, next: null };
        slot.id = requestAnimationFrame(() => {
          if (frame.current !== slot) return;
          frame.current = null;
          if (slot.next) moveRef.current(slot.next);
        });
        frame.current = slot;
      }}
      onPointerUp={(e) => {
        flushMove();
        const g = down.current;
        drag.current = null;
        down.current = null;
        if (g?.captured && g.moved) {
          const p = toView(e);
          if (p) onDrag?.end(p[0], p[1], e);
          else onDrag?.cancel();
          return;
        }
        if (g?.captured) onDrag?.cancel();
        if (!g || g.moved || !onPoint || e.button !== 0) return;
        const p = toView(e);
        if (p) onPoint(p[0], p[1], e, pxPerMm());
      }}
      onPointerLeave={() => {
        reportCanvas(docId, { at: null });
        if (frame.current) cancelAnimationFrame(frame.current.id);
        frame.current = null;
        if (down.current?.captured) onDrag?.cancel();
        drag.current = null;
        down.current = null;
      }}
      onMouseDown={(e) => {
        // Middle button: no browser auto-scroll, the drag pans the view instead.
        if (e.button === 1) e.preventDefault();
      }}
      onDoubleClick={(e) => {
        const p = fitOnDoubleClick ? toView(e) : null;
        if (!tool && !(p && fitOnDoubleClick && !fitOnDoubleClick(p[0], p[1], e, pxPerMm()))) setVb(fit(bounds));
      }}
      onContextMenu={onContextMenu && ((e) => onContextMenu(e, pointAt(e)))}
      onDragEnter={(e) => {
        const p = toView(e);
        if (p) onDropTarget?.onDragEnter?.(p[0], p[1], e);
      }}
      onDragOver={(e) => {
        e.preventDefault();
        if (e.dataTransfer) {
          e.dataTransfer.dropEffect = "copy";
        }
        const p = toView(e);
        if (p) onDropTarget?.onDragOver?.(p[0], p[1], e);
      }}
      onDragLeave={(e) => {
        onDropTarget?.onDragLeave?.(e);
      }}
      onDrop={(e) => {
        e.preventDefault();
        const p = toView(e);
        if (p) onDropTarget?.onDrop?.(p[0], p[1], e);
      }}
    >
      {!scene && underlay?.(visible)}
      {children}
      {overlay?.(visible)}
    </svg>
  );
  if (!scene) return boxed ? <div className="canvas-stack">{svg}</div> : svg;
  return (
    <div className="canvas-stack" style={flipStyle}>
      <svg className="canvas-under" aria-hidden="true" viewBox={`${vb.x} ${vb.y} ${vb.w} ${vb.h}`} preserveAspectRatio="xMidYMid meet">
        {underlay?.(visible)}
      </svg>
      {scene(visible, size)}
      {svg}
    </div>
  );
}
