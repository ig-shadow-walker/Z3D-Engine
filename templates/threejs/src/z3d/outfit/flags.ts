import type { Object3D } from 'three/webgpu'

// z3d: the Studio's own parts of this file (the Outfit tab's garments, Hierarchy, part picking and
// view materials) are left out; what the cloth loader notes on the scene is kept.

/*
 * WHAT MARKS A GARMENT IN THE SCENE (2026-12-14). On its own so the viewer and the Hierarchy can tell a
 * garment from their own overlays without loading the code that builds one: a garment is a viewer
 * helper to everything that saves or measures the body, and still a thing the person selects, hides
 * and edits.
 */

/*
 * A GARMENT UNDER RUNNING CLOTH (2026-12-15). The cloth draws a copy of the garment's mesh and switches
 * the mesh itself off (`outfitClothSource` on it, `outfitPreview` on the copy). To everything else —
 * the Hierarchy's eye, Save's "has it changed", an export — the mesh is shown unless the person hid it,
 * which is noted apart (`outfitClothHidden`) so the copy, not the mesh, is what the eye switches.
 */
const CLOTH_SOURCE = 'outfitClothSource'
const CLOTH_HIDDEN = 'outfitClothHidden'

/** The cloth copy drawn for each garment mesh under running cloth. */
const clothCopies = new WeakMap<Object3D, Object3D>()

/** Notes that `copy` is drawn in place of `mesh`, which the cloth switches off. */
export function markClothCopy(mesh: Object3D, copy: Object3D): void {
  mesh.userData[CLOTH_SOURCE] = true
  clothCopies.set(mesh, copy)
}

/** Undoes `markClothCopy` as the cloth stops: the mesh is shown again, unless the person hid it. */
export function unmarkClothCopy(mesh: Object3D): void {
  mesh.visible = !mesh.userData[CLOTH_HIDDEN]
  delete mesh.userData[CLOTH_SOURCE]
  delete mesh.userData[CLOTH_HIDDEN]
  clothCopies.delete(mesh)
}

/** Whether running cloth is drawn in place of `node`. */
export const isClothSource = (node: Object3D): boolean => Boolean(node.userData?.[CLOTH_SOURCE])

/** The cloth copy drawn in place of `mesh` while its cloth runs. Null when none is. */
export const clothCopyOf = (mesh: Object3D): Object3D | null => clothCopies.get(mesh) ?? null

/*
 * HOW MUCH OF EACH POINT OF A GARMENT ITS CLOTH MOVES (2026-12-17), noted by the cloth as it starts and
 * forgotten as it stops: 0 for a point the bones carry, 255 for one that only hangs. The skin weights
 * view draws it (`skin-weights.ts`): a garment's weights say which bones it is tied to, and of cloth
 * that hangs free they say nothing that is seen — which part that is has to be on screen beside them.
 */
const freeCloth = new WeakMap<Object3D, Uint8Array>()

/** Notes how much of each point of `mesh` its running cloth moves (0–255). `null` as the cloth stops. */
export function noteFreeCloth(mesh: Object3D, free: Uint8Array | null): void {
  if (free) freeCloth.set(mesh, free)
  else freeCloth.delete(mesh)
}

/** How much of each point of `mesh` its running cloth moves (0–255). Undefined when no cloth runs on it. */
export const freeClothOf = (mesh: Object3D): Uint8Array | undefined => freeCloth.get(mesh)

/** Whether `node` is shown, as a person means it — a mesh under running cloth counts as shown unless hidden. */
export function shownAsMeant(node: Object3D): boolean {
  return isClothSource(node) ? !node.userData[CLOTH_HIDDEN] : node.visible
}

/** Shows or hides `node` as a person means it: a mesh under running cloth by its copy. */
export function setShownAsMeant(node: Object3D, shown: boolean): void {
  if (!isClothSource(node)) {
    node.visible = shown
    return
  }
  node.userData[CLOTH_HIDDEN] = !shown
  followClothShown(node)
}

/** Draws the cloth copy of `mesh` only where the mesh would be seen: it and every node above it shown. */
export function followClothShown(mesh: Object3D): void {
  const copy = clothCopies.get(mesh)
  if (!copy) return
  let shown = !mesh.userData[CLOTH_HIDDEN]
  for (let at = mesh.parent; shown && at; at = at.parent) shown = at.visible
  copy.visible = shown
}

/** Every mesh under `root` with running cloth drawn in its place. */
export function clothSources(root: Object3D): Array<Object3D> {
  const found: Array<Object3D> = []
  root.traverse((node) => {
    if (isClothSource(node)) found.push(node)
  })
  return found
}
