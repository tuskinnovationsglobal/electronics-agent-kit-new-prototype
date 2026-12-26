// All generated component models of a board in one group (ADR-0086): equal packages share geometry and
// are instanced, every text mark lives in one atlas, and each part keeps a world box for picking.
import * as THREE from "three";
import { resistorCode, type PackageInput } from "./classify";
import { PartMaterials } from "./materials";
import { DEFAULT_TRANSFORM, modelToWorld } from "./modelTransform";
import { buildPackage, packageKey, packageKind } from "./packages";
import { surfaceOf, type BoardScene, type ScenePart } from "./scene";
import type { Mark, PackageModel } from "./solid";

const INK: Record<Mark["ink"], string> = { laser: "#a9aaa6", white: "#ecebe6", dark: "#26282b" };

/** The string a mark shows on a part; empty = nothing is printed. */
export function markText(kind: Mark["text"], p: PackageInput): string {
  if (kind === "code") return resistorCode(p.value);
  const value = p.value.trim();
  if (kind === "value") return value.slice(0, 14);
  return (p.mpn?.trim() || value || p.refdes).slice(0, 20);
}

interface Placed {
  part: ScenePart;
  model: PackageModel;
  matrix: THREE.Matrix4;
}

const CELL_W = 256;
const CELL_H = 48;
const ATLAS_W = 2048;
const ATLAS_MAX_H = 4096;

/** One mesh with every body marking, or null when there is nothing to print. */
function buildMarks(placed: readonly Placed[]): THREE.Mesh | null {
  const jobs = placed.flatMap(({ part, model, matrix }) => model.marks.map((m) => ({ m, matrix, text: markText(m.text, part.pkg) }))).filter((j) => j.text !== "");
  const cells = new Map<string, number>();
  const columns = ATLAS_W / CELL_W;
  const limit = columns * Math.floor(ATLAS_MAX_H / CELL_H);
  for (const j of jobs) {
    const id = `${j.m.ink}|${j.text}`;
    if (!cells.has(id) && cells.size < limit) cells.set(id, cells.size);
  }
  if (cells.size === 0) return null;
  const canvas = document.createElement("canvas");
  canvas.width = ATLAS_W;
  canvas.height = Math.ceil(cells.size / columns) * CELL_H;
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.textBaseline = "middle";
  const widths = new Map<string, number>();
  cells.forEach((i, id) => {
    const at = id.indexOf("|");
    const text = id.slice(at + 1);
    ctx.fillStyle = INK[id.slice(0, at) as Mark["ink"]];
    let size = 36;
    ctx.font = `600 ${size}px "Segoe UI", "Helvetica Neue", Arial, sans-serif`;
    const natural = ctx.measureText(text).width;
    if (natural > CELL_W - 8) {
      size = Math.max(10, (size * (CELL_W - 8)) / natural);
      ctx.font = `600 ${size}px "Segoe UI", "Helvetica Neue", Arial, sans-serif`;
    }
    const [x, y] = [(i % columns) * CELL_W, Math.floor(i / columns) * CELL_H];
    ctx.fillText(text, x + 4, y + CELL_H / 2, CELL_W - 8);
    widths.set(id, Math.min(ctx.measureText(text).width, CELL_W - 8) + 8);
  });
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];
  const v = new THREE.Vector3();
  for (const { m, matrix, text } of jobs) {
    const id = `${m.ink}|${text}`;
    const i = cells.get(id);
    if (i === undefined) continue;
    const px = widths.get(id) ?? CELL_W;
    // Fit the text line into its slot without stretching the letters.
    const k = Math.min(m.w / px, m.h / (CELL_H * 0.75));
    const [w, h] = [(px * k) / 2, (CELL_H * k) / 2];
    const [c, s] = [Math.cos(m.angle), Math.sin(m.angle)];
    const [x0, y0] = [(i % columns) * CELL_W, Math.floor(i / columns) * CELL_H];
    const corners = [[-w, -h, 0, 1], [w, -h, 1, 1], [w, h, 1, 0], [-w, h, 0, 0]].map(([a, b, tu, tv]) => {
      v.set(m.x + a * c - b * s, m.y + a * s + b * c, m.z + 0.006).applyMatrix4(matrix);
      return [v.x, v.y, v.z, (x0 + tu * px) / canvas.width, (y0 + tv * CELL_H) / canvas.height];
    });
    v.set(0, 0, 1).transformDirection(matrix);
    for (const q of [0, 1, 2, 0, 2, 3]) {
      position.push(corners[q][0], corners[q][1], corners[q][2]);
      normal.push(v.x, v.y, v.z);
      uv.push(corners[q][3], corners[q][4]);
    }
  }
  const g = new THREE.BufferGeometry();
  g.setAttribute("position", new THREE.Float32BufferAttribute(position, 3));
  g.setAttribute("normal", new THREE.Float32BufferAttribute(normal, 3));
  g.setAttribute("uv", new THREE.Float32BufferAttribute(uv, 2));
  const map = new THREE.CanvasTexture(canvas);
  map.flipY = false;
  map.colorSpace = THREE.SRGBColorSpace;
  map.anisotropy = 8;
  const mesh = new THREE.Mesh(g, new THREE.MeshStandardMaterial({ map, transparent: true, depthWrite: false, roughness: 0.8, polygonOffset: true, polygonOffsetFactor: -2, polygonOffsetUnits: -2 }));
  mesh.name = "markings";
  return mesh;
}

/** Whether a ray is tested against the sheet metal of a part instead of its box: others may stand inside. */
const isHollow = (p: PackageInput) => packageKind(p) === "shield";
const ANY_SIDE = new THREE.MeshBasicMaterial({ side: THREE.DoubleSide });

/** Keeps package geometry and materials across rebuilds; `build` returns the group for one scene. */
export class PartsModel {
  private readonly models = new Map<string, PackageModel | null>();
  private readonly materials = new PartMaterials();
  private placed = new Map<string, Placed>();
  private group: THREE.Group | null = null;
  /** Meshes of the shield can lids; out of the group while the lids are off. */
  private lids: THREE.InstancedMesh[] = [];
  private lidsOn = true;
  /** World box per footprint id, from its generated model (also for parts drawn from their own file). */
  readonly boxes = new Map<string, THREE.Box3>();

  /** Models of every part except those in `modelled` (their own file is on screen). */
  build(sc: BoardScene, modelled: ReadonlySet<string>): THREE.Group {
    this.clear();
    // Leads are cut for the real board (with its outer copper), not for the exploded one.
    const lead = sc.thickness + 0.07;
    const group = new THREE.Group();
    group.name = "components";
    const batches = new Map<string, Placed[]>();
    for (const part of sc.parts) {
      const surface = surfaceOf(sc, part.side);
      const matrix = new THREE.Matrix4().fromArray(modelToWorld(DEFAULT_TRANSFORM, { x: part.x, y: part.y, rotationDeg: part.rotationDeg, side: part.side, surfaceY: surface }));
      const { halfW, halfH } = part.pkg;
      const slab = new THREE.Box3(new THREE.Vector3(-halfW, -halfH, 0), new THREE.Vector3(halfW, halfH, 0.2));
      const key = packageKey(part.pkg, lead);
      let model = this.models.get(key);
      if (model === undefined) {
        model = buildPackage(part.pkg, lead);
        this.models.set(key, model);
      }
      if (model) slab.max.z = Math.max(model.box.max.z, 0.2);
      this.boxes.set(part.footprintId, slab.applyMatrix4(matrix));
      if (!model || modelled.has(part.footprintId)) continue;
      const placed = { part, model, matrix };
      this.placed.set(part.footprintId, placed);
      const list = batches.get(key);
      if (list) list.push(placed);
      else batches.set(key, [placed]);
    }
    batches.forEach((list) => {
      list[0].model.solids.forEach((geometry, mat) => {
        const material = this.materials.get(mat);
        const mesh = new THREE.InstancedMesh(geometry, material, list.length);
        list.forEach((p, i) => mesh.setMatrixAt(i, p.matrix));
        mesh.instanceMatrix.needsUpdate = true;
        mesh.castShadow = !material.transparent;
        mesh.receiveShadow = true;
        if (mat === "lid") this.lids.push(mesh);
        if (mat !== "lid" || this.lidsOn) group.add(mesh);
      });
    });
    const marks = buildMarks([...this.placed.values()]);
    if (marks) group.add(marks);
    this.group = group;
    return group;
  }

  /** Puts the lids of the shield cans on, or takes them off: then they are neither drawn, measured nor picked. */
  setLids(on: boolean) {
    this.lidsOn = on;
    for (const m of this.lids) {
      if (on) this.group?.add(m);
      else this.group?.remove(m);
    }
  }

  /** What the last `build` put on the graphics card: one draw call per mesh, triangles over all instances. */
  stats(): { parts: number; drawCalls: number; triangles: number; uniqueTriangles: number } {
    let [drawCalls, triangles, uniqueTriangles] = [0, 0, 0];
    this.group?.children.forEach((o) => {
      if (!(o instanceof THREE.Mesh)) return;
      const one = (o.geometry as THREE.BufferGeometry).getAttribute("position").count / 3;
      drawCalls += 1;
      uniqueTriangles += one;
      triangles += one * (o instanceof THREE.InstancedMesh ? o.count : 1);
    });
    return { parts: this.placed.size, drawCalls, triangles, uniqueTriangles };
  }

  /** A tinted copy of one generated part for the selection and hover overlay (shares geometry). */
  ghost(footprintId: string, material: THREE.Material): THREE.Group | null {
    const p = this.placed.get(footprintId);
    if (!p) return null;
    const g = new THREE.Group();
    p.model.solids.forEach((geometry, mat) => {
      if (mat !== "lid" || this.lidsOn) g.add(new THREE.Mesh(geometry, material));
    });
    g.applyMatrix4(p.matrix);
    return g;
  }

  /** The nearest part under a ray, only among parts on a side the ray starts from. */
  pick(ray: THREE.Ray, sc: BoardScene): string | null {
    let best: string | null = null;
    let near = Infinity;
    const at = new THREE.Vector3();
    for (const part of sc.parts) {
      const surface = surfaceOf(sc, part.side);
      if (part.side === "top" ? ray.direction.y > 0 && ray.origin.y < surface : ray.direction.y < 0 && ray.origin.y > surface) continue;
      const box = this.boxes.get(part.footprintId);
      if (!box || !ray.intersectBox(box, at)) continue;
      const placed = isHollow(part.pkg) ? this.placed.get(part.footprintId) : undefined;
      const d = placed ? this.reach(placed, ray) : at.distanceTo(ray.origin);
      if (d < near) {
        near = d;
        best = part.footprintId;
      }
    }
    return best;
  }

  /** Distance along a ray to the first metal of a hollow part; infinite when it passes through the room. */
  private reach(p: Placed, ray: THREE.Ray): number {
    const caster = new THREE.Raycaster(ray.origin, ray.direction);
    const hits: THREE.Intersection[] = [];
    p.model.solids.forEach((geometry, mat) => {
      if (mat === "lid" && !this.lidsOn) return;
      const mesh = new THREE.Mesh(geometry, ANY_SIDE);
      mesh.matrixWorld.copy(p.matrix);
      mesh.raycast(caster, hits);
    });
    return Math.min(Infinity, ...hits.map((h) => h.distance));
  }

  private clear() {
    this.lids.forEach((m) => m.dispose());
    this.lids = [];
    this.group?.children.forEach((o) => {
      if (o instanceof THREE.InstancedMesh) o.dispose();
      else if (o instanceof THREE.Mesh) {
        // The markings mesh owns its geometry, atlas and material.
        o.geometry.dispose();
        const m = o.material as THREE.MeshStandardMaterial;
        m.map?.dispose();
        m.dispose();
      }
    });
    this.group = null;
    this.placed = new Map();
    this.boxes.clear();
  }

  dispose() {
    this.clear();
    this.models.forEach((m) => m?.solids.forEach((g) => g.dispose()));
    this.models.clear();
    this.materials.dispose();
  }
}
