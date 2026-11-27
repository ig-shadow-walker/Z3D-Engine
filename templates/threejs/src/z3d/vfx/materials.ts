// z3d's runtime for three.js games: VFX materials in TSL (the kit's VfxShaders, rewritten for
// WebGPURenderer: they work on WebGPU and the WebGL2 fallback). Each returns the material and the
// values to drive: `time` (seconds of the effect, from the game's clock), `opacity`, `dissolve`
// (0: whole, 1: gone, burning away from the faint parts) and its colours.
// Adapted from threejs-game-skills by Majid Manzarpour (MIT licence; see the z3d-threejs-director
// skill's references/license.md).
//
// Shapes come from geometry.ts (UVs along the motion): groundVortex on createPolarRingGeometry,
// energyRibbon on createArcRibbonGeometry or a trail, energyDome on createEnergyDomeGeometry,
// softSmoke on a camera-facing quad, sdfSigil on a PlaneGeometry.
//
// Colours above 1 (the hot cores, times `hdr`) are what bloom picks up: post.ts blooms only
// what's brighter than its threshold, so lit walls stay crisp.

import * as THREE from "three/webgpu";
import {
  abs, atan, cameraFar, cameraNear, cameraPosition, clamp, cos, dot, exp, float, Fn, fract, length, max, min, mix, normalize, normalWorld,
  perspectiveDepthToViewZ, positionView, positionWorld, pow, sin, smoothstep, step, texture, uniform, uv, vec2, viewportDepthTexture,
} from "three/tsl";

const numberUniform = () => uniform(0);
const colorUniform = () => uniform(new THREE.Color());
type Num = ReturnType<typeof numberUniform>;
type Col = ReturnType<typeof colorUniform>;
type Node = THREE.Node<"float">;

/**
 * How far behind this fragment the opaque scene is, in world units (large where nothing is).
 * Fading by it softens where smoke, domes and beams meet floors and walls instead of cutting
 * through them, and lights a seam where they touch.
 */
export const sceneDepthGap = Fn(() => {
  const sceneZ = perspectiveDepthToViewZ(viewportDepthTexture(), cameraNear, cameraFar);
  return max(positionView.z.sub(sceneZ), 0);
});

/** 0 facing the camera, 1 at the silhouette's edge, sharpened by `power`. */
export function fresnel(power: number | Num): Node {
  const facing = abs(dot(normalize(normalWorld), normalize(cameraPosition.sub(positionWorld))));
  return pow(max(float(1).sub(clamp(facing, 0, 1)), 0.0001), power) as unknown as Node;
}

/** A see-through, unlit material for effects. */
function effectMaterial(additive: boolean): THREE.MeshBasicNodeMaterial {
  const material = new THREE.MeshBasicNodeMaterial({ transparent: true, depthWrite: false, side: THREE.DoubleSide });
  material.blending = additive ? THREE.AdditiveBlending : THREE.NormalBlending;
  material.alphaTest = 0.01;
  return material;
}

export interface VfxMaterial {
  material: THREE.MeshBasicNodeMaterial;
  time: Num;
  opacity: Num;
  dissolve: Num;
}

// ---------------------------------------------------------------------------------------

export interface GroundVortexOptions {
  flowTex?: THREE.Texture | null;
  colorOuter?: THREE.ColorRepresentation;
  colorMid?: THREE.ColorRepresentation;
  colorInner?: THREE.ColorRepresentation;
  colorHot?: THREE.ColorRepresentation;
  swirlTwist?: number;
  spinSpeed?: number;
  radialSpeed?: number;
  flowStrength?: number;
  noiseScaleU?: number;
  noiseScaleV?: number;
  innerFade?: number;
  outerFade?: number;
  serration?: number;
  hdrBoost?: number;
  additive?: boolean;
}

/**
 * A swirling disc on the ground: vortices, shockwave rings, warning zones, scorches. Pair with
 * createPolarRingGeometry(). With a flowmap (createFlowmapTexture) it flows without looping pops.
 */
export function groundVortex(noise: THREE.Texture, o: GroundVortexOptions = {}): VfxMaterial & { colors: [Col, Col, Col, Col] } {
  const time = uniform(0);
  const opacity = uniform(1);
  const dissolve = uniform(0);
  const colors: [Col, Col, Col, Col] = [
    uniform(new THREE.Color(o.colorOuter ?? "#064a5e")),
    uniform(new THREE.Color(o.colorMid ?? "#16c892")),
    uniform(new THREE.Color(o.colorInner ?? "#d8ea54")),
    uniform(new THREE.Color(o.colorHot ?? "#f6ffe4")),
  ];
  const [outer, midColor, inner, hot] = colors;
  const swirl = o.swirlTwist ?? 2.6;
  const spin = o.spinSpeed ?? 1.6;
  const radial = o.radialSpeed ?? 0.45;
  const flowStrength = o.flowStrength ?? 0.14;
  const scaleU = o.noiseScaleU ?? 3.0;
  const scaleV = o.noiseScaleV ?? 1.8;
  const innerFade = o.innerFade ?? 0.08;
  const outerFade = o.outerFade ?? 0.96;
  const serration = o.serration ?? 0.22;
  const hdr = o.hdrBoost ?? 1.25;

  const angle = uv().x;
  const rad = clamp(uv().y, 0, 1);
  const twist = pow(max(float(1).sub(rad), 0.0001), 1.35).mul(swirl);
  const baseUV = vec2(angle.mul(scaleU).add(twist).sub(time.mul(spin)), rad.mul(scaleV).add(time.mul(radial)));
  let n1;
  if (o.flowTex) {
    // Two flow phases half a cycle apart, crossfaded: flowing distortion that never visibly resets.
    const flowVec = texture(o.flowTex, vec2(angle.mul(2), rad.mul(1.5))).rg.mul(2).sub(1).mul(flowStrength);
    const flowTime = time.mul(0.65);
    const p0 = fract(flowTime);
    const p1 = fract(flowTime.add(0.5));
    n1 = mix(texture(noise, baseUV.add(flowVec.mul(p0))), texture(noise, baseUV.add(flowVec.mul(p1))), abs(p0.mul(2).sub(1)));
  } else {
    n1 = texture(noise, baseUV);
  }
  const warpUV = vec2(
    angle.mul(scaleU * 1.5).add(twist.mul(1.3)).sub(time.mul(spin * 1.25)).add(n1.r.sub(0.5).mul(0.24)),
    rad.mul(scaleV * 1.35).sub(time.mul(radial * 0.6)).add(n1.g.sub(0.5).mul(0.16)),
  );
  const n2 = texture(noise, warpUV);
  const rDist = rad.add(n2.g.sub(0.45).mul(serration)).add(n1.b.sub(0.4).mul(serration * 0.65));
  const radialMask = smoothstep(innerFade, innerFade + 0.14, rDist).mul(float(1).sub(smoothstep(outerFade - 0.18, outerFade, rDist)));
  const energy = clamp(n1.r.mul(0.42).add(n2.g.mul(0.36)).add(n1.b.mul(0.32)), 0, 1).mul(radialMask);
  const mask = smoothstep(dissolve, dissolve.add(0.16), energy);
  const erodeEdge = smoothstep(dissolve, dissolve.add(0.04), energy).mul(float(1).sub(smoothstep(dissolve.add(0.04), dissolve.add(0.16), energy)));
  let col = mix(outer, midColor, smoothstep(0.14, 0.48, energy));
  col = mix(col, inner, smoothstep(0.48, 0.78, energy));
  col = mix(col, hot.mul(hdr), smoothstep(0.78, 0.96, energy));
  col = col.add(hot.mul(erodeEdge).mul(hdr * 0.85));

  const material = effectMaterial(o.additive ?? false);
  material.colorNode = col;
  material.opacityNode = clamp(mask.mul(opacity), 0, 1);
  return { material, time, opacity, dissolve, colors };
}

// ---------------------------------------------------------------------------------------

export interface EnergyRibbonOptions {
  colorOuter?: THREE.ColorRepresentation;
  colorMid?: THREE.ColorRepresentation;
  colorHot?: THREE.ColorRepresentation;
  scrollSpeed?: number;
  hdrBoost?: number;
  additive?: boolean;
}

/**
 * A calligraphic energy band for slashes, weapon trails and arcs: a hot core down the middle,
 * scrolling along its length, fading at both ends. Pair with createArcRibbonGeometry() or a
 * createRibbonTrail().
 */
export function energyRibbon(noise: THREE.Texture, o: EnergyRibbonOptions = {}): VfxMaterial & { colors: [Col, Col, Col] } {
  const time = uniform(0);
  const opacity = uniform(1);
  const dissolve = uniform(0);
  const colors: [Col, Col, Col] = [
    uniform(new THREE.Color(o.colorOuter ?? "#0a5e78")),
    uniform(new THREE.Color(o.colorMid ?? "#22e4c8")),
    uniform(new THREE.Color(o.colorHot ?? "#f4ffea")),
  ];
  const [outer, midColor, hot] = colors;
  const hdr = o.hdrBoost ?? 1.45;
  const n = texture(noise, vec2(uv().x.mul(2.2).sub(time.mul(o.scrollSpeed ?? 2.4)), uv().y.mul(1.15)));
  const endFade = smoothstep(0, 0.14, uv().x).mul(float(1).sub(smoothstep(0.76, 1, uv().x)));
  const crossCenter = float(1).sub(abs(uv().y.mul(2).sub(1)));
  const coreBand = pow(max(crossCenter, 0.0001), 1.65);
  const energy = clamp(coreBand.mul(0.72).add(n.g.mul(0.35)).add(n.b.mul(0.25)).mul(endFade), 0, 1);
  const mask = smoothstep(dissolve, dissolve.add(0.18), energy);
  let col = mix(outer, midColor, smoothstep(0.18, 0.56, energy));
  col = mix(col, hot.mul(hdr), smoothstep(0.56, 0.88, energy));

  const material = effectMaterial(o.additive ?? true);
  material.colorNode = col;
  material.opacityNode = clamp(mask.mul(opacity), 0, 1);
  return { material, time, opacity, dissolve, colors };
}

// ---------------------------------------------------------------------------------------

export interface EnergyDomeOptions {
  colorBase?: THREE.ColorRepresentation;
  colorRim?: THREE.ColorRepresentation;
  colorHot?: THREE.ColorRepresentation;
  fresnelPower?: number;
  /** World units over which a glowing seam lights where the dome meets the scene (0: none). */
  contactWidth?: number;
  hdrBoost?: number;
}

/**
 * A see-through shield or forcefield: a bright rim where it turns away from the camera, moving
 * caustics, and a glowing seam where it meets the floor and anything inside. Pair with
 * createEnergyDomeGeometry().
 */
export function energyDome(noise: THREE.Texture, o: EnergyDomeOptions = {}): VfxMaterial & { colors: [Col, Col, Col] } {
  const time = uniform(0);
  const opacity = uniform(1);
  const dissolve = uniform(0);
  const colors: [Col, Col, Col] = [
    uniform(new THREE.Color(o.colorBase ?? "#0b4a68")),
    uniform(new THREE.Color(o.colorRim ?? "#24e8d4")),
    uniform(new THREE.Color(o.colorHot ?? "#f0fff8")),
  ];
  const [base, rim, hot] = colors;
  const hdr = o.hdrBoost ?? 1.5;
  const contact = o.contactWidth ?? 0.65;
  const edge = fresnel(o.fresnelPower ?? 2.4);
  const n1 = texture(noise, vec2(uv().x.mul(3).sub(time.mul(0.25)), uv().y.mul(2).add(time.mul(0.18))));
  const caustics = smoothstep(0.45, 0.92, n1.a);
  const contactRim = contact > 0 ? float(1).sub(smoothstep(0, contact, sceneDepthGap())) : float(0);
  const baseRim = float(1).sub(smoothstep(0, 0.12, uv().y)).mul(0.55);
  const seam = max(contactRim, baseRim);
  const col = mix(base, rim.mul(1.25), clamp(edge.add(caustics.mul(0.45)), 0, 1)).add(
    hot.mul(seam.mul(1.35).add(edge.mul(caustics).mul(0.65))).mul(hdr),
  );
  const alpha = float(0.18).add(edge.mul(0.68)).add(caustics.mul(0.22)).add(seam.mul(0.7));

  const material = effectMaterial(false);
  material.colorNode = col;
  material.opacityNode = clamp(alpha.mul(opacity).mul(float(1).sub(dissolve)), 0, 1);
  return { material, time, opacity, dissolve, colors };
}

// ---------------------------------------------------------------------------------------

export interface SoftSmokeOptions {
  colorShadow?: THREE.ColorRepresentation;
  colorLit?: THREE.ColorRepresentation;
  /** World units over which smoke fades where it meets the scene. */
  softRange?: number;
}

/**
 * Painterly smoke that fades where it meets floors and walls instead of cutting through them.
 * Use with createSmokePuffTexture() on camera-facing quads.
 */
export function softSmoke(smoke: THREE.Texture, o: SoftSmokeOptions = {}): VfxMaterial & { colors: [Col, Col] } {
  const time = uniform(0);
  const opacity = uniform(1);
  const dissolve = uniform(0);
  const colors: [Col, Col] = [uniform(new THREE.Color(o.colorShadow ?? "#1a2030")), uniform(new THREE.Color(o.colorLit ?? "#6b7e98"))];
  const s = texture(smoke, uv());
  const shape = smoothstep(dissolve, dissolve.add(0.24), s.a);
  const softFade = smoothstep(0, o.softRange ?? 0.85, sceneDepthGap());
  const material = effectMaterial(false);
  material.colorNode = mix(colors[0], colors[1], smoothstep(0.22, 0.78, s.r));
  material.opacityNode = clamp(shape.mul(softFade).mul(opacity), 0, 1);
  return { material, time, opacity, dissolve, colors };
}

// ---------------------------------------------------------------------------------------

/** 0 hexagon accelerator · 1 clockwork dial · 2 arcane star · 3 waveform ring · 4 void corona · 5 square cyber reticle. */
export type SigilStyle = 0 | 1 | 2 | 3 | 4 | 5;

export interface SdfSigilOptions {
  style?: SigilStyle;
  coreColor?: THREE.ColorRepresentation;
  primaryColor?: THREE.ColorRepresentation;
  secondaryColor?: THREE.ColorRepresentation;
  spinDir?: number;
}

const glowLine = (d: Node, sharp: number): Node => {
  const x = d.mul(sharp);
  return exp(x.mul(x).negate()) as unknown as Node;
};

/** A regular polygon's signed distance, `n` sides of radius `r`. */
const polygon = (p: ReturnType<typeof vec2>, r: number, n: number): Node => {
  const a = atan(p.y, p.x);
  const seg = (Math.PI * 2) / n;
  return cos(a.div(seg).add(0.5).floor().mul(seg).sub(a)).mul(length(p)).sub(r) as unknown as Node;
};

/**
 * A texture-free glowing emitter sigil or targeting reticle (six styles), turning over time.
 * Draw it on a PlaneGeometry at a socket, on the ground under a cast, or over a target.
 * `intensity` (instead of opacity) brightens and fades it.
 */
export function sdfSigil(o: SdfSigilOptions = {}): VfxMaterial & { intensity: Num; colors: [Col, Col, Col] } {
  const time = uniform(0);
  const intensity = uniform(1);
  const dissolve = uniform(0);
  const colors: [Col, Col, Col] = [
    uniform(new THREE.Color(o.coreColor ?? "#fff6dc")),
    uniform(new THREE.Color(o.primaryColor ?? "#24e8d0")),
    uniform(new THREE.Color(o.secondaryColor ?? "#6898ff")),
  ];
  const [core, primary, secondary] = colors;
  const spin = o.spinDir ?? 1;
  const p = uv().sub(0.5).mul(2);
  const r = length(p);
  const a0 = atan(p.y, p.x);
  const rot1 = time.mul(2 * spin);
  const rot2 = time.mul(-2.9 * spin);
  const p1 = vec2(p.x.mul(cos(rot1)).sub(p.y.mul(sin(rot1))), p.x.mul(sin(rot1)).add(p.y.mul(cos(rot1))));
  const p2 = vec2(p.x.mul(cos(rot2)).sub(p.y.mul(sin(rot2))), p.x.mul(sin(rot2)).add(p.y.mul(cos(rot2))));
  const band = (lo: number, hi: number, lo2: number, hi2: number) => smoothstep(lo, hi, r).mul(float(1).sub(smoothstep(lo2, hi2, r)));
  let line: Node;
  let accent: Node;
  switch (o.style ?? 0) {
    case 0:
      line = glowLine(abs(polygon(p1, 0.72, 6)), 26).mul(1.1).add(glowLine(abs(polygon(p2, 0.48, 6)), 30).mul(0.85)).add(glowLine(r.sub(0.88), 28).mul(0.7));
      accent = smoothstep(0.92, 0.99, cos(atan(p1.y, p1.x).mul(6))).mul(band(0.46, 0.52, 0.84, 0.92)).mul(1.2);
      break;
    case 1: {
      const teeth = smoothstep(0.45, 0.75, cos(atan(p1.y, p1.x).mul(12))).mul(band(0.78, 0.82, 0.9, 0.94));
      line = glowLine(r.sub(0.82), 32).add(glowLine(r.sub(0.6), 34).mul(0.85)).add(teeth.mul(0.95));
      accent = exp(abs(p2.x).mul(-38)).add(exp(abs(p2.y).mul(-38))).mul(float(1).sub(smoothstep(0.42, 0.58, r)));
      break;
    }
    case 2: {
      const flipped = vec2(p1.x.negate(), p1.y.negate());
      line = glowLine(abs(polygon(p1, 0.64, 3)), 28).add(glowLine(abs(polygon(flipped, 0.64, 3)), 28)).mul(0.95).add(glowLine(r.sub(0.86), 30).mul(0.9));
      const a2 = atan(p2.y, p2.x);
      accent = smoothstep(0.7, 0.95, sin(a2.mul(16)).mul(cos(a2.mul(5)))).mul(band(0.68, 0.74, 0.8, 0.85)).mul(1.15);
      break;
    }
    case 3: {
      const waveR = sin(a0.mul(8).add(time.mul(8 * spin))).mul(0.1).add(0.68);
      line = glowLine(r.sub(waveR), 28).mul(1.2).add(glowLine(r.sub(0.88), 30).mul(0.65));
      accent = glowLine(r.sub(0.36), 26).mul(cos(a0.mul(12).sub(time.mul(10))).mul(0.5).add(0.5));
      break;
    }
    case 4: {
      const corona = glowLine(r.sub(0.64), 18).mul(sin(a0.mul(5).add(time.mul(5))).mul(0.35).add(0.75));
      line = corona.mul(1.25).add(glowLine(r.sub(0.88), 24).mul(0.6));
      accent = glowLine(r.sub(0.52), 26).mul(1.1);
      break;
    }
    default: {
      const ap = abs(p);
      const boxOuter = max(ap.x, ap.y);
      const cornerMask = step(0.45, min(ap.x, ap.y));
      line = glowLine(boxOuter.sub(0.78), 30).mul(cornerMask.mul(0.85).add(0.35)).add(glowLine(boxOuter.sub(0.44), 32).mul(0.7));
      accent = exp(abs(p.x).mul(-42)).add(exp(abs(p.y).mul(-42))).mul(band(0.24, 0.3, 0.82, 0.88));
    }
  }
  const edgeFade = float(1).sub(smoothstep(0.92, 1, r));
  const col = primary.mul(line).mul(1.2).add(secondary.mul(accent).mul(1.3)).add(core.mul(max(line, accent)).mul(0.45));
  const material = effectMaterial(true);
  material.colorNode = col.mul(intensity);
  material.opacityNode = clamp(line.add(accent).mul(edgeFade).mul(intensity).mul(float(1).sub(dissolve)), 0, 1);
  return { material, time, opacity: intensity, intensity, dissolve, colors };
}
