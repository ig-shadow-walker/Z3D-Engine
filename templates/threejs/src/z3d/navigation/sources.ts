// z3d's runtime for three.js games: what the navmesh is built from, as triangles in Recast's
// space (the game's own in 3D; a 2D game's XY plane laid flat as Recast's XZ).
//
// - Meshes under an object with `NavSurface` (floors, walls, ramps, crates: everything that's
//   walked on or in the way and doesn't move), instanced meshes included, without subtrees
//   marked `NavIgnore` and without agents and obstacles. In a 2D game the floor is the whole
//   of the bounds, and these meshes' shapes on the XY plane are walls.
// - Colliders (z3d's physics, src/z3d/physics), as in Z3D's engine: every `Collider`'s shape,
//   except sensors and the colliders of bodies that move (Dynamic and Kinematic), unless
//   they're under a `NavSurface`. An object with a collider gives its collider, not its mesh.
// - A terrain's ground (`Navigation.create(game, { terrain })`): its triangles straight from its
//   data, the same ones its colliders use, without holes. Once any vertex is painted walkable
//   (the control map's navigation bit), only triangles with all three corners painted are
//   walked on; with nothing painted, the whole terrain is.

import * as THREE from "three/webgpu";
import type { TerrainData } from "../terrain/data";
import { isNav } from "../terrain/control";
import { regionSamples } from "../terrain/physics";
import { colliderFields, colliderKind, type Collider } from "../physics/components";
import { shapeBox, shapeTriangles } from "../physics/geometry";
import type { Vec3 } from "./config";

/** Triangles, 9 numbers each (three corners), and their bounds, in Recast's space. */
export interface Soup {
  key: string;
  tris: Float32Array;
  min: Vec3;
  max: Vec3;
  /** For big soups: their triangles by tile, for one layout. */
  bins?: { layout: number; byTile: Map<number, Uint32Array> };
}

const BIG = 2048;

/** How high a 2D game's walls stand in Recast's space (its floor is at 0). */
export const WALL_2D = 4;

/** A 2D game's floor: one flat square over the bounds. */
export function floor2D(min: Vec3, max: Vec3): Soup {
  const tris = new Float32Array([min[0], 0, min[2], min[0], 0, max[2], max[0], 0, max[2], min[0], 0, min[2], max[0], 0, max[2], max[0], 0, min[2]]);
  return { key: `floor:${min.join(',')}:${max.join(',')}`, tris, ...bounds(tris) };
}

function bounds(tris: Float32Array): { min: Vec3; max: Vec3 } {
  const min: Vec3 = [Infinity, Infinity, Infinity];
  const max: Vec3 = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < tris.length; i += 3) {
    for (let a = 0; a < 3; a++) {
      const v = tris[i + a];
      if (v < min[a]) min[a] = v;
      if (v > max[a]) max[a] = v;
    }
  }
  return { min, max };
}

const m = new THREE.Matrix4();
const im = new THREE.Matrix4();

/** A mesh's key: changes when its geometry, its place or its instances do. */
export function meshKey(mesh: THREE.Mesh): string {
  const geometry = mesh.geometry as THREE.BufferGeometry;
  const position = geometry.getAttribute("position");
  const e = mesh.matrixWorld.elements;
  const version = position ? ((position as THREE.InterleavedBufferAttribute).isInterleavedBufferAttribute ? (position as THREE.InterleavedBufferAttribute).data.version : (position as THREE.BufferAttribute).version) : 0;
  let key = `${geometry.uuid}:${version}:${geometry.index?.version ?? 0}:${geometry.drawRange.start}:${geometry.drawRange.count}`;
  for (let i = 0; i < 16; i++) key += ":" + Math.round(e[i] * 1e4);
  if (mesh instanceof THREE.InstancedMesh) key += `:i${mesh.count}:${mesh.instanceMatrix.version}`;
  return key;
}

/** A mesh's triangles (each instance's, for an instanced mesh) in Recast's space. */
export function meshSoup(mesh: THREE.Mesh, twoD: boolean): Soup | null {
  const geometry = mesh.geometry as THREE.BufferGeometry;
  const position = geometry.getAttribute("position");
  if (!position) return null;
  const index = geometry.index;
  const start = geometry.drawRange.start;
  const total = index ? index.count : position.count;
  const end = Math.min(total, start + (Number.isFinite(geometry.drawRange.count) ? geometry.drawRange.count : total));
  const corners = Math.floor((end - start) / 3) * 3;
  if (corners <= 0) return null;
  const matrices: THREE.Matrix4[] = [];
  if (mesh instanceof THREE.InstancedMesh) {
    for (let i = 0; i < mesh.count; i++) {
      mesh.getMatrixAt(i, im);
      matrices.push(new THREE.Matrix4().multiplyMatrices(mesh.matrixWorld, im));
    }
  } else {
    matrices.push(mesh.matrixWorld);
  }
  // 2D: each triangle laid flat and stood up as a wall, WALL_2D high (its top and sides).
  const tris = new Float32Array(matrices.length * corners * 3 * (twoD ? 7 : 1));
  let o = 0;
  const corner3 = [new THREE.Vector3(), new THREE.Vector3(), new THREE.Vector3()];
  const put = (x: number, y: number, z: number) => {
    tris[o++] = x;
    tris[o++] = y;
    tris[o++] = z;
  };
  for (const matrix of matrices) {
    m.copy(matrix);
    // A mirroring transform turns triangles over: put them back.
    const flip = m.determinant() < 0;
    for (let c = start; c < start + corners; c += 3) {
      for (let k = 0; k < 3; k++) {
        const corner = flip && k > 0 ? 3 - k : k;
        const i = index ? index.getX(c + corner) : c + corner;
        corner3[k].fromBufferAttribute(position, i).applyMatrix4(m);
      }
      if (!twoD) {
        for (const p of corner3) put(p.x, p.y, p.z);
        continue;
      }
      // Recast's (x, z) is the game's (x, y); the top faces up.
      const [a, b, d] = corner3;
      const ny = (b.y - a.y) * (d.x - a.x) - (b.x - a.x) * (d.y - a.y);
      const ring = ny < 0 ? [a, d, b] : [a, b, d];
      for (const p of ring) put(p.x, WALL_2D, p.y);
      for (let e = 0; e < 3; e++) {
        const p = ring[e];
        const q = ring[(e + 1) % 3];
        put(p.x, -1, p.y);
        put(q.x, -1, q.y);
        put(q.x, WALL_2D, q.y);
        put(p.x, -1, p.y);
        put(q.x, WALL_2D, q.y);
        put(p.x, WALL_2D, p.y);
      }
    }
  }
  return { key: meshKey(mesh), tris, ...bounds(tris) };
}

const lists = new WeakMap<object, number>();
let nextList = 1;

function placeKey(object: THREE.Object3D): string {
  const e = object.matrixWorld.elements;
  let key = "";
  for (let i = 0; i < 16; i++) key += ":" + Math.round(e[i] * 1e4);
  return key;
}

/** A collider's key: changes when its shape or its place do (a long list counts by which list it is and its length). */
export function colliderKey(object: THREE.Object3D): string {
  const shape = object.userData.Collider as Collider;
  if (typeof shape === "string") return `c:${shape}:${(object as THREE.Mesh).isMesh ? meshKey(object as THREE.Mesh) : placeKey(object)}`;
  let key = `c:${colliderKind(shape)}`;
  const fields = colliderFields(shape);
  for (const name in fields) {
    const value = fields[name];
    if (typeof value === "number") key += `:${value}`;
    else if (value !== null && typeof value === "object") {
      const list = value as ArrayLike<number> & { x?: number; y?: number; z?: number };
      if (typeof list.length === "number") {
        let id = lists.get(value);
        if (id === undefined) lists.set(value, (id = nextList++));
        key += `:l${id}.${list.length}`;
      } else key += `:${list.x},${list.y},${list.z}`;
    }
  }
  return key + placeKey(object);
}

function meshBounds(object: THREE.Object3D): THREE.Box3 | null {
  const geometry = (object as THREE.Mesh).geometry as THREE.BufferGeometry | undefined;
  if (!geometry) return null;
  if (!geometry.boundingBox) geometry.computeBoundingBox();
  return geometry.boundingBox;
}

/** A collider's shape as triangles in the game's space (round shapes with a few sides). */
export function colliderSoup(object: THREE.Object3D): Soup | null {
  const shape = object.userData.Collider as Collider;
  let found;
  try {
    found = shapeTriangles(shape, object);
  } catch {
    return null;
  }
  if (!found || found.indices.length < 3) return null;
  const { positions, indices } = found;
  m.copy(object.matrixWorld);
  // A mirroring transform turns triangles over: put them back.
  const flip = m.determinant() < 0;
  const count = Math.floor(indices.length / 3);
  const tris = new Float32Array(count * 9);
  const p = new THREE.Vector3();
  for (let t = 0; t < count; t++) {
    for (let k = 0; k < 3; k++) {
      const i = indices[t * 3 + (flip && k > 0 ? 3 - k : k)] * 3;
      p.set(positions[i], positions[i + 1], positions[i + 2]).applyMatrix4(m);
      tris[t * 9 + k * 3] = p.x;
      tris[t * 9 + k * 3 + 1] = p.y;
      tris[t * 9 + k * 3 + 2] = p.z;
    }
  }
  return { key: colliderKey(object), tris, ...bounds(tris) };
}

/** The box around a collider's shape in the game's space, or null when it has none. */
export function colliderBox(object: THREE.Object3D): THREE.Box3 | null {
  let box;
  try {
    box = shapeBox(object.userData.Collider as Collider, meshBounds(object));
  } catch {
    return null;
  }
  if (!box || !box.min.every(Number.isFinite) || !box.max.every(Number.isFinite)) return null;
  return new THREE.Box3(new THREE.Vector3(box.min[0], box.min[1], box.min[2]), new THREE.Vector3(box.max[0], box.max[1], box.max[2])).applyMatrix4(object.matrixWorld);
}

/** A terrain's ground, one soup per region. */
export function terrainSoups(data: TerrainData, version: number): Soup[] {
  const size = data.regionSize;
  const spacing = data.vertexSpacing;
  // Painted navigation: only what's painted, once anything is.
  let painted = false;
  for (const region of data.regions) {
    if (region.control.some((pixel) => isNav(pixel))) {
      painted = true;
      break;
    }
  }
  const out: Soup[] = [];
  for (const region of data.regions) {
    const { heights, count } = regionSamples(data, region.x, region.z);
    const originX = region.x * size * spacing;
    const originZ = region.z * size * spacing;
    const at = (c: number, r: number) => r * count + c;
    const hole = (c: number, r: number) => Number.isNaN(heights[at(c, r)]);
    const walk = (c: number, r: number) => {
      if (!painted) return true;
      const pixel = data.controlDescaled(region.x * size + c, region.z * size + r);
      return pixel !== undefined && isNav(pixel);
    };
    const list: number[] = [];
    const push = (c: number, r: number) => list.push(originX + c * spacing, heights[at(c, r)], originZ + r * spacing);
    for (let r = 0; r < size; r++) {
      for (let c = 0; c < size; c++) {
        const onDiagonal = hole(c, r) || hole(c + 1, r + 1);
        const diagonalWalked = walk(c, r) && walk(c + 1, r + 1);
        // The same triangles as the collider: the +Z side's, then the +X side's.
        if (!(onDiagonal || hole(c, r + 1)) && diagonalWalked && walk(c, r + 1)) {
          push(c, r);
          push(c, r + 1);
          push(c + 1, r + 1);
        }
        if (!(onDiagonal || hole(c + 1, r)) && diagonalWalked && walk(c + 1, r)) {
          push(c, r);
          push(c + 1, r + 1);
          push(c + 1, r);
        }
      }
    }
    if (list.length === 0) continue;
    const tris = new Float32Array(list);
    out.push({ key: `terrain:${region.x},${region.z}:${version}`, tris, ...bounds(tris) });
  }
  return out;
}

/** How tiles lie: where the first starts, how wide each is, how many there are. */
export interface Layout {
  id: number;
  origin: Vec3;
  top: number;
  width: number;
  tilesX: number;
  tilesZ: number;
  /** How far past a tile's edge its triangles reach (Recast's border). */
  border: number;
}

/** The tiles a box (Recast's space) touches, with `grow` around it. */
export function tilesUnder(layout: Layout, min: Vec3, max: Vec3, grow: number): number[] {
  const x0 = Math.max(0, Math.floor((min[0] - grow - layout.origin[0]) / layout.width));
  const x1 = Math.min(layout.tilesX - 1, Math.floor((max[0] + grow - layout.origin[0]) / layout.width));
  const z0 = Math.max(0, Math.floor((min[2] - grow - layout.origin[2]) / layout.width));
  const z1 = Math.min(layout.tilesZ - 1, Math.floor((max[2] + grow - layout.origin[2]) / layout.width));
  const out: number[] = [];
  for (let z = z0; z <= z1; z++) for (let x = x0; x <= x1; x++) out.push(z * layout.tilesX + x);
  return out;
}

/** The soup's triangles a tile needs (with its border), as indices into the soup. */
function trianglesFor(soup: Soup, layout: Layout, tile: number): Uint32Array | null {
  const count = soup.tris.length / 9;
  if (count <= BIG) return null;
  if (!soup.bins || soup.bins.layout !== layout.id) {
    const lists = new Map<number, number[]>();
    const tmin: Vec3 = [0, 0, 0];
    const tmax: Vec3 = [0, 0, 0];
    for (let t = 0; t < count; t++) {
      const b = t * 9;
      tmin[0] = Math.min(soup.tris[b], soup.tris[b + 3], soup.tris[b + 6]);
      tmax[0] = Math.max(soup.tris[b], soup.tris[b + 3], soup.tris[b + 6]);
      tmin[2] = Math.min(soup.tris[b + 2], soup.tris[b + 5], soup.tris[b + 8]);
      tmax[2] = Math.max(soup.tris[b + 2], soup.tris[b + 5], soup.tris[b + 8]);
      for (const i of tilesUnder(layout, tmin, tmax, layout.border)) {
        let list = lists.get(i);
        if (!list) lists.set(i, (list = []));
        list.push(t);
      }
    }
    const byTile = new Map<number, Uint32Array>();
    for (const [i, list] of lists) byTile.set(i, new Uint32Array(list));
    soup.bins = { layout: layout.id, byTile };
  }
  return soup.bins.byTile.get(tile) ?? new Uint32Array(0);
}

/** Every soup's triangles under a tile, gathered into one vertex list and index list. */
export function gather(soups: Iterable<Soup>, layout: Layout, tile: number): { verts: Float32Array; tris: Int32Array } {
  const tx = tile % layout.tilesX;
  const tz = Math.floor(tile / layout.tilesX);
  const minX = layout.origin[0] + tx * layout.width - layout.border;
  const maxX = minX + layout.width + layout.border * 2;
  const minZ = layout.origin[2] + tz * layout.width - layout.border;
  const maxZ = minZ + layout.width + layout.border * 2;
  const parts: { soup: Soup; picked: Uint32Array | null }[] = [];
  let total = 0;
  for (const soup of soups) {
    if (soup.max[0] < minX || soup.min[0] > maxX || soup.max[2] < minZ || soup.min[2] > maxZ) continue;
    const picked = trianglesFor(soup, layout, tile);
    total += picked ? picked.length : soup.tris.length / 9;
    parts.push({ soup, picked });
  }
  const verts = new Float32Array(total * 9);
  const tris = new Int32Array(total * 3);
  let o = 0;
  for (const { soup, picked } of parts) {
    if (picked) {
      for (const t of picked) {
        verts.set(soup.tris.subarray(t * 9, t * 9 + 9), o * 9);
        o++;
      }
    } else {
      verts.set(soup.tris, o * 9);
      o += soup.tris.length / 9;
    }
  }
  for (let i = 0; i < tris.length; i++) tris[i] = i;
  return { verts, tris };
}
