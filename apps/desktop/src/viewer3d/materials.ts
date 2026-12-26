// The palette of the generated component models (ADR-0086), shared by every part of one viewer. All
// part colours and finishes are in this table; the board and the lighting do not read it.
import * as THREE from "three";

interface Finish {
  color: number;
  rough: number;
  metal?: number;
  /** Clear-coat strength (glossy ceramics, lacquered cans). */
  coat?: number;
  /** Opacity below 1: a tinted lens. */
  opacity?: number;
}

const FINISH = {
  epoxy: { color: 0x1a1b1d, rough: 0.62 },
  dimple: { color: 0x3a3c3f, rough: 0.85 },
  plastic: { color: 0x141517, rough: 0.5 },
  tin: { color: 0xc9cbcd, rough: 0.34, metal: 1 },
  solder: { color: 0xb9bcbf, rough: 0.28, metal: 1 },
  gold: { color: 0xe0b655, rough: 0.28, metal: 1 },
  steel: { color: 0xc3c6c9, rough: 0.3, metal: 1 },
  aluminium: { color: 0xd4d6d8, rough: 0.38, metal: 1 },
  alumina: { color: 0xe6e3da, rough: 0.6 },
  resistive: { color: 0x141517, rough: 0.3, coat: 0.4 },
  mlcc: { color: 0xb18a5c, rough: 0.48, coat: 0.15 },
  disc: { color: 0xc77b2c, rough: 0.45, coat: 0.3 },
  ferrite: { color: 0x36383b, rough: 0.72 },
  tantalum: { color: 0xc58f1f, rough: 0.55 },
  polarity: { color: 0x4d3207, rough: 0.6 },
  sleeve: { color: 0x1c2430, rough: 0.42, coat: 0.4 },
  stripe: { color: 0xc9ced4, rough: 0.5 },
  beige: { color: 0xd8c39a, rough: 0.5 },
  band: { color: 0xd9dadb, rough: 0.6 },
  bandRed: { color: 0xa3281f, rough: 0.6 },
  bandBrown: { color: 0x5a3218, rough: 0.6 },
  substrate: { color: 0x17301f, rough: 0.5, coat: 0.3 },
  modulePcb: { color: 0x121417, rough: 0.45, coat: 0.3 },
  antenna: { color: 0x8f7a48, rough: 0.45, metal: 0.7 },
  housing: { color: 0xe9e4d6, rough: 0.55 },
  terminal: { color: 0x2c7d46, rough: 0.5 },
  cavity: { color: 0x0a0b0c, rough: 0.9 },
  white: { color: 0xecebe6, rough: 0.5 },
  brass: { color: 0xc9a24a, rough: 0.35, metal: 1 },
  copper: { color: 0xb8653a, rough: 0.35, metal: 1 },
  silicon: { color: 0x2b2e35, rough: 0.22, coat: 0.5 },
  blue: { color: 0x1f4fa0, rough: 0.45 },
  red: { color: 0xb02a24, rough: 0.5 },
  glass: { color: 0xdfe8ea, rough: 0.08, coat: 1, opacity: 0.35 },
  tape: { color: 0xd8b13a, rough: 0.45, coat: 0.2 },
} satisfies Record<string, Finish>;

export type MaterialKey = keyof typeof FINISH | `lens:${string}`;

/** Created on demand, kept for the viewer's life (so rebuilds do not recompile shaders). */
export class PartMaterials {
  private readonly made = new Map<string, THREE.MeshStandardMaterial>();

  get(key: string): THREE.MeshStandardMaterial {
    const known = this.made.get(key);
    if (known) return known;
    const f: Finish = key.startsWith("lens:") ? { color: parseInt(key.slice(5), 16), rough: 0.18, coat: 1, opacity: 0.82 } : ((FINISH as Record<string, Finish>)[key] ?? FINISH.epoxy);
    const base = { color: f.color, roughness: f.rough, metalness: f.metal ?? 0, transparent: f.opacity !== undefined, opacity: f.opacity ?? 1 };
    const m = f.coat ? new THREE.MeshPhysicalMaterial({ ...base, clearcoat: f.coat, clearcoatRoughness: 0.2 }) : new THREE.MeshStandardMaterial(base);
    this.made.set(key, m);
    return m;
  }

  dispose() {
    this.made.forEach((m) => m.dispose());
    this.made.clear();
  }
}
