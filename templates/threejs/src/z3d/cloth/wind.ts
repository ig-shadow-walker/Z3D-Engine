// z3d's runtime for three.js games: the game's wind, and how air pushes cloth.
//
// Plain arithmetic on purpose: Z3D's engine computes the same numbers from the same
// definitions (its cloth/wind.rs), so a cloth file behaves the same in both.

import * as THREE from "three/webgpu";
import settingsText from "../../../z3d.toml?raw";
import { parseToml, type Table, type Value } from "../terrain/toml";

/** Kilograms in a cubic metre of air. */
const AIR = 1.2;
const TAU = Math.PI * 2;

/**
 * The wind, everywhere in the game: z3d.toml's `[wind]`, changed any time by the game.
 *
 *   [wind]
 *   direction = [1, 0, 0]   # where it blows to
 *   speed = 4.0             # metres a second (2 a breeze, 8 a strong wind, 20 a storm)
 *   gusts = 0.5             # 0 steady ... 1 rising and falling by its whole speed
 *   gust_seconds = 3.0      # about how long a gust lasts
 *   turbulence = 0.2        # swirls that differ from place to place, as a share of its speed
 *   drift = 0.08            # metres a second the air stirs at even with no wind
 */
export class Wind {
  /** Where it blows to. */
  readonly direction = new THREE.Vector3(1, 0, 0);
  /** Metres a second (2 a breeze, 8 a strong wind, 20 a storm). */
  speed = 0;
  /** 0 steady ... 1 rising and falling by its whole speed. */
  gusts = 0.5;
  /** About how long a gust lasts. */
  gust_seconds = 3;
  /** Swirls that differ from place to place, as a share of its speed. */
  turbulence = 0.2;
  /**
   * Metres a second the air stirs at even when no wind blows. Too little to see on cloth
   * that hangs; enough to tip a sheet balanced on its edge, so a flag with no wind droops.
   * At 0 the air is perfectly still, and such a flag stands out like a board.
   */
  drift = 0.08;

  /** Reads z3d.toml's `[wind]` table. Throws what's wrong with it. */
  static fromTable(table: Table): Wind {
    const wind = new Wind();
    const names = ["direction", "speed", "gusts", "gust_seconds", "turbulence", "drift"];
    const number = (key: string, value: Value): number => {
      if (typeof value !== "number") throw new Error(`[wind]: ${key}: a number`);
      return value;
    };
    for (const [key, value] of Object.entries(table)) {
      if (key === "direction") {
        if (!Array.isArray(value) || value.length !== 3 || value.some((v) => typeof v !== "number")) throw new Error("[wind]: direction: three numbers, such as [1, 0, 0]");
        wind.direction.set(value[0] as number, value[1] as number, value[2] as number);
      } else if (key === "speed") wind.speed = number(key, value);
      else if (key === "gusts") wind.gusts = number(key, value);
      else if (key === "gust_seconds") wind.gust_seconds = number(key, value);
      else if (key === "turbulence") wind.turbulence = number(key, value);
      else if (key === "drift") wind.drift = number(key, value);
      else throw new Error(`[wind]: unknown field \`${key}\`, expected one of ${names.map((n) => `\`${n}\``).join(", ")}`);
    }
    const problem = wind.problem();
    if (problem) throw new Error(`[wind] ${problem}`);
    return wind;
  }

  /** What's wrong with its values, or null when every one is a value the wind can have. */
  problem(): string | null {
    const d = this.direction;
    if (!(Number.isFinite(d.x) && Number.isFinite(d.y) && Number.isFinite(d.z)) || d.lengthSq() < 1.0e-6) return "direction: it needs a direction to blow to, such as [1, 0, 0]";
    if (!(this.speed >= 0 && this.speed <= 200)) return `speed = ${this.speed}: it goes from 0 to 200 metres a second`;
    if (!(this.gusts >= 0 && this.gusts <= 1)) return `gusts = ${this.gusts}: it goes from 0 to 1`;
    if (!(this.gust_seconds >= 0.1)) return `gust_seconds = ${this.gust_seconds}: at least 0.1`;
    if (!(this.turbulence >= 0 && this.turbulence <= 2)) return `turbulence = ${this.turbulence}: it goes from 0 to 2`;
    if (!(this.drift >= 0 && this.drift <= 1)) return `drift = ${this.drift}: it goes from 0 to 1 (metres a second)`;
    return null;
  }

  /** Takes every value of `other`. */
  copy(other: Wind): this {
    this.direction.copy(other.direction);
    this.speed = other.speed;
    this.gusts = other.gusts;
    this.gust_seconds = other.gust_seconds;
    this.turbulence = other.turbulence;
    this.drift = other.drift;
    return this;
  }

  /**
   * The wind's velocity at a place, `time` seconds into the game, into `out`.
   *
   * Gusts are a slow wave that travels downwind at the wind's own speed; turbulence is a
   * field of swirls drifting through the world, which `drift` keeps stirring with no wind.
   * (This exact formula is also in Z3D's engine.)
   */
  at(x: number, y: number, z: number, time: number, out: THREE.Vector3): THREE.Vector3 {
    const qx = x * 0.35 + time * 0.9;
    const qy = y * 0.35 + time * 0.7;
    const qz = z * 0.35 + time * 1.1;
    const sx = Math.sin(qy * 1.7 + qz * 1.3);
    const sy = Math.sin(qz * 1.9 + qx * 1.1);
    const sz = Math.sin(qx * 1.5 + qy * 2.3);
    if (this.speed <= 0) return out.set(sx * this.drift, sy * this.drift, sz * this.drift);
    const d = this.direction;
    const length = d.length();
    const scale = length > 0 ? 1 / length : 0;
    const dx = d.x * scale;
    const dy = d.y * scale;
    const dz = d.z * scale;
    const seconds = Math.max(this.gust_seconds, 0.1);
    const phase = time / seconds - (x * dx + y * dy + z * dz) / (Math.max(this.speed, 0.1) * seconds);
    const gust = Math.sin(TAU * phase) * 0.6 + Math.sin(TAU * phase * 2.31 + 1.7) * 0.4;
    const speed = this.speed * (1 + this.gusts * gust);
    const swirl = this.turbulence * this.speed + this.drift;
    return out.set(dx * speed + sx * swirl, dy * speed + sy * swirl, dz * speed + sz * swirl);
  }
}

function gameWind(): Wind {
  try {
    const table = parseToml(settingsText).wind;
    if (table === undefined) return new Wind();
    if (typeof table !== "object" || Array.isArray(table)) throw new Error("[wind]: a table");
    return Wind.fromTable(table);
  } catch (error) {
    console.error(`z3d.toml: ${error instanceof Error ? error.message : String(error)}.`);
    return new Wind();
  }
}

/** The game's wind: z3d.toml's `[wind]` at the start; change it any time (`wind.speed = 8`, `wind.direction.set(0, 0, 1)`). */
export const wind: Wind = gameWind();

const air = new THREE.Vector3();

/** The air's push on one triangle, as `facePush` leaves it. */
export interface FacePush {
  /** The way the air moves against the triangle, and how fast. */
  alongX: number;
  alongY: number;
  alongZ: number;
  speed: number;
  /** The way lift pushes. */
  acrossX: number;
  acrossY: number;
  acrossZ: number;
  /** Newtons, before each corner's share. */
  dragForce: number;
  liftForce: number;
}

/** A `FacePush` to fill. */
export function noPush(): FacePush {
  return { alongX: 0, alongY: 0, alongZ: 0, speed: 0, acrossX: 0, acrossY: 0, acrossZ: 0, dragForce: 0, liftForce: 0 };
}

/**
 * The air's push on a triangle with corners a, b and c (in the world) moving at `own` metres
 * a second, into `out`. False for none: a triangle with no area, or in air that doesn't move
 * against it.
 *
 * The air's velocity against the triangle (the wind there, less the triangle's own) pushes
 * it two ways. Drag pushes along the air's motion, in proportion to how squarely the
 * triangle faces it. Lift pushes across the air's motion, towards the side the triangle
 * leans to, and is strongest at 45 degrees. Both grow with the square of the speed, as in
 * real air.
 */
export function facePush(
  wind: Wind,
  time: number,
  drag: number,
  lift: number,
  ax: number,
  ay: number,
  az: number,
  bx: number,
  by: number,
  bz: number,
  cx: number,
  cy: number,
  cz: number,
  ownX: number,
  ownY: number,
  ownZ: number,
  out: FacePush,
): boolean {
  const e1x = bx - ax;
  const e1y = by - ay;
  const e1z = bz - az;
  const e2x = cx - ax;
  const e2y = cy - ay;
  const e2z = cz - az;
  const kx = e1y * e2z - e1z * e2y;
  const ky = e1z * e2x - e1x * e2z;
  const kz = e1x * e2y - e1y * e2x;
  const doubleArea = Math.sqrt(kx * kx + ky * ky + kz * kz);
  if (doubleArea < 1.0e-12) return false;
  const area = doubleArea * 0.5;
  let nx = kx / doubleArea;
  let ny = ky / doubleArea;
  let nz = kz / doubleArea;
  // The air against the triangle: the wind at its middle, less its own movement.
  wind.at((ax + bx + cx) / 3, (ay + by + cy) / 3, (az + bz + cz) / 3, time, air);
  const rx = air.x - ownX;
  const ry = air.y - ownY;
  const rz = air.z - ownZ;
  const speed = Math.sqrt(rx * rx + ry * ry + rz * rz);
  if (speed < 1.0e-4) return false;
  const lx = rx / speed;
  const ly = ry / speed;
  const lz = rz / speed;
  let facing = nx * lx + ny * ly + nz * lz;
  if (facing < 0) {
    nx = -nx;
    ny = -ny;
    nz = -nz;
    facing = -facing;
  }
  const pressure = 0.5 * AIR * area * speed * speed;
  let wx = nx - lx * facing;
  let wy = ny - ly * facing;
  let wz = nz - lz * facing;
  const across = Math.sqrt(wx * wx + wy * wy + wz * wz);
  if (across > 0) {
    wx /= across;
    wy /= across;
    wz /= across;
  } else {
    wx = wy = wz = 0;
  }
  const leaning = Math.sqrt(Math.max(1 - facing * facing, 0));
  out.alongX = lx;
  out.alongY = ly;
  out.alongZ = lz;
  out.speed = speed;
  out.acrossX = wx;
  out.acrossY = wy;
  out.acrossZ = wz;
  out.dragForce = pressure * drag * facing;
  out.liftForce = pressure * lift * facing * leaning;
  return true;
}

const pushed = noPush();

/**
 * Air pushing a cloth for one step of `dt` seconds: changes `velocities` (x, y, z after each
 * other, as `positions`; `faces` three particles each).
 *
 * Each corner of a triangle takes a third of the push on it (see `facePush`); a push never
 * takes a corner past the air's own speed (that keeps light cloth steady in strong wind).
 */
export function push(wind: Wind, time: number, dt: number, drag: number, lift: number, faces: Uint32Array, invMass: Float32Array, positions: Float32Array, velocities: Float32Array): void {
  if (drag <= 0 && lift <= 0) return;
  for (let f = 0; f < faces.length; f += 3) {
    const i0 = faces[f] * 3;
    const i1 = faces[f + 1] * 3;
    const i2 = faces[f + 2] * 3;
    const ownX = (velocities[i0] + velocities[i1] + velocities[i2]) / 3;
    const ownY = (velocities[i0 + 1] + velocities[i1 + 1] + velocities[i2 + 1]) / 3;
    const ownZ = (velocities[i0 + 2] + velocities[i1 + 2] + velocities[i2 + 2]) / 3;
    if (!facePush(wind, time, drag, lift, positions[i0], positions[i0 + 1], positions[i0 + 2], positions[i1], positions[i1 + 1], positions[i1 + 2], positions[i2], positions[i2 + 1], positions[i2 + 2], ownX, ownY, ownZ, pushed)) continue;
    for (let k = 0; k < 3; k++) {
      const particle = faces[f + k];
      const weight = invMass[particle];
      if (weight <= 0) continue;
      const change = (dt * weight) / 3;
      const along = Math.min(pushed.dragForce * change, pushed.speed * 0.9);
      const side = Math.min(pushed.liftForce * change, pushed.speed * 0.5);
      const i = particle * 3;
      velocities[i] += pushed.alongX * along + pushed.acrossX * side;
      velocities[i + 1] += pushed.alongY * along + pushed.acrossY * side;
      velocities[i + 2] += pushed.alongZ * along + pushed.acrossZ * side;
    }
  }
}

/** Metres a second under which cloth's own friction slows it. */
export const SETTLE_SPEED = 0.5;

/**
 * Cloth's own friction for one step of `dt` seconds: changes `velocities`.
 *
 * A vertex moving slowly against its wearer loses `rate` of that movement a second; the
 * loss fades to nothing as its speed nears `SETTLE_SPEED`, so cloth that swings or flaps
 * is left alone and cloth that barely moves comes to rest. (Air drag grows with the square
 * of the speed, so it does next to nothing to slow movement; a solver that holds a hanging
 * cloth up with a few passes keeps stirring it a little.)
 */
export function settle(rate: number, dt: number, wearer: THREE.Vector3, invMass: Float32Array, velocities: Float32Array): void {
  for (let p = 0; p < invMass.length; p++) {
    if (invMass[p] <= 0) continue;
    const i = p * 3;
    const ax = velocities[i] - wearer.x;
    const ay = velocities[i + 1] - wearer.y;
    const az = velocities[i + 2] - wearer.z;
    const speed = Math.sqrt(ax * ax + ay * ay + az * az);
    if (speed >= SETTLE_SPEED) continue;
    const keep = Math.max(1 - rate * dt * (1 - speed / SETTLE_SPEED), 0);
    velocities[i] = wearer.x + ax * keep;
    velocities[i + 1] = wearer.y + ay * keep;
    velocities[i + 2] = wearer.z + az * keep;
  }
}
