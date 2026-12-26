// Puts the board together for the 3D viewer (ADR-0086): faces with their holes cut, mask openings and
// lips, laminate, drilled barrels, pads and ink. Materials belong to a board and an appearance
// (`Skins`); the flat shapes belong to the board alone, so neither a colour change nor dragging the
// explode slider triangulates anything again.
import * as THREE from "three";
import { cutPlates, type Loop } from "./boardCut";
import { circle, flatGeometry, holeLight, holeLoop, lipGeometry, LIP_RISE, openingGeometry, PAD_RISE, padGeometry, silkGeometry, triangulate, wallGeometry, type PadEdge, type Wall } from "./boardGeometry";
import { paintCoverage, paintInner, pixelsPerMm } from "./boardPaint";
import { coverageMaterial, type Look } from "./coverage";
import { finishMaterial, PALETTE } from "./palette";
import { surfaceOf, type BoardScene } from "./scene";
import { finishLook, maskLook, silkColour, type Appearance } from "./view";

export interface BoardOptions {
  mask: boolean;
  silkTop: boolean;
  silkBottom: boolean;
  /** Copper layer keys that are not drawn. */
  hidden: ReadonlySet<string>;
}

type Side = "top" | "bottom";
const SIDES: readonly Side[] = ["top", "bottom"];

const LAMINATE = "#b9ab78";
/** Resin-tinted laminate seen in mask openings. */
const LAMINATE_SHADE = "#8f8453";
const COPPER = `#${PALETTE.copper.color.toString(16).padStart(6, "0")}`;

function canvasTexture(sc: BoardScene, maxSide: number, wanted: number, anisotropy: number, paint: (ctx: CanvasRenderingContext2D, ppm: number) => void): THREE.CanvasTexture | null {
  const ppm = pixelsPerMm(sc.bounds, maxSide, wanted);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round((sc.bounds[2] - sc.bounds[0]) * ppm));
  canvas.height = Math.max(1, Math.round((sc.bounds[3] - sc.bounds[1]) * ppm));
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  paint(ctx, ppm);
  const t = new THREE.CanvasTexture(canvas);
  t.flipY = false;
  t.anisotropy = anisotropy;
  return t;
}

/** Edge of the board: routed FR-4, pale and slightly fibrous, with the mask line at both faces. */
function edgeTexture(mask: string | null): THREE.CanvasTexture | null {
  const canvas = document.createElement("canvas");
  canvas.width = 256;
  canvas.height = 64;
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.fillStyle = LAMINATE;
  ctx.fillRect(0, 0, 256, 64);
  // Glass plies show as faint, uneven bands.
  for (let ply = 0; ply < 8; ply++) {
    ctx.fillStyle = "rgba(96, 84, 44, 0.09)";
    ctx.fillRect(0, 5 + ply * 7, 256, 3);
  }
  // Cut glass bundles: a fixed scatter, so every render of a board is the same.
  for (let i = 0; i < 420; i++) {
    ctx.fillStyle = i % 3 === 0 ? "rgba(84, 72, 36, 0.14)" : "rgba(250, 247, 230, 0.13)";
    ctx.fillRect((i * 97) % 256, 3 + ((i * 41) % 58), 2 + (i % 5), 1);
  }
  if (mask) {
    ctx.fillStyle = mask;
    ctx.fillRect(0, 0, 256, 1);
    ctx.fillRect(0, 63, 256, 1);
  }
  const t = new THREE.CanvasTexture(canvas);
  t.colorSpace = THREE.SRGBColorSpace;
  t.wrapS = THREE.RepeatWrapping;
  t.repeat.set(0.15, 1);
  return t;
}

/** The board's flat shapes, all at height 0 (`buildBoard` puts them on their layer). */
interface Flat {
  /** Triangles of the board outline with every hole cut. */
  face: number[];
  /** Everything that goes through the board. */
  voids: Loop[];
  made: Map<string, THREE.BufferGeometry | null>;
}
const flats = new WeakMap<BoardScene, Flat>();

/** Drills, slots and cut-outs of a board. */
export const voidsOf = (sc: BoardScene): Loop[] => [...sc.holes.map(holeLoop), ...sc.cutouts.filter((c) => c.length >= 3)];

function flatOf(sc: BoardScene): Flat {
  let f = flats.get(sc);
  if (!f) {
    const voids = voidsOf(sc);
    f = { face: triangulate(cutPlates([sc.outline], voids)), voids, made: new Map() };
    flats.set(sc, f);
  }
  return f;
}

/** Everything that depends on the board's layers and looks, but not on where the layers sit. */
export class Skins {
  /** The mask with the copper under it; without a mask, bare laminate and copper. */
  readonly face: Record<Side, THREE.MeshPhysicalMaterial>;
  /** What a mask opening uncovers. */
  readonly open: Record<Side, THREE.MeshPhysicalMaterial>;
  readonly edge: THREE.MeshStandardMaterial;
  readonly laminate = new THREE.MeshStandardMaterial({ color: LAMINATE, roughness: 0.85 });
  /** Walls of bare holes and of plated ones; vias are plated copper the mask has half closed. */
  readonly drill = new THREE.MeshStandardMaterial({ color: LAMINATE, roughness: 0.9, vertexColors: true });
  readonly barrel: THREE.MeshStandardMaterial;
  readonly via: THREE.MeshStandardMaterial;
  readonly pad: THREE.MeshStandardMaterial;
  readonly silk: THREE.MeshStandardMaterial;
  readonly padEdge: PadEdge;
  private readonly inner = new Map<string, THREE.MeshStandardMaterial>();
  private readonly textures: THREE.Texture[] = [];
  private readonly timer: number;

  /** Paints the top now and the bottom right after the first frame, then calls `ready`. */
  constructor(
    readonly board: BoardScene,
    readonly look: Appearance,
    readonly options: BoardOptions,
    private readonly maxSide: number,
    private readonly anisotropy: number,
    ready: () => void,
  ) {
    const mask = maskLook(look.maskKey);
    const finish = finishLook(look.finishKey);
    this.padEdge = finish.edge;
    const plated: Look = { color: look.pad, rough: finish.roughness, metal: 1 };
    const [bare, copper]: Look[] = [{ color: LAMINATE, rough: 0.8, metal: 0 }, { color: COPPER, rough: PALETTE.copper.rough, metal: 1 }];
    const [x0, y0, x1, y1] = board.bounds;
    const extent = [Math.max(x1 - x0, 1e-6), Math.max(y1 - y0, 1e-6)] as const;
    const maps = { top: this.coverage("top"), bottom: null as THREE.Texture | null };
    const faceOf = (side: Side) =>
      options.mask
        ? coverageMaterial({ map: maps[side], base: { color: mask.laminate, rough: mask.roughness, metal: 0 }, copper: { color: mask.copper, rough: mask.roughness * 0.9, metal: 0 }, coat: mask.clearcoat, relief: 0.03, extent })
        : coverageMaterial({ map: maps[side], base: bare, copper, coat: 0, relief: 0.035, extent });
    const openOf = (side: Side) => coverageMaterial({ map: maps[side], base: { color: LAMINATE_SHADE, rough: 0.85, metal: 0 }, copper: plated, coat: 0, relief: 0, extent });
    this.face = { top: faceOf("top"), bottom: faceOf("bottom") };
    this.open = { top: openOf("top"), bottom: openOf("bottom") };
    this.edge = new THREE.MeshStandardMaterial({ color: LAMINATE, roughness: 0.8 });
    const edge = this.keep(edgeTexture(options.mask ? mask.laminate : null));
    if (edge) {
      this.edge.map = edge;
      this.edge.color.set(0xffffff);
    }
    const metal = (l: Look) => new THREE.MeshStandardMaterial({ color: l.color, roughness: l.rough, metalness: 1 });
    this.pad = metal(plated);
    this.barrel = metal(options.mask ? plated : copper);
    this.barrel.vertexColors = true;
    this.via = metal(copper);
    this.via.vertexColors = true;
    this.silk = finishMaterial({ color: new THREE.Color(silkColour(look.maskKey)).getHex(), rough: 0.7 });
    this.timer = window.setTimeout(() => {
      maps.bottom = this.coverage("bottom");
      for (const [set, make] of [[this.face, faceOf], [this.open, openOf]] as const) {
        const next = make("bottom");
        // The meshes hold on to the first material, so it takes over the finished look.
        set.bottom.onBeforeCompile = next.onBeforeCompile;
        set.bottom.map = next.map;
        set.bottom.needsUpdate = true;
        next.dispose();
      }
      ready();
    }, 30);
  }

  private keep<T extends THREE.Texture>(t: T | null): T | null {
    if (t) this.textures.push(t);
    return t;
  }

  /** Where one side has copper: a single-channel map, a quarter of the memory of a colour one. */
  private coverage(side: Side): THREE.Texture | null {
    const { board, options, maxSide, anisotropy } = this;
    const key = (side === "top" ? board.layers[0] : board.layers[board.layers.length - 1]).key;
    const t = this.keep(canvasTexture(board, maxSide, 100, anisotropy, (ctx, ppm) => paintCoverage(ctx, board, key, !options.hidden.has(key), ppm)));
    if (t) t.format = THREE.RedFormat;
    return t;
  }

  /** Copper of an inner layer, painted the first time the board is pulled apart. */
  innerCopper(key: string): THREE.MeshStandardMaterial {
    const known = this.inner.get(key);
    if (known) return known;
    const map = this.keep(canvasTexture(this.board, this.maxSide / 2, 50, this.anisotropy, (ctx, ppm) => paintInner(ctx, this.board, key, COPPER, ppm)));
    if (map) map.colorSpace = THREE.SRGBColorSpace;
    const m = new THREE.MeshStandardMaterial({ color: map ? 0xffffff : COPPER, map, alphaTest: 0.5, metalness: 1, roughness: 0.36, side: THREE.DoubleSide, visible: map !== null });
    this.inner.set(key, m);
    return m;
  }

  dispose() {
    window.clearTimeout(this.timer);
    this.textures.forEach((t) => t.dispose());
    [this.face.top, this.face.bottom, this.open.top, this.open.bottom, this.edge, this.laminate, this.drill, this.barrel, this.via, this.pad, this.silk, ...this.inner.values()].forEach((m) => m.dispose());
  }
}

/** The board's meshes for one explode position. Dispose with `disposeGeometry`; materials stay with `skins`. */
export function buildBoard(sc: BoardScene, skins: Skins, exploded: boolean): THREE.Group {
  const g = new THREE.Group();
  g.name = "board";
  if (sc.outline.length < 3) return g;
  const add = (name: string, geo: THREE.BufferGeometry | null, mat: THREE.Material, y = 0, cast = false) => {
    if (!geo) return;
    const m = new THREE.Mesh(geo, mat);
    m.name = name;
    m.position.y = y;
    m.castShadow = cast;
    m.receiveShadow = true;
    g.add(m);
  };
  const real = skins.board;
  const flat = flatOf(real);
  // Disposing one of these only frees its copy on the GPU; the next frame uploads it again.
  const once = (key: string, make: () => THREE.BufferGeometry | null) => {
    if (!flat.made.has(key)) flat.made.set(key, make());
    return flat.made.get(key) ?? null;
  };
  const face = (up: boolean) => once(`face-${up}`, () => flatGeometry(flat.face, real.bounds, 0, up));
  const { options } = skins;
  const cutouts = sc.cutouts.filter((c) => c.length >= 3);
  const [yTop, yBottom] = [surfaceOf(sc, "top"), surfaceOf(sc, "bottom")];
  const walls = (y0: number, y1: number): Wall[] => [{ points: sc.outline as Loop, outward: true, y0, y1 }, ...cutouts.map((points) => ({ points: points as Loop, outward: false, y0, y1 }))];

  for (const side of SIDES) {
    const up = side === "top";
    const y = up ? yTop : yBottom;
    const key = (up ? sc.layers[0] : sc.layers[sc.layers.length - 1]).key;
    const facing = exploded ? THREE.DoubleSide : THREE.FrontSide;
    if (skins.face[side].side !== facing) {
      skins.face[side].side = facing;
      skins.face[side].needsUpdate = true;
    }
    add(`face-${side}`, face(up), skins.face[side], y, up);
    if (options.mask) {
      const open = real.openings.filter((o) => o.side === side);
      const tented = real.holes.filter((h) => h.via);
      add(`lips-${side}`, once(`lips-${side}`, () => lipGeometry(open, tented, real.bounds, 0, up)), skins.face[side], y);
      add(`openings-${side}`, once(`openings-${side}`, () => openingGeometry(open, flat.voids, real.bounds, 0, up)), skins.open[side], y);
    }
    if (!options.hidden.has(key)) {
      const { bevel, lean } = skins.padEdge;
      add(`pads-${side}`, once(`pads-${side}-${bevel}-${lean}`, () => padGeometry(real.pads.filter((p) => p.layer === key), real.holes, 0, up, skins.padEdge, cutouts)), skins.pad, y);
    }
    if (up ? options.silkTop : options.silkBottom) add(`silk-${side}`, once(`silk-${side}`, () => silkGeometry(real.silk.filter((s) => s.side === side), 0, up, flat.voids)), skins.silk, y);
  }

  if (!exploded) {
    add("edge", wallGeometry(walls(yBottom, yTop)), skins.edge, 0, true);
    // Plated barrels end flush with the pads, tented vias with the mask; bare holes show the laminate.
    const drill = (rise: number, keep: (h: (typeof sc.holes)[number]) => boolean): Wall[] =>
      sc.holes.filter(keep).map((h) => ({ points: holeLoop(h), outward: false, y0: yBottom - rise, y1: yTop + rise, dim: holeLight(Math.min(h.slot?.[0] ?? h.d, h.slot?.[1] ?? h.d), yTop - yBottom) }));
    for (const [name, loops, mat] of [
      ["barrels", drill(PAD_RISE, (h) => h.plated && !h.via), skins.barrel],
      ["vias", drill(LIP_RISE, (h) => h.plated && h.via), skins.via],
      ["drills", drill(0, (h) => !h.plated), skins.drill],
    ] as const)
      if (loops.length) add(name, wallGeometry(loops, true), mat);
    return g;
  }
  // Pulled apart: one laminate slab between every pair of copper layers, inner copper on its own.
  sc.layers.slice(1).forEach((below, i) => {
    const above = sc.layers[i];
    const t = Math.max((real.layers[i].y - real.layers[i + 1].y) * 0.92, 0.05);
    const mid = (above.y + below.y) / 2;
    add(`slab-${i}`, wallGeometry(walls(mid - t / 2, mid + t / 2)), skins.edge, 0, true);
    add(`slab-${i}-top`, face(true), skins.laminate, mid + t / 2);
    add(`slab-${i}-bottom`, face(false), skins.laminate, mid - t / 2);
  });
  for (const l of sc.layers.slice(1, -1)) if (!options.hidden.has(l.key)) add(`copper-${l.key}`, face(true), skins.innerCopper(l.key), l.y);
  const vias = sc.vias.filter((v) => v.drill > 0).map((v): Wall => ({ points: circle(v.x, v.y, v.drill / 2), outward: true, y0: v.yBottom, y1: v.yTop }));
  if (vias.length) add("vias", wallGeometry(vias, true), skins.via);
  return g;
}

export function disposeGeometry(root: THREE.Object3D) {
  root.traverse((o) => {
    (o as THREE.Mesh).geometry?.dispose();
    if (o instanceof THREE.InstancedMesh) o.dispose();
  });
}
