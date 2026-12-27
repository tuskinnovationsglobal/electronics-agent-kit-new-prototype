// What the PCB canvas must show per layer state, and how a sampled pixel is judged. Shared by
// render QA (Chrome, synthetic fills) and the UI evidence scenario (the real app, engine fills).
// The probe points are board millimetres in `src/render/sixLayerScope.json`; the expected colours
// are read from the page: the Layers panel's own colour inputs and the canvas background token.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
export const SPEC = JSON.parse(fs.readFileSync(path.join(here, "../src/render/sixLayerScope.json"), "utf8"));

/**
 * Expected look of each probe, per state. `bg`: the canvas background, no tint (the thin hatch lines
 * of the planes below cross a patch without changing its median). `full:X`: layer X's
 * panel colour at full strength. `dim:X`: X's colour, clearly weaker but still visible. `fill:X`: the
 * solid pour of X. `multi`: the grey of vias and through-hole pads, which no layer state changes.
 */
export const STATES = {
  "placement": { interior: "bg", unfilled: "bg", pourTop: "bg", pourBottom: "bg", trackTop: "bg", padTop: "full:F.Cu", holePad: "multi" },
  // Real engine: the F.Cu pour may already be filled from its part pads, so it is not sampled.
  "placement-engine": { interior: "bg", unfilled: "bg", pourBottom: "bg", trackTop: "bg", trackIn2: "bg", trackBottom: "bg", padTop: "full:F.Cu", holePad: "multi" },
  "F.Cu-active": { interior: "bg", unfilled: "bg", pourTop: "fill:F.Cu", pourBottom: "bg", trackTop: "full:F.Cu", trackIn2: "dim:In2.Cu", trackBottom: "dim:B.Cu", padTop: "full:F.Cu", holePad: "multi" },
  "In2.Cu-active": { interior: "bg", unfilled: "bg", pourTop: "bg", pourBottom: "bg", trackTop: "dim:F.Cu", trackIn2: "full:In2.Cu", trackBottom: "dim:B.Cu", padTop: "dim:F.Cu", padBottom: "dim:B.Cu", holePad: "multi" },
  "B.Cu-active": { interior: "bg", unfilled: "bg", pourTop: "bg", pourBottom: "fill:B.Cu", trackTop: "dim:F.Cu", trackIn2: "dim:In2.Cu", trackBottom: "full:B.Cu", padTop: "dim:F.Cu", padBottom: "full:B.Cu", holePad: "multi" },
  "In1.Cu-active": { interior: "fill:In1.Cu", unfilled: "fill:In1.Cu", pourTop: "fill:In1.Cu", pourBottom: "fill:In1.Cu", holePad: "multi" },
  "F.Cu-eye-off": { interior: "bg", unfilled: "bg", pourTop: "bg", pourBottom: "bg", trackTop: "bg", trackIn2: "dim:In2.Cu", padTop: "bg", padBottom: "dim:B.Cu", holePad: "multi" },
  "In2.Cu-hidden": { interior: "bg", pourTop: "fill:F.Cu", trackTop: "full:F.Cu", trackIn2: "bg", trackBottom: "dim:B.Cu", padTop: "full:F.Cu", holePad: "multi" },
  "In2.Cu-active-but-hidden": { interior: "bg", pourTop: "bg", trackTop: "dim:F.Cu", trackIn2: "bg", trackBottom: "dim:B.Cu", padTop: "dim:F.Cu", padBottom: "dim:B.Cu", holePad: "multi" },
  "F.Cu-pour-deleted": { interior: "bg", unfilled: "bg", pourTop: "bg", pourBottom: "bg", trackTop: "full:F.Cu", trackIn2: "dim:In2.Cu", trackBottom: "dim:B.Cu", padTop: "full:F.Cu", padBottom: "dim:B.Cu", holePad: "multi" },
};

/** Runs in the page: colours, canvas draw state and the client position of board points (mm, Y up). */
export function pageLayerState(points) {
  const colours = {};
  for (const el of document.querySelectorAll('ul[aria-label="Layers"] input[type="color"]')) {
    const v = el.value;
    colours[el.getAttribute("aria-label").replace(/^Colour /, "")] = [1, 3, 5].map((i) => parseInt(v.slice(i, i + 2), 16));
  }
  const probe = document.createElement("div");
  document.body.appendChild(probe);
  const token = (name) => {
    probe.style.background = `var(${name})`;
    return getComputedStyle(probe).backgroundColor.match(/[\d.]+/g).slice(0, 3).map(Number);
  };
  const bg = token("--bg-canvas");
  const multi = token("--c-via");
  probe.remove();
  const svg = document.querySelector('svg[aria-label="PCB canvas"]');
  const canvas = document.querySelector('canvas[data-renderer="canvas2d"]');
  if (!svg || !canvas) return null;
  const vb = svg.getAttribute("viewBox").split(" ").map(Number);
  const r = svg.getBoundingClientRect();
  const s = Math.min(r.width / vb[2], r.height / vb[3]);
  const ox = r.left + (r.width - vb[2] * s) / 2;
  const oy = r.top + (r.height - vb[3] * s) / 2;
  const at = {};
  for (const [k, [x, y]] of Object.entries(points)) at[k] = [ox + (x - vb[0]) * s, oy + (-y - vb[1]) * s];
  return { colours, bg, multi, at, pxPerMm: s, frames: Number(canvas.dataset.frames ?? 0), draw: canvas.dataset.draw ?? null };
}

/** Per-channel median of raw RGB(A) bytes: a 1 px grid line or airwire across the patch does not count. */
export function median(bytes, channels) {
  return [0, 1, 2].map((c) => {
    const v = [];
    for (let i = c; i < bytes.length; i += channels) v.push(bytes[i]);
    return v.sort((a, b) => a - b)[Math.floor(v.length / 2)];
  });
}

/** Largest difference per channel. Flat copper is sampled, so only rounding is left to allow for. */
const TOLERANCE = 4;
/** Strength of a layer that is not active: `INACTIVE_ALPHA` in `src/render/pcbScene.ts`. */
const DIM = 0.35;

const worst = (a, b) => Math.max(...a.map((v, i) => Math.abs(v - b[i])));

/** Judge one sampled pixel: `{ ok, detail }`. Strength is the share of the layer colour over the background. */
export function judge(want, rgb, { colours, bg, multi }) {
  if (want === "bg") {
    const d = worst(rgb, bg);
    return { ok: d <= TOLERANCE, detail: `rgb(${rgb}) against background rgb(${bg}), off by ${d}` };
  }
  if (want === "multi") {
    const d = worst(rgb, multi);
    return { ok: d <= TOLERANCE, detail: `rgb(${rgb}) against the via colour rgb(${multi}), off by ${d}` };
  }
  const [kind, name] = want.split(":");
  const c = colours[name];
  if (!c) return { ok: false, detail: `no Layers panel colour for ${name}` };
  const axis = c.map((v, i) => v - bg[i]);
  const len2 = axis.reduce((t, v) => t + v * v, 0);
  const t = rgb.reduce((s, v, i) => s + (v - bg[i]) * axis[i], 0) / len2;
  const off = Math.round(worst(rgb, axis.map((v, i) => bg[i] + t * v)));
  const ok = kind === "dim" ? off <= TOLERANCE && Math.abs(t - DIM) <= 0.03 : worst(rgb, c) <= TOLERANCE;
  return { ok, detail: `rgb(${rgb}) is ${Math.round(t * 100)} % of ${name} rgb(${c}), off its hue by ${off}` };
}

/** Judge every probe of a state from `{ probe: rgb }`. */
export function judgeState(state, pixels, page) {
  const rows = Object.entries(STATES[state]).map(([probe, want]) => ({ probe, want, ...judge(want, pixels[probe], page) }));
  return { ok: rows.every((r) => r.ok), rows, text: rows.map((r) => `${r.ok ? "ok" : "WRONG"} ${r.probe} (expected ${r.want}): ${r.detail}`).join("; ") };
}
