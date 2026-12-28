import type { Object3D, Vector3 } from 'three/webgpu'
import type { OutfitConfig } from './config'
import { createClothRuntime } from './cloth-runtime'

/**
 * THE OUTFIT LOADER FOR THREE.JS (Aryan, 2026-12-14) — reads an outfit config and makes its cloth move.
 * Plain code, no AI: the same file gives the same result every time. The Studio's preview runs this very
 * loader, so what the Outfit tab shows is what a game gets.
 *
 * USE, IN ANY THREE.JS SCENE:
 *
 *   const gltf = await new GLTFLoader().loadAsync('merlin.glb')
 *   const config = parseOutfitConfig(await (await fetch('merlin.outfit.json')).json())
 *   scene.add(gltf.scene)
 *   const outfit = await createOutfitRuntime(gltf.scene, config)
 *   // each frame, after the animation mixer:
 *   outfit.step(delta)
 *
 * The physics runs in the WORLD, in metres: move the character's root through the world and the cape
 * trails behind it. A viewer that plays a walk on the spot passes how far the walk has really gone as
 * `travel`, so the cape still streams back.
 *
 * z3d's copy (2026-12-19): only the default engine, our own solver on each garment's handles
 * (`cloth-runtime.ts`). The older Jolt engine (`{ engine: 'jolt' }`) is left out.
 */

/**
 * z3d: how the cloth meets the character's real skin (`cloth-skin.ts`), not only the solids on its bones:
 * `full`, every frame; `light`, with fewer points and the drawn mesh looked at every second frame, for phones;
 * `off`, the bones' solids alone. `automatic`: light where the game is played with a finger, full elsewhere.
 */
export type SkinContact = 'automatic' | 'full' | 'light' | 'off'

export const SKIN_CONTACTS: ReadonlyArray<SkinContact> = ['automatic', 'full', 'light', 'off']

export type OutfitRuntime = {
  /** Advances the cloth by `delta` seconds. `travel`: how far, in scene units, the body has moved unseen. */
  step: (delta: number, options?: { travel?: Vector3 }) => void
  /** Drops the cloth back onto the body, still — after a jump in the pose, or with the travel started again. */
  reset: (options?: { travel?: Vector3 }) => void
  /**
   * Writes where every drawn cloth point is into its geometry. The drawn copies are moved on the graphics
   * card, so their position attributes hold the resting shape until this is called — for raycasting,
   * reading or exporting the cloth as it hangs.
   */
  sync: () => void
  /** How many cloth garments are simulated. */
  readonly cloths: number
  /** Puts every garment back as the GLB has it and frees the physics. */
  dispose: () => void
  /** z3d: what each cloth part is doing, for z3d's tools (`agent.ts`). */
  describe?: () => Array<OutfitPartStatus>
}

/** z3d: one cloth part (a mesh of a garment) as z3d's tools see it. */
export type OutfitPartStatus = {
  /** The garment it is a part of (its `mesh` in the config). */
  garment: string
  /** The mesh that is simulated (hidden; drawn by a copy named `<mesh>__cloth`). */
  mesh: string
  /** The mesh's points, the handles they follow, and of those how many are held and how many hang free. */
  points: number
  handles: number
  held: number
  free: number
  /** Drawn on the triangles of its handles (`cloth-draw.ts`), or skinned to them. */
  smooth: boolean
  /** How far its free handles are from where the body's bones carry them, in metres: on average, and the furthest. */
  swing: number
  swingMost: number
}

/** Builds the cloth for `config` over the loaded `root` (a GLB's scene, or the Studio's preview). */
export async function createOutfitRuntime(root: Object3D, config: OutfitConfig, contact: SkinContact = 'automatic'): Promise<OutfitRuntime> {
  return createClothRuntime(root, config, contact)
}
