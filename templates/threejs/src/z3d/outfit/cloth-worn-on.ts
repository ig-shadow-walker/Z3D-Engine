import {
  Matrix4,
  Vector3,
  type BufferAttribute,
  type Object3D,
  type Skeleton,
  type SkinnedMesh,
  type Bone,
} from 'three/webgpu'
import { boundNormals } from './cloth-draw'
import { buildClothSkin, type ClothSkin, type SkinSource } from './cloth-skin'
import { lyingOver, type LayerMesh } from './cloth-layers'
import type { OutfitConfig } from './config'

/**
 * WHAT A GARMENT IS WORN ON, AND WHAT IS WORN ON IT (2026-12-27) — the body in the loaded model as two
 * surfaces for the cloth (`cloth-skin.ts`): what of it lies under the garment (skin, a shirt, boots), and
 * what lies over it (belts, pouches, a cape: `cloth-layers.ts`).
 *
 * READ OFF THE MODEL AS IT WAS BOUND, whatever pose it is in, and once for a garment: the cloth is made
 * again for every change of its fabric, and the body under it is the same.
 */

/** How far apart the surface's points are (metres). */
const SPACING = 0.015
/** Skin further than this from the garment as it was made (metres) is left out: a skirt's hem swings, and a leg swings to meet it. */
const REACH = 0.3
/** What lies over a garment lies within this of it (metres). */
const OVER_REACH = 0.12

/** A garment's mesh as the cloth loader reads it: its points where it was bound, and their bones. */
export type WornMesh = {
  skinned: SkinnedMesh
  points: Float32Array
  bones: Uint16Array
  shares: Float32Array
  unit: number
}
/** A garment worn under the cloth: a mesh the bones move, or one that is cloth itself, and where that was last drawn. */
export type WornUnder = WornMesh & {
  drawn: (() => { at: Float32Array; normal: Float32Array | null }) | null
}

export type WornOn = {
  under: ClothSkin | null
  over: ClothSkin | null
  /** For each of the body's meshes, 1 for each point that lies over the garment. */
  lying: Map<SkinnedMesh, Uint8Array>
  /** Those whose bones move the two surfaces: to be brought up to date before each `pose`. The renderer does that only as it draws, after the cloth has run. */
  skeletons: Array<Skeleton>
}

const known = new WeakMap<object, { key: string; made: WornOn }>()

const isSkinned = (node: Object3D): node is SkinnedMesh =>
  (node as SkinnedMesh).isSkinnedMesh === true &&
  Boolean((node as SkinnedMesh).skeleton)

/** The body's meshes: those the config names, or where it names none that are there every skinned mesh that is no garment's. */
function bodyMeshes(
  root: Object3D,
  config: OutfitConfig,
  worn: ReadonlySet<Object3D>,
): Array<SkinnedMesh> {
  const names = new Set(config.body.meshes)
  const named: Array<SkinnedMesh> = []
  const others: Array<SkinnedMesh> = []
  root.traverse((node) => {
    if (
      !isSkinned(node) ||
      worn.has(node) ||
      node.userData?.outfitPreview ||
      node.userData?.viewerHelper
    )
      return
    others.push(node)
    if (names.has(node.name)) named.push(node)
  })
  return named.length > 0 ? named : others
}

/** The way from what `from` was bound in to what `to` was: read off a bone they share. Null with none. */
function between(from: Skeleton, to: Skeleton): Matrix4 | null {
  for (let b = 0; b < from.bones.length; b += 1) {
    const at = to.bones.indexOf(from.bones[b])
    if (at < 0 || !from.boneInverses[b] || !to.boneInverses[at]) continue
    return new Matrix4()
      .copy(to.boneInverses[at])
      .invert()
      .multiply(from.boneInverses[b])
  }
  return null
}

const isNothing = (matrix: Matrix4, size: number) =>
  matrix.elements.every(
    (value, i) =>
      Math.abs(value - (i % 5 === 0 ? 1 : 0)) <
      (i >= 12 && i < 15 ? 1e-4 * size : 1e-4),
  )

/** A mesh's normals worked out from its triangles, for one that has none. */
function normalsFrom(
  points: Float32Array,
  index: ArrayLike<number> | null,
): Float32Array {
  const out = new Float32Array(points.length)
  const corners = index ? index.length : points.length / 3
  const a = new Vector3()
  const b = new Vector3()
  const c = new Vector3()
  for (let f = 0; f + 2 < corners; f += 3) {
    const of = [0, 1, 2].map((k) => (index ? index[f + k] : f + k))
    a.fromArray(points, of[0] * 3)
    b.fromArray(points, of[1] * 3).sub(a)
    c.fromArray(points, of[2] * 3).sub(a)
    b.cross(c)
    for (const i of of) {
      out[i * 3] += b.x
      out[i * 3 + 1] += b.y
      out[i * 3 + 2] += b.z
    }
  }
  return out
}

/** Of point `i`'s four bones, where the one that carries most of it is. */
function leadAt(shares: Float32Array, i: number): number {
  let lead = i * 4
  for (let k = i * 4 + 1; k < i * 4 + 4; k += 1)
    if (shares[k] > shares[lead]) lead = k
  return lead
}

/** Each bone's line as it was bound: from its joint to the next one's, or to the middle of what it carries where it has no one next. */
function boneLines(
  skeleton: Skeleton,
  meshes: ReadonlyArray<LayerMesh>,
): Float32Array {
  const { bones, boneInverses } = skeleton
  const lines = new Float32Array(bones.length * 6)
  const joint = new Vector3()
  const matrix = new Matrix4()
  const place = (b: number) =>
    joint.setFromMatrixPosition(matrix.copy(boneInverses[b]).invert())
  const middle = new Float64Array(bones.length * 4)
  for (const { points, bone } of meshes) {
    for (let i = 0; i < bone.length; i += 1) {
      const m = bone[i] * 4
      for (let k = 0; k < 3; k += 1) middle[m + k] += points[i * 3 + k]
      middle[m + 3] += 1
    }
  }
  bones.forEach((bone, b) => {
    place(b).toArray(lines, b * 6)
    const next = bone.children
      .map((child) => bones.indexOf(child as Bone))
      .filter((at) => at >= 0)
    if (next.length === 1) place(next[0])
    else if (middle[b * 4 + 3] > 0)
      joint
        .set(middle[b * 4], middle[b * 4 + 1], middle[b * 4 + 2])
        .divideScalar(middle[b * 4 + 3])
    joint.toArray(lines, b * 6 + 3)
  })
  return lines
}

/**
 * The two surfaces for `garment`. `worn`: every garment's meshes, which are no part of the body.
 * `unders`: the garments it is worn over. `limbOf`: the limb of each bone of the garment's skeleton (0 for
 * the trunk), `isArm` whether one is an arm. `metre`: the garment's own units in a metre. `coarse`: this many times as far between points
 * (a phone).
 */
export function wornOn(
  root: Object3D,
  config: OutfitConfig,
  garment: WornMesh,
  worn: ReadonlySet<Object3D>,
  unders: ReadonlyArray<WornUnder>,
  limbOf: Uint16Array,
  isArm: (limb: number) => boolean,
  metre: number,
  coarse = 1,
): WornOn {
  const body = bodyMeshes(root, config, worn)
  const key =
    [...body, ...unders.map(({ skinned }) => skinned)]
      .map((mesh) => mesh.geometry.uuid)
      .join() +
    `|${coarse}|${unders.map(({ drawn }) => (drawn ? 'c' : 's')).join('')}`
  const cached = known.get(garment.skinned.geometry)
  // Cloth worn under is read where it was last drawn, which is another place each time the cloth is made.
  if (cached?.key === key && !unders.some(({ drawn }) => drawn))
    return cached.made

  const skeleton = garment.skinned.skeleton
  const bonesHere = new Map(skeleton.bones.map((bone, b) => [bone, b]))
  const byName = new Map(skeleton.bones.map((bone, b) => [bone.name, b]))
  const spacing = SPACING * metre * coarse

  /** A mesh in the garment's own space, its bones numbered as the garment's are and moved by its own. */
  const sourceOf = (
    mesh: SkinnedMesh,
    points: Float32Array,
    normals: Float32Array,
    bones: Uint16Array,
    shares: Float32Array,
  ) => {
    const into =
      mesh.skeleton === skeleton
        ? new Matrix4()
        : between(mesh.skeleton, skeleton)
    if (!into) return null
    const remap = mesh.skeleton.bones.map(
      (bone) => bonesHere.get(bone) ?? byName.get(bone.name) ?? 0,
    )
    let matrices = () => mesh.skeleton.boneMatrices! as ArrayLike<number>
    if (!isNothing(into, metre)) {
      const turn = new Matrix4().extractRotation(into)
      const v = new Vector3()
      for (let i = 0; i < points.length; i += 3) {
        v.fromArray(points, i).applyMatrix4(into).toArray(points, i)
        v.fromArray(normals, i).applyMatrix4(turn).toArray(normals, i)
      }
      const back = new Matrix4().copy(into).invert()
      const one = new Matrix4()
      const now = new Float32Array(mesh.skeleton.bones.length * 16)
      matrices = () => {
        for (let b = 0; b < mesh.skeleton.bones.length; b += 1)
          one
            .fromArray(mesh.skeleton.boneMatrices!, b * 16)
            .multiply(back)
            .toArray(now, b * 16)
        return now
      }
    }
    const limb = new Uint16Array(points.length / 3)
    for (let i = 0; i < limb.length; i += 1) {
      limb[i] = limbOf[remap[bones[leadAt(shares, i)]] ?? 0] ?? 0
    }
    return {
      remap,
      source: {
        points,
        normals,
        index: mesh.geometry.index?.array ?? null,
        skip: null,
        limb,
        carried: { matrices, bones, shares },
      } satisfies SkinSource,
    }
  }

  /* THE BODY as it was bound, in the garment's space. */
  const read = body.flatMap((mesh) => {
    const position = mesh.geometry.getAttribute('position')
    const skinIndex = mesh.geometry.getAttribute('skinIndex')
    const skinWeight = mesh.geometry.getAttribute('skinWeight')
    if (!position || !skinIndex || !skinWeight) return []
    mesh.skeleton.update()
    const total = position.count
    const points = new Float32Array(total * 3)
    const bones = new Uint16Array(total * 4)
    const shares = new Float32Array(total * 4)
    const v = new Vector3()
    for (let i = 0; i < total; i += 1) {
      v.fromBufferAttribute(position, i)
        .applyMatrix4(mesh.bindMatrix)
        .toArray(points, i * 3)
      let sum = 0
      for (let k = 0; k < 4; k += 1) {
        shares[i * 4 + k] = Math.max(0, skinWeight.getComponent(i, k))
        sum += shares[i * 4 + k]
        if (shares[i * 4 + k] > 0)
          bones[i * 4 + k] = skinIndex.getComponent(i, k)
      }
      if (sum > 0) for (let k = 0; k < 4; k += 1) shares[i * 4 + k] /= sum
      else shares[i * 4] = 1
    }
    const normals =
      boundNormals(
        mesh.geometry.getAttribute('normal') as BufferAttribute | undefined,
        mesh.bindMatrix.elements,
      ) ?? normalsFrom(points, mesh.geometry.index?.array ?? null)
    const made = sourceOf(mesh, points, normals, bones, shares)
    return made ? [{ mesh, ...made }] : []
  })

  /* WHAT OF IT LIES OVER THE GARMENT (`cloth-layers.ts`). */
  const layer = (
    points: Float32Array,
    index: ArrayLike<number> | null,
    bones: Uint16Array,
    shares: Float32Array,
    remap: ReadonlyArray<number> | null,
  ): LayerMesh => {
    const bone = new Uint16Array(points.length / 3)
    for (let i = 0; i < bone.length; i += 1) {
      const b = bones[leadAt(shares, i)]
      bone[i] = remap ? (remap[b] ?? 0) : b
    }
    return { points, index, bone, limb: bone.map((b) => limbOf[b] ?? 0) }
  }
  const layers = read.map(({ source, remap }) =>
    layer(
      source.points,
      source.index,
      source.carried.bones,
      source.carried.shares,
      remap,
    ),
  )
  const own = layer(
    garment.points,
    garment.skinned.geometry.index?.array ?? null,
    garment.bones,
    garment.shares,
    null,
  )
  const apart = lyingOver(
    layers,
    own,
    boneLines(skeleton, layers),
    isArm,
    metre,
  )
  read.forEach(({ source }, r) => ((source as SkinSource).skip = apart[r]))

  const beneath: Array<SkinSource> = read.map(({ source }) => source)
  for (const { skinned, points, bones, shares, drawn } of unders) {
    const normals =
      boundNormals(
        skinned.geometry.getAttribute('normal') as BufferAttribute | undefined,
        skinned.bindMatrix.elements,
      ) ?? normalsFrom(points, skinned.geometry.index?.array ?? null)
    const made = sourceOf(skinned, points.slice(), normals, bones, shares)
    if (made)
      beneath.push(drawn ? { ...made.source, carried: { drawn } } : made.source)
  }
  const under = buildClothSkin(beneath, spacing, garment.points, REACH * metre)
  const lying = read.flatMap(({ source }) => {
    const { skip } = source as SkinSource
    return skip
      ? [{ ...source, skip: skip.map((value) => (value ? 0 : 1)) }]
      : []
  })
  const over =
    under && lying.length > 0
      ? buildClothSkin(
          lying,
          spacing,
          garment.points,
          OVER_REACH * metre,
          under,
        )
      : null
  const made = {
    under,
    over,
    lying: new Map(
      read.flatMap(({ mesh }, r) =>
        apart[r] ? [[mesh, apart[r]] as const] : [],
      ),
    ),
    skeletons: [
      ...new Set(
        [...read.map(({ mesh }) => mesh), ...unders.map(({ skinned }) => skinned)].map(
          ({ skeleton }) => skeleton,
        ),
      ),
    ],
  }
  known.set(garment.skinned.geometry, { key, made })
  return made
}
