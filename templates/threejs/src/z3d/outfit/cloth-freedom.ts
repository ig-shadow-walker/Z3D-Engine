import type { BufferGeometry } from 'three/webgpu'
import type { ClothRig } from './cloth-rig'

/**
 * CLOTH FREEDOM (Aryan, 2026-12-17: "implement the paint brush for the cloth freedom") — how far each
 * point of a cloth garment may swing from where the body's bones carry it, painted with the skin
 * weights brush: as free as the cloth's length allows, moving with the body as if skinned (0), or that
 * share of the reach between — and, not painted (1), what the garment's own rule says (`FREEDOM_FULL`). The method every game engine's cloth has: Unreal's
 * "Max Distance" mask, Unity's per-vertex `maxDistance` coefficients.
 *
 * KEPT ON THE MESH, ONE NUMBER A POINT (`_cloth_freedom`), not in the outfit config: the brush paints
 * the model in the viewer and the viewer's Save writes it into the GLB of the same post, as it does the
 * weights. glTF keeps an attribute whose name starts with `_` as it is (`_CLOTH_FREEDOM` in the file),
 * three.js reads it back under this name, a garment built from the part keeps it (its geometry is a
 * copy), and a saved outfit's GLB carries it to every engine export (`platforms.ts`). A mesh without it
 * is held where the rule holds it and free elsewhere.
 */
export const FREEDOM_ATTRIBUTE = '_cloth_freedom'

/** At or below this, a point is held: it moves with the body in either cloth engine. */
export const FREEDOM_HELD = 0.02

/**
 * PAINTED, OR LEFT TO THE GARMENT'S OWN RULE (Aryan, 2026-12-17: "show the automatic hold, and let free
 * release it"). Cloth is also held where it goes round the body — a skirt's top round the hips, a
 * sleeve round the arm (`compose.ts › heldPoints`) — and the brush used to only add to that: a skirt
 * painted all free still had its top half held, and nothing on screen said so.
 *
 * So a point's value says one of two things. EXACTLY 1 (what every point has before it is painted,
 * and what a mesh without the map reads as) is NOT PAINTED: the rule decides — held where it holds,
 * free elsewhere. ANYTHING LESS was painted, and the brush has the last word: at or below
 * `FREEDOM_HELD` held, above that free to that share — on a point the rule held too, which is how Free
 * releases it. The brush's Free goes no higher than `FREEDOM_FULL`, so a point painted free stays
 * painted. Maps painted before this read the same where they were painted.
 */
export const FREEDOM_FULL = 0.995

/** Whether a point with this value was painted (see `FREEDOM_FULL`). */
export const isPainted = (value: number): boolean => value < 1

/** Whether a point is held: painted to hold, or not painted and held by the garment's rule. */
export function heldPoint(value: number | undefined, rule: boolean): boolean {
  if (value === undefined || !isPainted(value)) return rule
  return value <= FREEDOM_HELD
}

/** A point's freedom as it is drawn and used: what was painted, or the rule's 0 (held) or 1 (free). */
export function freedomNow(value: number | undefined, rule: boolean): number {
  if (value === undefined || !isPainted(value)) return rule ? 0 : 1
  return value >= FREEDOM_FULL ? 1 : Math.max(0, value)
}

/*
 * WHAT THE RULE HOLDS OF A GARMENT WHOSE CLOTH IS RUNNING, as the cloth was made: one 1 or 0 a point of
 * its mesh. The brush and the skin weights view read it to show and to start from what is held.
 */
const ruleHeldByMesh = new WeakMap<object, Uint8Array>()

export function setRuleHeld(mesh: object, held: Uint8Array): void {
  ruleHeldByMesh.set(mesh, held)
}

export function ruleHeldOf(mesh: object): Uint8Array | null {
  return ruleHeldByMesh.get(mesh) ?? null
}

/** Each point's freedom (0–1), or null when none was painted. */
export function freedomOf(geometry: BufferGeometry): Float32Array | null {
  const attribute = geometry.getAttribute(FREEDOM_ATTRIBUTE)
  if (!attribute || attribute.itemSize !== 1) return null
  const out = new Float32Array(attribute.count)
  for (let i = 0; i < out.length; i += 1) out[i] = Math.min(1, Math.max(0, attribute.getX(i)))
  return out
}

/** Whether any point was painted less than free. */
export function anyHeldBack(freedom: ArrayLike<number> | null): boolean {
  if (!freedom) return false
  for (let i = 0; i < freedom.length; i += 1) if (freedom[i] < FREEDOM_FULL - 1e-4) return true
  return false
}

/**
 * Each handle's freedom: the mean of its own points' (`rig.own`). Null when nothing is held back, so
 * an engine can skip it.
 */
export function handleFreedom(rig: ClothRig, freedom: ArrayLike<number> | null): Float32Array | null {
  if (!anyHeldBack(freedom) || rig.count === 0) return null
  const sum = new Float32Array(rig.count)
  const members = new Uint32Array(rig.count)
  const total = Math.min(rig.own.length, freedom!.length)
  for (let i = 0; i < total; i += 1) {
    // Not painted is free here: what the rule holds is pinned, not held back.
    sum[rig.own[i]] += freedom![i] >= FREEDOM_FULL ? 1 : freedom![i]
    members[rig.own[i]] += 1
  }
  for (let n = 0; n < rig.count; n += 1) sum[n] = members[n] > 0 ? sum[n] / members[n] : 1
  return sum
}

/**
 * HOW HARD A PARTLY HELD POINT IS PULLED BACK TO THE BODY (Aryan, 2026-12-17: "does the cloth brush
 * actually work? it doesn't seem like it"). A max distance alone only bites near 0 — a walking coat
 * never swings to the end of its reach, so 0.7 measured the same as 1. So freedom also drives each point
 * back towards where the body carries it, as Unreal's animation drive does: none at 1, gentle at 0.7,
 * firm at 0.3, held at 0. Returns the share of the way back to go over `dt` seconds.
 */
export function freedomPull(freedom: number, dt: number): number {
  if (freedom >= 1) return 0
  if (freedom <= FREEDOM_HELD) return 1
  const rate = (PULL_RATE * (1 - freedom)) / freedom
  return 1 - Math.exp(-rate * dt)
}

/** Per second, at freedom ½: a coat's swing back is felt within a step or two of a walk. */
const PULL_RATE = 6
