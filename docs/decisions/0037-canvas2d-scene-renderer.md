# ADR-0037: Canvas2D scene renderer for the PCB editor

Status: accepted (2026-11-23), Phase 1 slice A4; architecture decision AD-4 of the Phase 1 plan.

## Context
The PCB view drew every footprint, pad, track, via and zone as SVG nodes. Large boards in SVG are
the main frontend performance risk (archived `EDA_DESKTOP_TARGET_ARCHITECTURE.md` §5: target
2,000 footprints and 20,000 segments). Hit-testing relied on the DOM (`closest("[data-…-id]")`),
so it could not be shared with a non-DOM backend, a future object tree or a property panel.
The reference organisation (`github.com/easyeda`) ships a Canvas2D/WebGPU editor; its open
`easyeda-viewer` separates parsing, a format-neutral model, a render output contract and the UI.

## Options considered
1. Keep SVG and optimise it (fewer nodes, CSS containment). This does not remove the per-node
   cost or the DOM-bound picking.
2. Adopt LeaferJS (the viewer's scene library). The viewer itself switches off Leafer's
   hit-testing and does its own picking, so Leafer adds a dependency without adding editing value.
3. **Our own Canvas2D renderer behind a `SceneRenderer` interface**, built to the viewer's render
   contract, re-implemented (no code taken).
4. WebGL/WebGPU now. This is premature: Canvas2D first; the interface leaves room for another backend.

## Decision
Option 3, in `apps/desktop/src/render/`:
* **Render output contract** (`types.ts`): a flat render-object table. Each object has a `key`,
  the IR `ref` it stands for, `layerKey`, `bbox`, a precise `hit(x, y, tol)`, `pathPts`
  (path-hugging outline), `selPoly` (selection box), `pickLayers` (through-hole objects list every
  layer they span), its owning footprint and draw ops. A layer stack orders and dims layers.
* **PCB draw order** (`pcbScene.ts`), back to front:
  - the inactive copper layers from the bottom of the board up, each at 35 % opacity
    (`INACTIVE_ALPHA`), then blind and buried vias that do not reach the active layer;
  - the active copper layer, opaque (zone, copper, net names, pad numbers, silk);
  - multi-layer (through-hole pads, vias that reach the active layer);
  - outline, ratsnest, drill holes.

  (Amended 2026-12-26. The first version kept a fixed order, bottom to top, and only changed the
  opacity, so an active bottom or inner layer stayed buried under the top copper.) Tracks, SMD pads
  and zones use their layer's colour from the Layers panel; through-hole pads and vias are on every
  layer and use one multi-layer colour. Net names and pad numbers are drawn for the active layer
  only (and pad numbers of through-hole pads), because they are painted over the composite.
* **Constant-pixel annotations:** pad numbers and net names are drawn at a fixed pixel size,
  only where they fit the pad or the track run.
* **Canvas2D backend** (`canvas2d.ts`):
  - the cached layers are composited, each with its opacity, into one offscreen surface (the
    composite). Translucent layers go through a scratch surface, so the opacity applies to the
    layer as a whole. (Amended 2026-11-23 by the A4 performance follow-up. The first version
    kept one surface per layer, and a pan then cost several full-canvas copies per layer.)
  - a pan shifts the composite once and redraws only the exposed strips. A pan that is not a
    whole number of device pixels is snapped to one: the frame is drawn up to half a device
    pixel from the exact view, under the interactive SVG;
  - an edit diffs each layer by object signature and redraws only the old and new boxes of the
    changed objects;
  - while a zoom moves, the composite is shown scaled (blurred when zooming in, with empty
    margins when zooming out). It is redrawn once the scale has been still for 120 ms, or at
    once when the scale is outside 0.75-1.6 times the drawn one. A resize, a layer-stack change
    or more than 64 changed objects redraws fully;
  - level of detail: an annotation layer is skipped where none of its labels fits, and objects
    under half a CSS pixel both ways are not drawn;
  - the composite and scratch surfaces must fit a memory budget (96 MiB); otherwise every layer
    is drawn directly;
  - segments of one style share one path;
  - selection, highlights and drag previews are an uncached overlay drawn from the table's
    outlines.
* **Picking** (`pick.ts`): grid index on `bbox`, then `hit`. It returns what the SVG view's
  topmost element would have been (vias > footprints and their pads > tracks > zones).
  Active-layer-exclusive picking (a miss is a miss) is available through `PickOptions.activeLayer`.
  It is not yet used by the editor, to keep parity with the SVG behaviour.
  (Amended 2026-12-27.) The Select tool asks `PickIndex.stack`: everything under the pointer, best
  first. The order is one rule for every zoom:
  1. pads, vias and tracks of the active layer under the pointer;
  2. the nearest of them (or an airwire's end) within half the tolerance of 3 screen pixels;
  3. a part under 24 px wide, which cannot be aimed at more closely, then the nearest copper within the
     full tolerance;
  4. the part whose pad is under the pointer; an airwire (it selects its net);
  5. copper of the other shown layers, then the parts of their pads;
  6. pours of the active layer, by their outline or visible fill, then part bodies and courtyards on
     its side, the smallest first;
  7. pours of the other shown layers, then part bodies on the other side. A plane under the whole
     board would otherwise take every click on a part.

  No pour, courtyard or body hides copper. Near misses go by distance, because at 77 % a 0.127 mm
  track is 0.4 px wide and a pointer on whole pixels almost never lies on it. A further click within
  2 px takes the next object, and the status bar says "n of m". A press on a part's body still drags the
  part when only a pour, an airwire or copper of another layer is picked before it. The Move and Delete
  tools keep `pick`: one object, active layer only. The index is built once per scene; a filled zone
  is tested against a cell mask built once per fill.
* **Integration:** `Canvas.tsx` keeps pan, zoom and the pointer contract (`onPoint`, `onHover`,
  `onDrag`). With a `scene` it stacks the underlay SVG (board fill, grid), the scene canvas and a
  transparent interactive SVG that holds the live tool previews and the rulers. `PcbView.tsx`
  asks the pick table instead of the DOM in canvas mode.
* **Flag:** Canvas2D is the default wherever a 2D context exists. The SVG markup stays as the
  fallback behind the PCB renderer selector (localStorage `eak.pcb.renderer`). Environments with
  no 2D context (jsdom, a failed context) use SVG, and the selector shows Canvas2D as unavailable.
  SVG remains the export backend.

## Consequences
* Existing PCB editor tests run unchanged on the SVG path; `render/parity.test.tsx` drives the
  same scenarios on the canvas path by coordinates. `render/render.test.ts` covers the contract,
  the stack, picking and the cache behaviour against a recording context.
* CI job `render-qa` (Chrome under Xvfb) runs pixel-diff snapshots of three reference boards,
  real-input picking, editor screenshots and the benchmark. Baselines are in
  `apps/desktop/e2e/render-baselines/`.
* The 3D viewer is unchanged. The schematic stays on SVG until the AD-5 benchmark gate decides.
* No shared IR, `Command` or report contract changed; geometry stays derived from EAK-IR per
  revision (AD-6).

## Source requirement
Phase 1 plan (EDA study) §6.2 `easyeda-viewer`, §6.4 AD-4/AD-5, §7.2 slice A4; product spec
desktop performance requirements via the archived EDA desktop target architecture §5.
