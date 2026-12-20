// z3d's runtime for three.js games: the terrain's ground for z3d's physics (src/z3d/physics),
// as Z3D's engine makes it: static heightfield colliders built from the terrain's data. This
// file doesn't load the physics engine; it only puts `Collider` components on objects, which
// physics picks up when the game has it.
//
// terrain.toml's `[collision]` picks the mode:
// - "full": one heightfield per region, `region_size + 1` vertices a side (the last row and
//   column are the next region's first, so neighbours meet without a seam).
// - "dynamic": heightfields of `shape_size` vertices only within `radius` vertices of the
//   target (the terrain's `target`, else the camera), added and dropped as it moves.
// - "off": none.
// Each piece is an object named `Terrain collision (x, z)` (its first vertex) with `RigidBody`
// "Static", `Collider` (a Heightfield), `CollisionLayers`, `Friction` and `Restitution` from the
// settings. Its surface is the drawn one: every vertex at the height the mesh puts it (the flat
// background blended in at region edges), each square split along the diagonal from
// (column, row) to (column + 1, row + 1), and a hole taking away every triangle it's a corner of.

import * as THREE from "three/webgpu";
import { collider, rigidBody } from "../physics/components";
import type { TerrainData } from "./data";

/** The terrain's vertices over a square of the vertex grid, at the heights it draws them. */
export interface Block {
  /** The first vertex's place on the vertex grid (world X and Z over the vertex spacing). */
  x: number;
  z: number;
  /** Squares along each side: there are `size + 1` vertices a side. */
  size: number;
  /** Heights row by row from -Z (`row * (size + 1) + column`); `NaN` in holes. */
  heights: Float32Array;
  /** Whether any vertex is a hole. */
  holes: boolean;
  /** Whether any vertex is in a region (else there's nothing to collide with here). */
  inRegion: boolean;
}

/**
 * The vertices from (`x`, `z`) on the vertex grid over `size` squares each way. Inside regions
 * a vertex is at the height the mesh draws it, or a hole (`NaN`). Outside regions it's the
 * background: flat at `ground_level`, or nothing (a hole) with `world_background = "none"`.
 */
export function sampleBlock(data: TerrainData, x: number, z: number, size: number): Block {
  const count = size + 1;
  const heights = new Float32Array(count * count);
  const background = data.settings.material.world_background !== "none";
  const ground = data.settings.material.ground_level;
  let holes = false;
  let inRegion = false;
  for (let r = 0; r < count; r++) {
    for (let c = 0; c < count; c++) {
      let h = data.modifiedHeight(x + c, z + r);
      if (data.controlDescaled(x + c, z + r) === undefined) h = background ? ground : NaN;
      else inRegion = true;
      if (Number.isNaN(h)) holes = true;
      heights[r * count + c] = h;
    }
  }
  return { x, z, size, heights, holes, inRegion };
}

/** A region's collision samples: heights by (column, row), `NaN` in holes. */
export function regionSamples(data: TerrainData, rx: number, rz: number): { heights: Float32Array; count: number; holes: boolean } {
  const size = data.regionSize;
  const block = sampleBlock(data, rx * size, rz * size, size);
  return { heights: block.heights, count: size + 1, holes: block.holes };
}

/** The vertex grid place of the dynamic pieces' centre: the target, rounded to the nearest multiple of `shapeSize`. */
export function snapToGrid(x: number, z: number, spacing: number, shapeSize: number): [number, number] {
  return [Math.floor(x / spacing / shapeSize + 0.5) * shapeSize, Math.floor(z / spacing / shapeSize + 0.5) * shapeSize];
}

/** The first vertices of the dynamic pieces around a snapped target: the grid's cells whose centres are within `radius` of it. */
export function dynamicPieces(snapped: [number, number], radius: number, shapeSize: number): [number, number][] {
  // The grid: radius * 2 / shape_size cells, rounded up to a multiple of 4.
  const width = (Math.floor((radius * 2) / shapeSize) + 3) & ~3;
  const half = Math.trunc(shapeSize / 2);
  const out: [number, number][] = [];
  for (let z = 0; z < width; z++) {
    for (let x = 0; x < width; x++) {
      const fx = snapped[0] - Math.trunc(width / 2) * shapeSize + x * shapeSize;
      const fz = snapped[1] - Math.trunc(width / 2) * shapeSize + z * shapeSize;
      const dx = fx + half - snapped[0];
      const dz = fz + half - snapped[1];
      if (dx * dx + dz * dz <= radius * radius) out.push([fx, fz]);
    }
  }
  return out;
}

// What a piece was built from, as a number: its heights and holes.
function fingerprint(block: Block): number {
  const bits = new Uint32Array(block.heights.buffer, block.heights.byteOffset, block.heights.length);
  let h = 0x811c9dc5 ^ block.size;
  for (let i = 0; i < bits.length; i++) h = Math.imul(h ^ bits[i], 0x01000193);
  return h >>> 0;
}

/** A terrain's collision pieces (`Terrain/Collision`). */
export class TerrainCollision {
  /** The pieces' parent. Navigation leaves it out: it takes the terrain's ground from its data. */
  readonly object = new THREE.Group();
  private readonly pieces = new Map<string, { object: THREE.Object3D; fingerprint: number }>();
  private lastSnapped: string | null = null;
  private made = false;

  constructor(
    readonly data: TerrainData,
    /** The terrain's own object, noted on each piece (`TerrainCollider.terrain`). */
    private readonly terrain: THREE.Object3D,
  ) {
    this.object.name = "Collision";
    this.object.userData.NavIgnore = {};
  }

  /** The pieces' objects now. */
  objects(): THREE.Object3D[] {
    return Array.from(this.pieces.values(), (piece) => piece.object);
  }

  private drop(key: string): void {
    const piece = this.pieces.get(key);
    if (!piece) return;
    piece.object.removeFromParent();
    this.pieces.delete(key);
  }

  /**
   * Makes the pieces the settings ask for now. `target`: where "dynamic" pieces gather (in the
   * terrain's own space). `rebuild`: the data changed, so every piece is looked at again
   * (those whose vertices came out the same are left alone).
   */
  update(target: { x: number; z: number }, rebuild = false): void {
    const data = this.data;
    const settings = data.settings.collision;
    if (settings.mode === "off") {
      for (const key of Array.from(this.pieces.keys())) this.drop(key);
      this.made = false;
      return;
    }
    if (!this.made) rebuild = true;
    this.made = true;
    const spacing = data.vertexSpacing;
    const regionSize = data.regionSize;
    let wanted: [number, number, number][];
    if (settings.mode === "full") {
      if (!rebuild) return;
      wanted = data.regions.map((region) => [region.x * regionSize, region.z * regionSize, regionSize]);
    } else {
      const snapped = snapToGrid(target.x, target.z, spacing, settings.shape_size);
      const key = `${snapped[0]},${snapped[1]}`;
      if (!rebuild && this.lastSnapped === key) return;
      this.lastSnapped = key;
      wanted = dynamicPieces(snapped, settings.radius, settings.shape_size).map(([x, z]) => [x, z, settings.shape_size]);
    }
    const keep = new Set(wanted.map(([x, z]) => `${x},${z}`));
    for (const key of Array.from(this.pieces.keys())) if (!keep.has(key)) this.drop(key);
    for (const [x, z, size] of wanted) {
      const key = `${x},${z}`;
      const old = this.pieces.get(key);
      if (!rebuild && old) continue;
      const block = sampleBlock(data, x, z, size);
      // A hole has no height: it takes the lowest height in the block, which keeps the
      // collider's height range (and so its 16-bit precision) tight.
      const count = size + 1;
      const holes = new Uint8Array(block.holes ? count * count : 0);
      let lowest = Infinity;
      let solid = 0;
      for (let i = 0; i < block.heights.length; i++) {
        if (Number.isNaN(block.heights[i])) holes[i] = 1;
        else {
          solid++;
          lowest = Math.min(lowest, block.heights[i]);
        }
      }
      if (!block.inRegion || solid === 0) {
        this.drop(key);
        continue;
      }
      const print = fingerprint(block);
      if (old && old.fingerprint === print) continue;
      if (block.holes) for (let i = 0; i < block.heights.length; i++) if (holes[i]) block.heights[i] = lowest;
      const object = old?.object ?? new THREE.Object3D();
      object.name = `Terrain collision (${x}, ${z})`;
      // The heightfield's grid is centred on its object: the block's middle, at height 0.
      object.position.set((x + size / 2) * spacing, 0, (z + size / 2) * spacing);
      rigidBody(object, "Static");
      collider(
        object,
        { Heightfield: { heights: block.heights, columns: count, rows: count, scale: [spacing, 1, spacing], holes } },
        { friction: settings.friction, restitution: settings.restitution, layers: { member_of: settings.member_of, collides_with: settings.collides_with } },
      );
      object.userData.TerrainCollider = { terrain: this.terrain };
      if (!old) this.object.add(object);
      this.pieces.set(key, { object, fingerprint: print });
    }
  }

  /** Takes every piece away. */
  clear(): void {
    for (const key of Array.from(this.pieces.keys())) this.drop(key);
    this.made = false;
    this.lastSnapped = null;
  }
}
