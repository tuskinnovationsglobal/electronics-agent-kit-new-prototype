// Puts the board together for the 3D viewer (ADR-0086): painted faces, laminate, drilled barrels, pads
// and ink. Textures belong to a board and an appearance (`Skins`), geometry also to the explode
// position, so dragging the explode slider never repaints.
import * as THREE from "three";
import { circle, faceGeometry, holeLoop, padGeometry, SILK_RISE, silkGeometry, wallGeometry, type Loop } from "./boardGeometry";
import { BARE_COPPER, LAMINATE, paintInner, paints, paintSide, pixelsPerMm, type Channel, type PaintLayers } from "./boardPaint";
import { surfaceOf, type BoardScene } from "./scene";
import { maskLook, silkColour, type Appearance } from "./view";

export interface BoardOptions {
  mask: boolean;
  silkTop: boolean;
  silkBottom: boolean;
  /** Copper layer keys that are not drawn. */
  hidden: ReadonlySet<string>;
}

type Side = "top" | "bottom";
const SIDES: readonly Side[] = ["top", "bottom"];

function canvasTexture(sc: BoardScene, maxSide: number, wanted: number, srgb: boolean, anisotropy: number, paint: (ctx: CanvasRenderingContext2D, ppm: number) => void): THREE.CanvasTexture | null {
  const ppm = pixelsPerMm(sc.bounds, maxSide, wanted);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round((sc.bounds[2] - sc.bounds[0]) * ppm));
  canvas.height = Math.max(1, Math.round((sc.bounds[3] - sc.bounds[1]) * ppm));
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  paint(ctx, ppm);
  const t = new THREE.CanvasTexture(canvas);
  t.flipY = false;
  t.colorSpace = srgb ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  t.anisotropy = anisotropy;
  return t;
}

/** Edge of the board: resin-rich laminate with its glass plies and the mask line at both faces. */
function edgeTexture(mask: string | null): THREE.CanvasTexture | null {
  const canvas = document.createElement("canvas");
  canvas.width = 128;
  canvas.height = 64;
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.fillStyle = LAMINATE;
  ctx.fillRect(0, 0, 128, 64);
  for (let ply = 0; ply < 8; ply++) {
    ctx.fillStyle = ply % 2 === 0 ? "rgba(92, 78, 36, 0.28)" : "rgba(240, 232, 200, 0.22)";
    ctx.fillRect(0, 4 + ply * 7, 128, 3);
  }
  // Cut glass bundles: a fixed scatter, so every render of a board is the same.
  for (let i = 0; i < 90; i++) {
    ctx.fillStyle = i % 3 === 0 ? "rgba(70, 58, 26, 0.3)" : "rgba(250, 246, 226, 0.24)";
    ctx.fillRect((i * 37) % 128, 4 + ((i * 23) % 56), 2 + (i % 4), 1);
  }
  if (mask) {
    ctx.fillStyle = mask;
    ctx.fillRect(0, 0, 128, 2);
    ctx.fillRect(0, 62, 128, 2);
  }
  const t = new THREE.CanvasTexture(canvas);
  t.colorSpace = THREE.SRGBColorSpace;
  t.wrapS = THREE.RepeatWrapping;
  t.repeat.set(0.25, 1);
  return t;
}

/** Everything that depends on the board's layers and looks, but not on where the layers sit. */
export class Skins {
  readonly face: Record<Side, THREE.MeshPhysicalMaterial>;
  readonly edge: THREE.MeshStandardMaterial;
  readonly laminate = new THREE.MeshStandardMaterial({ color: LAMINATE, roughness: 0.85 });
  readonly barrel: THREE.MeshStandardMaterial;
  readonly pad: THREE.MeshStandardMaterial;
  readonly silk: THREE.MeshStandardMaterial;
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
    const finish = `#${look.pad.toString(16).padStart(6, "0")}`;
    const metal = { metalness: 1, roughness: look.finishKey.includes("HASL") ? 0.24 : 0.32 };
    const plain = () =>
      new THREE.MeshPhysicalMaterial({
        color: options.mask ? mask.laminate : LAMINATE,
        roughness: options.mask ? mask.roughness : 0.8,
        clearcoat: options.mask ? mask.clearcoat : 0,
        clearcoatRoughness: 0.22,
        alphaTest: 0.5,
      });
    this.face = { top: plain(), bottom: plain() };
    this.edge = new THREE.MeshStandardMaterial({ color: LAMINATE, roughness: 0.8 });
    const edge = this.keep(edgeTexture(options.mask ? mask.laminate : null));
    if (edge) {
      this.edge.map = edge;
      this.edge.color.set(0xffffff);
    }
    this.barrel = new THREE.MeshStandardMaterial({ color: options.mask ? finish : BARE_COPPER, ...metal });
    this.pad = new THREE.MeshStandardMaterial({ color: finish, ...metal });
    this.silk = new THREE.MeshStandardMaterial({ color: silkColour(look.maskKey), roughness: 0.85, polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1 });
    this.paint("top");
    this.timer = window.setTimeout(() => {
      this.paint("bottom");
      ready();
    }, 30);
  }

  private keep<T extends THREE.Texture>(t: T | null): T | null {
    if (t) this.textures.push(t);
    return t;
  }

  private paint(side: Side) {
    const { board, look, options, maxSide, anisotropy } = this;
    const key = (side === "top" ? board.layers[0] : board.layers[board.layers.length - 1]).key;
    const layers: PaintLayers = { mask: options.mask, copper: !options.hidden.has(key) };
    const mask = maskLook(look.maskKey);
    const finish = `#${look.pad.toString(16).padStart(6, "0")}`;
    // Colour carries the detail; gloss and relief are smooth enough at half the resolution.
    const make = (c: Channel) =>
      this.keep(canvasTexture(board, c === "colour" ? maxSide : maxSide / 2, c === "colour" ? 100 : 50, c === "colour", anisotropy, (ctx, ppm) => paintSide(ctx, board, side, c, paints(c, mask, finish, layers), layers, ppm)));
    const m = this.face[side];
    const colour = make("colour");
    const surface = make("surface");
    const height = make("height");
    if (!colour || !surface || !height) return;
    m.map = colour;
    m.color.set(0xffffff);
    m.roughnessMap = m.metalnessMap = surface;
    m.roughness = m.metalness = 1;
    if (options.mask && mask.clearcoat > 0) {
      m.clearcoatMap = surface;
      m.clearcoat = 1;
    }
    m.bumpMap = height;
    m.bumpScale = 0.06;
    m.needsUpdate = true;
  }

  /** Copper of an inner layer, painted the first time the board is pulled apart. */
  innerCopper(key: string): THREE.MeshStandardMaterial {
    const known = this.inner.get(key);
    if (known) return known;
    const map = this.keep(canvasTexture(this.board, this.maxSide / 2, 50, true, this.anisotropy, (ctx, ppm) => paintInner(ctx, this.board, key, ppm)));
    const m = new THREE.MeshStandardMaterial({ color: map ? 0xffffff : BARE_COPPER, map, alphaTest: 0.5, metalness: 1, roughness: 0.36, side: THREE.DoubleSide, visible: map !== null });
    this.inner.set(key, m);
    return m;
  }

  dispose() {
    window.clearTimeout(this.timer);
    this.textures.forEach((t) => t.dispose());
    [this.face.top, this.face.bottom, this.edge, this.laminate, this.barrel, this.pad, this.silk, ...this.inner.values()].forEach((m) => m.dispose());
  }
}

/** The board's meshes for one explode position. Dispose with `disposeGeometry`; materials stay with `skins`. */
export function buildBoard(sc: BoardScene, skins: Skins, exploded: boolean): THREE.Group {
  const g = new THREE.Group();
  g.name = "board";
  if (sc.outline.length < 3) return g;
  const add = (name: string, geo: THREE.BufferGeometry | null, mat: THREE.Material, cast = false) => {
    if (!geo) return;
    const m = new THREE.Mesh(geo, mat);
    m.name = name;
    m.castShadow = cast;
    m.receiveShadow = true;
    g.add(m);
  };
  const cutouts = sc.cutouts.filter((c) => c.length >= 3);
  const [yTop, yBottom] = [surfaceOf(sc, "top"), surfaceOf(sc, "bottom")];
  const walls = (y0: number, y1: number) => [{ points: sc.outline as Loop, outward: true, y0, y1 }, ...cutouts.map((points) => ({ points: points as Loop, outward: false, y0, y1 }))];
  const { options } = skins;

  for (const side of SIDES) {
    const up = side === "top";
    const y = up ? yTop : yBottom;
    const key = (up ? sc.layers[0] : sc.layers[sc.layers.length - 1]).key;
    const facing = exploded ? THREE.DoubleSide : THREE.FrontSide;
    if (skins.face[side].side !== facing) {
      skins.face[side].side = facing;
      skins.face[side].needsUpdate = true;
    }
    add(`face-${side}`, faceGeometry(sc.outline, cutouts, sc.bounds, y, up), skins.face[side], up);
    if (!options.hidden.has(key)) add(`pads-${side}`, padGeometry(sc.pads.filter((p) => p.layer === key), sc.holes, y, up), skins.pad);
    if (up ? options.silkTop : options.silkBottom) add(`silk-${side}`, silkGeometry(sc.silk.filter((s) => s.side === side), y, up), skins.silk);
  }

  const drill = (y0: number, y1: number, plated: boolean) =>
    sc.holes.filter((h) => h.plated === plated).map((h) => ({ points: holeLoop(h), outward: false, y0, y1 }));
  if (!exploded) {
    add("edge", wallGeometry(walls(yBottom, yTop)), skins.edge, true);
    // Plated barrels end flush with the pads; bare holes show the laminate.
    const plated = drill(yBottom, yTop, true);
    const bare = drill(yBottom, yTop, false);
    if (plated.length) add("barrels", wallGeometry(plated), skins.barrel);
    if (bare.length) add("drills", wallGeometry(bare), skins.laminate);
    return g;
  }
  // Pulled apart: one laminate slab between every pair of copper layers, inner copper on its own.
  const real = skins.board.layers;
  sc.layers.slice(1).forEach((below, i) => {
    const above = sc.layers[i];
    const t = Math.max((real[i].y - real[i + 1].y) * 0.92, 0.05);
    const mid = (above.y + below.y) / 2;
    add(`slab-${i}`, wallGeometry(walls(mid - t / 2, mid + t / 2)), skins.edge, true);
    add(`slab-${i}-top`, faceGeometry(sc.outline, cutouts, sc.bounds, mid + t / 2, true), skins.laminate);
    add(`slab-${i}-bottom`, faceGeometry(sc.outline, cutouts, sc.bounds, mid - t / 2, false), skins.laminate);
  });
  for (const l of sc.layers.slice(1, -1)) if (!options.hidden.has(l.key)) add(`copper-${l.key}`, faceGeometry(sc.outline, cutouts, sc.bounds, l.y, true), skins.innerCopper(l.key));
  const vias = sc.vias.filter((v) => v.drill > 0).map((v) => ({ points: circle(v.x, v.y, v.drill / 2) as Loop, outward: true, y0: v.yBottom + SILK_RISE, y1: v.yTop - SILK_RISE }));
  if (vias.length) add("barrels", wallGeometry(vias), skins.barrel);
  return g;
}

export function disposeGeometry(root: THREE.Object3D) {
  root.traverse((o) => {
    (o as THREE.Mesh).geometry?.dispose();
    if (o instanceof THREE.InstancedMesh) o.dispose();
  });
}
