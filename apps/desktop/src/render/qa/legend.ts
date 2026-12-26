// Stroke letters for the made-up QA boards: polylines of "xy" digit pairs on a 4 x 6 grid.
import type { Point, SilkStroke } from "../../types";

export const MM = 1e6;
export const P = (x: number, y: number): Point => ({ x: Math.round(x * MM), y: Math.round(y * MM) });

const FONT: Record<string, string> = {
  "0": "0006464000", "1": "152620 1030", "2": "064643030040", "3": "064643404000 0343", "4": "360242 3630", "5": "460603434000", "6": "460600404303", "7": "064610", "8": "0006464000 0343", "9": "430306464000",
  A: "0004264440 0343", B: "00063645443303 334241300000", C: "46060040", D: "00063645413000", E: "46060040 0333", F: "460600 0333", G: "460600404323", H: "0006 4640 0343", I: "0646 2620 0040", J: "4641301001", K: "0006 4602 1340", L: "060040", M: "0006234640", N: "00064046",
  O: "0006464000", P: "0006464303", Q: "0006464000 2240", R: "0006464303 2340", S: "460603434000", T: "0646 2620", U: "06004046", V: "062046", W: "0610233046", X: "0046 0640", Y: "062346 2320", Z: "06460040", "-": "0343", ".": "2021", "/": "0046",
};
/** Legend text from (x, y), height `h`; mirrored for the bottom side. */
export function text(s: string, x: number, y: number, h: number, mirror = false): SilkStroke[] {
  const k = h / 6;
  const width = Math.round(Math.max(0.12, h * 0.15) * MM);
  return [...s].flatMap((ch, i) =>
    (FONT[ch] ?? "").split(" ").flatMap((line) => {
      const pts = (line.match(/\d\d/g) ?? []).map((q) => P(x + (mirror ? -1 : 1) * (Number(q[0]) + i * 5.6) * k, y + Number(q[1]) * k));
      return pts.slice(1).map((b, j) => ({ a: pts[j], b, width }));
    }),
  );
}
export const textWidth = (s: string, h: number) => (s.length * 5.6 * h) / 6;
