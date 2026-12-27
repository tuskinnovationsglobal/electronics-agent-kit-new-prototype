// Render QA for the Canvas2D PCB renderer (slice A4), run in CI under Xvfb.
//
// Starts the Vite dev server for apps/desktop, opens `render-qa.html` in a real Chrome window and
// drives it over the Chrome DevTools Protocol (Node's built-in WebSocket; no extra packages):
//   1. pixel-diff snapshots of the reference boards (the four-layer one on three active layers) against `render-baselines/*.png`;
//   2. real-input picking: a mouse click on a footprint pad in the PCB editor selects it;
//   3. screenshots of the PCB editor (Canvas2D and the SVG fallback, and the benchmark board);
//   4. the 2,000-footprint / 20,000-segment pan/zoom benchmark;
//   5. the 3D board view on a populated demo board: it draws, a real click picks the right part from
//      above (the view is not mirrored), its shaders compile, a 700-footprint board stays in few draw
//      calls, and screenshots for people to look at, each taken after the stage's settled signal; then
//      the parts gallery, one labelled board per group of package kinds.
//   6. the PCB layer view on the synthetic 6-layer board: real clicks on the layer tabs and the Layers
//      panel's eye boxes, then pixels of each screenshot are judged against the panel's own colours
//      (`layer-view.mjs`).
// Results go to $RENDER_QA_OUT (RENDER_QA.md, render-qa.json, snapshots/, diffs/, screens/).
// Exit code 1 when a snapshot differs or has no baseline, a picking check fails, or a benchmark
// correctness check fails (the fast pan/zoom paths must end on the same pixels as a fresh render).
// Frame rates are recorded, never a pass/fail gate: under 30 fps is reported as a shortfall.
//
// Env: RENDER_QA_OUT (default: new temp dir), CHROME (browser binary), RENDER_QA_UPDATE=1 (write
// the current snapshots as the new baselines; review them before committing), RENDER_QA_ONLY=parts (only
// the 3D parts gallery, with a close-up of every six parts).
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { judgeState, median, pageLayerState, SPEC } from "./layer-view.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const app = path.resolve(here, "..");
const OUT = process.env.RENDER_QA_OUT ?? fs.mkdtempSync(path.join(os.tmpdir(), "eak-render-qa-"));
const BASELINES = path.join(here, "render-baselines");
const UPDATE = process.env.RENDER_QA_UPDATE === "1";
const ONLY = process.env.RENDER_QA_ONLY ?? "";
const PORT = Number(process.env.RENDER_QA_PORT ?? 1431);
const DEBUG_PORT = Number(process.env.RENDER_QA_DEBUG_PORT ?? 9333);
/** A snapshot passes when at most this share of its pixels changed. */
const MAX_RATIO = 0.002;
const TARGET_FPS = 30;
for (const d of ["snapshots", "diffs", "screens"]) fs.mkdirSync(path.join(OUT, d), { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log("[render-qa]", ...a);

function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  for (const c of ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"]) {
    try {
      return execFileSync("which", [c], { encoding: "utf8" }).trim();
    } catch {
      /* not on PATH */
    }
  }
  throw new Error("no Chrome/Chromium found (set CHROME)");
}

async function waitFor(what, fn, ms = 60000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) {
      last = e;
    }
    await sleep(250);
  }
  throw new Error(`timed out waiting for ${what}${last ? `: ${last.message}` : ""}`);
}

class Cdp {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.ws.onmessage = (ev) => {
      const m = JSON.parse(typeof ev.data === "string" ? ev.data : ev.data.toString());
      const p = m.id !== undefined ? this.pending.get(m.id) : undefined;
      if (!p) return;
      this.pending.delete(m.id);
      if (m.error) p.reject(new Error(`${p.method}: ${m.error.message}`));
      else p.resolve(m.result);
    };
    this.open = new Promise((res, rej) => {
      this.ws.onopen = res;
      this.ws.onerror = () => rej(new Error("CDP websocket failed"));
    });
  }
  send(method, params = {}) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject, method }));
  }
  async eval(expression) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(`page: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}`);
    return r.result.value;
  }
  close() {
    this.ws.close();
  }
}

const procs = [];
const results = { environment: {}, snapshots: [], picking: [], layers: [], view3d: [], screens: [], bench: null, errors: [] };
let failed = false;

async function main() {
  // 1. Vite dev server (serves render-qa.html; it is not part of the packaged build).
  const vite = spawn(process.execPath, [path.join(app, "node_modules", "vite", "bin", "vite.js"), "--port", String(PORT), "--strictPort", "--host", "127.0.0.1"], {
    cwd: app,
    stdio: ["ignore", "pipe", "pipe"],
  });
  procs.push(vite);
  const viteLog = fs.createWriteStream(path.join(OUT, "vite.log"));
  vite.stdout.pipe(viteLog);
  vite.stderr.pipe(viteLog);
  const base = `http://127.0.0.1:${PORT}`;
  await waitFor("vite", async () => (await fetch(`${base}/render-qa.html`)).ok);

  // 2. Chrome: a real window on the Xvfb display (headless only when there is no display).
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "eak-render-qa-chrome-"));
  const args = [
    `--remote-debugging-port=${DEBUG_PORT}`,
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-extensions",
    "--window-size=1680,1120",
    // WebGL without a GPU (the 3D view); newer Chrome versions ask for it by name.
    "--enable-unsafe-swiftshader",
    "--force-device-scale-factor=1",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
  ];
  if (!process.env.DISPLAY) args.push("--headless=new");
  const chrome = spawn(findChrome(), [...args, "about:blank"], { stdio: ["ignore", "pipe", "pipe"] });
  procs.push(chrome);
  const chromeLog = fs.createWriteStream(path.join(OUT, "chrome.log"));
  chrome.stdout.pipe(chromeLog);
  chrome.stderr.pipe(chromeLog);
  const version = await waitFor("chrome devtools", async () => (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/version`)).json());
  const target = await waitFor("a page target", async () => {
    const list = await (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/list`)).json();
    return list.find((t) => t.type === "page");
  });
  const cdp = new Cdp(target.webSocketDebuggerUrl);
  await cdp.open;
  await cdp.send("Page.enable");
  await cdp.send("Runtime.enable");
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
  results.environment = {
    browser: version.Browser,
    userAgent: version["User-Agent"],
    display: process.env.DISPLAY ? `Xvfb ${process.env.DISPLAY}` : "headless",
    cpus: os.cpus().length,
    cpuModel: os.cpus()[0]?.model ?? "unknown",
    memoryGb: Math.round((os.totalmem() / 2 ** 30) * 10) / 10,
    platform: `${os.type()} ${os.release()}`,
    runner: process.env.RUNNER_NAME ? `GitHub Actions ${process.env.ImageOS ?? ""} ${process.env.ImageVersion ?? ""}`.trim() : "local",
  };

  const open = async (query) => {
    await cdp.send("Page.navigate", { url: `${base}/render-qa.html${query}` });
    await sleep(300);
    await waitFor("QA page ready", () => cdp.eval("!!(window.__qa && window.__qa.ready)"));
    await sleep(400); // let the first canvas frames land
  };
  const shot = async (file) => {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(OUT, "screens", file), Buffer.from(data, "base64"));
    results.screens.push(file);
    return data;
  };
  const click = async (x, y) => {
    await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
    await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
    await sleep(300);
  };

  const press3d = (label) =>
    cdp.eval(`(() => { const b = [...document.querySelectorAll('[role="toolbar"][aria-label="3D view"] button')].find((x) => x.textContent.trim().startsWith(${JSON.stringify(label)})); if (!b) throw new Error("no 3D button " + ${JSON.stringify(label)}); b.click(); return true; })()`);
  const canvas3d = () => cdp.eval("(() => { const r = document.querySelector('.v3d-canvas canvas').getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; })()");
  // Waits for the stage's own signal that the final image is drawn and on screen; no fixed sleep.
  const settle3d = () => cdp.eval("window.__qa.settled3d()");
  const wheel = async (x, y, ticks) => {
    for (let i = 0; i < Math.abs(ticks); i++) {
      await cdp.send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY: ticks > 0 ? -120 : 120 });
      await sleep(120);
    }
  };
  const check3d = (name, ok, detail) => {
    if (!ok) failed = true;
    results.view3d.push({ name, status: ok ? "PASS" : "FAIL", detail });
  };

  // The parts gallery: every package kind on labelled boards, from above, from below through the board,
  // and without the board to see the undersides. `page:from-to` shows part of a page, larger.
  const gallery = async (full) => {
    const closer = async (times) => {
      for (let i = 0; i < times; i++) await press3d("+");
      await settle3d();
    };
    await open("");
    const pages = await cdp.eval("window.__qa.gallery");
    for (const { name, count } of pages) {
      await open(`?view=3d&fast=1&parts=${name}`);
      await closer(1);
      const generic = await cdp.eval("document.querySelector('[aria-label=\"Generic models\"]')?.textContent ?? ''");
      // Only the made-up part on the electromechanical page is unknown on purpose.
      check3d(`gallery page ${name}: generic models`, (generic !== "") === (name === "electromech"), generic || "none");
      await shot(`parts-${name}.png`);
      if (name === "placement" || full) {
        await press3d("Bottom");
        await settle3d();
        await shot(`parts-${name}-bottom.png`);
        await press3d("Top");
        await settle3d();
        await shot(`parts-${name}-top.png`);
      }
      if (name === "placement") continue;
      await open(`?view=3d&fast=1&loose=1&parts=${name}`);
      await press3d("Bottom");
      await settle3d();
      await shot(`parts-${name}-underside.png`);
      for (let i = 0; full && i < count; i += 6) {
        await open(`?view=3d&fast=1&parts=${name}:${i}-${i + 6}`);
        await closer(name === "chips" || name === "ics" ? 2 : 1);
        await shot(`parts-${name}-close-${i / 6 + 1}.png`);
      }
    }
  };
  if (ONLY === "parts") {
    await gallery(true);
    cdp.close();
    return;
  }

  // 3. Pixel-diff snapshots of the reference boards.
  await open("");
  const boards = await cdp.eval("window.__qa.boards");
  for (const name of boards) {
    const url = await cdp.eval(`window.__qa.snapshot(${JSON.stringify(name)})`);
    const png = Buffer.from(url.split(",")[1], "base64");
    fs.writeFileSync(path.join(OUT, "snapshots", `${name}.png`), png);
    const basePath = path.join(BASELINES, `${name}.png`);
    if (UPDATE) {
      fs.mkdirSync(BASELINES, { recursive: true });
      fs.writeFileSync(basePath, png);
    }
    if (!fs.existsSync(basePath)) {
      results.snapshots.push({ name, status: "NO BASELINE", detail: `missing ${path.relative(app, basePath)}` });
      failed = true;
      continue;
    }
    const b64 = fs.readFileSync(basePath).toString("base64");
    const d = await cdp.eval(`window.__qa.diff(${JSON.stringify(name)}, "data:image/png;base64,${b64}")`);
    if (d.diffPng) fs.writeFileSync(path.join(OUT, "diffs", `${name}.png`), Buffer.from(d.diffPng.split(",")[1], "base64"));
    const pass = d.sizeMatch && d.ratio <= MAX_RATIO;
    if (!pass) failed = true;
    results.snapshots.push({
      name,
      status: pass ? "PASS" : "FAIL",
      detail: d.sizeMatch ? `${d.mismatched} of ${d.width * d.height} px changed (${(d.ratio * 100).toFixed(3)} %, limit ${MAX_RATIO * 100} %)` : "size differs from baseline",
    });
  }

  // 4. The PCB editor itself: renderer in use, real-input picking, screenshots.
  for (const [board, renderer] of [
    ["ref-four-layer", "canvas"],
    ["ref-four-layer", "svg"],
    ["ref-dense", "canvas"],
    ["dense-six", "canvas"],
    ["benchmark", "canvas"],
  ]) {
    await open(`?view=pcb&board=${board}&renderer=${renderer}`);
    const used = await cdp.eval("window.__qa.renderer()");
    const check = { board, renderer, used, status: used === renderer ? "PASS" : "FAIL", detail: `renderer in use: ${used}` };
    if (board === "ref-four-layer") {
      // R2 (fp_1, at 34, 12 mm) has pad 1 at (33.2, 12): a real mouse click there must select R2.
      const at = await cdp.eval("window.__qa.clientOf(33.2, 12)");
      if (at) await click(at[0], at[1]);
      const sel = await cdp.eval("window.__qa.selectionText()");
      const picked = typeof sel === "string" && sel.includes("R2");
      check.status = check.status === "PASS" && picked ? "PASS" : "FAIL";
      check.detail += `; click on R2 pad 1 → selection bar: ${sel === null ? "none" : JSON.stringify(sel.slice(0, 40))}`;
    }
    if (board === "dense-six") {
      // On copper of the F.Cu pour with nothing over it: a click selects the pour.
      const at = await cdp.eval("window.__qa.clientOf(75, 5)");
      if (at) await click(at[0], at[1]);
      const sel = await cdp.eval("window.__qa.selectionText()");
      const picked = typeof sel === "string" && /zone/i.test(sel);
      check.status = check.status === "PASS" && picked ? "PASS" : "FAIL";
      check.detail += `; click on the pour → selection bar: ${sel === null ? "none" : JSON.stringify(sel.slice(0, 40))}`;
    }
    if (check.status !== "PASS") failed = true;
    results.picking.push(check);
    await shot(`pcb-${board}-${renderer}.png`);
    // The other active layers, chosen on the tab strip: that layer on top in its colour, the rest dimmed.
    if (board !== "benchmark")
      for (const k of ["in2", "bottom"]) {
        await cdp.eval(`document.querySelector('.layer-tab[data-layer="${k}"]').click()`);
        await sleep(400);
        await shot(`pcb-${board}-${renderer}-${k}.png`);
      }
  }

  // A ring courtyard: a real click in its hollow reaches the part inside, one on its wall the can; a pad
  // on the bottom is drawn with that layer.
  await open("?view=pcb&board=shield&renderer=canvas");
  for (const [what, x, y, want] of [["part in the hollow", 22, 15, "U2"], ["wall of the can", 22, 22, "SH1"]]) {
    const at = await cdp.eval(`window.__qa.clientOf(${x}, ${y})`);
    if (at) await click(at[0], at[1]);
    const sel = await cdp.eval("window.__qa.selectionText()");
    const ok = typeof sel === "string" && sel.includes(want);
    if (!ok) failed = true;
    results.picking.push({ board: "shield", renderer: "canvas", status: ok ? "PASS" : "FAIL", detail: `click on the ${what} → ${sel === null ? "none" : JSON.stringify(sel.slice(0, 40))}` });
  }
  await shot("pcb-shield-canvas.png");
  await cdp.eval("document.querySelector('.layer-tab[data-layer=\"bottom\"]').click()");
  await sleep(400);
  await shot("pcb-shield-canvas-bottom.png");

  // 5. The layer view of a 6-layer board: what is drawn per active / hidden layer, by pixel.
  const press = async (selector) => {
    const at = await cdp.eval(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el) return null; el.scrollIntoView({ block: "nearest" }); const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
    if (!at) throw new Error(`not on the page: ${selector}`);
    await click(...at);
  };
  const tab = (key) => press(`[aria-label="Active copper layer"] [data-layer="${key}"]`);
  const eye = (name) => press(`input[aria-label="Show ${name}"]`);
  const layerState = () => cdp.eval(`(${pageLayerState})(${JSON.stringify(SPEC.probes)})`);
  const checkLayers = async (state, file) => {
    // The canvas counts its frames: wait until it has painted and then stayed still.
    let page = await waitFor("the PCB canvas", async () => ((await layerState())?.draw === "drawn" ? layerState() : null));
    for (let still = 0; still < 3; ) {
      await sleep(150);
      const next = await layerState();
      still = next.frames === page.frames ? still + 1 : 0;
      page = next;
    }
    const png = await shot(file);
    const raw = await cdp.eval(`window.__qa.pixels("data:image/png;base64,${png}", ${JSON.stringify(page.at)})`);
    const got = judgeState(state, Object.fromEntries(Object.entries(raw).map(([k, v]) => [k, median(v, 4)])), page);
    if (!got.ok) failed = true;
    results.layers.push({ state, status: got.ok ? "PASS" : "FAIL", detail: got.text, file });
    return page;
  };
  await open("?view=layers&stage=placement");
  await checkLayers("placement", "layers-h-placement-no-fills.png");
  await open("?view=layers&stage=routed");
  await checkLayers("F.Cu-active", "layers-a-FCu-active.png");
  await tab("in2");
  await checkLayers("In2.Cu-active", "layers-b-In2Cu-active.png");
  await tab("bottom");
  await checkLayers("B.Cu-active", "layers-c-BCu-active.png");
  await tab("in1");
  await checkLayers("In1.Cu-active", "layers-d-In1Cu-plane-active.png");
  await tab("top");
  await eye("F.Cu");
  await checkLayers("F.Cu-eye-off", "layers-e-FCu-eye-off.png");
  await eye("F.Cu");
  await eye("In2.Cu");
  await checkLayers("In2.Cu-hidden", "layers-f1-In2Cu-hidden.png");
  await tab("in2");
  await checkLayers("In2.Cu-active-but-hidden", "layers-f3-In2Cu-active-but-hidden.png");
  await tab("top");
  await eye("In2.Cu");
  const usual = await checkLayers("F.Cu-active", "layers-f2-In2Cu-shown-again.png");
  // A colour preset and the light theme: the expected colours are read again from the panel and the tokens.
  const preset = (id) =>
    cdp.eval(`(() => { const s = document.querySelector('select[aria-label="Colour preset"]'); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, "${id}"); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
  const theme = (name) => cdp.eval(`(() => { document.documentElement.dataset.theme = "${name}"; })()`);
  await preset("contrast");
  const contrast = await checkLayers("F.Cu-active", "layers-i-high-contrast-preset.png");
  if (Object.keys(usual.colours).some((k) => String(usual.colours[k]) === String(contrast.colours[k]))) throw new Error("the High contrast preset left a layer colour unchanged");
  await preset("default");
  await theme("light");
  const light = await checkLayers("F.Cu-active", "layers-j-light-theme-FCu-active.png");
  if (String(light.bg) === String(usual.bg)) throw new Error("the light theme left the canvas background unchanged");
  await tab("in2");
  await checkLayers("In2.Cu-active", "layers-k-light-theme-In2Cu-active.png");
  await theme("dark");
  await tab("top");
  await cdp.eval('window.__qa.execute({ type: "DeleteZone", zone_id: "pour-top" })');
  await checkLayers("F.Cu-pour-deleted", "layers-g-FCu-pour-deleted.png");

  // 6. The 3D view. Pictures are for people to look at; drawing and picking are checked.
  // Shader errors do not throw: three.js logs them and draws nothing.
  await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: "window.__errors = []; const e = console.error; console.error = (...a) => { window.__errors.push(a.map(String).join(' ').slice(0, 1500)); e(...a); };" });
  await open("?view=3d&fast=1");
  const firstMs = await cdp.eval("window.__qa.shown3d()");
  if (await cdp.eval("document.querySelector('.v3d-msg') === null")) await settle3d();
  const message = await cdp.eval("document.querySelector('.v3d-msg')?.textContent ?? null");
  check3d("draws the demo board", message === null, message ?? `first picture after ${Math.round(firstMs)} ms (software rendering, development build)`);
  if (message === null) {
    await shot("3d-iso.png");
    const [x, y, w, h] = await canvas3d();
    await wheel(x + w * 0.5, y + h * 0.5, 9);
    await settle3d();
    await shot("3d-iso-close.png");
    await wheel(x + w * 0.35, y + h * 0.5, 8);
    await settle3d();
    await shot("3d-iso-macro.png");
    await press3d("Top");
    await settle3d();
    await shot("3d-top.png");
    // J1 is at the left edge of the board, J4 at the right: a mirrored view swaps them.
    const bounds = { w: 64, h: 44 };
    const k = h / (2 * Math.hypot(bounds.w, bounds.h) * 0.5 * 1.15);
    for (const [ref, px, py] of [["U1", 32, 22], ["J1", 4, 22], ["J4", 57.5, 27], ["J2", 32, 40]]) {
      await click(x + w / 2 + (px - bounds.w / 2) * k, y + h / 2 - (py - bounds.h / 2) * k);
      const got = await cdp.eval("document.querySelector('.v3d-models li.on button')?.textContent ?? null");
      check3d(`click on ${ref} from above`, got === ref, `selected: ${got}`);
    }
    await settle3d();
    await shot("3d-top-selected.png");
    await press3d("Bottom");
    await settle3d();
    await shot("3d-bottom.png");
    await press3d("Iso");
    await press3d("Bare board");
    await settle3d();
    await shot("3d-bare.png");
    await press3d("Bare board");
    await cdp.eval("(() => { const s = document.querySelector('input[aria-label=\"Explode stack-up\"]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(s, '1'); s.dispatchEvent(new Event('input', { bubbles: true })); })()");
    await settle3d();
    await shot("3d-explode.png");
    await open("?view=3d&fast=1&theme=light&mask=Matte%20black&finish=ENIG");
    await settle3d();
    await shot("3d-light-matte-black.png");

    // The bare facts of the board itself: finish, mask, legend and holes, near enough to judge.
    const look = async (file, x, y, from) => {
      await cdp.eval(`window.__qa.look3d(${x}, ${y}, ${JSON.stringify(from)})`);
      await settle3d();
      await shot(file);
    };
    const parts = () => cdp.eval("document.querySelector('[aria-label=\"3D layers\"] input').click()");
    await open("?view=3d&fast=1");
    await settle3d();
    await shot("board-1-top-iso.png");
    await press3d("Flip");
    await settle3d();
    await shot("board-2-bottom-iso.png");
    await press3d("Top");
    await settle3d();
    await shot("board-3-top.png");
    await look("board-4-grazing-parts.png", 34, 24, [6, -26, 6]);
    await parts();
    await look("board-5-grazing-bare-pads.png", 32, 24, [4, -16, 4]);
    await look("board-6-silk-text.png", 46.5, 33.2, [0.5, -9, 9]);
    await look("board-7-mounting-hole.png", 60, 4, [3, -8, 8]);
    await look("board-8-vias.png", 32, 34, [0.6, -3.2, 4]);
    await look("board-9-heat-vias-and-open-copper.png", 17, 19.5, [3, -14, 13]);
    await look("board-10-npth-and-slot.png", 54.5, 12, [3, -10, 10]);
    await look("board-11-pads-macro.png", 28, 18, [-1, -3.4, 3]);
    await look("board-12-bottom-silk.png", 34, 35, [0, 10, -12]);
    for (const [mask, finish] of [["Blue", "HASL"], ["Black", "ENIG"], ["White", "Immersion silver"]]) {
      await open(`?view=3d&fast=1&mask=${encodeURIComponent(mask)}&finish=${encodeURIComponent(finish)}`);
      await settle3d();
      await parts();
      await look(`board-look-${mask.toLowerCase()}-${finish.toLowerCase().replaceAll(" ", "-")}.png`, 30, 19, [2, -13, 9]);
    }
    const errors = await cdp.eval("window.__errors.filter((e) => /THREE|WebGL|shader/i.test(e))");
    check3d("shaders compile, no errors logged", errors.length === 0, errors.join(" | ").replaceAll("\n", " ") || "none");

    // A shield can with its lid, then without it: the parts under it show and can be picked.
    await open("?view=3d&fast=1&parts=shield");
    await settle3d();
    await shot("3d-shield-lid.png");
    await cdp.eval("[...document.querySelectorAll('[aria-label=\"3D layers\"] label')].find((l) => l.textContent.includes('Shield can lids')).querySelector('input').click()");
    await settle3d();
    await shot("3d-shield-open.png");
    await press3d("Top");
    await settle3d();
    {
      const [cx, cy, cw, ch] = await canvas3d();
      const mm = ch / (Math.hypot(36, 30) * 1.15);
      await click(cx + cw / 2 + (22 - 18) * mm, cy + ch / 2);
    }
    const under = await cdp.eval("document.querySelector('.v3d-models li.on button')?.textContent ?? null");
    check3d("click on U2 under the open can", under === "U2", `selected: ${under}`);

    // Load of a board the size of a real product: 20 demo boards in one.
    await open("?view=3d&fast=1&tiles=4x5");
    const big = await cdp.eval("window.__qa.shown3d()");
    await settle3d();
    await shot("board-large.png");
    const s = await cdp.eval("window.__qa.stats3d()");
    const count = await cdp.eval("document.querySelectorAll('.v3d-models li').length");
    check3d(`${count} footprints stay in few draw calls`, s.calls < 400, `${s.calls} draw calls, ${s.triangles} triangles, ${s.geometries} geometries, ${s.textures} textures; first picture after ${Math.round(big)} ms; WebGL on ${s.gpu}`);
    await open("?view=3d&mask=Blue&finish=HASL");
    await settle3d();
    await shot("3d-slow-gpu-blue.png");
  }

  if (message === null) await gallery(false);

  // 7. Benchmark (recorded; not a gate).
  await open("");
  log("benchmark running (about 20 s)");
  results.bench = await cdp.eval("window.__qa.bench()");
  for (const c of results.bench?.checks ?? []) {
    c.status = c.ratio <= MAX_RATIO ? "PASS" : "FAIL";
    if (c.status !== "PASS") failed = true;
  }
  cdp.close();
}

function report() {
  const env = results.environment;
  const lines = [
    "# Render QA (Canvas2D PCB renderer, slice A4; 3D board view, ADR-0086)",
    "",
    `Browser: ${env.browser ?? "?"} on ${env.display ?? "?"} · ${env.cpus ?? "?"} CPUs (${env.cpuModel ?? "?"}) · ${env.memoryGb ?? "?"} GB · ${env.runner ?? ""}`,
    "",
    "## Pixel-diff snapshots",
    "",
    "| Board | Result | Detail |",
    "|---|---|---|",
    ...results.snapshots.map((s) => `| ${s.name} | ${s.status} | ${s.detail} |`),
    "",
    "## PCB editor in a real browser window",
    "",
    "| Board | Renderer asked | Result | Detail |",
    "|---|---|---|---|",
    ...results.picking.map((p) => `| ${p.board} | ${p.renderer} | ${p.status} | ${p.detail} |`),
    "",
    "## Layer view of the synthetic 6-layer board (sampled pixels)",
    "",
    "| State | Result | Screenshot | Pixels |",
    "|---|---|---|---|",
    ...results.layers.map((l) => `| ${l.state} | ${l.status} | ${l.file} | ${l.detail} |`),
    "",
    "## 3D board view (software rendering)",
    "",
    "| Check | Result | Detail |",
    "|---|---|---|",
    ...results.view3d.map((c) => `| ${c.name} | ${c.status} | ${c.detail} |`),
    "",
  ];
  const b = results.bench;
  if (b) {
    lines.push(
      `## Benchmark: ${b.board.footprints} footprints, ${b.board.segments} segments (${b.board.renderObjects} render objects), ${b.viewport}`,
      "",
      `Scene build ${b.ms.buildScene.toFixed(0)} ms · setScene ${b.ms.setScene.toFixed(0)} ms · first full render ${b.ms.firstFullRender.toFixed(0)} ms (JS time) · pick ${b.pick.meanUs.toFixed(1)} µs/call · one-track edit: rebuild ${b.edit.rebuildSceneMs.toFixed(0)} ms, redraw ${b.edit.setSceneAndRenderMs.toFixed(0)} ms (${b.edit.stats.dirtyRects} dirty rects, ${b.edit.stats.fullLayers} full layers)`,
      "",
      "| Scenario | fps | p95 frame ms | mean render ms | max render ms | full layer redraws/frame | scaled-cache frames | ≥ 30 fps |",
      "|---|---:|---:|---:|---:|---:|---:|---|",
      ...b.runs.map(
        (r) =>
          `| ${r.scenario} | ${r.fps.toFixed(1)} | ${r.p95FrameMs.toFixed(1)} | ${r.meanRenderMs.toFixed(1)} | ${r.maxRenderMs.toFixed(1)} | ${r.fullLayersPerFrame.toFixed(1)} | ${((r.staleShare ?? 0) * 100).toFixed(0)} % | ${r.fps >= TARGET_FPS ? "yes" : `no (shortfall ${(TARGET_FPS - r.fps).toFixed(1)} fps)`} |`,
      ),
      "",
      "| Benchmark check | Result | Pixels changed vs a fresh render | Detail |",
      "|---|---|---:|---|",
      ...(b.checks ?? []).map((c) => `| ${c.name} | ${c.status} | ${(c.ratio * 100).toFixed(3)} % (limit ${MAX_RATIO * 100} %) | ${c.detail} |`),
      "",
    );
  } else lines.push("## Benchmark", "", "Not run (an earlier step failed).", "");
  if (results.errors.length) lines.push("## Errors", "", ...results.errors.map((e) => `- ${e}`), "");
  const md = lines.join("\n");
  fs.writeFileSync(path.join(OUT, "RENDER_QA.md"), md);
  fs.writeFileSync(path.join(OUT, "render-qa.json"), JSON.stringify(results, null, 2));
  if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${md}\n`);
  console.log(md);
}

try {
  await main();
} catch (e) {
  failed = true;
  results.errors.push(String(e?.stack ?? e));
  console.error(e);
} finally {
  report();
  for (const p of procs) p.kill("SIGTERM");
}
process.exit(failed ? 1 : 0);
