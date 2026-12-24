import { Vector3, type Object3D } from 'three/webgpu'
import { CARRIED, type ClothRig } from './cloth-rig'

/**
 * HANDS STAY OUT OF THE CLOTH (Aryan, 2026-12-22: "the hands would sometimes go into the robe or into the
 * skirt"). What the arms are to a garment's cloth, for `cloth-xpbd.ts`.
 *
 * WHAT WAS WRONG: a hand was a solid like a thigh, and cloth found inside a solid goes out by the face
 * it came in by, or by the nearest. That is right for a thigh, which cloth lies ON. For a hand it was a
 * toss-up: a hand resting on a robe has the robe's cloth on one side of it, and as soon as the bones
 * carried that cloth past the middle of the palm — or the clip simply began with the hand in the robe —
 * the cloth was put out on the other side, OVER the hand, and held there. And only the handles meet a
 * solid, four centimetres and more apart, so a finger went between them.
 *
 * AN ARM IS ALWAYS OUTSIDE a robe, a skirt or a coat's tails: the cloth is between it and the body. So
 * there is no side to work out. The arms are a few PROBES — the forearm, the palm, each finger's knuckle
 * and tip — each with the way out of the body where it is; cloth near one may be no further out than the
 * probe's inner side, however it got there. The bound opens away from the probe as a bowl does, at least
 * as wide as the handles are apart: no finger fits between two of them, the dent has no edge, and the
 * same cloth is under it one frame after another.
 *
 * WHICH CLOTH: not a sleeve (what the arm itself carries), and nothing of a garment that is worn OVER
 * the arm (a closed cloak: `coversArm`). Those keep the arm's solids, as before.
 *
 * READ OFF THE SKELETON, not the config: every outfit saved before this has it too, and fingers, whose
 * skin is too little for a hull of its own (`colliders.ts`), are here.
 */

/** Numbers a probe is each frame: where it is (3), the way out of the body there (3), how thick the arm is there (1). */
export const PROBE = 7

const HAND = /hand|wrist/i
const FOOT = /foot|ankle|toe/i
const FINGER = /index|middle|mid\d|ring|pinky|little|thumb|finger/i
const TWIST = /twist|roll|share|helper/i
const HEAD = /head/i
/** Half as thick as a palm, a finger and a wrist are, of an adult's 1.8 m (metres): used where no skin says. */
const PALM = 0.018
const TIP = 0.01
const WRIST = 0.03
const ELBOW = 0.042
/** Cloth this much an arm's is its sleeve. */
const SLEEVE = 0.2
/** A garment lies over an arm when this share of its cloth beside the bare part of it is on the arm's far side from the body. */
const OVER = 0.5

/** A probe: a place between two bones (or past the first, away from its parent), and how thick the arm is there. */
type Probe = { from: Object3D; to: Object3D | null; along: number; radius: number }

export type ClothArm = {
  /** The upper arm, the forearm and the hand; and every bone from the upper arm down. */
  upper: Object3D
  lower: Object3D
  hand: Object3D
  bones: Set<Object3D>
  probes: Array<Probe>
}

export type ClothArms = {
  arms: Array<ClothArm>
  /** The body's core, that "out" is measured from: pairs of bones (hips to head, each thigh, each shin). */
  core: Array<[Object3D, Object3D]>
  count: number
  /** Fills PROBE numbers a probe, in the scene as it stands, plus `shift`. */
  read: (out: Float32Array, shift: { x: number; y: number; z: number }) => void
}

const isBone = (node: Object3D | null | undefined): node is Object3D => Boolean(node && (node as { isBone?: boolean }).isBone)

/** The bone above, past the ones that only spread a twist. */
function above(bone: Object3D): Object3D | null {
  let parent = bone.parent
  while (isBone(parent) && TWIST.test(parent.name)) parent = parent.parent
  return isBone(parent) ? parent : null
}

/** The end bones a pattern names, the top-most of each limb only (a "HandEnd" under a hand is not a second hand). */
function endsNamed(bones: ReadonlyArray<Object3D>, pattern: RegExp, not: RegExp): Array<Object3D> {
  return bones.filter((bone) => {
    if (!pattern.test(bone.name) || not.test(bone.name) || TWIST.test(bone.name)) return false
    for (let up = above(bone); up; up = above(up)) if (pattern.test(up.name) && !not.test(up.name)) return false
    return true
  })
}

/** The arms of a skeleton as probes, `metre` scene units in a metre. Null where no arm or no core can be read. */
export function findClothArms(bones: ReadonlyArray<Object3D>, metre: number): ClothArms | null {
  const arms: Array<ClothArm> = []
  const p = new Vector3()
  const q = new Vector3()
  const place = (bone: Object3D, out: Vector3) => out.setFromMatrixPosition(bone.matrixWorld)
  for (const hand of endsNamed(bones, HAND, FINGER)) {
    const lower = above(hand)
    const upper = lower ? above(lower) : null
    if (!lower || !upper) continue
    const under = new Set<Object3D>()
    upper.traverse((node) => {
      if (isBone(node)) under.add(node)
    })
    // As large as the arm is: a child's hand is not an adult's.
    const forearm = place(lower, p).distanceTo(place(hand, q))
    const size = Math.min(1.6, Math.max(0.4, forearm / (0.25 * metre))) * metre
    const probes: Array<Probe> = [
      { from: lower, to: hand, along: 0.35, radius: ELBOW * size },
      { from: lower, to: hand, along: 0.7, radius: (0.5 * (ELBOW + WRIST)) * size },
      { from: lower, to: hand, along: 1, radius: WRIST * size },
    ]
    // Each finger: the bone it starts at, half way along it, and its end.
    const roots: Array<Object3D> = []
    const gather = (node: Object3D) => {
      for (const child of node.children) {
        if (!isBone(child)) continue
        if (FINGER.test(child.name)) roots.push(child)
        else gather(child)
      }
    }
    gather(hand)
    for (const root of roots) {
      const chain = [root]
      for (let next = root.children.find(isBone); next; next = next.children.find(isBone)) chain.push(next)
      probes.push({ from: hand, to: root, along: 0.6, radius: PALM * size })
      probes.push({ from: chain[Math.min(1, chain.length - 1)], to: null, along: 0, radius: TIP * size })
      // The last joint is a knuckle short of the tip: as far again past it as half the bone before it.
      probes.push({ from: chain[chain.length - 1], to: null, along: 0.6, radius: TIP * size })
    }
    // A hand with no fingers: the palm runs on past the wrist, a third of the forearm.
    if (roots.length === 0) for (const along of [0.17, 0.34]) probes.push({ from: hand, to: null, along, radius: PALM * size })
    arms.push({ upper, lower, hand, bones: under, probes })
  }
  if (arms.length === 0) return null

  /* THE CORE: from the bone the legs hang from to the head, and down each leg. */
  const core: Array<[Object3D, Object3D]> = []
  const thighs: Array<Object3D> = []
  for (const foot of endsNamed(bones, /foot|ankle/i, /toe|ball/i)) {
    const shin = above(foot)
    const thigh = shin ? above(shin) : null
    if (!shin || !thigh) continue
    core.push([thigh, shin], [shin, foot])
    thighs.push(thigh)
  }
  const head = endsNamed(bones, HEAD, /top|end|tip/i)[0]
  const hips = thighs[0] ? above(thighs[0]) : null
  if (head && hips) core.push([hips, head])
  if (core.length === 0) return null

  const ends = core.map(() => [new Vector3(), new Vector3()] as const)
  const along = new Vector3()
  const out = new Vector3()
  const nearest = new Vector3()
  const sum = new Vector3()
  const count = arms.reduce((total, arm) => total + arm.probes.length, 0)

  const read: ClothArms['read'] = (into, shift) => {
    core.forEach(([a, b], c) => {
      place(a, ends[c][0])
      place(b, ends[c][1])
    })
    let o = 0
    for (const arm of arms) {
      for (const probe of arm.probes) {
        place(probe.from, p)
        if (probe.to) p.lerp(place(probe.to, q), probe.along)
        else if (probe.along > 0 && probe.from.parent) p.addScaledVector(q.copy(p).sub(place(probe.from.parent, along)), probe.along)
        /*
         * OUT: away from the core. Each part of it has a say, the nearest nearly all of it, so the way
         * turns smoothly as a hand passes from the hip to the thigh.
         */
        sum.set(0, 0, 0)
        let least = Infinity
        for (const [a, b] of ends) {
          along.subVectors(b, a)
          const t = Math.min(1, Math.max(0, out.subVectors(p, a).dot(along) / Math.max(1e-20, along.lengthSq())))
          out.copy(p).sub(a).addScaledVector(along, -t)
          const far = out.length()
          if (far < 1e-9) continue
          if (far < least) {
            least = far
            nearest.copy(out).divideScalar(far)
          }
          sum.addScaledVector(out, 1 / (far * (far / metre + 0.01) ** 6))
        }
        const size = sum.length()
        // Between the two legs they cancel out: the nearest alone.
        if (size > 1e-9 && sum.dot(nearest) > 0.3 * size) sum.divideScalar(size)
        else sum.copy(nearest)
        into[o] = p.x + shift.x
        into[o + 1] = p.y + shift.y
        into[o + 2] = p.z + shift.z
        into[o + 3] = sum.x
        into[o + 4] = sum.y
        into[o + 5] = sum.z
        into[o + 6] = probe.radius
        o += PROBE
      }
    }
  }
  return { arms, core, count, read }
}

/**
 * Which handles the arms keep on the body's side of them: 1 for each of a garment's handles that is no
 * sleeve's, none of a garment worn over an arm. `bones`: the garment's skeleton. `placed`: where the
 * handles and the bones are as the garment was made (`rest` of the rig, and each bone's place, in one space).
 */
export function underArms(rig: ClothRig, bones: ReadonlyArray<Object3D>, arms: ClothArms, restOf: (bone: Object3D) => Vector3 | null): Uint8Array | null {
  const ofArm = bones.map((bone) => arms.arms.some((arm) => arm.bones.has(bone)))
  const under = new Uint8Array(rig.count)
  let any = false
  for (let n = 0; n < rig.count; n += 1) {
    let sleeve = 0
    for (let k = n * CARRIED; k < n * CARRIED + CARRIED; k += 1) if (rig.shares[k] > 0 && ofArm[rig.bones[k]]) sleeve += rig.shares[k]
    if (sleeve > SLEEVE || rig.held[n]) continue
    under[n] = 1
    any = true
  }
  if (!any || arms.arms.some((arm) => coversArm(rig, under, arm, arms, restOf))) return null
  return under
}

/** Whether a garment's cloth (not its sleeves) lies over the lower half of an arm as it was made: a closed cloak. */
function coversArm(rig: ClothRig, under: Uint8Array, arm: ClothArm, arms: ClothArms, restOf: (bone: Object3D) => Vector3 | null): boolean {
  const elbow = restOf(arm.lower)
  const wrist = restOf(arm.hand)
  const spine = arms.core[arms.core.length - 1].map(restOf)
  if (!elbow || !wrist || !spine[0] || !spine[1]) return false
  const line = new Vector3().subVectors(wrist, elbow)
  const long = line.length()
  if (long < 1e-12) return false
  const at = new Vector3()
  const on = new Vector3()
  const way = new Vector3()
  let beside = 0
  let over = 0
  for (let n = 0; n < rig.count; n += 1) {
    if (!under[n]) continue
    at.fromArray(rig.rest, n * 3)
    const t = way.subVectors(at, elbow).dot(line) / (long * long)
    if (t < 0 || t > 1.2) continue
    on.copy(elbow).addScaledVector(line, t)
    const off = at.sub(on)
    if (off.length() > 0.45 * long) continue
    beside += 1
    // Out of the body from the arm there: across the forearm, away from the spine, or above it.
    way.subVectors(on, spine[0])
    way.addScaledVector(line, -way.dot(line) / (long * long)).normalize()
    if (off.dot(way) > 0) over += 1
  }
  return beside >= 6 && over > OVER * beside
}

/** Whether a bone is part of an arm below the elbow: the solids that probes stand in for. */
export const isLowerArm = (arms: ClothArms, bone: Object3D): boolean =>
  arms.arms.some((arm) => {
    for (let up: Object3D | null = bone; up; up = up.parent) {
      if (up === arm.lower) return true
      if (up === arm.upper) return false
    }
    return false
  }) && !FOOT.test(bone.name)
