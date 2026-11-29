// z3d's runtime for three.js games: the terrain's ground for Rapier (`@dimforge/rapier3d-compat`,
// which a game adds itself; this file doesn't import it). One static collider per region, its
// samples on the region's vertices plus the first row and column of the next region, so regions
// meet without seams: the ground as drawn (the flat background blended in at region edges), as
// in Z3D's engine.
//
// terrain.toml's [collision]: "off" makes none; "full" and "dynamic" both make every region's
// (dynamic pieces around the target aren't ported: a 256 region's collider is cheap here);
// friction, restitution, and the layers as Rapier's collision groups (the low 16 bits of
// `member_of` and `collides_with`).
//
// The shape matches Z3D's heightfield colliders (FORMAT.md's "Collision"): `region_size + 1`
// vertices a side, rows from -Z to +Z, each square split along the diagonal from (column, row)
// to (column + 1, row + 1), and a hole sample taking away every triangle it's a corner of.
// Rapier's JavaScript heightfield can neither choose that diagonal nor take triangles away, so
// by default each region is a triangle mesh built that way (exact). `shape: "heightfield"`
// uses Rapier's heightfield for regions without holes instead: lighter in memory and faster to
// build, but its squares split along the other diagonal, so between vertices it can sit a
// fraction of the height step off.

import type { TerrainData } from "./data";

/** What the helper needs of Rapier's module: `import RAPIER from "@dimforge/rapier3d-compat"`. */
export interface RapierLike<D> {
  ColliderDesc: {
    heightfield(nrows: number, ncols: number, heights: Float32Array, scale: { x: number; y: number; z: number }): D;
    trimesh(vertices: Float32Array, indices: Uint32Array): D;
  };
}
/** What it needs of a collider description. */
export interface ColliderDescLike<D> {
  setTranslation(x: number, y: number, z: number): D;
  setFriction(friction: number): D;
  setRestitution(restitution: number): D;
  setCollisionGroups(groups: number): D;
}
/** What it needs of Rapier's world. */
export interface WorldLike<D, C> {
  createCollider(desc: D): C;
}

export interface ColliderOptions {
  /**
   * "trimesh" (default): Z3D's triangles exactly. "heightfield": Rapier's heightfield where a
   * region has no holes (lighter; the other diagonal), triangle meshes where it has.
   */
  shape?: "trimesh" | "heightfield";
}

/** A region's collision samples: heights by (column, row), `NaN` in holes. */
export function regionSamples(data: TerrainData, rx: number, rz: number): { heights: Float32Array; count: number; holes: boolean } {
  const size = data.regionSize;
  const count = size + 1;
  const heights = new Float32Array(count * count);
  const background = data.settings.material.world_background !== "none";
  const ground = data.settings.material.ground_level;
  let holes = false;
  for (let r = 0; r < count; r++) {
    for (let c = 0; c < count; c++) {
      const vx = rx * size + c;
      const vz = rz * size + r;
      let h = data.modifiedHeight(vx, vz);
      // Past the region's edge with no region there: the flat background (or nothing).
      if (Number.isNaN(h) && (c === size || r === size) && data.controlDescaled(vx, vz) === undefined) h = background ? ground : NaN;
      if (Number.isNaN(h)) holes = true;
      heights[r * count + c] = h;
    }
  }
  return { heights, count, holes };
}

/** Builds each region's collider in `world`. Returns them by region name (`_00_00`). */
export function terrainColliders<D extends ColliderDescLike<D>, C>(data: TerrainData, rapier: RapierLike<D>, world: WorldLike<D, C>, options: ColliderOptions = {}): Map<string, C> {
  const out = new Map<string, C>();
  const collision = data.settings.collision;
  if (collision.mode === "off") return out;
  const groups = (((collision.member_of & 0xffff) << 16) | (collision.collides_with & 0xffff)) >>> 0;
  const size = data.regionSize;
  const spacing = data.vertexSpacing;
  data.regions.forEach((region, i) => {
    const { heights, count, holes } = regionSamples(data, region.x, region.z);
    const originX = region.x * size * spacing;
    const originZ = region.z * size * spacing;
    let desc: D;
    if (holes || options.shape !== "heightfield") {
      const vertices = new Float32Array(count * count * 3);
      for (let r = 0; r < count; r++) {
        for (let c = 0; c < count; c++) {
          const k = (r * count + c) * 3;
          const h = heights[r * count + c];
          vertices[k] = c * spacing;
          vertices[k + 1] = Number.isNaN(h) ? 0 : h;
          vertices[k + 2] = r * spacing;
        }
      }
      const indices: number[] = [];
      const at = (c: number, r: number) => r * count + c;
      const hole = (c: number, r: number) => Number.isNaN(heights[at(c, r)]);
      for (let r = 0; r < size; r++) {
        for (let c = 0; c < size; c++) {
          const onDiagonal = hole(c, r) || hole(c + 1, r + 1);
          // The +Z side's triangle, then the +X side's, counter-clockwise seen from above.
          if (!(onDiagonal || hole(c, r + 1))) indices.push(at(c, r), at(c, r + 1), at(c + 1, r + 1));
          if (!(onDiagonal || hole(c + 1, r))) indices.push(at(c, r), at(c + 1, r + 1), at(c + 1, r));
        }
      }
      desc = rapier.ColliderDesc.trimesh(vertices, new Uint32Array(indices)).setTranslation(originX, 0, originZ);
    } else {
      // Rapier's heightfield: heights column by column (rows along Z), centred on its origin.
      const byColumn = new Float32Array(count * count);
      for (let c = 0; c < count; c++) {
        for (let r = 0; r < count; r++) byColumn[c * count + r] = heights[r * count + c];
      }
      const extent = size * spacing;
      desc = rapier.ColliderDesc.heightfield(size, size, byColumn, { x: extent, y: 1, z: extent }).setTranslation(originX + extent / 2, 0, originZ + extent / 2);
    }
    desc = desc.setFriction(collision.friction).setRestitution(collision.restitution).setCollisionGroups(groups);
    out.set(data.settings.regions[i], world.createCollider(desc));
  });
  return out;
}
