// Small solid-modelling helper for the parametric package models (ADR-0086). Everything is in model
// space (mm, x right, y up the page, z up from the mounting surface) and collected per material, so
// one package becomes one merged geometry per material that can be instanced.
import * as THREE from "three";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";

/** Text on a body; the string itself differs per part, so it is not part of the shared geometry. */
export interface Mark {
  text: "part" | "value" | "code";
  x: number;
  y: number;
  z: number;
  /** Largest width (along the text) and height, mm. */
  w: number;
  h: number;
  /** Text direction about z, radians. */
  angle: number;
  ink: "laser" | "white" | "dark";
}

export interface PackageModel {
  /** Merged geometry per material key (`materials.ts`). */
  solids: Map<string, THREE.BufferGeometry>;
  marks: Mark[];
  box: THREE.Box3;
}

type P2 = readonly [number, number];

/** Rounds the corners of an open polyline with one mid-point per corner (bent leads). */
function bend(pts: readonly P2[], r: number): P2[] {
  const out: P2[] = [pts[0]];
  for (let i = 1; i < pts.length - 1; i++) {
    const [a, b, c] = [pts[i - 1], pts[i], pts[i + 1]];
    const towards = (q: P2): P2 => {
      const d = Math.hypot(q[0] - b[0], q[1] - b[1]) || 1;
      const k = Math.min(r, d / 2) / d;
      return [b[0] + (q[0] - b[0]) * k, b[1] + (q[1] - b[1]) * k];
    };
    const [p, q] = [towards(a), towards(c)];
    out.push(p, [(p[0] + 2 * b[0] + q[0]) / 4, (p[1] + 2 * b[1] + q[1]) / 4], q);
  }
  out.push(pts[pts.length - 1]);
  return out;
}

export class Solid {
  private readonly parts = new Map<string, THREE.BufferGeometry[]>();
  readonly marks: Mark[] = [];
  /** Turn and shift applied to everything added after `place` (a two-pin part drawn along x). */
  private frame = new THREE.Matrix4();
  private turn = 0;

  place(x: number, y: number, angle: number) {
    this.frame = new THREE.Matrix4().makeRotationZ(angle).setPosition(x, y, 0);
    this.turn = angle;
  }

  /** Adds what `draw` draws after moving it by `m` (a barrel drawn upright, then laid down). */
  within(m: THREE.Matrix4, draw: () => void) {
    const kept = this.frame;
    this.frame = kept.clone().multiply(m);
    draw();
    this.frame = kept;
  }

  /** Lays what `draw` draws along +z down so that it points to -y, starting at y0 with its axis at (x, z). */
  lying(x: number, y0: number, z: number, draw: () => void) {
    this.within(new THREE.Matrix4().set(1, 0, 0, x, 0, 0, -1, y0, 0, 1, 0, z, 0, 0, 0, 1), draw);
  }

  private add(mat: string, g: THREE.BufferGeometry) {
    const n = g.index ? g.toNonIndexed() : g;
    if (n !== g) g.dispose();
    n.deleteAttribute("uv");
    n.clearGroups();
    n.applyMatrix4(this.frame);
    const list = this.parts.get(mat);
    if (list) list.push(n);
    else this.parts.set(mat, [n]);
  }

  mark(m: Mark) {
    const p = new THREE.Vector3(m.x, m.y, m.z).applyMatrix4(this.frame);
    this.marks.push({ ...m, x: p.x, y: p.y, z: p.z, angle: m.angle + this.turn });
  }

  /** Straight or drafted box from z0 to z1: `[w0, d0]` at the bottom, `[w1, d1]` at the top. */
  prism(mat: string, cx: number, cy: number, z0: number, z1: number, [w0, d0]: P2, [w1, d1]: P2 = [w0, d0]) {
    const ring = (w: number, d: number, z: number) => [[-w / 2, -d / 2, z], [w / 2, -d / 2, z], [w / 2, d / 2, z], [-w / 2, d / 2, z]].map(([x, y, h]) => [cx + x, cy + y, h]);
    const b = ring(w0, d0, z0);
    const t = ring(w1, d1, z1);
    this.quads(mat, [[b[0], b[3], b[2], b[1]], [t[0], t[1], t[2], t[3]], ...[0, 1, 2, 3].map((i) => [b[i], b[(i + 1) % 4], t[(i + 1) % 4], t[i]])]);
  }

  /** Flat-shaded quads, each counter-clockwise seen from outside. */
  private quads(mat: string, qs: number[][][]) {
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.Float32BufferAttribute(qs.flatMap(([a, b, c, d]) => [a, b, c, a, c, d].flat()), 3));
    g.computeVertexNormals();
    this.add(mat, g);
  }

  /** Box with rounded edges, standing on z0. */
  rounded(mat: string, cx: number, cy: number, z0: number, w: number, d: number, h: number, r: number) {
    const g = new RoundedBoxGeometry(w, d, h, 2, Math.min(r, w * 0.49, d * 0.49, h * 0.49));
    g.translate(cx, cy, z0 + h / 2);
    this.add(mat, g);
  }

  /** Upright cylinder or cone standing on z0. */
  cylinder(mat: string, cx: number, cy: number, z0: number, r: number, h: number, rTop = r, segments = 24) {
    const g = new THREE.CylinderGeometry(rTop, r, h, segments);
    g.rotateX(Math.PI / 2);
    g.translate(cx, cy, z0 + h / 2);
    this.add(mat, g);
  }

  /** Cylinder lying along x. */
  rod(mat: string, x0: number, x1: number, cy: number, cz: number, r: number, segments = 20) {
    const g = new THREE.CylinderGeometry(r, r, x1 - x0, segments);
    g.rotateZ(Math.PI / 2);
    g.translate((x0 + x1) / 2, cy, cz);
    this.add(mat, g);
  }

  /** Solid of revolution about z from an upward [radius, z] profile. */
  lathe(mat: string, cx: number, cy: number, profile: readonly P2[], segments = 32) {
    const g = new THREE.LatheGeometry(profile.map(([r, z]) => new THREE.Vector2(r, z)), segments);
    g.rotateX(Math.PI / 2);
    g.translate(cx, cy, 0);
    this.add(mat, g);
  }

  sphere(mat: string, cx: number, cy: number, cz: number, r: number, squash = 1, coarse = false) {
    const g = coarse ? new THREE.SphereGeometry(r, 8, 6) : new THREE.SphereGeometry(r, 12, 8);
    g.scale(1, 1, squash);
    g.translate(cx, cy, cz);
    this.add(mat, g);
  }

  /** Extrudes a closed shape (with holes) upwards from z0. */
  extrude(mat: string, shape: THREE.Shape, z0: number, h: number) {
    const g = new THREE.ExtrudeGeometry(shape, { depth: h, bevelEnabled: false, curveSegments: 10 });
    g.translate(0, 0, z0);
    this.add(mat, g);
  }

  /** Extrudes a shape drawn in (x, z) along y, from y0 to y1. */
  extrudeY(mat: string, shape: THREE.Shape, y0: number, y1: number) {
    const g = new THREE.ExtrudeGeometry(shape, { depth: y1 - y0, bevelEnabled: false, curveSegments: 10 });
    g.rotateX(Math.PI / 2); // (x, z, depth) -> (x, -depth, z)
    g.translate(0, y1, 0);
    this.add(mat, g);
  }

  /**
   * A bent metal strip: its centre line in (outward, z), `t` thick and `width` across, starting at
   * (ox, oy) and running outward along `angle`.
   */
  strip(mat: string, line: readonly P2[], t: number, width: number, ox: number, oy: number, angle: number) {
    const pts = bend(line, t * 1.6);
    const normal = (a: P2, b: P2): P2 => {
      const d = Math.hypot(b[0] - a[0], b[1] - a[1]) || 1;
      return [-(b[1] - a[1]) / d, (b[0] - a[0]) / d];
    };
    const edge = pts.map((p, i) => {
      const n0 = normal(pts[Math.max(i - 1, 0)], pts[Math.max(i, 1)]);
      const n1 = normal(pts[Math.min(i, pts.length - 2)], pts[Math.min(i + 1, pts.length - 1)]);
      const [mx, mz] = [n0[0] + n1[0], n0[1] + n1[1]];
      const k = t / Math.max(mx * n0[0] + mz * n0[1], 0.5);
      return { up: [p[0] + (mx * k) / 2, p[1] + (mz * k) / 2] as P2, low: [p[0] - (mx * k) / 2, p[1] - (mz * k) / 2] as P2 };
    });
    const [c, s] = [Math.cos(angle), Math.sin(angle)];
    const at = ([u, z]: P2, v: number) => [ox + u * c - v * s, oy + u * s + v * c, z];
    const h = width / 2;
    const qs: number[][][] = [];
    for (let i = 0; i < edge.length - 1; i++) {
      const [a, b] = [edge[i], edge[i + 1]];
      qs.push([at(a.up, -h), at(b.up, -h), at(b.up, h), at(a.up, h)]);
      qs.push([at(a.low, h), at(b.low, h), at(b.low, -h), at(a.low, -h)]);
      qs.push([at(a.low, -h), at(b.low, -h), at(b.up, -h), at(a.up, -h)]);
      qs.push([at(a.low, h), at(a.up, h), at(b.up, h), at(b.low, h)]);
    }
    const [e0, e1] = [edge[0], edge[edge.length - 1]];
    qs.push([at(e0.low, -h), at(e0.up, -h), at(e0.up, h), at(e0.low, h)]);
    qs.push([at(e1.low, -h), at(e1.low, h), at(e1.up, h), at(e1.up, -h)]);
    this.quads(mat, qs);
  }

  build(): PackageModel {
    const solids = new Map<string, THREE.BufferGeometry>();
    const box = new THREE.Box3();
    this.parts.forEach((list, mat) => {
      const g = list.length === 1 ? list[0] : mergeGeometries(list);
      if (list.length > 1) list.forEach((x) => x.dispose());
      g.computeBoundingBox();
      if (g.boundingBox) box.union(g.boundingBox);
      solids.set(mat, g);
    });
    return { solids, marks: this.marks, box };
  }
}

/** Rounded rectangle centred on (cx, cy). */
export function roundedRect(cx: number, cy: number, w: number, h: number, r: number): THREE.Shape {
  const [x0, x1, y0, y1] = [cx - w / 2, cx + w / 2, cy - h / 2, cy + h / 2];
  const q = Math.min(r, w / 2, h / 2);
  const s = new THREE.Shape();
  s.moveTo(x0 + q, y0);
  s.lineTo(x1 - q, y0);
  s.absarc(x1 - q, y0 + q, q, -Math.PI / 2, 0, false);
  s.lineTo(x1, y1 - q);
  s.absarc(x1 - q, y1 - q, q, 0, Math.PI / 2, false);
  s.lineTo(x0 + q, y1);
  s.absarc(x0 + q, y1 - q, q, Math.PI / 2, Math.PI, false);
  s.lineTo(x0, y0 + q);
  s.absarc(x0 + q, y0 + q, q, Math.PI, (3 * Math.PI) / 2, false);
  return s;
}
