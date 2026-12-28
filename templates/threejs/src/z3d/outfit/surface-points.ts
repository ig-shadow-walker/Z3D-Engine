/**
 * POINTS THAT STAND FOR A SURFACE (2026-12-14). On its own, with nothing imported: the cloth loader a
 * game copies out of this folder uses it too (`runtime.ts`).
 *
 * A garment is kept off another by asking for the nearest POINT of it. A low-poly skirt's corners are a
 * hand apart, so between them there was nothing to find and a coat was laid — and swung — straight
 * through the middle of each triangle. `fillTriangles` puts points inside every triangle with a side
 * longer than `spacing`, so that no place on the surface is further than about that from a point.
 */
export function fillTriangles(
  points: ArrayLike<number>,
  index: ArrayLike<number> | null,
  spacing: number,
  /** No more than this many are made: a mesh this coarse AND this large is not a garment. */
  most = 400000,
): { at: Array<number>; from: Array<number>; face: Array<number> } {
  /**
   * Where each new point is, the corner nearest it (whose bones it moves by), and its triangle (where
   * the triangle's three corners start in `index`) — whose own flat side it is on, which no corner's
   * rounded normal says.
   */
  const at: Array<number> = []
  const from: Array<number> = []
  const face: Array<number> = []
  const corners = index ? index.length : points.length / 3
  const side = (p: number, q: number) => Math.hypot(points[p * 3] - points[q * 3], points[p * 3 + 1] - points[q * 3 + 1], points[p * 3 + 2] - points[q * 3 + 2])
  for (let f = 0; f + 2 < corners && from.length < most; f += 3) {
    const a = index ? index[f] : f
    const b = index ? index[f + 1] : f + 1
    const c = index ? index[f + 2] : f + 2
    const longest = Math.max(side(a, b), side(b, c), side(a, c))
    if (!(longest > spacing)) continue
    // A sliver a metre long is cut no finer than this: it is one triangle, not the garment.
    const steps = Math.min(64, Math.ceil(longest / spacing))
    for (let i = 0; i <= steps; i += 1) {
      for (let j = 0; j <= steps - i; j += 1) {
        const k = steps - i - j
        // The corners themselves are there already.
        if (i === steps || j === steps || k === steps) continue
        const u = i / steps
        const v = j / steps
        const w = k / steps
        at.push(
          points[a * 3] * u + points[b * 3] * v + points[c * 3] * w,
          points[a * 3 + 1] * u + points[b * 3 + 1] * v + points[c * 3 + 1] * w,
          points[a * 3 + 2] * u + points[b * 3 + 2] * v + points[c * 3 + 2] * w,
        )
        from.push(u >= v && u >= w ? a : v >= w ? b : c)
        face.push(f)
      }
    }
  }
  return { at, from, face }
}
