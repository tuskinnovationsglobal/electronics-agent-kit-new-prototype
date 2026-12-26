// Real-window UI evidence for the EAK desktop app (CI, Linux, Xvfb).
//
// Runs a data-driven scenario (scenarios/*.json) against the real debug build under an X
// server. Input is real X input through XTest (xdotool); screenshots are of the whole X
// screen (ImageMagick `import -window root`), so they show the real window, not a webview
// render. WebDriver (tauri-driver) is used only to read the DOM: to find where an element is
// and to wait until the UI shows the expected state. The one non-UI action is fixture setup,
// which creates an isolated software project through the same IPC the UI uses and is labelled
// SETUP in the results.
//
// Usage and step reference: docs/qa/UI_EVIDENCE.md. Configuration is by environment variable.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { remote } from "webdriverio";
import { judgeState, median, pageLayerState, SPEC } from "./layer-view.mjs";
import { buildSixLayer } from "./six-layer.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../..");
const env = (k, d) => process.env[k] ?? d;
const APP = env("EAK_APP", path.join(env("CARGO_TARGET_DIR", path.join(repo, "target")), "debug", "eak-desktop"));
const SCENARIO = path.resolve(env("UI_SCENARIO", path.join(here, "scenarios", "a1-menus.json")));
const OUT = env("UI_OUT", fs.mkdtempSync(path.join(os.tmpdir(), "eak-ui-")));
const SHOTS = path.join(OUT, "screenshots");
const PORT = Number(env("UI_PORT", "4444"));
const NATIVE_DRIVER = env("NATIVE_DRIVER", "");

fs.mkdirSync(SHOTS, { recursive: true });
if (!fs.existsSync(APP)) {
  console.error(`App binary not found: ${APP} (set EAK_APP)`);
  process.exit(2);
}
const scenario = JSON.parse(fs.readFileSync(SCENARIO, "utf8"));
// UI_ONLY (workflow_dispatch `only`): run just this scenario; every other one says it was skipped.
if (env("UI_ONLY", "") && path.basename(SCENARIO, ".json") !== env("UI_ONLY", "")) {
  fs.writeFileSync(path.join(OUT, "UI_EVIDENCE.md"), `# UI evidence: ${scenario.name}\n\nSKIPPED, not run: this run was limited to ${env("UI_ONLY", "")}.\n`);
  console.log(`SKIPPED ${scenario.name}: UI_ONLY=${env("UI_ONLY", "")}`);
  process.exit(0);
}

// Exports ask in a native dialog, which cannot be answered reliably under Xvfb. The debug build takes
// the answer from this file while it exists (src-tauri/src/export_save.rs, `scripted`) and logs each
// question; by default every export is accepted into `exports`. Release builds have no such switch.
const exportsDir = path.resolve(OUT, "exports");
const exportAnswer = path.resolve(OUT, "export-dialog.json");
fs.mkdirSync(exportsDir, { recursive: true });
fs.writeFileSync(exportAnswer, JSON.stringify({ into: exportsDir }));

// Isolated app data: no recent projects, no saved layout, nothing from a real profile.
const appHome = path.join(OUT, "app-data");
const childEnv = {
  ...process.env,
  GDK_BACKEND: "x11",
  EAK_TEST_EXPORT_DIALOG: exportAnswer,
  XDG_DATA_HOME: path.join(appHome, "data"),
  XDG_CONFIG_HOME: path.join(appHome, "config"),
  XDG_CACHE_HOME: path.join(appHome, "cache"),
};
// The user's Documents folder (where Project Home proposes "EAK Projects") is the run's own folder
// too: XDG user directories are read from XDG_CONFIG_HOME/user-dirs.dirs.
const documentsDir = path.join(OUT, "documents");
fs.mkdirSync(path.join(appHome, "config"), { recursive: true });
fs.writeFileSync(path.join(appHome, "config", "user-dirs.dirs"), `XDG_DOCUMENTS_DIR="${documentsDir}"\n`);
// tauri-driver starts WebKitWebDriver on --native-port (default 4445): keep the two apart.
const driverArgs = ["--port", String(PORT), "--native-port", String(PORT + 1)];
if (NATIVE_DRIVER) driverArgs.push("--native-driver", NATIVE_DRIVER);
const driver = spawn(env("TAURI_DRIVER", "tauri-driver"), driverArgs, { env: childEnv, stdio: ["ignore", "pipe", "pipe"] });
const driverLog = fs.createWriteStream(path.join(OUT, "tauri-driver.log"));
driver.stdout.pipe(driverLog);
driver.stderr.pipe(driverLog);
await new Promise((r) => setTimeout(r, 1500));

const sh = (cmd, args) => execFileSync(cmd, args, { encoding: "utf8", env: childEnv }).trim();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
let mockServer = null;
let browser;
let shotN = 0;

function shot(name) {
  const file = `${String(++shotN).padStart(3, "0")}-${name.replace(/[^A-Za-z0-9._-]+/g, "_")}.png`;
  try {
    sh("import", ["-window", "root", path.join(SHOTS, file)]);
    return file;
  } catch (e) {
    console.error(`screenshot failed: ${e.message}`);
    return null;
  }
}

/** Screen position of the app's X window (there is no window manager under Xvfb, so no frame). */
function origin() {
  const id = sh("xdotool", ["search", "--sync", "--onlyvisible", "--name", "^EAK$"]).split("\n")[0];
  const g = Object.fromEntries(
    sh("xdotool", ["getwindowgeometry", "--shell", id])
      .split("\n")
      .map((l) => l.split("=")),
  );
  return { x: Number(g.X), y: Number(g.Y) };
}

// Text is compared without the tick a checked menu item starts with, so a scenario names the item only.
/** Viewport rect of the first visible element matching `selector` whose text starts with `text`. */
const rectOf = (selector, text) =>
  browser.execute(
    (s, t) => {
      const norm = (x) => x.replace(/\s+/g, " ").trim().replace(/^✓\s*/, "");
      for (const el of document.querySelectorAll(s)) {
        const r = el.getBoundingClientRect();
        // A horizontal or vertical SVG line (a straight wire or track), and a group holding only
        // such lines, has a zero-height or zero-width geometry box (the stroke is not counted) yet
        // is drawn: SVG shapes and groups are visible when one side is non-zero. HTML elements
        // (and the <svg> root itself) need both sides.
        const line = el instanceof SVGGraphicsElement && !(el instanceof SVGSVGElement);
        if (line ? r.width === 0 && r.height === 0 : r.width === 0 || r.height === 0) continue;
        if (t && !norm(el.textContent ?? "").startsWith(t)) continue;
        return { x: r.x, y: r.y, w: r.width, h: r.height };
      }
      return null;
    },
    selector,
    text ?? null,
  );

async function waitRect(selector, text, timeout = 15000) {
  let r = null;
  await browser.waitUntil(async () => (r = await rectOf(selector, text)) !== null, {
    timeout,
    interval: 200,
    timeoutMsg: `not visible after ${timeout} ms: ${selector}${text ? ` "${text}"` : ""}`,
  });
  return r;
}

/**
 * What is at viewport point (vx, vy) when it is not the element itself (or inside it): a clipped,
 * scrolled-out or covered element would take the click somewhere else, so the step fails instead
 * (except under another shape of the same SVG drawing).
 */
const coveredBy = (selector, text, vx, vy) =>
  browser.execute(
    (s, t, x, y) => {
      const norm = (v) => v.replace(/\s+/g, " ").trim().replace(/^✓\s*/, "");
      const el = [...document.querySelectorAll(s)].find((e) => {
        const r = e.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && (!t || norm(e.textContent ?? "").startsWith(t));
      });
      const hit = document.elementFromPoint(x, y);
      if (!el || (hit && el.contains(hit))) return null;
      // Inside a drawing, another shape of the same SVG over the target (a marker on a pin) is
      // part of the canvas the click is meant for: the canvas handles it by position.
      if (hit && el.ownerSVGElement && el.ownerSVGElement.contains(hit)) return null;
      return hit ? `${hit.tagName.toLowerCase()}${typeof hit.className === "string" && hit.className ? `.${hit.className.split(" ").join(".")}` : ""}` : "nothing (outside the window)";
    },
    selector,
    text ?? null,
    vx,
    vy,
  );

/** Scroll the first visible match into view (no-op when it is already visible), as a user would. */
const reveal = (selector, text) =>
  browser.execute(
    (s, t) => {
      const norm = (x) => x.replace(/\s+/g, " ").trim().replace(/^✓\s*/, "");
      for (const el of document.querySelectorAll(s)) {
        const r = el.getBoundingClientRect();
        const line = el instanceof SVGGraphicsElement && !(el instanceof SVGSVGElement); // as in rectOf
        if (line ? r.width === 0 && r.height === 0 : r.width === 0 || r.height === 0) continue;
        if (t && !norm(el.textContent ?? "").startsWith(t)) continue;
        el.scrollIntoView({ block: "nearest", inline: "nearest" });
        return;
      }
    },
    selector,
    text ?? null,
  );

/**
 * The part of the first visible match that can be seen: its box cut by every ancestor that
 * clips (overflow other than visible) and by the viewport. `box` is the whole element box.
 */
const visibleRectOf = (selector, text) =>
  browser.execute(
    (s, t) => {
      const norm = (x) => x.replace(/\s+/g, " ").trim().replace(/^✓\s*/, "");
      const el = [...document.querySelectorAll(s)].find((e) => {
        const r = e.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && (!t || norm(e.textContent ?? "").startsWith(t));
      });
      if (!el) return null;
      const r = el.getBoundingClientRect();
      let [x0, y0, x1, y1] = [r.left, r.top, r.right, r.bottom];
      for (let a = el.parentElement; a; a = a.parentElement) {
        const cs = getComputedStyle(a);
        if (cs.overflowX === "visible" && cs.overflowY === "visible") continue;
        const c = a.getBoundingClientRect();
        [x0, y0, x1, y1] = [Math.max(x0, c.left), Math.max(y0, c.top), Math.min(x1, c.right), Math.min(y1, c.bottom)];
      }
      [x0, y0, x1, y1] = [Math.max(x0, 0), Math.max(y0, 0), Math.min(x1, innerWidth), Math.min(y1, innerHeight)];
      const where = (q) => { const h = document.elementFromPoint(q[0], q[1]); return h && !el.contains(h) ? `${h.tagName.toLowerCase()}${typeof h.className === "string" && h.className ? `.${h.className.split(" ").join(".")}` : ""}` : null; };
      return {
        box: { x: r.x, y: r.y, w: r.width, h: r.height },
        vis: { x: x0, y: y0, w: Math.max(0, x1 - x0), h: Math.max(0, y1 - y0) },
        // what covers the box's bottom-centre and right-centre points, if anything
        coverBottom: where([r.x + r.width / 2, r.bottom - 2]),
        coverRight: where([r.right - 2, r.y + r.height / 2]),
      };
    },
    selector,
    text ?? null,
  );

/** The rect once it stops moving (three equal readings in a row: on a busy runner one frame can
 *  outlast a reading): a dock that slides open carries its controls with it. */
async function settledRect(selector, text) {
  let r = await waitRect(selector, text);
  for (let i = 0, still = 0; i < 30 && still < 2; i++) {
    await sleep(100);
    const next = await waitRect(selector, text);
    still = ["x", "y", "w", "h"].every((k) => Math.abs(next[k] - r[k]) < 0.5) ? still + 1 : 0;
    r = next;
  }
  return r;
}

/** Real X pointer click (XTest) at the centre of an element, optionally offset by dx/dy px;
 *  the element is first scrolled into view if needed, as a user would. */
async function xclick(selector, text, dx = 0, dy = 0, button = 1, at = null) {
  await waitRect(selector, text);
  await reveal(selector, text);
  await sleep(150);
  let r;
  // A dock whose slide has not painted yet still has its controls outside the window: measure
  // again for up to 5 s, and fail only when the click point stays covered.
  for (const end = Date.now() + 5000; ; await sleep(200)) {
    r = await settledRect(selector, text);
    // `at` [fx, fy]: fractions of the element's visible part, measured now (a canvas whose size
    // depends on the window and the docks), instead of px offsets from its centre.
    if (at) {
      const v = await visibleRectOf(selector, text);
      if (!v || v.vis.w === 0 || v.vis.h === 0) throw new Error(`no visible part of ${selector}`);
      r = { x: v.vis.x + v.vis.w * at[0] - v.vis.w / 2, y: v.vis.y + v.vis.h * at[1] - v.vis.h / 2, w: v.vis.w, h: v.vis.h };
    }
    const cover = await coveredBy(selector, text, r.x + r.w / 2 + dx, r.y + r.h / 2 + dy);
    if (!cover) break;
    if (Date.now() > end) throw new Error(`the click point of ${selector}${text ? ` "${text}"` : ""} is covered by or scrolled out to ${cover}`);
  }
  const o = origin();
  const x = Math.round(o.x + r.x + r.w / 2 + dx);
  const y = Math.round(o.y + r.y + r.h / 2 + dy);
  // Move first, then click: a native tooltip still shown from the previous control (a `title`)
  // can swallow a click that arrives with the same motion, so the click would be lost.
  sh("xdotool", ["mousemove", "--sync", String(x), String(y)]);
  await sleep(200);
  sh("xdotool", ["click", String(button)]);
  await sleep(250);
  return `XTest ${button === 3 ? "right-" : ""}click at ${x},${y}`;
}

/** Screen point at fractions (fx, fy) of an element (0.5, 0.5 is its centre). */
async function screenPoint(selector, text, fx = 0.5, fy = 0.5) {
  const r = await waitRect(selector, text);
  const cover = await coveredBy(selector, text, r.x + r.w * fx, r.y + r.h * fy);
  if (cover) throw new Error(`point (${fx}, ${fy}) of ${selector} is covered by or scrolled out to ${cover}`);
  const o = origin();
  return { x: Math.round(o.x + r.x + r.w * fx), y: Math.round(o.y + r.y + r.h * fy) };
}

/** Whitespace-normalised text of the first visible match, or null. */
const textOf = (selector) =>
  browser.execute((s) => {
    for (const el of document.querySelectorAll(s)) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) continue;
      return (el.textContent ?? "").replace(/\s+/g, " ").trim();
    }
    return null;
  }, selector);
const attrOf = (selector, attr) => browser.execute((s, a) => document.querySelector(s)?.getAttribute(a) ?? null, selector, attr);

/** Waits until no visible element matches (a hidden dock, a closed menu). */
async function waitGone(selector, timeout = 15000) {
  await browser.waitUntil(async () => (await rectOf(selector)) === null, { timeout, interval: 200, timeoutMsg: `still visible after ${timeout} ms: ${selector}` });
}
/** Values remembered by a step (`save`) for a later `check-attr` (`equalsVar`). */
const vars = {};

/** `{UI_OUT}` in a scenario value is this run's output folder (an absolute path). */
const expand = (v) => String(v).replaceAll("{UI_OUT}", path.resolve(OUT));

const xkey = (keys) => sh("xdotool", ["key", "--clearmodifiers", ...keys.split(" ")]);

const MENU_BAR = 'nav[aria-label="Application menu"]';
const menuButtons = () =>
  browser.execute((s) => [...document.querySelectorAll(`${s} button.menu-btn`)].map((b) => b.textContent.trim()), MENU_BAR);
const openMenuItems = (label) =>
  browser.execute(
    (l) => [...document.querySelectorAll(`ul[role="menu"][aria-label="${l}"] [role="menuitem"]`)].map((b) => b.textContent.replace(/\s+/g, " ").trim()),
    label,
  );

async function openMenu(label) {
  await xclick(`${MENU_BAR} button.menu-btn`, label);
  await waitRect(`ul[role="menu"][aria-label="${label}"]`, null, 5000);
}
/** Escape closes the menu; a second click on its button (a toggle) also does. Throws if neither does. */
async function closeMenu(label) {
  const list = `ul[role="menu"][aria-label="${label}"]`;
  const closed = async () => (await rectOf(list)) === null;
  xkey("Escape");
  try {
    await browser.waitUntil(closed, { timeout: 3000 });
    return "closed with Escape";
  } catch {}
  await xclick(`${MENU_BAR} button.menu-btn`, label);
  await browser.waitUntil(closed, { timeout: 3000, timeoutMsg: `menu ${label} closed neither on Escape nor on a second click` });
  return "Escape did not close it; closed with a second click on the menu button";
}

/**
 * One request to the app's harness endpoint (`<project>/.harness.json`), as the `eak` CLI sends
 * it: one JSON line with the token, one JSON line back (crates/eak-harness/src/endpoint.rs).
 */
// Values saved by fixture-agent-* steps for later steps ("$saved:<name>").
const saved = {};

// A scripted agent session on the open fixture through the app's harness endpoint
// (`<project>/.harness.json` and its token), with the context `eak` / `eak-mcp` would send.
async function agentSession(s, mode) {
  const dir = path.join(OUT, "fixture", s.folder);
  const recFile = path.join(dir, ".harness.json");
  const t0 = Date.now();
  while (!fs.existsSync(recFile) && Date.now() - t0 < 15000) await sleep(200);
  if (!fs.existsSync(recFile)) throw new Error(`no harness endpoint record ${recFile} (the app advertises it for the open project)`);
  const rec = JSON.parse(fs.readFileSync(recFile, "utf8"));
  const token = fs.readFileSync(rec.token_file, "utf8").trim();
  const snap = await ipc("current_project");
  const revision = snap.project.revision;
  const context = { project: { dir, id: snap.project.id }, session_id: s.session ?? "ui-evidence-agent", agent: s.agent ?? "ui-evidence", max_class: "engineering_impacting", apply_mode: mode };
  const raw = (tool, args) => harness(rec.endpoint, { token, tool, args, context });
  const call = async (tool, args) => {
    const out = await raw(tool, args);
    if (!out?.ok) throw new Error(`${tool} refused: ${JSON.stringify(out?.error ?? out)}`);
    return out.result;
  };
  return { call, raw, context, revision };
}

function harness(endpoint, request) {
  return new Promise((resolve, reject) => {
    const where = endpoint.startsWith("tcp:")
      ? { host: endpoint.slice(4).replace(/:\d+$/, ""), port: Number(endpoint.slice(endpoint.lastIndexOf(":") + 1)) }
      : { path: endpoint.replace(/^unix:/, "") };
    const sock = net.createConnection(where);
    let buf = "";
    sock.setTimeout(30000, () => sock.destroy(new Error("harness endpoint timed out")));
    sock.on("connect", () => sock.write(JSON.stringify(request) + "\n"));
    sock.on("data", (d) => {
      buf += d;
      const nl = buf.indexOf("\n");
      if (nl >= 0) {
        sock.end();
        try {
          resolve(JSON.parse(buf.slice(0, nl)));
        } catch (e) {
          reject(e);
        }
      }
    });
    sock.on("error", reject);
  });
}

// The same IPC entry point the UI's api.ts uses (async callback: WebKitWebDriver cannot return promises).
async function ipc(cmd, args = {}) {
  const raw = await browser.executeAsync(
    (c, a, done) =>
      window.__TAURI_INTERNALS__
        .invoke(c, a)
        .then((v) => done(JSON.stringify({ ok: v ?? null })))
        .catch((e) => done(JSON.stringify({ err: String(e) }))),
    cmd,
    args,
  );
  const r = JSON.parse(raw);
  if ("err" in r) throw new Error(`${cmd}: ${r.err}`);
  return r.ok;
}

/** One result row: runs `fn`, which returns evidence text (or { evidence, file }) or throws. */
async function run(st, fn) {
  const t0 = Date.now();
  let result = "PASS";
  let evidence = "";
  let file = null;
  try {
    const r = await fn();
    if (r && typeof r === "object") ({ evidence, file } = r);
    else evidence = r ?? "";
  } catch (e) {
    result = "FAIL";
    evidence = String(e?.message ?? e).split("\n")[0];
    file = e?.file ?? null; // the picture the check was made on
  }
  if (!file && st.shot !== false) file = shot(st.id);
  // Evidence that was expected but not taken is a failure, not a pass without a picture.
  if (!file && st.shot !== false) {
    result = "FAIL";
    evidence = `no screenshot taken${evidence ? `; ${evidence}` : ""}`;
  }
  const row = { id: st.id, title: st.title ?? st.do, result, evidence, file, ms: Date.now() - t0 };
  results.push(row);
  console.log(`${result.padEnd(4)} ${row.id} ${row.title} — ${evidence}`);
}

const savedRects = new Map();
let markerOn = false;

/** Files under exports/ (with size) and the questions the export dialog has asked so far. */
function exportState() {
  const files = fs
    .readdirSync(exportsDir, { recursive: true })
    .map(String)
    .filter((f) => fs.statSync(path.join(exportsDir, f)).isFile())
    .map((f) => `${f} (${fs.statSync(path.join(exportsDir, f)).size} B)`)
    .sort();
  const log = `${exportAnswer}.asked`;
  const asked = fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  return { files, asked };
}
let exportsBefore = exportState();

/** Step types (docs/qa/UI_EVIDENCE.md). Each returns evidence text or throws. */
const handlers = {
  async wait(s) {
    await waitRect(s.selector, s.text, s.timeout ?? 30000);
    return `visible: ${s.selector}${s.text ? ` "${s.text}"` : ""}`;
  },
  async "fixture-project"(s) {
    const dir = path.join(OUT, "fixture", s.folder ?? "ui-evidence-fixture");
    fs.mkdirSync(path.dirname(dir), { recursive: true });
    await ipc("create_project", { path: dir, name: s.name });
    // Reload to Project Home so the project is then opened through the UI (Recent list).
    await browser.execute(() => window.location.reload());
    await waitRect("button.home-row", s.name, 30000);
    return `SETUP (IPC create_project, isolated software fixture "${s.name}"; not a UI action)`;
  },
  // SETUP: typed engine commands for the open project, each through the same `execute_command` IPC
  // the editors use, at the current revision. Every command must be accepted. Used where the
  // objects under test have no drawing tool yet (schema v4 objects, ADR-0042).
  async "fixture-commands"(s) {
    for (const command of s.commands) {
      const snap = await ipc("current_project");
      const r = await ipc("execute_command", { expected_revision: snap.project.revision, command });
      if (!r?.accepted) throw new Error(`${command.type} refused: ${JSON.stringify(r?.error)}`);
    }
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    return `SETUP (IPC execute_command: ${s.commands.map((c) => c.type).join(", ")}; not a UI action)${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  // SETUP: the synthetic 6-layer board of the layer-view evidence (`six-layer.mjs`), built with typed
  // engine commands. `stage`: "placement" (parts and zones) or "routing" (tracks and vias).
  async "fixture-six-layer"(s) {
    await browser.setTimeout({ script: 120000 });
    const built = await buildSixLayer(
      s.stage,
      async (command) => {
        const snap = await ipc("current_project");
        const r = await ipc("execute_command", { expected_revision: snap.project.revision, command });
        if (!r?.accepted) throw new Error(`${command.label ?? command.type} refused: ${JSON.stringify(r?.error)}`);
      },
      () => ipc("current_project"),
    );
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 60000);
    return `SETUP (IPC execute_command: ${built}; not a UI action)${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  // XTest click at a board point `at` (mm, Y up) of the PCB canvas.
  async "click-board"(s) {
    const page = await browser.execute(pageLayerState, { p: s.at });
    const o = origin();
    const [x, y] = [Math.round(o.x + page.at.p[0]), Math.round(o.y + page.at.p[1])];
    sh("xdotool", ["mousemove", "--sync", String(x), String(y)]);
    await sleep(200);
    sh("xdotool", ["click", "1"]);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    return `XTest click at ${x},${y} (board ${s.at.join(", ")} mm)${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  // Pixels of the real window against the look `state` requires (`layer-view.mjs`). The picture is
  // the one that is judged, and it is known to be current: the canvas frame counter must be still,
  // then a 6 px marker in the window's bottom right corner changes colour, and only a screenshot
  // that shows the new marker colour (so a window frame painted after the canvas) is used.
  async "layer-pixels"(s) {
    const read = () => browser.execute(pageLayerState, SPEC.probes);
    const o = origin();
    sh("xdotool", ["mousemove", "--sync", String(o.x + 2), String(o.y + 2)]); // no tooltip over the canvas
    let page = await read();
    for (let still = 0, end = Date.now() + 20000; still < 4 || page?.draw !== "drawn"; ) {
      if (Date.now() > end) throw new Error(`the PCB canvas did not settle (draw state ${page?.draw}, ${page?.frames} frames)`);
      await sleep(200);
      const next = await read();
      still = next && next.frames === page?.frames ? still + 1 : 0;
      page = next;
    }
    const patch = (file, x, y) =>
      median(execFileSync("convert", [path.join(SHOTS, file), "-crop", `5x5+${Math.floor(x) - 2}+${Math.floor(y) - 2}`, "+repage", "-depth", "8", "rgb:-"]), 3);
    const sample = (file) => Object.fromEntries(Object.entries(page.at).map(([k, [x, y]]) => [k, patch(file, o.x + x, o.y + y)]));
    const before = shot(`${s.id}-before-marker`);
    if (!before) throw new Error("no screenshot taken");
    const unforced = sample(before);
    fs.rmSync(path.join(SHOTS, before));
    markerOn = !markerOn;
    const colour = markerOn ? [255, 0, 255] : [0, 255, 0];
    const corner = await browser.execute((rgb) => {
      const m = document.getElementById("qa-frame-marker") ?? document.body.appendChild(Object.assign(document.createElement("div"), { id: "qa-frame-marker" }));
      m.style.cssText = `position:fixed;right:0;bottom:0;width:6px;height:6px;z-index:2147483647;pointer-events:none;background:rgb(${rgb})`;
      return [innerWidth - 3, innerHeight - 3];
    }, colour);
    let file = null;
    for (const end = Date.now() + 15000; ; ) {
      file = shot(s.id);
      if (!file) throw new Error("no screenshot taken");
      if (patch(file, o.x + corner[0], o.y + corner[1]).every((v, i) => Math.abs(v - colour[i]) <= 8)) break;
      fs.rmSync(path.join(SHOTS, file));
      if (Date.now() > end) throw new Error("the window never showed the frame marker: every screenshot would be stale");
      await sleep(200);
    }
    const pixels = sample(file);
    const late = Object.keys(pixels).filter((k) => pixels[k].some((v, i) => Math.abs(v - unforced[k][i]) > 8));
    const got = judgeState(s.state, pixels, page);
    const evidence = `${s.state}, canvas frame ${page.frames}, ${page.pxPerMm.toFixed(1)} px/mm${late.length ? `; the window was still stale at ${late.join(", ")} before the marker` : ""}: ${got.text}`;
    if (!got.ok) throw Object.assign(new Error(evidence), { file });
    return { evidence, file };
  },
  // SETUP: an agent session in propose mode (ADR-0051) reaching the app through its harness
  // endpoint, exactly as `eak --propose` in the Terminal workspace would: proposal_begin (`proposalTitle`,
  // rationale), one design call per command at the project revision, then proposal_submit. In a
  // command, "$created:N" is replaced by the first id the Nth command created. The project must not
  // move; the step fails if it does or if any call is refused.
  async "fixture-agent-propose"(s) {
    const { call, context, revision } = await agentSession(s, "propose");
    await call("proposal_begin", { title: s.proposalTitle ?? "", rationale: s.rationale ?? "" });
    const created = [];
    let id = null;
    for (const raw of s.commands) {
      const { type, ...fields } = JSON.parse(JSON.stringify(raw).replace(/"\$created:(\d+)"/g, (_, i) => JSON.stringify(created[Number(i)] ?? "")));
      const r = await call(type, { expected_revision: revision, ...fields });
      if (r?.proposed !== true) throw new Error(`${type} was not proposed: ${JSON.stringify(r)}`);
      created.push(r.created?.[0] ?? null);
      id = r.proposal_id;
    }
    if (s.submit !== false) await call("proposal_submit", { proposal_id: id });
    if (s.save) saved[s.save] = id;
    const after = (await ipc("current_project")).project.revision;
    if (after !== revision) throw new Error(`the project moved from revision ${revision} to ${after} while proposing`);
    return `SETUP (agent session "${context.agent}" in propose mode through the app harness endpoint: ${s.commands.map((c) => c.type).join(", ")} → proposal ${id}; project still at revision ${after}; not a UI action)`;
  },
  // SETUP: harness tool calls of one scripted agent session through the app's endpoint (for
  // example WEFT messages), exactly as `eak-mcp` sends them. "$saved:<name>" in the arguments is
  // a value an earlier step saved; `save: "<name>=<dotted.path>"` saves one from a result.
  async "fixture-agent-calls"(s) {
    const { call, context } = await agentSession(s, s.mode ?? "propose");
    const done = [];
    for (const c of s.calls) {
      const args = JSON.parse(JSON.stringify(c.args ?? {}).replace(/"\$saved:([\w-]+)"/g, (_, k) => {
        if (!(k in saved)) throw new Error(`nothing saved as ${k}`);
        return JSON.stringify(saved[k]);
      }));
      const r = await call(c.tool, args);
      if (c.save) {
        const [k, p] = c.save.split("=");
        const v = p.split(".").reduce((o, x) => o?.[x], r);
        if (v === undefined || v === null) throw new Error(`${c.tool}: no ${p} in ${JSON.stringify(r)}`);
        saved[k] = v;
      }
      done.push(c.args?.kind ? `${c.tool}(${c.args.kind})` : c.tool);
    }
    return `SETUP (agent session "${context.agent}" through the app harness endpoint: ${done.join(", ")}; not a UI action)`;
  },
  // SETUP: one design call of a scripted agent session at the current revision. With `refused` the
  // app must refuse it with that error code. `save` as in fixture-agent-calls, from the result or,
  // when refused, from the error.
  async "fixture-agent-design"(s) {
    const { context, raw, revision } = await agentSession(s, "apply");
    const args = JSON.parse(JSON.stringify(s.args ?? {}).replace(/"\$saved:([\w-]+)"/g, (_, k) => JSON.stringify(saved[k] ?? "")));
    const out = await raw(s.tool, { expected_revision: revision, ...args });
    if (s.refused ? out?.error?.code !== s.refused : !out?.ok) throw new Error(`${s.tool}: expected ${s.refused ?? "ok"}, got ${JSON.stringify(out?.error ?? out)}`);
    if (s.save) {
      const [k, p] = s.save.split("=");
      const v = p.split(".").reduce((o, x) => o?.[x], s.refused ? out.error : out.result);
      if (v === undefined || v === null) throw new Error(`${s.tool}: no ${p}`);
      saved[k] = v;
    }
    return `SETUP (agent session "${context.agent}" through the app harness endpoint: ${s.tool} ${s.refused ? `refused with ${s.refused}` : "accepted"}; not a UI action)`;
  },
  // SETUP: one localStorage entry of the webview, for a QA switch the interface does not offer.
  async "setup-storage"(s) {
    await browser.execute((k, v) => localStorage.setItem(k, v), s.key, s.value);
    return `SETUP (localStorage ${s.key}=${s.value}; not a UI action)`;
  },
  // SETUP: one typed engine command on the active project through the same IPC the UI's
  // api.execute uses (for example a fixture board outline). Run it before the project is opened
  // from Recent projects, so the UI loads the result.
  async "fixture-command"(s) {
    const snap = await ipc("current_project");
    const r = await ipc("execute_command", { expected_revision: snap.project.revision, command: s.command });
    if (!r.accepted) throw new Error(`${s.command.type} rejected: ${JSON.stringify(r.error)}`);
    return `SETUP (IPC execute_command ${s.command.type} → revision ${r.revision_after}; not a UI action)`;
  },
  // SETUP: a 3D model reference on a project-library part (licence and provenance recorded),
  // through the same `UpsertComponentDefinition` the Library dock's Attach 3D model sends. Only
  // the reference is stored (the IR keeps a path); the file is not needed for the Assets view.
  async "fixture-model"(s) {
    const snap = await ipc("current_project");
    const def = snap.project.library?.[s.component];
    if (!def) throw new Error(`no project-library part ${s.component} (place it first)`);
    const model_ref = {
      source: { kind: "file", path: s.path },
      format: s.format,
      quality: s.quality ?? null,
      transform: { offset_mm: [0, 0, 0], rotation_deg: [0, 0, 0], scale: [1, 1, 1] },
      licence: s.licence ?? null,
      provenance: s.provenance,
    };
    const command = { type: "UpsertComponentDefinition", definition: { ...def, model3d: { kind: "box", color: "#808080", external_ref: null, ...def.model3d, model_ref } } };
    const r = await ipc("execute_command", { expected_revision: snap.project.revision, command });
    if (!r?.accepted) throw new Error(`UpsertComponentDefinition refused: ${JSON.stringify(r?.error)}`);
    return `SETUP (IPC execute_command UpsertComponentDefinition: ${s.component} model ${s.path}; not a UI action)`;
  },
  // SETUP: an open-source library folder (manifest with licence and source, plus one definition
  // copied from a built-in part under a new id), imported through the IPC the Library browser
  // uses. Needs an open project (the built-in part is read through library_search).
  async "fixture-library"(s) {
    const dir = path.join(OUT, "fixture", `library-${s.name}`);
    fs.rmSync(dir, { recursive: true, force: true });
    fs.mkdirSync(dir, { recursive: true });
    const hits = await ipc("library_search", { query: s.from, category: "", source: "builtin" });
    const base = (hits ?? []).find((p) => p.id === s.from);
    if (!base) throw new Error(`no built-in part ${s.from}`);
    const def = { ...base.def, id: s.part, name: s.partName, provenance: `UI evidence fixture: copy of built-in ${s.from}` };
    fs.writeFileSync(path.join(dir, `${s.part}.json`), JSON.stringify(def, null, 2));
    fs.writeFileSync(path.join(dir, "manifest.json"), JSON.stringify({ name: s.name, licence: s.licence, source_url: s.source }, null, 2));
    const r = await ipc("library_import_open_source", { dir });
    return `SETUP (IPC library_import_open_source: "${s.name}", licence ${s.licence}, ${r.accepted.length} part(s); not a UI action)`;
  },
  // SETUP: writes the scenario's `.kicad_sym` text (`lines`, an original test symbol) and imports
  // it through `kicad_import_commit`, the IPC the KiCad import dialog commits with (licence and
  // source recorded). The dialog itself needs a native file chooser.
  async "fixture-kicad-symbol"(s) {
    const dir = path.join(OUT, "fixture");
    fs.mkdirSync(dir, { recursive: true });
    const file = path.join(dir, `${s.file}.kicad_sym`);
    fs.writeFileSync(file, s.lines.join("\n") + "\n");
    const r = await ipc("kicad_import_commit", { path: file, licence: s.licence, source: s.source });
    if (r.components_created !== 1) throw new Error(`expected 1 imported symbol, got ${r.components_created} (rejected: ${r.rejected.join("; ")})`);
    return `SETUP (IPC kicad_import_commit: ${s.file}.kicad_sym, licence ${s.licence}, ${r.component_ids.join(", ")}; not a UI action)`;
  },
  async "fixture-mock-provider"(s) {
    if (mockServer) {
      await new Promise((r) => mockServer.close(r));
      mockServer = null;
    }
    mockServer = http.createServer((req, res) => {
      if (req.method === "GET" && req.url?.endsWith("/models")) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ data: [{ id: "eak-test-model", object: "model" }] }));
        return;
      }
      if (req.method === "POST" && req.url?.endsWith("/chat/completions")) {
        let body = "";
        req.on("data", (c) => (body += c));
        req.on("end", () => {
          const parsed = JSON.parse(body || "{}");
          const msgs = parsed.messages ?? [];
          const last = msgs[msgs.length - 1] ?? {};
          let text = "";
          let toolCall = null;
          if (last.role === "tool") {
            const hadSummary = msgs.some((m) => m.role === "assistant" && m.tool_calls?.some((t) => t.function?.name === "get_design_summary"));
            const hadSet = msgs.some((m) => m.role === "assistant" && m.tool_calls?.some((t) => t.function?.name === "SetProjectName"));
            if (hadSummary && !hadSet) {
              text = "Proposing project rename.";
              toolCall = { id: "call_set", type: "function", function: { name: "SetProjectName", arguments: JSON.stringify({ name: "M3 Updated Board" }) } };
            } else {
              text = "I inspected the design summary and proposed renaming the project to M3 Updated Board.";
            }
          } else if (String(last.content ?? "").toLowerCase().includes("rename")) {
            text = "Inspecting project first.";
            toolCall = { id: "call_sum", type: "function", function: { name: "get_design_summary", arguments: "{}" } };
          } else {
            text = "Confirmed: the conversation context and updated project state are active.";
          }

          if (parsed.stream) {
            res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" });
            if (text) {
              res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { role: "assistant", content: text } }] })}\n\n`);
            }
            if (toolCall) {
              res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { tool_calls: [{ index: 0, ...toolCall }] }, finish_reason: "tool_calls" }] })}\n\n`);
            } else {
              res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\n\n`);
            }
            res.write("data: [DONE]\n\n");
            res.end();
          } else {
            const reply = {
              id: "cmpl_mock",
              choices: [{
                index: 0,
                finish_reason: toolCall ? "tool_calls" : "stop",
                message: {
                  role: "assistant",
                  content: text,
                  ...(toolCall ? { tool_calls: [toolCall] } : {}),
                },
              }],
            };
            res.writeHead(200, { "Content-Type": "application/json" });
            res.end(JSON.stringify(reply));
          }
        });
        return;
      }
      res.writeHead(404);
      res.end();
    });
    await new Promise((r) => mockServer.listen(0, "127.0.0.1", r));
    const port = mockServer.address().port;
    const baseUrl = `http://127.0.0.1:${port}/v1`;
    const savedProv = await ipc("model_save_provider", {
      profile: {
        id: null,
        label: s.label ?? "Test OpenAI Server",
        provider: "openai-compatible",
        kind: "open_ai_compatible",
        base_url: baseUrl,
        model: "eak-test-model",
        org_id: null,
        project_id: null,
      },
      api_key: null,
    });
    await ipc("model_set_default", { id: savedProv.id });
    return `SETUP (deterministic OpenAI-compatible mock server at ${baseUrl}; not a UI action)`;
  },
  async reload(s) {
    await browser.execute(() => window.location.reload());
    await sleep(800);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 30000);
    return `reloaded window${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  // XTest typing of `value` (with `{UI_OUT}` replaced by this run's output folder): into
  // `selector` after clicking it, or without one into the focused field.
  async type(s) {
    const how = s.selector ? await xclick(s.selector, s.text) : "focused field";
    const value = expand(s.value);
    sh("xdotool", ["type", "--delay", "40", "--", value]);
    await sleep(300);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    return `${how}; XTest typed "${value}"${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  // A native window the webview cannot see (tauri-plugin-dialog's GTK file chooser): waits until
  // a window named `window` is shown, focuses it and sends `keys` (XTest; default Escape, which
  // cancels it). Fails if the window never appears or is still open afterwards. Picking a folder
  // in the chooser is not deterministic under Xvfb (it opens on Recent with Open disabled, and
  // Return on a typed path does not select it), so scenarios type the path into the app instead.
  async "native-dialog"(s) {
    const find = () => {
      try {
        return sh("xdotool", ["search", "--onlyvisible", "--name", s.window]).split("\n")[0] || null;
      } catch {
        return null; // xdotool search exits 1 when nothing matches
      }
    };
    const until = async (open, ms) => {
      const t0 = Date.now();
      while (Date.now() - t0 < ms) {
        const id = find();
        if (open ? id : !id) return id ?? true;
        await sleep(250);
      }
      return null;
    };
    const id = await until(true, s.timeout ?? 15000);
    if (!id) throw new Error(`no native window named "${s.window}" after ${s.timeout ?? 15000} ms`);
    await sleep(700);
    const file = shot(s.id);
    const keys = s.keys ?? "Escape";
    sh("xdotool", ["windowfocus", "--sync", id]);
    await sleep(200);
    xkey(keys);
    if (!(await until(false, 5000))) throw new Error(`the native window "${s.window}" is still open after XTest ${keys}`);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    return { evidence: `native window "${s.window}" shown (screenshot), XTest ${keys} closed it${s.expect ? `; then visible: ${s.expect}` : ""}`, file };
  },
  async click(s) {
    const how = await xclick(s.selector, s.text, s.dx ?? 0, s.dy ?? 0, s.button === "right" ? 3 : 1, s.at ?? null);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    if (s.gone) await waitGone(s.gone, s.timeout ?? 20000);
    return `${how}${s.expect ? `; then visible: ${s.expect}` : ""}${s.gone ? `; then gone: ${s.gone}` : ""}`;
  },
  // Passes when the element's whole box can be seen: no clipping ancestor, no viewport edge and
  // nothing drawn over its bottom or right edge (a canvas taller than the room its layout gives it).
  async fits(s) {
    await waitRect(s.selector, s.text);
    const v = await visibleRectOf(s.selector, s.text);
    const fmt = (b) => `${Math.round(b.w)}×${Math.round(b.h)} at ${Math.round(b.x)},${Math.round(b.y)}`;
    const msg = `box ${fmt(v.box)}, visible ${fmt(v.vis)}`;
    const cut = v.box.w - v.vis.w > 1 || v.box.h - v.vis.h > 1;
    if (cut || v.coverBottom || v.coverRight)
      throw new Error(`${s.selector} does not fit its layout: ${msg}${v.coverBottom ? `; bottom edge under ${v.coverBottom}` : ""}${v.coverRight ? `; right edge under ${v.coverRight}` : ""}`);
    return `fits: ${msg}`;
  },
  // Passes once no visible element matches (a removed control, a closed dialog); fails if one
  // is still visible after `timeout` ms.
  async absent(s) {
    const timeout = s.timeout ?? 3000;
    const t0 = Date.now();
    while (Date.now() - t0 < timeout) {
      if ((await rectOf(s.selector, s.text)) === null) return `absent: ${s.selector}${s.text ? ` "${s.text}"` : ""}`;
      await sleep(200);
    }
    throw new Error(`still visible after ${timeout} ms: ${s.selector}${s.text ? ` "${s.text}"` : ""}`);
  },
  async key(s) {
    xkey(s.keys);
    await sleep(300);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    if (s.gone) await waitGone(s.gone, s.timeout ?? 20000);
    return `XTest key ${s.keys}${s.expect ? `; then visible: ${s.expect}` : ""}${s.gone ? `; then gone: ${s.gone}` : ""}`;
  },
  // XTest pointer move to fractions `at` of an element; `report` is read after it. With
  // `changed` the report must differ from what it showed before the move.
  async move(s) {
    const before = s.report ? await textOf(s.report) : null;
    const [fx, fy] = s.at ?? [0.5, 0.5];
    const p = await screenPoint(s.selector, s.text, fx, fy);
    // Two motion events: the first one crossing into the element may arrive as an enter only.
    sh("xdotool", ["mousemove", "--sync", String(p.x - 2), String(p.y - 2)]);
    await sleep(100);
    sh("xdotool", ["mousemove", "--sync", String(p.x), String(p.y)]);
    await sleep(300);
    if (!s.report) return `XTest move to ${p.x},${p.y}`;
    let now = null;
    await browser.waitUntil(async () => {
      now = await textOf(s.report);
      return now !== null && now !== "—" && (!s.changed || now !== before);
    }, { timeout: s.timeout ?? 5000, interval: 100, timeoutMsg: `${s.report} did not update (before "${before}")` });
    return `XTest move to ${p.x},${p.y}; ${s.report}: "${before}" → "${now}"`;
  },
  // XTest drag: press at the element's centre, move by dx/dy in steps, release. `attr` (default
  // aria-valuenow) of the element must change; `save` remembers its new value.
  async drag(s) {
    const attr = s.attr ?? "aria-valuenow";
    const before = await attrOf(s.selector, attr);
    const p = await screenPoint(s.selector, s.text);
    const steps = 6;
    sh("xdotool", ["mousemove", "--sync", String(p.x), String(p.y), "mousedown", "1"]);
    for (let i = 1; i <= steps; i++) {
      await sleep(40);
      sh("xdotool", ["mousemove", "--sync", String(Math.round(p.x + ((s.dx ?? 0) * i) / steps)), String(Math.round(p.y + ((s.dy ?? 0) * i) / steps))]);
    }
    sh("xdotool", ["mouseup", "1"]);
    await sleep(300);
    const after = await attrOf(s.selector, attr);
    if (after === before) throw new Error(`${attr} stayed ${before} after an XTest drag of ${s.dx ?? 0},${s.dy ?? 0}`);
    if (s.save) vars[s.save] = after;
    return `XTest drag ${s.dx ?? 0},${s.dy ?? 0} from ${p.x},${p.y}; ${attr} ${before} → ${after}`;
  },
  // XTest typing into whatever has the keyboard focus, then waits for `expect`.
  // Sets how the next export dialogs are answered: `into` (a folder under exports/) accepts the
  // suggested name there, `cancel` cancels, `native` lets the real dialog open. Remembers the files
  // and questions so far for `export-check`.
  async "export-answer"(s) {
    exportsBefore = exportState();
    if (s.native) {
      fs.rmSync(exportAnswer, { force: true });
      return "the next export opens the real native dialog";
    }
    const into = s.into ? path.join(exportsDir, s.into) : null;
    if (into) fs.mkdirSync(into, { recursive: true });
    fs.writeFileSync(exportAnswer, JSON.stringify(into ? { into } : { cancel: true }));
    exportsBefore = exportState();
    return into ? `the export dialog will be answered with exports/${s.into}` : "the export dialog will be cancelled";
  },
  // Checks an export since the last `export-answer`. `file` (under exports/) must start with `magic`
  // (hex) and contain `contains`; `start` is the folder the dialog started in; `unchanged`: no file
  // was written anywhere under exports/; `asked`: number of dialogs shown.
  async "export-check"(s) {
    const out = [];
    const questions = () => exportState().asked.slice(exportsBefore.asked.length);
    if (s.asked !== undefined) {
      const t0 = Date.now();
      while (questions().length < s.asked && Date.now() - t0 < (s.timeout ?? 60000)) await sleep(250);
      if (questions().length !== s.asked) throw new Error(`${questions().length} export dialog(s) asked, expected ${s.asked}`);
      out.push(`${s.asked} dialog(s) asked`);
    }
    if (s.start) {
      const q = questions().at(-1);
      if (q?.start !== path.join(exportsDir, s.start)) throw new Error(`the dialog started in ${q?.start}, expected exports/${s.start}`);
      out.push(`"${q.title}" started in exports/${s.start}`);
    }
    if (s.file) {
      const bytes = fs.readFileSync(path.join(exportsDir, s.file));
      if (bytes.length === 0) throw new Error(`exports/${s.file} is empty`);
      if (s.magic && !bytes.subarray(0, s.magic.length / 2).equals(Buffer.from(s.magic, "hex"))) throw new Error(`exports/${s.file} starts with ${bytes.subarray(0, 8).toString("hex")}, expected ${s.magic}`);
      if (s.contains && !bytes.includes(s.contains)) throw new Error(`exports/${s.file} does not contain ${s.contains}`);
      out.push(`exports/${s.file}: ${bytes.length} bytes${s.magic ? `, starts with ${s.magic}` : ""}${s.contains ? `, contains ${s.contains}` : ""}`);
    }
    if (s.unchanged) {
      await sleep(500);
      const now = exportState().files;
      if (JSON.stringify(now) !== JSON.stringify(exportsBefore.files)) throw new Error(`exports/ changed: ${now.join(", ")}`);
      out.push(`exports/ unchanged (${now.length} file(s), no partial file)`);
    }
    return out.join("; ");
  },
  // File read: a path under the run's Documents folder (where Project Home creates projects by
  // default) must exist, e.g. the project file a UI action created. Nothing is written.
  async "file-exists"(s) {
    const p = path.join(documentsDir, s.path);
    if (!fs.existsSync(p)) throw new Error(`not on disk: Documents/${s.path}`);
    return `on disk: Documents/${s.path}`;
  },
  async gone(s) {
    await waitGone(s.selector, s.timeout ?? 15000);
    return `not visible: ${s.selector}`;
  },
  // Reads an attribute; with `equalsVar` it must equal the value a previous step saved.
  async "check-attr"(s) {
    await waitRect(s.selector, s.text, s.timeout ?? 15000);
    const v = await attrOf(s.selector, s.attr);
    if (s.equalsVar && v !== vars[s.equalsVar]) throw new Error(`${s.attr} is ${v}, expected ${vars[s.equalsVar]} (saved as ${s.equalsVar})`);
    // `minTokens`: the value has at least that many whitespace-separated parts (e.g. polygon points).
    const tokens = String(v ?? "").trim().split(/\s+/).filter(Boolean).length;
    if (s.minTokens && tokens < s.minTokens) throw new Error(`${s.attr} has ${tokens} part(s), expected at least ${s.minTokens}`);
    const shown = s.minTokens ? `${tokens} part(s), at least ${s.minTokens}` : v;
    return `${s.selector} ${s.attr}=${shown}${s.equalsVar ? ` (equals saved ${s.equalsVar})` : ""}`;
  },
  // Reloads the webview (a new UI session with the same app data), then waits for `expect`.
  async reload(s) {
    await browser.execute(() => window.location.reload());
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 30000);
    return `webview reloaded${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  async menu(s) {
    await openMenu(s.menu);
    await xclick(`ul[role="menu"][aria-label="${s.menu}"] [role="menuitem"]`, s.item);
    if (s.expect) await waitRect(s.expect, s.expectText, s.timeout ?? 20000);
    if (s.gone) await waitGone(s.gone, s.timeout ?? 20000);
    return `${s.menu} › ${s.item}${s.expect ? `; then visible: ${s.expect}` : ""}`;
  },
  async shot() {
    return "screenshot";
  },
  // DOM read: the viewport rect of the first visible match. `save` stores it under a name;
  // `same` fails unless it equals (within 0.5 px) the rect saved under that name.
  async rect(s) {
    const r = await waitRect(s.selector, s.text, s.timeout ?? 10000);
    const fmt = (q) => `x=${q.x.toFixed(1)} y=${q.y.toFixed(1)} w=${q.w.toFixed(1)} h=${q.h.toFixed(1)}`;
    if (s.save) {
      savedRects.set(s.save, r);
      return `saved "${s.save}": ${fmt(r)}`;
    }
    const before = savedRects.get(s.same);
    if (!before) throw new Error(`no rect saved as "${s.same}"`);
    if (["x", "y", "w", "h"].some((k) => Math.abs(r[k] - before[k]) > 0.5)) throw new Error(`moved: was ${fmt(before)}, now ${fmt(r)}`);
    return `unchanged since "${s.same}": ${fmt(r)}`;
  },
  // DOM read: waits until exactly `equals` elements match (visible or not), e.g. markers drawn.
  async count(s) {
    let n = -1;
    const read = () => browser.execute((q) => document.querySelectorAll(q).length, s.selector);
    try {
      await browser.waitUntil(async () => (n = await read()) === s.equals, { timeout: s.timeout ?? 10000, interval: 200 });
    } catch {
      throw new Error(`${n} element(s) match ${s.selector}, expected ${s.equals}`);
    }
    return `${n} element(s) match ${s.selector}`;
  },
  // Opens every top-level menu in turn: one row and one screenshot per menu, listing its items.
  async "each-menu"(s) {
    const labels = await menuButtons();
    if (labels.length === 0) throw new Error("no menus in the application menu bar");
    for (const label of labels) {
      await run({ id: `${s.id}-${label}`, title: `${s.title ?? "Menu"}: ${label}` }, async () => {
        await openMenu(label);
        const items = await openMenuItems(label);
        await sleep(200);
        const file = shot(`${s.id}-${label}`);
        const how = await closeMenu(label);
        return { evidence: `${items.length} items: ${items.join(" | ")} (${how})`, file };
      });
    }
    return `opened ${labels.length} menus: ${labels.join(", ")}`;
  },
};

try {
  browser = await remote({
    hostname: "127.0.0.1",
    port: PORT,
    logLevel: "error",
    capabilities: { "tauri:options": { application: APP } },
  });
  for (const raw of scenario.steps) {
    // "$saved:<name>" in a selector or expected text is a value an earlier SETUP step saved
    // (for example a proposal id), so a step can address one proposal's row.
    const st = { ...raw };
    for (const k of ["selector", "expect", "gone", "text", "expectText"])
      if (typeof st[k] === "string") st[k] = st[k].replace(/\$saved:([\w-]+)/g, (m, n) => (n in saved ? String(saved[n]) : m));
    const h = handlers[st.do];
    if (!h) {
      await run({ ...st, shot: false }, () => {
        throw new Error(`unknown step type "${st.do}"`);
      });
      continue;
    }
    // each-menu adds one row per menu; its summary row needs no extra screenshot.
    await run(st.do === "each-menu" ? { ...st, shot: false } : st, () => h(st));
  }
} catch (e) {
  await run({ id: "SESSION", title: "WebDriver session" }, () => {
    throw e;
  });
} finally {
  try {
    await browser?.deleteSession();
  } catch {}
  try {
    if (mockServer) await new Promise((r) => mockServer.close(r));
  } catch {}
  driver.kill();
}

const failed = results.filter((r) => r.result !== "PASS").length;
const md = [
  `# UI evidence: ${scenario.name}`,
  "",
  scenario.description ?? "",
  "",
  `Commit \`${env("GITHUB_SHA", "local")}\`; ${results.length} rows, ${failed} failed.`,
  "Input: real X input (XTest via xdotool). Screenshots: whole X screen (ImageMagick import). WebDriver only reads the DOM.",
  "",
  "| Step | What | Result | Evidence | Screenshot |",
  "|---|---|---|---|---|",
  ...results.map((r) => `| ${r.id} | ${r.title} | ${r.result} | ${r.evidence.replace(/\|/g, "\\|")} | ${r.file ?? "—"} |`),
  "",
].join("\n");
fs.writeFileSync(path.join(OUT, "UI_EVIDENCE.md"), md);
console.log(`\n${results.length} rows, ${failed} failed; results in ${OUT}`);
// A scenario that recorded no rows proved nothing: that fails too.
process.exit(failed === 0 && results.length > 0 ? 0 : 1);
