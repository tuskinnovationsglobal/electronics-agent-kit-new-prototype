// Hollow bodies in 3D (ADR-0121): a shield can is walls and a lid, the lid comes off, and what stands
// under it is drawn at its own height and can be picked.
import { describe, expect, it } from "vitest";
import * as THREE from "three";
import { shieldBoard } from "../render/fixtures";
import type { FootprintDef, Side, Snapshot } from "../types";
import { classify, drawnHeight } from "./classify";
import { buildPackage, packageKey } from "./packages";
import { grown } from "./parts/electromech";
import { PartsModel } from "./partsModel";
import { buildScene, surfaceOf, type BoardScene, type ScenePart } from "./scene";

const MM = 1_000_000;
const footprintOf = (s: Snapshot) => (s.project.library as unknown as Record<string, { footprint: FootprintDef }>).CAN.footprint;
const canOf = (s: Snapshot) => buildScene(s).parts.find((p) => p.footprintId === "fp_can")!.pkg;
/** Heights at which a vertical line at (x, y) of the footprint meets the metal, highest first. */
const column = (s: Snapshot, x: number, y: number) => {
  const both = new THREE.MeshBasicMaterial({ side: THREE.DoubleSide });
  const ray = new THREE.Raycaster(new THREE.Vector3(x, y, 50), new THREE.Vector3(0, 0, -1));
  return ray.intersectObjects([...buildPackage(canOf(s), 1.67)!.solids.values()].map((g) => new THREE.Mesh(g, both))).map((h) => h.point.z);
};
const group = (m: PartsModel, sc: BoardScene) => m.build(sc, new Set());
const down = (x: number, y: number) => new THREE.Ray(new THREE.Vector3(x, 50, -y), new THREE.Vector3(0, -1, 0));

describe("a can from body_cavity", () => {
  it("has walls on the middle of its lands and a lid from the clear height to the body height", () => {
    const pkg = canOf(shieldBoard());
    expect(pkg.cavity).toMatchObject({ clear: 5.8, stated: true });
    const m = buildPackage(pkg, 1.67)!;
    const [wall, lid] = [m.solids.get("steel")!.boundingBox!, m.solids.get("lid")!.boundingBox!];
    expect([lid.min.z, lid.max.z].map((v) => v.toFixed(3))).toEqual(["5.800", "6.000"]);
    expect(wall.max.z).toBeCloseTo(5.8, 3);
    // The lands are centred 9.5 and 7 mm from the origin.
    expect([lid.max.x, lid.max.y, lid.min.x, lid.min.y].map((v) => Number(v.toFixed(3)))).toEqual([9.6, 7.1, -9.6, -7.1]);
    // Over the room only the lid's sheet; in the wall, metal from the board up.
    expect(column(shieldBoard(), 0.37, 0.21).every((z) => z > 5.79)).toBe(true);
    expect(Math.min(...column(shieldBoard(), 0.37, 7.03))).toBeLessThan(0.1);
  });

  it("an open frame has no lid and is as high as the library says", () => {
    const s = shieldBoard();
    footprintOf(s).body_cavity = { clear_height: null, open_top: true };
    const m = buildPackage(canOf(s), 1.67)!;
    expect([...m.solids.keys()]).toEqual(["steel"]);
    expect(m.box.max.z).toBeCloseTo(6, 3);
    expect(column(s, 0.37, 0.21)).toEqual([]);
  });

  it("the cavity decides, not the name; a ring nobody described is hollow only when nothing names the part", () => {
    const s = shieldBoard();
    footprintOf(s).name = "RF-SECTION";
    expect(classify(canOf(s))).toBe("shield");
    footprintOf(s).body_cavity = null;
    expect(classify(canOf(s))).toBe("shield");
    footprintOf(s).name = "Fiducial_1mm";
    expect(classify(canOf(s))).toBe("none");
    delete footprintOf(s).courtyard;
    footprintOf(s).name = "RF-SECTION";
    expect(classify(canOf(s))).toBe("generic");
  });

  it("without a body height it is one sheet higher than the room; without a clear height the lid is one sheet", () => {
    const s = shieldBoard();
    footprintOf(s).body_height = null;
    expect(drawnHeight(canOf(s), "shield")).toBeCloseTo(6, 6);
    const t = shieldBoard();
    footprintOf(t).body_cavity = { clear_height: null };
    expect(buildPackage(canOf(t), 1.67)!.solids.get("lid")!.boundingBox!.min.z).toBeCloseTo(5.8, 3);
  });

  it("follows a round room given with arcs, and several rooms", () => {
    const s = shieldBoard();
    const half = (edge: number) => ({ edge, sweep_deg: 180 });
    const ring = { points: [{ x: -6 * MM, y: 0 }, { x: 6 * MM, y: 0 }], arcs: [half(0), half(1)] };
    footprintOf(s).body_cavity = { outlines: [ring], clear_height: 5.8 * MM };
    const [room] = canOf(s).cavity!.rooms;
    expect(room.length).toBeGreaterThan(20);
    for (const [x, y] of room) expect(Math.hypot(x, y)).toBeCloseTo(6, 4);
    const lid = buildPackage(canOf(s), 1.67)!.solids.get("lid")!.boundingBox!;
    // Round, one land's middle (7 mm) from the origin: the flattened circle's corners reach a little further.
    expect(lid.max.y).toBeGreaterThan(7.05);
    expect(lid.max.y).toBeLessThan(7.2);
    const square = (x: number) => ({ points: [[-3, -3], [3, -3], [3, 3], [-3, 3]].map(([a, b]) => ({ x: (x + a) * MM, y: b * MM })) });
    footprintOf(s).body_cavity = { outlines: [square(-5), square(5)], clear_height: 5.8 * MM };
    expect(Math.min(...column(s, -5.1, 0.2), ...column(s, 5.1, 0.2))).toBeGreaterThan(5.7);
    expect(packageKey(canOf(s), 1.67)).not.toBe(packageKey(canOf(shieldBoard()), 1.67));
  });

  it("an outline grows by the same distance on every side, whichever way it runs", () => {
    const square: [number, number][] = [[0, 0], [2, 0], [2, 2], [0, 2]];
    for (const ring of [square, [...square].reverse(), [...square, [0, 0] as [number, number]]]) {
      const g = grown(ring, 0.5);
      expect(g).toHaveLength(4);
      expect([Math.min(...g.map((p) => p[0])), Math.max(...g.map((p) => p[0])), Math.min(...g.map((p) => p[1])), Math.max(...g.map((p) => p[1]))]).toEqual([-0.5, 2.5, -0.5, 2.5]);
    }
  });
});

describe("parts under a can", () => {
  it.each(["top", "bottom"] as Side[])("on the %s: they keep their own height, below the lid", (side) => {
    const s = shieldBoard();
    for (const f of s.geometry.footprints) f.side = side;
    const sc = buildScene(s);
    const m = new PartsModel();
    group(m, sc);
    const rise = (id: string) => {
      const b = m.boxes.get(id)!;
      return side === "top" ? b.max.y - surfaceOf(sc, side) : surfaceOf(sc, side) - b.min.y;
    };
    expect(rise("fp_1")).toBeCloseTo(1.754, 1);
    expect(rise("fp_2")).toBeCloseTo(0.45, 1);
    expect(rise("fp_can")).toBeCloseTo(6, 2);
    m.dispose();
  });

  it("the lid comes off: not drawn, not picked, and it stays off when the parts are rebuilt", () => {
    const sc = buildScene(shieldBoard());
    const m = new PartsModel();
    const calls = group(m, sc).children.length;
    expect(m.pick(down(22, 15), sc)).toBe("fp_can");
    m.setLids(false);
    expect(m.stats().drawCalls).toBe(calls - 1);
    expect(m.pick(down(22, 15), sc)).toBe("fp_1");
    expect(m.pick(down(22, 22), sc)).toBe("fp_can");
    // Between the parts in the hollow there is nothing to pick.
    expect(m.pick(down(28, 11), sc)).toBeNull();
    expect(m.ghost("fp_can", new THREE.MeshBasicMaterial())!.children).toHaveLength(1);
    expect(group(m, sc).children.length).toBe(calls - 1);
    m.setLids(true);
    expect(m.stats().drawCalls).toBe(calls);
    expect(m.pick(down(22, 15), sc)).toBe("fp_can");
    m.dispose();
  });

  it("budget: twenty equal cans are two draw calls and few triangles", () => {
    const sc = buildScene(shieldBoard());
    const can = sc.parts.find((p) => p.footprintId === "fp_can")!;
    sc.parts = Array.from({ length: 20 }, (_, i): ScenePart => ({ ...can, footprintId: `can_${i}`, x: 30 * i, side: i % 2 ? "bottom" : "top" }));
    const m = new PartsModel();
    expect(group(m, sc).children.filter((o) => o.name !== "markings")).toHaveLength(2);
    expect(m.stats().uniqueTriangles).toBeLessThan(400);
    m.dispose();
  });
});
