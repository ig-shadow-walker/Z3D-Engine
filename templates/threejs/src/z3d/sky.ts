// A sky that lights the scene, as z3d's engine has (SkyLight): colours overhead, at the horizon
// and the ground below light everything from all round (sides facing up get the sky, sides
// facing down the ground's bounce, shiny surfaces reflect it), and it can be the background.
//
//   import { setSky } from "../z3d";
//   const sky = setSky(game.scene, { sky: 0x80a3db, horizon: 0x9eb8d9, ground: 0x4a4636 });
//   sky.intensity = 1.4;   // or setSky again with new colours
//
// It's the scene's environment (three.js filters it for lighting and reflections), painted
// from the colours on the same curve as the engine's.
//
// Written by `z3d new`; `z3d skills update` keeps it in step with z3d.

import * as THREE from "three/webgpu";

export interface SkyOptions {
  /** Overhead. */
  sky?: THREE.ColorRepresentation;
  /** At the horizon (match the fog's colour to blend the two). */
  horizon?: THREE.ColorRepresentation;
  /** Below the horizon: the light bouncing off the ground. */
  ground?: THREE.ColorRepresentation;
  /** How bright its light is (1: the colours as they are; brighter fills shadows more). */
  intensity?: number;
  /** Also draw it as the background (default true). */
  show?: boolean;
}

/** The sky `setSky` made: change `intensity` here, or call `setSky` again. */
export interface Sky {
  texture: THREE.DataTexture;
  intensity: number;
}

const HEIGHT = 128;

function smoothstep(a: number, b: number, x: number): number {
  const t = Math.min(Math.max((x - a) / (b - a), 0), 1);
  return t * t * (3 - 2 * t);
}

/** The colour seen looking at height `up` (-1 straight down to 1 straight up), linear. */
export function skyColour(up: number, sky: THREE.Color, horizon: THREE.Color, ground: THREE.Color): THREE.Color {
  if (up >= 0) return horizon.clone().lerp(sky, Math.sqrt(smoothstep(0, 0.45, up)));
  return horizon.clone().lerp(ground, smoothstep(0, 0.12, -up));
}

/** Lights the scene with a sky (and shows it, unless `show` is false). */
export function setSky(scene: THREE.Scene, options: SkyOptions = {}): Sky {
  const sky = new THREE.Color(options.sky ?? new THREE.Color().setRGB(0.5, 0.64, 0.86, THREE.SRGBColorSpace));
  const horizon = new THREE.Color(options.horizon ?? new THREE.Color().setRGB(0.66, 0.76, 0.88, THREE.SRGBColorSpace));
  const ground = new THREE.Color(options.ground ?? new THREE.Color().setRGB(0.29, 0.27, 0.21, THREE.SRGBColorSpace));
  // An equirectangular strip: rows from straight down (v = 0) to straight up (v = 1).
  const data = new Uint16Array(HEIGHT * 4);
  for (let row = 0; row < HEIGHT; row++) {
    const up = Math.sin(((row + 0.5) / HEIGHT - 0.5) * Math.PI);
    const c = skyColour(up, sky, horizon, ground);
    data.set([c.r, c.g, c.b, 1].map((v) => THREE.DataUtils.toHalfFloat(v)), row * 4);
  }
  const texture = new THREE.DataTexture(data, 1, HEIGHT, THREE.RGBAFormat, THREE.HalfFloatType);
  texture.mapping = THREE.EquirectangularReflectionMapping;
  texture.colorSpace = THREE.LinearSRGBColorSpace;
  texture.magFilter = texture.minFilter = THREE.LinearFilter;
  texture.flipY = false;
  texture.needsUpdate = true;
  const previous = scene.environment;
  scene.environment = texture;
  scene.environmentIntensity = options.intensity ?? 1;
  if (options.show ?? true) scene.background = texture;
  if (previous && previous !== texture && (previous as THREE.DataTexture).isDataTexture) previous.dispose();
  const result = {
    texture,
    get intensity() {
      return scene.environmentIntensity;
    },
    set intensity(v: number) {
      scene.environmentIntensity = v;
    },
  };
  return result;
}
