// z3d's runtime for three.js games: the game's post-processing for effects (the kit's
// ImpactPostPass, rewritten in TSL for WebGPURenderer: WebGPU and the WebGL2 fallback).
// Adapted from threejs-game-skills by Majid Manzarpour (MIT licence; see the z3d-threejs-director
// skill's references/license.md).
//
//   const post = vfxPost(game, { bloom: { strength: 0.35, radius: 0.28, threshold: 1.0 } });
//   post.shockwave(hitPoint);            // a ring of bent light from a point in the world
//   post.flash(0.2); post.impactFrame(3); // a brief flash; a 1-3 frame graphic impact frame
//   post.heatHaze = 0.6;                 // held effects: set while they should show
//
// Order: the scene in HDR → bloom (only what's brighter than the threshold) → tone mapping →
// the optical effects in display space (shockwave, heat haze, lens bubble, black hole, chromatic
// fringe, colour wash, flash, impact frames) → vignette. Timed effects run on the game's clock
// without its speed (`time.feelDelta`), so they play through hitstops and repeat under z3d.

import * as THREE from "three/webgpu";
import {
  abs, atan, clamp, convertToTexture, cos, dot, exp, float, floor, Fn, fract, If, length, max, min, mix, pass, pow, renderOutput,
  screenUV, sin, smoothstep, step, uniform, vec2, vec3, vec4,
} from "three/tsl";
import { bloom } from "three/addons/tsl/display/BloomNode.js";
import type { Game } from "../game";

/** 0 shattered clockwork dial · 1 diagonal slash inversion · 2 eclipse corona · 3 crystal fracture · 4 RGB scan glitch. */
export type ImpactMode = 0 | 1 | 2 | 3 | 4;

export interface VfxPostOptions {
  /** Bloom on HDR values above `threshold` (1.0: only colours brighter than white). false: none. */
  bloom?: { strength?: number; radius?: number; threshold?: number } | false;
  /** Darkened corners, 0 to 1 (0.3 is subtle). */
  vignette?: number;
  /** The two colours of washes, black-hole rings and impact frames. */
  washA?: THREE.ColorRepresentation;
  washB?: THREE.ColorRepresentation;
}

const sq = (x: THREE.Node<"float">) => x.mul(x);
const hash11 = (p: THREE.Node<"float">) => {
  const a = fract(p.mul(0.1031));
  const b = a.mul(a.add(33.33));
  return fract(b.mul(b.add(b)));
};
const hash22 = (p: THREE.Node<"vec2">) => fract(sin(vec2(dot(p, vec2(127.1, 311.7)), dot(p, vec2(269.5, 183.3)))).mul(43758.5453));

/** Smooth noise around a circle: `freq` cells, seamless at the join. */
const angularNoise = (ang: THREE.Node<"float">, freq: number, seed: number) => {
  const x = ang.div(Math.PI * 2).add(0.5).mul(freq);
  const i = floor(x);
  const f = fract(x);
  const u = f.mul(f).mul(float(3).sub(f.mul(2)));
  const a = hash11(i.mod(freq).add(seed * 37));
  const b = hash11(i.add(1).mod(freq).add(seed * 37));
  return mix(a, b, u);
};

/** Distance to the nearest crack of a Voronoi pattern (the second-nearest cell less the nearest). */
const voronoiEdge = (x: THREE.Node<"vec2">) => {
  const n = floor(x);
  const f = fract(x);
  let first: THREE.Node<"float"> = float(8);
  let second: THREE.Node<"float"> = float(8);
  for (let j = -1; j <= 1; j++) {
    for (let i = -1; i <= 1; i++) {
      const g = vec2(i, j);
      const d = length(g.add(hash22(n.add(g))).sub(f));
      second = min(second, max(first, d));
      first = min(first, d);
    }
  }
  return second.sub(first);
};

const speedLines = (ang: THREE.Node<"float">, r: THREE.Node<"float">, seed: number) => {
  const base = clamp(angularNoise(ang, 160, 2 + seed).mul(0.5).add(angularNoise(ang, 320, 8 + seed).mul(0.65)), 0, 1);
  return pow(max(base, 0.0001), 3).mul(smoothstep(0.12, 0.36, r));
};

/** Controls for the game's effect post-processing (see the top of this file). */
export class VfxPost {
  readonly pipeline: THREE.RenderPipeline;
  /** Players' "less motion" setting: impact frames, chromatic fringes and strong flashes stay off. */
  reducedMotion = false;
  /** The raw values, for effects of your own. */
  readonly u = {
    time: uniform(0),
    aspect: uniform(16 / 9),
    target: uniform(new THREE.Vector2(0.5, 0.5)),
    impactFrame: uniform(0),
    impactMode: uniform(0),
    impactAngle: uniform(-0.45),
    colorWash: uniform(0),
    washA: uniform(new THREE.Color("#20e0c0")),
    washB: uniform(new THREE.Color("#f6f8b0")),
    chroma: uniform(0),
    flash: uniform(0),
    shockProgress: uniform(0),
    shockStrength: uniform(0),
    heatHaze: uniform(0),
    bubble: uniform(0),
    bubbleRadius: uniform(0.28),
    blackHole: uniform(0),
    blackHoleRadius: uniform(0.14),
    vignette: uniform(0),
  };
  private readonly timed: { left: number; length: number; apply: (t: number) => void }[] = [];
  private readonly projected = new THREE.Vector3();

  constructor(private readonly game: Game, options: VfxPostOptions = {}) {
    const u = this.u;
    if (options.washA !== undefined) u.washA.value.set(options.washA);
    if (options.washB !== undefined) u.washB.value.set(options.washB);
    u.vignette.value = options.vignette ?? 0;

    const scene = pass(game.scene, game.camera);
    const hdr = scene.getTextureNode("output");
    const b = options.bloom === false ? null : { strength: 0.35, radius: 0.28, threshold: 1.0, ...(options.bloom ?? {}) };
    const lit = b ? hdr.add(bloom(hdr, b.strength, b.radius, b.threshold)) : hdr;
    const picture = convertToTexture(renderOutput(lit));

    const optical = Fn(() => {
      const out = picture.sample(screenUV).toVar();
      const active = u.impactFrame.add(u.colorWash).add(u.chroma).add(u.flash).add(u.shockStrength).add(u.heatHaze).add(u.bubble).add(u.blackHole);
      // Only when something's on: otherwise one texture read.
      If(active.greaterThan(0.001), () => {
        const coord = screenUV.toVar();
        const toTarget = screenUV.sub(u.target);
        const toAspect = vec2(toTarget.x.mul(u.aspect), toTarget.y);
        const r = length(toAspect);
        const ang = atan(toAspect.y, toAspect.x);
        const radDir = toTarget.div(max(length(toTarget), 0.0001));

        // 1. A ring of bent light spreading from the target.
        const waveR = u.shockProgress.mul(1.15);
        const distWave = r.sub(waveR);
        const waveBand = exp(sq(distWave.div(0.065)).negate());
        const fadeWave = float(1).sub(u.shockProgress).mul(u.shockStrength);
        coord.addAssign(radDir.mul(sin(distWave.mul(42))).mul(waveBand).mul(0.024).mul(fadeWave));
        const shockFringe = waveBand.mul(fadeWave).mul(0.014);

        // 2. Heat shimmer around the target.
        const heatMask = exp(r.mul(r).mul(-5.2)).mul(u.heatHaze);
        coord.addAssign(
          vec2(sin(coord.y.mul(58).sub(u.time.mul(14)).add(coord.x.mul(16))), cos(coord.x.mul(46).sub(u.time.mul(11.5)))).mul(0.0038).mul(heatMask),
        );

        // 3. A lens bubble (shields, stasis).
        const normR = clamp(r.div(max(u.bubbleRadius, 0.001)), 0, 1);
        const lens = sin(normR.mul(Math.PI));
        const inBubble = step(r, u.bubbleRadius.mul(1.08));
        coord.subAssign(toTarget.mul(lens.mul(lens).mul(0.048).mul(u.bubble).mul(normR.mul(0.45).add(1))).mul(inBubble));

        // 4. Gravitational lensing round a dark core.
        const rs = max(u.blackHoleRadius, 0.02);
        const outside = smoothstep(rs.mul(0.72), rs.mul(1.08), r);
        const bend = rs.mul(rs).mul(1.65).mul(u.blackHole).div(max(r.mul(r).add(rs.mul(0.25)), 0.004));
        coord.subAssign(radDir.mul(min(bend, 0.22)).mul(outside));
        const photon = exp(sq(r.sub(rs.mul(1.06)).div(max(rs.mul(0.16), 0.005))).negate()).mul(u.blackHole);
        const coreMask = float(1).sub(smoothstep(rs.mul(0.68), rs.mul(0.96), r)).mul(u.blackHole);

        // The picture, with a radial colour fringe.
        const fringe = radDir.mul(u.chroma.add(shockFringe));
        const col = vec3(
          picture.sample(clamp(coord.add(fringe), 0.001, 0.999)).r,
          picture.sample(clamp(coord, 0.001, 0.999)).g,
          picture.sample(clamp(coord.sub(fringe), 0.001, 0.999)).b,
        ).toVar();
        col.mulAssign(float(1).sub(clamp(coreMask, 0, 1)));
        col.addAssign(mix(u.washA, u.washB, 0.5).mul(photon).mul(1.65));

        // 5. Colour wash and a radial flash.
        const wash = mix(u.washA, u.washB, smoothstep(0.1, 0.9, screenUV.x.add(screenUV.y.mul(0.35))));
        col.assign(mix(col, col.mul(wash).mul(1.35).add(wash.mul(0.14)), clamp(u.colorWash, 0, 0.85)));
        col.addAssign(mix(u.washB, vec3(1), 0.6).mul(exp(r.mul(r).mul(-2.2)).mul(u.flash)).mul(0.85));

        // 6. Graphic impact frames (one to three frames on the peak).
        If(u.impactFrame.greaterThan(0.001), () => {
          const lum = dot(col, vec3(0.299, 0.587, 0.114));
          const impact = vec3(col).toVar();
          If(u.impactMode.lessThan(0.5), () => {
            const dial = exp(sq(r.sub(0.34).mul(42)).negate()).add(exp(sq(r.sub(0.44).mul(34)).negate()));
            const ticks = smoothstep(0.94, 0.99, cos(ang.mul(12))).mul(smoothstep(0.32, 0.36, r)).mul(float(1).sub(smoothstep(0.42, 0.46, r)));
            const ink = step(0.38, float(1).sub(lum));
            impact.assign(mix(vec3(0.03, 0.04, 0.06), u.washB, ink).add(u.washA.mul(dial.add(ticks).add(speedLines(ang, r, 0).mul(0.9)))));
          })
            .ElseIf(u.impactMode.lessThan(1.5), () => {
              const ca = cos(u.impactAngle);
              const sa = sin(u.impactAngle);
              const rotY = toAspect.x.mul(sa).add(toAspect.y.mul(ca));
              const cut = exp(abs(rotY).mul(-55));
              const side = step(0, rotY);
              const hi = mix(vec3(0.04, 0.01, 0.02), u.washA, step(0.32, lum));
              impact.assign(mix(hi, vec3(1).sub(hi), side.mul(0.78)).add(vec3(1).mul(cut).mul(1.8)).add(u.washB.mul(speedLines(ang, r, 1)).mul(0.8)));
            })
            .ElseIf(u.impactMode.lessThan(2.5), () => {
              const sun = float(1).sub(smoothstep(0.18, 0.21, r));
              const lines = speedLines(ang, r, 2);
              const corona = exp(sq(r.sub(0.22).mul(18)).negate()).mul(lines.mul(2.2).add(1.2));
              impact.assign(mix(vec3(0.02, 0.015, 0.03), u.washA.mul(1.4), corona.add(lines.mul(0.7))).mul(float(1).sub(sun)));
            })
            .ElseIf(u.impactMode.lessThan(3.5), () => {
              const crack = float(1).sub(smoothstep(0.01, 0.06, voronoiEdge(toAspect.mul(6.5))));
              impact.assign(
                mix(vec3(0.03, 0.07, 0.14), u.washA, step(0.42, lum)).add(mix(u.washB, vec3(1), 0.7).mul(crack.mul(1.5).add(speedLines(ang, r, 3).mul(0.65)))),
              );
            })
            .Else(() => {
              const scan = step(0.5, fract(screenUV.y.mul(90).add(u.time.mul(20))));
              const inverted = vec3(1).sub(col);
              impact.assign(mix(inverted.mul(u.washA).mul(1.5), vec3(0.02, 0.03, 0.08), scan.mul(0.55)).add(u.washB.mul(speedLines(ang, r, 4)).mul(1.15)));
            });
          col.assign(mix(col, impact, clamp(u.impactFrame, 0, 1)));
        });
        out.assign(vec4(col, 1));
      });
      // Vignette.
      const d = length(screenUV.sub(0.5));
      out.assign(vec4(out.rgb.mul(mix(float(1), smoothstep(0.78, 0.33, d), u.vignette)), 1));
      return out;
    });

    this.pipeline = new THREE.RenderPipeline(game.renderer);
    this.pipeline.outputColorTransform = false;
    this.pipeline.outputNode = optical();
    game.pipeline = this.pipeline;
    game.each((time) => this.update(time.feelDelta, time.feelElapsed));
  }

  private update(seconds: number, elapsed: number): void {
    this.u.time.value = elapsed;
    this.u.aspect.value = this.game.camera.aspect;
    for (let i = this.timed.length - 1; i >= 0; i--) {
      const effect = this.timed[i];
      effect.left -= seconds;
      // Ends exactly at its length (steps of 1/60 s add up to a hair under it).
      const done = effect.left <= 1e-6;
      effect.apply(done ? 1 : Math.min(1, 1 - effect.left / effect.length));
      if (done) this.timed.splice(i, 1);
    }
  }

  private run(length: number, apply: (t: number) => void): void {
    apply(0);
    this.timed.push({ left: length, length, apply });
  }

  /** Points the effects at a place in the world (false when it's behind the camera). */
  aim(at: THREE.Vector3): boolean {
    this.projected.copy(at).project(this.game.camera);
    if (this.projected.z > 1) return false;
    this.u.target.value.set(this.projected.x * 0.5 + 0.5, 1 - (this.projected.y * 0.5 + 0.5));
    return true;
  }

  /** A ring of bent light spreading from `at` over `seconds` (0.5 to 0.8), with a colour fringe. */
  shockwave(at: THREE.Vector3, strength = 1, seconds = 0.6): void {
    if (!this.aim(at)) return;
    this.run(seconds, (t) => {
      this.u.shockProgress.value = t >= 1 ? 0 : t;
      this.u.shockStrength.value = t >= 1 ? 0 : strength;
    });
  }

  /** A flash from the target, fading over `seconds`. Keep it low (0.1 to 0.3) and short. */
  flash(strength = 0.2, seconds = 0.15): void {
    const peak = this.reducedMotion ? Math.min(strength, 0.08) : strength;
    this.run(seconds, (t) => (this.u.flash.value = peak * (1 - t)));
  }

  /** A graphic impact frame for `seconds` (one to three frames: 0.016 to 0.05). Off with less motion. */
  impactFrame(mode: ImpactMode, seconds = 0.035, angle = -0.45): void {
    if (this.reducedMotion) return;
    this.u.impactMode.value = mode;
    this.u.impactAngle.value = angle;
    this.run(seconds, (t) => (this.u.impactFrame.value = t >= 1 ? 0 : 1));
  }

  /** A colour fringe, fading over `seconds`. Off with less motion. */
  chroma(strength = 0.006, seconds = 0.25): void {
    if (this.reducedMotion) return;
    this.run(seconds, (t) => (this.u.chroma.value = strength * (1 - t) * (1 - t)));
  }

  /** The screen tinted toward the wash colours, fading over `seconds`. */
  colorWash(strength = 0.4, seconds = 0.4): void {
    this.run(seconds, (t) => (this.u.colorWash.value = strength * (1 - t)));
  }

  /** Held effects, at the target: set while they should show, 0 to stop. */
  set heatHaze(amount: number) {
    this.u.heatHaze.value = amount;
  }
  set bubble(amount: number) {
    this.u.bubble.value = amount;
  }
  set blackHole(mass: number) {
    this.u.blackHole.value = mass;
  }

  /** Everything off (a restart). */
  reset(): void {
    this.timed.length = 0;
    for (const key of ["impactFrame", "colorWash", "chroma", "flash", "shockProgress", "shockStrength", "heatHaze", "bubble", "blackHole"] as const) {
      this.u[key].value = 0;
    }
  }
}

/** The game's effect post-processing: see `VfxPost`. Sets `game.pipeline`. */
export function vfxPost(game: Game, options: VfxPostOptions = {}): VfxPost {
  return new VfxPost(game, options);
}
