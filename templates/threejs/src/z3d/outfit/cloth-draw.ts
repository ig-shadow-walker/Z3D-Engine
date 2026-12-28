import { Matrix4 } from 'three/webgpu'
import type { ClothRig } from './cloth-rig'

/**
 * SMOOTH CLOTH DRAWING (Aryan, 2026-12-17: "the smoother drawing of the mesh") — how Unreal's Chaos
 * Cloth draws a garment from a coarser simulation ("mesh-to-mesh skinning"): each point of the garment
 * is tied to the TRIANGLES of handles under it — where in the triangle it lies, and how far off it, along
 * its normal — and is put back there each frame from where those handles are.
 *
 * WHY: the handles copy skins each point to its four nearest handles, each turned by a rotation guessed
 * from its neighbours. Where two neighbours' guesses differ the fabric between them creases or bulges,
 * and the drawn coat showed the handles as dents. A triangle's own shape needs no guess: a point on it
 * stays on it, and its fold and stretch come from where the three corners really are.
 *
 * Each point takes up to `TRIANGLES` triangles near it, blended by how near (so a point does not jump as
 * it passes from one to the next). A point with no triangle near (a strap the net is only a line along)
 * keeps the handles' skin. Its normal turns with the triangles.
 *
 * DRAWN THROUGH THE SAME COPY: the runtime gives the copy one extra bone that stays still and writes the
 * points here, so everything that reads a skinned mesh (the weights view, picking, the watch) reads it
 * unchanged.
 */

/** Triangles a point is drawn from, at most. */
const TRIANGLES = 3
/** A triangle of the net with a corner sharper than this (degrees) is not used: it turns too much. */
const SHARPEST = 18
/** A triangle is near a point within this many spacings of its edge. */
const NEAR_WITHIN = 0.75

export type SmoothDraw = {
  /** The copy's own points and normals, written each frame. */
  position: Float32Array
  normal: Float32Array | null
  /** How many points were tied to triangles (the rest keep the handles' skin). */
  tied: number
  /**
   * Writes every point. `at`: each handle where it is now, less `shift`. `handleMatrices`: the copy's
   * bone matrices as the handles' skin would draw it (16 each, the rig's space to the drawn one) — for
   * the points tied to no triangle. `bindMatrix`: the copy's, to take the result back into its own space.
   * `settle`: given every point in the scene before that, to move the ones it must (`cloth-cover.ts`).
   */
  update(
    at: ArrayLike<number>,
    shift: { x: number; y: number; z: number },
    handleMatrices: ArrayLike<number>,
    bindMatrix: Matrix4,
    settle?: ((scene: Float32Array) => void) | null,
  ): void
  /** Every point and its normal in the scene (less `shift`), as last drawn. */
  scene: Float32Array
  sceneNormal: Float32Array | null
}

/** Triangles of the net: three handles each joined to the other two, well shaped. */
function netTriangles(rig: ClothRig): Uint32Array {
  const linked: Array<Set<number>> = Array.from({ length: rig.count }, () => new Set())
  for (let e = 0; e < rig.edges.length; e += 2) {
    linked[rig.edges[e]].add(rig.edges[e + 1])
    linked[rig.edges[e + 1]].add(rig.edges[e])
  }
  const r = rig.rest
  const cosSharpest = Math.cos((SHARPEST * Math.PI) / 180)
  const corner = (a: number, b: number, c: number) => {
    const ux = r[b * 3] - r[a * 3]
    const uy = r[b * 3 + 1] - r[a * 3 + 1]
    const uz = r[b * 3 + 2] - r[a * 3 + 2]
    const vx = r[c * 3] - r[a * 3]
    const vy = r[c * 3 + 1] - r[a * 3 + 1]
    const vz = r[c * 3 + 2] - r[a * 3 + 2]
    const lu = Math.hypot(ux, uy, uz)
    const lv = Math.hypot(vx, vy, vz)
    return lu > 1e-12 && lv > 1e-12 ? (ux * vx + uy * vy + uz * vz) / (lu * lv) : 1
  }
  const out: Array<number> = []
  for (let a = 0; a < rig.count; a += 1) {
    for (const b of linked[a]) {
      if (b <= a) continue
      for (const c of linked[b]) {
        if (c <= b || !linked[a].has(c)) continue
        if (corner(a, b, c) > cosSharpest || corner(b, c, a) > cosSharpest || corner(c, a, b) > cosSharpest) continue
        out.push(a, b, c)
      }
    }
  }
  return Uint32Array.from(out)
}

/**
 * The smooth drawing of one garment mesh: `points` its points in the rig's space (three each, the
 * space `rig.rest` is in), `normals` its normals there or null, `skinned` the handles' skin of each
 * point (`rig.near`/`rig.weights`, four each). Null when the net has no triangles to draw from.
 */
export function createSmoothDraw(rig: ClothRig, points: Float32Array, normals: Float32Array | null): SmoothDraw | null {
  const triangles = netTriangles(rig)
  const triCount = triangles.length / 3
  if (triCount === 0) return null
  const total = points.length / 3
  const r = rig.rest

  /* EACH TRIANGLE AT REST: its corner, its two sides, its frame (side, across, normal) and its size. */
  const restFrame = new Float64Array(triCount * 9)
  const restSize = new Float64Array(triCount)
  const byHandle: Array<Array<number>> = Array.from({ length: rig.count }, () => [])
  for (let t = 0; t < triCount; t += 1) {
    const a = triangles[t * 3]
    const b = triangles[t * 3 + 1]
    const c = triangles[t * 3 + 2]
    const frame = frameOf(r[a * 3], r[a * 3 + 1], r[a * 3 + 2], r[b * 3], r[b * 3 + 1], r[b * 3 + 2], r[c * 3], r[c * 3 + 1], r[c * 3 + 2])
    for (let k = 0; k < 9; k += 1) restFrame[t * 9 + k] = frame[k]
    restSize[t] = frame[9]
    byHandle[a].push(t)
    byHandle[b].push(t)
    byHandle[c].push(t)
  }

  /* EACH POINT ON ITS TRIANGLES: where in each (two numbers), how far off it, and its share. */
  const slots = new Int32Array(total * TRIANGLES).fill(-1)
  const across = new Float32Array(total * TRIANGLES * 3)
  const shares = new Float32Array(total * TRIANGLES)
  const restNormal = normals ? new Float32Array(total * 3) : null
  const near = NEAR_WITHIN * rig.spacing
  let tied = 0
  const seen = new Set<number>()
  const best: Array<[number, number, number, number, number]> = []
  for (let i = 0; i < total; i += 1) {
    const x = points[i * 3]
    const y = points[i * 3 + 1]
    const z = points[i * 3 + 2]
    seen.clear()
    best.length = 0
    const handles = [rig.own[i]]
    for (let k = i * 4; k < i * 4 + 4; k += 1) if (rig.weights[k] > 0) handles.push(rig.near[k])
    for (const h of handles) {
      for (const t of byHandle[h] ?? []) {
        if (seen.has(t)) continue
        seen.add(t)
        const a = triangles[t * 3]
        const b = triangles[t * 3 + 1]
        const c = triangles[t * 3 + 2]
        const placed = placeOn(x, y, z, r, a, b, c)
        if (!placed) continue
        const [u, v, off, outside] = placed
        if (outside > near) continue
        // Nearest first: off its edge counts in full, off its face less (a lining, a pleat).
        best.push([t, u, v, off, outside + Math.abs(off) * 0.35])
      }
    }
    if (best.length === 0) continue
    best.sort((p, q) => p[4] - q[4])
    let sum = 0
    const kept = Math.min(TRIANGLES, best.length)
    for (let k = 0; k < kept; k += 1) {
      const [t, u, v, off, score] = best[k]
      const share = 1 / (score + 0.25 * rig.spacing) ** 2
      slots[i * TRIANGLES + k] = t
      across[(i * TRIANGLES + k) * 3] = u
      across[(i * TRIANGLES + k) * 3 + 1] = v
      across[(i * TRIANGLES + k) * 3 + 2] = off / restSize[t]
      shares[i * TRIANGLES + k] = share
      sum += share
    }
    for (let k = 0; k < kept; k += 1) shares[i * TRIANGLES + k] /= sum
    tied += 1
  }
  if (restNormal && normals) restNormal.set(normals)

  /* EACH FRAME: each triangle's corner, sides, normal (as long as it has grown) and turn from rest. */
  const corner = new Float64Array(triCount * 3)
  const sides = new Float64Array(triCount * 6)
  const lift = new Float64Array(triCount * 3)
  const turn = new Float64Array(triCount * 9)
  const position = new Float32Array(total * 3)
  const normal = normals ? new Float32Array(total * 3) : null
  const scene = new Float32Array(total * 3)
  const sceneNormal = normals ? new Float32Array(total * 3) : null
  const back = new Matrix4()

  const update: SmoothDraw['update'] = (
    at,
    shift,
    handleMatrices,
    bindMatrix,
    settle,
  ) => {
    const px = (n: number) => at[n * 3] - shift.x
    const py = (n: number) => at[n * 3 + 1] - shift.y
    const pz = (n: number) => at[n * 3 + 2] - shift.z
    for (let t = 0; t < triCount; t += 1) {
      const a = triangles[t * 3]
      const b = triangles[t * 3 + 1]
      const c = triangles[t * 3 + 2]
      const ax = px(a)
      const ay = py(a)
      const az = pz(a)
      const bx = px(b)
      const by = py(b)
      const bz = pz(b)
      const cx = px(c)
      const cy = py(c)
      const cz = pz(c)
      corner[t * 3] = ax
      corner[t * 3 + 1] = ay
      corner[t * 3 + 2] = az
      sides[t * 6] = bx - ax
      sides[t * 6 + 1] = by - ay
      sides[t * 6 + 2] = bz - az
      sides[t * 6 + 3] = cx - ax
      sides[t * 6 + 4] = cy - ay
      sides[t * 6 + 5] = cz - az
      const frame = frameOf(ax, ay, az, bx, by, bz, cx, cy, cz)
      // Its normal, as long as the triangle's size now: an offset grows and shrinks with the cloth.
      lift[t * 3] = frame[6] * frame[9]
      lift[t * 3 + 1] = frame[7] * frame[9]
      lift[t * 3 + 2] = frame[8] * frame[9]
      if (normal) {
        // Turn = now · restᵀ, both frames as three columns.
        const q = t * 9
        for (let row = 0; row < 3; row += 1) {
          for (let col = 0; col < 3; col += 1) {
            turn[q + col * 3 + row] =
              frame[row] * restFrame[q + col] + frame[3 + row] * restFrame[q + 3 + col] + frame[6 + row] * restFrame[q + 6 + col]
          }
        }
      }
    }
    for (let i = 0; i < total; i += 1) {
      let x = 0
      let y = 0
      let z = 0
      let nx = 0
      let ny = 0
      let nz = 0
      if (slots[i * TRIANGLES] < 0) {
        // Tied to no triangle: the handles' skin.
        const sx = points[i * 3]
        const sy = points[i * 3 + 1]
        const sz = points[i * 3 + 2]
        for (let k = i * 4; k < i * 4 + 4; k += 1) {
          const w = rig.weights[k]
          if (w <= 0) continue
          const o = rig.near[k] * 16
          x += w * (handleMatrices[o] * sx + handleMatrices[o + 4] * sy + handleMatrices[o + 8] * sz + handleMatrices[o + 12])
          y += w * (handleMatrices[o + 1] * sx + handleMatrices[o + 5] * sy + handleMatrices[o + 9] * sz + handleMatrices[o + 13])
          z += w * (handleMatrices[o + 2] * sx + handleMatrices[o + 6] * sy + handleMatrices[o + 10] * sz + handleMatrices[o + 14])
          if (normal && restNormal) {
            const rx = restNormal[i * 3]
            const ry = restNormal[i * 3 + 1]
            const rz = restNormal[i * 3 + 2]
            nx += w * (handleMatrices[o] * rx + handleMatrices[o + 4] * ry + handleMatrices[o + 8] * rz)
            ny += w * (handleMatrices[o + 1] * rx + handleMatrices[o + 5] * ry + handleMatrices[o + 9] * rz)
            nz += w * (handleMatrices[o + 2] * rx + handleMatrices[o + 6] * ry + handleMatrices[o + 10] * rz)
          }
        }
      } else {
        for (let k = 0; k < TRIANGLES; k += 1) {
          const slot = i * TRIANGLES + k
          const t = slots[slot]
          if (t < 0) break
          const w = shares[slot]
          const u = across[slot * 3]
          const v = across[slot * 3 + 1]
          const off = across[slot * 3 + 2]
          x += w * (corner[t * 3] + u * sides[t * 6] + v * sides[t * 6 + 3] + off * lift[t * 3])
          y += w * (corner[t * 3 + 1] + u * sides[t * 6 + 1] + v * sides[t * 6 + 4] + off * lift[t * 3 + 1])
          z += w * (corner[t * 3 + 2] + u * sides[t * 6 + 2] + v * sides[t * 6 + 5] + off * lift[t * 3 + 2])
          if (normal && restNormal) {
            const q = t * 9
            const rx = restNormal[i * 3]
            const ry = restNormal[i * 3 + 1]
            const rz = restNormal[i * 3 + 2]
            nx += w * (turn[q] * rx + turn[q + 3] * ry + turn[q + 6] * rz)
            ny += w * (turn[q + 1] * rx + turn[q + 4] * ry + turn[q + 7] * rz)
            nz += w * (turn[q + 2] * rx + turn[q + 5] * ry + turn[q + 8] * rz)
          }
        }
      }
      scene[i * 3] = x
      scene[i * 3 + 1] = y
      scene[i * 3 + 2] = z
      if (sceneNormal) {
        sceneNormal[i * 3] = nx
        sceneNormal[i * 3 + 1] = ny
        sceneNormal[i * 3 + 2] = nz
      }
    }
    settle?.(scene)
    // Back into the copy's own space: the points drawn are the bind matrix's, as the handles' skin was.
    const e = back.copy(bindMatrix).invert().elements
    for (let i = 0; i < total * 3; i += 3) {
      const x = scene[i]
      const y = scene[i + 1]
      const z = scene[i + 2]
      position[i] = e[0] * x + e[4] * y + e[8] * z + e[12]
      position[i + 1] = e[1] * x + e[5] * y + e[9] * z + e[13]
      position[i + 2] = e[2] * x + e[6] * y + e[10] * z + e[14]
      if (normal && sceneNormal) {
        const nx = sceneNormal[i]
        const ny = sceneNormal[i + 1]
        const nz = sceneNormal[i + 2]
        const ox = e[0] * nx + e[4] * ny + e[8] * nz
        const oy = e[1] * nx + e[5] * ny + e[9] * nz
        const oz = e[2] * nx + e[6] * ny + e[10] * nz
        const size = Math.hypot(ox, oy, oz) || 1
        normal[i] = ox / size
        normal[i + 1] = oy / size
        normal[i + 2] = oz / size
      }
    }
  }

  return { position, normal, tied, update, scene, sceneNormal }
}

/**
 * The frame of a triangle (its first side, the way across, its normal — nine numbers, three columns)
 * and its size (the square root of twice its area), as a tenth.
 */
function frameOf(ax: number, ay: number, az: number, bx: number, by: number, bz: number, cx: number, cy: number, cz: number): Float64Array {
  const ux = bx - ax
  const uy = by - ay
  const uz = bz - az
  const vx = cx - ax
  const vy = cy - ay
  const vz = cz - az
  let nx = uy * vz - uz * vy
  let ny = uz * vx - ux * vz
  let nz = ux * vy - uy * vx
  const twice = Math.hypot(nx, ny, nz)
  const out = frame
  if (twice < 1e-20) {
    out.fill(0)
    out[0] = 1
    out[4] = 1
    out[8] = 1
    return out
  }
  nx /= twice
  ny /= twice
  nz /= twice
  const lu = Math.hypot(ux, uy, uz) || 1
  const tx = ux / lu
  const ty = uy / lu
  const tz = uz / lu
  out[0] = tx
  out[1] = ty
  out[2] = tz
  out[3] = ny * tz - nz * ty
  out[4] = nz * tx - nx * tz
  out[5] = nx * ty - ny * tx
  out[6] = nx
  out[7] = ny
  out[8] = nz
  out[9] = Math.sqrt(twice)
  return out
}
const frame = new Float64Array(10)

/**
 * Where (x, y, z) lies on the triangle a b c of `rest`: its two barycentric coordinates along the sides
 * from a, how far off the face, and how far outside the triangle's edge (0 inside). Null for a triangle
 * with no area.
 */
function placeOn(x: number, y: number, z: number, rest: Float32Array, a: number, b: number, c: number): [number, number, number, number] | null {
  const ax = rest[a * 3]
  const ay = rest[a * 3 + 1]
  const az = rest[a * 3 + 2]
  const ux = rest[b * 3] - ax
  const uy = rest[b * 3 + 1] - ay
  const uz = rest[b * 3 + 2] - az
  const vx = rest[c * 3] - ax
  const vy = rest[c * 3 + 1] - ay
  const vz = rest[c * 3 + 2] - az
  let nx = uy * vz - uz * vy
  let ny = uz * vx - ux * vz
  let nz = ux * vy - uy * vx
  const twice = Math.hypot(nx, ny, nz)
  if (twice < 1e-20) return null
  nx /= twice
  ny /= twice
  nz /= twice
  const px = x - ax
  const py = y - ay
  const pz = z - az
  const off = px * nx + py * ny + pz * nz
  // On the face: solve p = u·U + v·V.
  const qx = px - off * nx
  const qy = py - off * ny
  const qz = pz - off * nz
  const uu = ux * ux + uy * uy + uz * uz
  const uv = ux * vx + uy * vy + uz * vz
  const vv = vx * vx + vy * vy + vz * vz
  const qu = qx * ux + qy * uy + qz * uz
  const qv = qx * vx + qy * vy + qz * vz
  const det = uu * vv - uv * uv
  if (Math.abs(det) < 1e-30) return null
  const u = (vv * qu - uv * qv) / det
  const v = (uu * qv - uv * qu) / det
  const w = 1 - u - v
  // Outside by the most negative coordinate, in lengths of the triangle's size.
  const outside = Math.max(0, -u, -v, -w) * Math.sqrt(twice)
  return [u, v, off, outside]
}

/** A mesh's normals in the rig's space (its bind matrix's), made unit length; null when it has none. */
export function boundNormals(
  normal: { count: number; getX(i: number): number; getY(i: number): number; getZ(i: number): number } | undefined,
  bind: ArrayLike<number>,
): Float32Array | null {
  if (!normal) return null
  const out = new Float32Array(normal.count * 3)
  for (let i = 0; i < normal.count; i += 1) {
    const x = normal.getX(i)
    const y = normal.getY(i)
    const z = normal.getZ(i)
    const nx = bind[0] * x + bind[4] * y + bind[8] * z
    const ny = bind[1] * x + bind[5] * y + bind[9] * z
    const nz = bind[2] * x + bind[6] * y + bind[10] * z
    const size = Math.hypot(nx, ny, nz) || 1
    out[i * 3] = nx / size
    out[i * 3 + 1] = ny / size
    out[i * 3 + 2] = nz / size
  }
  return out
}
