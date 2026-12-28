/**
 * WHICH POINTS OF A MESH ARE ONE POINT (2026-12-14). On its own, with nothing imported, because the
 * cloth loader a game copies out of this folder needs it (through `cloth-proxy.ts`) and must not drag
 * the Studio's own code along with it.
 */

/**
 * Points of the same position (a UV seam splits one corner into several) — so smoothing crosses seams.
 * `ids[i]` is point i's welded point, numbered in the order they are first met.
 *
 * A TABLE OF NUMBERS, NOT A MAP OF STRINGS (2026-12-14): a string made and looked up per point was a
 * sixth of a second on a jacket, and it is asked for more than once for each garment built.
 */
export function weldMap(positions: Float32Array, tolerance = 1e-5): { ids: Uint32Array; count: number } {
  const points = positions.length / 3
  const ids = new Uint32Array(points)
  let size = 16
  while (size < points * 2) size *= 2
  // Each slot: the first point met at that place, or -1.
  const table = new Int32Array(size).fill(-1)
  const mask = size - 1
  const q = (v: number) => Math.round(v / tolerance)
  let count = 0
  for (let i = 0; i < points; i += 1) {
    const x = q(positions[i * 3])
    const y = q(positions[i * 3 + 1])
    const z = q(positions[i * 3 + 2])
    let slot = (Math.imul(x | 0, 73856093) ^ Math.imul(y | 0, 19349663) ^ Math.imul(z | 0, 83492791)) & mask
    for (;;) {
      const first = table[slot]
      if (first === -1) {
        table[slot] = i
        ids[i] = count
        count += 1
        break
      }
      if (q(positions[first * 3]) === x && q(positions[first * 3 + 1]) === y && q(positions[first * 3 + 2]) === z) {
        ids[i] = ids[first]
        break
      }
      slot = (slot + 1) & mask
    }
  }
  return { ids, count }
}
