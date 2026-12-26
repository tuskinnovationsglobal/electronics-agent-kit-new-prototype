// The materials a board and the parts on it have in common (ADR-0086), so pads, connector shells and IC
// leads answer the same studio light the same way. Part generators take a finish by name from `PALETTE`
// (through `materials.ts`) or turn their own `Finish` into a material with `finishMaterial`.
import * as THREE from "three";

export interface Finish {
  /** sRGB colour; for a metal, the colour of its reflections. */
  color: number;
  /** 0 = mirror, 1 = matt. */
  rough: number;
  /** 0 = plastic, ceramic, ink; 1 = bare metal. */
  metal?: number;
  /** Clear-coat strength (glossy ceramics, lacquered cans). */
  coat?: number;
  /** Opacity below 1: a tinted lens. */
  opacity?: number;
}

export const PALETTE = {
  /** Matt tin plating: IC leads, chip terminations. */
  tin: { color: 0xd3d5d7, rough: 0.32, metal: 1 },
  /** Bright reflowed solder. */
  solder: { color: 0xc4c7ca, rough: 0.2, metal: 1 },
  /** Hard gold on contacts and header pins. */
  gold: { color: 0xecc25c, rough: 0.24, metal: 1 },
  /** Nickel plating: connector shells, crystal lids. */
  nickel: { color: 0xcbc8c0, rough: 0.26, metal: 1 },
  /** Brushed stainless steel: shields, switch covers. */
  stainless: { color: 0xc6c8ca, rough: 0.3, metal: 1 },
  aluminium: { color: 0xd8dadc, rough: 0.36, metal: 1 },
  copper: { color: 0xe0986a, rough: 0.34, metal: 1 },
  brass: { color: 0xd9bb6a, rough: 0.3, metal: 1 },
  /** Black moulding compound of IC bodies. */
  epoxy: { color: 0x1a1b1d, rough: 0.58 },
  /** Black glass-filled nylon of headers and housings. */
  plastic: { color: 0x141517, rough: 0.48 },
} satisfies Record<string, Finish>;

export type PaletteKey = keyof typeof PALETTE;

/**
 * Drops fragments of faces seen exactly edge-on. Such a face is thinner than a pixel, and its depth is
 * then so uncertain that specks of a part's far side show through the board.
 */
function dropSlivers(shader: { fragmentShader: string }) {
  shader.fragmentShader = shader.fragmentShader.replace(
    "#include <clipping_planes_fragment>",
    `#include <clipping_planes_fragment>
	vec3 eakDx = dFdx( vViewPosition );
	vec3 eakDy = dFdy( vViewPosition );
	if ( abs( eakDx.z ) + abs( eakDy.z ) > 30.0 * ( length( eakDx.xy ) + length( eakDy.xy ) ) ) discard;`,
  );
}

/** A lit material for a finish. The caller owns it (`dispose`). */
export function finishMaterial(f: Finish): THREE.MeshStandardMaterial {
  const base = { color: f.color, roughness: f.rough, metalness: f.metal ?? 0, transparent: f.opacity !== undefined, opacity: f.opacity ?? 1 };
  const m = f.coat ? new THREE.MeshPhysicalMaterial({ ...base, clearcoat: f.coat, clearcoatRoughness: 0.2 }) : new THREE.MeshStandardMaterial(base);
  m.onBeforeCompile = dropSlivers;
  return m;
}
