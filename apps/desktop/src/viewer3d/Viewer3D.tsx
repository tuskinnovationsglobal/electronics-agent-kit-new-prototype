// The 3D document (three.js, slices C6 and E6; realistic rendering ADR-0086): the board as it would
// be made, with its solder mask, copper, finish, legend and drilled holes painted from the engine's
// board geometry, and a model for every part: the attached STEP/WRL/GLB file, else one generated from
// the footprint. Orbit / pan / zoom, perspective or orthographic projection, view presets, a measure
// tool, PNG export and cross-probing into the editors.
// It re-reads the engine snapshot whenever the project revision changes, so edits made anywhere
// (UI, CLI, AI) show up here. Edits made from here (board colour and finish, model assignment) are
// typed engine commands (`SetManufacturing`, `UpsertComponentDefinition`). Geometry is derived
// data, not electrical truth.
import { useEffect, useMemo, useRef, useState } from "react";
import * as THREE from "three";
import { api, pickModelFile } from "../api";
import { layerColour, stackLayers } from "../layers";
import { modelFormOf, modelRefFromForm, QUALITIES, type ModelForm } from "../shell/LibraryPanel";
import type { BoardGeometry, Command, ComponentDef, CopperLayer, ModelQuality, ModelRef, Snapshot } from "../types";
import { buildBoard, disposeGeometry, Skins } from "./boardModel";
import { buildScene, explodeScene, modelStatus, surfaceOf, type BoardScene, type ModelStatus } from "./scene";
import { evictModel, loadModel, modelKey } from "./modelLoader";
import { modelToWorld } from "./modelTransform";
import { isGenericModel, packageKind } from "./packages";
import { PartsModel } from "./partsModel";
import { FOV, Stage } from "./stage";
import { publishView3d } from "./controls";
import { appearance, FINISHES, MASK_COLOURS, measure, measureText, modelNote, orthoHalfHeight, presetPose, PRESETS, stackTable, type Projection, type View3dPreset } from "./view";
import { onProfile, profileNow, type ResourceProfile } from "../resourceProfile";

interface Props {
  projectId: string | null;
  revision: number | null;
  active: boolean;
  /** Engine symbol id selected in the editors (highlighted here: cross-probe in). */
  selected?: string | null;
  /** Select an engine symbol id in the editors (cross-probe out). */
  onSelect?: (symbolId: string) => void;
  /** Open the PCB or the schematic on the selection. */
  onProbe?: (kind: "pcb" | "schematic") => void;
  /** Runs a typed engine command through the workspace (absent: the view is read-only). */
  execute?: (c: Command) => void | Promise<void>;
  busy?: boolean;
  /** The PCB layer manager's colour per copper layer (layer colour sync). */
  layerColourOf?: (l: CopperLayer) => string;
  /** Copper layer keys the PCB layer manager hides (one visibility store for Board and 3D). */
  layerHidden?: ReadonlySet<string>;
  /** Show or hide a copper layer in that store (absent: the 3D view keeps its own toggle). */
  onToggleLayer?: (l: CopperLayer) => void;
}

/** Things to show or hide beyond the copper layers. */
const GROUPS = [
  { key: "parts", label: "Components" },
  { key: "mask", label: "Solder mask" },
  { key: "silk-top", label: "Top silkscreen" },
  { key: "silk-bottom", label: "Bottom silkscreen" },
] as const;
/** What "Bare board" hides: everything but laminate, copper and pads. */
const BARE = GROUPS.map((g) => g.key as string);

/** Offered only for a board with a closed shield can; not part of "Bare board", which hides the cans whole. */
const LIDS = { key: "lids", label: "Shield can lids" };

const HIGHLIGHT = 0x4fc3f7;
/** Presets with their own toolbar button; the View menu has all of them. */
const TOOLBAR_PRESETS = PRESETS.filter((p) => ["top", "bottom", "front", "iso"].includes(p.id));

/** Longest texture side for a performance tier, within what the GPU takes. */
export function textureSide(tier: ResourceProfile["tier"], gpuMax: number): number {
  return Math.min(tier === "low_resource" ? 2048 : tier === "high_performance" ? 8192 : 4096, gpuMax);
}

const STATUS_TEXT: Record<ModelStatus, string> = {
  VENDOR_EXACT: "Vendor exact",
  LIBRARY_VERIFIED: "Library verified",
  DERIVED_VALIDATED: "Derived, validated",
  UNCLASSIFIED: "Model attached, quality not declared",
  GENERATED: "Generated",
};

type V3 = [number, number, number];
type Load = { ok: boolean; error?: string };
interface Three {
  stage: Stage;
  /** The board: faces, edge, pads, ink. Geometry is disposed per rebuild, materials with `skins`. */
  board: THREE.Group;
  /** Generated component models. */
  parts: PartsModel;
  partsRoot: THREE.Group;
  /** Placed real models. Instances share the cache's geometry, so this group is never disposed per rebuild. */
  models: THREE.Group;
  overlay: THREE.Group;
  tint: THREE.MeshBasicMaterial;
  hoverTint: THREE.MeshBasicMaterial;
}


export function Viewer3D({ projectId, revision, active, selected = null, onSelect, onProbe, execute, busy = false, layerColourOf = layerColour, layerHidden, onToggleLayer }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const three = useRef<Three | null>(null);
  /** The engine board geometry (ADR-0052) of the latest revision read; null until it arrives. */
  const [geometry, setGeometry] = useState<BoardGeometry | null>(null);
  const [loads, setLoads] = useState<Record<string, Load>>({});
  const [reloadNonce, setReloadNonce] = useState(0);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [webgl, setWebgl] = useState(true);
  const [gpuLost, setGpuLost] = useState(false);
  const [ready, setReady] = useState(false);
  const [ownHidden, setHidden] = useState<Set<string>>(new Set());
  // Copper visibility comes from the PCB layer manager when the workspace shares it.
  const sharedKey = layerHidden ? [...layerHidden].sort().join(",") : null;
  const hidden = useMemo(() => {
    if (sharedKey === null) return ownHidden;
    const h = new Set([...ownHidden].filter((k) => !k.startsWith("cu:")));
    for (const k of sharedKey ? sharedKey.split(",") : []) h.add(`cu:${k}`);
    return h;
  }, [ownHidden, sharedKey]);
  const bare = BARE.every((k) => hidden.has(k));
  const partsShown = !hidden.has("parts");
  const lidsShown = !hidden.has(LIDS.key);
  const [projection, setProjectionState] = useState<Projection>("perspective");
  const [measuring, setMeasuring] = useState(false);
  const [points, setPoints] = useState<V3[]>([]);
  const [hover, setHover] = useState<string | null>(null);
  /** Result of the last image export. */
  const [saved, setSaved] = useState<string | null>(null);
  /** Stack-up explode, 0 (real stack-up) to 1 (layers pulled apart); view only. */
  const [explode, setExplode] = useState(0);
  const [skins, setSkins] = useState<Skins | null>(null);
  const measuringRef = useRef(measuring);
  measuringRef.current = measuring;
  const partsShownRef = useRef(partsShown);
  partsShownRef.current = partsShown;
  const fitted = useRef<string | null>(null);
  const pick = useRef<(id: string) => void>(() => undefined);
  const sceneRef = useRef<BoardScene | null>(null);

  // Layer colour sync: the visibility list shows the PCB layer manager's colours.
  const colourSig = snapshot ? stackLayers(snapshot.project.pcb.board.stackup).map((l) => layerColourOf(l.layer)).join(",") : "";
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const board = useMemo(() => (snapshot ? buildScene(snapshot, layerColourOf, geometry) : null), [snapshot, geometry, colourSig]);
  const scene = useMemo(() => (board ? explodeScene(board, explode) : null), [board, explode]);
  sceneRef.current = scene;
  const look = useMemo(() => (snapshot ? appearance(snapshot) : null), [snapshot]);
  const stack = useMemo(() => (snapshot ? stackTable(snapshot) : null), [snapshot]);
  /** Footprint ids whose real model loaded (comma-joined so it works as an effect dependency). */
  const modelled = useMemo(
    () =>
      Object.entries(loads)
        .filter(([, v]) => v.ok)
        .map(([k]) => k)
        .sort()
        .join(","),
    [loads],
  );
  const selectedFp = useMemo(() => (snapshot && selected ? (Object.values(snapshot.project.pcb.footprints).find((f) => f.symbol_id === selected)?.id ?? null) : null), [snapshot, selected]);

  // 3D click -> the engine symbol of that footprint, selected in the editors.
  pick.current = (fpId: string) => {
    const sym = snapshot?.project.pcb.footprints[fpId]?.symbol_id;
    if (sym) onSelect?.(sym);
  };

  // Live update: re-read the active project's snapshot when it changes (only while this view is shown).
  useEffect(() => {
    if (!active || !projectId) return;
    let cancelled = false;
    api
      .currentProject()
      .then((s) => {
        if (cancelled) return;
        setSnapshot(s);
        setError(null);
      })
      .catch((e) => {
        if (!cancelled) setError(typeof e === "string" ? e : ((e as { message?: string })?.message ?? "Could not read the project"));
      });
    // The geometry DRC checks for this revision; the scene uses it once its revision matches.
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
  }, [active, projectId, revision]);

  // Renderer, cameras and controls: created once per mount.
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    let stage: Stage;
    try {
      stage = new Stage(el, { profile: profileNow(), onLost: () => setGpuLost(true), onRestored: () => setGpuLost(false) });
    } catch {
      setWebgl(false);
      return;
    }
    const tint = (opacity: number) => new THREE.MeshBasicMaterial({ color: HIGHLIGHT, transparent: true, opacity, depthWrite: false, polygonOffset: true, polygonOffsetFactor: 1, polygonOffsetUnits: -8 });
    const state: Three = { stage, board: new THREE.Group(), parts: new PartsModel(), partsRoot: new THREE.Group(), models: new THREE.Group(), overlay: new THREE.Group(), tint: tint(0.45), hoverTint: tint(0.2) };
    stage.scene.add(state.board, state.partsRoot, state.models, state.overlay);

    // Click (not drag): in measure mode it picks a point; otherwise it selects the part under the
    // cursor (cross-probe to the editors).
    const ray = new THREE.Raycaster();
    const dom = stage.renderer.domElement;
    const aim = (e: PointerEvent) => {
      const r = dom.getBoundingClientRect();
      ray.setFromCamera(new THREE.Vector2(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1), stage.camera);
    };
    const partAt = (e: PointerEvent): string | null => {
      const sc = sceneRef.current;
      if (!sc || !partsShownRef.current) return null;
      aim(e);
      return state.parts.pick(ray.ray, sc);
    };
    let down: [number, number] | null = null;
    let hoverFrame = 0;
    const onDown = (e: PointerEvent) => {
      down = [e.clientX, e.clientY];
    };
    const onUp = (e: PointerEvent) => {
      const from = down;
      down = null;
      if (!from || e.button !== 0 || Math.hypot(e.clientX - from[0], e.clientY - from[1]) > 4) return;
      if (measuringRef.current) {
        aim(e);
        const h = ray.intersectObjects([state.models, state.partsRoot, state.board], true).find((x) => (x.object as THREE.Mesh).isMesh);
        if (h) setPoints((p) => [...(p.length >= 2 ? [] : p), [h.point.x, h.point.y, h.point.z] as V3]);
        return;
      }
      const id = partAt(e);
      if (id) pick.current(id);
    };
    // Hover is looked up once per frame at most, and never while dragging.
    const onMove = (e: PointerEvent) => {
      if (down || hoverFrame) return;
      hoverFrame = requestAnimationFrame(() => {
        hoverFrame = 0;
        setHover(measuringRef.current ? null : partAt(e));
      });
    };
    const onLeave = () => setHover(null);
    dom.addEventListener("pointerdown", onDown);
    dom.addEventListener("pointerup", onUp);
    dom.addEventListener("pointermove", onMove);
    dom.addEventListener("pointerleave", onLeave);
    const offProfile = onProfile((p) => stage.setProfile(p));
    three.current = state;
    setReady(true);
    return () => {
      offProfile();
      cancelAnimationFrame(hoverFrame);
      dom.removeEventListener("pointerdown", onDown);
      dom.removeEventListener("pointerup", onUp);
      dom.removeEventListener("pointermove", onMove);
      dom.removeEventListener("pointerleave", onLeave);
      state.models.clear();
      disposeGeometry(state.board);
      state.parts.dispose();
      state.tint.dispose();
      state.hoverTint.dispose();
      stage.dispose();
      three.current = null;
      fitted.current = null;
      setReady(false);
    };
  }, []);

  /** Points the active camera from a preset, fitted to the board. */
  const preset = (p: View3dPreset, sc: BoardScene | null = scene) => {
    const t = three.current?.stage;
    if (!t || !sc) return;
    const pose = presetPose(p, sc.bounds, FOV);
    const cam = t.camera;
    t.controls.target.set(...pose.target);
    cam.position.set(...pose.position);
    if (cam === t.ortho) {
      t.orthoHalf = orthoHalfHeight(pose.distance, FOV);
      t.ortho.zoom = 1;
      t.resize();
    }
    t.controls.update();
    t.render();
  };

  /** An exact camera pose, for the render QA page's close-ups. */
  const look3d = (position: V3, target: V3) => {
    const t = three.current?.stage;
    if (!t) return;
    t.controls.target.set(...target);
    t.camera.position.set(...position);
    t.controls.update();
    t.render();
  };

  /** Turns the board over: the view from the opposite point, at the same distance. */
  const flip = () => {
    const t = three.current?.stage;
    if (!t) return;
    t.camera.position.negate().addScaledVector(t.controls.target, 2);
    t.controls.update();
    t.render();
  };

  /** Switches projection, keeping the viewpoint (the ortho frustum matches the perspective view). */
  const setProjection = (p: Projection) => {
    const t = three.current?.stage;
    if (!t) return;
    const from = t.camera;
    const to = p === "orthographic" ? t.ortho : t.persp;
    if (from !== to) {
      to.position.copy(from.position);
      to.quaternion.copy(from.quaternion);
      if (to === t.ortho) {
        t.orthoHalf = orthoHalfHeight(from.position.distanceTo(t.controls.target), FOV);
        t.ortho.zoom = 1;
      }
      t.controls.object = to;
      t.resize();
      t.controls.update();
    }
    setProjectionState(p);
    t.render();
  };

  const zoomBy = (f: number) => {
    const t = three.current?.stage;
    if (!t) return;
    const cam = t.camera;
    if (cam === t.ortho) {
      t.ortho.zoom = Math.min(Math.max(t.ortho.zoom / f, 0.05), 200);
      t.ortho.updateProjectionMatrix();
    } else {
      const off = cam.position.clone().sub(t.controls.target).multiplyScalar(f);
      cam.position.copy(t.controls.target).add(off);
    }
    t.controls.update();
    t.render();
  };

  const reset = () => {
    setPoints([]);
    setMeasuring(false);
    // The camera switch is synchronous, so the preset then fits the perspective camera.
    if (projection !== "perspective") setProjection("perspective");
    preset("iso");
  };

  const reloadModels = () => {
    for (const p of scene?.parts ?? []) if (p.model) evictModel(p.model);
    setLoads({});
    setReloadNonce((n) => n + 1);
  };

  const saveImage = async () => {
    const t = three.current?.stage;
    if (!t || !projectId) return;
    try {
      const png = await t.snapshot();
      const file = await api.exportViewImage(png);
      if (file) setSaved(`Image saved: ${file.path}`);
    } catch (e) {
      setSaved(`Image not saved: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  // Board looks: painted once per board and appearance. The bottom side follows after the first frame.
  const hiddenKey = [...hidden].filter((k) => k !== "parts" && k !== LIDS.key).sort().join(",");
  useEffect(() => {
    const t = three.current;
    if (!t || !board || !look || board.outline.length < 3) {
      setSkins(null);
      return;
    }
    const off = new Set(hiddenKey.split(","));
    const { capabilities } = t.stage.renderer;
    const s = new Skins(
      board,
      look,
      { mask: !off.has("mask"), silkTop: !off.has("silk-top"), silkBottom: !off.has("silk-bottom"), hidden: new Set([...off].filter((k) => k.startsWith("cu:")).map((k) => k.slice(3))) },
      textureSide(profileNow().tier, capabilities.maxTextureSize),
      capabilities.getMaxAnisotropy(),
      t.stage.render,
    );
    setSkins(s);
    return () => s.dispose();
  }, [board, look, hiddenKey, ready]);

  // Board solids: rebuilt for new looks or another explode position; the camera stays, except on the first load.
  useEffect(() => {
    const t = three.current;
    if (!t || !scene) return;
    disposeGeometry(t.board);
    t.board.clear();
    // Right after a new revision `skins` is still the old board's; its replacement is already on the way.
    if (skins && skins.board === board) t.board.add(buildBoard(scene, skins, explode > 0));
    t.stage.refresh();
  }, [scene, board, skins, explode, ready]);

  // Component models: every part without its own loaded model file is generated from its footprint.
  useEffect(() => {
    const t = three.current;
    if (!t || !scene) return;
    t.partsRoot.clear();
    t.partsRoot.add(t.parts.build(scene, new Set(modelled.split(",").filter(Boolean))));
    let [low, high] = [surfaceOf(scene, "bottom"), surfaceOf(scene, "top")];
    t.parts.boxes.forEach((b) => {
      low = Math.min(low, b.min.y);
      high = Math.max(high, b.max.y);
    });
    t.stage.fit(scene.outline, scene.bounds, low, high);
    if (fitted.current !== projectId) {
      fitted.current = projectId;
      preset("iso", scene);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scene, ready, modelled]);

  // Overlay: selection and hover tints (cross-probe in) and the measurement.
  useEffect(() => {
    const t = three.current;
    if (!t || !scene) return;
    // Tinted copies share their part's geometry; only what is made here is disposed.
    const own: { dispose: () => void }[] = [];
    const tintPart = (id: string, material: THREE.Material) => {
      const ghost = t.parts.ghost(id, material);
      if (ghost) t.overlay.add(ghost);
      else {
        // A part drawn from its own file, or without a body: tint its envelope.
        const box = t.parts.boxes.get(id);
        if (!box) return;
        const size = box.getSize(new THREE.Vector3()).addScalar(0.1);
        const g = new THREE.BoxGeometry(size.x, size.y, size.z);
        own.push(g);
        const m = new THREE.Mesh(g, material);
        box.getCenter(m.position);
        t.overlay.add(m);
      }
    };
    if (selectedFp && partsShown) tintPart(selectedFp, t.tint);
    if (hover && hover !== selectedFp && partsShown) tintPart(hover, t.hoverTint);
    const r = Math.max((scene.bounds[2] - scene.bounds[0]) / 300, 0.08);
    for (const p of points) {
      const g = new THREE.SphereGeometry(r, 12, 8);
      const m = new THREE.MeshBasicMaterial({ color: HIGHLIGHT, depthTest: false });
      own.push(g, m);
      const s = new THREE.Mesh(g, m);
      s.position.set(...p);
      t.overlay.add(s);
    }
    if (points.length === 2) {
      const g = new THREE.BufferGeometry().setFromPoints(points.map((p) => new THREE.Vector3(...p)));
      const m = new THREE.LineBasicMaterial({ color: HIGHLIGHT, depthTest: false });
      own.push(g, m);
      t.overlay.add(new THREE.Line(g, m));
    }
    t.stage.render();
    return () => {
      t.overlay.clear();
      own.forEach((o) => o.dispose());
    };
  }, [scene, selectedFp, hover, points, partsShown, lidsShown, modelled, ready]);

  // Real 3D models: loaded lazily through the cache (keyed by model file, not by revision or
  // transform), then placed with the one ECAD -> viewer transform. Instances are cheap clones.
  useEffect(() => {
    const t = three.current;
    if (!t || !scene) return;
    let cancelled = false;
    t.models.clear();
    const withModel = scene.parts.filter((p) => p.model);
    if (withModel.length === 0) {
      setLoads((l) => (Object.keys(l).length === 0 ? l : {}));
      return;
    }
    const results: Record<string, Load> = {};
    void Promise.all(
      withModel.map(async (p) => {
        const ref = p.model!;
        try {
          const template = await loadModel(ref, api.libraryModelRead);
          if (cancelled) return;
          const obj = template.clone(true);
          obj.matrixAutoUpdate = false;
          obj.matrix.fromArray(modelToWorld(ref.transform, { x: p.x, y: p.y, rotationDeg: p.rotationDeg, side: p.side, surfaceY: surfaceOf(scene, p.side) }));
          obj.traverse((o) => {
            o.castShadow = true;
            o.receiveShadow = true;
          });
          t.models.add(obj);
          results[p.footprintId] = { ok: true };
        } catch (e) {
          results[p.footprintId] = { ok: false, error: e instanceof Error ? e.message : String(e) };
        }
      }),
    ).then(() => {
      if (cancelled) return;
      setLoads(results);
      t.stage.refresh();
    });
    return () => {
      cancelled = true;
    };
  }, [scene, ready, reloadNonce]);

  // Lids of the shield cans on or off, to see and pick what stands under them.
  useEffect(() => {
    const t = three.current;
    if (!t) return;
    t.parts.setLids(lidsShown);
    t.stage.refresh();
  }, [lidsShown, ready]);

  // Component visibility.
  useEffect(() => {
    const t = three.current;
    if (!t) return;
    t.partsRoot.visible = partsShown;
    t.models.visible = partsShown;
    t.stage.refresh();
  }, [partsShown, ready]);

  // Becoming visible again after being hidden: the canvas was 0-sized, so redraw.
  useEffect(() => {
    if (active) three.current?.stage.render();
  }, [active]);

  const toggleComponents = () => toggle("parts");
  const toggleBare = () =>
    setHidden((h) => {
      const n = new Set(h);
      for (const k of BARE) {
        if (bare) n.delete(k);
        else n.add(k);
      }
      return n;
    });

  // Publish the controls for the 3D document's menus, palette and toolbar (A1). Re-published when
  // the state they read or show changes (not on every render: publishing re-renders the workspace,
  // which re-renders this view); withdrawn on unmount. Without WebGL nothing is published and the
  // 3D actions say why they are unavailable.
  const modelCount = scene?.parts.filter((p) => p.model).length ?? 0;
  useEffect(() => {
    if (!ready) return;
    publishView3d({
      projection,
      measuring,
      measured: points.length > 0,
      components: partsShown,
      bare,
      modelCount,
      preset: (p) => preset(p),
      look: look3d,
      flip,
      reset,
      zoomBy,
      setProjection,
      toggleMeasure: () => setMeasuring((m) => !m),
      clearMeasure: () => setPoints([]),
      toggleComponents,
      toggleBare,
      saveImage: () => void saveImage(),
      reloadModels,
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ready, scene, projection, measuring, points.length, partsShown, bare, modelCount, projectId]);
  useEffect(() => () => publishView3d(null), []);

  function toggle(key: string) {
    const shared = onToggleLayer && key.startsWith("cu:") ? scene?.layers.find((l) => `cu:${l.key}` === key)?.layer : undefined;
    if (shared !== undefined) return onToggleLayer?.(shared);
    setHidden((h) => {
      const n = new Set(h);
      if (n.has(key)) n.delete(key);
      else n.add(key);
      return n;
    });
  }

  const hasLids = useMemo(() => (board?.parts ?? []).some((p) => !p.pkg.openTop && packageKind(p.pkg) === "shield"), [board]);
  const toggles: { key: string; label: string; colour?: string }[] = [
    ...GROUPS.map((g) => ({ key: g.key as string, label: g.label as string })),
    ...(hasLids ? [LIDS] : []),
    ...(scene?.layers ?? []).map((l) => ({ key: `cu:${l.key}`, label: `${l.name} copper`, colour: l.colour })),
  ];
  const mfg = snapshot?.project.manufacturing;
  const mfgWhy = !execute ? "Unavailable: this view is read-only" : !mfg ? "Unavailable: the project has no manufacturing settings" : busy ? "Wait for the running command to finish" : null;
  const setMfg = (patch: { solder_mask_color?: string; surface_finish?: string }) => {
    if (mfg) void execute?.({ type: "SetManufacturing", config: { ...mfg, ...patch } });
  };
  const measured = points.length === 2 ? measureText(measure(points[0], points[1])) : null;
  const hovered = hover ? scene?.parts.find((p) => p.footprintId === hover) : undefined;
  const status = measured
    ? `Distance ${measured}`
    : measuring
      ? points.length === 1
        ? "Measure: click the second point"
        : "Measure: click the first point"
      : hovered
        ? [hovered.refdes, hovered.pkg.value, hovered.pkg.footprint].filter(Boolean).join(" · ")
        : (saved ?? "Left-drag orbit · right-drag pan · wheel zoom · click a part to select it");
  // Parts drawn from their pads and courtyard only, and not replaced by their own model file.
  const generic = useMemo(() => (board?.parts ?? []).filter((p) => isGenericModel(p.pkg) && !loads[p.footprintId]?.ok).map((p) => p.refdes), [board, loads]);
  const selPart = scene?.parts.find((p) => p.footprintId === selectedFp) ?? null;
  // Without WebGL the camera and measure controls cannot do anything: they say so instead.
  const noGl = webgl ? null : "Unavailable: WebGL is not available in this window";

  return (
    <div className="viewer3d" aria-label="3D board viewer" data-projection={projection} data-geometry={scene?.source ?? "none"} data-explode={explode > 0 ? "on" : "off"}>
      <div className="v3d-bar" role="toolbar" aria-label="3D view">
        {TOOLBAR_PRESETS.map((p) => (
          <button key={p.id} type="button" disabled={noGl !== null} onClick={() => preset(p.id)} title={noGl ?? p.title}>
            {p.label}
          </button>
        ))}
        <button type="button" onClick={flip} disabled={noGl !== null} title={noGl ?? "Look at the other side of the board"}>
          Flip
        </button>
        <span className="v3d-sep" />
        <button type="button" onClick={() => zoomBy(1 / 1.25)} disabled={noGl !== null} title={noGl ?? "Zoom in (or use the wheel)"} aria-label="Zoom in">
          +
        </button>
        <button type="button" onClick={() => zoomBy(1.25)} disabled={noGl !== null} title={noGl ?? "Zoom out (or use the wheel)"} aria-label="Zoom out">
          −
        </button>
        <button type="button" aria-pressed={projection === "orthographic"} onClick={() => setProjection(projection === "orthographic" ? "perspective" : "orthographic")} disabled={noGl !== null} title={noGl ?? "Switch between perspective and orthographic projection"}>
          Orthographic
        </button>
        <button type="button" disabled={noGl !== null} onClick={reset} title={noGl ?? "Isometric, perspective and fit to the board; clears any measurement"}>
          Reset
        </button>
        <span className="v3d-sep" />
        <button type="button" aria-pressed={bare} onClick={toggleBare} disabled={noGl !== null} title={noGl ?? "Only laminate and copper: hides components, solder mask and silkscreen"}>
          Bare board
        </button>
        <button type="button" aria-pressed={measuring} onClick={() => setMeasuring((m) => !m)} disabled={noGl !== null} title={noGl ?? "Click two points on the board or a part; the distance is shown in mm"}>
          Measure
        </button>
        <button type="button" onClick={() => void saveImage()} disabled={noGl !== null || !projectId} title={noGl ?? (projectId ? "Save this view as a PNG; asks where to save" : "Open a project first")}>
          Save image
        </button>
        <span className="v3d-hint" role="status" aria-label="3D status">
          {status}
        </span>
      </div>
      <div className="v3d-main">
        <div className="v3d-canvas" ref={host}>
          {!webgl && <div className="v3d-msg">WebGL is not available in this window, so the 3D view cannot draw. The board properties and stack-up are still listed.</div>}
          {gpuLost && (
            <div className="v3d-msg" role="status">
              The graphics context was lost (GPU reset or out of graphics memory). The schematic and PCB editors are unaffected; the 3D view
              redraws when the context returns. If it keeps happening, choose Low resource in Settings → Performance.
            </div>
          )}
          {webgl && !projectId && <div className="v3d-msg">Open a project to see its board in 3D.</div>}
          {error && <div className="v3d-msg">{error}</div>}
        </div>
        <aside className="v3d-side" aria-label="3D properties">
          {look && (
            <section aria-label="Board appearance">
              <strong>Board</strong>
              <label>
                Solder mask
                <select aria-label="Solder mask colour" value={look.maskName} disabled={mfgWhy !== null} title={mfgWhy ?? "Stored in the project; the fabricator gets it too"} onChange={(e) => setMfg({ solder_mask_color: e.target.value })}>
                  {[...new Set([look.maskName, ...Object.keys(MASK_COLOURS)])].map((k) => (
                    <option key={k} value={k}>
                      {k}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Finish
                <select aria-label="Surface finish" value={look.finishName} disabled={mfgWhy !== null} title={mfgWhy ?? "Stored in the project; the fabricator gets it too"} onChange={(e) => setMfg({ surface_finish: e.target.value })}>
                  {[...new Set([look.finishName, ...Object.keys(FINISHES)])].map((k) => (
                    <option key={k} value={k}>
                      {k}
                    </option>
                  ))}
                </select>
              </label>
              {look.unknown.length > 0 && <div className="muted">No 3D colour for {look.unknown.join(" and ")}: drawn with the default.</div>}
            </section>
          )}
          <section aria-label="3D layers">
            <strong>Visibility</strong>
            {toggles.map((g) => (
              <label key={g.key}>
                <input type="checkbox" checked={!hidden.has(g.key)} onChange={() => toggle(g.key)} />
                {g.colour && <i className="v3d-swatch" style={{ background: g.colour }} />}
                {g.label}
              </label>
            ))}
            <label title="Pull the copper layers apart about the board centre (view only; the stack-up is unchanged)">
              Explode stack-up
              <input type="range" aria-label="Explode stack-up" min={0} max={1} step={0.05} value={explode} onChange={(e) => setExplode(Number(e.target.value))} />
            </label>
          </section>
          {stack && (
            <section aria-label="Stack-up">
              <strong>Stack-up</strong>
              <div className="muted" data-source={stack.fromIr ? "ir" : "assumed"}>
                {stack.fromIr ? `From the project stack-up: board ${stack.boardThicknessMm.toFixed(3)} mm.` : "No stack-up is set in the project: the view assumes 2 copper layers and 1.6 mm."}
              </div>
              <table className="v3d-stack" aria-label="Stack-up layers">
                <thead>
                  <tr>
                    <th>Layer</th>
                    <th>Type</th>
                    <th>µm</th>
                    <th>Value</th>
                  </tr>
                </thead>
                <tbody>
                  {stack.rows.map((r, i) => (
                    <tr key={i} data-kind={r.kind}>
                      <td>{r.name}</td>
                      <td>{r.detail}</td>
                      <td>{Number(r.thicknessUm.toFixed(1))}</td>
                      <td>{r.value}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </section>
          )}
          {scene && (
            <div className="v3d-note">
              {scene.outline.length < 3 && <div>No board outline set: the board is not drawn.</div>}
              <div>{scene.source === "engine" ? "Copper, zone fills, holes and silkscreen are the same board geometry DRC checks." : "Board geometry not loaded yet: copper is drawn from the project and zone fills and silkscreen are not shown."}</div>
              <div>Generated models show the package type, not the exact part. A visual aid, not a mechanical check.</div>
              {generic.length > 0 && (
                <div role="note" aria-label="Generic models">
                  Generic model, footprint not recognised (attach a model file to replace it): {generic.join(", ")}.
                </div>
              )}
              {scene.missing.length > 0 && <div>Height approximate, none in the library: {scene.missing.join(", ")}.</div>}
            </div>
          )}
          {scene && scene.parts.length > 0 && (
            <section className="v3d-models" aria-label="3D model quality">
              <strong>Models</strong>
              <ul>
                {scene.parts.map((p) => {
                  const st = modelStatus(p.model, loads[p.footprintId]?.ok === true);
                  const note = modelNote(p.model != null, loads[p.footprintId], p.pkg.height !== null);
                  return (
                    <li key={p.footprintId} className={p.footprintId === selectedFp ? "on" : ""} data-status={st}>
                      <button type="button" aria-pressed={p.footprintId === selectedFp} onClick={() => pick.current(p.footprintId)} title={p.model ? modelKey(p.model) : "Select this part (also in the schematic and PCB)"}>
                        {p.refdes}
                      </button>{" "}
                      <span data-status={st} title={note ?? undefined}>{STATUS_TEXT[st]}</span>
                      {note && p.model && <span className="muted"> — {note}</span>}
                    </li>
                  );
                })}
              </ul>
              <button type="button" disabled={modelCount === 0} title={modelCount === 0 ? "No part references a 3D model file" : "Re-read every attached model file (after you replaced one on disk)"} onClick={reloadModels}>
                Reload models
              </button>
            </section>
          )}
          {selPart && snapshot && (
            <ModelAssign
              key={selPart.footprintId}
              refdes={selPart.refdes}
              def={snapshot.project.library?.[selPart.componentId] as unknown as ComponentDef | undefined}
              execute={execute}
              busy={busy}
              onProbe={onProbe}
            />
          )}
        </aside>
      </div>
    </div>
  );
}

/** Attach, replace or remove the selected part's 3D model (one `UpsertComponentDefinition`). */
function ModelAssign({ refdes, def, execute, busy, onProbe }: { refdes: string; def: ComponentDef | undefined; execute?: (c: Command) => void | Promise<void>; busy: boolean; onProbe?: (kind: "pcb" | "schematic") => void }) {
  const current = (def as unknown as { model3d?: { model_ref?: ModelRef | null } } | undefined)?.model3d?.model_ref ?? null;
  const [f, setF] = useState<ModelForm>(() => modelFormOf(current));
  const check = modelRefFromForm(f);
  const why = !execute ? "Unavailable: this view is read-only" : !def ? "Unavailable: the part's definition is not in the project library" : busy ? "Wait for the running command to finish" : null;
  const withModel = (ref: ModelRef | null): Command | null =>
    def ? { type: "UpsertComponentDefinition", definition: { ...def, model3d: { kind: "box", color: "#808080", external_ref: null, ...def.model3d, model_ref: ref } } } : null;
  const run = (c: Command | null) => {
    if (c) void execute?.(c);
  };
  const browse = async () => {
    const p = await pickModelFile("Choose a 3D model (STEP, WRL or GLB)");
    if (p) setF((x) => ({ ...x, path: p }));
  };
  return (
    <section className="v3d-assign" aria-label="Selected part">
      <strong>{refdes}</strong>
      {onProbe && (
        <div className="row">
          <button type="button" onClick={() => onProbe("pcb")} title="Open the PCB with this part selected">
            Show in PCB
          </button>
          <button type="button" onClick={() => onProbe("schematic")} title="Open the schematic sheet with this part selected">
            Show in schematic
          </button>
        </div>
      )}
      <label>
        Model file
        <input aria-label="Selected part 3D model path" value={f.path} disabled={why !== null} title={why ?? undefined} onChange={(e) => setF({ ...f, path: e.target.value })} placeholder=".step, .stp, .wrl or .glb" />
      </label>
      <button type="button" disabled={why !== null} title={why ?? "Choose a model file"} onClick={() => void browse()}>
        Browse…
      </button>
      <label>
        Quality
        <select aria-label="Selected part 3D model quality" value={f.quality} disabled={why !== null} title={why ?? undefined} onChange={(e) => setF({ ...f, quality: e.target.value as ModelQuality | "" })}>
          {QUALITIES.map((q) => (
            <option key={q.value} value={q.value}>
              {q.label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Provenance
        <input aria-label="Selected part 3D model provenance" value={f.provenance} disabled={why !== null} title={why ?? undefined} onChange={(e) => setF({ ...f, provenance: e.target.value })} placeholder="Library, URL or author" />
      </label>
      {"problem" in check && <div className="muted">{check.problem}</div>}
      <div className="row">
        <button type="button" disabled={why !== null || !("ref" in check)} title={why ?? ("problem" in check ? check.problem : "Stored on the part definition (UpsertComponentDefinition)")} onClick={() => run("ref" in check ? withModel(check.ref) : null)}>
          {current ? "Update model" : "Assign model"}
        </button>
        {current && (
          <button type="button" disabled={why !== null} title={why ?? "Remove the model from the part definition"} onClick={() => run(withModel(null))}>
            Remove model
          </button>
        )}
      </div>
    </section>
  );
}
