// The studio around the board (ADR-0086): renderer, cameras, image-based light, key light with
// shadows, contact shadow, ambient occlusion on a settled view, and frames drawn only on demand.
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { GTAOPass } from "three/examples/jsm/postprocessing/GTAOPass.js";
import { FullScreenQuad } from "three/examples/jsm/postprocessing/Pass.js";
import { documentColour } from "../render/canvas2d";
import type { ResourceProfile } from "../resourceProfile";
import type { Loop } from "./boardGeometry";
import { disposeStudio, KEY, studioScene } from "./studio";

export const FOV = 40;
export type StageCamera = THREE.PerspectiveCamera | THREE.OrthographicCamera;

/** A plain frame slower than this (ms) means no real GPU: ambient occlusion and shadows stay off. The render QA page lifts it. */
export const tuning = { slowFrameMs: 60 };
/** Quiet time (ms) before a still view gets its ambient-occlusion frame. */
const SETTLE_MS = 160;

/** What the last plain frame drew, for the render QA report. */
export interface FrameStats { calls: number; triangles: number; geometries: number; textures: number; gpu: string }

/** Darkens the finished picture by the occlusion map. The picture itself keeps its antialiased edges and its
 * see-through background, which a second, high-range render of the scene would lose. */
const shade = () =>
  new THREE.ShaderMaterial({
    uniforms: { occlusion: { value: null as THREE.Texture | null } },
    vertexShader: "varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4( position, 1.0 ); }",
    // The picture is already encoded for the screen, so the factor is too.
    fragmentShader: "uniform sampler2D occlusion; varying vec2 vUv; void main() { gl_FragColor = vec4( vec3( pow( mix( 1.0, texture2D( occlusion, vUv ).r, 0.9 ), 0.4545 ) ), 1.0 ); }",
    blending: THREE.CustomBlending,
    blendSrc: THREE.ZeroFactor,
    blendDst: THREE.SrcColorFactor,
    blendSrcAlpha: THREE.ZeroFactor,
    blendDstAlpha: THREE.OneFactor,
    depthTest: false,
    depthWrite: false,
    transparent: true,
    toneMapped: false,
  });

export interface StageOptions {
  profile: ResourceProfile;
  onLost: () => void;
  onRestored: () => void;
}

export class Stage {
  readonly renderer: THREE.WebGLRenderer;
  readonly scene = new THREE.Scene();
  readonly persp = new THREE.PerspectiveCamera(FOV, 1, 0.1, 5000);
  readonly ortho = new THREE.OrthographicCamera(-1, 1, 1, -1, 0.1, 5000);
  readonly controls: OrbitControls<StageCamera>;
  /** Orthographic frustum half height before zoom. */
  orthoHalf = 50;
  readonly stats: FrameStats = { calls: 0, triangles: 0, geometries: 0, textures: 0, gpu: "" };
  private readonly key = new THREE.DirectionalLight(0xffffff, 1.7);
  private ground: THREE.Mesh<THREE.PlaneGeometry, THREE.MeshBasicMaterial> | null = null;
  private environment: THREE.WebGLRenderTarget | null = null;
  private ao: GTAOPass | null = null;
  private readonly shade = new FullScreenQuad(shade());
  private profile: ResourceProfile;
  private frame = 0;
  private settle = 0;
  private lost = false;
  /** The camera or the canvas changed since the last frame. */
  private moved = false;
  private disposed = false;
  /** There is a board to time. */
  private loaded = false;
  private probed = false;
  private fast = false;
  private readonly watcher: ResizeObserver;
  private readonly host: HTMLElement;
  private readonly options: StageOptions;

  /** Throws when the window has no WebGL. */
  constructor(host: HTMLElement, options: StageOptions) {
    this.host = host;
    this.options = options;
    this.profile = options.profile;
    // A clear canvas: the studio background is the element's own (theme-aware) CSS.
    this.renderer = new THREE.WebGLRenderer({ antialias: options.profile.antialias, alpha: true });
    const r = this.renderer;
    r.setClearColor(0x000000, 0);
    r.toneMapping = THREE.NeutralToneMapping;
    r.toneMappingExposure = 1;
    r.shadowMap.type = THREE.PCFShadowMap;
    r.shadowMap.autoUpdate = false;
    r.setPixelRatio(this.pixelRatio());
    r.domElement.style.display = "block";
    host.appendChild(r.domElement);
    // Readable from the render QA page.
    Object.assign(r.domElement, { stats3d: this.stats });
    this.scene.environmentIntensity = 0.85;
    this.light();
    // The same key from below, for the board turned over; it needs no shadows of its own.
    const under = new THREE.DirectionalLight(0xffffff, 1.5);
    under.position.set(KEY[0], -KEY[1], KEY[2]).multiplyScalar(60);
    this.key.castShadow = true;
    this.key.shadow.mapSize.set(2048, 2048);
    this.key.shadow.radius = 4;
    this.key.shadow.normalBias = 0.02;
    this.key.shadow.bias = -0.0002;
    this.scene.add(this.key, this.key.target, under);
    this.persp.position.set(0, 80, 60);
    this.controls = new OrbitControls<StageCamera>(this.persp, r.domElement);
    this.controls.enableDamping = !(typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches);
    this.controls.dampingFactor = 0.12;
    this.controls.screenSpacePanning = true;
    this.controls.maxPolarAngle = Math.PI;
    this.controls.zoomToCursor = true;
    this.controls.addEventListener("change", this.onChange);
    r.domElement.addEventListener("webglcontextlost", this.onLost);
    r.domElement.addEventListener("webglcontextrestored", this.onRestored);
    this.watcher = new ResizeObserver(this.resize);
    this.watcher.observe(host);
    this.resize();
  }

  get camera(): StageCamera {
    return this.controls.object;
  }

  private pixelRatio() {
    return Math.min(window.devicePixelRatio || 1, Math.max(this.profile.pixel_ratio_cap, 0.5));
  }

  /** Soft studio light computed in code (no image files). */
  private light() {
    this.environment?.dispose();
    const pmrem = new THREE.PMREMGenerator(this.renderer);
    const studio = studioScene();
    this.environment = pmrem.fromScene(studio, 0.03);
    disposeStudio(studio);
    pmrem.dispose();
    this.scene.environment = this.environment.texture;
  }

  /** Aims the light and the shadows at the board; call after its geometry changed. */
  fit(outline: Loop, bounds: readonly [number, number, number, number], low: number, high: number) {
    const [x0, y0, x1, y1] = bounds;
    const [cx, cz] = [(x0 + x1) / 2, -(y0 + y1) / 2];
    const r = Math.hypot(x1 - x0, y1 - y0, high - low) / 2 + 2;
    this.key.position.set(cx + KEY[0] * r, KEY[1] * r, cz + KEY[2] * r);
    this.key.target.position.set(cx, 0, cz);
    this.key.target.updateMatrixWorld();
    const cam = this.key.shadow.camera;
    cam.left = cam.bottom = -r;
    cam.right = cam.top = r;
    cam.near = 0.1;
    cam.far = r * 5;
    cam.updateProjectionMatrix();
    this.contactShadow(outline, bounds, low, r);
    this.loaded = true;
    this.refresh();
  }

  /** The board's soft shadow on the studio floor: its outline, blurred once into a small texture. */
  private contactShadow(outline: Loop, [x0, y0, x1, y1]: readonly [number, number, number, number], low: number, r: number) {
    if (this.ground) {
      this.scene.remove(this.ground);
      this.ground.geometry.dispose();
      this.ground.material.map?.dispose();
      this.ground.material.dispose();
      this.ground = null;
    }
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 512;
    const ctx = canvas.getContext("2d");
    if (!ctx || outline.length < 3) return;
    const size = 2 * r * 1.7;
    const k = canvas.width / size;
    const [cx, cy] = [(x0 + x1) / 2, (y0 + y1) / 2];
    // Drawn off-canvas so only the blurred shadow lands on it.
    ctx.shadowColor = "rgba(0, 0, 0, 0.62)";
    ctx.shadowBlur = 0.42 * r * k;
    ctx.shadowOffsetX = canvas.width * 2;
    ctx.fillStyle = "#000";
    ctx.beginPath();
    outline.forEach(([x, y], i) => {
      const [px, py] = [canvas.width / 2 + (x - cx) * k - canvas.width * 2, canvas.height / 2 - (y - cy) * k];
      if (i) ctx.lineTo(px, py);
      else ctx.moveTo(px, py);
    });
    ctx.closePath();
    ctx.fill();
    const g = new THREE.PlaneGeometry(size, size);
    g.rotateX(-Math.PI / 2);
    const m = new THREE.MeshBasicMaterial({ map: new THREE.CanvasTexture(canvas), transparent: true, depthWrite: false, toneMapped: false });
    this.ground = new THREE.Mesh(g, m);
    this.ground.position.set(cx + r * 0.05, low - Math.max(r * 0.07, 0.8), -cy);
    this.ground.renderOrder = -1;
    this.scene.add(this.ground);
  }

  /** The scene's geometry or visibility changed: redraw with fresh shadows. */
  refresh = () => {
    this.renderer.shadowMap.needsUpdate = true;
    this.render();
  };

  /** Queues one frame. */
  render = () => {
    if (this.frame || this.lost || this.disposed) return;
    this.renderer.domElement.dataset.frame = "moving";
    this.frame = requestAnimationFrame(this.draw);
  };

  private onChange = () => {
    this.moved = true;
    this.render();
  };

  private draw = () => {
    this.frame = 0;
    if (this.lost || this.disposed) return;
    // Damping: `update` moves the camera and fires "change", which queues the next frame.
    const was = this.moved;
    this.moved = false;
    this.controls.update();
    window.clearTimeout(this.settle);
    if (!was && !this.moved && this.occlusion) {
      // A still view that changed (selection, visibility): straight to the final image, no flicker.
      this.occluded();
      this.done();
      return;
    }
    this.plain();
    if (this.loaded && (this.fast || !this.probed)) this.settle = window.setTimeout(this.settled, SETTLE_MS);
    else if (this.loaded) this.done();
  };

  /** Marks the canvas once its final image is drawn; screenshots wait for `data-frame="settled"`. */
  private done() {
    if (!this.frame) this.renderer.domElement.dataset.frame = "settled";
  }

  /** Near and far planes follow the distance, which keeps mask, ink and pads, 4 µm or more apart, in order. */
  private planes() {
    const cam = this.camera;
    const d = cam.position.distanceTo(this.controls.target);
    cam.near = Math.max(d * 0.02, 0.01);
    cam.far = d * 6 + 1000;
    cam.updateProjectionMatrix();
  }

  private plain() {
    this.planes();
    this.renderer.render(this.scene, this.camera);
    const { render, memory } = this.renderer.info;
    this.stats.calls = render.calls;
    this.stats.triangles = render.triangles;
    this.stats.geometries = memory.geometries;
    this.stats.textures = memory.textures;
  }

  /**
   * Finds out how fast this GPU draws the board, once: a first frame compiles shaders and uploads
   * textures, the second is timed by waiting for a pixel.
   */
  private probe() {
    this.probed = true;
    const gl = this.renderer.getContext();
    const info = gl.getExtension("WEBGL_debug_renderer_info");
    this.stats.gpu = String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
    this.plain();
    this.finish();
    const t = performance.now();
    this.plain();
    this.finish();
    this.fast = performance.now() - t < tuning.slowFrameMs;
    this.shadows();
  }

  /** Shadows on or off for this GPU and profile; lit materials are compiled again when that changes. */
  private shadows() {
    const on = this.fast && this.profile.tier !== "low_resource";
    if (this.renderer.shadowMap.enabled === on) return;
    this.renderer.shadowMap.enabled = on;
    this.scene.traverse((o) => {
      const m = (o as THREE.Mesh).material as THREE.Material | THREE.Material[] | undefined;
      for (const x of Array.isArray(m) ? m : m ? [m] : []) x.needsUpdate = true;
    });
    this.refresh();
  }

  private finish() {
    const gl = this.renderer.getContext();
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
  }

  private settled = () => {
    if (this.lost || this.disposed || this.frame) return;
    if (!this.probed) this.probe();
    // Turning shadows on queued a frame, which comes back here once it settles.
    if (this.frame) return;
    if (this.occlusion) this.occluded();
    this.done();
  };

  /** Ambient occlusion is known to be affordable here. */
  private get occlusion() {
    return this.probed && this.fast && this.profile.tier !== "low_resource";
  }

  /** One frame with ambient occlusion; a GPU that cannot do it keeps the plain image. */
  private occluded() {
    const r = this.renderer;
    this.plain();
    try {
      // The pass is compiled for one kind of camera, so a projection switch rebuilds it.
      if (this.ao?.camera !== this.camera) this.compose();
      const ao = this.ao;
      if (!ao) return;
      // With its output off, the pass only fills its own targets.
      ao.render(r, ao.pdRenderTarget, ao.pdRenderTarget, 0, false);
      r.setRenderTarget(null);
      (this.shade.material as THREE.ShaderMaterial).uniforms.occlusion.value = ao.gtaoMap;
      r.autoClear = false;
      this.shade.render(r);
    } catch {
      this.fast = false;
      this.dropOcclusion();
      r.setRenderTarget(null);
      r.autoClear = true;
      this.plain();
    } finally {
      r.autoClear = true;
    }
  }

  private compose() {
    this.dropOcclusion();
    const ratio = this.renderer.getPixelRatio();
    const ao = new GTAOPass(this.scene, this.camera, Math.max(Math.round(this.host.clientWidth * ratio), 1), Math.max(Math.round(this.host.clientHeight * ratio), 1));
    ao.output = GTAOPass.OUTPUT.Off;
    ao.updateGtaoMaterial({ radius: 0.9, distanceExponent: 1.4, thickness: 1, scale: 1.1, samples: 16 });
    ao.updatePdMaterial({ radius: 5, samples: 16 });
    this.ao = ao;
  }

  private dropOcclusion() {
    this.ao?.dispose();
    this.ao = null;
  }

  resize = () => {
    const w = Math.max(this.host.clientWidth, 1);
    const h = Math.max(this.host.clientHeight, 1);
    this.renderer.setSize(w, h, false);
    this.renderer.domElement.style.width = `${w}px`;
    this.renderer.domElement.style.height = `${h}px`;
    this.dropOcclusion();
    this.moved = true;
    this.persp.aspect = w / h;
    this.persp.updateProjectionMatrix();
    const half = this.orthoHalf;
    this.ortho.left = -half * (w / h);
    this.ortho.right = half * (w / h);
    this.ortho.top = half;
    this.ortho.bottom = -half;
    this.ortho.updateProjectionMatrix();
    this.render();
  };

  setProfile(p: ResourceProfile) {
    this.profile = p;
    this.renderer.setPixelRatio(this.pixelRatio());
    this.shadows();
    this.resize();
  }

  /** The current view as a PNG on the studio background. */
  async snapshot(): Promise<Uint8Array> {
    // Drawing and copying in one task: the drawing buffer is not preserved afterwards.
    if (this.occlusion) this.occluded();
    else this.plain();
    const src = this.renderer.domElement;
    const out = document.createElement("canvas");
    out.width = src.width;
    out.height = src.height;
    const ctx = out.getContext("2d");
    if (!ctx) throw new Error("this window cannot make images");
    const g = ctx.createRadialGradient(out.width / 2, out.height * 0.42, 0, out.width / 2, out.height * 0.42, Math.hypot(out.width, out.height) * 0.6);
    g.addColorStop(0, documentColour("--stage-centre"));
    g.addColorStop(1, documentColour("--stage-edge"));
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, out.width, out.height);
    ctx.drawImage(src, 0, 0);
    const blob = await new Promise<Blob | null>((done) => out.toBlob(done, "image/png"));
    if (!blob) throw new Error("the image could not be encoded");
    return new Uint8Array(await blob.arrayBuffer());
  }

  // GPU reset or resource exhaustion: allow the context to come back, then rebuild what only lived there.
  private onLost = (e: Event) => {
    e.preventDefault();
    this.lost = true;
    this.options.onLost();
  };
  private onRestored = () => {
    this.lost = false;
    this.dropOcclusion();
    this.light();
    this.options.onRestored();
    this.refresh();
  };

  dispose() {
    this.disposed = true;
    cancelAnimationFrame(this.frame);
    window.clearTimeout(this.settle);
    this.watcher.disconnect();
    this.controls.removeEventListener("change", this.onChange);
    this.controls.dispose();
    this.dropOcclusion();
    this.environment?.dispose();
    if (this.ground) {
      this.ground.geometry.dispose();
      this.ground.material.map?.dispose();
      this.ground.material.dispose();
    }
    this.key.shadow.dispose();
    (this.shade.material as THREE.ShaderMaterial).dispose();
    this.shade.dispose();
    const dom = this.renderer.domElement;
    dom.removeEventListener("webglcontextlost", this.onLost);
    dom.removeEventListener("webglcontextrestored", this.onRestored);
    this.renderer.dispose();
    // Release the GL context now instead of waiting for GC: WebViews cap live contexts.
    this.renderer.forceContextLoss();
    dom.remove();
  }
}
