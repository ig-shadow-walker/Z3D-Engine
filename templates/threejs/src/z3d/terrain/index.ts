// z3d's runtime for three.js games: terrain. Big landscapes from heightmaps, a port of Z3D's
// engine's terrain (itself a port of Terrain3D, https://github.com/TokisanGames/Terrain3D, MIT,
// Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and Contributors). It reads the same
// files as Z3D games, so a terrain made for one engine works in the other: a folder in public/
// (assets/ in Z3D games), usually terrain/<name>/, with terrain.toml and each region's
// .height.r32, .control.u32 and .color.png (see the engine's terrain/FORMAT.md).
//
//   import { Terrain } from "../z3d/terrain";
//   const terrain = await Terrain.load(game, "terrain/hills");
//   const y = terrain.height(x, z);        // the ground's height (null outside it and in holes)
//   terrain.snap(player, 0.9);             // stands an object on the ground
//
// With terrain.toml's [[meshes]] and the regions' .instances.bin, it draws the scattered meshes too
// (instancer.ts). A game that doesn't import it doesn't download it. The z3d-threejs-terrain
// skill says more.

import * as THREE from "three/webgpu";
import type { Game } from "../game";
import { component } from "../world";
import { decodeControl, type Control } from "./control";
import { terrainFromFiles, type TerrainData } from "./data";
import { terrainMaterial, type TerrainMaterial } from "./material";
import { Instancer } from "./instancer";
import { gridGeometry, isStandard, MESH_TYPES, meshTypeSize, Offsets, pieceMeshType, pieces, place, shouldSnap, snap, type MeshType, type Piece } from "./mesher";
import { TerrainCollision } from "./physics";
import { parseSettings } from "./settings";
import { mapTextures, noiseTexture, proceduralTextures, textureArraysFromFiles } from "./textures";

export { TerrainData, decodeInstances, type Region, type Instance, type InstanceGroup } from "./data";
export { decodeControl, encodeControl, type Control } from "./control";
export { parseSettings, locationToString, stringToLocation, type TerrainSettings, type MaterialSettings, type MeshSettings, type TextureSettings } from "./settings";
export { parseToml } from "./toml";
export { Instancer, type InstancerStats } from "./instancer";
export { TerrainCollision } from "./physics";

export interface TerrainOptions {
  /** What the detail follows (default: the camera as it draws). */
  target?: THREE.Object3D | null;
  /** Where the terrain goes in the scene (default: the game's scene). */
  parent?: THREE.Object3D;
}

// A file's bytes, or undefined when it isn't there (Vite's server answers a missing file with
// the page itself).
async function fetchOptional(url: string): Promise<Uint8Array | undefined> {
  const response = await fetch(url);
  if (!response.ok || (response.headers.get("content-type") ?? "").includes("text/html")) return undefined;
  return new Uint8Array(await response.arrayBuffer());
}

async function fetchRequired(url: string): Promise<Uint8Array> {
  const bytes = await fetchOptional(url);
  if (!bytes) throw new Error(`terrain: couldn't load ${url}`);
  return bytes;
}

/** A terrain in the scene: its data, its clipmap meshes and its material. */
export class Terrain {
  /** The terrain's object in the scene (`Terrain`), with its `Terrain` component. */
  readonly object = new THREE.Group();
  /** The clipmap's pieces (`Terrain/Clipmap`), moved to follow the target. */
  readonly clipmap = new THREE.Group();
  /** What the detail follows (null: the camera). */
  target: THREE.Object3D | null;
  private materialParts!: TerrainMaterial;
  private textures: THREE.Texture[] = [];
  private meshes: { mesh: THREE.Mesh; piece: Piece }[] = [];
  private geometries = new Map<MeshType, THREE.BufferGeometry>();
  private offsets!: Offsets;
  private last: [number, number] | null = null;
  private disposed = false;
  /** The scattered meshes (`[[meshes]]` and `.instances.bin`), if the terrain has any. */
  instancer: Instancer | null = null;
  /** The ground's collision pieces (`Terrain/Collision`), once `colliders()` has made them. */
  collision: TerrainCollision | null = null;
  private readonly info: Record<string, unknown>;

  private constructor(
    readonly game: Game,
    /** The folder it was loaded from (`terrain/hills`). */
    readonly source: string,
    /** The regions and their maps: `terrain.data.surfaceHeight(x, z)` and the rest. */
    readonly data: TerrainData,
    private groundTextures: { albedo: THREE.DataArrayTexture; normal: THREE.DataArrayTexture },
    // Whether the ground textures are this terrain's own (not the shared procedural set).
    private readonly ownsTextures: boolean,
    options: TerrainOptions,
  ) {
    this.target = options.target ?? null;
    this.object.name = "Terrain";
    this.clipmap.name = "Clipmap";
    this.object.add(this.clipmap);
    this.info = component(this.object, "Terrain", {} as Record<string, unknown>);
    this.build();
    (options.parent ?? game.scene).add(this.object);
    game.beforeDraw((camera) => {
      if (!this.disposed) this.follow(camera);
    });
    // "dynamic" collision follows the target as the game runs.
    game.each(() => {
      if (!this.disposed && this.collision) this.collision.update(this.collisionTarget());
    });
  }

  /**
   * Loads a terrain from its folder in public/ (`"terrain/hills"`, holding terrain.toml; a path
   * ending in `.toml` names the file itself) and puts it in the scene.
   */
  static async load(game: Game, source: string, options: TerrainOptions = {}): Promise<Terrain> {
    const file = source.endsWith(".toml") ? source : `${source.replace(/\/+$/, "")}/terrain.toml`;
    const folder = file.slice(0, file.lastIndexOf("/") + 1);
    const text = new TextDecoder().decode(await fetchRequired(file));
    let settings;
    try {
      settings = parseSettings(text);
    } catch (error) {
      throw new Error(`${file}: ${(error as Error).message}`);
    }
    const [data, ground] = await Promise.all([
      terrainFromFiles(settings, (name) => fetchOptional(folder + name)),
      settings.textures.length > 0 ? textureArraysFromFiles(settings, fetchRequired) : Promise.resolve(proceduralTextures(settings.material.texture_filtering)),
    ]);
    const terrain = new Terrain(game, source, data, ground, settings.textures.length > 0, options);
    await terrain.instancer?.load();
    return terrain;
  }

  /** The material the terrain draws with. */
  get material(): THREE.MeshStandardNodeMaterial {
    return this.materialParts.material;
  }

  // Makes the clipmap's meshes, the map textures and the material.
  private build(): void {
    const settings = this.data.settings;
    const maps = mapTextures(this.data);
    this.textures = [maps.height, maps.control, maps.color, maps.regions];
    const count = settings.textures.length > 0 ? settings.textures.length : 4;
    this.materialParts = terrainMaterial(settings, { ...maps, ...this.groundTextures, noise: noiseTexture(), count });
    const size = settings.mesh.size;
    const m = settings.material;
    const [lo, hi] = this.data.heightRange;
    let margin = settings.mesh.cull_margin;
    // The noise hills the CPU doesn't know about.
    if (m.world_background === "noise") margin += Math.abs(m.world_noise_height) * 20 + Math.abs(m.world_noise_offset[1]) * 100;
    const low = Math.min(lo, m.ground_level) - margin - 0.1;
    const high = Math.max(hi, m.ground_level) + margin + 0.1;
    for (const type of MESH_TYPES) {
      const [w, h] = meshTypeSize(type, size);
      const geometry = gridGeometry(w, h, isStandard(type));
      geometry.boundingBox = new THREE.Box3(new THREE.Vector3(0, low, 0), new THREE.Vector3(w, high, h));
      geometry.boundingSphere = geometry.boundingBox.getBoundingSphere(new THREE.Sphere());
      this.geometries.set(type, geometry);
    }
    this.offsets = new Offsets(size);
    for (const piece of pieces(settings.mesh.lods)) {
      const type = pieceMeshType(piece);
      const mesh = new THREE.Mesh(this.geometries.get(type)!, this.materialParts.material);
      mesh.name = `Terrain clipmap LOD${piece.lod} ${type}`;
      mesh.castShadow = settings.mesh.cast_shadows;
      mesh.receiveShadow = true;
      this.clipmap.add(mesh);
      this.meshes.push({ mesh, piece });
    }
    this.last = null;
    if (settings.meshes.length > 0 || this.data.regions.some((r) => r.instances.length > 0)) {
      this.instancer = new Instancer(this.data);
      this.object.add(this.instancer.object);
    }
    Object.assign(this.info, {
      source: this.source,
      regions: [...settings.regions],
      region_size: settings.region_size,
      vertex_spacing: settings.vertex_spacing,
      height_range: [...this.data.heightRange],
      lods: settings.mesh.lods,
      mesh_size: settings.mesh.size,
      textures: settings.textures.length > 0 ? settings.textures.map((t) => t.name) : ["rock", "grass", "dirt", "snow"],
      debug_view: m.debug_view,
    });
  }

  private clear(): void {
    for (const { mesh } of this.meshes) this.clipmap.remove(mesh);
    this.meshes = [];
    for (const geometry of this.geometries.values()) geometry.dispose();
    this.geometries.clear();
    for (const texture of this.textures) texture.dispose();
    this.materialParts.material.dispose();
    this.instancer?.dispose();
    this.instancer = null;
  }

  /**
   * Builds the meshes, maps and material again after `terrain.data` or its settings changed
   * (`terrain.data.settings.material.debug_view = "heightmap"; terrain.refresh()`).
   */
  refresh(): void {
    this.clear();
    this.build();
    // The scattered meshes appear when their files have loaded again.
    void this.instancer?.load();
    this.collision?.update(this.collisionTarget(), true);
  }

  /** Moves the clipmap to follow its target (z3d calls this before every picture). */
  follow(camera: THREE.Camera): void {
    const at = this.target ? this.target.getWorldPosition(new THREE.Vector3()) : camera.getWorldPosition(new THREE.Vector3());
    this.materialParts.target.value.copy(at);
    // Scattered meshes pick their LODs by the distance from the camera that's drawing.
    this.instancer?.update(camera.getWorldPosition(new THREE.Vector3()), this.game.time.elapsed);
    const spacing = this.data.vertexSpacing;
    if (!shouldSnap(this.last, at.x, at.z, spacing)) return;
    this.last = [at.x, at.z];
    const placements = snap(at.x, at.z, this.data.settings.mesh.lods, spacing);
    for (const { mesh, piece } of this.meshes) {
      const p = place(this.offsets, piece, placements[piece.lod]);
      mesh.position.set(p.x, 0, p.z);
      mesh.scale.set(p.scale, 1, p.scale);
    }
  }

  /** The ground's height under world X, Z as drawn, or null outside the terrain and in holes. */
  height(x: number, z: number): number | null {
    const h = this.data.surfaceHeight(x, z);
    return Number.isFinite(h) ? h : null;
  }

  /** The ground's normal under X, Z, or null outside the terrain and in holes. */
  normal(x: number, z: number, out = new THREE.Vector3()): THREE.Vector3 | null {
    const n = this.data.normal(x, z);
    return n ? out.set(n[0], n[1], n[2]) : null;
  }

  /** The point on the ground under X, Z, or null. */
  ground(x: number, z: number, out = new THREE.Vector3()): THREE.Vector3 | null {
    const h = this.height(x, z);
    return h === null ? null : out.set(x, h, z);
  }

  /**
   * Stands `object` on the ground: its Y becomes the ground's height under it plus `offset`
   * (half a character's height, say). False (and it stays put) outside the terrain or over a hole.
   */
  snap(object: THREE.Object3D, offset = 0): boolean {
    const h = this.height(object.position.x, object.position.z);
    if (h === null) return false;
    object.position.y = h + offset;
    return true;
  }

  /** Whether there's a hole in the ground under X, Z. */
  isHole(x: number, z: number): boolean {
    return this.data.hole(x, z);
  }

  /** The control pixel's fields under X, Z (textures, blend, hole, navigation, autoshader). */
  control(x: number, z: number): Control | null {
    const c = this.data.control(x, z);
    return c === undefined ? null : decodeControl(c);
  }

  /** The ground textures shown under X, Z: base id, overlay id and the blend, or null. */
  textureId(x: number, z: number): [number, number, number] | null {
    return this.data.textureId(x, z);
  }

  // Where "dynamic" collision gathers: the target (else the game's camera), in the terrain's own space.
  private collisionTarget(): THREE.Vector3 {
    const at = (this.target ?? this.game.camera).getWorldPosition(new THREE.Vector3());
    return this.object.worldToLocal(at);
  }

  /**
   * Makes the ground collide in z3d's physics (src/z3d/physics): static heightfield colliders
   * under `Terrain/Collision`, as terrain.toml's `[collision]` says and as Z3D's engine makes
   * them (see physics.ts). Call it once, with or before `Physics.create`; `refresh()` rebuilds
   * them after the data changes. Returns the pieces' parent.
   */
  colliders(): THREE.Group {
    if (!this.collision) {
      this.collision = new TerrainCollision(this.data, this.object);
      this.object.add(this.collision.object);
    }
    this.collision.update(this.collisionTarget(), true);
    return this.collision.object;
  }

  /** Takes the terrain out of the scene and frees its GPU memory. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clear();
    this.collision?.clear();
    this.object.removeFromParent();
    if (this.ownsTextures) {
      this.groundTextures.albedo.dispose();
      this.groundTextures.normal.dispose();
    }
  }
}

/*
This folder (src/z3d/terrain) is ported from Terrain3D,
https://github.com/TokisanGames/Terrain3D, under the following license.

MIT License

Copyright (c) 2023-2026 Cory Petkovsek, Roope Palmroos, and Contributors.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/
