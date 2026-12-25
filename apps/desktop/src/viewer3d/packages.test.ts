// ADR-0086: which package model a footprint gets, and that the generated solids have the size, side
// and lead count the footprint says.
import { describe, expect, it } from "vitest";
import * as THREE from "three";
import { chipSize, classify, drawnHeight, leadLayout, ledColour, namedBody, resistorCode, type LocalPad, type PackageInput, type PackageKind } from "./classify";
import { buildPackage, packageKey } from "./packages";
import { PartsModel } from "./partsModel";
import type { BoardScene, ScenePart } from "./scene";

const pad = (number: string, x: number, y: number, sx: number, sy: number, over: Partial<LocalPad> = {}): LocalPad => ({ number, x, y, sx, sy, round: false, drill: null, ...over });
const part = (over: Partial<PackageInput>): PackageInput => ({ footprint: "", component: "", category: "", refdes: "U1", value: "", mpn: null, height: null, halfW: 2, halfH: 2, pads: [], ...over });
const pair = (half: number, sx: number, sy: number) => [pad("1", -half, 0, sx, sy), pad("2", half, 0, sx, sy)];
const pins = (n: number, pitch = 2.54) => Array.from({ length: n }, (_, i) => pad(String(i + 1), 0, -i * pitch, 1.7, 1.7, { drill: 1 }));

const soic8 = Array.from({ length: 8 }, (_, i) => (i < 4 ? pad(String(i + 1), -2.7, 1.905 - i * 1.27, 1.55, 0.6) : pad(String(i + 1), 2.7, -1.905 + (i - 4) * 1.27, 1.55, 0.6)));
const SOIC = part({ footprint: "SOIC-8_3.9x4.9mm_P1.27mm", component: "ATTINY85_SOIC-8", pads: soic8, height: 1.75, halfW: 3.7, halfH: 2.7 });
const quad = (perSide: number, pitch: number, at: number, len: number, wid: number) =>
  [0, 1, 2, 3].flatMap((side) =>
    Array.from({ length: perSide }, (_, i) => {
      const t = (i - (perSide - 1) / 2) * pitch;
      const n = String(side * perSide + i + 1);
      return side === 0 ? pad(n, -at, -t, len, wid) : side === 1 ? pad(n, t, -at, wid, len) : side === 2 ? pad(n, at, t, len, wid) : pad(n, -t, at, wid, len);
    }),
  );
const LQFP = part({ footprint: "LQFP-48_7x7mm_P0.5mm", pads: quad(12, 0.5, 4.16, 1.475, 0.3), height: 1.6, halfW: 5.2, halfH: 5.2 });
const QFN = part({ footprint: "QFN-16-1EP_3x3mm_P0.5mm", pads: [...quad(4, 0.5, 1.45, 0.8, 0.25), pad("17", 0, 0, 1.7, 1.7)], height: 0.9, halfW: 2.1, halfH: 2.1 });
const R0603 = part({ footprint: "R_0603", component: "R_0603 Resistor 0603", category: "Resistor", refdes: "R1", value: "10k", height: 0.45, pads: pair(0.825, 0.8, 0.95), halfW: 1.5, halfH: 0.75 });

describe("classify", () => {
  const cases: [string, Partial<PackageInput>, PackageKind][] = [
    ["chip resistor", R0603, "resistor"],
    ["MLCC", { footprint: "C_0805_2012Metric", refdes: "C1", pads: pair(0.95, 1, 1.45) }, "capacitor"],
    ["chip inductor", { footprint: "L_0603_1608Metric", refdes: "L1", pads: pair(0.8, 0.8, 0.95) }, "inductor"],
    ["power inductor", { footprint: "L_Bourns_SRP1038A_10x11.3mm", refdes: "L1", pads: pair(4, 3, 3) }, "power-inductor"],
    ["chip LED", { footprint: "LED_0603", component: "LED_0603 LED 0603", category: "LED", refdes: "D1", pads: pair(0.8, 0.8, 0.95) }, "led"],
    ["leaded LED", { footprint: "LED_D5.0mm", refdes: "D1", pads: pins(2) }, "led-tht"],
    ["SMA diode", { footprint: "D_SMA", refdes: "D2", pads: pair(2, 2.5, 1.8) }, "diode"],
    ["tantalum", { footprint: "CP_EIA-3528-21_Kemet-B", component: "Tantalum capacitor", refdes: "C1", pads: pair(1.5, 1.6, 2.3) }, "tantalum"],
    ["SMD electrolytic", { footprint: "CP_Elec_6.3x5.4", refdes: "C1", pads: pair(2.6, 3.5, 1.6) }, "electrolytic"],
    ["leaded electrolytic", { footprint: "CP_Radial_D8.0mm_P3.50mm", refdes: "C1", pads: pins(2, 3.5) }, "electrolytic-tht"],
    ["SOT-23", { footprint: "SOT-23", refdes: "Q1", pads: [pad("1", -1.1, 0.95, 1.3, 0.6), pad("2", -1.1, -0.95, 1.3, 0.6), pad("3", 1.1, 0, 1.3, 0.6)] }, "gullwing"],
    ["SOIC", SOIC, "gullwing"],
    ["SOIC named LED driver", { ...SOIC, component: "LED driver" }, "gullwing"],
    ["LQFP", LQFP, "quad-gullwing"],
    ["QFN", QFN, "no-lead"],
    ["DFN", { footprint: "Sensirion_DFN-4_1.5x1.5mm_P0.8mm", pads: [pad("1", -0.7, 0.4, 0.55, 0.3), pad("2", -0.7, -0.4, 0.55, 0.3), pad("3", 0.7, -0.4, 0.55, 0.3), pad("4", 0.7, 0.4, 0.55, 0.3)] }, "no-lead"],
    ["RF module", { footprint: "ESP32-C3-MINI-1", pads: quad(5, 0.8, 6, 0.8, 0.4) }, "module"],
    ["the chip of that module", { footprint: "QFN-32-1EP_5x5mm_P0.5mm", component: "ESP32-C3", pads: QFN.pads }, "no-lead"],
    ["USB-C", { footprint: "USB_C_Receptacle_GCT_USB4105", refdes: "J1", pads: quad(4, 0.5, 3, 1, 0.3) }, "usb-c"],
    ["a USB controller is not a connector", { ...SOIC, component: "USB controller" }, "gullwing"],
    ["pin header", { footprint: "PinHeader_1x04_P2.54mm", refdes: "J1", pads: pins(4) }, "header"],
    ["pin socket", { footprint: "PinSocket_1x04_P2.54mm", refdes: "J1", pads: pins(4) }, "socket"],
    ["JST", { footprint: "JST_PH_B2B-PH-K_1x02_P2.00mm_Vertical", refdes: "J1", pads: pins(2, 2) }, "jst"],
    ["screw terminal", { footprint: "TerminalBlock_Phoenix_MKDS-1,5-2-5.08", refdes: "J1", pads: pins(2, 5.08) }, "terminal"],
    ["SMD crystal", { footprint: "Crystal_SMD_3225-4Pin", refdes: "Y1", pads: quad(1, 1, 1, 1.4, 1.2) }, "crystal"],
    ["HC-49", { footprint: "Crystal_HC49-US_P4.88mm", refdes: "Y1", pads: pins(2, 4.88) }, "crystal-can"],
    ["tactile switch", { footprint: "SW_Tactile_6x6mm_THT", refdes: "SW1", pads: pins(4) }, "switch"],
    ["mounting hole", { footprint: "MountingHole_3.2mm_M3", refdes: "H1", pads: [pad("1", 0, 0, 6, 6, { drill: 3.2 })] }, "none"],
    ["nothing to go by", { footprint: "X7", refdes: "X1", pads: quad(2, 1, 3, 1, 1) }, "generic"],
    ["unnamed two-row IC", { footprint: "custom", refdes: "U9", pads: soic8 }, "gullwing"],
  ];
  it.each(cases)("%s", (_, over, kind) => {
    expect(classify(part(over))).toBe(kind);
  });

  it("reads sizes, codes and colours out of names and values", () => {
    expect(chipSize(R0603)).toBe("0603");
    expect(namedBody("SOIC-8_3.9x4.9mm_P1.27mm")).toEqual([3.9, 4.9]);
    expect(namedBody("PinHeader_1x02_P2.54mm")).toBeNull();
    expect(["10k", "330", "4.7k", "4k7", "0", "1M", "4.7", "n/a"].map(resistorCode)).toEqual(["103", "331", "472", "472", "0", "105", "4R7", ""]);
    expect(ledColour(part({ value: "Red" }))).not.toBe(ledColour(part({ value: "Green" })));
    expect(drawnHeight(R0603, "resistor")).toBe(0.45);
    expect(drawnHeight(part({}), "resistor")).toBeGreaterThan(0);
  });

  it("finds the lead sides and the thermal pad", () => {
    const q = leadLayout(QFN.pads);
    expect([q.axis, q.leads.length, q.thermal.map((p) => p.number)]).toEqual(["quad", 16, ["17"]]);
    expect(leadLayout(soic8).axis).toBe("x");
  });
});

/** Triangles per material. */
const triangles = (p: PackageInput, mat: string) => (buildPackage(p, 1.6)?.solids.get(mat)?.getAttribute("position").count ?? 0) / 3;

describe("package models", () => {
  it("a chip resistor has its real body size, end caps, and the value code on top", () => {
    const m = buildPackage(R0603, 1.6)!;
    const size = m.box.getSize(new THREE.Vector3());
    expect(size.x).toBeCloseTo(1.6, 2);
    expect(size.y).toBeCloseTo(0.812, 2);
    expect(m.box.max.z).toBeCloseTo(0.45, 3);
    expect(m.box.min.z).toBeGreaterThanOrEqual(-1e-6);
    expect([...m.solids.keys()].sort()).toEqual(["alumina", "resistive", "tin"]);
    expect(m.marks.map((k) => k.text)).toEqual(["code"]);
  });

  it("follows pads drawn along y", () => {
    const m = buildPackage({ ...R0603, pads: [pad("1", 0, 0.825, 0.95, 0.8), pad("2", 0, -0.825, 0.95, 0.8)] }, 1.6)!;
    const size = m.box.getSize(new THREE.Vector3());
    expect(size.y).toBeCloseTo(1.6, 2);
    expect(size.x).toBeCloseTo(0.812, 2);
  });

  it("a SOIC-8 has eight equal bent leads that land on the pads, and a body of the named size", () => {
    const m = buildPackage(SOIC, 1.6)!;
    const body = m.solids.get("epoxy")!;
    const size = body.boundingBox!.getSize(new THREE.Vector3());
    expect(size.x).toBeCloseTo(3.9, 3);
    expect(size.y).toBeCloseTo(4.9, 3);
    expect(m.box.max.z).toBeCloseTo(1.754, 2);
    const leads = m.solids.get("tin")!.boundingBox!;
    expect(leads.min.z).toBeGreaterThanOrEqual(-0.01);
    expect(leads.max.x).toBeGreaterThan(2.7);
    expect(leads.max.x).toBeLessThan(3.475);
    const four = triangles({ ...SOIC, pads: soic8.filter((p) => ["1", "4", "5", "8"].includes(p.number)) }, "tin");
    expect(triangles(SOIC, "tin")).toBe(2 * four);
  });

  it("an LQFP has leads on all four sides, a QFN none outside its body", () => {
    const qfp = buildPackage(LQFP, 1.6)!.box;
    for (const v of [qfp.max.x, qfp.max.y, -qfp.min.x, -qfp.min.y]) expect(v).toBeGreaterThan(4.2);
    const qfn = buildPackage(QFN, 1.6)!.box;
    expect(qfn.max.x).toBeCloseTo(1.51, 2);
    expect(qfn.max.z).toBeLessThan(1);
  });

  it("a header has one pin per pad through the board", () => {
    const h = (n: number) => part({ footprint: `PinHeader_1x0${n}_P2.54mm`, refdes: "J1", pads: pins(n), height: 8.5 });
    expect(triangles(h(4), "gold")).toBe(2 * triangles(h(2), "gold"));
    const box = buildPackage(h(2), 1.6)!.box;
    expect(box.min.z).toBeLessThan(-1.6);
    expect(box.max.z).toBeCloseTo(8.5, 3);
  });

  it("builds a finite solid for every kind, and nothing for a mounting hole", () => {
    const all: PackageInput[] = [
      SOIC, LQFP, QFN, R0603,
      part({ footprint: "BGA-64_8x8mm", pads: Array.from({ length: 64 }, (_, i) => pad(`A${i}`, (i % 8) - 3.5, Math.floor(i / 8) - 3.5, 0.4, 0.4, { round: true })) }),
      part({ footprint: "ESP32-C3-MINI-1", pads: quad(5, 0.8, 6, 0.8, 0.4).map((p) => ({ ...p, y: p.y - 2 })), halfW: 6.85, halfH: 8.55 }),
      part({ footprint: "USB_C_Receptacle", refdes: "J1", pads: [...Array.from({ length: 12 }, (_, i) => pad(`A${i}`, i * 0.5 - 2.75, 3, 0.3, 1.1)), pad("S1", 4.3, 0, 1, 2, { drill: 0.6 })] }),
      part({ footprint: "X7", refdes: "X1", pads: quad(2, 1, 3, 1, 1) }),
      ...(["CP_Elec_6.3x5.4", "D_SMA", "D_SOD-123", "CP_EIA-3528 tantalum", "L_10x10mm", "LED_0603"].map((footprint) => part({ footprint, refdes: footprint[0] === "D" ? "D1" : footprint[0] === "L" ? "L1" : "C1", pads: pair(2, 1.5, 1.5) }))),
      ...(["PinSocket_1x02", "JST_PH", "TerminalBlock", "Crystal_HC49", "SW_Tactile_6x6mm", "LED_D5.0mm", "CP_Radial_D8.0mm", "R_Axial", "C_Disc"].map((footprint) => part({ footprint, refdes: footprint[0], pads: pins(2, 5) }))),
      part({ footprint: "Crystal_SMD_3225-4Pin", refdes: "Y1", pads: quad(1, 1, 1, 1.4, 1.2) }),
    ];
    for (const p of all) {
      const m = buildPackage(p, 1.6);
      expect(m, p.footprint).not.toBeNull();
      const b = m!.box;
      for (const v of [...b.min.toArray(), ...b.max.toArray()]) expect(Number.isFinite(v), p.footprint).toBe(true);
      expect(b.max.z, p.footprint).toBeGreaterThan(0.2);
      for (const g of m!.solids.values()) expect(Number.isNaN(g.getAttribute("normal").getX(0)), p.footprint).toBe(false);
    }
    expect(buildPackage(part({ footprint: "MountingHole_3.2mm", pads: [pad("1", 0, 0, 6, 6, { drill: 3.2 })] }), 1.6)).toBeNull();
  });
});

describe("placed parts", () => {
  const at = (id: string, x: number, over: Partial<ScenePart> = {}): ScenePart => ({ footprintId: id, refdes: id, componentId: "c", side: "top", x, y: 5, rotationDeg: 0, model: null, pkg: R0603, ...over });
  const layer = (key: "top" | "bottom", y: number) => ({ layer: key, key, name: key, colour: "#000", y, thickness: 0.035 });
  const scene = (parts: ScenePart[]) => ({ thickness: 1.6, layers: [layer("top", 0.8175), layer("bottom", -0.8175)], parts }) as unknown as BoardScene;

  it("instances equal packages, keeps parts with their own model out, and picks from the visible side", () => {
    const model = new PartsModel();
    const sc = scene([at("a", 10), at("b", 20), at("c", 30), at("d", 10, { side: "bottom" })]);
    const g = model.build(sc, new Set(["c"]));
    const counts = g.children.filter((o): o is THREE.InstancedMesh => o instanceof THREE.InstancedMesh).map((m) => m.count);
    expect(counts).toEqual([3, 3, 3]);
    // PCB y runs away from the viewer (world -Z): the view from above is not mirrored.
    expect(model.boxes.get("a")!.getCenter(new THREE.Vector3()).z).toBeCloseTo(-5, 3);
    expect(model.boxes.get("d")!.max.y).toBeLessThan(-0.8);
    const down = new THREE.Ray(new THREE.Vector3(10, 50, -5), new THREE.Vector3(0, -1, 0));
    const up = new THREE.Ray(new THREE.Vector3(10, -50, -5), new THREE.Vector3(0, 1, 0));
    expect(model.pick(down, sc)).toBe("a");
    expect(model.pick(up, sc)).toBe("d");
    model.dispose();
  });

  it("shares a model only between identical packages", () => {
    expect(packageKey(R0603, 1.6)).toBe(packageKey({ ...R0603, value: "22k", refdes: "R9" }, 1.6));
    expect(packageKey(R0603, 1.6)).not.toBe(packageKey({ ...R0603, height: 0.6 }, 1.6));
  });
});
