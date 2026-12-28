/**
 * WHAT EVERY CLOTH SOLVER SHARES (2026-12-17): the fabric it is given, the solids it may not pass
 * through, and what it must answer to — and the solids themselves, made from the body.
 *
 * ONE SOLVER SINCE 2026-12-17: Aryan compared ours (each handle hung from the one above it, 2026-12-15)
 * with the game engines' method and chose the latter ("lets use the new engine, and remove the current
 * engine"): `cloth-xpbd.ts` is the cloth's motion now, and ours was taken out of this file.
 */

/** How a cloth behaves: the config's fabric (each 0–1), in the scene's measure. */
export type ClothFeel = {
  /** Scene units in a metre. */
  metre: number
  /** 0 stretches freely, 1 does not stretch at all. */
  stiffness: number
  /** 0 folds freely, 1 holds its shape like card. */
  bending: number
  /** 0 swings on and on, 1 settles at once. */
  damping: number
  /** 0 slides over the body, 1 grips it. */
  friction: number
  /** 1 is normal gravity; 0 floats. */
  gravity: number
  /** Metres per second squared. */
  g: number
  /** How far (scene units) any handle may swing from where it hangs at rest in the pose; 0 for no limit but the cloth's own. */
  maxDistance: number
}

/**
 * A solid's shape, in its own space (a bone's): flat sides facing `directions` (unit vectors, three
 * numbers each), each `reach` out from the origin — the shape is what is behind all of them. And the
 * ball it is all inside.
 */
export type Solid = {
  directions: Float32Array
  reach: Float32Array
  centre: [number, number, number]
  radius: number
}

export type ClothSim = {
  /** Where each handle is (scene space, three numbers each). */
  readonly at: Float32Array
  /** How each handle has turned from where the body carries it: a quaternion each (x, y, z, w). */
  readonly turn: Float32Array
  /** How many handles are simulated. */
  readonly free: number
  /** 1 for each handle an arm or a hand pressed in the last step (the arms' own, `cloth-arms.ts`). */
  readonly pressed?: Uint8Array
  /**
   * Tells the solver where each handle was FITTED against solid `solid`: `places` are the handles in
   * that solid's own space, as the garment was made (three numbers each); `scale`: the rig's units in
   * one of the solid's own. Once for each solid.
   */
  fit: (solid: number, places: Float32Array, scale: number) => void
  /**
   * Advances the cloth `dt` seconds to a new pose. `base`: where the bones carry each handle now (three
   * numbers each); `turned`: how the bones have turned each handle from the way it rests (a unit
   * quaternion each: x, y, z, w); `solids`: each solid's own-space-to-scene matrix now (sixteen numbers
   * each, column-major; a turn and one scale, as a bone's is); `ground`: how high the ground is in the
   * scene (the cloth does not hang below it), left out where there is none; `arms`: the arms' probes now
   * (`cloth-arms.ts`), left out where the cloth was made without them.
   */
  step: (dt: number, base: Float32Array, turned: Float32Array, solids: Float32Array, ground?: number, arms?: Float32Array) => void
  /** Puts the cloth on the body, hanging and still. */
  reset: (base: Float32Array, turned: Float32Array, solids: Float32Array, ground?: number, arms?: Float32Array) => void
}

/** Directions spread evenly over a sphere: the sides a solid's shape is cut with. */
export function solidDirections(count: number): Float32Array {
  const out = new Float32Array(count * 3)
  const golden = Math.PI * (3 - Math.sqrt(5))
  for (let i = 0; i < count; i += 1) {
    const y = 1 - (2 * (i + 0.5)) / count
    const r = Math.sqrt(1 - y * y)
    out[i * 3] = Math.cos(golden * i) * r
    out[i * 3 + 1] = y
    out[i * 3 + 2] = Math.sin(golden * i) * r
  }
  return out
}

/** A solid from points on its surface (three numbers each, its own space): what is behind a flat side through the furthest of them each way. */
export function solidFromPoints(points: ArrayLike<number>, directions: Float32Array, grow = 0): Solid {
  const sides = directions.length / 3
  const reach = new Float32Array(sides).fill(-Infinity)
  let cx = 0
  let cy = 0
  let cz = 0
  const count = points.length / 3
  for (let i = 0; i < count; i += 1) {
    cx += points[i * 3]
    cy += points[i * 3 + 1]
    cz += points[i * 3 + 2]
    for (let s = 0; s < sides; s += 1) {
      const value = points[i * 3] * directions[s * 3] + points[i * 3 + 1] * directions[s * 3 + 1] + points[i * 3 + 2] * directions[s * 3 + 2]
      if (value > reach[s]) reach[s] = value
    }
  }
  cx /= Math.max(1, count)
  cy /= Math.max(1, count)
  cz /= Math.max(1, count)
  let radius = 0
  for (let i = 0; i < count; i += 1) radius = Math.max(radius, Math.hypot(points[i * 3] - cx, points[i * 3 + 1] - cy, points[i * 3 + 2] - cz))
  for (let s = 0; s < sides; s += 1) reach[s] += grow
  return { directions, reach, centre: [cx, cy, cz], radius: radius + grow }
}

/**
 * A solid grown to hold more points (three numbers each, its own space): what a garment worn under the
 * cloth adds to the body. The shape stays what is behind flat sides, so it grows by whole sides.
 */
export function solidWith(solid: Solid, points: ArrayLike<number>): Solid {
  const { directions, centre } = solid
  const sides = directions.length / 3
  const reach = Float32Array.from(solid.reach)
  let radius = solid.radius
  for (let i = 0; i < points.length; i += 3) {
    for (let s = 0; s < sides; s += 1) {
      const value = points[i] * directions[s * 3] + points[i + 1] * directions[s * 3 + 1] + points[i + 2] * directions[s * 3 + 2]
      if (value > reach[s]) reach[s] = value
    }
    radius = Math.max(radius, Math.hypot(points[i] - centre[0], points[i + 1] - centre[1], points[i + 2] - centre[2]))
  }
  return { directions, reach, centre, radius }
}
