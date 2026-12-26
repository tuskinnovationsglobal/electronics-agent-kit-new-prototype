// One board material with two looks, chosen per pixel by the copper coverage map (ADR-0086): solder mask
// over laminate and over copper, or, inside a mask opening, bare laminate and plated copper. The
// edge between them is found in the shader, so tracks stay sharp when magnified far past the map's
// resolution, and the height of the copper bends the light like the real 35 µm step under the mask.
import * as THREE from "three";

export interface Look {
  color: THREE.ColorRepresentation;
  rough: number;
  metal: number;
}

export interface CoverageOptions {
  /** White = copper; null when this window cannot paint (the base look is drawn). */
  map: THREE.Texture | null;
  base: Look;
  copper: Look;
  /** Gloss of the cured mask on top, 0 to 1. */
  coat: number;
  /** Height of the copper that shows through, mm; 0 = flat. */
  relief: number;
  /** Size of the board the map covers, mm. */
  extent: readonly [number, number];
}

const HEAD = `
uniform vec3 eakBase;
uniform vec3 eakCopper;
uniform vec4 eakSurface;
uniform vec2 eakExtent;
uniform float eakRelief;

// Cubic B-spline of the coverage: a smooth slope instead of the facets of plain interpolation.
float eakHeight( vec2 uv, float lod ) {
	vec2 size = vec2( textureSize( map, int( lod ) ) );
	vec2 p = uv * size - 0.5;
	vec2 f = fract( p );
	p -= f;
	vec2 g = 1.0 - f;
	vec2 w0 = g * g * g / 6.0;
	vec2 w1 = ( 4.0 - 6.0 * f * f + 3.0 * f * f * f ) / 6.0;
	vec2 w3 = f * f * f / 6.0;
	vec2 g0 = w0 + w1;
	vec2 g1 = 1.0 - g0;
	vec2 a = ( p - 0.5 + w1 / g0 ) / size;
	vec2 b = ( p + 1.5 + w3 / g1 ) / size;
	return g0.y * ( g0.x * textureLod( map, a, lod ).r + g1.x * textureLod( map, vec2( b.x, a.y ), lod ).r )
		+ g1.y * ( g0.x * textureLod( map, vec2( a.x, b.y ), lod ).r + g1.x * textureLod( map, b, lod ).r );
}
`;

const COLOUR = `
	// Texels per pixel: below 1 the map is magnified and its soft edge is sharpened to one pixel.
	vec2 eakTexels = fwidth( vMapUv ) * vec2( textureSize( map, 0 ) );
	float eakStep = max( eakTexels.x, eakTexels.y );
	float eakSoft = clamp( 0.5 * eakStep, 0.04, 0.5 );
	float eakCu = clamp( ( texture2D( map, vMapUv ).r - 0.5 ) / ( 2.0 * eakSoft ) + 0.5, 0.0, 1.0 );
	diffuseColor.rgb = mix( eakBase, eakCopper, eakCu );
`;

const RELIEF = `
	// Too far away to see a 35 um step: skip it.
	float eakNear = eakRelief * ( 1.0 - smoothstep( 1.0, 5.0, eakStep ) );
	if ( eakNear > 0.0 ) {
		float eakLod = max( 1.0, log2( max( eakStep, 1.0 ) ) );
		vec2 eakD = exp2( eakLod ) * 0.5 / vec2( textureSize( map, 0 ) );
		float eakDx = eakHeight( vMapUv + vec2( eakD.x, 0.0 ), eakLod ) - eakHeight( vMapUv - vec2( eakD.x, 0.0 ), eakLod );
		float eakDz = eakHeight( vMapUv + vec2( 0.0, eakD.y ), eakLod ) - eakHeight( vMapUv - vec2( 0.0, eakD.y ), eakLod );
		// The map lies flat on the board: u runs along world x, v along world z.
		vec2 eakSlope = eakNear * vec2( eakDx, eakDz ) / ( 2.0 * eakD * eakExtent );
		normal = normalize( normal - ( viewMatrix * vec4( eakSlope.x, 0.0, eakSlope.y, 0.0 ) ).xyz );
		nonPerturbedNormal = normal;
	}
`;

/** Swaps one line of three's own shader; a renamed line is an error, not a silently flat board. */
export function swap(source: string, line: string, by: string): string {
  if (!source.includes(line)) throw new Error(`three.js shader no longer has ${line}`);
  return source.replace(line, () => by);
}

export function coverageMaterial(o: CoverageOptions): THREE.MeshPhysicalMaterial {
  const m = new THREE.MeshPhysicalMaterial({ color: o.base.color, roughness: o.base.rough, metalness: o.base.metal, clearcoat: o.coat, clearcoatRoughness: 0.22, map: o.map });
  if (!o.map) return m;
  const uniforms = {
    eakBase: { value: new THREE.Color(o.base.color) },
    eakCopper: { value: new THREE.Color(o.copper.color) },
    eakSurface: { value: new THREE.Vector4(o.base.rough, o.base.metal, o.copper.rough, o.copper.metal) },
    eakExtent: { value: new THREE.Vector2(...o.extent) },
    eakRelief: { value: o.relief },
  };
  m.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, uniforms);
    let f = swap(shader.fragmentShader, "#include <map_pars_fragment>", `#include <map_pars_fragment>\n${HEAD}`);
    f = swap(f, "#include <map_fragment>", COLOUR);
    f = swap(f, "#include <roughnessmap_fragment>", "float roughnessFactor = mix( eakSurface.x, eakSurface.z, eakCu );");
    f = swap(f, "#include <metalnessmap_fragment>", "float metalnessFactor = mix( eakSurface.y, eakSurface.w, eakCu );");
    shader.fragmentShader = swap(f, "#include <normal_fragment_maps>", RELIEF);
  };
  return m;
}
