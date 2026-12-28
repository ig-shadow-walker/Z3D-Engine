import { PROBE } from './cloth-arms'
import { freedomPull } from './cloth-freedom'
import type { ClothRig } from './cloth-rig'
import type { ClothFeel, ClothSim, Solid } from './cloth-sim'
import { PLANE, seekSkin, skinUnder, TIES, type ClothTies } from './cloth-skin'

/**
 * THE CLOTH ENGINE (Aryan, 2026-12-17) — the method game engines use for cloth (Unreal's Chaos Cloth,
 * Unity's Magica Cloth, NVIDIA's NvCloth): EXTENDED POSITION-BASED DYNAMICS on a garment's handles
 * (`cloth-rig.ts`), behind the `ClothSim` shape (`cloth-sim.ts`). Built the same day as a second engine
 * to compare with our own handle solver; Aryan kept this one ("lets use the new engine, and remove the
 * current engine") and the other was taken out.
 *
 * WHY: the handle solver hangs each handle from its parent, link by link, and pushes it out of the legs
 * as a last word. On the witch's coat a leg shoving one handle drew a cone of cloth after it, and the
 * hem was kicked rather than slid off. Here every handle is a small mass that falls, swings and is held
 * by the cloth around it, all at once, several small steps a frame:
 *
 *  - STRETCH: each pair of neighbours keeps its length (it may come closer: cloth buckles, it does not squash).
 *  - BEND: each pair two apart keeps its length both ways, softly — how card-like the fabric is.
 *  - TETHER: no handle further from the handle that holds it than the cloth between is long (long-range
 *    attachment) — the cloth cannot stretch away under its own weight however many steps it takes.
 *  - ANCHOR: no handle further from where the body's bones would carry it than a reach that grows with
 *    how far down the cloth it is: none at the waist, a hand's span at the hem (Unreal's "max distance").
 *    Now that the garment's own weights are right (Redo weights, 2026-12-17), where the bones carry it is
 *    a good shape to stay near: the cloth swings about it and can never fly off into a spike. A painted
 *    freedom (`cloth-freedom.ts`) takes each handle's reach down to that share of it, and draws it back
 *    towards the body the less free it is (Unreal's "animation drive").
 *  - SOLIDS LAST: no handle inside a limb or the trunk — the same solids, fitted the same way (a handle
 *    the garment was MADE inside a solid may stay as deep as it was made), with a little friction.
 *  - THE REAL SKIN after them (2026-12-27, `cloth-skin.ts`): each handle knows which skin it lies over on
 *    each of the two limbs nearest it, and stays on the outside of it — the skin as it is bent now, a shirt
 *    or a boot as much as a leg; and inside of what lies over the garment.
 *
 * Motion is damped against the body's own (a coat on a body walking forward is not dragged back by its
 * damping) and a little by the air. Small steps (1/240 s) rather than many passes: the steadier of the
 * two for the same work (Macklin et al., "Small Steps in Physics Simulation", 2019).
 *
 * PORTABLE like the other: flat arrays of plain numbers and no allocation while it runs.
 */

/** Seconds a step, and the most steps a frame (a slower frame is simulated as this many). */
const STEP = 1 / 240
const STEPS_MOST = 8
/** A frame longer than this (a stalled tab) is simulated as this long. */
const LONGEST_FRAME = 0.1
/** Stretch and bend compliance (XPBD α) at stiffness / bending 0 and 1. */
const STRETCH_SOFT = 4e-6
const STRETCH_STIFF = 0
const BEND_SOFT = 4e-4
const BEND_STIFF = 2e-6
/** How much shorter than it was made a neighbour pair may come before it pushes back: cloth buckles. */
const BUCKLE = 0.8
/** A tether may be this much longer than the cloth between. */
const TETHER = 1
/** The reach from where the bones carry a handle, per length of cloth between it and where it is held. */
const FREE = 0.9
/** Damping of motion against the body's, per second, at damping 0 and 1; and the air's, of all motion. */
const DRAG_LEAST = 0.6
const DRAG_MOST = 9
const AIR = 0.15
/** How far outside a solid cloth stays (metres), and how much of its sliding a touch takes at friction 1. */
const CLEAR = 0.012
const GRIP = 0.6
/**
 * Cloth further out of the body than an arm by this much (metres) is not what lies over it: with a hand on a
 * crossed knee, "out" there points at the other hip, and the robe behind it was pulled through the body.
 */
const ARM_BEYOND = 0.15
/** The most an arm moves cloth in one small step (metres): cloth it takes hold of comes under it over a frame or two, never in a jump. */
const ARM_PUSH = 0.01
/**
 * A hand may press cloth this far (metres) into a solid. A solid is a convex hull, fuller than the body in
 * its hollows: a hand lying in one was outside the skin and inside the hull, and the cloth stood off over it.
 */
const ARM_GIVE = 0.02
/**
 * How far off the real skin cloth stays (metres), less where it was made nearer: no less than the second.
 * Closer than off a solid: the skin has no hollows a hull would bridge.
 */
const SKIN_CLEAR = 0.008
const SKIN_LEAST = 0.002
/** The most the skin moves cloth that is under it in one small step (metres). */
const SKIN_PUSH = 0.02
/** Skin whose nearest place is this many spacings aside of a handle is under it all the same; from there to the second, less and less. */
const SKIN_ASIDE = 1.5
const SKIN_BESIDE = 4
/** The same for what lies over the garment: cloth beside a belt stands out past it, as it should. */
const OVER_ASIDE = 0.8
const OVER_BESIDE = 2
/** A frame in which the body jumps further than this (metres) starts the cloth again: a cut, not motion. */
const JUMP = 0.75
/**
 * How far into a solid (metres) a handle may be that some skin is known under: the skin says where it lies,
 * and the solid, which is rounder than the limb, only what has gone right into it. Without that much between
 * them the two pushed by turns, and slow cloth trembled.
 */
const SOLID_SPARE = 0.008
/** Passes finding each handle's turn from its neighbours. */
const TURN_PASSES = 3

export function createXpbdSim(
  rig: ClothRig,
  feel: ClothFeel,
  shapes: ReadonlyArray<Solid>,
  unit: number,
  /** Each handle's painted freedom, 0–1 (`cloth-freedom.ts`): that share of its reach. Null: all of it. */
  freedom: Float32Array | null = null,
  /** The arms (`cloth-arms.ts`): the handles they stay outside of, and the solids that are theirs, which those handles then leave alone. */
  arms: { under: Uint8Array; solids: Uint8Array; count: number } | null = null,
  /**
   * The surfaces the cloth stays on the outside of (`cloth-skin.ts`), the one with the last word last, posed
   * before each `step` and `reset`; and which solids they stand for, that handles tied to them are let into a little (`SOLID_SPARE`).
   */
  surfaces: {
    ties: ReadonlyArray<ClothTies>
    solids: Uint8Array
  } | null = null,
): ClothSim {
  const count = rig.count
  const metre = feel.metre
  const at = new Float32Array(count * 3)
  const turn = new Float32Array(count * 4)
  for (let n = 0; n < count; n += 1) turn[n * 4 + 3] = 1
  const prev = new Float32Array(count * 3)
  const speed = new Float32Array(count * 3)
  const baseBefore = new Float32Array(count * 3)
  const baseNow = new Float32Array(count * 3)
  const baseStepBefore = new Float32Array(count * 3)
  const touched = new Uint8Array(count)
  const pressed = new Uint8Array(count)
  /** How far each handle went this step: the solids it may have gone clean past are no further than that. */
  const moved = new Float32Array(count)
  let started = false

  const held = rig.held
  let free = 0
  for (let n = 0; n < count; n += 1) if (!held[n]) free += 1

  /* THE NET: neighbours (stretch), pairs two apart (bend), and each handle's neighbours for its turn. */
  const restOf = (a: number, b: number) =>
    Math.sqrt(
      (rig.rest[a * 3] - rig.rest[b * 3]) ** 2 + (rig.rest[a * 3 + 1] - rig.rest[b * 3 + 1]) ** 2 + (rig.rest[a * 3 + 2] - rig.rest[b * 3 + 2]) ** 2,
    )
  const edgeCount = rig.edges.length / 2
  const edgeRest = new Float32Array(edgeCount)
  const linked: Array<Array<number>> = Array.from({ length: count }, () => [])
  for (let e = 0; e < edgeCount; e += 1) {
    const a = rig.edges[e * 2]
    const b = rig.edges[e * 2 + 1]
    edgeRest[e] = restOf(a, b)
    linked[a].push(b)
    linked[b].push(a)
  }
  const near = new Set<number>()
  for (let e = 0; e < edgeCount; e += 1)
    near.add(Math.min(rig.edges[e * 2], rig.edges[e * 2 + 1]) * count + Math.max(rig.edges[e * 2], rig.edges[e * 2 + 1]))
  const bendPairs: Array<number> = []
  const seen = new Set<number>()
  for (let b = 0; b < count; b += 1) {
    const around = linked[b]
    for (let i = 0; i < around.length; i += 1) {
      for (let j = i + 1; j < around.length; j += 1) {
        const a = Math.min(around[i], around[j])
        const c = Math.max(around[i], around[j])
        const key = a * count + c
        if (near.has(key) || seen.has(key)) continue
        seen.add(key)
        bendPairs.push(a, c)
      }
    }
  }
  const bends = Uint32Array.from(bendPairs)
  const bendRest = new Float32Array(bends.length / 2)
  for (let k = 0; k < bendRest.length; k += 1) bendRest[k] = restOf(bends[k * 2], bends[k * 2 + 1])
  const neighbourStart = new Uint32Array(count + 1)
  for (let n = 0; n < count; n += 1) neighbourStart[n + 1] = neighbourStart[n] + linked[n].length
  const neighbourList = Uint32Array.from(linked.flat())

  const stretchAlpha = STRETCH_SOFT + (STRETCH_STIFF - STRETCH_SOFT) * clamp01(feel.stiffness)
  const bendAlpha = BEND_SOFT + (BEND_STIFF - BEND_SOFT) * clamp01(feel.bending)
  const drag = DRAG_LEAST + (DRAG_MOST - DRAG_LEAST) * clamp01(feel.damping)
  const grip = GRIP * clamp01(feel.friction)
  const fall = feel.g * feel.gravity * metre

  /* THE SOLIDS: where each handle was made against each, in the solid's own space (`fit`). */
  const solidCount = shapes.length
  /*
   * WHERE THE SOLIDS WERE LAST FRAME, and where they are in each small step (2026-12-17, witch #1132).
   * The bones' carry of the cloth slid from last frame to this one over the steps, but the solids were
   * put where they are at the end of the frame for all of them: a calf swinging 3 cm a frame shoved the
   * hem those 3 cm in the first step, and the cloth fell back over the rest — a shiver at the frame
   * rate, worst at the hem by the boots. They slide now, as the bones do.
   */
  const solidsBefore = new Float32Array(solidCount * 16)
  const solidsStep = new Float32Array(solidCount * 16)
  const solidsStepBefore = new Float32Array(solidCount * 16)
  const madeOutside = new Float32Array(solidCount * count).fill(Infinity)
  const solidScene = new Float32Array(solidCount * 4)

  /** Rig units to scene units now: the net's own lengths are scaled by it (a garment scaled with the gizmo). */
  let scale = unit

  const outsideOf = (solid: Solid, x: number, y: number, z: number, side: Int32Array) => {
    const { directions, reach } = solid
    let most = -Infinity
    let which = 0
    for (let s = 0; s < reach.length; s += 1) {
      const value = x * directions[s * 3] + y * directions[s * 3 + 1] + z * directions[s * 3 + 2] - reach[s]
      if (value > most) {
        most = value
        which = s
      }
    }
    side[0] = which
    return most
  }
  const side = new Int32Array(1)

  /**
   * The face by which the path from a to b (the solid's own space) came into it, standing `least` off it;
   * -1 when it did not, or started inside. A path that ends outside counts only if it went right through —
   * out by a face turned away from the one it came in by — not one that cut a corner as the cloth slid round.
   */
  const entryFace = (solid: Solid, ax: number, ay: number, az: number, bx: number, by: number, bz: number, least: number, through: boolean) => {
    const { directions, reach } = solid
    let enter = -Infinity
    let leave = Infinity
    let inFace = -1
    let outFace = -1
    for (let f = 0; f < reach.length; f += 1) {
      const fx = directions[f * 3]
      const fy = directions[f * 3 + 1]
      const fz = directions[f * 3 + 2]
      const va = ax * fx + ay * fy + az * fz - reach[f] - least
      const vb = bx * fx + by * fy + bz * fz - reach[f] - least
      if (va >= 0) {
        if (vb >= 0) return -1
        const t = va / (va - vb)
        if (t > enter) {
          enter = t
          inFace = f
        }
      } else if (vb >= 0) {
        const t = va / (va - vb)
        if (t < leave) {
          leave = t
          outFace = f
        }
      }
    }
    if (inFace < 0 || enter > leave) return -1
    if (through) {
      if (outFace < 0) return -1
      const i = inFace * 3
      const o = outFace * 3
      if (directions[i] * directions[o] + directions[i + 1] * directions[o + 1] + directions[i + 2] * directions[o + 2] >= 0) return -1
    }
    return inFace
  }

  const scaleNow = (base: Float32Array) => {
    let made = 0
    let now = 0
    for (let e = 0; e < edgeCount; e += 4) {
      const a = rig.edges[e * 2] * 3
      const b = rig.edges[e * 2 + 1] * 3
      made += edgeRest[e]
      now += Math.sqrt((base[a] - base[b]) ** 2 + (base[a + 1] - base[b + 1]) ** 2 + (base[a + 2] - base[b + 2]) ** 2)
    }
    return made > 1e-12 ? now / made : unit
  }

  /*
   * OUT BY THE SIDE IT CAME IN BY (2026-12-18, witch #1161, Aryan: "the leg would be poking out"). A handle
   * found inside a solid was pushed out by the nearest face. A knee lifting through a robe shoves the
   * cloth ahead of it, and the ANCHOR, reaching back to where the bones carry the robe (behind the thigh
   * now), drags it into the thigh past half way, or clean through: nearest is then the back, and the robe
   * ended behind the leg, the leg showing through it in front — on every clip with a high knee, not one
   * clip after another. Where the handle was at the start of the step, against where the solid was then,
   * says which face it came in by; it goes out by that one. Without a start (a reset), the nearest.
   */
  const pushOutOfSolids = (
    solids: Float32Array,
    before: Float32Array | null,
    ground: number | undefined,
    /** Handles with skin under them are asked once a step: the skin has the say from there. */
    first: boolean,
  ) => {
    const spare = SOLID_SPARE * metre
    if (before) {
      for (let n = 0; n < count; n += 1) {
        const i = n * 3
        moved[n] = Math.sqrt((at[i] - prev[i]) ** 2 + (at[i + 1] - prev[i + 1]) ** 2 + (at[i + 2] - prev[i + 2]) ** 2)
      }
    }
    for (let c = 0; c < solidCount; c += 1) {
      const m = c * 16
      const s = scaleOf(solids, m)
      if (!(s > 1e-12)) continue
      const sb = before ? scaleOf(before, m) : 0
      const from = before ?? solids
      const came = before !== null && sb > 1e-12
      const invBefore = came ? 1 / (sb * sb) : 0
      const shape = shapes[c]
      const [cx, cy, cz] = shape.centre
      solidScene[c * 4] = solids[m] * cx + solids[m + 4] * cy + solids[m + 8] * cz + solids[m + 12]
      solidScene[c * 4 + 1] = solids[m + 1] * cx + solids[m + 5] * cy + solids[m + 9] * cz + solids[m + 13]
      solidScene[c * 4 + 2] = solids[m + 2] * cx + solids[m + 6] * cy + solids[m + 10] * cz + solids[m + 14]
      const clear = (CLEAR * metre) / s
      const ball = (shape.radius + clear) * s
      const inv = 1 / (s * s)
      const ofArm = arms !== null && arms.solids[c] === 1
      const ofSkin = surfaces !== null && surfaces.solids[c] === 1
      for (let n = 0; n < count; n += 1) {
        if (held[n] || (ofArm && arms.under[n])) continue
        const spared = ofSkin && onSkin[n] === 1
        if (spared && !first) continue
        const px = at[n * 3]
        const py = at[n * 3 + 1]
        const pz = at[n * 3 + 2]
        const dx = px - solidScene[c * 4]
        const dy = py - solidScene[c * 4 + 1]
        const dz = pz - solidScene[c * 4 + 2]
        const far = dx * dx + dy * dy + dz * dz
        if (far > ball * ball) {
          // Not near it now; but a handle that went clean past it this step was near it on the way.
          if (!came || far > (ball + moved[n]) ** 2) continue
          const ex = px - prev[n * 3]
          const ey = py - prev[n * 3 + 1]
          const ez = pz - prev[n * 3 + 2]
          const long = ex * ex + ey * ey + ez * ez
          if (long < 1e-12) continue
          const t = Math.min(1, Math.max(0, -(dx * ex + dy * ey + dz * ez) / long + 1))
          const cx = dx - ex * (1 - t)
          const cy = dy - ey * (1 - t)
          const cz = dz - ez * (1 - t)
          if (cx * cx + cy * cy + cz * cz > ball * ball) continue
        }
        // Into the solid's own space: its matrix is a turn and one scale.
        const ox = px - solids[m + 12]
        const oy = py - solids[m + 13]
        const oz = pz - solids[m + 14]
        const lx = (solids[m] * ox + solids[m + 1] * oy + solids[m + 2] * oz) * inv
        const ly = (solids[m + 4] * ox + solids[m + 5] * oy + solids[m + 6] * oz) * inv
        const lz = (solids[m + 8] * ox + solids[m + 9] * oy + solids[m + 10] * oz) * inv
        const value = outsideOf(shape, lx, ly, lz, side)
        // A handle made inside the solid may stay as deep as it was made.
        const least =
          Math.min(clear, madeOutside[c * count + n] - clear) -
          (spared ? spare / s : 0)
        let face = -1
        if (came) {
          // Where it was at the start of the step, against where the solid was then.
          const qx = prev[n * 3] - from[m + 12]
          const qy = prev[n * 3 + 1] - from[m + 13]
          const qz = prev[n * 3 + 2] - from[m + 14]
          face = entryFace(
            shape,
            (from[m] * qx + from[m + 1] * qy + from[m + 2] * qz) * invBefore,
            (from[m + 4] * qx + from[m + 5] * qy + from[m + 6] * qz) * invBefore,
            (from[m + 8] * qx + from[m + 9] * qy + from[m + 10] * qz) * invBefore,
            lx,
            ly,
            lz,
            least,
            value >= least,
          )
        }
        if (face < 0) {
          if (value >= least) continue
          face = side[0]
        }
        const d = face * 3
        const push = least - (lx * shape.directions[d] + ly * shape.directions[d + 1] + lz * shape.directions[d + 2] - shape.reach[face])
        if (!(push > 0)) continue
        const wx = shape.directions[d] * push
        const wy = shape.directions[d + 1] * push
        const wz = shape.directions[d + 2] * push
        at[n * 3] += solids[m] * wx + solids[m + 4] * wy + solids[m + 8] * wz
        at[n * 3 + 1] += solids[m + 1] * wx + solids[m + 5] * wy + solids[m + 9] * wz
        at[n * 3 + 2] += solids[m + 2] * wx + solids[m + 6] * wy + solids[m + 10] * wz
        touched[n] = 1
      }
    }
    if (ground !== undefined && Number.isFinite(ground)) {
      const floor = ground + CLEAR * metre
      for (let n = 0; n < count; n += 1) {
        if (!held[n] && at[n * 3 + 1] < floor) {
          at[n * 3 + 1] = floor
          touched[n] = 1
        }
      }
    }
  }

  /*
   * THE ARMS (`cloth-arms.ts`): cloth near a probe is no further out of the body than the probe's inner
   * side. The bound is a bowl round the way out — lowest at the probe, rising as the square of how far to
   * the side — so it takes hold of nothing suddenly, and it is as wide as the handles are apart.
   */
  const probes = arms ? arms.count : 0
  const armsBefore = new Float32Array(probes * PROBE)
  const armsStep = new Float32Array(probes * PROBE)
  const underArms = arms ? Uint32Array.from({ length: count }, (_, n) => n).filter((n) => arms.under[n] === 1 && !held[n]) : new Uint32Array(0)
  const keepUnderArms = (push: number) => {
    const wide = rig.spacing * scale
    const beyond = ARM_BEYOND * metre
    for (let c = 0; c < probes; c += 1) {
      const o = c * PROBE
      const px = armsStep[o]
      const py = armsStep[o + 1]
      const pz = armsStep[o + 2]
      const dx = armsStep[o + 3]
      const dy = armsStep[o + 4]
      const dz = armsStep[o + 5]
      const least = armsStep[o + 6] + CLEAR * metre
      for (let u = 0; u < underArms.length; u += 1) {
        const i = underArms[u] * 3
        const vx = at[i] - px
        const vy = at[i + 1] - py
        const vz = at[i + 2] - pz
        const out = vx * dx + vy * dy + vz * dz
        const thick = least + rig.depth[underArms[u]] * scale
        // Under the bowl's lowest point already, or so far out that it is not this arm's to press.
        if (out <= -thick || out > beyond) continue
        const aside = vx * vx + vy * vy + vz * vz - out * out
        const most = aside / (2 * Math.max(thick, wide)) - thick
        if (out <= most) continue
        const back = Math.min(push, out - most)
        at[i] -= dx * back
        at[i + 1] -= dy * back
        at[i + 2] -= dz * back
        touched[underArms[u]] = 1
        pressed[underArms[u]] = 1
      }
    }
  }

  /*
   * THE SKIN (`cloth-skin.ts`). Looked up once or twice a frame for each handle, as a plane that moves with
   * the skin; in the small steps between only the plane is asked.
   */
  const hugs = (surfaces?.ties ?? []).map((ties) => {
    const least = new Float32Array(count * TIES)
    for (let n = 0; n < count; n += 1) {
      const most = (SKIN_CLEAR * metre) / unit
      const few = (SKIN_LEAST * metre) / unit
      for (let o = n * TIES; o < n * TIES + TIES; o += 1)
        least[o] = Math.max(few - ties.rise[o], Math.min(most, ties.off[o]))
    }
    return {
      ties,
      least,
      planes: new Float32Array(count * TIES * PLANE),
      /** How much the skin is under the handle, not beside it, 0–1; negative before the first look. */
      over: new Float32Array(count * TIES).fill(-1),
    }
  })
  /** 1 for a handle some skin is known under: the solids that skin stands for are only its backstop (`SOLID_SPARE`). */
  const onSkin = new Uint8Array(count)
  const under = surfaces?.ties[surfaces.ties.length - 1]
  if (under)
    for (let n = 0; n < count; n += 1)
      if (under.made[n * TIES] >= 0) onSkin[n] = 1

  /**
   * Finds the skin under every handle, `t` of the way through the frame. `since`: how much of a frame ago it
   * was last looked for; null: never. What is found is met half way from what was known: a handle at the
   * edge between two folds was over one and the other by turns, and trembled.
   */
  const old = new Float32Array(PLANE)
  const findSkin = (t: number, most: number, since: number | null) => {
    for (const { ties, least, planes, over } of hugs) {
      const wide = ties.skin.spacing * scale
      const all = ties === under ? SKIN_ASIDE : OVER_ASIDE
      const none = ties === under ? SKIN_BESIDE : OVER_BESIDE
      for (let o = 0; o < count * TIES; o += 1) {
        if (ties.now[o] < 0) continue
        const p = o * PLANE
        const i = Math.floor(o / TIES) * 3
        const x = at[i]
        const y = at[i + 1]
        const z = at[i + 2]
        const known = since !== null && over[o] >= 0
        if (known)
          for (let c = 0; c < 6; c += 1)
            old[c] = planes[p + c] + planes[p + c + 6] * since
        ties.now[o] = skinUnder(
          ties.skin,
          ties.now[o],
          ties.limb[o],
          least[o] * scale,
          x,
          y,
          z,
          t,
          most,
          planes,
          p,
          scale,
        )
        const dx = x - planes[p]
        const dy = y - planes[p + 1]
        const dz = z - planes[p + 2]
        let nx = planes[p + 3]
        let ny = planes[p + 4]
        let nz = planes[p + 5]
        let high = dx * nx + dy * ny + dz * nz
        const aside =
          Math.sqrt(Math.max(0, dx * dx + dy * dy + dz * dz - high * high)) /
          wide
        const share = Math.min(1, Math.max(0, (none - aside) / (none - all)))
        over[o] = known ? (over[o] + share) / 2 : share
        high -= planes[p + 12]
        if (known) {
          const size =
            Math.sqrt(old[3] * old[3] + old[4] * old[4] + old[5] * old[5]) || 1
          const ox = old[3] / size
          const oy = old[4] / size
          const oz = old[5] / size
          const was = (x - old[0]) * ox + (y - old[1]) * oy + (z - old[2]) * oz
          if (
            nx * ox + ny * oy + nz * oz > 0.5 &&
            Math.abs(was - high) < SKIN_PUSH * metre
          ) {
            nx += ox
            ny += oy
            nz += oz
            const both = Math.sqrt(nx * nx + ny * ny + nz * nz)
            nx /= both
            ny /= both
            nz /= both
            high = (high + was) / 2
          }
        }
        // The plane by that way out and that height, as it was at the start of the frame.
        planes[p] = x - nx * high - planes[p + 6] * t
        planes[p + 1] = y - ny * high - planes[p + 7] * t
        planes[p + 2] = z - nz * high - planes[p + 8] * t
        planes[p + 3] = nx - planes[p + 9] * t
        planes[p + 4] = ny - planes[p + 10] * t
        planes[p + 5] = nz - planes[p + 11] * t
      }
    }
  }

  /**
   * Puts every handle that is under its skin back outside it, `t` of the way through the frame; `part` of
   * the frame is this small step. The skin stops what comes at it and carries what it runs into, and no
   * more: a push that gave the cloth speed of its own had it trembling over skin it should lie on.
   */
  const keepOffSkin = (t: number, part: number, most: number) => {
    for (const { least, planes, over } of hugs) {
      for (let n = 0; n < count; n += 1) {
        if (held[n]) continue
        const i = n * 3
        for (let o = n * TIES; o < n * TIES + TIES; o += 1) {
          if (over[o] <= 0) continue
          const p = o * PLANE
          const dx = at[i] - planes[p] - planes[p + 6] * t
          const dy = at[i + 1] - planes[p + 1] - planes[p + 7] * t
          const dz = at[i + 2] - planes[p + 2] - planes[p + 8] * t
          const nx = planes[p + 3] + planes[p + 9] * t
          const ny = planes[p + 4] + planes[p + 10] * t
          const nz = planes[p + 5] + planes[p + 11] * t
          const long = Math.sqrt(nx * nx + ny * ny + nz * nz)
          if (long < 1e-6) continue
          const out = (dx * nx + dy * ny + dz * nz) / long
          const need = least[o] * scale - out
          if (need <= 0) continue
          const push = (over[o] * Math.min(need, most)) / long
          // How fast it came at the skin over this step, over what the skin did itself.
          const into =
            -(
              (at[i] - prev[i] - planes[p + 6] * part) * nx +
              (at[i + 1] - prev[i + 1] - planes[p + 7] * part) * ny +
              (at[i + 2] - prev[i + 2] - planes[p + 8] * part) * nz
            ) /
            (long * long)
          const quiet = push - Math.min(push, Math.max(0, into))
          at[i] += nx * push
          at[i + 1] += ny * push
          at[i + 2] += nz * push
          prev[i] += nx * quiet
          prev[i + 1] += ny * quiet
          prev[i + 2] += nz * quiet
          touched[n] = 1
        }
      }
    }
  }

  /** One small step, the body moving from `fromBase` to `toBase` over it, to `t` of the frame. */
  const substep = (
    h: number,
    fromBase: Float32Array,
    toBase: Float32Array,
    solidsFrom: Float32Array,
    solids: Float32Array,
    ground: number | undefined,
    t: number,
    part: number,
  ) => {
    const h2 = h * h
    const keepBody = Math.exp(-drag * h)
    const keepAir = Math.exp(-AIR * h)
    for (let n = 0; n < count; n += 1) {
      const i = n * 3
      if (held[n]) {
        prev[i] = at[i]
        prev[i + 1] = at[i + 1]
        prev[i + 2] = at[i + 2]
        at[i] = toBase[i]
        at[i + 1] = toBase[i + 1]
        at[i + 2] = toBase[i + 2]
        continue
      }
      // Its motion against the body's is damped; the body's own is kept, but for the air.
      const bx = (toBase[i] - fromBase[i]) / h
      const by = (toBase[i + 1] - fromBase[i + 1]) / h
      const bz = (toBase[i + 2] - fromBase[i + 2]) / h
      const vx = (bx + (speed[i] - bx) * keepBody) * keepAir
      const vy = (by + (speed[i + 1] - by) * keepBody) * keepAir - fall * h
      const vz = (bz + (speed[i + 2] - bz) * keepBody) * keepAir
      prev[i] = at[i]
      prev[i + 1] = at[i + 1]
      prev[i + 2] = at[i + 2]
      at[i] += vx * h
      at[i + 1] += vy * h
      at[i + 2] += vz * h
    }

    // SOLIDS first too: the cloth's own limits then work from outside the body, not from inside it.
    pushOutOfSolids(solids, solidsFrom, ground, true)
    keepOffSkin(t, part, SKIN_PUSH * metre)

    // STRETCH and BEND (XPBD: a compliance each, one pass a step).
    const pair = (a: number, b: number, rest: number, alpha: number, buckle: boolean) => {
      const wa = held[a] ? 0 : 1
      const wb = held[b] ? 0 : 1
      if (wa + wb === 0) return
      const ia = a * 3
      const ib = b * 3
      const dx = at[ia] - at[ib]
      const dy = at[ia + 1] - at[ib + 1]
      const dz = at[ia + 2] - at[ib + 2]
      const long = Math.sqrt(dx * dx + dy * dy + dz * dz)
      if (long < 1e-12) return
      let c = long - rest
      if (buckle && c < 0) {
        c = long - rest * BUCKLE
        if (c >= 0) return
      }
      const lambda = -c / (wa + wb + alpha / h2)
      const k = lambda / long
      at[ia] += wa * k * dx
      at[ia + 1] += wa * k * dy
      at[ia + 2] += wa * k * dz
      at[ib] -= wb * k * dx
      at[ib + 1] -= wb * k * dy
      at[ib + 2] -= wb * k * dz
    }
    for (let e = 0; e < edgeCount; e += 1) pair(rig.edges[e * 2], rig.edges[e * 2 + 1], edgeRest[e] * scale, stretchAlpha, true)
    for (let k = 0; k < bendRest.length; k += 1) pair(bends[k * 2], bends[k * 2 + 1], bendRest[k] * scale, bendAlpha, false)

    // TETHER to the handle that holds it, and ANCHOR near where the bones carry it.
    const cap = feel.maxDistance > 0 ? feel.maxDistance : Infinity
    for (let n = 0; n < count; n += 1) {
      if (held[n]) continue
      const i = n * 3
      const along = rig.along[n] * scale
      const anchor = rig.anchor[n]
      if (anchor >= 0 && Number.isFinite(along)) {
        const j = anchor * 3
        clampWithin(at, i, at[j], at[j + 1], at[j + 2], along * TETHER)
      }
      // Partly held (`cloth-freedom.ts`): pulled back towards the body, then never further than its share.
      if (freedom && freedom[n] < 1) {
        const pull = freedomPull(freedom[n], h)
        at[i] += (toBase[i] - at[i]) * pull
        at[i + 1] += (toBase[i + 1] - at[i + 1]) * pull
        at[i + 2] += (toBase[i + 2] - at[i + 2]) * pull
      }
      const reach = Math.min(cap, Number.isFinite(along) ? along * FREE : cap) * (freedom ? freedom[n] : 1)
      if (Number.isFinite(reach)) clampWithin(at, i, toBase[i], toBase[i + 1], toBase[i + 2], reach)
    }

    // THE ARMS, then the SOLIDS: cloth pressed by a hand stops at the skin, give or take a hull's hollows.
    touched.fill(0)
    if (probes > 0) keepUnderArms(ARM_PUSH * metre)
    pushOutOfSolids(solids, solidsFrom, ground, false)
    keepOffSkin(t, part, SKIN_PUSH * metre)
    if (probes > 0) keepUnderArms(ARM_GIVE * metre)

    // Speeds from where each went; a touch takes some of its sliding against the body.
    for (let n = 0; n < count; n += 1) {
      const i = n * 3
      speed[i] = (at[i] - prev[i]) / h
      speed[i + 1] = (at[i + 1] - prev[i + 1]) / h
      speed[i + 2] = (at[i + 2] - prev[i + 2]) / h
      if (touched[n] && grip > 0) {
        const bx = (toBase[i] - fromBase[i]) / h
        const by = (toBase[i + 1] - fromBase[i + 1]) / h
        const bz = (toBase[i + 2] - fromBase[i + 2]) / h
        speed[i] = bx + (speed[i] - bx) * (1 - grip)
        speed[i + 1] = by + (speed[i + 1] - by) * (1 - grip)
        speed[i + 2] = bz + (speed[i + 2] - bz) * (1 - grip)
      }
    }
  }

  /** Each handle's turn from where the bones carry it: the rotation that best takes its neighbours there to where they are. */
  const turnAll = (base: Float32Array) => {
    for (let n = 0; n < count; n += 1) {
      const q = n * 4
      if (held[n]) {
        turn[q] = 0
        turn[q + 1] = 0
        turn[q + 2] = 0
        turn[q + 3] = 1
        continue
      }
      // A = Σ (now) ⊗ (carried), its three columns.
      let a00 = 0
      let a01 = 0
      let a02 = 0
      let a10 = 0
      let a11 = 0
      let a12 = 0
      let a20 = 0
      let a21 = 0
      let a22 = 0
      const i = n * 3
      for (let k = neighbourStart[n]; k < neighbourStart[n + 1]; k += 1) {
        const j = neighbourList[k] * 3
        const cx = at[j] - at[i]
        const cy = at[j + 1] - at[i + 1]
        const cz = at[j + 2] - at[i + 2]
        const bx = base[j] - base[i]
        const by = base[j + 1] - base[i + 1]
        const bz = base[j + 2] - base[i + 2]
        a00 += cx * bx
        a01 += cx * by
        a02 += cx * bz
        a10 += cy * bx
        a11 += cy * by
        a12 += cy * bz
        a20 += cz * bx
        a21 += cz * by
        a22 += cz * bz
      }
      let x = turn[q]
      let y = turn[q + 1]
      let z = turn[q + 2]
      let w = turn[q + 3]
      // Müller et al. 2016: the rotational part of A, warm-started from the last frame's.
      for (let pass = 0; pass < TURN_PASSES; pass += 1) {
        const r00 = 1 - 2 * (y * y + z * z)
        const r10 = 2 * (x * y + w * z)
        const r20 = 2 * (x * z - w * y)
        const r01 = 2 * (x * y - w * z)
        const r11 = 1 - 2 * (x * x + z * z)
        const r21 = 2 * (y * z + w * x)
        const r02 = 2 * (x * z + w * y)
        const r12 = 2 * (y * z - w * x)
        const r22 = 1 - 2 * (x * x + y * y)
        // Σ r_i × a_i over the columns, over |Σ r_i · a_i|.
        const ox = r10 * a20 - r20 * a10 + (r11 * a21 - r21 * a11) + (r12 * a22 - r22 * a12)
        const oy = r20 * a00 - r00 * a20 + (r21 * a01 - r01 * a21) + (r22 * a02 - r02 * a22)
        const oz = r00 * a10 - r10 * a00 + (r01 * a11 - r11 * a01) + (r02 * a12 - r12 * a02)
        const dot = Math.abs(r00 * a00 + r10 * a10 + r20 * a20 + r01 * a01 + r11 * a11 + r21 * a21 + r02 * a02 + r12 * a12 + r22 * a22)
        const wx = ox / (dot + 1e-20)
        const wy = oy / (dot + 1e-20)
        const wz = oz / (dot + 1e-20)
        const angle = Math.sqrt(wx * wx + wy * wy + wz * wz)
        if (angle < 1e-7) break
        const half = Math.min(angle, Math.PI / 2) / 2
        const s = Math.sin(half) / angle
        const dx = wx * s
        const dy = wy * s
        const dz = wz * s
        const dw = Math.cos(half)
        const nx = dw * x + dx * w + dy * z - dz * y
        const ny = dw * y + dy * w + dz * x - dx * z
        const nz = dw * z + dz * w + dx * y - dy * x
        const nw = dw * w - dx * x - dy * y - dz * z
        const size = Math.sqrt(nx * nx + ny * ny + nz * nz + nw * nw) || 1
        x = nx / size
        y = ny / size
        z = nz / size
        w = nw / size
      }
      turn[q] = x
      turn[q + 1] = y
      turn[q + 2] = z
      turn[q + 3] = w
    }
  }

  const reset = (base: Float32Array, _turned: Float32Array, solids: Float32Array, ground?: number, armsNow?: Float32Array) => {
    scale = scaleNow(base)
    at.set(base)
    prev.set(base)
    speed.fill(0)
    baseBefore.set(base)
    solidsBefore.set(solids.subarray(0, solidCount * 16))
    for (let n = 0; n < count; n += 1) {
      turn[n * 4] = 0
      turn[n * 4 + 1] = 0
      turn[n * 4 + 2] = 0
      turn[n * 4 + 3] = 1
    }
    pressed.fill(0)
    if (armsNow && probes > 0) {
      armsBefore.set(armsNow)
      armsStep.set(armsNow)
      keepUnderArms(Infinity)
    }
    pushOutOfSolids(solids, null, ground, true)
    // Over the skin it was made over, wherever that is in this pose.
    for (const { ties } of hugs) ties.now.set(ties.made)
    for (let pass = 0; hugs.length > 0 && pass < 3; pass += 1) {
      findSkin(1, 24, null)
      keepOffSkin(1, 0, Infinity)
    }
    if (armsNow && probes > 0) keepUnderArms(ARM_GIVE * metre)
    // Where it is put is where it starts: no speed from being put there.
    if (hugs.length > 0 || (armsNow && probes > 0)) prev.set(at)
    started = true
  }

  const step = (dt: number, base: Float32Array, turned: Float32Array, solids: Float32Array, ground?: number, armsNow?: Float32Array) => {
    if (!started) {
      reset(base, turned, solids, ground, armsNow)
      return
    }
    // A frame with no time in it (a paused clip, two frames in one tick) moves nothing.
    if (!(dt > 0)) return
    let jumped = 0
    for (let i = 0; i < count * 3; i += 3) {
      jumped = Math.max(jumped, (base[i] - baseBefore[i]) ** 2 + (base[i + 1] - baseBefore[i + 1]) ** 2 + (base[i + 2] - baseBefore[i + 2]) ** 2)
    }
    if (Math.sqrt(jumped) > JUMP * metre) {
      reset(base, turned, solids, ground, armsNow)
      return
    }
    scale = scaleNow(base)
    // The whole of the frame is simulated, in steps no longer than STEP while there are few enough;
    // a slow frame takes longer steps rather than letting the body outrun the cloth.
    const span = Math.min(dt, LONGEST_FRAME)
    const steps = Math.min(STEPS_MOST, Math.max(1, Math.ceil(span / STEP - 1e-6)))
    const h = span / steps
    pressed.fill(0)
    for (const { ties } of hugs)
      seekSkin(ties, at, (i) => base[i] - baseBefore[i], scale)
    for (let k = 1; k <= steps; k += 1) {
      const t = k / steps
      baseStepBefore.set(baseNow)
      for (let i = 0; i < count * 3; i += 1) baseNow[i] = baseBefore[i] + (base[i] - baseBefore[i]) * t
      if (k === 1) baseStepBefore.set(baseBefore)
      // A frame's turn is a few degrees: the matrices blended part by part are near enough a turn and a scale.
      solidsStepBefore.set(k === 1 ? solidsBefore : solidsStep)
      for (let i = 0; i < solidCount * 16; i += 1)
        solidsStep[i] = solidsBefore[i] + (solids[i] - solidsBefore[i]) * t
      if (armsNow)
        for (let i = 0; i < probes * PROBE; i += 1)
          armsStep[i] = armsBefore[i] + (armsNow[i] - armsBefore[i]) * t
      // The skin under each handle: at the start of the frame, and again half way through a long one.
      if (
        hugs.length > 0 &&
        (k === 1 || (steps >= 6 && k === (steps >> 1) + 1))
      )
        findSkin((k - 1) / steps, 8, k === 1 ? 1 : (k - 1) / steps)
      substep(
        h,
        baseStepBefore,
        baseNow,
        solidsStepBefore,
        solidsStep,
        ground,
        t,
        1 / steps,
      )
    }
    baseBefore.set(base)
    solidsBefore.set(solids.subarray(0, solidCount * 16))
    if (armsNow) armsBefore.set(armsNow)
    turnAll(base)
  }

  const fit = (solid: number, places: Float32Array, _scale: number) => {
    const shape = shapes[solid]
    if (!shape) return
    for (let n = 0; n < count; n += 1) {
      madeOutside[solid * count + n] = outsideOf(shape, places[n * 3], places[n * 3 + 1], places[n * 3 + 2], side)
    }
  }

  return { at, turn, free, pressed, fit, step, reset }
}

/** The one scale of the turn-and-scale matrix at `m` in `solids`. */
function scaleOf(solids: Float32Array, m: number): number {
  return Math.cbrt(
    Math.abs(
      solids[m] * (solids[m + 5] * solids[m + 10] - solids[m + 6] * solids[m + 9]) -
        solids[m + 4] * (solids[m + 1] * solids[m + 10] - solids[m + 2] * solids[m + 9]) +
        solids[m + 8] * (solids[m + 1] * solids[m + 6] - solids[m + 2] * solids[m + 5]),
    ),
  )
}

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, Number.isFinite(value) ? value : 0))
}

/** Moves the point at `i` in `at` to within `most` of (x, y, z). */
function clampWithin(at: Float32Array, i: number, x: number, y: number, z: number, most: number) {
  const dx = at[i] - x
  const dy = at[i + 1] - y
  const dz = at[i + 2] - z
  const long = Math.sqrt(dx * dx + dy * dy + dz * dz)
  if (long <= most || long < 1e-12) return
  const k = most / long
  at[i] = x + dx * k
  at[i + 1] = y + dy * k
  at[i + 2] = z + dz * k
}
