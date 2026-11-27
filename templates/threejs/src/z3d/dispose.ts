// z3d's runtime for three.js games: freeing what the GPU holds. Removing an object from the
// scene doesn't free its geometry, materials and textures; a game that spawns and removes things
// (enemies, effects, levels on restart) frees them with `dispose`, or the GPU's memory grows
// with every run. Don't dispose what's shared with things still in the scene (a material kit,
// the VFX textures): pass `keep` for those.
// Adapted from threejs-game-skills by Majid Manzarpour (MIT licence; see the z3d-threejs-director
// skill's references/license.md).

import * as THREE from "three/webgpu";

/** Removes `root` from its parent and frees its geometries, materials and textures, except `keep`. */
export function dispose(root: THREE.Object3D, keep: ReadonlySet<object> = new Set()): void {
  root.removeFromParent();
  root.traverse((object) => {
    const mesh = object as THREE.Mesh;
    if (mesh.geometry && !keep.has(mesh.geometry)) mesh.geometry.dispose();
    const materials = Array.isArray(mesh.material) ? mesh.material : mesh.material ? [mesh.material] : [];
    for (const material of materials) {
      if (keep.has(material)) continue;
      for (const value of Object.values(material as unknown as Record<string, unknown>)) {
        if (value instanceof THREE.Texture && !keep.has(value)) value.dispose();
      }
      material.dispose();
    }
  });
}
