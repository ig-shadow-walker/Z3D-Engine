/**
 * A GARMENT'S HANDLES (2026-12-15) — what the cloth is simulated on.
 *
 * WHAT WAS WRONG: the cloth was simulated on about 1,500 of the garment's own points, joined by its own
 * triangles. A generated garment's triangles are not cloth: they come in loose islands, with a dagger,
 * a pocket watch and three belts fused into a skirt, pleats baked in, two layers a few millimetres
 * apart. Every one of those found its own way to break — a sheath shredded into ribbons, pleats
 * flickering, a panel caught on the wrong side of a leg — and any point that was not pinned was free to
 * fall off the body.
 *
 * NOW the garment is never simulated itself. A few hundred HANDLES are spread evenly over it, a
 * hand's width apart, wherever it has points and whatever its triangles are like. Each handle moves
 * with the body's bones as the cloth round it does, and the simulation (`cloth-sim.ts`) only ever moves
 * a handle a bounded way from there. Every drawn point follows the four handles nearest it — so layers
 * and pleats and whatever is fused into the cloth move together, and nothing can tear, because nothing
 * drawn is joined by a triangle that matters.
 *
 * A HANDLE IS A BONE: a place and a turn, and each drawn point four of them with a share each. That is
 * what a skinned mesh is in every engine, so a garment on its handles is drawn by three.js, Unity and
 * Unreal alike with no shader of ours — the engine only has to say where the handles are each frame.
 *
 * NEAR IS NOT ONLY NEAR IN SPACE: a sleeve hangs a finger's width from the coat's side and is carried
 * by other bones. Handles and points count as near when they are near AND carried alike, so the sleeve's
 * handles do not pull the side of the coat with them.
 *
 * CARRIED ALIKE IS ASKED OF LIMBS, NOT OF BONES (Aryan's recording, 2026-12-16: a skirt of two layers
 * four millimetres apart, the inner one coming through the outer as she walked, and shards of it
 * standing out at the belt). An automatic rig had given that skirt to the pelvis, the waist and the
 * spine in blotches, and each blotch counted as cloth of its own: one point in ten followed other
 * handles than the point of the other layer right behind it, and the two layers went their own ways.
 * The trunk is one carrier, and each arm or leg is one (`carrier`); and two things are carried alike
 * until their shares differ by a good part (`CARRIED_ALIKE`), since a rig gives a lining more of the
 * leg it lies nearer than the cloth over it.
 *
 * AND A POINT FOLLOWS ITS HANDLES BY WHERE IT IS ON THE SHEET, NOT BY WHICH LAYER OF IT IT IS IN: the
 * way through the cloth's thickness is taken out of each point before its handles are chosen (see
 * `EACH POINT'S HANDLES` below), so a lining, a pleat and the cloth over them have the same handles
 * with the same shares and cannot pass through each other.
 *
 * Plain numbers in and out, no engine's types: the same builder can be written in any language, and
 * what it gives can be saved with the model so that nothing has to build it again.
 */

/** Handles each drawn point follows. */
export const NEAR = 4
/** Bones each handle is carried by. */
export const CARRIED = 6

/** How many of a garment's points the handles are chosen among: more only costs time. */
const POOL = 16000
/** Two things carried by wholly different bones count as this many spacings further apart. */
const CARRIED_APART = 2.2
/**
 * Two things count as carried alike until their shares differ by this much — the squared distance
 * between them, 2 when they share no carrier. 0.3 is a point 80% the trunk's beside one 42% the trunk's:
 * the layers of one cloth. A sleeve beside a coat's side differs by 1.6 and more.
 */
const CARRIED_ALIKE = 0.3
/** A handle's patch is a sheet — thin against its width — when its points spread through it under this share of how they spread across it (variances). */
const SHEET = 0.25
/** Handles each handle is joined to, and how far away (in spacings) one may be. */
const JOINED = 8
const JOINED_WITHIN = 2.8
/** A handle is held when this share of the points round it are pinned. */
const HELD = 0.5
/** How far a handle's own points may be counted to reach off its patch, in spacings. */
const DEPTH_MOST = 0.7

/** How far apart two things are carried, of 2, from the squared distance between their shares: nothing until `CARRIED_ALIKE`. */
const carriedApartOf = (differ: number) => (differ <= CARRIED_ALIKE ? 0 : ((differ - CARRIED_ALIKE) * 2) / (2 - CARRIED_ALIKE))

export type ClothRig = {
  /** How many handles. */
  count: number
  /** Where each handle rests, in the space the points were given in (three numbers each). */
  rest: Float32Array
  /** The bones each handle is carried by (CARRIED each, as the points' own skin indices) and each one's share. */
  bones: Uint16Array
  shares: Float32Array
  /** 1 where a handle is held to the body: it stays where the bones carry it. */
  held: Uint8Array
  /** Pairs of handles joined in the net. */
  edges: Uint32Array
  /** How far along the cloth each handle is from the nearest held one (0 for a held one; Infinity when none is held). */
  along: Float32Array
  /** That held handle, or -1. */
  anchor: Int32Array
  /**
   * The handle next to each one on the way to where it is held, or -1 (a held one; one nothing holds).
   * Cloth hangs from where it is held, so each handle hangs from this one.
   */
  parent: Int32Array
  /** The handles that have a parent, each after its parent. */
  order: Uint32Array
  /** How far each handle's own points reach off its patch, on either face: pleats, a lining. */
  depth: Float32Array
  /** How much of each handle the body's trunk carries, 0–1: that much of it hangs down when the body leans. */
  hang: Float32Array
  /** For each drawn point: the handle whose patch it is in. */
  own: Uint32Array
  /** For each drawn point: its NEAR handles and each one's share — its skin, on the handles as bones. */
  near: Float32Array
  weights: Float32Array
  /** How far apart neighbouring handles are. */
  spacing: number
}

/** Unit vector along the direction a symmetric 3×3 matrix (its six numbers) squashes most: a patch's normal. */
function thinnest(xx: number, yy: number, zz: number, xy: number, xz: number, yz: number, out: Float32Array): boolean {
  const off = xy * xy + xz * xz + yz * yz
  const q = (xx + yy + zz) / 3
  const p2 = (xx - q) ** 2 + (yy - q) ** 2 + (zz - q) ** 2 + 2 * off
  if (p2 < 1e-18) return false
  const p = Math.sqrt(p2 / 6)
  const a = (xx - q) / p
  const b = (yy - q) / p
  const c = (zz - q) / p
  const d = xy / p
  const e = xz / p
  const f = yz / p
  const half = Math.min(1, Math.max(-1, (a * (b * c - f * f) - d * (d * c - f * e) + e * (d * f - b * e)) / 2))
  // The smallest of the three: the one the points spread least along.
  const least = q + 2 * p * Math.cos(Math.acos(half) / 3 + (2 * Math.PI) / 3)
  // Any two rows of (matrix − least) are across that direction: it is along their cross product.
  const r0 = [xx - least, xy, xz]
  const r1 = [xy, yy - least, yz]
  const r2 = [xz, yz, zz - least]
  let best = 0
  for (const [u, v] of [[r0, r1], [r0, r2], [r1, r2]]) {
    const x = u[1] * v[2] - u[2] * v[1]
    const y = u[2] * v[0] - u[0] * v[2]
    const z = u[0] * v[1] - u[1] * v[0]
    const size = x * x + y * y + z * z
    if (size <= best) continue
    best = size
    out[0] = x
    out[1] = y
    out[2] = z
  }
  if (best < 1e-24) return false
  const size = Math.sqrt(best)
  out[0] /= size
  out[1] /= size
  out[2] /= size
  return true
}

/**
 * The handles for a garment. `points`: its points at rest (any space with the same measure as
 * `spacing`). `skinIndex`/`skinWeight`: the bones carrying each point, four each. `pinned`: 1 for each
 * point held to the body. `spacing`: how far apart handles are wanted; `most`: how many at most (a large
 * garment then gets them further apart). `trunk`: 1 for each bone of the body's trunk (hips to head) —
 * without it no cloth is taken to hang from the trunk. `carrier`: for each bone, a number for what it
 * is part of — the trunk as one, each arm, each leg and anything else that hangs off the trunk as one
 * each; without it every bone is a carrier of its own.
 */
export function buildClothRig(
  points: Float32Array,
  skinIndex: ArrayLike<number>,
  skinWeight: ArrayLike<number>,
  pinned: Uint8Array,
  { spacing, most = 640, trunk = null, carrier = null }: { spacing: number; most?: number; trunk?: ArrayLike<number> | null; carrier?: ArrayLike<number> | null },
): ClothRig {
  const total = points.length / 3
  if (total === 0) {
    return {
      count: 0,
      rest: new Float32Array(0),
      bones: new Uint16Array(0),
      shares: new Float32Array(0),
      held: new Uint8Array(0),
      edges: new Uint32Array(0),
      along: new Float32Array(0),
      anchor: new Int32Array(0),
      parent: new Int32Array(0),
      order: new Uint32Array(0),
      depth: new Float32Array(0),
      hang: new Float32Array(0),
      own: new Uint32Array(0),
      near: new Float32Array(0),
      weights: new Float32Array(0),
      spacing,
    }
  }

  /* HOW EACH POINT IS CARRIED, for asking how alike two are: its bones' carriers, each with its share. */
  let kinIndex: ArrayLike<number> = skinIndex
  let kinWeight: ArrayLike<number> = skinWeight
  if (carrier) {
    const index = new Uint16Array(total * 4)
    const weight = new Float32Array(total * 4)
    for (let i = 0; i < total; i += 1) {
      for (let k = i * 4; k < i * 4 + 4; k += 1) {
        if (!(skinWeight[k] > 0)) continue
        const of = carrier[skinIndex[k]] ?? 0
        let slot = i * 4
        while (weight[slot] > 0 && index[slot] !== of) slot += 1
        index[slot] = of
        weight[slot] += skinWeight[k]
      }
    }
    kinIndex = index
    kinWeight = weight
  }

  /*
   * WHERE THE HANDLES GO: each new one the point furthest from all the handles so far — furthest in
   * space AND in how it is carried, as everything here measures "near". Measured in space alone, a
   * sleeve lying a finger's width from the coat's side was covered by the side's handles and got none
   * of its own: its points then followed handles a hand's width up the sleeve, or the coat's.
   */
  const stride = Math.max(1, Math.ceil(total / POOL))
  const pool = Math.ceil(total / stride)
  const reach = new Float32Array(pool).fill(Infinity)
  /** How far in space alone each pool point is from the handle it is nearest (squared). */
  const off = new Float32Array(pool).fill(Infinity)
  /** Each pool point's shares, squared and summed (see `sizes` below). */
  const poolSize = new Float32Array(pool)
  for (let p = 0; p < pool; p += 1) for (let k = 0; k < 4; k += 1) poolSize[p] += kinWeight[p * stride * 4 + k] ** 2
  const carriedSeed = (CARRIED_APART * spacing) ** 2 / 2
  const seeds: Array<number> = []
  // The first: the garment's highest point — the same garment always gets the same handles.
  let next = 0
  for (let p = 1; p < pool; p += 1) if (points[p * stride * 3 + 1] > points[next * stride * 3 + 1]) next = p
  let gap = Infinity
  while (seeds.length < most) {
    const seed = next * stride
    seeds.push(seed)
    const sx = points[seed * 3]
    const sy = points[seed * 3 + 1]
    const sz = points[seed * 3 + 2]
    const seedSize = poolSize[next]
    let far = -1
    for (let p = 0; p < pool; p += 1) {
      const i = p * stride * 3
      const dx = points[i] - sx
      const dy = points[i + 1] - sy
      const dz = points[i + 2] - sz
      const d = dx * dx + dy * dy + dz * dz
      if (d < reach[p]) {
        // Nearer in space than any handle so far: only then is it worth asking how alike the two are carried.
        const j = p * stride * 4
        let shared = 0
        for (let k = 0; k < 4; k += 1) {
          const share = kinWeight[j + k]
          if (share <= 0) continue
          const bone = kinIndex[j + k]
          for (let s = 0; s < 4; s += 1) if (kinWeight[seed * 4 + s] > 0 && kinIndex[seed * 4 + s] === bone) shared += share * kinWeight[seed * 4 + s]
        }
        const all = d + carriedSeed * carriedApartOf(poolSize[p] + seedSize - 2 * shared)
        if (all < reach[p]) {
          reach[p] = all
          off[p] = d
        }
      }
      if (reach[p] > far) {
        far = reach[p]
        next = p
      }
    }
    gap = Math.sqrt(Math.max(0, far))
    if (gap < spacing) break
  }
  const count = seeds.length
  // What the handles ended up apart, in space: the spacing asked, or more on a garment too large for `most`.
  let widest = 0
  for (let p = 0; p < pool; p += 1) if (off[p] > widest) widest = off[p]
  const apart = Math.max(spacing, Math.min(gap, Math.sqrt(widest)))
  const carriedApart = (CARRIED_APART * apart) ** 2 / 2

  let boneCount = 0
  for (let i = 0; i < total * 4; i += 1) if (skinWeight[i] > 0 && skinIndex[i] >= boneCount) boneCount = skinIndex[i] + 1
  boneCount = Math.max(1, boneCount)

  const rest = new Float32Array(count * 3)
  const bones = new Uint16Array(count * CARRIED)
  const shares = new Float32Array(count * CARRIED)
  /** Each handle's carriers and its share on each (what `kinIndex` is to a point), and those shares squared and summed — half of how differently two things are carried. */
  const kin = new Uint16Array(count * CARRIED)
  const kinShares = new Float32Array(count * CARRIED)
  const sizes = new Float32Array(count)
  const carriedBy = (n: number) => {
    const from = n * CARRIED
    kinShares.fill(0, from, from + CARRIED)
    for (let k = from; k < from + CARRIED; k += 1) {
      if (!(shares[k] > 0)) continue
      const of = carrier ? (carrier[bones[k]] ?? 0) : bones[k]
      let slot = from
      while (kinShares[slot] > 0 && kin[slot] !== of) slot += 1
      kin[slot] = of
      kinShares[slot] += shares[k]
    }
    sizes[n] = 0
    for (let k = from; k < from + CARRIED; k += 1) sizes[n] += kinShares[k] ** 2
  }
  seeds.forEach((seed, n) => {
    rest.set(points.subarray(seed * 3, seed * 3 + 3), n * 3)
    for (let k = 0; k < 4; k += 1) {
      bones[n * CARRIED + k] = skinIndex[seed * 4 + k]
      shares[n * CARRIED + k] = skinWeight[seed * 4 + k]
    }
    carriedBy(n)
  })

  /* A GRID OF THE HANDLES, to find the ones near a point without asking them all. */
  const lo = [Infinity, Infinity, Infinity]
  const hi = [-Infinity, -Infinity, -Infinity]
  for (let i = 0; i < points.length; i += 1) {
    const axis = i % 3
    if (points[i] < lo[axis]) lo[axis] = points[i]
    if (points[i] > hi[axis]) hi[axis] = points[i]
  }
  const cell = JOINED_WITHIN * apart
  const nx = Math.max(1, Math.ceil((hi[0] - lo[0]) / cell) + 1)
  const ny = Math.max(1, Math.ceil((hi[1] - lo[1]) / cell) + 1)
  const nz = Math.max(1, Math.ceil((hi[2] - lo[2]) / cell) + 1)
  const cellOf = (x: number, y: number, z: number) =>
    Math.min(nx - 1, Math.max(0, Math.floor((x - lo[0]) / cell))) +
    nx * (Math.min(ny - 1, Math.max(0, Math.floor((y - lo[1]) / cell))) + ny * Math.min(nz - 1, Math.max(0, Math.floor((z - lo[2]) / cell))))
  const starts = new Uint32Array(nx * ny * nz + 1)
  const listed = new Uint32Array(count)
  const grid = () => {
    starts.fill(0)
    for (let n = 0; n < count; n += 1) starts[cellOf(rest[n * 3], rest[n * 3 + 1], rest[n * 3 + 2]) + 1] += 1
    for (let c = 0; c < nx * ny * nz; c += 1) starts[c + 1] += starts[c]
    const fill = starts.slice(0, nx * ny * nz)
    for (let n = 0; n < count; n += 1) listed[fill[cellOf(rest[n * 3], rest[n * 3 + 1], rest[n * 3 + 2])]++] = n
  }

  /** The handles nearest a place carried by `w` (its carriers `b`, `slots` of them from `from`): fills `found`/`foundSq` (nearest first), returns how many. */
  const found = new Int32Array(JOINED + 1)
  const foundSq = new Float64Array(JOINED + 1)
  const nearestTo = (x: number, y: number, z: number, b: ArrayLike<number>, w: ArrayLike<number>, from: number, slots: number, size: number, want: number, skip: number): number => {
    let got = 0
    const cx = Math.min(nx - 1, Math.max(0, Math.floor((x - lo[0]) / cell)))
    const cy = Math.min(ny - 1, Math.max(0, Math.floor((y - lo[1]) / cell)))
    const cz = Math.min(nz - 1, Math.max(0, Math.floor((z - lo[2]) / cell)))
    for (let gz = Math.max(0, cz - 1); gz <= Math.min(nz - 1, cz + 1); gz += 1) {
      for (let gy = Math.max(0, cy - 1); gy <= Math.min(ny - 1, cy + 1); gy += 1) {
        for (let gx = Math.max(0, cx - 1); gx <= Math.min(nx - 1, cx + 1); gx += 1) {
          const c = gx + nx * (gy + ny * gz)
          for (let at = starts[c]; at < starts[c + 1]; at += 1) {
            const n = listed[at]
            if (n === skip) continue
            const dx = rest[n * 3] - x
            const dy = rest[n * 3 + 1] - y
            const dz = rest[n * 3 + 2] - z
            let d = dx * dx + dy * dy + dz * dz
            if (got === want && d >= foundSq[want - 1]) continue
            // How differently the two are carried: the squared distance between their shares.
            let shared = 0
            for (let k = 0; k < slots; k += 1) {
              const share = w[from + k]
              if (share <= 0) continue
              const bone = b[from + k]
              for (let s = n * CARRIED; s < n * CARRIED + CARRIED; s += 1) if (kinShares[s] > 0 && kin[s] === bone) shared += share * kinShares[s]
            }
            d += carriedApart * carriedApartOf(size + sizes[n] - 2 * shared)
            if (got === want && d >= foundSq[want - 1]) continue
            let slot = got < want ? got++ : want - 1
            while (slot > 0 && foundSq[slot - 1] > d) {
              foundSq[slot] = foundSq[slot - 1]
              found[slot] = found[slot - 1]
              slot -= 1
            }
            foundSq[slot] = d
            found[slot] = n
          }
        }
      }
    }
    return got
  }
  const sizeOf = (i: number) => kinWeight[i * 4] ** 2 + kinWeight[i * 4 + 1] ** 2 + kinWeight[i * 4 + 2] ** 2 + kinWeight[i * 4 + 3] ** 2

  /* EACH POINT'S HANDLE, and each handle moved to the middle of its points and carried as they are. */
  grid()
  const own = new Uint32Array(total)
  const members = new Float32Array(count)
  const middle = new Float64Array(count * 3)
  const carried = new Float32Array(count * boneCount)
  const votes = new Float32Array(count)
  for (let i = 0; i < total; i += 1) {
    const got = nearestTo(points[i * 3], points[i * 3 + 1], points[i * 3 + 2], kinIndex, kinWeight, i * 4, 4, sizeOf(i), 1, -1)
    // Further from every handle than the grid looks (a stray point): the nearest in space.
    let n = got > 0 ? found[0] : -1
    if (n < 0) {
      let best = Infinity
      for (let c = 0; c < count; c += 1) {
        const d = (rest[c * 3] - points[i * 3]) ** 2 + (rest[c * 3 + 1] - points[i * 3 + 1]) ** 2 + (rest[c * 3 + 2] - points[i * 3 + 2]) ** 2
        if (d < best) {
          best = d
          n = c
        }
      }
    }
    own[i] = n
    members[n] += 1
    middle[n * 3] += points[i * 3]
    middle[n * 3 + 1] += points[i * 3 + 1]
    middle[n * 3 + 2] += points[i * 3 + 2]
    votes[n] += pinned[i] ? 1 : 0
    for (let k = 0; k < 4; k += 1) if (skinWeight[i * 4 + k] > 0) carried[n * boneCount + skinIndex[i * 4 + k]] += skinWeight[i * 4 + k]
  }
  const held = new Uint8Array(count)
  for (let n = 0; n < count; n += 1) {
    if (members[n] === 0) continue
    rest[n * 3] = middle[n * 3] / members[n]
    rest[n * 3 + 1] = middle[n * 3 + 1] / members[n]
    rest[n * 3 + 2] = middle[n * 3 + 2] / members[n]
    held[n] = votes[n] >= HELD * members[n] ? 1 : 0
    // Its strongest bones, made whole.
    const from = n * boneCount
    let sum = 0
    for (let k = 0; k < CARRIED; k += 1) {
      let best = -1
      for (let b = 0; b < boneCount; b += 1) if (carried[from + b] > 0 && (best < 0 || carried[from + b] > carried[from + best])) best = b
      bones[n * CARRIED + k] = best < 0 ? 0 : best
      shares[n * CARRIED + k] = best < 0 ? 0 : carried[from + best]
      if (best >= 0) {
        sum += carried[from + best]
        carried[from + best] = 0
      }
    }
    for (let k = n * CARRIED; k < n * CARRIED + CARRIED; k += 1) shares[k] = sum > 0 ? shares[k] / sum : k === n * CARRIED ? 1 : 0
    carriedBy(n)
  }

  /*
   * EACH HANDLE'S PATCH: the way through it (the way its points spread least), whether it is a sheet —
   * thin against how wide it is — and how far its points reach off it, which is what the cloth is
   * thick with there.
   */
  const spread = new Float64Array(count * 6)
  for (let i = 0; i < total; i += 1) {
    const n = own[i]
    const x = points[i * 3] - rest[n * 3]
    const y = points[i * 3 + 1] - rest[n * 3 + 1]
    const z = points[i * 3 + 2] - rest[n * 3 + 2]
    spread[n * 6] += x * x
    spread[n * 6 + 1] += y * y
    spread[n * 6 + 2] += z * z
    spread[n * 6 + 3] += x * y
    spread[n * 6 + 4] += x * z
    spread[n * 6 + 5] += y * z
  }
  const normals = new Float32Array(count * 3)
  const flat = new Uint8Array(count)
  const sheet = new Uint8Array(count)
  const normal = new Float32Array(3)
  for (let n = 0; n < count; n += 1) {
    if (members[n] < 3) continue
    if (!thinnest(spread[n * 6], spread[n * 6 + 1], spread[n * 6 + 2], spread[n * 6 + 3], spread[n * 6 + 4], spread[n * 6 + 5], normal)) continue
    normals.set(normal, n * 3)
    flat[n] = 1
    const through =
      spread[n * 6] * normal[0] * normal[0] +
      spread[n * 6 + 1] * normal[1] * normal[1] +
      spread[n * 6 + 2] * normal[2] * normal[2] +
      2 * (spread[n * 6 + 3] * normal[0] * normal[1] + spread[n * 6 + 4] * normal[0] * normal[2] + spread[n * 6 + 5] * normal[1] * normal[2])
    const across = (spread[n * 6] + spread[n * 6 + 1] + spread[n * 6 + 2] - through) / 2
    // A ball of points (a button, a pouch) or a ring of them (a strap) has no side to be flattened to.
    if (through <= SHEET * across) sheet[n] = 1
  }
  const depth = new Float32Array(count)
  for (let i = 0; i < total; i += 1) {
    const n = own[i]
    if (!flat[n]) continue
    const off = Math.abs(
      (points[i * 3] - rest[n * 3]) * normals[n * 3] + (points[i * 3 + 1] - rest[n * 3 + 1]) * normals[n * 3 + 1] + (points[i * 3 + 2] - rest[n * 3 + 2]) * normals[n * 3 + 2],
    )
    if (off > depth[n]) depth[n] = off
  }
  for (let n = 0; n < count; n += 1) depth[n] = Math.min(depth[n], DEPTH_MOST * apart)

  /*
   * EACH POINT'S HANDLES: the NEAR nearest, each with less of a say the further it is, none at the one after.
   *
   * NEAREST TO WHERE THE POINT IS ON THE SHEET (2026-12-16). Asked from where the point itself is, a
   * point of a lining and the point of the cloth right over it — millimetres apart — were at different
   * distances from every handle near them, so they had different shares of them, and where the cloth
   * folded the lining came through it. So the point is first put on the sheet: what it stands off each
   * handle's patch, the way through that patch, is taken out of it, by that handle's share. Two points
   * one behind the other come to the same place and get the same handles and the same shares; a point
   * of a single layer is where it was. Only a patch that IS a sheet has a way through it, and a point
   * well off a patch (past half of `DEPTH_MOST`, fading to all of it) is not that sheet's to flatten: a
   * strap standing off the cloth, the far side of a narrow sleeve.
   */
  grid()
  const near = new Float32Array(total * NEAR)
  const weights = new Float32Array(total * NEAR)
  const offMost = DEPTH_MOST * apart
  /** Where a share reaches nothing: at the next handle out, or a little past the last when there is none. */
  const edgeOf = (got: number) => (got > NEAR ? Math.sqrt(foundSq[NEAR]) : Math.sqrt(foundSq[got - 1]) * 1.5 + 1e-9)
  for (let i = 0; i < total; i += 1) {
    let x = points[i * 3]
    let y = points[i * 3 + 1]
    let z = points[i * 3 + 2]
    const size = sizeOf(i)
    let got = nearestTo(x, y, z, kinIndex, kinWeight, i * 4, 4, size, NEAR + 1, -1)
    if (got > 0) {
      const edge = edgeOf(got)
      let sum = 0
      let ox = 0
      let oy = 0
      let oz = 0
      for (let k = 0; k < Math.min(NEAR, got); k += 1) {
        const share = Math.max(0, 1 - Math.sqrt(foundSq[k]) / edge) ** 2
        sum += share
        const n = found[k]
        if (!sheet[n]) continue
        const off = (x - rest[n * 3]) * normals[n * 3] + (y - rest[n * 3 + 1]) * normals[n * 3 + 1] + (z - rest[n * 3 + 2]) * normals[n * 3 + 2]
        const far = (Math.abs(off) / offMost - 0.5) * 2
        if (far >= 1) continue
        const taken = share * off * (far <= 0 ? 1 : 1 - far * far * (3 - 2 * far))
        ox += taken * normals[n * 3]
        oy += taken * normals[n * 3 + 1]
        oz += taken * normals[n * 3 + 2]
      }
      if (sum > 0 && (ox !== 0 || oy !== 0 || oz !== 0)) {
        x -= ox / sum
        y -= oy / sum
        z -= oz / sum
        got = nearestTo(x, y, z, kinIndex, kinWeight, i * 4, 4, size, NEAR + 1, -1)
      }
    }
    if (got === 0) {
      near[i * NEAR] = own[i]
      weights[i * NEAR] = 1
      continue
    }
    const kept = Math.min(NEAR, got)
    const edge = edgeOf(got)
    let sum = 0
    for (let k = 0; k < kept; k += 1) {
      const share = Math.max(0, 1 - Math.sqrt(foundSq[k]) / edge) ** 2
      near[i * NEAR + k] = found[k]
      weights[i * NEAR + k] = share
      sum += share
    }
    if (sum <= 0) {
      weights[i * NEAR] = 1
      sum = 1
    }
    for (let k = 0; k < kept; k += 1) weights[i * NEAR + k] /= sum
  }

  /* THE NET: each handle joined to those near it, and every loose piece of it to the rest. */
  const pairs = new Set<number>()
  const within = (JOINED_WITHIN * apart) ** 2
  for (let n = 0; n < count; n += 1) {
    const got = nearestTo(rest[n * 3], rest[n * 3 + 1], rest[n * 3 + 2], kin, kinShares, n * CARRIED, CARRIED, sizes[n], JOINED, n)
    for (let k = 0; k < got; k += 1) {
      if (foundSq[k] > within) break
      const other = found[k]
      pairs.add(n < other ? n * count + other : other * count + n)
    }
  }
  const group = new Int32Array(count).map((_, n) => n)
  const top = (n: number): number => {
    while (group[n] !== n) {
      group[n] = group[group[n]]
      n = group[n]
    }
    return n
  }
  for (const pair of pairs) group[top(Math.floor(pair / count))] = top(pair % count)
  // A piece joined to nothing (a button, a strap off the cloth): to the handle of another piece nearest it.
  for (let pass = 0; pass < count; pass += 1) {
    let first = -1
    for (let n = 0; n < count && first < 0; n += 1) if (top(n) !== top(0)) first = top(n)
    if (first < 0) break
    let best = Infinity
    let a = -1
    let b = -1
    for (let n = 0; n < count; n += 1) {
      if (top(n) !== first) continue
      for (let o = 0; o < count; o += 1) {
        if (top(o) === first) continue
        const d = (rest[n * 3] - rest[o * 3]) ** 2 + (rest[n * 3 + 1] - rest[o * 3 + 1]) ** 2 + (rest[n * 3 + 2] - rest[o * 3 + 2]) ** 2
        if (d < best) {
          best = d
          a = n
          b = o
        }
      }
    }
    if (a < 0) break
    pairs.add(a < b ? a * count + b : b * count + a)
    group[top(a)] = top(b)
  }
  const edges = new Uint32Array(pairs.size * 2)
  let e = 0
  for (const pair of pairs) {
    edges[e++] = Math.floor(pair / count)
    edges[e++] = pair % count
  }

  /* HOW FAR ALONG THE CLOTH each handle is from one that is held: what its freedom is measured by. */
  const along = new Float32Array(count).fill(Infinity)
  const anchor = new Int32Array(count).fill(-1)
  const lengths = new Float32Array(edges.length / 2)
  const linkStart = new Uint32Array(count + 1)
  for (let i = 0; i < edges.length; i += 2) {
    const a = edges[i]
    const b = edges[i + 1]
    lengths[i / 2] = Math.hypot(rest[a * 3] - rest[b * 3], rest[a * 3 + 1] - rest[b * 3 + 1], rest[a * 3 + 2] - rest[b * 3 + 2])
    linkStart[a + 1] += 1
    linkStart[b + 1] += 1
  }
  for (let n = 0; n < count; n += 1) linkStart[n + 1] += linkStart[n]
  const linkFill = linkStart.slice(0, count)
  const linkTo = new Uint32Array(edges.length)
  const linkLength = new Float32Array(edges.length)
  for (let i = 0; i < edges.length; i += 2) {
    const a = edges[i]
    const b = edges[i + 1]
    linkLength[linkFill[a]] = lengths[i / 2]
    linkTo[linkFill[a]++] = b
    linkLength[linkFill[b]] = lengths[i / 2]
    linkTo[linkFill[b]++] = a
  }
  for (let n = 0; n < count; n += 1) {
    if (!held[n]) continue
    along[n] = 0
    anchor[n] = n
  }
  const parent = new Int32Array(count).fill(-1)
  const hung: Array<number> = []
  const settled = new Uint8Array(count)
  for (let pass = 0; pass < count; pass += 1) {
    let at = -1
    for (let n = 0; n < count; n += 1) if (!settled[n] && Number.isFinite(along[n]) && (at < 0 || along[n] < along[at])) at = n
    if (at < 0) break
    settled[at] = 1
    // Taken nearest first, so each one's parent is already in the list.
    if (parent[at] >= 0) hung.push(at)
    for (let l = linkStart[at]; l < linkStart[at + 1]; l += 1) {
      const to = linkTo[l]
      const d = along[at] + linkLength[l]
      if (d < along[to]) {
        along[to] = d
        anchor[to] = anchor[at]
        parent[to] = at
      }
    }
  }
  const order = Uint32Array.from(hung)

  const hang = new Float32Array(count)
  if (trunk) {
    for (let n = 0; n < count; n += 1) {
      for (let k = n * CARRIED; k < n * CARRIED + CARRIED; k += 1) if (trunk[bones[k]]) hang[n] += shares[k]
      hang[n] = Math.min(1, hang[n])
    }
  }

  return { count, rest, bones, shares, held, edges, along, anchor, parent, order, depth, hang, own, near, weights, spacing: apart }
}
