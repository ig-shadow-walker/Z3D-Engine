import { Bone, BufferAttribute, BufferGeometry, DynamicDrawUsage, Matrix4, Skeleton, SkinnedMesh, Vector3, type Material, type Mesh, type Object3D } from 'three/webgpu'
import type { OutfitConfig } from './config'
import { findClothArms, isLowerArm, PROBE, underArms, type ClothArms } from './cloth-arms'
import { buildClothRig, CARRIED, NEAR, type ClothRig } from './cloth-rig'
import { solidDirections, solidFromPoints, solidWith, type ClothSim, type Solid } from './cloth-sim'
import { clothDraw } from './cloth-draw-choice'
import { createXpbdSim } from './cloth-xpbd'
import {
  COVER_LIGHT,
  COVER_MOST,
  createClothCover,
  type ClothCover,
} from './cloth-cover'
import { tieTo, type ClothSkin, type ClothTies } from './cloth-skin'
import { wornOn, type WornUnder } from './cloth-worn-on'
import { boundNormals, createSmoothDraw, type SmoothDraw } from './cloth-draw'
import { freedomOf, handleFreedom, heldPoint, setRuleHeld } from './cloth-freedom'
import type { OutfitPartStatus, OutfitRuntime, SkinContact } from './runtime'
import { markClothCopy, noteFreeCloth, unmarkClothCopy } from './flags'

/**
 * THE CLOTH LOADER FOR THREE.JS (2026-12-15) — reads an outfit config and makes its cloth move, with
 * our own solver (`cloth-sim.ts`) on each garment's handles (`cloth-rig.ts`). No physics engine and no
 * WebAssembly: it starts at once and a garment costs a fraction of a millisecond a frame.
 *
 * WHAT IT DOES TO THE SCENE: each cloth garment's skinned mesh is hidden and a copy drawn in its place.
 * The copy is the same mesh — the same points, triangles and materials, nothing duplicated — skinned to
 * the garment's HANDLES instead of to the body's bones. Each frame the handles are put where the solver
 * has them, and three.js draws the copy as it draws any skinned mesh. No shader of ours: shadows,
 * picking and every material work as they do for the body.
 *
 * THE SAME IN ANY ENGINE: what this file does is small and has nothing of three.js in it but the glue —
 * read the config's solids, give each garment its handles, each frame hand the solver where the bones
 * are and write back where the handles went. A handle is a bone (a place, a turn), so a Unity or Unreal
 * loader does the same with that engine's own skinned mesh.
 *
 * A garment with nothing free on it (every handle held) is left exactly as it is: it costs nothing.
 */

/** How far apart a garment's handles are (metres), and how many one has at most. */
const SPACING = 0.036
const HANDLES_MOST = 640
/** A handle is tied to skin this near it as it was made (metres), and to what lies over it this near. */
const SKIN_WITHIN = 0.3
const OVER_WITHIN = 0.06
/** Cloth this much an arm's is its sleeve: it is kept out of the arm; the rest is not (`cloth-arms.ts`). */
const SLEEVE = 0.2
/** Flat sides each solid's shape is cut with. */
const SIDES = 64

/** Bones taken for the trunk by their names, when the config does not list them (one saved before 2026-12-15). */
const TRUNK_NAME = /hips|pelvis|spine|chest|torso|waist|neck|head|root/i
const LIMB_NAME = /arm|leg|hand|foot|toe|finger|thumb|thigh|calf|shin|knee|elbow|wrist|ankle|shoulder|clavicle/i

/**
 * A garment's handles as a skeleton three.js can draw with. The cloth writes each handle's matrix
 * itself, so there is nothing for `update` to work out — only the texture to send again.
 */
class HandleSkeleton extends Skeleton {
  override update(): void {
    if (this.boneTexture) this.boneTexture.needsUpdate = true
  }
}

/** A mesh of a garment as it was bound: its points, the bones that carry each, and its handles when it is cloth with something free on it. */
type Worn = {
  skinned: SkinnedMesh
  points: Float32Array
  bones: Uint16Array
  shares: Float32Array
  /** Scene units in one of the garment's own. */
  unit: number
  rig: ClothRig | null
}

type Part = {
  /** z3d: the garment it is a part of (its `mesh`), for `describe`. */
  garment: string
  /** The body's arms, where this cloth is kept on the body's side of them. */
  arms: BodyArms | null
  skinned: SkinnedMesh
  preview: SkinnedMesh
  handles: HandleSkeleton
  rig: ClothRig
  sim: ClothSim
  /** The body's bones that carry a handle, and — filled each frame — how each has turned (a quaternion each, by bone). */
  used: Uint16Array
  boneTurn: Float32Array
  /** Each frame: where the bones carry each handle, and how they have turned it. */
  base: Float32Array
  carriedTurn: Float32Array
  /** Scene units in one of the garment's own, now. */
  scale: number
  /** The garment drawn on the triangles of its handles (`cloth-draw.ts`), or null: skinned to them. */
  smooth: SmoothDraw | null
  /** The body under it and what lies over it, as surfaces (`cloth-skin.ts`), and the last pass over what is drawn. */
  skins: Array<ClothSkin>
  cover: ClothCover | null
}

/** One skeleton's arms, and where their probes are this frame. */
type BodyArms = { arms: ClothArms; now: Float32Array }

const isSkinned = (node: Object3D | null | undefined): node is SkinnedMesh =>
  Boolean(node && (node as SkinnedMesh).isSkinnedMesh && (node as SkinnedMesh).skeleton)

/** The size a matrix scales by (16 numbers, column-major, at `from`): the cube root of its volume. */
function scaleOf(m: ArrayLike<number>, from: number): number {
  const det =
    m[from] * (m[from + 5] * m[from + 10] - m[from + 6] * m[from + 9]) -
    m[from + 4] * (m[from + 1] * m[from + 10] - m[from + 2] * m[from + 9]) +
    m[from + 8] * (m[from + 1] * m[from + 6] - m[from + 2] * m[from + 5])
  return Math.cbrt(Math.abs(det))
}

/** The turn of a matrix that is a turn and one scale, as a quaternion into `out` at `to`; returns the scale. */
function turnOf(m: ArrayLike<number>, from: number, out: Float32Array, to: number): number {
  const scale = scaleOf(m, from)
  const s = scale > 1e-20 ? 1 / scale : 0
  const m11 = m[from] * s
  const m21 = m[from + 1] * s
  const m31 = m[from + 2] * s
  const m12 = m[from + 4] * s
  const m22 = m[from + 5] * s
  const m32 = m[from + 6] * s
  const m13 = m[from + 8] * s
  const m23 = m[from + 9] * s
  const m33 = m[from + 10] * s
  const trace = m11 + m22 + m33
  let x = 0
  let y = 0
  let z = 0
  let w = 1
  if (trace > 0) {
    const k = 0.5 / Math.sqrt(trace + 1)
    w = 0.25 / k
    x = (m32 - m23) * k
    y = (m13 - m31) * k
    z = (m21 - m12) * k
  } else if (m11 > m22 && m11 > m33) {
    const k = 2 * Math.sqrt(1 + m11 - m22 - m33)
    w = (m32 - m23) / k
    x = 0.25 * k
    y = (m12 + m21) / k
    z = (m13 + m31) / k
  } else if (m22 > m33) {
    const k = 2 * Math.sqrt(1 + m22 - m11 - m33)
    w = (m13 - m31) / k
    x = (m12 + m21) / k
    y = 0.25 * k
    z = (m23 + m32) / k
  } else {
    const k = 2 * Math.sqrt(1 + m33 - m11 - m22)
    w = (m21 - m12) / k
    x = (m13 + m31) / k
    y = (m23 + m32) / k
    z = 0.25 * k
  }
  const size = Math.hypot(x, y, z, w) || 1
  out[to] = x / size
  out[to + 1] = y / size
  out[to + 2] = z / size
  out[to + 3] = w / size
  return scale
}

/**
 * What each bone of a skeleton is part of, for the cloth's handles (`buildClothRig`'s `carrier`): 0 for
 * the trunk, and for every other bone the number of the arm, leg, tail or lock of hair it belongs to —
 * all of one that hangs off the trunk together, by the bone it begins at.
 */
export function carriersOf(skeleton: Skeleton, trunk: ArrayLike<number>): Uint16Array {
  const at = new Map<Object3D, number>(skeleton.bones.map((bone, n) => [bone, n]))
  return Uint16Array.from(skeleton.bones, (bone, n) => {
    if (trunk[n]) return 0
    let top = n
    for (let up = bone.parent; up; up = up.parent) {
      const above = at.get(up)
      if (above === undefined || trunk[above]) break
      top = above
    }
    return top + 1
  })
}

/**
 * How much of each drawn point of a garment its cloth moves, 0–255: the share of the point that is on
 * handles nothing holds. What the skin weights view shows as hanging free (`flags.ts › noteFreeCloth`) —
 * read off the handles, which are what moves, and not off the pins they were made from.
 */
function freeOf(rig: ClothRig): Uint8Array {
  const free = new Uint8Array(rig.near.length / NEAR)
  for (let i = 0; i < free.length; i += 1) {
    let share = 0
    for (let k = i * NEAR; k < i * NEAR + NEAR; k += 1) if (!rig.held[rig.near[k]]) share += rig.weights[k]
    free[i] = Math.round(255 * Math.min(1, Math.max(0, share)))
  }
  return free
}

/** A capsule as a solid: what is behind flat sides round its two ends. */
function solidFromCapsule(start: ArrayLike<number>, end: ArrayLike<number>, radius: number, directions: Float32Array): Solid {
  const sides = directions.length / 3
  const reach = new Float32Array(sides)
  for (let s = 0; s < sides; s += 1) {
    const a = start[0] * directions[s * 3] + start[1] * directions[s * 3 + 1] + start[2] * directions[s * 3 + 2]
    const b = end[0] * directions[s * 3] + end[1] * directions[s * 3 + 1] + end[2] * directions[s * 3 + 2]
    reach[s] = Math.max(a, b) + radius
  }
  return {
    directions,
    reach,
    centre: [(start[0] + end[0]) / 2, (start[1] + end[1]) / 2, (start[2] + end[2]) / 2],
    radius: Math.hypot(end[0] - start[0], end[1] - start[1], end[2] - start[2]) / 2 + radius,
  }
}

/** On a phone or a tablet the skin under the cloth is known by points this much further apart. */
const LIGHT_SKIN = 1.4
/** Whether this is a phone or a tablet: worked by a finger. */
const byFinger = () =>
  typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches

/** Builds the cloth for `config` over the loaded `root` (a GLB's scene, or the Studio's preview). */
export function createClothRuntime(
  root: Object3D,
  config: OutfitConfig,
  // z3d: how the cloth meets the skin (`runtime.ts › SkinContact`).
  contact: SkinContact = 'automatic',
): OutfitRuntime {
  const light = contact === 'light' || (contact !== 'full' && byFinger())
  const clothGarments = config.garments.filter(
    (garment) => garment.attach === 'cloth' && garment.cloth,
  )
  const none: OutfitRuntime = {
    step: () => {},
    reset: () => {},
    sync: () => {},
    cloths: 0,
    dispose: () => {},
  }
  if (clothGarments.length === 0) return none

  root.updateMatrixWorld(true)
  const rootScale = new Vector3().setFromMatrixScale(root.matrixWorld).x || 1
  /** Scene units in a metre. */
  const metre = rootScale / config.metersPerUnit
  const m = new Matrix4()

  /*
   * THE SOLIDS: each bone's hull, and a capsule only for a bone that has no hull (they are the same
   * skin twice). The small ones first and the large last: where a hand presses cloth against a hip it
   * is the hip the cloth stays out of.
   */
  const directions = solidDirections(SIDES)
  const hulled = new Set(config.colliders.filter((collider) => collider.shape === 'hull').map((collider) => collider.bone))
  const found: Array<{ bone: Object3D; shape: Solid; size: number }> = []
  for (const collider of config.colliders) {
    if (collider.shape === 'capsule' && hulled.has(collider.bone)) continue
    const bone = root.getObjectByName(collider.bone)
    if (!bone) continue
    const shape = collider.shape === 'hull' ? solidFromPoints(collider.points.flat(), directions) : solidFromCapsule(collider.start, collider.end, collider.radius, directions)
    found.push({ bone, shape, size: shape.radius * scaleOf(bone.matrixWorld.elements, 0) })
  }
  found.sort((a, b) => a.size - b.size)
  const solidBones = found.map(({ bone }) => bone)
  const shapes = found.map(({ shape }) => shape)
  const solidsNow = new Float32Array(shapes.length * 16)

  const trunkNames = config.body.trunk ? new Set(config.body.trunk) : null
  const ofTrunk = (bone: Object3D) => (trunkNames ? trunkNames.has(bone.name) : TRUNK_NAME.test(bone.name) && !LIMB_NAME.test(bone.name))

  /*
   * WHAT IS WORN: every cloth garment's meshes, and those of the garments one of them is worn over, as
   * they were bound — with the handles of the ones that are cloth.
   */
  const worn = new Map<string, Array<Worn>>()
  /** The meshes of a garment hung whole from one bone (`rigid`): no skin, they go where the bone goes. */
  const hung = new Map<string, Array<Mesh>>()
  const under = new Set(clothGarments.flatMap((garment) => garment.over ?? []))
  for (const garment of config.garments) {
    const isCloth = clothGarments.includes(garment)
    if (!isCloth && !under.has(garment.mesh)) continue
    if (!isCloth) {
      const plain: Array<Mesh> = []
      root.getObjectByName(garment.mesh)?.traverse((child) => {
        if ((child as Mesh).isMesh && !isSkinned(child) && !child.userData?.outfitPreview) plain.push(child as Mesh)
      })
      hung.set(garment.mesh, plain)
    }
    // Each part by its own name; a part a GLB split into several meshes (one per material) keeps its
    // pins only on the first.
    const meshes: Array<{ skinned: SkinnedMesh; pins: ReadonlyArray<number> }> = []
    const seen = new Set<SkinnedMesh>()
    for (const part of garment.parts) {
      let first = true
      root.getObjectByName(part.mesh)?.traverse((child) => {
        if (!isSkinned(child) || child.userData?.outfitPreview || seen.has(child)) return
        seen.add(child)
        meshes.push({ skinned: child, pins: first ? (part.pinnedVertices ?? []) : [] })
        first = false
      })
    }
    root.getObjectByName(garment.mesh)?.traverse((child) => {
      if (!isSkinned(child) || child.userData?.outfitPreview || seen.has(child)) return
      seen.add(child)
      meshes.push({ skinned: child, pins: [] })
    })
    const list: Array<Worn> = []
    for (const { skinned, pins } of meshes) {
      const source = skinned.geometry
      const position = source.getAttribute('position')
      const skinIndex = source.getAttribute('skinIndex')
      const skinWeight = source.getAttribute('skinWeight')
      if (!position || !skinIndex || !skinWeight || position.count < 3) continue
      const skeleton = skinned.skeleton
      skeleton.update()

      // The garment as it was bound: the space its bones' rest is measured in.
      const total = position.count
      const points = new Float32Array(total * 3)
      const bind = skinned.bindMatrix.elements
      for (let i = 0; i < total; i += 1) {
        const x = position.getX(i)
        const y = position.getY(i)
        const z = position.getZ(i)
        points[i * 3] = bind[0] * x + bind[4] * y + bind[8] * z + bind[12]
        points[i * 3 + 1] = bind[1] * x + bind[5] * y + bind[9] * z + bind[13]
        points[i * 3 + 2] = bind[2] * x + bind[6] * y + bind[10] * z + bind[14]
      }
      const bones = new Uint16Array(total * 4)
      const shares = new Float32Array(total * 4)
      for (let i = 0; i < total; i += 1) {
        let sum = 0
        for (let k = 0; k < 4; k += 1) {
          const share = Math.max(0, skinWeight.getComponent(i, k))
          bones[i * 4 + k] = share > 0 ? skinIndex.getComponent(i, k) : 0
          shares[i * 4 + k] = share
          sum += share
        }
        if (sum > 0) for (let k = 0; k < 4; k += 1) shares[i * 4 + k] /= sum
        else shares[i * 4] = 1
      }

      // Scene units in one of the garment's own: what its bones scale it by, as they stand.
      let lead = 0
      for (let k = 1; k < 4; k += 1) if (shares[k] > shares[lead]) lead = k
      const unit = scaleOf(skeleton.boneMatrices!, bones[lead] * 16) || 1
      let rig: ClothRig | null = null
      if (isCloth) {
        const pinned = new Uint8Array(total)
        for (const i of pins) if (i < total) pinned[i] = 1
        // What the garment's rule holds, kept for the brush and the skin weights view to show.
        setRuleHeld(skinned, pinned.slice())
        // Painted (`cloth-freedom.ts`): the brush has the last word — Hold holds, Free lets go of what the rule held.
        const freedom = freedomOf(source)
        if (freedom) for (let i = 0; i < Math.min(total, freedom.length); i += 1) pinned[i] = heldPoint(freedom[i], pinned[i] === 1) ? 1 : 0
        const trunk = Uint8Array.from(skeleton.bones, (bone) => (ofTrunk(bone) ? 1 : 0))
        rig = buildClothRig(points, bones, shares, pinned, { spacing: (SPACING * metre) / unit, most: HANDLES_MOST, trunk, carrier: carriersOf(skeleton, trunk) })
        // Nothing on it is free: it is a skinned garment, and stays one.
        if (rig.count < 3 || !rig.held.includes(0)) rig = null
      }
      list.push({ skinned, points, bones, shares, unit, rig })
    }
    worn.set(garment.mesh, list)
  }

  /*
   * A GARMENT WORN OVER ANOTHER STAYS OUT OF IT TOO (`over`). The points of the garment under that the
   * body holds — all of one that is skinned, the held part of one that is cloth — are added to the
   * solid of the bone that carries each most (a garment hung whole from one bone, to that bone's), so
   * the solids a coat's cloth is kept out of are the body WITH its shorts on. Before this the coat was kept off the skin alone, and where it was pressed to
   * the body (lying on a body face down) the shorts under it showed through its back.
   *
   * It costs nothing a frame: the solids are the same number, a little larger. What it does not do: the
   * part of a garment under that is itself loose cloth (a skirt's hem under a coat) moves on its own
   * and belongs to no bone, so the coat is not kept off that.
   */
  const solidOf = new Map<Object3D, number>()
  solidBones.forEach((bone, c) => {
    if (!solidOf.has(bone)) solidOf.set(bone, c)
  })
  const shapesOver = (names: ReadonlyArray<string>): Array<Solid> => {
    const more: Array<Array<number>> = shapes.map(() => [])
    for (const name of names) {
      for (const { skinned, points, bones, shares, rig } of worn.get(name) ?? []) {
        const skeleton = skinned.skeleton
        // By bone of this garment's skeleton: the solid its points go to, and the way into that solid's space.
        const into = new Map<number, { solid: number; e: ArrayLike<number> } | null>()
        for (let i = 0; i < points.length / 3; i += 1) {
          if (rig) {
            let held = true
            for (let k = i * 4; k < i * 4 + 4; k += 1) if (rig.weights[k] > 0 && !rig.held[rig.near[k]]) held = false
            if (!held) continue
          }
          let lead = i * 4
          for (let k = i * 4 + 1; k < i * 4 + 4; k += 1) if (shares[k] > shares[lead]) lead = k
          let to = into.get(bones[lead])
          if (to === undefined) {
            // A bone with no solid of its own (a twist bone, a finger): the nearest above it that has one.
            let bone: Object3D | null = skeleton.bones[bones[lead]] ?? null
            while (bone && !solidOf.has(bone)) bone = bone.parent
            const at = bone ? skeleton.bones.indexOf(bone as Bone) : -1
            to = bone && at >= 0 ? { solid: solidOf.get(bone)!, e: skeleton.boneInverses[at].elements } : null
            into.set(bones[lead], to)
          }
          if (!to) continue
          const { e } = to
          const x = points[i * 3]
          const y = points[i * 3 + 1]
          const z = points[i * 3 + 2]
          more[to.solid].push(e[0] * x + e[4] * y + e[8] * z + e[12], e[1] * x + e[5] * y + e[9] * z + e[13], e[2] * x + e[6] * y + e[10] * z + e[14])
        }
      }
      for (const mesh of hung.get(name) ?? []) {
        // Hung from a bone: its points are that bone's, or the nearest one's above it that has a solid.
        let bone: Object3D | null = mesh.parent
        while (bone && !solidOf.has(bone)) bone = bone.parent
        const position = mesh.geometry.getAttribute('position')
        if (!bone || !position) continue
        const e = m.copy(bone.matrixWorld).invert().multiply(mesh.matrixWorld).elements
        const list = more[solidOf.get(bone)!]
        for (let i = 0; i < position.count; i += 1) {
          const x = position.getX(i)
          const y = position.getY(i)
          const z = position.getZ(i)
          list.push(e[0] * x + e[4] * y + e[8] * z + e[12], e[1] * x + e[5] * y + e[9] * z + e[13], e[2] * x + e[6] * y + e[10] * z + e[14])
        }
      }
    }
    return shapes.map((shape, c) => (more[c].length > 0 ? solidWith(shape, more[c]) : shape))
  }

  /* THE ARMS each garment's skeleton has (2026-12-22, `cloth-arms.ts`): read once a skeleton. */
  const armsOf = new Map<Skeleton, BodyArms | null>()
  const armsFor = (skeleton: Skeleton) => {
    let known = armsOf.get(skeleton)
    if (known === undefined) {
      const arms = findClothArms(skeleton.bones, metre)
      known = arms ? { arms, now: new Float32Array(arms.count * PROBE) } : null
      armsOf.set(skeleton, known)
    }
    return known
  }

  /* THE CLOTHS. */
  const parts: Array<Part> = []
  /** Those that move the skin the cloths meet. */
  const bodySkeletons = new Set<Skeleton>()
  const wornMeshes = new Set<Object3D>(
    [...worn.values()].flatMap((list) => list.map(({ skinned }) => skinned)),
  )
  for (const garment of config.garments) {
    root.getObjectByName(garment.mesh)?.traverse((child) => {
      if (isSkinned(child)) wornMeshes.add(child)
    })
  }
  /** What of a garment under another is there to be met: where it was last drawn, for one that is cloth. */
  const metUnder = (name: string): Array<WornUnder> =>
    (worn.get(name) ?? []).flatMap((entry): Array<WornUnder> => {
      if (!entry.rig) return [{ ...entry, drawn: null }]
      const smooth = parts.find(
        (part) => part.skinned === entry.skinned,
      )?.smooth
      return smooth
        ? [
            {
              ...entry,
              drawn: () => ({ at: smooth.scene, normal: smooth.sceneNormal }),
            },
          ]
        : []
    })
  const places = new Float32Array(HANDLES_MOST * 3)
  for (const garment of clothGarments) {
    const solids = garment.over?.length ? shapesOver(garment.over) : shapes
    for (const { skinned, unit, rig, points, bones, shares } of worn.get(
      garment.mesh,
    ) ?? []) {
      if (!rig) continue
      const source = skinned.geometry
      const skeleton = skinned.skeleton
      const cloth = garment.cloth!

      // The handles the arms stay outside of, by where the bones were as the garment was made.
      const bodyArms = armsFor(skeleton)
      const under = bodyArms
        ? underArms(rig, skeleton.bones, bodyArms.arms, (bone) => {
            const at = skeleton.bones.indexOf(bone as Bone)
            return at < 0 ? null : new Vector3().setFromMatrixPosition(m.copy(skeleton.boneInverses[at]).invert())
          })
        : null

      /*
       * THE SKIN IT LIES ON, AND WHAT LIES ON IT (2026-12-27, `cloth-skin.ts`): the body itself, for the
       * handles and for each point drawn. A robe is not tied to the arms: they are outside it, and have
       * their own say (`cloth-arms.ts`); a sleeve is, to its own.
       */
      const limbOf = carriersOf(
        skeleton,
        Uint8Array.from(skeleton.bones, (bone) => (ofTrunk(bone) ? 1 : 0)),
      )
      const armLimbs = new Set<number>()
      if (bodyArms)
        skeleton.bones.forEach(
          (bone, b) =>
            bodyArms.arms.arms.some((arm) => arm.upper === bone) &&
            armLimbs.add(limbOf[b]),
        )
      const sleeve = new Uint8Array(rig.count)
      for (let k = 0, n = 0; n < rig.count; n += 1) {
        let share = 0
        for (; k < n * CARRIED + CARRIED; k += 1)
          if (rig.shares[k] > 0 && armLimbs.has(limbOf[rig.bones[k]]))
            share += rig.shares[k]
        if (share > SLEEVE) sleeve[n] = 1
      }
      const barred = (n: number, limb: number) =>
        under !== null && armLimbs.has(limb) && sleeve[n] === 0
      const on = contact === 'off' ? { under: null, over: null, skeletons: [] } : wornOn(
        root,
        config,
        { skinned, points, bones, shares, unit },
        wornMeshes,
        (garment.over ?? []).flatMap(metUnder),
        limbOf,
        (limb) => armLimbs.has(limb),
        metre / unit,
        light ? LIGHT_SKIN : 1,
      )
      for (const moved of on.skeletons) bodySkeletons.add(moved)
      const ties: Array<ClothTies> = []
      if (on.over)
        ties.push(
          tieTo(on.over, rig.rest, (OVER_WITHIN * metre) / unit, barred),
        )
      if (on.under)
        ties.push(
          tieTo(on.under, rig.rest, (SKIN_WITHIN * metre) / unit, barred),
        )

      // The game engines' method (2026-12-17, `cloth-xpbd.ts`), with each handle's painted freedom.
      const sim = createXpbdSim(
        rig,
        {
          metre,
          stiffness: cloth.stiffness,
          bending: cloth.bending,
          damping: cloth.damping,
          friction: cloth.friction,
          gravity: cloth.gravity,
          g: config.physics.gravity,
          maxDistance: cloth.maxDistance * rootScale,
        },
        solids,
        unit,
        handleFreedom(rig, freedomOf(source)),
        bodyArms && under
          ? {
              under,
              solids: Uint8Array.from(solidBones, (bone) =>
                isLowerArm(bodyArms.arms, bone) ? 1 : 0,
              ),
              count: bodyArms.arms.count,
            }
          : null,
        on.under
          ? {
              ties,
              solids: Uint8Array.from(solidBones, () => 1),
            }
          : null,
      )
      // Where each handle was fitted against each solid: both as the body was bound.
      solidBones.forEach((bone, c) => {
        const at = skeleton.bones.indexOf(bone as Bone)
        // A solid on a bone this garment's skeleton does not have: as the two stand now.
        const into = at >= 0 ? skeleton.boneInverses[at].elements : m.copy(bone.matrixWorld).invert().elements
        for (let n = 0; n < rig.count; n += 1) {
          let x = rig.rest[n * 3]
          let y = rig.rest[n * 3 + 1]
          let z = rig.rest[n * 3 + 2]
          if (at < 0) {
            // Carried to the scene by its own bones first.
            let sx = 0
            let sy = 0
            let sz = 0
            for (let k = n * CARRIED; k < n * CARRIED + CARRIED; k += 1) {
              const share = rig.shares[k]
              if (share <= 0) continue
              const b = rig.bones[k] * 16
              const e = skeleton.boneMatrices!
              sx += share * (e[b] * x + e[b + 4] * y + e[b + 8] * z + e[b + 12])
              sy += share * (e[b + 1] * x + e[b + 5] * y + e[b + 9] * z + e[b + 13])
              sz += share * (e[b + 2] * x + e[b + 6] * y + e[b + 10] * z + e[b + 14])
            }
            x = sx
            y = sy
            z = sz
          }
          places[n * 3] = into[0] * x + into[4] * y + into[8] * z + into[12]
          places[n * 3 + 1] = into[1] * x + into[5] * y + into[9] * z + into[13]
          places[n * 3 + 2] = into[2] * x + into[6] * y + into[10] * z + into[14]
        }
        // The garment's units in one of the solid's own: `into` leaves the garment's space, or the scene's.
        const own = scaleOf(into, 0)
        sim.fit(c, places, own > 1e-20 ? 1 / own / (at >= 0 ? 1 : unit) : 1)
      })

      /* THE COPY THAT IS DRAWN: the garment's own mesh, skinned to its handles. */
      const geometry = new BufferGeometry()
      for (const name of Object.keys(source.attributes)) {
        if (name !== 'skinIndex' && name !== 'skinWeight') geometry.setAttribute(name, source.getAttribute(name))
      }
      geometry.setIndex(source.index)
      for (const group of source.groups) geometry.addGroup(group.start, group.count, group.materialIndex)
      geometry.morphAttributes = source.morphAttributes
      geometry.morphTargetsRelative = source.morphTargetsRelative
      /*
       * SMOOTH DRAWING (2026-12-17, `cloth-draw.ts`, chosen in the Outfit tab): each point put on the
       * triangles of handles under it, its place written here each frame — the copy is then skinned to
       * one still bone after the handles. Not for a mesh with shape keys: they move its points themselves.
       */
      const smooth =
        clothDraw() === 'smooth' && !source.morphAttributes.position?.length
          ? createSmoothDraw(rig, points, boundNormals(source.getAttribute('normal') as BufferAttribute | undefined, skinned.bindMatrix.elements))
          : null
      if (smooth) {
        geometry.setAttribute('position', new BufferAttribute(smooth.position, 3).setUsage(DynamicDrawUsage))
        if (smooth.normal) geometry.setAttribute('normal', new BufferAttribute(smooth.normal, 3).setUsage(DynamicDrawUsage))
        const still = new Uint16Array(smooth.position.length / 3 * 4).fill(rig.count)
        const whole = new Float32Array(still.length)
        for (let k = 0; k < whole.length; k += 4) whole[k] = 1
        geometry.setAttribute('skinIndex', new BufferAttribute(still, 4))
        geometry.setAttribute('skinWeight', new BufferAttribute(whole, 4))
      } else {
        geometry.setAttribute('skinIndex', new BufferAttribute(Uint16Array.from(rig.near), 4))
        geometry.setAttribute('skinWeight', new BufferAttribute(rig.weights, 4))
      }
      const handleBones = Array.from({ length: rig.count + (smooth ? 1 : 0) }, (_, n) => {
        const bone = new Bone()
        bone.name = `${skinned.name}__handle_${n}`
        bone.matrixAutoUpdate = false
        bone.matrixWorldAutoUpdate = false
        return bone
      })
      const handles = new HandleSkeleton(
        handleBones,
        handleBones.map((_, n) => (n < rig.count ? new Matrix4().makeTranslation(-rig.rest[n * 3], -rig.rest[n * 3 + 1], -rig.rest[n * 3 + 2]) : new Matrix4())),
      )
      const preview = new SkinnedMesh(geometry, skinned.material as Material | Array<Material>)
      preview.name = `${skinned.name}__cloth`
      preview.frustumCulled = false
      preview.castShadow = skinned.castShadow
      preview.receiveShadow = skinned.receiveShadow
      preview.renderOrder = skinned.renderOrder
      if (skinned.morphTargetInfluences) preview.morphTargetInfluences = skinned.morphTargetInfluences
      if (skinned.morphTargetDictionary) preview.morphTargetDictionary = skinned.morphTargetDictionary
      preview.userData = { outfitPreview: true, viewerHelper: true }
      preview.matrixAutoUpdate = false
      preview.bind(handles, skinned.bindMatrix)
      root.add(preview)
      skinned.visible = false
      // Off only while its cloth copy is drawn: shown to the Hierarchy and to exports (see `markClothCopy`).
      markClothCopy(skinned, preview)
      noteFreeCloth(skinned, freeOf(rig))

      const used = new Set<number>()
      for (let k = 0; k < rig.shares.length; k += 1) if (rig.shares[k] > 0) used.add(rig.bones[k])
      parts.push({
        garment: garment.mesh,
        arms: under ? bodyArms : null,
        skinned,
        preview,
        handles,
        rig,
        sim,
        used: Uint16Array.from(used),
        boneTurn: new Float32Array(skeleton.bones.length * 4),
        base: new Float32Array(rig.count * 3),
        carriedTurn: new Float32Array(rig.count * 4),
        scale: unit,
        smooth,
        skins: ties.map(({ skin }) => skin),
        cover: null,
      })
      const part = parts[parts.length - 1]
      if (smooth)
        part.cover = createClothCover(
          rig,
          points,
          skinned.geometry.index?.array ?? null,
          ties,
          metre / unit,
          () => part.scale,
          sim.pressed ?? null,
          light ? COVER_LIGHT : COVER_MOST,
        )
    }
  }
  if (parts.length === 0) return none

  // The garments' own, and the body's: each mesh of a GLB has its own, and the cloth meets the skin where it is NOW.
  const skeletons = [...new Set([...parts.map((part) => part.skinned.skeleton), ...bodySkeletons])]
  const travel = new Vector3()
  /** How high the ground is in the scene now, where the config has one: the root's own height and the config's above it. */
  const rootUp = new Vector3().setFromMatrixScale(root.matrixWorld).y || 1
  const groundNow = () => (config.physics.ground === undefined ? -Infinity : root.matrixWorld.elements[13] + config.physics.ground * rootUp + travel.y)

  /** Reads where the body's bones carry every handle now, and where the solids are. */
  const carry = () => {
    root.updateMatrixWorld(true)
    for (const skeleton of skeletons) skeleton.update()
    solidBones.forEach((bone, c) => {
      solidsNow.set(bone.matrixWorld.elements, c * 16)
      solidsNow[c * 16 + 12] += travel.x
      solidsNow[c * 16 + 13] += travel.y
      solidsNow[c * 16 + 14] += travel.z
    })
    for (const entry of armsOf.values()) entry?.arms.read(entry.now, travel)
    for (const part of parts) {
      const { rig, boneTurn, base, carriedTurn } = part
      const e = part.skinned.skeleton.boneMatrices!
      for (let u = 0; u < part.used.length; u += 1) {
        const scale = turnOf(e, part.used[u] * 16, boneTurn, part.used[u] * 4)
        if (u === 0) part.scale = scale || 1
      }
      for (let n = 0; n < rig.count; n += 1) {
        const rx = rig.rest[n * 3]
        const ry = rig.rest[n * 3 + 1]
        const rz = rig.rest[n * 3 + 2]
        let x = 0
        let y = 0
        let z = 0
        let qx = 0
        let qy = 0
        let qz = 0
        let qw = 0
        for (let k = n * CARRIED; k < n * CARRIED + CARRIED; k += 1) {
          const share = rig.shares[k]
          if (share <= 0) continue
          const b = rig.bones[k] * 16
          x += share * (e[b] * rx + e[b + 4] * ry + e[b + 8] * rz + e[b + 12])
          y += share * (e[b + 1] * rx + e[b + 5] * ry + e[b + 9] * rz + e[b + 13])
          z += share * (e[b + 2] * rx + e[b + 6] * ry + e[b + 10] * rz + e[b + 14])
          // The bones' turns, blended: each the same way round as those before it.
          const t = rig.bones[k] * 4
          const way = qx * boneTurn[t] + qy * boneTurn[t + 1] + qz * boneTurn[t + 2] + qw * boneTurn[t + 3] < 0 ? -share : share
          qx += way * boneTurn[t]
          qy += way * boneTurn[t + 1]
          qz += way * boneTurn[t + 2]
          qw += way * boneTurn[t + 3]
        }
        const size = Math.hypot(qx, qy, qz, qw)
        if (size > 1e-9) {
          qx /= size
          qy /= size
          qz /= size
          qw /= size
        } else {
          qx = 0
          qy = 0
          qz = 0
          qw = 1
        }
        base[n * 3] = x + travel.x
        base[n * 3 + 1] = y + travel.y
        base[n * 3 + 2] = z + travel.z
        carriedTurn[n * 4] = qx
        carriedTurn[n * 4 + 1] = qy
        carriedTurn[n * 4 + 2] = qz
        carriedTurn[n * 4 + 3] = qw
      }
    }
  }

  /** Puts every handle of one where the solver has it: its bone's matrix, and the one the mesh is drawn with. */
  const draw = (part: Part, delta: number) => {
    const { rig, sim, carriedTurn, handles } = part
    // The skeleton swaps this array for a larger one when it makes its texture: asked for each time.
    const out = handles.boneMatrices!
    const s = part.scale
    for (let n = 0; n < rig.count; n += 1) {
      // Its whole turn: as the bones carry it, then as the cloth has turned from there.
      const ax = sim.turn[n * 4]
      const ay = sim.turn[n * 4 + 1]
      const az = sim.turn[n * 4 + 2]
      const aw = sim.turn[n * 4 + 3]
      const bx = carriedTurn[n * 4]
      const by = carriedTurn[n * 4 + 1]
      const bz = carriedTurn[n * 4 + 2]
      const bw = carriedTurn[n * 4 + 3]
      const x = ax * bw + aw * bx + ay * bz - az * by
      const y = ay * bw + aw * by + az * bx - ax * bz
      const z = az * bw + aw * bz + ax * by - ay * bx
      const w = aw * bw - ax * bx - ay * by - az * bz
      const e0 = (1 - 2 * (y * y + z * z)) * s
      const e1 = 2 * (x * y + w * z) * s
      const e2 = 2 * (x * z - w * y) * s
      const e4 = 2 * (x * y - w * z) * s
      const e5 = (1 - 2 * (x * x + z * z)) * s
      const e6 = 2 * (y * z + w * x) * s
      const e8 = 2 * (x * z + w * y) * s
      const e9 = 2 * (y * z - w * x) * s
      const e10 = (1 - 2 * (x * x + y * y)) * s
      const px = sim.at[n * 3] - travel.x
      const py = sim.at[n * 3 + 1] - travel.y
      const pz = sim.at[n * 3 + 2] - travel.z
      const bone = handles.bones[n].matrixWorld.elements
      bone[0] = e0
      bone[1] = e1
      bone[2] = e2
      bone[4] = e4
      bone[5] = e5
      bone[6] = e6
      bone[8] = e8
      bone[9] = e9
      bone[10] = e10
      bone[12] = px
      bone[13] = py
      bone[14] = pz
      // Bone × its rest undone: the same turn, from where the handle rests.
      const rx = rig.rest[n * 3]
      const ry = rig.rest[n * 3 + 1]
      const rz = rig.rest[n * 3 + 2]
      const o = n * 16
      out[o] = e0
      out[o + 1] = e1
      out[o + 2] = e2
      out[o + 3] = 0
      out[o + 4] = e4
      out[o + 5] = e5
      out[o + 6] = e6
      out[o + 7] = 0
      out[o + 8] = e8
      out[o + 9] = e9
      out[o + 10] = e10
      out[o + 11] = 0
      out[o + 12] = px - (e0 * rx + e4 * ry + e8 * rz)
      out[o + 13] = py - (e1 * rx + e5 * ry + e9 * rz)
      out[o + 14] = pz - (e2 * rx + e6 * ry + e10 * rz)
      out[o + 15] = 1
    }
    // A garment moved with the gizmo is moved by its bind matrix: the copy goes with it.
    part.preview.bindMatrix.copy(part.skinned.bindMatrix)
    if (part.smooth) {
      // The still bone, then every point on its triangles.
      const o = rig.count * 16
      out.fill(0, o, o + 16)
      out[o] = 1
      out[o + 5] = 1
      out[o + 10] = 1
      out[o + 15] = 1
      part.smooth.update(
        sim.at,
        travel,
        out,
        part.preview.bindMatrix,
        part.cover ? (scene) => part.cover!.settle(scene, travel, delta) : null,
      )
      part.preview.geometry.getAttribute('position').needsUpdate = true
      const normal = part.preview.geometry.getAttribute('normal')
      if (normal && part.smooth.normal) normal.needsUpdate = true
    }
    if (handles.boneTexture) handles.boneTexture.needsUpdate = true
  }

  const reset = (options: { travel?: Vector3 } = {}) => {
    if (options.travel) travel.copy(options.travel)
    carry()
    const ground = groundNow()
    // One garment after another: one worn over another meets it where it has just been drawn.
    for (const part of parts) {
      for (const skin of part.skins) skin.pose(travel, true)
      part.cover?.forget()
      part.sim.reset(
        part.base,
        part.carriedTurn,
        solidsNow,
        ground,
        part.arms?.now,
      )
      draw(part, 0)
    }
  }

  const step = (delta: number, options: { travel?: Vector3 } = {}) => {
    if (options.travel) travel.copy(options.travel)
    carry()
    const ground = groundNow()
    for (const part of parts) {
      for (const skin of part.skins) skin.pose(travel, false)
      part.sim.step(
        delta,
        part.base,
        part.carriedTurn,
        solidsNow,
        ground,
        part.arms?.now,
      )
      draw(part, delta)
    }
  }

  reset()

  return {
    step,
    reset,
    // The drawn copies are skinned meshes: three.js reads where their points are itself (`getVertexPosition`).
    sync: () => {},
    cloths: parts.length,
    // z3d: what each part is doing, for z3d's tools (`agent.ts`). Reads only; changes nothing.
    describe: () =>
      parts.map((part): OutfitPartStatus => {
        const { rig, sim, base } = part
        let held = 0
        let free = 0
        let most = 0
        let sum = 0
        for (let n = 0; n < rig.count; n += 1) {
          if (rig.held[n]) {
            held += 1
            continue
          }
          const away = Math.hypot(sim.at[n * 3] - base[n * 3], sim.at[n * 3 + 1] - base[n * 3 + 1], sim.at[n * 3 + 2] - base[n * 3 + 2]) / metre
          free += 1
          most = Math.max(most, away)
          sum += away
        }
        return {
          garment: part.garment,
          mesh: part.skinned.name,
          points: rig.near.length / NEAR,
          handles: rig.count,
          held,
          free,
          smooth: part.smooth !== null,
          swing: free > 0 ? sum / free : 0,
          swingMost: most,
        }
      }),
    dispose: () => {
      for (const part of parts) {
        part.preview.removeFromParent()
        part.preview.geometry.dispose()
        part.handles.dispose()
        unmarkClothCopy(part.skinned)
        noteFreeCloth(part.skinned, null)
      }
    },
  }
}
