// The pulse pack (three.js): things that breathe, swelling and shrinking, and a ring burst.
// z3d copies this folder into the game as src/packs/pulse/ (`z3d pack add pulse`).
import * as THREE from "three/webgpu";
import { component, type Game } from "../../z3d";

export interface PulseOptions {
  /** Pulses per second. */
  speed?: number;
  /** How far it swells: 0.15 is 15% bigger at the top of each pulse. */
  amount?: number;
}

/**
 * Makes `object` pulse around its current size, on the game's clock (so pictures and
 * playtests repeat). Its state is the object's `Pulse` for z3d's tools: `z3d query Pulse`.
 */
export function pulse(game: Game, object: THREE.Object3D, options: PulseOptions = {}) {
  const state = component(object, "Pulse", { speed: options.speed ?? 1, amount: options.amount ?? 0.15, phase: 0 });
  const base = object.scale.clone();
  game.each((time) => {
    state.phase += time.delta;
    const wave = 0.5 - 0.5 * Math.cos(state.phase * state.speed * Math.PI * 2);
    object.scale.copy(base).multiplyScalar(1 + state.amount * wave);
  });
  return state;
}

/** The pack's ring texture (public/packs/pulse/ring.png). */
export function ringTexture(): THREE.Texture {
  const texture = new THREE.TextureLoader().load(`${import.meta.env.BASE_URL}packs/pulse/ring.png`);
  texture.colorSpace = THREE.SRGBColorSpace;
  return texture;
}

/**
 * A ring burst at `at`: `count` glowing rings that grow and fade over `life` seconds, then
 * leave the scene. Runs on the game's clock.
 */
export function ringBurst(game: Game, at: THREE.Vector3, texture: THREE.Texture, count = 5, life = 0.8) {
  const rings: { sprite: THREE.Sprite; delay: number }[] = [];
  for (let i = 0; i < count; i++) {
    const material = new THREE.SpriteMaterial({ map: texture, color: new THREE.Color(0x7fe8ff).multiplyScalar(2.5), blending: THREE.AdditiveBlending, depthWrite: false, transparent: true });
    const sprite = new THREE.Sprite(material);
    sprite.position.copy(at);
    game.scene.add(sprite);
    rings.push({ sprite, delay: (i / count) * life * 0.5 });
  }
  let age = 0;
  let done = false;
  game.each((time) => {
    if (done) return;
    age += time.delta;
    for (const ring of rings) {
      const t = Math.min(1, Math.max(0, (age - ring.delay) / (life * 0.6)));
      ring.sprite.scale.setScalar(0.2 + 2.4 * t);
      (ring.sprite.material as THREE.SpriteMaterial).opacity = t > 0 ? 1 - t : 0;
    }
    if (age >= life) {
      done = true;
      for (const ring of rings) {
        game.scene.remove(ring.sprite);
        ring.sprite.material.dispose();
      }
    }
  });
}
