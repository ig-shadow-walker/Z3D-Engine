import { facesOf } from './cloth-faces'
import type { ClothRig } from './cloth-rig'
import {
  heightOver,
  PLANE,
  restOf,
  skinNow,
  TIES,
  type ClothTies,
} from './cloth-skin'
import { weldMap } from './weld'

/**
 * THE LAST WORD ON WHAT IS SEEN (Aryan, 2026-12-27: "prevent poking at any level"). The solver keeps a
 * garment's HANDLES out of the skin, and they are four centimetres and more apart: between them a knee
 * still came through, and what the bones hold (a collar under a hood, a robe under a belt) no handle moves
 * at all. So each point about to be drawn is looked at against the real skin (`cloth-skin.ts`), and one
 * that is under it is lifted to just above it; one that has come through a belt or a cape is put back
 * under that. Nothing here is fed back to the solver: it settles millimetres.
 *
 * Which skin is under a point is asked from where its own handle knows it is over (`ClothTies.now`), or
 * from where it was itself the frame before, so a drawn point can no more take the back of a leg for its
 * front than the cloth can.
 *
 * AND BETWEEN THE POINTS: a garment is flat between them and a knee is round, so skin came through the
 * middle of a triangle whose three corners were all well over it. The long edges are looked at along their
 * length too, and both ends lifted by what is missing there.
 *
 * A LINING STAYS INSIDE ITS CLOTH: how near the skin a point may come grows with how far from it it was
 * made (`nearest`), and the two faces of thick cloth are lifted by the same, whichever of them had to be
 * (`cloth-faces.ts`). A SEAM STAYS SHUT: points at one place are one point here.
 *
 * A LIFT COMES AT ONCE AND GOES GENTLY: a point right at the skin was lifted in one frame and not in the
 * next, and the cloth trembled there.
 *
 * WHAT IT COSTS: the skin is looked up once for each patch of about a centimetre, for no more than
 * `patches` of them, and once or twice for each long edge that is near the skin, of no more than `edges`.
 */

/** A patch is this wide (metres) or wider, for no more than so many of them; an edge this long is looked at between its ends, once for each such length. */
const PATCH = 0.01
const EDGE = 0.025
export const COVER_MOST = { patches: 5000, edges: 6000, every: 1 }
/** The same on a phone, and only in every second frame: what was lifted stays lifted in between. */
export const COVER_LIGHT = { patches: 1800, edges: 1500, every: 2 }
/** How far off the skin a drawn point is kept (metres): made right on it, and made well off it. */
const ON_SKIN = 0.0018
const OFF_SKIN = 0.007
/**
 * A point this deep (metres) is lifted whole; twice as deep, not at all. The solver has had its say, and what
 * it leaves is about a centimetre: a point deeper than that is asked about the wrong fold, and lifted all the
 * same it crumpled a coat that lay well (its chest and cuffs, the day this was made).
 */
const DEEPEST = 0.012
/** What is seen from the side of the skin's edge is not over it: this many spacings aside it still is, and from there to the second less and less. */
const ASIDE = 1.3
const BESIDE = 3
/** The same for what lies over the garment: cloth beside a belt stands out past it, as it should. */
const ASIDE_OVER = 0.6
const BESIDE_OVER = 1.4
/** Spacings of the skin's points off it past which a patch of cloth is not under it anywhere. */
const CLEAR_OF = 2.5
/** Passes in which a point's neighbours come up with it, so what is lifted is a swell and not a spike. */
const SWELL = 2
/** Seconds a lift takes to come, and to go again: at once, near enough, and gently. */
const COMES = 0.012
const GOES = 0.08

export type ClothCover = {
  /**
   * Moves the points of `at` (the scene, three each) that are under the skin or through what lies over them.
   * `shift`: what the skin's points have added. `dt`: seconds since the last time.
   */
  settle: (
    at: Float32Array,
    shift: { x: number; y: number; z: number },
    dt: number,
  ) => void
  /** The cloth starts again: what skin each patch was over no longer holds. */
  forget: () => void
}

/** How near the skin a point may come, by how far off it was made; `rise`: what of that is only what stands out round there. */
const nearest = (off: number, rise: number, metre: number) =>
  off <= 0
    ? Math.max(off, -rise) + ON_SKIN * metre
    : ON_SKIN * metre +
      OFF_SKIN * metre * (1 - Math.exp(-off / (OFF_SKIN * metre)))

/**
 * `made`: the garment's points as it was made, in the space the handles rest in, and its triangles
 * (`index`). `surfaces`: what its handles are tied to, the one with the last word last. `metre`: the
 * garment's own units in a metre. `scaleNow`: scene units in one of the garment's own. `pressed`: the handles
 * a hand presses now (`ClothSim.pressed`): what is under a hand is not lifted through it.
 */
export function createClothCover(
  rig: ClothRig,
  made: Float32Array,
  index: ArrayLike<number> | null,
  surfaces: ReadonlyArray<ClothTies>,
  metre: number,
  scaleNow: () => number,
  pressed: Uint8Array | null = null,
  most = COVER_MOST,
): ClothCover | null {
  const drawn = made.length / 3
  if (surfaces.length === 0 || drawn === 0) return null

  /* ONE POINT FOR EACH PLACE. */
  const { ids, count: total } = weldMap(made, 1e-5 * metre)
  const own = new Uint32Array(total)
  const points = new Float32Array(total * 3)
  const first = new Int32Array(total).fill(-1)
  for (let i = 0; i < drawn; i += 1) {
    const w = ids[i]
    if (first[w] >= 0) continue
    first[w] = i
    own[w] = rig.own[i]
    for (let k = 0; k < 3; k += 1) points[w * 3 + k] = made[i * 3 + k]
  }

  /* THE PATCHES: points close together that are drawn by the same handle. */
  let leaders: Array<number> = []
  const patch = new Uint32Array(total)
  for (let size = PATCH * metre; ; size *= 1.35) {
    const cells = new Map<string, number>()
    leaders = []
    for (let i = 0; i < total; i += 1) {
      const key = `${Math.floor(points[i * 3] / size)},${Math.floor(points[i * 3 + 1] / size)},${Math.floor(points[i * 3 + 2] / size)},${own[i]}`
      let cell = cells.get(key)
      if (cell === undefined) {
        cell = leaders.length
        cells.set(key, cell)
        leaders.push(i)
      }
      patch[i] = cell
    }
    if (leaders.length <= Math.max(most.patches, rig.count)) break
  }
  const count = leaders.length
  /** The points of each patch, one patch after another. */
  const patchStart = new Uint32Array(count + 1)
  for (let i = 0; i < total; i += 1) patchStart[patch[i] + 1] += 1
  for (let l = 0; l < count; l += 1) patchStart[l + 1] += patchStart[l]
  const patchPoint = new Uint32Array(total)
  const filled = patchStart.slice()
  for (let i = 0; i < total; i += 1) patchPoint[filled[patch[i]]++] = i

  /* THE LONG EDGES, the longest first. */
  const long: Array<[number, number, number]> = []
  const known = new Set<number>()
  const corners = index ? index.length : drawn
  for (let f = 0; f + 2 < corners; f += 3) {
    for (let k = 0; k < 3; k += 1) {
      const p = ids[index ? index[f + k] : f + k]
      const q = ids[index ? index[f + ((k + 1) % 3)] : f + ((k + 1) % 3)]
      const a = Math.min(p, q)
      const b = Math.max(p, q)
      const size = Math.hypot(
        points[a * 3] - points[b * 3],
        points[a * 3 + 1] - points[b * 3 + 1],
        points[a * 3 + 2] - points[b * 3 + 2],
      )
      if (size < EDGE * metre || known.has(a * total + b)) continue
      known.add(a * total + b)
      long.push([a, b, size])
    }
  }
  long.sort((a, b) => b[2] - a[2])
  /** Along each edge, the places looked at: its two ends and how far along. */
  const between: Array<[number, number, number]> = []
  for (const [a, b, size] of long) {
    const times = Math.min(
      3,
      Math.max(1, Math.round(size / (EDGE * metre)) - 1),
    )
    if (between.length + times > most.edges) break
    for (let k = 1; k <= times; k += 1) between.push([a, b, k / (times + 1)])
  }
  const ends = Uint32Array.from(between.flatMap(([a, b]) => [a, b]))
  const along = Float32Array.from(between, ([, , t]) => t)

  /* HOW FAR FROM EACH SURFACE EACH POINT WAS MADE: as the handle it is drawn by knows it. */
  const plane = new Float32Array(PLANE)
  const layers = surfaces.map((ties) => {
    const atRest = restOf(ties.skin)
    const over = new Uint8Array(count * TIES)
    const least = new Float32Array(total * TIES)
    const leastBetween = new Float32Array(along.length * TIES)
    const planes = new Float32Array(count * TIES * PLANE)
    const last = new Int32Array(count * TIES).fill(-1)
    for (let slot = 0; slot < TIES; slot += 1) {
      leaders.forEach((i, l) => {
        const o = own[i] * TIES + slot
        // What the bones hold moves with the skin nearest it, and is asked about that alone.
        if (ties.made[o] < 0 || (slot > 0 && rig.held[own[i]])) return
        const k = l * TIES + slot
        last[k] = skinNow(
          atRest,
          ties.made[o],
          ties.limb[o],
          0,
          points[i * 3],
          points[i * 3 + 1],
          points[i * 3 + 2],
          12,
          planes,
          k * PLANE,
        )
        over[k] = 1
      })
      for (let i = 0; i < total; i += 1) {
        const k = patch[i] * TIES + slot
        if (!over[k]) continue
        const p = k * PLANE
        least[i * TIES + slot] = nearest(
          heightOver(
            planes,
            p,
            points[i * 3],
            points[i * 3 + 1],
            points[i * 3 + 2],
          ),
          planes[p + 12],
          metre,
        )
      }
      for (let e = 0; e < along.length; e += 1) {
        const a = ends[e * 2]
        const b = ends[e * 2 + 1]
        const k = patch[a] * TIES + slot
        if (!over[k]) continue
        const t = along[e]
        const x = points[a * 3] + (points[b * 3] - points[a * 3]) * t
        const y =
          points[a * 3 + 1] + (points[b * 3 + 1] - points[a * 3 + 1]) * t
        const z =
          points[a * 3 + 2] + (points[b * 3 + 2] - points[a * 3 + 2]) * t
        const limb = ties.limb[own[a] * TIES + slot]
        skinNow(atRest, last[k], limb, 0, x, y, z, 8, plane, 0)
        leastBetween[e * TIES + slot] = nearest(
          heightOver(plane, 0, x, y, z),
          plane[12],
          metre,
        )
      }
    }
    /** The patches, and the places along edges, that have some of this surface under them: for each slot. */
    const patchesOver = Array.from({ length: TIES }, (_, slot) =>
      Uint32Array.from(leaders.keys()).filter((l) => over[l * TIES + slot]),
    )
    const edgesOver = Array.from({ length: TIES }, (_, slot) =>
      Uint32Array.from(along.keys()).filter(
        (e) =>
          over[patch[ends[e * 2]] * TIES + slot] ||
          over[patch[ends[e * 2 + 1]] * TIES + slot],
      ),
    )
    return {
      ties,
      patchesOver,
      edgesOver,
      least,
      leastBetween,
      planes,
      /** How much each patch is over the skin now (0–1), how high (scene units; `Infinity`: not near it), and the skin each was last over. */
      now: new Float32Array(count * TIES),
      high: new Float32Array(count * TIES).fill(Infinity),
      last,
      /** 1 where the skin was looked for in the frame before: it is only carried along in this one. */
      known: new Uint8Array(count * TIES),
      /** Where that skin was then, and which way it faced. */
      stood: new Float32Array(count * TIES * 6),
      /** The same for each place along an edge, and what was found there: the way it was lifted, and how far. */
      felt: new Uint8Array(along.length * TIES),
      found: new Float32Array(along.length * TIES * 4),
    }
  })

  /* WHAT EACH POINT IS JOINED TO. */
  const joined: Array<Set<number>> = Array.from(
    { length: total },
    () => new Set(),
  )
  for (let f = 0; f + 2 < corners; f += 3) {
    for (let k = 0; k < 3; k += 1) {
      const a = ids[index ? index[f + k] : f + k]
      const b = ids[index ? index[f + ((k + 1) % 3)] : f + ((k + 1) % 3)]
      if (a === b) continue
      joined[a].add(b)
      joined[b].add(a)
    }
  }
  const joinStart = new Uint32Array(total + 1)
  joined.forEach((to, i) => (joinStart[i + 1] = joinStart[i] + to.size))
  const joinedTo = Uint32Array.from(joined.flatMap((to) => [...to]))

  const faces = facesOf(points, ids, index, metre)

  const at = new Float32Array(total * 3)
  const wanted = new Float32Array(total * 3)
  const swell = new Float32Array(total * 3)
  const met = new Uint8Array(total)
  const meets = new Uint32Array(total)
  const before = new Float32Array(total * 3)
  /** What each point was lifted by the last time, in the scene; and whether that still holds. */
  const lift = new Float32Array(total * 3)
  let settled = false
  /** Seconds, and frames, since it was last worked out. */
  let waited = 0
  let since = 0
  /** Which half of the patches and the edges goes by what was found in the last frame. */
  let turn = 0

  /** The two faces of thick cloth by the same: each point at least as the face behind it, and the corners there at least as the point. */
  const together = () => {
    const { backed, behind, share } = faces
    let round = 0
    const least = (i: number, x: number, y: number, z: number) => {
      const w = i * 3
      if (!met[i]) {
        met[i] = 1
        meets[round] = i
        round += 1
        swell[w] = wanted[w]
        swell[w + 1] = wanted[w + 1]
        swell[w + 2] = wanted[w + 2]
      }
      if (x * x + y * y + z * z <= swell[w] * swell[w] + swell[w + 1] * swell[w + 1] + swell[w + 2] * swell[w + 2]) return
      swell[w] = x
      swell[w + 1] = y
      swell[w + 2] = z
    }
    for (let q = 0; q < backed.length; q += 1) {
      const i = backed[q]
      const x = wanted[i * 3]
      const y = wanted[i * 3 + 1]
      const z = wanted[i * 3 + 2]
      const a = behind[q * 3] * 3
      const b = behind[q * 3 + 1] * 3
      const c = behind[q * 3 + 2] * 3
      const u = share[q * 3]
      const v = share[q * 3 + 1]
      const w = share[q * 3 + 2]
      const bx = wanted[a] * u + wanted[b] * v + wanted[c] * w
      const by = wanted[a + 1] * u + wanted[b + 1] * v + wanted[c + 1] * w
      const bz = wanted[a + 2] * u + wanted[b + 2] * v + wanted[c + 2] * w
      if (bx !== 0 || by !== 0 || bz !== 0) least(i, bx, by, bz)
      if (x === 0 && y === 0 && z === 0) continue
      for (let k = 0; k < 3; k += 1) {
        const of = Math.min(1, 3 * share[q * 3 + k])
        if (of > 0) least(behind[q * 3 + k], x * of, y * of, z * of)
      }
    }
    for (let k = 0; k < round; k += 1) {
      const i = meets[k]
      const w = i * 3
      met[i] = 0
      wanted[w] = swell[w]
      wanted[w + 1] = swell[w + 1]
      wanted[w + 2] = swell[w + 2]
      swell[w] = 0
      swell[w + 1] = 0
      swell[w + 2] = 0
    }
  }

  const raise = (scene: Float32Array) => {
    for (let i = 0; i < drawn; i += 1) {
      const w = ids[i] * 3
      scene[i * 3] += lift[w]
      scene[i * 3 + 1] += lift[w + 1]
      scene[i * 3 + 2] += lift[w + 2]
    }
  }

  const settle: ClothCover['settle'] = (scene, shift, delta) => {
    waited += delta
    since += 1
    if (settled && since < most.every) {
      raise(scene)
      return
    }
    const dt = waited
    waited = 0
    since = 0
    const scale = scaleNow()
    const deepest = DEEPEST * metre * scale
    for (let w = 0; w < total; w += 1) {
      const i = first[w] * 3
      at[w * 3] = scene[i] + shift.x
      at[w * 3 + 1] = scene[i + 1] + shift.y
      at[w * 3 + 2] = scene[i + 2] + shift.z
    }
    before.set(at)
    turn = 1 - turn
    /** How much of what is missing is made up. */
    const lifted = (need: number) =>
      need <= 0 || need >= 2 * deepest
        ? 0
        : need <= deepest
          ? need
          : need * (2 - need / deepest)

    for (const layer of layers) {
      const { ties, planes, now, high, known, stood } = layer
      const { patchesOver, edgesOver } = layer
      const { least, leastBetween, last, felt, found } = layer
      const { skin } = ties
      const wide = skin.spacing * scale
      const body = layer === layers[layers.length - 1]
      const all = body ? ASIDE : ASIDE_OVER
      const none = body ? BESIDE : BESIDE_OVER
      /** How much a place so far aside (squared) is over the skin. */
      const under = (aside: number) =>
        Math.min(
          1,
          Math.max(
            0,
            (none - Math.sqrt(Math.max(0, aside)) / wide) / (none - all),
          ),
        )
      for (let slot = 0; slot < TIES; slot += 1) {
        /* EACH PATCH: the skin under its leader. */
        for (const l of patchesOver[slot]) {
          const k = l * TIES + slot
          now[k] = 0
          high[k] = Infinity
          const i = leaders[l]
          if (pressed && pressed[own[i]]) continue
          const o = own[i] * TIES + slot
          const x = at[i * 3]
          const y = at[i * 3 + 1]
          const z = at[i * 3 + 2]
          let from = ties.now[o]
          let h = from * 3
          let far =
            (x - skin.at[h]) ** 2 +
            (y - skin.at[h + 1]) ** 2 +
            (z - skin.at[h + 2]) ** 2
          if (last[k] >= 0 && last[k] !== from) {
            const b = last[k] * 3
            const apart =
              (x - skin.at[b]) ** 2 +
              (y - skin.at[b + 1]) ** 2 +
              (z - skin.at[b + 2]) ** 2
            if (apart < far) {
              far = apart
              from = last[k]
              h = b
            }
          }
          // Well off the skin: nothing here can be under it.
          const off =
            (x - skin.at[h]) * skin.normal[h] +
            (y - skin.at[h + 1]) * skin.normal[h + 1] +
            (z - skin.at[h + 2]) * skin.normal[h + 2]
          if (off > CLEAR_OF * wide) {
            last[k] = from
            known[k] = 0
            continue
          }
          const p = k * PLANE
          if (known[k] && (l & 1) === turn && last[k] === from) {
            // Looked for in the last frame: what was found then has moved with the skin.
            for (let c = 0; c < 3; c += 1) {
              planes[p + c] += skin.at[h + c] - stood[k * 6 + c]
              planes[p + 3 + c] += skin.normal[h + c] - stood[k * 6 + 3 + c]
            }
            known[k] = 0
          } else {
            last[k] = skinNow(
              skin,
              from,
              ties.limb[o],
              least[i * TIES + slot] * scale,
              x,
              y,
              z,
              8,
              planes,
              p,
              scale,
            )
            known[k] = 1
            const to = last[k] * 3
            for (let c = 0; c < 3; c += 1) {
              stood[k * 6 + c] = skin.at[to + c]
              stood[k * 6 + 3 + c] = skin.normal[to + c]
            }
          }
          const dx = x - planes[p]
          const dy = y - planes[p + 1]
          const dz = z - planes[p + 2]
          const out =
            dx * planes[p + 3] + dy * planes[p + 4] + dz * planes[p + 5]
          const whole = dx * dx + dy * dy + dz * dz
          high[k] = Math.max(out - planes[p + 12], 0)
          now[k] =
            out - planes[p + 12] < 2 * wide ? under(whole - out * out) : 0
          if (now[k] === 0) {
            high[k] = Math.sqrt(whole)
            continue
          }
          /* And its points, off that. */
          for (let q = patchStart[l]; q < patchStart[l + 1]; q += 1) {
            const w = patchPoint[q]
            const v = w * 3
            const need =
              least[w * TIES + slot] * scale -
              heightOver(planes, p, at[v], at[v + 1], at[v + 2])
            if (need <= 0) continue
            const up = now[k] * lifted(need)
            at[v] += planes[p + 3] * up
            at[v + 1] += planes[p + 4] * up
            at[v + 2] += planes[p + 5] * up
          }
        }
        /* BETWEEN THE POINTS. */
        for (const e of edgesOver[slot]) {
          const a = ends[e * 2]
          const b = ends[e * 2 + 1]
          const m = e * TIES + slot
          if (felt[m] && (e & 1) === turn) {
            // Looked at in the last frame: the same again, and looked at anew in the next.
            felt[m] = 0
            const more = found[m * 4 + 3]
            if (more === 0) continue
            const t = along[e]
            for (let c = 0; c < 3; c += 1) {
              at[a * 3 + c] += found[m * 4 + c] * more * (1 - t)
              at[b * 3 + c] += found[m * 4 + c] * more * t
            }
            continue
          }
          felt[m] = 1
          found[m * 4 + 3] = 0
          const ka = patch[a] * TIES + slot
          const kb = patch[b] * TIES + slot
          const k = high[ka] <= high[kb] ? ka : kb
          if (high[k] === Infinity) continue
          const va = a * 3
          const vb = b * 3
          const ex = at[vb] - at[va]
          const ey = at[vb + 1] - at[va + 1]
          const ez = at[vb + 2] - at[va + 2]
          // The nearer end is further off than half its length: the round of nothing reaches the middle.
          if (high[k] ** 2 > 0.25 * (ex * ex + ey * ey + ez * ez)) continue
          const t = along[e]
          const x = at[va] + ex * t
          const y = at[va + 1] + ey * t
          const z = at[va + 2] + ez * t
          const need = leastBetween[e * TIES + slot] * scale
          // Off the plane its nearer end is over, and a limb only falls away from that: nothing to look for.
          if (heightOver(planes, k * PLANE, x, y, z) > need + 0.5 * wide)
            continue
          skinNow(
            skin,
            last[k],
            ties.limb[own[k === ka ? a : b] * TIES + slot],
            need,
            x,
            y,
            z,
            4,
            plane,
            0,
            scale,
          )
          const out = heightOver(plane, 0, x, y, z)
          if (out >= need) continue
          const dx = x - plane[0]
          const dy = y - plane[1]
          const dz = z - plane[2]
          const up = out + plane[12]
          const more =
            (under(dx * dx + dy * dy + dz * dz - up * up) *
              lifted(need - out)) /
            ((1 - t) * (1 - t) + t * t)
          if (more === 0) continue
          found[m * 4] = plane[3]
          found[m * 4 + 1] = plane[4]
          found[m * 4 + 2] = plane[5]
          found[m * 4 + 3] = more
          for (let c = 0; c < 3; c += 1) {
            at[va + c] += plane[3 + c] * more * (1 - t)
            at[vb + c] += plane[3 + c] * more * t
          }
        }
      }
    }
    const comes = settled ? 1 - Math.exp(-dt / COMES) : 1
    const goes = settled ? 1 - Math.exp(-dt / GOES) : 1
    settled = true
    for (let i = 0; i < total * 3; i += 1) wanted[i] = at[i] - before[i]
    for (let pass = 0; pass < SWELL; pass += 1) {
      // Only round what is lifted: most of a garment is not.
      let round = 0
      for (let i = 0; i < total; i += 1) {
        const w = i * 3
        const x = wanted[w]
        const y = wanted[w + 1]
        const z = wanted[w + 2]
        if (x === 0 && y === 0 && z === 0) continue
        for (let k = joinStart[i]; k < joinStart[i + 1]; k += 1) {
          const j = joinedTo[k]
          if (!met[j]) {
            met[j] = 1
            meets[round] = j
            round += 1
          }
          swell[j * 3] += x
          swell[j * 3 + 1] += y
          swell[j * 3 + 2] += z
        }
      }
      for (let k = 0; k < round; k += 1) {
        const i = meets[k]
        const w = i * 3
        const of = joinStart[i + 1] - joinStart[i]
        const x = swell[w] / of
        const y = swell[w + 1] / of
        const z = swell[w + 2] / of
        met[i] = 0
        swell[w] = 0
        swell[w + 1] = 0
        swell[w + 2] = 0
        if (
          x * x + y * y + z * z <=
          wanted[w] ** 2 + wanted[w + 1] ** 2 + wanted[w + 2] ** 2
        )
          continue
        wanted[w] = x
        wanted[w + 1] = y
        wanted[w + 2] = z
      }
    }
    together()
    for (let w = 0; w < total * 3; w += 3) {
      const x = wanted[w]
      const y = wanted[w + 1]
      const z = wanted[w + 2]
      const share =
        x * x + y * y + z * z >=
        lift[w] ** 2 + lift[w + 1] ** 2 + lift[w + 2] ** 2
          ? comes
          : goes
      lift[w] += (x - lift[w]) * share
      lift[w + 1] += (y - lift[w + 1]) * share
      lift[w + 2] += (z - lift[w + 2]) * share
    }
    raise(scene)
  }
  return {
    settle,
    forget: () => {
      settled = false
      for (const { last, known, felt } of layers) {
        last.fill(-1)
        known.fill(0)
        felt.fill(0)
      }
    },
  }
}
