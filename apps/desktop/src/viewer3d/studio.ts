// The light around the board (ADR-0086): a photographer's tent with soft boxes, computed in code with no
// image files. It is what metal reflects, so it has a bright and a dark side; it is the same above and
// below the board, so the bottom side is lit as well when the board is turned over.
import * as THREE from "three";

interface SoftBox {
  /** Direction from the board: x right, y up, z towards the front. */
  at: readonly [number, number, number];
  size: readonly [number, number];
  power: number;
}
/** World direction of the key light with its shadows; the biggest soft box stands there. */
export const KEY = [-0.9, 2.1, 0.7] as const;
const BOXES: readonly SoftBox[] = [
  { at: KEY, size: [5, 3.4], power: 5 },
  // Low and wide behind the board: the sheen that pads and mask show in the isometric view.
  { at: [-0.35, 0.75, -1], size: [6, 2.2], power: 1.8 },
  // A narrow strip on the right, for a line of light on round metal.
  { at: [1.3, 0.6, 0.25], size: [1.2, 5], power: 3.2 },
];
const RADIUS = 8;

/** Brightness of the tent by height: 0 at the horizon, 1 straight up or down. */
export const tent = (height: number) => 0.3 + 0.55 * Math.min(Math.abs(height), 1) ** 1.5;

/** The scene an environment map is made from. Dispose with `disposeStudio`. */
export function studioScene(): THREE.Scene {
  const scene = new THREE.Scene();
  const dome = new THREE.SphereGeometry(RADIUS * 1.5, 32, 24);
  const p = dome.getAttribute("position");
  const shade: number[] = [];
  for (let i = 0; i < p.count; i++) shade.push(...Array<number>(3).fill(tent(p.getY(i) / (RADIUS * 1.5))));
  dome.setAttribute("color", new THREE.Float32BufferAttribute(shade, 3));
  scene.add(new THREE.Mesh(dome, new THREE.MeshBasicMaterial({ vertexColors: true, side: THREE.BackSide, toneMapped: false })));
  for (const { at, size, power } of BOXES)
    for (const side of [1, -1]) {
      const m = new THREE.Mesh(new THREE.PlaneGeometry(...size), new THREE.MeshBasicMaterial({ color: new THREE.Color().setScalar(power), side: THREE.DoubleSide, toneMapped: false }));
      m.position.set(at[0], at[1] * side, at[2]).setLength(RADIUS);
      m.lookAt(0, 0, 0);
      scene.add(m);
    }
  return scene;
}

export function disposeStudio(scene: THREE.Scene) {
  scene.traverse((o) => {
    if (!(o instanceof THREE.Mesh)) return;
    o.geometry.dispose();
    (o.material as THREE.Material).dispose();
  });
}
