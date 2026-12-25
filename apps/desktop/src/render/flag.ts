// Which PCB renderer runs: the Canvas2D scene wherever a 2D canvas context exists, else the SVG
// markup (the jsdom unit tests, a webview without a canvas). The application offers no choice; the
// SVG path is a fallback. RENDERER_KEY forces it for the QA runs that need SVG nodes to click
// (e2e/render-qa.mjs and the PCB flow scenario).
export type PcbRenderer = "canvas" | "svg";
export const RENDERER_KEY = "eak.qa.pcb-renderer";

let probed: boolean | null = null;
/** Whether this environment can create a 2D canvas context (probed once). */
function canvas2dAvailable(): boolean {
  if (probed !== null) return probed;
  probed = false;
  try {
    // jsdom defines HTMLCanvasElement but implements no context; probing it only logs noise.
    if (typeof document === "undefined" || typeof navigator === "undefined" || /jsdom/i.test(navigator.userAgent)) return probed;
    probed = !!document.createElement("canvas").getContext("2d");
  } catch {
    probed = false;
  }
  return probed;
}

/** Tests only: force the probe result (null re-probes). */
export function setCanvas2dAvailableForTests(v: boolean | null) {
  probed = v;
}

function svgForced(): boolean {
  try {
    return localStorage.getItem(RENDERER_KEY) === "svg";
  } catch {
    return false;
  }
}

export const pcbRenderer = (): PcbRenderer => (canvas2dAvailable() && !svgForced() ? "canvas" : "svg");
