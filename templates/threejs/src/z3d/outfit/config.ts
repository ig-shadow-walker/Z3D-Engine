/**
 * THE OUTFIT CONFIG (Aryan, 2026-12-14) — a dressed character's physical properties, saved beside its
 * GLB and linked from the model's row. A TRUE CONFIG FILE: plain numbers that a loader reads with code,
 * never an AI. ENGINE-NEUTRAL: it says what each garment is like (how heavy, how stiff, where it is
 * pinned, what it may not pass through) and never how one engine builds it — the three.js loader in
 * this folder turns it into Jolt bodies; a Unity, Unreal or Godot importer can turn the same file into
 * that engine's own cloth.
 *
 * DISTANCES ARE IN THE GLB'S OWN UNITS; `metersPerUnit` turns them into metres for the physics.
 * POINTS ON A BONE ARE IN THAT BONE'S OWN SPACE, the same in every engine that keeps the GLB's bones.
 */

export const OUTFIT_FORMAT = 'zetta-outfit'
export const OUTFIT_VERSION = 1

/** How a garment follows the body. */
export type OutfitAttach = 'rigid' | 'skinned' | 'cloth'

export const ATTACH_KINDS: ReadonlyArray<OutfitAttach> = ['rigid', 'skinned', 'cloth']

/**
 * Where on the body a garment was put, while garments were fitted on from the library. Since
 * 2026-12-16 the Studio writes only `body` (a part of the character, worn where it was made) and `free`
 * (an item); the others are in outfits saved before.
 */
export type FitRegion = 'body' | 'upper' | 'waist' | 'lower' | 'head' | 'feet' | 'free'

export const FIT_REGIONS: ReadonlyArray<FitRegion> = ['body', 'upper', 'waist', 'lower', 'head', 'feet', 'free']

export type Vec3Tuple = [number, number, number]
export type QuatTuple = [number, number, number, number]

/** A cloth's fabric. Every value is 0–1 except mass, so any engine can map it onto its own scale. */
export type ClothSettings = {
  /** The whole garment's mass, in kilograms. */
  mass: number
  /** 0 stretches freely, 1 does not stretch at all. */
  stiffness: number
  /** 0 folds freely, 1 holds its shape like card. */
  bending: number
  /** 0 swings on and on, 1 settles at once. */
  damping: number
  /** 0 slides over the body, 1 grips it. */
  friction: number
  /** 1 is normal gravity; 0 floats. */
  gravity: number
  /**
   * How the pinned points were chosen in the Studio — `top` pins the top `amount` (0–1) of the
   * garment's height; `none` pins nothing. For re-editing only: engines read each part's
   * `pinnedVertices`.
   */
  pin: { mode: 'top' | 'none'; amount: number }
  /** How far, in GLB units, any point may swing from where the body would carry it. 0 = no limit. */
  maxDistance: number
}

/** One mesh of a garment, by its node name in the GLB. */
export type OutfitPart = {
  mesh: string
  /** Cloth only: this mesh's vertices (GLB order) held to the body, moving with its bones. */
  pinnedVertices?: Array<number>
}

export type OutfitGarment = {
  /** What the person calls it. */
  name: string
  /** The garment's node name in the GLB — every part is under it. */
  mesh: string
  parts: Array<OutfitPart>
  /** The library model it came from, if any — so the Studio can load it again to re-edit the outfit. */
  sourcePostId?: number
  /**
   * A PART OF THE BODY'S OWN MODEL, WORN AS IT CAME (since 2026-12-16; left out for a garment that was
   * put on): the parts of `body.sourcePostId`'s model this garment is, by their keys there
   * (`worn-part.ts › ownParts`). The character was made dressed and split into parts on one skeleton,
   * so the garment was never fitted: `fit` holds no placement to speak of. For re-editing only — in the
   * GLB it is a garment like any other, and those parts are not in `body.meshes`.
   */
  fromBody?: Array<string>
  attach: OutfitAttach
  /** The bone a rigid garment is pinned to. */
  bone?: string
  /**
   * `item` for a thing carried, not worn (since 2026-12-14; left out for a garment): a gun, a holster, a
   * pack. It is always `rigid`: its node hangs under `bone` in the GLB and moves with that joint. It was
   * never fitted to the body, and no skin was cut from under it — a game may take it off, or put its
   * own model on that node.
   */
  kind?: 'item'
  /**
   * The garments this one is worn over, by their `mesh` (since 2026-12-14; left out when it is worn on
   * the body alone). Its cloth may not pass through them or the body.
   */
  over?: Array<string>
  /** How it was placed — for re-editing; the GLB already holds the garment where it sits. */
  fit: {
    region: FitRegion
    position: Vec3Tuple
    rotation: QuatTuple
    scale: number
    /** How far it was pushed out over the skin, in GLB units. 0 since 2026-12-16: nothing is fitted. */
    loosen: number
    /**
     * How many times as long its sleeves and what hangs below the hips were made, with no more width.
     * Only in outfits fitted on 2026-12-16, before the fitting was taken out; never written now.
     */
    length?: number
    /**
     * The move made by hand on top of where it stood — sliders and gizmo as one — as a matrix in the body's
     * space (16 numbers, column-major). Left out when it was not moved. Since 2026-12-14.
     */
    moved?: Array<number>
    /** An item only: the place on the body it was put (`hand_r`, `hip_l`, `back`…), for re-editing. */
    place?: string
  }
  cloth?: ClothSettings
}

/**
 * A shape on a bone that cloth may not pass through: a capsule (every engine's cloth takes these), or
 * — since 2026-12-14 — a convex hull of the skin that bone carries, so the body itself is solid to the
 * cloth, chest and hips included. An engine without hull colliders uses the capsules alone.
 */
export type OutfitCollider =
  | {
      bone: string
      shape: 'capsule'
      /** The capsule's two end points, in the bone's own space. */
      start: Vec3Tuple
      end: Vec3Tuple
      radius: number
    }
  | {
      bone: string
      shape: 'hull'
      /** The hull's corners, in the bone's own space. */
      points: Array<Vec3Tuple>
    }

export type OutfitConfig = {
  format: typeof OUTFIT_FORMAT
  version: typeof OUTFIT_VERSION
  /** GLB units to metres — set from the body's height (a person is about 1.8 m). */
  metersPerUnit: number
  up: 'y'
  body: {
    /** The body's mesh node names in the GLB. */
    meshes: Array<string>
    sourcePostId?: number
    /**
     * The bones of the body's trunk, hips to head, by name (since 2026-12-15; left out when the body's
     * arms and legs could not be told apart). Cloth they carry hangs down when the body leans; cloth an
     * arm or a leg carries goes where that limb goes.
     */
    trunk?: Array<string>
  }
  garments: Array<OutfitGarment>
  colliders: Array<OutfitCollider>
  physics: {
    /** Metres per second squared, downwards. */
    gravity: number
    /** Solver passes per step — more is stiffer and slower. */
    iterations: number
    /**
     * How high the ground is, in the GLB's own units up from its origin (since 2026-12-15): the lowest
     * the body reaches as it stands. Cloth does not hang below it — a coat's tails lie on the floor
     * beside a body lying down. Left out, there is no ground; an engine with a floor of its own uses that.
     */
    ground?: number
  }
  /** Skin fully under clothes is not drawn, so it cannot poke through. The GLB is already cut. */
  hideCovered: { enabled: boolean; distance: number }
}

export const DEFAULT_CLOTH: ClothSettings = {
  mass: 1,
  stiffness: 0.85,
  bending: 0.2,
  damping: 0.15,
  friction: 0.3,
  gravity: 1,
  pin: { mode: 'top', amount: 0.12 },
  maxDistance: 0,
}

export function emptyOutfitConfig(): OutfitConfig {
  return {
    format: OUTFIT_FORMAT,
    version: OUTFIT_VERSION,
    metersPerUnit: 1,
    up: 'y',
    body: { meshes: [] },
    garments: [],
    colliders: [],
    // Two solver passes a step (2026-12-14): with eight, Jolt kept correcting the nearly-unstretchable
    // cloth against itself and a resting sleeve or skirt shivered 1–2 mm a frame, a tube up to 1 cm.
    // The pins' reach limits keep it from sagging with fewer.
    physics: { gravity: 9.81, iterations: 2 },
    hideCovered: { enabled: true, distance: 0.03 },
  }
}

const isNumber = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value)
const clamp01 = (value: unknown, fallback: number) =>
  isNumber(value) ? Math.min(1, Math.max(0, value)) : fallback
const positive = (value: unknown, fallback: number) => (isNumber(value) && value > 0 ? value : fallback)
const tuple3 = (value: unknown, fallback: Vec3Tuple): Vec3Tuple =>
  Array.isArray(value) && value.length === 3 && value.every(isNumber) ? [value[0], value[1], value[2]] : fallback
const tuple4 = (value: unknown, fallback: QuatTuple): QuatTuple =>
  Array.isArray(value) && value.length === 4 && value.every(isNumber)
    ? [value[0], value[1], value[2], value[3]]
    : fallback

export class OutfitConfigError extends Error {}

function cloth(raw: unknown): ClothSettings {
  const value = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>
  const pin = (value.pin && typeof value.pin === 'object' ? value.pin : {}) as Record<string, unknown>
  return {
    mass: positive(value.mass, DEFAULT_CLOTH.mass),
    stiffness: clamp01(value.stiffness, DEFAULT_CLOTH.stiffness),
    bending: clamp01(value.bending, DEFAULT_CLOTH.bending),
    damping: clamp01(value.damping, DEFAULT_CLOTH.damping),
    friction: clamp01(value.friction, DEFAULT_CLOTH.friction),
    gravity: isNumber(value.gravity) ? Math.max(0, value.gravity) : DEFAULT_CLOTH.gravity,
    pin: {
      mode: pin.mode === 'none' ? 'none' : 'top',
      amount: clamp01(pin.amount, DEFAULT_CLOTH.pin.amount),
    },
    maxDistance: isNumber(value.maxDistance) ? Math.max(0, value.maxDistance) : 0,
  }
}

/**
 * Reads a config from its JSON, checking every field — unknown or broken values fall back to defaults,
 * and a file that is not an outfit config at all, or is from a newer version, is refused.
 */
export function parseOutfitConfig(raw: unknown): OutfitConfig {
  const value = (typeof raw === 'string' ? JSON.parse(raw) : raw) as Record<string, unknown> | null
  if (!value || typeof value !== 'object' || value.format !== OUTFIT_FORMAT) {
    throw new OutfitConfigError('Not an outfit config.')
  }
  if (!isNumber(value.version) || value.version > OUTFIT_VERSION) {
    throw new OutfitConfigError(`Outfit config version ${String(value.version)} is newer than this loader.`)
  }
  const base = emptyOutfitConfig()
  const body = (value.body && typeof value.body === 'object' ? value.body : {}) as Record<string, unknown>
  const physics = (value.physics && typeof value.physics === 'object' ? value.physics : {}) as Record<string, unknown>
  const hide = (value.hideCovered && typeof value.hideCovered === 'object' ? value.hideCovered : {}) as Record<
    string,
    unknown
  >
  const garments = (Array.isArray(value.garments) ? value.garments : []).flatMap((entry): Array<OutfitGarment> => {
    if (!entry || typeof entry !== 'object') return []
    const g = entry as Record<string, unknown>
    if (typeof g.mesh !== 'string' || !g.mesh) return []
    const attach = ATTACH_KINDS.includes(g.attach as OutfitAttach) ? (g.attach as OutfitAttach) : 'skinned'
    const fit = (g.fit && typeof g.fit === 'object' ? g.fit : {}) as Record<string, unknown>
    const parts = (Array.isArray(g.parts) ? g.parts : []).flatMap((part): Array<OutfitPart> => {
      if (!part || typeof part !== 'object') return []
      const p = part as Record<string, unknown>
      if (typeof p.mesh !== 'string' || !p.mesh) return []
      const pinned = Array.isArray(p.pinnedVertices)
        ? p.pinnedVertices.filter((n): n is number => Number.isInteger(n) && (n as number) >= 0)
        : null
      return [{ mesh: p.mesh, ...(pinned && attach === 'cloth' ? { pinnedVertices: pinned } : {}) }]
    })
    return [
      {
        name: typeof g.name === 'string' && g.name ? g.name : g.mesh,
        mesh: g.mesh,
        parts,
        ...(Number.isInteger(g.sourcePostId) ? { sourcePostId: g.sourcePostId as number } : {}),
        ...(g.kind !== 'item' && Array.isArray(g.fromBody) && g.fromBody.some((key) => typeof key === 'string' && key)
          ? { fromBody: g.fromBody.filter((key): key is string => typeof key === 'string' && Boolean(key)) }
          : {}),
        // An item is rigid whatever the file says: it has no weights or cloth to be anything else with.
        attach: g.kind === 'item' ? 'rigid' : attach,
        ...(typeof g.bone === 'string' && g.bone ? { bone: g.bone } : {}),
        ...(g.kind === 'item' ? { kind: 'item' as const } : {}),
        ...(Array.isArray(g.over) && g.over.some((name) => typeof name === 'string' && name)
          ? { over: g.over.filter((name): name is string => typeof name === 'string' && Boolean(name)) }
          : {}),
        fit: {
          region: FIT_REGIONS.includes(fit.region as FitRegion) ? (fit.region as FitRegion) : 'free',
          position: tuple3(fit.position, [0, 0, 0]),
          rotation: tuple4(fit.rotation, [0, 0, 0, 1]),
          scale: positive(fit.scale, 1),
          loosen: isNumber(fit.loosen) ? Math.max(0, fit.loosen) : 0,
          ...(isNumber(fit.length) && fit.length > 0 && fit.length !== 1 ? { length: fit.length } : {}),
          ...(Array.isArray(fit.moved) && fit.moved.length === 16 && fit.moved.every((v) => isNumber(v)) ? { moved: fit.moved as Array<number> } : {}),
          ...(g.kind === 'item' && typeof fit.place === 'string' && fit.place ? { place: fit.place } : {}),
        },
        ...(attach === 'cloth' && g.kind !== 'item' ? { cloth: cloth(g.cloth) } : {}),
      },
    ]
  })
  const colliders = (Array.isArray(value.colliders) ? value.colliders : []).flatMap((entry): Array<OutfitCollider> => {
    if (!entry || typeof entry !== 'object') return []
    const c = entry as Record<string, unknown>
    if (typeof c.bone !== 'string' || !c.bone) return []
    if (c.shape === 'hull') {
      const points = (Array.isArray(c.points) ? c.points : []).flatMap((p): Array<Vec3Tuple> =>
        Array.isArray(p) && p.length === 3 && p.every(isNumber) ? [[p[0], p[1], p[2]] as Vec3Tuple] : [],
      )
      return points.length >= 4 ? [{ bone: c.bone, shape: 'hull', points }] : []
    }
    if (!isNumber(c.radius) || c.radius <= 0) return []
    return [{ bone: c.bone, shape: 'capsule', start: tuple3(c.start, [0, 0, 0]), end: tuple3(c.end, [0, 0, 0]), radius: c.radius }]
  })
  return {
    ...base,
    metersPerUnit: positive(value.metersPerUnit, 1),
    body: {
      meshes: Array.isArray(body.meshes) ? body.meshes.filter((m): m is string => typeof m === 'string') : [],
      ...(Number.isInteger(body.sourcePostId) ? { sourcePostId: body.sourcePostId as number } : {}),
      ...(Array.isArray(body.trunk) && body.trunk.length > 0 ? { trunk: body.trunk.filter((b): b is string => typeof b === 'string') } : {}),
    },
    garments,
    colliders,
    physics: {
      gravity: isNumber(physics.gravity) ? physics.gravity : base.physics.gravity,
      iterations: Number.isInteger(physics.iterations)
        ? Math.min(32, Math.max(1, physics.iterations as number))
        : base.physics.iterations,
      ...(isNumber(physics.ground) ? { ground: physics.ground } : {}),
    },
    hideCovered: {
      enabled: hide.enabled !== false,
      distance: isNumber(hide.distance) && hide.distance >= 0 ? hide.distance : base.hideCovered.distance,
    },
  }
}

/** The config as its file holds it — stable key order, two-space indent. */
export function serializeOutfitConfig(config: OutfitConfig): string {
  return `${JSON.stringify(config, null, 2)}\n`
}
