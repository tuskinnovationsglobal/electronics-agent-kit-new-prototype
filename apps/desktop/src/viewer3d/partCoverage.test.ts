// Which generator every library footprint gets, and that what it draws stands on that footprint: metal
// on its pads, pins through its holes, the library height, the right side of the board (ADR-0086).
import { describe, expect, it } from "vitest";
import * as THREE from "three";
import { galleryBoard } from "../render/qa/partsBoard";
import { classify, drawnHeight, PACKAGE_KINDS, type PackageInput } from "./classify";
import { LIBRARY, SAMPLES } from "./fixtures/samples";
import { buildPackage, isGenericModel } from "./packages";
import { PartsModel } from "./partsModel";
import { buildScene, surfaceOf, type BoardScene, type ScenePart } from "./scene";
import type { PackageModel } from "./solid";

const BOARD = 1.67;
const drawn = [...LIBRARY.map((r) => ({ name: r.pkg.footprint, pkg: r.pkg })), ...SAMPLES.map((s) => ({ name: s.pkg.footprint, pkg: s.pkg }))].filter((r, i, all) => all.findIndex((q) => JSON.stringify([q.name, q.pkg.pads, q.pkg.height]) === JSON.stringify([r.name, r.pkg.pads, r.pkg.height])) === i);
const models = new Map(drawn.map((r) => [r, buildPackage(r.pkg, BOARD)] as const));

describe("coverage", () => {
  it("no built-in part and no generated package family falls back to the generic model", () => {
    expect(LIBRARY.filter((r) => isGenericModel(r.pkg)).map((r) => `${r.id} (${r.pkg.footprint})`)).toEqual([]);
    expect(LIBRARY.filter((r) => !r.family).length).toBeGreaterThan(200);
  });

  it("only bare copper has no body: test pads, mounting holes, fiducials", () => {
    const bare = LIBRARY.filter((r) => classify(r.pkg) === "none").map((r) => r.pkg.footprint);
    expect(bare.filter((f) => !/^(TestP|MountingHole|Fiducial|PogoPads)/.test(f))).toEqual([]);
  });

  it("the coverage table is current", async () => {
    const table = (title: string, rows: { kind: string; footprint: string }[]) => {
      const by = new Map<string, string[]>();
      for (const r of rows) by.set(r.kind, [...(by.get(r.kind) ?? []), r.footprint]);
      const lines = [...by].sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, v]) => `| ${k === "none" ? "no body (bare copper)" : k} | ${v.length} | ${[...new Set(v)].sort().join(", ")} |`);
      return `## ${title}: ${rows.length}\n\n| Generator | Parts | Footprints |\n|---|---|---|\n${lines.join("\n")}\n`;
    };
    const of = (family: boolean) => LIBRARY.filter((r) => r.family === family).map((r) => ({ kind: classify(r.pkg), footprint: r.pkg.footprint }));
    await expect(
      `# 3D model per footprint\n\nWritten by \`partCoverage.test.ts\` (\`npx vitest run src/viewer3d -u\`).\n\n${table("Built-in parts", of(false))}\n${table("Generated package families (one example each)", of(true))}\n${table("Other packages, by hand-written example footprint", SAMPLES.map((s) => ({ kind: classify(s.pkg), footprint: s.pkg.footprint })))}`,
    ).toMatchFileSnapshot("fixtures/coverage.md");
  });

  it.each(SAMPLES.map((s) => [s.pkg.footprint, s] as const))("%s", (_, s) => {
    expect(classify(s.pkg)).toBe(s.kind);
  });

  it("every generator is exercised by a footprint of this list", () => {
    const used = new Set(drawn.map((r) => classify(r.pkg)));
    expect(PACKAGE_KINDS.filter((k) => !used.has(k))).toEqual([]);
  });
});

const METAL = ["tin", "solder", "gold", "steel", "brass", "copper", "aluminium"];
function vertices(m: PackageModel, materials: string[], visit: (x: number, y: number, z: number, material: string) => void) {
  for (const k of materials) {
    const a = m.solids.get(k)?.getAttribute("position");
    if (a) for (let i = 0; i < a.count; i++) visit(a.getX(i), a.getY(i), a.getZ(i), k);
  }
}
const TOL = 0.02;
const onPad = (p: PackageInput["pads"][number], x: number, y: number) => Math.abs(x - p.x) <= p.sx / 2 + TOL && Math.abs(y - p.y) <= p.sy / 2 + TOL;

/** What is wrong with how a model stands on its pads. */
function misplaced(p: PackageInput, m: PackageModel): string[] {
  const bad = new Set<string>();
  const touched = new Set<number>();
  const deep = new Map<number, number>();
  vertices(m, METAL, (x, y, z, k) => {
    if (z > 0.05) return;
    if (z >= -0.03) {
      p.pads.forEach((q, i) => onPad(q, x, y) && touched.add(i));
      if (z <= 0.03 && !p.pads.some((q) => onPad(q, x, y))) bad.add(`${k} touches the board off its pads near (${x.toFixed(1)}, ${y.toFixed(1)})`);
      return;
    }
    const i = p.pads.findIndex((q) => q.drill !== null && Math.hypot(x - q.x, y - q.y) <= (k === "solder" || z < -BOARD ? Math.min(q.sx, q.sy) : q.drill) / 2 + TOL);
    if (i < 0) bad.add(`${k} passes the board outside a hole near (${x.toFixed(1)}, ${y.toFixed(1)})`);
    else {
      touched.add(i);
      deep.set(i, Math.min(deep.get(i) ?? 0, z));
    }
  });
  p.pads.forEach((q, i) => {
    if (!touched.has(i)) bad.add(`nothing stands on pad ${q.number}`);
    if (q.drill !== null && (deep.get(i) ?? 0) > -BOARD - 0.3) bad.add(`no pin through pad ${q.number}`);
  });
  for (const [k] of m.solids) if (!METAL.includes(k)) vertices(m, [k], (_x, _y, z) => z < -0.001 && bad.add(`${k} is below the board surface`));
  return [...bad];
}

describe("alignment", () => {
  it("leads and terminals touch the board only inside pads, and pins go through holes and come out", () => {
    const report = drawn.flatMap((r) => {
      const m = models.get(r);
      // A standoff and a bolted lug fill or cap their hole instead of sending a pin through it; an
      // edge-launch jack straddles the board edge, with its flange beside the board and legs under it.
      if (!m || ["standoff", "lug"].includes(classify(r.pkg)) || /EdgeMount/.test(r.name)) return [];
      return misplaced(r.pkg, m).slice(0, 3).map((b) => `${r.name}: ${b}`);
    });
    expect(report).toEqual([]);
  });

  it("models are as high as the library says, else nominal for the package", () => {
    // A lug's bolt, and right-angle headers and SMA jacks, whose height follows rows and axis, are left out.
    const report = drawn.flatMap((r) => {
      const [m, kind] = [models.get(r), classify(r.pkg)];
      if (!m || ["lug", "header-angled", "sma"].includes(kind)) return [];
      const want = drawnHeight(r.pkg, kind);
      const off = m.box.max.z - want;
      return Math.abs(off) <= Math.max(0.12, want * 0.12) ? [] : [`${r.name}: ${m.box.max.z.toFixed(2)} instead of ${want}`];
    });
    expect(report).toEqual([]);
  });

  it("bodies stay inside the courtyard", () => {
    // These hang over the board edge or run on to their mating half by design.
    const over = ["header-angled", "sma", "bnc", "tab-tht"];
    const report = drawn.flatMap((r) => {
      const m = models.get(r);
      if (!m || over.includes(classify(r.pkg))) return [];
      const out = Math.max(m.box.max.x - r.pkg.halfW, -m.box.min.x - r.pkg.halfW, m.box.max.y - r.pkg.halfH, -m.box.min.y - r.pkg.halfH);
      return out > 0.15 ? [`${r.name}: ${out.toFixed(2)} mm outside`] : [];
    });
    expect(report).toEqual([]);
  });

  it("gull-wing bodies stand off the board, leadless ones do not", () => {
    const low = (f: string) => {
      const r = drawn.find((d) => d.name === f)!;
      return models.get(r)!.solids.get("epoxy")!.boundingBox!.min.z;
    };
    for (const f of ["SOIC-8_3.9x4.9mm_P1.27mm", "TSSOP-20_4.4x6.5mm_P0.65mm", "LQFP-48_7x7mm_P0.5mm", "SOT-23"]) {
      expect(low(f), f).toBeGreaterThanOrEqual(0.06);
      expect(low(f), f).toBeLessThanOrEqual(0.15);
    }
    expect(low("QFN-32-1EP_5x5mm_P0.5mm")).toBeLessThan(0.05);
  });

  it("the pin 1 mark is over the pin 1 corner", () => {
    for (const f of ["SOIC-8_3.9x4.9mm_P1.27mm", "LQFP-48_7x7mm_P0.5mm", "QFN-32-1EP_5x5mm_P0.5mm", "BGA-256_14x14mm_P0.8mm", "DIP-8_W7.62mm"]) {
      const r = drawn.find((d) => d.name === f)!;
      const at = models.get(r)!.solids.get("dimple")!.boundingBox!.getCenter(new THREE.Vector3());
      const one = r.pkg.pads.find((q) => q.number === "1" || q.number === "A1")!;
      expect([Math.sign(at.x), Math.sign(at.y)], f).toEqual([Math.sign(one.x), Math.sign(one.y)]);
    }
  });

  it("the leads of a disc capacitor reach into the disc", () => {
    const m = models.get(drawn.find((d) => classify(d.pkg) === "disc")!)!;
    const disc = m.solids.get("disc")!.boundingBox!;
    const [at, r] = [disc.getCenter(new THREE.Vector3()), (disc.max.z - disc.min.z) / 2];
    const sides = new Set<number>();
    vertices(m, ["tin"], (x, y, z) => Math.hypot(x - at.x, z - at.z) < r * 0.9 && y > disc.min.y && y < disc.max.y && sides.add(Math.sign(x - at.x)));
    expect([...sides].sort()).toEqual([-1, 1]);
  });

  it("a shield can is hollow, and open when the library says it has no lid", () => {
    const { pkg } = drawn.find((d) => d.name === "Shield_20x15mm")!;
    const middle = (p: PackageInput) => {
      const ray = new THREE.Raycaster(new THREE.Vector3(0.37, 0.21, 50), new THREE.Vector3(0, 0, -1));
      const both = new THREE.MeshBasicMaterial({ side: THREE.DoubleSide });
      return ray.intersectObjects([...buildPackage(p, BOARD)!.solids.values()].map((g) => new THREE.Mesh(g, both))).map((hit) => hit.point.z);
    };
    // Only the sheet of the lid is over the middle: nothing fills the room below.
    expect(Math.min(...middle(pkg))).toBeGreaterThan(5.7);
    expect(middle({ ...pkg, openTop: true })).toEqual([]);
  });

  it("a pad on the board's other side gets no lead", () => {
    const { snap, geometry } = galleryBoard("placement");
    const fp = snap.geometry.footprints[0];
    fp.pads[0].side = fp.side === "top" ? "bottom" : "top";
    expect(buildScene(snap, undefined, geometry).parts[0].pkg.pads.map((p) => p.number)).toEqual(fp.pads.slice(1).map((p) => p.number));
  });

  it("at every rotation, on both sides, leads land on the board's pads and the body is on its own side", () => {
    const { snap, geometry } = galleryBoard("placement");
    const sc = buildScene(snap, undefined, geometry);
    const parts = new PartsModel();
    const group = parts.build(sc, new Set());
    group.updateMatrixWorld(true);
    const seen = new Set(sc.parts.map((p) => `${p.side}${p.rotationDeg}`));
    expect(seen.size).toBe(8);
    const report = new Set<string>();
    const v = new THREE.Vector3();
    for (const part of sc.parts) {
      const surface = surfaceOf(sc, part.side);
      const up = part.side === "top" ? 1 : -1;
      const pads = snap.geometry.footprints.find((f) => f.id === part.footprintId)!.pads;
      const ghost = parts.ghost(part.footprintId, new THREE.MeshBasicMaterial())!;
      ghost.updateMatrixWorld(true);
      const hit = new Set<number>();
      ghost.children.forEach((o) => {
        const mesh = o as THREE.Mesh;
        const a = mesh.geometry.getAttribute("position");
        for (let i = 0; i < a.count; i++) {
          v.fromBufferAttribute(a as THREE.BufferAttribute, i).applyMatrix4(mesh.matrixWorld);
          const z = (v.y - surface) * up;
          if (z < -0.03 || z > 0.03) continue;
          const at = pads.findIndex((q) => Math.abs(v.x - q.position.x / 1e6) <= q.size_x / 2e6 + TOL && Math.abs(-v.z - q.position.y / 1e6) <= q.size_y / 2e6 + TOL);
          if (at < 0) report.add(`${part.pkg.footprint} ${part.side} ${part.rotationDeg}`);
          else hit.add(at);
        }
      });
      const surfacePads = pads.filter((q) => q.kind === "smd").length;
      if (surfacePads === pads.length && hit.size < pads.length) report.add(`${part.pkg.footprint} ${part.side} ${part.rotationDeg}: ${hit.size} of ${pads.length} pads`);
      const box = parts.boxes.get(part.footprintId)!;
      const rise = part.side === "top" ? box.max.y - surface : surface - box.min.y;
      if (Math.abs(rise - drawnHeight(part.pkg, classify(part.pkg))) > 0.15) report.add(`${part.pkg.footprint} ${part.side}: rises ${rise.toFixed(2)}`);
    }
    expect([...report]).toEqual([]);
    parts.dispose();
  });
});

describe("budget", () => {
  it("a board of 666 parts is a few hundred draw calls and under a million triangles", () => {
    // The mix of a dense instrument board: mostly chip passives, then small ICs, connectors, a BGA.
    const mix: [string, number][] = [
      ["R_0402", 210], ["R_0603", 60], ["C_0402", 190], ["C_0603", 50], ["C_0805", 30], ["C_1206", 10], ["L_0603", 12], ["FB_0603", 12], ["LED_0603", 8], ["SOT-23", 16], ["SOT-23-5", 8], ["SOIC-8_3.9x4.9mm_P1.27mm", 10], ["TSSOP-20_4.4x6.5mm_P0.65mm", 6],
      ["QFN-32-1EP_5x5mm_P0.5mm", 6], ["LQFP-144_20x20mm_P0.5mm", 1], ["BGA-256_14x14mm_P0.8mm", 2], ["D_SMA", 6], ["CP_Elec_6.3x5.4", 6], ["L_SMD_5x5", 5], ["Crystal_SMD_3225-4Pin", 3], ["PinHeader_2x05_P2.54mm", 4], ["PinHeader_1x04_P2.54mm", 4], ["USB_C_Receptacle_16P_TopMount", 1], ["TerminalBlock_1x02_P5.08mm", 2], ["SW_Tactile_6x6_SMD", 4],
    ];
    const parts = mix.flatMap(([f, n]) => {
      const pkg = drawn.find((d) => d.name === f)!.pkg;
      return Array.from({ length: n }, (_, i): ScenePart => ({ footprintId: `${f}-${i}`, refdes: "", componentId: "", side: i % 4 ? "top" : "bottom", x: i, y: 0, rotationDeg: 90 * (i % 4), model: null, pkg }));
    });
    expect(parts.length).toBe(666);
    const layer = (key: "top" | "bottom", y: number) => ({ layer: key, key, name: key, colour: "#000", y, thickness: 0.035 });
    const sc = { thickness: 1.6, layers: [layer("top", 0.8175), layer("bottom", -0.8175)], parts } as unknown as BoardScene;
    const model = new PartsModel();
    const group = model.build(sc, new Set());
    const stats = model.stats();
    console.log("3D budget", JSON.stringify(stats));
    expect(stats.parts).toBe(666);
    // One instanced mesh per material of a package, whatever its count.
    expect(group.children.length).toBe(stats.drawCalls);
    expect(stats.drawCalls).toBeLessThan(150);
    expect(stats.triangles).toBeLessThan(1_000_000);
    model.dispose();
  });

  it("no single model is out of proportion", () => {
    const heavy = drawn.map((r) => [r.name, [...(models.get(r)?.solids.values() ?? [])].reduce((a, g) => a + g.getAttribute("position").count / 3, 0)] as const).filter(([, n]) => n > 45_000);
    expect(heavy).toEqual([]);
  });
});
