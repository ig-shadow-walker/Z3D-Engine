import { CellTable } from './cloth-skin'
import { fillTriangles } from './surface-points'
import { weldMap } from './weld'

/**
 * WHAT OF THE BODY LIES OVER A GARMENT, piece by piece (2026-12-27) — belts and their buckles, pouches,
 * buttons, a cape: what the garment is kept under, where the rest is what it is kept out of.
 *
 * `worn-over.ts` tells the same for a bone's solid, and asks for the body again PAST the garment: it had
 * to be sure, and a cape it missed only made a solid larger. Here a miss is seen at once: the robe was
 * lifted out through the cape over it. And a character made dressed often has no body at all under its
 * robe, so there was nothing past it to be found.
 *
 * SO BOTH WAYS ARE LOOKED: from a point in to its bone's line, and as far out the other way. Skin and what
 * is worn under a garment have the garment outside them. What lies over it has it inside, and nothing of it
 * outside. Points with both, or neither, say nothing. Then each PIECE of the mesh (what its triangles join)
 * is as most of its points say, whole: half a belt is not under what the other half is over.
 */

/** Numbers of metres: how far in and out a garment is looked for, and how near the line it must be. */
const INWARD = 0.12
const OUTWARD = 0.3
const BESIDE_LINE = 0.009
/** About this many points of the body are asked. */
const ASKED = 7000
/** With fewer of a piece's votes one way than this share, the piece is that of the others; between, each point is as those near it. */
const CLEAR_CUT = 0.8

export type LayerMesh = {
  points: Float32Array
  index: ArrayLike<number> | null
  /** Each point's bone (the one that carries most of it), as the skeleton numbers them, and its limb. */
  bone: Uint16Array
  limb: Uint16Array
}

/**
 * For each of `body`'s meshes, 1 for each point that lies over `garment`; null for one with none.
 * `lines`: each bone's line, six numbers (from its joint to the next one's). `isArm`: whether a limb is an
 * arm: a sleeve says nothing of what lies on the hips beside it. `metre`: units in a metre.
 */
export function lyingOver(
  body: ReadonlyArray<LayerMesh>,
  garment: LayerMesh,
  lines: Float32Array,
  isArm: (limb: number) => boolean,
  metre: number,
): Array<Uint8Array | null> {
  const total = body.reduce((sum, { points }) => sum + points.length / 3, 0)
  if (total === 0) return []

  /* THE GARMENT as points close enough together that no line passes between them, its sleeves apart from the rest. */
  const spacing = 0.009 * metre
  const more = fillTriangles(garment.points, garment.index, spacing)
  const every = new Float32Array(garment.points.length + more.at.length)
  every.set(garment.points)
  every.set(more.at, garment.points.length)
  const thin = weldMap(every, 0.6 * spacing)
  const cloth: [Array<number>, Array<number>] = [[], []]
  for (let i = 0, kept = 0; i < every.length / 3; i += 1) {
    if (thin.ids[i] !== kept) continue
    kept += 1
    const own =
      i < garment.points.length / 3
        ? i
        : more.from[i - garment.points.length / 3]
    cloth[isArm(garment.limb[own]) ? 1 : 0].push(
      every[i * 3],
      every[i * 3 + 1],
      every[i * 3 + 2],
    )
  }
  const step = 0.02 * metre
  const tables = cloth.map(
    (points) => new CellTable(points, points.length / 3, step),
  )

  /** Votes: 1 over, -1 under, 0 nothing to say. */
  const ask = (mesh: LayerMesh, i: number): number => {
    const x = mesh.points[i * 3]
    const y = mesh.points[i * 3 + 1]
    const z = mesh.points[i * 3 + 2]
    const b = mesh.bone[i] * 6
    const ex = lines[b + 3] - lines[b]
    const ey = lines[b + 4] - lines[b + 1]
    const ez = lines[b + 5] - lines[b + 2]
    const long = ex * ex + ey * ey + ez * ez
    const t =
      long > 1e-18
        ? Math.min(
            1,
            Math.max(
              0,
              ((x - lines[b]) * ex +
                (y - lines[b + 1]) * ey +
                (z - lines[b + 2]) * ez) /
                long,
            ),
          )
        : 0
    let dx = lines[b] + ex * t - x
    let dy = lines[b + 1] + ey * t - y
    let dz = lines[b + 2] + ez * t - z
    const far = Math.hypot(dx, dy, dz)
    if (far < 0.01 * metre) return 0
    dx /= far
    dy /= far
    dz /= far
    const arm = isArm(mesh.limb[i]) ? 1 : 0
    const points = cloth[arm]
    const wide = BESIDE_LINE * metre
    let inward = Infinity
    let outward = Infinity
    const look = (way: number, most: number) => {
      let found = Infinity
      for (let s = 0; s <= most && found === Infinity; s += step) {
        tables[arm].round(
          x + way * dx * s,
          y + way * dy * s,
          z + way * dz * s,
          step,
          (j) => {
            const gx = points[j * 3] - x
            const gy = points[j * 3 + 1] - y
            const gz = points[j * 3 + 2] - z
            const along = way * (gx * dx + gy * dy + gz * dz)
            if (
              along <= 0 ||
              along >= found ||
              gx * gx + gy * gy + gz * gz - along * along > wide * wide
            )
              return
            found = along
          },
        )
      }
      return found
    }
    outward = look(-1, OUTWARD * metre)
    inward = look(1, Math.min(far, INWARD * metre))
    if (inward < Infinity && outward < Infinity) {
      // Cloth right against it on both sides of the line's reckoning: whichever is plainly nearer.
      if (Math.min(inward, outward) > 0.02 * metre) return 0
      return inward * 3 < outward ? 1 : outward * 3 < inward ? -1 : 0
    }
    return inward < Infinity ? 1 : outward < Infinity ? -1 : 0
  }

  return body.map((mesh) => {
    const count = mesh.points.length / 3
    /* ITS PIECES: the points its triangles join. */
    const { ids, count: welded } = weldMap(mesh.points, 1e-4 * metre)
    const root = Uint32Array.from({ length: welded }, (_, i) => i)
    const top = (i: number) => {
      while (root[i] !== i) {
        root[i] = root[root[i]]
        i = root[i]
      }
      return i
    }
    const corners = mesh.index ? mesh.index.length : count
    for (let f = 0; f + 2 < corners; f += 3) {
      const a = top(ids[mesh.index ? mesh.index[f] : f])
      for (let k = 1; k < 3; k += 1) {
        const b = top(ids[mesh.index ? mesh.index[f + k] : f + k])
        if (a !== b) root[b] = top(a)
      }
    }
    const size = new Uint32Array(welded)
    const piece = new Uint32Array(count)
    for (let i = 0; i < count; i += 1) {
      piece[i] = top(ids[i])
      size[piece[i]] += 1
    }

    /* A few points of each piece are asked: more of a large one, and enough of a small one. */
    const met = new Uint32Array(welded)
    const yes = new Uint32Array(welded)
    const no = new Uint32Array(welded)
    const asked: Array<number> = []
    const said: Array<number> = []
    for (let i = 0; i < count; i += 1) {
      const p = piece[i]
      const every = Math.max(
        1,
        Math.floor(size[p] / Math.max(16, (ASKED * size[p]) / total)),
      )
      met[p] += 1
      if (met[p] % every !== 0) continue
      const vote = ask(mesh, i)
      if (vote === 0) continue
      if (vote > 0) yes[p] += 1
      else no[p] += 1
      asked.push(
        mesh.points[i * 3],
        mesh.points[i * 3 + 1],
        mesh.points[i * 3 + 2],
      )
      said.push(vote > 0 ? p + 1 : -p - 1)
    }

    const near = 0.05 * metre
    let votes: CellTable | null = null
    const out = new Uint8Array(count)
    let any = false
    for (let i = 0; i < count; i += 1) {
      const p = piece[i]
      const all = yes[p] + no[p]
      if (yes[p] === 0) continue
      if (yes[p] >= CLEAR_CUT * all) out[i] = 1
      else if (no[p] < CLEAR_CUT * all) {
        // One piece of both: a body and its belt made as one. Each point as those of the piece near it said.
        votes ??= new CellTable(asked, said.length, near)
        let sum = 0
        votes.round(
          mesh.points[i * 3],
          mesh.points[i * 3 + 1],
          mesh.points[i * 3 + 2],
          near,
          (j, apart) => {
            if (Math.abs(said[j]) - 1 === p)
              sum += Math.sign(said[j]) * (1 - Math.sqrt(apart) / near)
          },
        )
        if (sum > 0) out[i] = 1
      }
      if (out[i]) any = true
    }
    return any ? out : null
  })
}
