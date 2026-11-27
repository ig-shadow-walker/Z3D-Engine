// z3d's runtime for three.js games: game feel. Trauma camera shake (hits add trauma, the
// camera shakes by its square and settles by itself), on the game's clock without its speed,
// so it keeps moving through a hitstop (the clock's `hitstop()`) and repeats under z3d's
// paused clock.

import * as THREE from "three/webgpu";

export class Shake {
  // How shaken the camera is now, from 0 (still) to 1.
  trauma = 0;
  // Trauma lost a second (1.5: a full shake settles in about 2/3 of a second).
  recovery = 1.5;
  // The furthest it moves at full trauma, in world units (about 0.2 to 0.5).
  distance = 0.25;
  // The most it turns round its view at full trauma, in radians (0.05 is about 3°).
  roll = 0.05;
  // Wobbles a second.
  speed = 18;
  // How much of it to show, 0 to 1: the players' "less motion" setting (0: none).
  strength = 1;

  // Adds trauma (up to 1): about 0.2 for a small hit, 0.5 for a big one, 0.8 for an explosion.
  add(trauma: number): void {
    this.trauma = Math.min(1, this.trauma + Math.max(0, trauma));
  }

  // How far it's moved (across, up) and turned (radians) at `time` seconds.
  offset(time: number): { x: number; y: number; turn: number } {
    const amount = Math.min(Math.max(this.trauma, 0), 1) ** 2 * Math.min(Math.max(this.strength, 0), 1);
    if (amount === 0) return { x: 0, y: 0, turn: 0 };
    const t = time * this.speed;
    return { x: wobble(t, 0) * this.distance * amount, y: wobble(t, 17) * this.distance * amount, turn: wobble(t, 41) * this.roll * amount };
  }

  // Settles by `seconds` of the clock without its speed.
  settle(seconds: number): void {
    this.trauma = Math.max(0, this.trauma - this.recovery * seconds);
  }
}

// A smooth, repeatable wobble from -1 to 1.
function wobble(t: number, seed: number): number {
  const v = Math.sin(t + seed) * 0.5 + Math.sin(t * 2.31 + seed * 1.7) * 0.3 + Math.sin(t * 4.73 + seed * 2.9) * 0.2;
  return Math.min(1, Math.max(-1, v));
}

// Puts the shake on the camera just for drawing, and takes it off after, so the game's code
// always sees (and moves) the camera where it really is.
export class ShakeOn {
  private readonly offset = new THREE.Vector3();
  private readonly turn = new THREE.Quaternion();
  private readonly axis = new THREE.Vector3(0, 0, 1);
  // Where the camera really is, put back exactly after drawing (adding and removing the shake
  // would leave floating-point dust, and runs that draw different numbers of frames would differ).
  private readonly position = new THREE.Vector3();
  private readonly rotation = new THREE.Quaternion();

  apply(camera: THREE.Camera, shake: Shake, time: number): void {
    this.position.copy(camera.position);
    this.rotation.copy(camera.quaternion);
    const o = shake.offset(time);
    if (o.x === 0 && o.y === 0 && o.turn === 0) return;
    this.offset.set(o.x, o.y, 0).applyQuaternion(camera.quaternion);
    this.turn.setFromAxisAngle(this.axis, o.turn);
    camera.position.add(this.offset);
    camera.quaternion.multiply(this.turn);
    camera.updateMatrixWorld();
  }

  remove(camera: THREE.Camera): void {
    camera.position.copy(this.position);
    camera.quaternion.copy(this.rotation);
    camera.updateMatrixWorld();
  }
}
