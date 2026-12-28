/**
 * THE REAL SKIN UNDER A GARMENT, AS THE CLOTH MEETS IT (Aryan, 2026-12-27: "mesh colliders … for the
 * stuff under the cloth, so then we prevent poking at any level").
 *
 * WHAT WAS MISSING: a bone's solid is the convex hull of the skin it carries. It is rigid, so it misses
 * the skin where a joint bends it; it is fuller than the body in every hollow; and nothing thin can be
 * said with it at all: a shirt tail under a coat made the thigh's hull 38 cm wide, the coat was INSIDE
 * that as it was made, and a handle made inside a solid is left alone — so the shirt came through.
 *
 * HERE the body itself is what cloth meets: a light copy of its surface, one point (with its normal) for
 * about every centimetre and a half of skin, moved by the body's own bones each frame as the skin is
 * drawn. It is built when the outfit is loaded, from the body in the file, so an outfit saved before has
 * it too and the config says nothing new.
 *
 * WHICH SIDE IS OUT IS REMEMBERED, NOT GUESSED. A point deep in a thigh is as near its back as its front,
 * and asked "which skin is nearest" cloth in front of a leg ended up behind it and stayed there. So every
 * handle keeps the skin point it was made over, and from frame to frame only WALKS from there to a nearer
 * one beside it: it slides round a leg as cloth does. While it is inside, the walk is made from the place
 * it will be put out at, not from where it is, so it never comes out by the other side. It keeps one such
 * place for each of the two limbs nearest it: a skirt's middle has both legs to stay out of.
 *
 * WHAT LIES OVER the garment (a belt, a cape: `worn-over.ts`) is a surface of its own the same way, turned
 * inside out (`flip`): "out" of it is in towards the body, and that is the side the garment stays on.
 *
 * PORTABLE like the solver: flat arrays of plain numbers, and no allocation while it runs.
 */

/** Surface points each one is beside, at most. */
const BESIDE = 12
/** Two points are beside each other within this many spacings, facing alike by this much (a cosine). */
const BESIDE_WITHIN = 1.9
const FACING = 0.25
/** Skin shut in on nearly every side within this many spacings (the leg inside a boot) can meet no cloth. */
const SHUT_IN = 4
/** How far round a handle nearer skin is looked for each frame, and how near its face the handle must come, in spacings. */
const SEEK = 4
const TOUCH = 1

/** One mesh the surface is made of: as it was bound, in one space with the garment. */
export type SkinSource = {
  points: Float32Array
  normals: Float32Array
  index: ArrayLike<number> | null
  /** 1 for a point left out. */
  skip: Uint8Array | null
  /** The limb each point is part of: 0 for the trunk (`cloth-runtime.ts › carriersOf`). */
  limb: Uint16Array
  /** What moves its points: four bones each, and their matrices now — or, for a garment that is cloth itself, where it was last drawn. */
  carried:
    | {
        matrices: () => ArrayLike<number>
        bones: Uint16Array
        shares: Float32Array
      }
    | { drawn: () => { at: Float32Array; normal: Float32Array | null } }
}

export type ClothSkin = {
  count: number
  /** How far apart its points are, about, in the garment's own units. */
  spacing: number
  /** Each point and its normal as bound (the garment's space). */
  rest: Float32Array
  restNormal: Float32Array
  /** Now, in the scene; and as they were the frame before. */
  at: Float32Array
  normal: Float32Array
  atBefore: Float32Array
  normalBefore: Float32Array
  /** The points beside point i: `beside[start[i]] … beside[start[i + 1] - 1]`. */
  start: Uint32Array
  beside: Uint32Array
  /** The limb each is part of: 0 for the trunk. */
  limb: Uint16Array
  /** The points where they are now, for `seekSkin`: filled by it. */
  table: CellTable
  /** Puts every point where the bones carry it now, `shift` added. Update the skeletons first. `anew`: nothing was before. */
  pose: (shift: { x: number; y: number; z: number }, anew: boolean) => void
}

/** Points in a table by the cell they are in: asked for what is round a place. */
export class CellTable {
  private readonly head: Int32Array
  private readonly next: Int32Array
  private readonly mask: number
  private readonly cell: number
  private readonly points: ArrayLike<number>

  constructor(points: ArrayLike<number>, count: number, cell: number) {
    let size = 64
    while (size < count * 2) size *= 2
    this.head = new Int32Array(size)
    this.next = new Int32Array(count)
    this.mask = size - 1
    this.cell = cell
    this.points = points
    this.fill()
  }

  private slot(x: number, y: number, z: number) {
    return (
      (Math.imul(x, 73856093) ^
        Math.imul(y, 19349663) ^
        Math.imul(z, 83492791)) &
      this.mask
    )
  }

  /** Reads the points again, where they are now. */
  fill(scale = 1) {
    this.scaled = this.cell * scale
    this.head.fill(-1)
    const p = this.points
    for (let i = 0; i < this.next.length; i += 1) {
      const s = this.slot(
        Math.floor(p[i * 3] / this.scaled),
        Math.floor(p[i * 3 + 1] / this.scaled),
        Math.floor(p[i * 3 + 2] / this.scaled),
      )
      this.next[i] = this.head[s]
      this.head[s] = i
    }
  }
  private scaled = 1

  /** Calls `each` with every point within `within` of a place (and its squared distance). `within`: no more than a cell. */
  round(
    x: number,
    y: number,
    z: number,
    within: number,
    each: (i: number, apart: number) => void,
  ) {
    const p = this.points
    const c = this.scaled
    const most = within * within
    const x1 = Math.floor((x + within) / c)
    const y1 = Math.floor((y + within) / c)
    const z1 = Math.floor((z + within) / c)
    for (let cx = Math.floor((x - within) / c); cx <= x1; cx += 1) {
      for (let cy = Math.floor((y - within) / c); cy <= y1; cy += 1) {
        for (let cz = Math.floor((z - within) / c); cz <= z1; cz += 1) {
          for (
            let i = this.head[this.slot(cx, cy, cz)];
            i >= 0;
            i = this.next[i]
          ) {
            // Two cells may share a slot: a point is answered for its own.
            if (
              Math.floor(p[i * 3] / c) !== cx ||
              Math.floor(p[i * 3 + 1] / c) !== cy ||
              Math.floor(p[i * 3 + 2] / c) !== cz
            )
              continue
            const apart =
              (p[i * 3] - x) ** 2 +
              (p[i * 3 + 1] - y) ** 2 +
              (p[i * 3 + 2] - z) ** 2
            if (apart <= most) each(i, apart)
          }
        }
      }
    }
  }
}

/**
 * Builds the surface from `sources`, a point about every `spacing`; what is further than `reach` from
 * every one of `near` (the garment's points) is left out: cloth never gets there. Null with nothing left.
 *
 * `outerOver`: for what lies over the garment, the surface it lies over (the body's). Only its outer face
 * is taken, the one that is seen, and turned inside out.
 */
export function buildClothSkin(
  sources: ReadonlyArray<SkinSource>,
  spacing: number,
  near: Float32Array,
  reach: number,
  outerOver: ClothSkin | null = null,
): ClothSkin | null {
  const way = outerOver ? -1 : 1
  /* EVERY CORNER, and more inside each triangle too large to be known by its corners: up to three corners and their shares. */
  const place: Array<number> = []
  const facing: Array<number> = []
  const from: Array<number> = []
  const shares: Array<number> = []
  const whose: Array<number> = []
  const close = nearTable(near, reach)
  sources.forEach((source, s) => {
    const { points, normals, index, skip } = source
    const corners = index ? index.length : points.length / 3
    const taken = new Uint8Array(points.length / 3)
    const add = (
      a: number,
      b: number,
      c: number,
      u: number,
      v: number,
      w: number,
    ) => {
      const x = points[a * 3] * u + points[b * 3] * v + points[c * 3] * w
      const y =
        points[a * 3 + 1] * u + points[b * 3 + 1] * v + points[c * 3 + 1] * w
      const z =
        points[a * 3 + 2] * u + points[b * 3 + 2] * v + points[c * 3 + 2] * w
      if (!close(x, y, z)) return
      const nx = normals[a * 3] * u + normals[b * 3] * v + normals[c * 3] * w
      const ny =
        normals[a * 3 + 1] * u + normals[b * 3 + 1] * v + normals[c * 3 + 1] * w
      const nz =
        normals[a * 3 + 2] * u + normals[b * 3 + 2] * v + normals[c * 3 + 2] * w
      const long = Math.hypot(nx, ny, nz)
      if (!(long > 1e-6)) return
      place.push(x, y, z)
      facing.push((way * nx) / long, (way * ny) / long, (way * nz) / long)
      from.push(a, b, c)
      shares.push(u, v, w)
      whose.push(s)
    }
    for (let f = 0; f + 2 < corners; f += 3) {
      const a = index ? index[f] : f
      const b = index ? index[f + 1] : f + 1
      const c = index ? index[f + 2] : f + 2
      if (skip && (skip[a] || skip[b] || skip[c])) continue
      for (const i of [a, b, c]) {
        if (taken[i]) continue
        taken[i] = 1
        add(i, i, i, 1, 0, 0)
      }
      const side = (p: number, q: number) =>
        Math.hypot(
          points[p * 3] - points[q * 3],
          points[p * 3 + 1] - points[q * 3 + 1],
          points[p * 3 + 2] - points[q * 3 + 2],
        )
      const steps = Math.min(
        48,
        Math.ceil(Math.max(side(a, b), side(b, c), side(a, c)) / spacing),
      )
      for (let i = 0; steps > 1 && i <= steps; i += 1) {
        for (let j = 0; j <= steps - i; j += 1) {
          const k = steps - i - j
          if (i === steps || j === steps || k === steps) continue
          add(a, b, c, i / steps, j / steps, k / steps)
        }
      }
    }
  })
  const many = whose.length
  if (many === 0) return null

  /*
   * ONE FOR EACH CELL AND EACH WAY SKIN FACES IN IT: the two faces of a shirt tail are millimetres apart
   * and must not become one. The point kept is the one furthest out, so nothing of the cell's skin stands
   * outside the surface; its normal is the cell's.
   */
  const groups = new Map<number, number>()
  const group = new Int32Array(many)
  const sum: Array<number> = []
  for (let i = 0; i < many; i += 1) {
    const nx = facing[i * 3]
    const ny = facing[i * 3 + 1]
    const nz = facing[i * 3 + 2]
    const ax = Math.abs(nx)
    const ay = Math.abs(ny)
    const az = Math.abs(nz)
    const facet =
      ax >= ay && ax >= az
        ? nx > 0
          ? 0
          : 1
        : ay >= az
          ? ny > 0
            ? 2
            : 3
          : nz > 0
            ? 4
            : 5
    const cx = Math.floor(place[i * 3] / spacing) + 4096
    const cy = Math.floor(place[i * 3 + 1] / spacing) + 4096
    const cz = Math.floor(place[i * 3 + 2] / spacing) + 4096
    const key = ((cx * 8192 + cy) * 8192 + cz) * 6 + facet
    let g = groups.get(key)
    if (g === undefined) {
      g = groups.size
      groups.set(key, g)
      sum.push(0, 0, 0)
    }
    group[i] = g
    sum[g * 3] += nx
    sum[g * 3 + 1] += ny
    sum[g * 3 + 2] += nz
  }
  const best = new Int32Array(groups.size).fill(-1)
  const far = new Float64Array(groups.size).fill(-Infinity)
  for (let i = 0; i < many; i += 1) {
    const g = group[i] * 3
    const out =
      place[i * 3] * sum[g] +
      place[i * 3 + 1] * sum[g + 1] +
      place[i * 3 + 2] * sum[g + 2]
    if (out > far[group[i]]) {
      far[group[i]] = out
      best[group[i]] = i
    }
  }
  const first = new Float32Array(best.length * 3)
  const firstNormal = new Float32Array(best.length * 3)
  best.forEach((i, g) => {
    const long = Math.hypot(sum[g * 3], sum[g * 3 + 1], sum[g * 3 + 2]) || 1
    for (let k = 0; k < 3; k += 1) {
      first[g * 3 + k] = place[i * 3 + k]
      firstNormal[g * 3 + k] = sum[g * 3 + k] / long
    }
  })
  const open = outerOver
    ? outerFace(first, firstNormal, outerOver)
    : openToCloth(first, firstNormal, spacing)
  const kept = Uint32Array.from(best.keys()).filter((g) => open[g] === 1)
  const count = kept.length
  if (count === 0) return null

  const rest = new Float32Array(count * 3)
  const restNormal = new Float32Array(count * 3)
  kept.forEach((g, i) => {
    rest.set(first.subarray(g * 3, g * 3 + 3), i * 3)
    restNormal.set(firstNormal.subarray(g * 3, g * 3 + 3), i * 3)
  })

  /* WHAT IS BESIDE WHAT: near, and facing alike — so a walk goes along the skin and never to its other face, or to the other leg. */
  const table = new CellTable(rest, count, BESIDE_WITHIN * spacing)
  const start = new Uint32Array(count + 1)
  const beside: Array<number> = []
  const found: Array<[number, number]> = []
  for (let i = 0; i < count; i += 1) {
    found.length = 0
    table.round(
      rest[i * 3],
      rest[i * 3 + 1],
      rest[i * 3 + 2],
      BESIDE_WITHIN * spacing,
      (j, apart) => {
        if (j === i) return
        const alike =
          restNormal[i * 3] * restNormal[j * 3] +
          restNormal[i * 3 + 1] * restNormal[j * 3 + 1] +
          restNormal[i * 3 + 2] * restNormal[j * 3 + 2]
        if (alike > FACING) found.push([j, apart])
      },
    )
    found.sort((a, b) => a[1] - b[1])
    for (let k = 0; k < Math.min(BESIDE, found.length); k += 1)
      beside.push(found[k][0])
    start[i + 1] = beside.length
  }

  /* WHAT MOVES EACH POINT: the corners that are used, posed once each, and the points put between them. */
  const used: Array<Map<number, number>> = sources.map(() => new Map())
  const fromPosed = new Uint32Array(count * 3)
  const fromShare = new Float32Array(count * 3)
  const limb = new Uint16Array(count)
  let total = 0
  const offsets: Array<number> = []
  kept.forEach((g, i) => {
    const p = best[g]
    const s = whose[p]
    for (let k = 0; k < 3; k += 1) {
      const corner = from[p * 3 + k]
      if (!used[s].has(corner)) used[s].set(corner, used[s].size)
      fromPosed[i * 3 + k] = used[s].get(corner)!
      fromShare[i * 3 + k] = shares[p * 3 + k]
    }
    limb[i] = sources[s].limb[from[p * 3]]
  })
  for (const map of used) {
    offsets.push(total)
    total += map.size
  }
  kept.forEach((g, i) => {
    for (let k = 0; k < 3; k += 1)
      fromPosed[i * 3 + k] += offsets[whose[best[g]]]
  })
  const posed = new Float32Array(total * 3)
  /** Each corner's turn is only needed for the normal: a point's own is turned by its first corner's bones. */
  const at = new Float32Array(count * 3)
  const normal = new Float32Array(count * 3)
  const atBefore = new Float32Array(count * 3)
  const normalBefore = new Float32Array(count * 3)
  const movers = sources.map((source, s) => ({
    source,
    corners: Uint32Array.from(used[s].keys()),
    from: offsets[s],
  }))
  /** The points whose first corner is this one, by corner: which normals its matrix turns. */
  const turns: Array<Array<number>> = Array.from({ length: total }, () => [])
  for (let i = 0; i < count; i += 1) turns[fromPosed[i * 3]].push(i)
  const turnStart = new Uint32Array(total + 1)
  for (let c = 0; c < total; c += 1)
    turnStart[c + 1] = turnStart[c] + turns[c].length
  const turned = Uint32Array.from(turns.flat())
  /** 1 where a point is a corner itself: nothing to put between. */
  const whole = Uint8Array.from({ length: count }, (_, i) =>
    fromShare[i * 3] === 1 ? 1 : 0,
  )

  const pose: ClothSkin['pose'] = (shift, anew) => {
    if (!anew) {
      atBefore.set(at)
      normalBefore.set(normal)
    }
    for (const { source, corners, from: offset } of movers) {
      if ('drawn' in source.carried) {
        const drawn = source.carried.drawn()
        for (let c = 0; c < corners.length; c += 1) {
          const v = corners[c] * 3
          const o = (offset + c) * 3
          posed[o] = drawn.at[v] + shift.x
          posed[o + 1] = drawn.at[v + 1] + shift.y
          posed[o + 2] = drawn.at[v + 2] + shift.z
          for (
            let t = turnStart[offset + c];
            t < turnStart[offset + c + 1];
            t += 1
          ) {
            const i = turned[t] * 3
            normal[i] = drawn.normal ? way * drawn.normal[v] : restNormal[i]
            normal[i + 1] = drawn.normal
              ? way * drawn.normal[v + 1]
              : restNormal[i + 1]
            normal[i + 2] = drawn.normal
              ? way * drawn.normal[v + 2]
              : restNormal[i + 2]
          }
        }
        continue
      }
      const { points } = source
      const { matrices, bones, shares: weights } = source.carried
      const e = matrices()
      for (let c = 0; c < corners.length; c += 1) {
        const v = corners[c]
        const o = (offset + c) * 3
        const x = points[v * 3]
        const y = points[v * 3 + 1]
        const z = points[v * 3 + 2]
        let m0 = 0
        let m1 = 0
        let m2 = 0
        let m4 = 0
        let m5 = 0
        let m6 = 0
        let m8 = 0
        let m9 = 0
        let m10 = 0
        let m12 = shift.x
        let m13 = shift.y
        let m14 = shift.z
        for (let k = v * 4; k < v * 4 + 4; k += 1) {
          const w = weights[k]
          if (w <= 0) continue
          const b = bones[k] * 16
          m0 += w * e[b]
          m1 += w * e[b + 1]
          m2 += w * e[b + 2]
          m4 += w * e[b + 4]
          m5 += w * e[b + 5]
          m6 += w * e[b + 6]
          m8 += w * e[b + 8]
          m9 += w * e[b + 9]
          m10 += w * e[b + 10]
          m12 += w * e[b + 12]
          m13 += w * e[b + 13]
          m14 += w * e[b + 14]
        }
        posed[o] = m0 * x + m4 * y + m8 * z + m12
        posed[o + 1] = m1 * x + m5 * y + m9 * z + m13
        posed[o + 2] = m2 * x + m6 * y + m10 * z + m14
        for (
          let t = turnStart[offset + c];
          t < turnStart[offset + c + 1];
          t += 1
        ) {
          const i = turned[t] * 3
          const nx = restNormal[i]
          const ny = restNormal[i + 1]
          const nz = restNormal[i + 2]
          const tx = m0 * nx + m4 * ny + m8 * nz
          const ty = m1 * nx + m5 * ny + m9 * nz
          const tz = m2 * nx + m6 * ny + m10 * nz
          const size = Math.sqrt(tx * tx + ty * ty + tz * tz) || 1
          normal[i] = tx / size
          normal[i + 1] = ty / size
          normal[i + 2] = tz / size
        }
      }
    }
    for (let i = 0; i < count; i += 1) {
      const o = i * 3
      const a = fromPosed[o] * 3
      if (whole[i]) {
        at[o] = posed[a]
        at[o + 1] = posed[a + 1]
        at[o + 2] = posed[a + 2]
        continue
      }
      const b = fromPosed[o + 1] * 3
      const c = fromPosed[o + 2] * 3
      const u = fromShare[o]
      const v = fromShare[o + 1]
      const w = fromShare[o + 2]
      at[o] = posed[a] * u + posed[b] * v + posed[c] * w
      at[o + 1] = posed[a + 1] * u + posed[b + 1] * v + posed[c + 1] * w
      at[o + 2] = posed[a + 2] * u + posed[b + 2] * v + posed[c + 2] * w
    }
    if (anew) {
      atBefore.set(at)
      normalBefore.set(normal)
    }
  }

  return {
    count,
    spacing,
    rest,
    restNormal,
    at,
    normal,
    atBefore,
    normalBefore,
    start,
    beside: Uint32Array.from(beside),
    limb,
    table: new CellTable(at, count, SEEK * spacing),
    pose,
  }
}

/** Whether a place is within `reach` of any of the points: by cells of that size, near enough. */
function nearTable(
  points: Float32Array,
  reach: number,
): (x: number, y: number, z: number) => boolean {
  const key = (x: number, y: number, z: number) =>
    ((x + 4096) * 8192 + y + 4096) * 8192 + z + 4096
  const cells = new Set<number>()
  for (let i = 0; i < points.length; i += 3)
    cells.add(
      key(
        Math.floor(points[i] / reach),
        Math.floor(points[i + 1] / reach),
        Math.floor(points[i + 2] / reach),
      ),
    )
  const wide = new Set<number>()
  for (const cell of cells)
    for (let x = -1; x <= 1; x += 1)
      for (let y = -1; y <= 1; y += 1)
        for (let z = -1; z <= 1; z += 1)
          wide.add(cell + (x * 8192 + y) * 8192 + z)
  return (x, y, z) =>
    wide.has(
      key(Math.floor(x / reach), Math.floor(y / reach), Math.floor(z / reach)),
    )
}

/**
 * 1 for each point cloth could come to. The leg inside a boot, the wall inside a body where a part was
 * cut out: looking out from there, straight and to four sides, other skin is met at once. A thigh beside
 * the other one still sees out to the front and the back.
 */
function openToCloth(
  points: Float32Array,
  normals: Float32Array,
  spacing: number,
): Uint8Array {
  const count = points.length / 3
  const open = new Uint8Array(count).fill(1)
  const table = new CellTable(points, count, spacing)
  const within = 0.75 * spacing
  for (let i = 0; i < count; i += 1) {
    const x = points[i * 3]
    const y = points[i * 3 + 1]
    const z = points[i * 3 + 2]
    const nx = normals[i * 3]
    const ny = normals[i * 3 + 1]
    const nz = normals[i * 3 + 2]
    // Two ways across the normal.
    let ax = Math.abs(nx) < 0.8 ? 1 : 0
    let ay = ax ? 0 : 1
    let az = 0
    const along = ax * nx + ay * ny
    ax -= along * nx
    ay -= along * ny
    az -= along * nz
    const long = Math.hypot(ax, ay, az) || 1
    ax /= long
    ay /= long
    az /= long
    const bx = ny * az - nz * ay
    const by = nz * ax - nx * az
    const bz = nx * ay - ny * ax
    let shut = 0
    for (let way = 0; way < 5; way += 1) {
      const u = way === 1 ? 1 : way === 2 ? -1 : 0
      const v = way === 3 ? 1 : way === 4 ? -1 : 0
      const c = way === 0 ? 1 : 0.64
      const s = way === 0 ? 0 : 0.77
      const dx = c * nx + s * (u * ax + v * bx)
      const dy = c * ny + s * (u * ay + v * by)
      const dz = c * nz + s * (u * az + v * bz)
      let met = false
      for (
        let far = 1.5 * spacing;
        far <= SHUT_IN * spacing && !met;
        far += 0.75 * spacing
      ) {
        table.round(x + dx * far, y + dy * far, z + dz * far, within, (j) => {
          if (
            normals[j * 3] * dx +
              normals[j * 3 + 1] * dy +
              normals[j * 3 + 2] * dz <
            -0.1
          )
            met = true
        })
      }
      if (met) shut += 1
      // Straight out and one side open already: it sees out.
      if (way - shut >= 1) break
    }
    if (shut >= 4) open[i] = 0
  }
  return open
}

/** 1 for each point (its normal turned inside out) of the outer face of what lies over `body`: the skin under it faces the same way. */
function outerFace(
  points: Float32Array,
  inward: Float32Array,
  body: ClothSkin,
): Uint8Array {
  const outer = new Uint8Array(points.length / 3)
  const steps = [3 * body.spacing, 12 * body.spacing]
  const tables = steps.map((step) => new CellTable(body.rest, body.count, step))
  for (let i = 0; i < outer.length; i += 1) {
    let best = Infinity
    let under = -1
    for (let t = 0; t < steps.length && under < 0; t += 1) {
      tables[t].round(
        points[i * 3],
        points[i * 3 + 1],
        points[i * 3 + 2],
        steps[t],
        (j, apart) => {
          if (apart >= best) return
          best = apart
          under = j
        },
      )
    }
    if (under < 0) continue
    const u = under * 3
    if (
      inward[i * 3] * body.restNormal[u] +
        inward[i * 3 + 1] * body.restNormal[u + 1] +
        inward[i * 3 + 2] * body.restNormal[u + 2] <
      -0.2
    )
      outer[i] = 1
  }
  return outer
}

/** The places a handle keeps on the surface: one for each of the two limbs nearest it. */
export const TIES = 2
/**
 * Numbers a plane is: a place on the skin (3) and the way out there (3), then how much each moves over the
 * frame (6), and how high the skin round there stands out of it (1): a cuff, a fold of the trousers.
 */
export const PLANE = 13

/** Where each handle of a garment is over a surface. */
export type ClothTies = {
  skin: ClothSkin
  /** The surface point under each handle, TIES each, as it was made: -1 for none. */
  made: Int32Array
  /** The one under it now. */
  now: Int32Array
  /** The limb each may walk along, with the trunk. */
  limb: Uint16Array
  /** How far out of the skin each was made (negative: inside it), in the garment's own units, off what stands highest round there (`PLANE`). */
  off: Float32Array
  /** And how high that stood: made lower than it, but over the skin itself, a handle is let be. */
  rise: Float32Array
}

/**
 * WHERE EACH HANDLE WAS MADE OVER THE SURFACE. `points`: three numbers each, in the surface's space.
 * None further than `within` from it. `barred`: a limb a point is not kept out of (an arm, for a robe).
 *
 * The nearest that FACES the point, not the nearest: cloth lying on a thin sleeve is as near its inner
 * face, and tied to that one it would belong inside the arm.
 */
export function tieTo(
  skin: ClothSkin,
  points: ArrayLike<number>,
  within: number,
  barred: (point: number, limb: number) => boolean,
): ClothTies {
  const count = points.length / 3
  const made = new Int32Array(count * TIES).fill(-1)
  const limb = new Uint16Array(count * TIES)
  const off = new Float32Array(count * TIES)
  const rise = new Float32Array(count * TIES)
  const atRest = restOf(skin)
  const plane = new Float32Array(PLANE)
  const steps = [
    2 * skin.spacing,
    Math.min(within, 7 * skin.spacing),
    within,
  ].filter((value, i, all) => i === 0 || value > all[i - 1])
  const tables = steps.map((step) => new CellTable(skin.rest, skin.count, step))
  const { rest, restNormal } = skin
  const limbs = Math.max(0, ...skin.limb) + 1
  /** For each limb: the nearest that faces the point and the nearest of any, and how far (squared). */
  const facing = new Int32Array(limbs)
  const facingApart = new Float64Array(limbs)
  const any = new Int32Array(limbs)
  const anyApart = new Float64Array(limbs)
  for (let i = 0; i < count; i += 1) {
    const x = points[i * 3]
    const y = points[i * 3 + 1]
    const z = points[i * 3 + 2]
    facing.fill(-1)
    facingApart.fill(Infinity)
    any.fill(-1)
    anyApart.fill(Infinity)
    for (let t = 0; t < steps.length; t += 1) {
      tables[t].round(x, y, z, steps[t], (j, apart) => {
        const l = skin.limb[j]
        if (apart >= facingApart[l] && apart >= anyApart[l]) return
        if (l > 0 && barred(i, l)) return
        if (apart < anyApart[l]) {
          anyApart[l] = apart
          any[l] = j
        }
        const out =
          (x - rest[j * 3]) * restNormal[j * 3] +
          (y - rest[j * 3 + 1]) * restNormal[j * 3 + 1] +
          (z - rest[j * 3 + 2]) * restNormal[j * 3 + 2]
        // Straight out of it, more or less: not one it only stands beside.
        if (out <= 0 || out * out < 0.25 * apart || apart >= facingApart[l])
          return
        facingApart[l] = apart
        facing[l] = j
      })
      // Two limbs known, or this was the furthest look: enough.
      let known = 0
      for (let l = 1; l < limbs; l += 1) if (facing[l] >= 0) known += 1
      if (known >= TIES) break
    }
    /** The place on the trunk or limb `l`, whichever is nearer. */
    const place = (l: number, slot: number) => {
      const f = l > 0 && facingApart[l] < facingApart[0] ? l : 0
      const a = l > 0 && anyApart[l] < anyApart[0] ? l : 0
      let j = facing[f]
      // Skin it lies just inside of, much nearer than any that faces it: there it was made.
      if (any[a] >= 0 && (j < 0 || anyApart[a] * 9 < facingApart[f])) j = any[a]
      if (j < 0) return
      const o = i * TIES + slot
      made[o] = j
      limb[o] = l
      skinNow(atRest, j, l, 0, x, y, z, 0, plane, 0)
      rise[o] = plane[12]
      off[o] = heightOver(plane, 0, x, y, z)
    }
    let slot = 0
    let first = -1
    for (; slot < TIES; slot += 1) {
      let next = -1
      for (let l = 1; l < limbs; l += 1)
        if (
          l !== first &&
          any[l] >= 0 &&
          (next < 0 || anyApart[l] < anyApart[next])
        )
          next = l
      if (next < 0) break
      place(next, slot)
      first = next
    }
    if (slot === 0) place(0, 0)
  }
  return { skin, made, now: made.slice(), limb, off, rise }
}

/**
 * SKIN THAT COMES TO THE CLOTH FROM ELSEWHERE. A walk along the skin follows cloth that slides over it, and
 * stays where it is when a leg folds: the calf that swings up under a robe is a hand's breadth away and
 * half a metre along the skin, and came through unnoticed. So once a frame each handle looks round itself
 * for skin that is nearer at the END of the frame than what it is tied to, and that it was on the outside
 * of at the START: what passed it in between is met, and the far side of a limb is never taken.
 *
 * Only skin that is about to touch it (`TOUCH`) and is plainly nearer is taken: between two folds as near
 * as each other a handle stays with the one it knows.
 *
 * After `skin.pose`, before the frame's steps. `at`: the handles; `by`: how far the body carries each over
 * the frame (three each; null: not at all). `scale`: scene units in one of the garment's own.
 */
export function seekSkin(
  ties: ClothTies,
  at: Float32Array,
  by: ((i: number) => number) | null,
  scale: number,
) {
  const { skin, now, limb } = ties
  const { at: end, atBefore: from, normal, normalBefore: facing, table } = skin
  table.fill(scale)
  const furthest = SEEK * skin.spacing * scale
  const touch = TOUCH * skin.spacing * scale
  for (let o = 0; o < now.length; o += 1) {
    if (now[o] < 0) continue
    const i = Math.floor(o / TIES) * 3
    const x = at[i]
    const y = at[i + 1]
    const z = at[i + 2]
    const h = now[o] * 3
    // Under the skin it is tied to: it is on its way out there, and nothing else is asked.
    if (
      (x - from[h]) * facing[h] +
        (y - from[h + 1]) * facing[h + 1] +
        (z - from[h + 2]) * facing[h + 2] <
      0
    )
      continue
    const ex = x + (by ? by(i) : 0)
    const ey = y + (by ? by(i + 1) : 0)
    const ez = z + (by ? by(i + 2) : 0)
    let best =
      0.5 *
      ((ex - end[h]) ** 2 + (ey - end[h + 1]) ** 2 + (ez - end[h + 2]) ** 2)
    const own = limb[o]
    table.round(ex, ey, ez, Math.min(furthest, Math.sqrt(best)), (j, apart) => {
      if (apart >= best || (skin.limb[j] !== 0 && skin.limb[j] !== own)) return
      const v = j * 3
      if (
        (ex - end[v]) * normal[v] +
          (ey - end[v + 1]) * normal[v + 1] +
          (ez - end[v + 2]) * normal[v + 2] >
        touch
      )
        return
      const dx = x - from[v]
      const dy = y - from[v + 1]
      const dz = z - from[v + 2]
      const out = dx * facing[v] + dy * facing[v + 1] + dz * facing[v + 2]
      if (out <= 0 || out * out < 0.25 * (dx * dx + dy * dy + dz * dz)) return
      best = apart
      now[o] = j
    })
  }
}

/**
 * THE SKIN UNDER A POINT, AS A PLANE: from surface point `from`, a walk to the nearest one to (x, y, z)
 * along the trunk and `limb`, `t` of the way from the last frame to this one; then the surface there, its
 * points blended by how near they are, so cloth sliding over it feels no steps. Written to `out` at `o`:
 * the place, the way out, and what each of them moves by over the frame. Returns the point walked to.
 *
 * `least`: how far out the cloth is to be. A point nearer than that, or inside, is looked for from
 * the place it will be put out at. `scale`: scene units in one of the garment's own.
 */
export function skinUnder(
  skin: ClothSkin,
  from: number,
  limb: number,
  least: number,
  x: number,
  y: number,
  z: number,
  t: number,
  most: number,
  out: Float32Array,
  o: number,
  scale = 1,
): number {
  const { at, atBefore, normal, normalBefore, start, beside } = skin
  const u = 1 - t
  let here = from
  let qx = x
  let qy = y
  let qz = z
  for (let step = 0; step < most; step += 1) {
    const h = here * 3
    const hx = atBefore[h] * u + at[h] * t
    const hy = atBefore[h + 1] * u + at[h + 1] * t
    const hz = atBefore[h + 2] * u + at[h + 2] * t
    const nx = normalBefore[h] * u + normal[h] * t
    const ny = normalBefore[h + 1] * u + normal[h + 1] * t
    const nz = normalBefore[h + 2] * u + normal[h + 2] * t
    const lift = Math.max(
      0,
      least - ((x - hx) * nx + (y - hy) * ny + (z - hz) * nz),
    )
    qx = x + nx * lift
    qy = y + ny * lift
    qz = z + nz * lift
    let near = (hx - qx) ** 2 + (hy - qy) ** 2 + (hz - qz) ** 2
    let next = -1
    for (let k = start[here]; k < start[here + 1]; k += 1) {
      const to = beside[k]
      if (skin.limb[to] !== 0 && skin.limb[to] !== limb) continue
      const j = to * 3
      const dx = atBefore[j] * u + at[j] * t - qx
      const dy = atBefore[j + 1] * u + at[j + 1] * t - qy
      const dz = atBefore[j + 2] * u + at[j + 2] * t - qz
      const apart = dx * dx + dy * dy + dz * dz
      if (apart < near) {
        near = apart
        next = to
      }
    }
    if (next < 0) break
    here = next
  }

  /* The surface round there: each point's say falls to nothing two spacings off, past the nearest's own distance. */
  const h = here * 3
  const reach = 2 * skin.spacing * scale
  let nearest = 0
  let sum = 0
  for (let c = 0; c < PLANE; c += 1) out[o + c] = 0
  for (let k = start[here] - 1; k < start[here + 1]; k += 1) {
    // The point itself first.
    const j = k < start[here] ? h : beside[k] * 3
    const jx = atBefore[j] * u + at[j] * t
    const jy = atBefore[j + 1] * u + at[j + 1] * t
    const jz = atBefore[j + 2] * u + at[j + 2] * t
    const apart = Math.sqrt((jx - qx) ** 2 + (jy - qy) ** 2 + (jz - qz) ** 2)
    if (k < start[here]) nearest = apart
    const far = (apart - nearest) / reach
    if (far >= 1) continue
    const w = (1 - Math.max(0, far)) ** 3
    sum += w
    out[o] += w * jx
    out[o + 1] += w * jy
    out[o + 2] += w * jz
    out[o + 3] += w * (normalBefore[j] * u + normal[j] * t)
    out[o + 4] += w * (normalBefore[j + 1] * u + normal[j + 1] * t)
    out[o + 5] += w * (normalBefore[j + 2] * u + normal[j + 2] * t)
    out[o + 6] += w * (at[j] - atBefore[j])
    out[o + 7] += w * (at[j + 1] - atBefore[j + 1])
    out[o + 8] += w * (at[j + 2] - atBefore[j + 2])
    out[o + 9] += w * (normal[j] - normalBefore[j])
    out[o + 10] += w * (normal[j + 1] - normalBefore[j + 1])
    out[o + 11] += w * (normal[j + 2] - normalBefore[j + 2])
  }
  const size =
    Math.sqrt(out[o + 3] ** 2 + out[o + 4] ** 2 + out[o + 5] ** 2) || 1
  for (let c = 0; c < 3; c += 1) {
    out[o + c] /= sum
    out[o + 3 + c] /= size
    out[o + 6 + c] /= sum
    out[o + 9 + c] /= size
  }
  let rise = 0
  for (let k = start[here] - 1; k < start[here + 1]; k += 1) {
    const j = k < start[here] ? h : beside[k] * 3
    const jx = atBefore[j] * u + at[j] * t
    const jy = atBefore[j + 1] * u + at[j + 1] * t
    const jz = atBefore[j + 2] * u + at[j + 2] * t
    const high =
      (jx - out[o]) * out[o + 3] +
      (jy - out[o + 1]) * out[o + 4] +
      (jz - out[o + 2]) * out[o + 5]
    if (high <= rise) continue
    const apart = Math.sqrt((jx - qx) ** 2 + (jy - qy) ** 2 + (jz - qz) ** 2)
    rise = Math.max(rise, high * (1 - Math.max(0, apart - nearest) / reach))
  }
  out[o + 12] = rise
  return here
}

/** The surface as it was bound, to ask how a garment was made over it. */
export const restOf = (skin: ClothSkin): ClothSkin => ({
  ...skin,
  at: skin.rest,
  atBefore: skin.rest,
  normal: skin.restNormal,
  normalBefore: skin.restNormal,
})

/** How far a place is out of the plane at `o`, off what stands highest round there. */
export const heightOver = (
  plane: Float32Array,
  o: number,
  x: number,
  y: number,
  z: number,
) =>
  (x - plane[o]) * plane[o + 3] +
  (y - plane[o + 1]) * plane[o + 4] +
  (z - plane[o + 2]) * plane[o + 5] -
  plane[o + 12]

/** `skinUnder` at the end of the frame, without what moves: a third of the work, for what is asked of thousands of points. */
export function skinNow(
  skin: ClothSkin,
  from: number,
  limb: number,
  least: number,
  x: number,
  y: number,
  z: number,
  most: number,
  out: Float32Array,
  o: number,
  scale = 1,
): number {
  const { at, normal, start, beside, limb: limbs } = skin
  let here = from
  let qx = x
  let qy = y
  let qz = z
  for (let step = 0; ; step += 1) {
    const h = here * 3
    const lift = Math.max(
      0,
      least -
        ((x - at[h]) * normal[h] +
          (y - at[h + 1]) * normal[h + 1] +
          (z - at[h + 2]) * normal[h + 2]),
    )
    qx = x + normal[h] * lift
    qy = y + normal[h + 1] * lift
    qz = z + normal[h + 2] * lift
    if (step >= most) break
    let near = (at[h] - qx) ** 2 + (at[h + 1] - qy) ** 2 + (at[h + 2] - qz) ** 2
    let next = -1
    for (let k = start[here]; k < start[here + 1]; k += 1) {
      const to = beside[k]
      const dx = at[to * 3] - qx
      const dy = at[to * 3 + 1] - qy
      const dz = at[to * 3 + 2] - qz
      const apart = dx * dx + dy * dy + dz * dz
      if (apart < near && (limbs[to] === 0 || limbs[to] === limb)) {
        near = apart
        next = to
      }
    }
    if (next < 0) break
    here = next
  }
  const h = here * 3
  const reach = 2 * skin.spacing * scale
  const nearest = Math.sqrt(
    (at[h] - qx) ** 2 + (at[h + 1] - qy) ** 2 + (at[h + 2] - qz) ** 2,
  )
  let sum = 1
  let px = at[h]
  let py = at[h + 1]
  let pz = at[h + 2]
  let nx = normal[h]
  let ny = normal[h + 1]
  let nz = normal[h + 2]
  const first = start[here]
  const end = start[here + 1]
  for (let k = first; k < end; k += 1) {
    const j = beside[k] * 3
    const apart = Math.sqrt(
      (at[j] - qx) ** 2 + (at[j + 1] - qy) ** 2 + (at[j + 2] - qz) ** 2,
    )
    const near = 1 - Math.max(0, apart - nearest) / reach
    say[k - first] = near
    if (near <= 0) continue
    const w = near * near * near
    sum += w
    px += w * at[j]
    py += w * at[j + 1]
    pz += w * at[j + 2]
    nx += w * normal[j]
    ny += w * normal[j + 1]
    nz += w * normal[j + 2]
  }
  px /= sum
  py /= sum
  pz /= sum
  const size = Math.sqrt(nx * nx + ny * ny + nz * nz) || 1
  nx /= size
  ny /= size
  nz /= size
  let rise = Math.max(
    0,
    (at[h] - px) * nx + (at[h + 1] - py) * ny + (at[h + 2] - pz) * nz,
  )
  for (let k = first; k < end; k += 1) {
    const near = say[k - first]
    if (near <= 0) continue
    const j = beside[k] * 3
    const high =
      ((at[j] - px) * nx + (at[j + 1] - py) * ny + (at[j + 2] - pz) * nz) * near
    if (high > rise) rise = high
  }
  out[o] = px
  out[o + 1] = py
  out[o + 2] = pz
  out[o + 3] = nx
  out[o + 4] = ny
  out[o + 5] = nz
  out[o + 12] = rise
  return here
}
/** Each point beside the one asked about: how much of a say it has. */
const say = new Float32Array(BESIDE)
