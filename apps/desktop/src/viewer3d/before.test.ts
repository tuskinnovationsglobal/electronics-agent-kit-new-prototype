import { it } from "vitest";
import data from "./fixtures/footprints.json";
import { packageKind } from "./packages";
import type { PackageInput } from "./classify";
it("baseline", () => {
  const n: Record<string, string[]> = {};
  for (const r of data as unknown as { id: string; name: string; category: string; prefix: string; footprint: string; height: number; hw: number; hh: number; pads: [string, number, number, number, number, number, number, number][] }[]) {
    const p: PackageInput = { footprint: r.footprint, component: `${r.id} ${r.name}`, category: r.category, refdes: r.prefix ? `${r.prefix}1` : "", value: "", mpn: null, height: r.height, halfW: r.hw, halfH: r.hh, pads: r.pads.filter((q) => q[7]).map(([number, x, y, sx, sy, round, drill]) => ({ number, x, y, sx, sy, round: !!round, drill: drill || null })) };
    const k = packageKind(p);
    (n[k + (r.id.startsWith("package:") ? "*" : "")] ??= []).push(`${r.id}<${r.footprint}>`);
  }
  console.log("BASE" + JSON.stringify(Object.fromEntries(Object.entries(n).map(([k, v]) => [k, v.length]))));
  for (const k of ["generic", "generic*", "none", "none*", "gullwing", "power-inductor", "crystal", "quad-gullwing*", "no-lead", "gullwing*", "no-lead*", "inductor"]) console.log(`BASE ${k}: ${n[k]?.join(", ")}`);
});
