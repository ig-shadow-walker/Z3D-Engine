// z3d's runtime for three.js games: navigation. Agents find their way around the level on a
// navmesh, built at runtime in tiles from what's marked in the scene (and a terrain's ground),
// and rebuilt tile by tile when that changes. Recast and Detour (recast-navigation's
// WebAssembly build, the same library Z3D's engine uses): the same settings, components and
// z3d commands as Z3D's navigation. A game that doesn't import this file doesn't download it.
//
//   import { Navigation, navSurface, navAgent } from "./z3d/navigation";
//   const nav = await Navigation.create(game);            // z3d.toml's [navigation]
//   navSurface(level);                                     // its meshes are the ground and walls
//   const guard = navAgent(guardMesh, { speed: 3 });
//   guard.target = "Door";                                 // or [x, y, z], or null to stop
//   nav.onArrived((object) => { ... });
//   nav.path(from, to)?.points; nav.reachable(from, to); nav.nearest(point)
//
// Components (in `userData`, so `z3d query` and playtests see them):
// - `NavSurface` on an object: its meshes (and its children's) are what the mesh is built from.
//   With z3d's physics, colliders are too, as in Z3D: every `Collider` except sensors and the
//   colliders of bodies that move (those count only under a `NavSurface`).
// - `NavIgnore`: left out (with its children).
// - `NavObstacle`: a thing that moves and is in the way: its box cuts a hole, following it.
// - `NavArea { area }`: its box costs more to cross (an area of `[navigation.areas]`).
// - `NavLink { to, point, bothWays, area, radius }`: a jump, ladder or drop to another place.
// - `NavAgent`: walks to `target`; z3d keeps `NavAgentStatus` up to date beside it.

import * as THREE from "three/webgpu";
import {
  Crowd,
  Detour,
  NavMesh,
  NavMeshParams,
  NavMeshQuery,
  QueryFilter,
  getNavMeshPositionsAndIndices,
  init,
  setRandomSeed,
  statusDetail,
  statusFailed,
  type CrowdAgent,
} from "@recast-navigation/core";
import settingsText from "../../../z3d.toml?raw";
import type { Game } from "../game";
import type { TerrainData } from "../terrain/data";
import { parseToml, type Table } from "../terrain/toml";
import { addressOf, component, find } from "../world";
import { buildTile, type AreaBox, type Link } from "./build";
import { areaId, filterFor, kindIndex, readConfig, type NavConfig, type Vec3 } from "./config";
import { colliderBox, colliderKey, colliderSoup, floor2D, gather, meshKey, meshSoup, terrainSoups, tilesUnder, WALL_2D, type Layout, type Soup } from "./sources";
import { NavDrawing } from "./draw";

export type { NavConfig, AgentKind, Vec3 } from "./config";

/** Where an agent goes: a point, an object's name or address (followed as it moves), or nowhere. */
export type NavTarget = Vec3 | string | null;

/** Finds its way to `target` on the navmesh (the `NavAgent` component). */
export interface NavAgent {
  /** Its kind, from `[navigation.agents]` ("": the first). */
  kind: string;
  target: NavTarget;
  speed: number;
  acceleration: number;
  /** How near the target counts as there. */
  stopDistance: number;
  /** Steers around other agents. */
  avoid: boolean;
  /** "transform": navigation moves the object. "report": only `NavAgentStatus` (the game moves it). */
  mode: "transform" | "report";
  /** From the mesh up to the object's origin (a capsule's: half its height). */
  offset: number;
  /** Turns its +Z toward where it's going (as `Object3D.lookAt` does). */
  turn: boolean;
}

export type NavState = "Waiting" | "Idle" | "Moving" | "Arrived" | "Unreachable" | "Stuck";

/** How an agent is doing (the `NavAgentStatus` component; navigation sets it). */
export interface NavAgentStatus {
  state: NavState;
  velocity: Vec3;
  /** Where it's going (on the mesh). */
  target: Vec3 | null;
  /** Straight-line distance left. */
  distance: number;
  /** The next corners of its path. */
  path: Vec3[];
  /** Its path doesn't reach the target. */
  partial: boolean;
}

/** A path on the navmesh. */
export interface NavPath {
  points: Vec3[];
  /** It reaches the end (else it goes as near as it can). */
  complete: boolean;
  length: number;
}

export interface NavigationOptions {
  /** A terrain whose ground is walked on (its `data`). */
  terrain?: TerrainData;
  /** `[navigation]`'s settings, in place of z3d.toml's. */
  settings?: Table;
  /** Milliseconds a tick may spend building tiles (at least one tile a tick is built). Default 6. */
  budget?: number;
  /**
   * Tiles built a tick while z3d steps the clock (playtests, `z3d step`): a count, not a time,
   * so every run builds the same tiles on the same ticks. Default 8.
   */
  tilesPerStep?: number;
}

// ---------------------------------------------------------------------------------------
// Components

/** Marks `object`'s meshes (and its children's) as what the navmesh is built from. */
export function navSurface(object: THREE.Object3D): void {
  component(object, "NavSurface", {});
}

/** Leaves `object` (and its children) out of the navmesh. */
export function navIgnore(object: THREE.Object3D): void {
  component(object, "NavIgnore", {});
}

/** A moving thing in the way: its box cuts a hole in the navmesh, following it. */
export function navObstacle(object: THREE.Object3D): void {
  component(object, "NavObstacle", {});
}

/** `object`'s box is `area` (one of `[navigation.areas]`): it costs more to cross, or is avoided. */
export function navArea(object: THREE.Object3D, area: string): { area: string } {
  return component(object, "NavArea", { area });
}

export interface NavLinkData {
  /** The other end: an object's name or address. Empty: `point`. */
  to: string;
  point: Vec3;
  /** Both ways (a ladder), or only from here (a drop). */
  bothWays: boolean;
  /** Its area (for its cost); empty: plain ground. */
  area: string;
  /** How near its ends an agent takes it (0: the agents' radius). */
  radius: number;
}

/** A link from `object` to another place the mesh doesn't join: a jump, a ladder, a drop. */
export function navLink(object: THREE.Object3D, link: Partial<NavLinkData>): NavLinkData {
  return component(object, "NavLink", { to: "", point: [0, 0, 0], bothWays: true, area: "", radius: 0, ...link });
}

/** Makes `object` an agent. Change its `target` to send it somewhere. */
export function navAgent(object: THREE.Object3D, settings: Partial<NavAgent> = {}): NavAgent {
  const agent = component<NavAgent>(object, "NavAgent", {
    kind: "",
    target: null,
    speed: 3.5,
    acceleration: 10,
    stopDistance: 0.2,
    avoid: true,
    mode: "transform",
    offset: 0,
    turn: true,
    ...settings,
  });
  component<NavAgentStatus>(object, "NavAgentStatus", { state: "Waiting", velocity: [0, 0, 0], target: null, distance: 0, path: [], partial: false });
  return agent;
}

// ---------------------------------------------------------------------------------------
// Navigation

interface KindState {
  mesh: NavMesh;
  query: NavMeshQuery;
  crowd: Crowd;
  filter: QueryFilter;
  /** Built tiles and their polygon counts. */
  tiles: Map<number, number>;
}

interface AgentRun {
  kind: number;
  agent: CrowdAgent;
  epoch: number;
  params: string;
  asked: Vec3 | null;
  arrived: boolean;
  partial: boolean;
  progress: { at: Vec3; seconds: number };
  /** Where navigation last put it ("transform"): elsewhere means the game moved it. */
  written: THREE.Vector3 | null;
  follow: { name: string; object: THREE.Object3D } | null;
}

// Detour's crowd update flags.
const ANTICIPATE_TURNS = 1;
const OBSTACLE_AVOIDANCE = 2;
const SEPARATION = 4;
const OPTIMIZE_VIS = 8;
const OPTIMIZE_TOPO = 16;

const round = (v: number, places = 100) => Math.round(v * places) / places;
const round3 = (p: Vec3): Vec3 => [round(p[0]), round(p[1]), round(p[2])];
const distance = (a: Vec3, b: Vec3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const xyz = (p: { x: number; y: number; z: number }): Vec3 => [p.x, p.y, p.z];
const vec = (p: Vec3) => ({ x: p[0], y: p[1], z: p[2] });
const world = new THREE.Vector3();

export class Navigation {
  readonly config: NavConfig;
  /** Whether the meshes are built (no tile waiting). */
  built = false;
  /** Problems building (shown by `z3d nav`). */
  readonly problems: string[] = [];
  /** Changes whenever a tile or the meshes change. */
  generation = 0;
  private layout: Layout | null = null;
  private kinds: (KindState | null)[] = [];
  private epoch = 0;
  private readonly surfaces = new Map<THREE.Object3D, Soup>();
  private terrain: Soup[] = [];
  private floor: Soup | null = null;
  private boxes = new Map<THREE.Object3D, { box: AreaBox; key: string }>();
  private links = new Map<THREE.Object3D, { link: Link; key: string }>();
  private readonly dirty = new Set<number>();
  private readonly runs = new Map<THREE.Object3D, AgentRun>();
  private readonly arrived = new Set<(object: THREE.Object3D) => void>();
  private readonly drawing: NavDrawing;
  private readonly budget: number;
  private readonly tilesPerStep: number;
  private terrainVersion = 0;

  private constructor(
    readonly game: Game,
    config: NavConfig,
    options: NavigationOptions,
  ) {
    this.config = config;
    this.budget = options.budget ?? 6;
    this.tilesPerStep = options.tilesPerStep ?? 8;
    this.drawing = new NavDrawing(game, config.twoD);
    if (options.terrain) this.setTerrain(options.terrain);
  }

  /** Loads Recast (its WebAssembly) and starts navigation for `game`. */
  static async create(game: Game, options: NavigationOptions = {}): Promise<Navigation> {
    const table = options.settings ?? ((parseToml(settingsText).navigation as Table | undefined) ?? {});
    const config = readConfig(table);
    await init();
    const nav = new Navigation(game, config, options);
    game.each(() => nav.update());
    game.beforeDraw(() => nav.drawing.update(nav));
    game.commands.set("nav", (params) => nav.describe(params.entity === undefined ? undefined : String(params.entity)));
    game.commands.set("nav_set", (params) => nav.command(params));
    return nav;
  }

  /** The terrain whose ground is walked on (again after its data changes). */
  setTerrain(data: TerrainData | null): void {
    this.terrainVersion++;
    for (const s of this.terrain) this.markDirty(s.min, s.max, 0);
    this.terrain = data ? terrainSoups(data, this.terrainVersion) : [];
    for (const s of this.terrain) this.markDirty(s.min, s.max, 0);
  }

  /** Runs `listener` when an agent gets to its target. */
  onArrived(listener: (object: THREE.Object3D) => void): () => void {
    this.arrived.add(listener);
    return () => this.arrived.delete(listener);
  }

  /** Draws the navmesh, agents' paths and links over the game (`z3d nav draw`). */
  show(on: boolean): void {
    this.drawing.show(on);
  }

  get shown(): boolean {
    return this.drawing.shown;
  }

  /** Builds every waiting tile now (at a level's start, say), however long it takes. */
  buildAll(): void {
    this.gatherAll(true);
    this.buildTiles(Infinity);
  }

  // --- Queries --------------------------------------------------------------------------

  /** Whether the meshes are built (every tile done). */
  ready(): boolean {
    return this.built;
  }

  /** A path from `from` to `to` (null when either isn't near the mesh). */
  path(from: Vec3, to: Vec3, kind = ""): NavPath | null {
    const found = this.query(kind);
    if (!found) return null;
    const { k, state } = found;
    const half = this.extents(k);
    const a = state.query.findNearestPoly(vec(this.toRecast(from)), { filter: state.filter, halfExtents: half });
    const b = state.query.findNearestPoly(vec(this.toRecast(to)), { filter: state.filter, halfExtents: half });
    if (!a.success || !a.nearestRef || !b.success || !b.nearestRef) return null;
    const found2 = state.query.findPath(a.nearestRef, b.nearestRef, a.nearestPoint, b.nearestPoint, { filter: state.filter, maxPathPolys: 512 });
    const count = found2.polys.size;
    if (statusFailed(found2.status) || count === 0) {
      found2.polys.destroy();
      return null;
    }
    let end = b.nearestPoint;
    let complete = false;
    const last = found2.polys.get(count - 1);
    if (last !== b.nearestRef) {
      // Only part of the way: to the nearest point of the last polygon.
      end = state.query.closestPointOnPoly(last, b.nearestPoint).closestPoint;
    } else if (!statusDetail(found2.status, Detour.DT_PARTIAL_RESULT)) {
      complete = true;
    }
    const straight = state.query.findStraightPath(a.nearestPoint, end, found2.polys, { maxStraightPathPoints: 256 });
    const points: Vec3[] = [];
    for (let i = 0; i < straight.straightPathCount; i++) {
      points.push(this.fromRecast([straight.straightPath.get(i * 3), straight.straightPath.get(i * 3 + 1), straight.straightPath.get(i * 3 + 2)], from[2]));
    }
    straight.straightPath.destroy();
    straight.straightPathFlags.destroy();
    straight.straightPathRefs.destroy();
    found2.polys.destroy();
    let length = 0;
    for (let i = 1; i < points.length; i++) length += distance(points[i - 1], points[i]);
    return { points, complete, length };
  }

  /** Whether an agent of `kind` can walk all the way from `from` to `to`. */
  reachable(from: Vec3, to: Vec3, kind = ""): boolean {
    return this.path(from, to, kind)?.complete === true;
  }

  /** The nearest point on the mesh (within reach of the agent kind's size). */
  nearest(point: Vec3, kind = ""): Vec3 | null {
    const found = this.query(kind);
    if (!found) return null;
    const half = this.extents(found.k, 2);
    const r = found.state.query.findNearestPoly(vec(this.toRecast(point)), { filter: found.state.filter, halfExtents: half });
    return r.success && r.nearestRef ? this.fromRecast(xyz(r.nearestPoint), point[2]) : null;
  }

  /** Whether an agent could walk straight from `from` to `to`: true, or where it'd be stopped. */
  lineOfSight(from: Vec3, to: Vec3, kind = ""): true | Vec3 {
    const found = this.query(kind);
    if (!found) return from;
    const start = found.state.query.findNearestPoly(vec(this.toRecast(from)), { filter: found.state.filter, halfExtents: this.extents(found.k) });
    if (!start.success || !start.nearestRef) return from;
    const hit = found.state.query.raycast(start.nearestRef, start.nearestPoint, vec(this.toRecast(to)), { filter: found.state.filter });
    const t = hit.success ? hit.t : 0;
    if (t >= 1) return true;
    return [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, from[2] + (to[2] - from[2]) * t];
  }

  /** A random point on the mesh within `radius` of `near` (the same for the same seed). */
  randomPoint(near: Vec3, radius: number, seed: number, kind = ""): Vec3 | null {
    const found = this.query(kind);
    if (!found) return null;
    setRandomSeed(seed || 1);
    const r = found.state.query.findRandomPointAroundCircle(vec(this.toRecast(near)), radius, { filter: found.state.filter, halfExtents: this.extents(found.k) });
    return r.success && r.randomPolyRef ? this.fromRecast(xyz(r.randomPoint), near[2]) : null;
  }

  // --- Space ----------------------------------------------------------------------------

  /** The game's point in Recast's space (2D: the XY plane is Recast's XZ). */
  toRecast(p: Vec3): Vec3 {
    return this.config.twoD ? [p[0], 0, p[1]] : p;
  }

  fromRecast(p: Vec3, z = 0): Vec3 {
    return this.config.twoD ? [p[0], p[2], z] : p;
  }

  private extents(kind: number, scale = 1) {
    const k = this.config.kinds[kind];
    return this.config.twoD ? { x: k.radius * 2 * scale, y: 2 * scale, z: k.radius * 2 * scale } : { x: k.radius * 2 * scale, y: Math.max(k.height, 1) * scale, z: k.radius * 2 * scale };
  }

  private query(kind: string): { k: number; state: KindState } | null {
    const k = kindIndex(this.config, kind);
    if (k === undefined) return null;
    const state = this.kinds[k];
    return state ? { k, state } : null;
  }

  // --- Building -------------------------------------------------------------------------

  /** One tick: what the mesh is built from, tiles, then agents. */
  private update(): void {
    this.gatherAll(this.game.clock.tick % 15 === 0 || this.layout === null);
    if (this.game.clock.controlled) this.buildTiles(Infinity, this.tilesPerStep);
    else this.buildTiles(this.budget);
    this.steer(this.game.time.delta);
  }

  private markDirty(min: Vec3, max: Vec3, grow: number): void {
    if (!this.layout) return;
    for (const t of tilesUnder(this.layout, min, max, grow + this.layout.border)) this.dirty.add(t);
  }

  private objectBox(object: THREE.Object3D): { min: Vec3; max: Vec3 } | null {
    // Its collider's shape when it has one (z3d's physics), else its meshes.
    const shaped = object.userData.Collider !== undefined && !this.config.twoD ? colliderBox(object) : null;
    const box = shaped ?? new THREE.Box3().setFromObject(object);
    if (box.isEmpty()) {
      object.getWorldPosition(world);
      box.setFromCenterAndSize(world, new THREE.Vector3(0.01, 0.01, 0.01));
    }
    const a = this.toRecast(xyz(box.min));
    const b = this.toRecast(xyz(box.max));
    if (this.config.twoD) {
      return { min: [a[0], -1, a[2]], max: [b[0], WALL_2D, b[2]] };
    }
    return { min: a, max: b };
  }

  /** What the mesh is built from; `surfaces`: the meshes too (every few ticks: they rarely move). */
  private gatherAll(surfaces: boolean): void {
    const scene = this.game.scene;
    const drawn = this.drawing.group;
    const marked: THREE.Object3D[] = [];
    const shaped: THREE.Object3D[] = [];
    const boxes = new Map<THREE.Object3D, { box: AreaBox; key: string }>();
    const links = new Map<THREE.Object3D, { link: Link; key: string }>();
    const cell = this.config.cell;
    const radius = Math.max(...this.config.kinds.map((k) => k.radius));
    scene.updateMatrixWorld();
    const visit = (object: THREE.Object3D, under: boolean, moving: boolean) => {
      if (object === drawn || object.userData.NavIgnore) return;
      const data = object.userData;
      if (data.NavObstacle || data.NavArea) {
        const b = this.objectBox(object);
        let area = 0;
        if (data.NavArea && !data.NavObstacle) {
          const name = String((data.NavArea as { area?: string }).area ?? "");
          const id = areaId(this.config, name);
          if (id === undefined) this.problem(`${addressOf(object, scene)}'s NavArea: \`${name}\` isn't one of [navigation.areas]`);
          area = id ?? 0;
        }
        if (b) {
          const key = `${b.min.map((v) => Math.round(v / cell)).join(",")}:${b.max.map((v) => Math.round(v / cell)).join(",")}:${area}`;
          boxes.set(object, { box: { min: b.min, max: b.max, area }, key });
        }
        return;
      }
      if (data.NavAgent) return;
      if (data.NavLink) {
        const l = data.NavLink as NavLinkData;
        object.getWorldPosition(world);
        const start = this.toRecast(xyz(world));
        let end: Vec3 | null = this.toRecast(l.point);
        if (l.to) {
          const target = find(scene, this.game.camera, l.to);
          if (target instanceof THREE.Object3D) end = this.toRecast(xyz(target.getWorldPosition(new THREE.Vector3())));
          else {
            this.problem(`${addressOf(object, scene)}'s NavLink: nothing is at ${l.to}`);
            end = null;
          }
        }
        const area = areaId(this.config, l.area) ?? 0;
        if (end) {
          const link: Link = { start, end, radius: l.radius > 0 ? l.radius : radius, bothWays: l.bothWays, area };
          links.set(object, { link, key: `${start.map((v) => Math.round(v / cell)).join(",")}>${end.map((v) => Math.round(v / cell)).join(",")}:${link.radius}:${link.bothWays}:${area}` });
        }
      }
      const surface = under || Boolean(data.NavSurface);
      // Colliders (z3d's physics) are walked on and in the way as in Z3D: not sensors, and not
      // the colliders of bodies that move, unless they're marked NavSurface.
      const moves = moving || data.RigidBody === "Dynamic" || data.RigidBody === "Kinematic";
      if (data.Collider !== undefined && !this.config.twoD) {
        if (surfaces && !((data.Sensor !== undefined && !surface) || (!surface && moves))) shaped.push(object);
      } else if (surface && surfaces && (object as THREE.Mesh).isMesh) marked.push(object);
      for (const child of object.children) visit(child, surface, moves);
    };
    for (const child of scene.children) visit(child, false, false);

    // Changes: the tiles under what changed (before and after) are built again.
    for (const [object, entry] of boxes) {
      const old = this.boxes.get(object);
      if (!old || old.key !== entry.key) {
        if (old) this.markDirty(old.box.min, old.box.max, radius);
        this.markDirty(entry.box.min, entry.box.max, radius);
      }
    }
    for (const [object, old] of this.boxes) if (!boxes.has(object)) this.markDirty(old.box.min, old.box.max, radius);
    this.boxes = boxes;
    for (const [object, entry] of links) {
      const old = this.links.get(object);
      if (!old || old.key !== entry.key) {
        if (old) this.markDirty(old.link.start, old.link.start, old.link.radius);
        this.markDirty(entry.link.start, entry.link.start, entry.link.radius);
      }
    }
    for (const [object, old] of this.links) if (!links.has(object)) this.markDirty(old.link.start, old.link.start, old.link.radius);
    this.links = links;

    if (surfaces) {
      const seen = new Set<THREE.Object3D>();
      for (const object of marked) {
        seen.add(object);
        const mesh = object as THREE.Mesh;
        const old = this.surfaces.get(object);
        if (old && old.key === meshKey(mesh)) continue;
        const soup = meshSoup(mesh, this.config.twoD);
        if (old) this.markDirty(old.min, old.max, 0);
        if (soup) {
          this.surfaces.set(object, soup);
          this.markDirty(soup.min, soup.max, 0);
        } else {
          this.surfaces.delete(object);
        }
      }
      for (const object of shaped) {
        seen.add(object);
        const old = this.surfaces.get(object);
        if (old && old.key === colliderKey(object)) continue;
        const soup = colliderSoup(object);
        if (old) this.markDirty(old.min, old.max, 0);
        if (soup) {
          this.surfaces.set(object, soup);
          this.markDirty(soup.min, soup.max, 0);
        } else {
          this.surfaces.delete(object);
        }
      }
      for (const [object, old] of this.surfaces) {
        if (!seen.has(object)) {
          this.surfaces.delete(object);
          this.markDirty(old.min, old.max, 0);
        }
      }
      this.fitBounds();
    }
  }

  private problem(text: string): void {
    if (!this.problems.includes(text)) this.problems.push(text);
  }

  /** The meshes' bounds: the settings', or around what's there; new bounds make the meshes anew. */
  private fitBounds(): void {
    const c = this.config;
    let wanted: [Vec3, Vec3] | null = null;
    if (c.bounds) {
      const [a, b] = c.bounds;
      wanted = c.twoD ? [[a[0], -1, a[1]], [b[0], WALL_2D - 1, b[1]]] : [a, b];
    } else {
      const lo: Vec3 = [Infinity, Infinity, Infinity];
      const hi: Vec3 = [-Infinity, -Infinity, -Infinity];
      const soups = [...this.surfaces.values(), ...this.terrain];
      if (c.twoD) for (const { box } of this.boxes.values()) soups.push({ key: "", tris: new Float32Array(0), min: box.min, max: box.max });
      for (const s of soups) {
        for (let a = 0; a < 3; a++) {
          lo[a] = Math.min(lo[a], s.min[a]);
          hi[a] = Math.max(hi[a], s.max[a]);
        }
      }
      if (lo[0] === Infinity) return;
      if (c.twoD) {
        const margin = Math.max(...c.kinds.map((k) => k.radius)) * 6;
        wanted = [[lo[0] - margin, -1, lo[2] - margin], [hi[0] + margin, WALL_2D - 1, hi[2] + margin]];
      } else {
        wanted = [[lo[0] - 0.5, lo[1] - 0.5, lo[2] - 0.5], [hi[0] + 0.5, hi[1] + 0.5, hi[2] + 0.5]];
      }
    }
    const l = this.layout;
    const outside = !l || wanted[0].some((v, a) => v < l.origin[a] - 0.01) || wanted[1][0] > l.origin[0] + l.tilesX * l.width + 0.01 || wanted[1][2] > l.origin[2] + l.tilesZ * l.width + 0.01 || wanted[1][1] > l.top + 0.01;
    if (outside) this.reset(wanted);
  }

  /** Makes the meshes anew for new bounds: every tile waits to be built. */
  private reset(bounds: [Vec3, Vec3]): void {
    const c = this.config;
    const width = c.tile * c.cell;
    const tilesX = Math.max(1, Math.ceil((bounds[1][0] - bounds[0][0]) / width));
    const tilesZ = Math.max(1, Math.ceil((bounds[1][2] - bounds[0][2]) / width));
    const maxRadius = Math.max(...c.kinds.map((k) => k.radius));
    this.layout = { id: (this.layout?.id ?? 0) + 1, origin: bounds[0], top: bounds[1][1], width, tilesX, tilesZ, border: (Math.ceil(maxRadius / c.cell) + 3) * c.cell };
    this.floor = c.twoD ? floor2D(bounds[0], [bounds[1][0], 0, bounds[1][2]]) : null;
    for (const state of this.kinds) {
      if (!state) continue;
      state.crowd.destroy();
      state.query.destroy();
      state.mesh.destroy();
    }
    this.kinds = [];
    // Max tiles and polygons share 22 bits of a polygon's id.
    const count = tilesX * tilesZ;
    const tileBits = Math.min(Math.ceil(Math.log2(Math.max(count, 1))), 14);
    const polyBits = 22 - tileBits;
    c.kinds.forEach((kind, k) => {
      const mesh = new NavMesh();
      const params = NavMeshParams.create({ orig: vec(bounds[0]), tileWidth: width, tileHeight: width, maxTiles: 1 << tileBits, maxPolys: 1 << polyBits });
      if (!mesh.initTiled(params)) {
        this.problem(`couldn't make a navmesh for ${count} tiles (make \`tile\` bigger or \`bounds\` smaller)`);
        mesh.destroy();
        this.kinds.push(null);
        return;
      }
      const query = new NavMeshQuery(mesh, { maxNodes: 2048 });
      const crowd = new Crowd(mesh, { maxAgents: 512, maxAgentRadius: kind.radius * 1.5 });
      const filter = new QueryFilter();
      const { costs, include } = filterFor(c, k);
      for (const f of [filter, crowd.getFilter(0), query.defaultFilter, crowd.navMeshQuery.defaultFilter]) {
        costs.forEach((cost, i) => f.setAreaCost(i, cost));
        f.includeFlags = include;
      }
      const half = this.extents(k);
      query.defaultQueryHalfExtents = half;
      crowd.navMeshQuery.defaultQueryHalfExtents = half;
      this.kinds.push({ mesh, query, crowd, filter, tiles: new Map() });
    });
    this.dirty.clear();
    for (let i = 0; i < count; i++) this.dirty.add(i);
    this.built = false;
    this.epoch++;
    this.generation++;
  }

  /** Builds waiting tiles for `budget` milliseconds (at least one), at most `count`. Agents' tiles first. */
  private buildTiles(budget: number, count = Infinity): void {
    const l = this.layout;
    if (!l) return;
    if (this.dirty.size === 0) {
      this.built = true;
      return;
    }
    const started = performance.now();
    const order = [...this.dirty];
    const first = new Set<number>();
    for (const object of this.runs.keys()) {
      object.getWorldPosition(world);
      const p = this.toRecast(xyz(world));
      for (const t of tilesUnder(l, p, p, l.width)) first.add(t);
    }
    order.sort((a, b) => Number(first.has(b)) - Number(first.has(a)) || a - b);
    const soups = [...this.surfaces.values(), ...this.terrain, ...(this.floor ? [this.floor] : [])];
    const c = this.config;
    let done = 0;
    for (const t of order) {
      if (done >= count) break;
      done++;
      this.dirty.delete(t);
      const x = t % l.tilesX;
      const z = Math.floor(t / l.tilesX);
      const min: Vec3 = [l.origin[0] + x * l.width, l.origin[1], l.origin[2] + z * l.width];
      const max: Vec3 = [min[0] + l.width, l.top, min[2] + l.width];
      const { verts, tris } = gather(soups, l, t);
      const boxes = [...this.boxes.values()].map((b) => b.box).filter((b) => b.max[0] >= min[0] - l.border && b.min[0] <= max[0] + l.border && b.max[2] >= min[2] - l.border && b.min[2] <= max[2] + l.border);
      const links = [...this.links.values()].map((e) => e.link);
      c.kinds.forEach((kind, k) => {
        const state = this.kinds[k];
        if (!state) return;
        try {
          const polys = buildTile(state.mesh, { x, y: z, min, max, cell: c.cell, cellHeight: c.cellHeight, cells: c.tile, kind }, verts, tris, boxes, links);
          if (polys > 0) state.tiles.set(t, polys);
          else state.tiles.delete(t);
        } catch (error) {
          this.problem(`tile ${x}, ${z} (${kind.name}): ${(error as Error).message}`);
        }
      });
      this.generation++;
      if (performance.now() - started >= budget) break;
    }
    this.built = this.dirty.size === 0;
  }

  // --- Agents ---------------------------------------------------------------------------

  private crowdParams(agent: NavAgent, k: number) {
    const kind = this.config.kinds[k];
    return {
      radius: kind.radius,
      height: kind.height,
      maxSpeed: agent.speed,
      maxAcceleration: agent.acceleration,
      collisionQueryRange: kind.radius * 12,
      pathOptimizationRange: kind.radius * 30,
      separationWeight: 1,
      updateFlags: ANTICIPATE_TURNS | OPTIMIZE_VIS | OPTIMIZE_TOPO | (agent.avoid ? OBSTACLE_AVOIDANCE | SEPARATION : 0),
      obstacleAvoidanceType: 3,
      queryFilterType: 0,
    };
  }

  private remove(object: THREE.Object3D): void {
    const run = this.runs.get(object);
    if (!run) return;
    if (run.epoch === this.epoch) this.kinds[run.kind]?.crowd.removeAgent(run.agent);
    this.runs.delete(object);
  }

  /** Where `object`'s feet are, in Recast's space. */
  private feet(object: THREE.Object3D, agent: NavAgent): Vec3 {
    object.getWorldPosition(world);
    const p = this.toRecast(xyz(world));
    if (!this.config.twoD) p[1] -= agent.offset;
    return p;
  }

  private resolve(run: AgentRun, name: string): THREE.Object3D | null {
    if (run.follow && run.follow.name === name && run.follow.object.parent) return run.follow.object;
    const found = find(this.game.scene, this.game.camera, name);
    run.follow = found instanceof THREE.Object3D ? { name, object: found } : null;
    return run.follow?.object ?? null;
  }

  /** Agents in, the crowds step, movement out (on the game's fixed step, so it's the same every run). */
  private steer(dt: number): void {
    const agents: [THREE.Object3D, NavAgent, NavAgentStatus][] = [];
    this.game.scene.traverse((object) => {
      const agent = object.userData.NavAgent as NavAgent | undefined;
      if (!agent) return;
      const status = (object.userData.NavAgentStatus ??= { state: "Waiting", velocity: [0, 0, 0], target: null, distance: 0, path: [], partial: false }) as NavAgentStatus;
      agents.push([object, agent, status]);
    });
    const present = new Set(agents.map(([o]) => o));
    for (const object of [...this.runs.keys()]) if (!present.has(object)) this.remove(object);
    const twoD = this.config.twoD;

    // Agents join their kind's crowd once there's a mesh to stand on.
    for (const [object, agent, status] of agents) {
      const k = kindIndex(this.config, agent.kind);
      const old = this.runs.get(object);
      if (old && (old.epoch !== this.epoch || old.kind !== k)) this.remove(object);
      if (this.runs.has(object)) continue;
      const state = k === undefined ? null : this.kinds[k];
      if (k === undefined || !state) {
        status.state = "Waiting";
        continue;
      }
      const near = state.query.findNearestPoly(vec(this.feet(object, agent)), { filter: state.filter, halfExtents: this.extents(k, 2) });
      if (!near.success || !near.nearestRef) {
        status.state = "Waiting";
        continue;
      }
      const crowdAgent = state.crowd.addAgent(near.nearestPoint, this.crowdParams(agent, k));
      if (!crowdAgent) continue;
      this.runs.set(object, { kind: k, agent: crowdAgent, epoch: this.epoch, params: JSON.stringify([agent.speed, agent.acceleration, agent.avoid]), asked: null, arrived: false, partial: false, progress: { at: xyz(near.nearestPoint), seconds: 0 }, written: null, follow: null });
      status.state = "Idle";
    }

    // Targets and settings in.
    for (const [object, agent, status] of agents) {
      const run = this.runs.get(object);
      if (!run) continue;
      const state = this.kinds[run.kind]!;
      let target: Vec3 | null = null;
      if (typeof agent.target === "string") {
        const followed = this.resolve(run, agent.target);
        target = followed ? xyz(followed.getWorldPosition(new THREE.Vector3())) : null;
      } else if (Array.isArray(agent.target)) {
        target = [agent.target[0], agent.target[1] ?? 0, agent.target[2] ?? 0];
      }
      const params = JSON.stringify([agent.speed, agent.acceleration, agent.avoid]);
      if (run.params !== params) {
        run.agent.updateParameters(this.crowdParams(agent, run.kind));
        run.params = params;
      }
      // Moved by the game: it goes on from there.
      if (agent.mode === "transform" && run.written && run.written.distanceTo(object.position) > 1e-3) {
        run.agent.teleport(vec(this.feet(object, agent)));
        run.progress = { at: this.feet(object, agent), seconds: 0 };
        run.written = null;
      }
      const radius = this.config.kinds[run.kind].radius;
      let goal: Vec3 | null = null;
      if (target) {
        const r = state.query.findNearestPoly(vec(this.toRecast(target)), { filter: state.filter, halfExtents: this.extents(run.kind, 4) });
        if (r.success && r.nearestRef) goal = xyz(r.nearestPoint);
      }
      if (!target || !goal) {
        if (run.asked) {
          run.agent.resetMoveTarget();
          run.asked = null;
        }
        status.state = target ? "Unreachable" : "Idle";
        status.target = null;
        continue;
      }
      const far = !run.asked || distance(run.asked, goal) > radius * 0.5;
      if (far) {
        run.arrived = false;
        if (run.agent.requestMoveTarget(vec(goal))) {
          run.asked = goal;
          const from = this.fromRecast(xyz(run.agent.position()), object.position.z);
          run.partial = this.path(from, this.fromRecast(goal, object.position.z), agent.kind)?.complete === false;
          status.state = "Moving";
        } else {
          status.state = "Unreachable";
        }
      }
      status.target = this.fromRecast(goal, object.position.z);
    }

    // The crowds step.
    if (dt > 0) for (const state of this.kinds) state?.crowd.update(dt);

    // Movement out.
    for (const [object, agent, status] of agents) {
      const run = this.runs.get(object);
      if (!run) continue;
      const a = run.agent;
      const pos = xyz(a.position());
      const vel = xyz(a.velocity());
      const z = object.position.z;
      const speed = Math.hypot(vel[0], vel[1], vel[2]);
      status.velocity = this.fromRecast(vel, 0);
      status.path = a.corners().slice(0, 4).map((p) => this.fromRecast(xyz(p), z));
      status.partial = run.partial;
      if (run.asked) {
        const flat = Math.hypot(pos[0] - run.asked[0], pos[2] - run.asked[2]);
        status.distance = flat;
        const radius = this.config.kinds[run.kind].radius;
        // There, or as near as it gets with others about: stopped within its own size.
        const there = flat <= Math.max(agent.stopDistance, 0.01) || (flat <= agent.stopDistance + radius && speed < 0.05);
        if (there && !run.arrived) {
          a.resetMoveTarget();
          run.arrived = true;
          status.state = "Arrived";
          for (const listener of this.arrived) listener(object);
        } else if (a.raw.get_targetState() === Detour.DT_CROWDAGENT_TARGET_FAILED) {
          status.state = "Unreachable";
        } else if (run.partial && status.path.length <= 1 && speed < 0.05 && !run.arrived) {
          status.state = "Unreachable";
        } else if (run.arrived) {
          status.state = "Arrived";
        } else if (distance(pos, run.progress.at) > radius * 0.25 || speed < 0.1) {
          // Getting nowhere while trying to move: stuck.
          run.progress = { at: pos, seconds: 0 };
          if (status.state === "Stuck") status.state = "Moving";
        } else {
          run.progress.seconds += dt;
          if (run.progress.seconds > 1) status.state = "Stuck";
        }
      } else {
        status.distance = 0;
      }
      if (agent.mode === "transform") {
        const p = this.fromRecast(pos, z);
        world.set(p[0], twoD ? p[1] : p[1] + agent.offset, p[2]);
        if (object.parent && object.parent !== this.game.scene) object.parent.worldToLocal(world);
        object.position.copy(world);
        run.written = object.position.clone();
        if (agent.turn && !twoD && Math.hypot(vel[0], vel[2]) > 0.05) {
          const facing = new THREE.Quaternion().setFromAxisAngle(new THREE.Vector3(0, 1, 0), Math.atan2(vel[0], vel[2]));
          object.quaternion.slerp(facing, Math.min(dt * 10, 1));
        }
      }
    }
  }

  // --- z3d's commands -------------------------------------------------------------------

  /** Tiles and polygons per kind (for `z3d nav`). */
  stats(): { name: string; tiles: number; polygons: number }[] {
    return this.config.kinds.map((k, i) => {
      const s = this.kinds[i];
      return { name: k.name, tiles: s ? s.tiles.size : 0, polygons: s ? [...s.tiles.values()].reduce((a, b) => a + b, 0) : 0 };
    });
  }

  /** The navmesh's triangles for drawing: per kind, positions and indices (Recast's space). */
  triangles(kind = 0): [number[], number[]] | null {
    const s = this.kinds[kind];
    return s ? getNavMeshPositionsAndIndices(s.mesh) : null;
  }

  /** Each agent's place and path's next corners (for drawing). */
  paths(): Vec3[][] {
    const out: Vec3[][] = [];
    for (const [object, run] of this.runs) {
      const status = object.userData.NavAgentStatus as NavAgentStatus | undefined;
      if (!status || !run.asked) continue;
      out.push([this.fromRecast(xyz(run.agent.position()), object.position.z), ...status.path]);
    }
    return out;
  }

  /** The links, as their two ends (the game's space). */
  linkEnds(): [Vec3, Vec3][] {
    return [...this.links.values()].map(({ link }) => [this.fromRecast(link.start), this.fromRecast(link.end)]);
  }

  /** `z3d nav`: the settings, meshes, problems and agents. */
  describe(only?: string): Record<string, unknown> {
    const c = this.config;
    let onlyObject: THREE.Object3D | undefined;
    if (only !== undefined) {
      const found = find(this.game.scene, this.game.camera, only);
      if (!(found instanceof THREE.Object3D)) throw new Error(`nothing is at ${only}`);
      onlyObject = found;
    }
    const l = this.layout;
    const stats = this.stats();
    const agents: Record<string, unknown>[] = [];
    this.game.scene.traverse((object) => {
      const agent = object.userData.NavAgent as NavAgent | undefined;
      if (!agent || (onlyObject && object !== onlyObject)) return;
      const status = object.userData.NavAgentStatus as NavAgentStatus;
      agents.push({
        address: addressOf(object, this.game.scene),
        kind: agent.kind || "default",
        state: status.state,
        at: round3(xyz(object.getWorldPosition(new THREE.Vector3()))),
        target: status.target ? round3(status.target) : null,
        asked: Array.isArray(agent.target) ? round3([agent.target[0], agent.target[1] ?? 0, agent.target[2] ?? 0]) : agent.target,
        distance: round(status.distance),
        speed: round(Math.hypot(...status.velocity)),
        path: status.path.map(round3),
        partial: status.partial,
        mode: agent.mode === "transform" ? "Transform" : "Report",
      });
    });
    if (onlyObject && agents.length === 0) throw new Error(`${only} has no NavAgent`);
    return {
      dimensions: c.twoD ? 2 : 3,
      cell: round(c.cell, 1000),
      tile: c.tile,
      areas: c.areas.map(([name, cost]) => ({ name, cost })),
      built: this.built,
      building: this.dirty.size,
      bounds: l ? [round3(this.fromRecast(l.origin)), round3(this.fromRecast([l.origin[0] + l.tilesX * l.width, l.top, l.origin[2] + l.tilesZ * l.width]))] : null,
      kinds: c.kinds.map((k, i) => ({ name: k.name, radius: k.radius, height: k.height, climb: k.climb, slope: k.slope, avoid: k.avoid, tiles: stats[i].tiles, polygons: stats[i].polygons })),
      problems: this.problems,
      shown: this.shown,
      agents,
    };
  }

  /** A place: an object's address (where it is) or [x, y, z] ([x, y] in 2D). */
  private place(value: unknown): Vec3 {
    if (typeof value === "string") {
      const found = find(this.game.scene, this.game.camera, value);
      if (!(found instanceof THREE.Object3D)) throw new Error(`nothing is at ${value}`);
      return xyz(found.getWorldPosition(new THREE.Vector3()));
    }
    if (Array.isArray(value) && (value.length === 2 || value.length === 3) && value.every((v) => typeof v === "number")) {
      return [value[0], value[1], value[2] ?? 0];
    }
    throw new Error("a place is an object's address or [x, y, z]");
  }

  /** `z3d nav draw`, `z3d nav go`, `z3d nav path` (and playtests' nav steps). */
  command(params: Record<string, unknown>): Record<string, unknown> {
    if (typeof params.show === "boolean") {
      this.show(params.show);
      return this.describe();
    }
    if (params.path && typeof params.path === "object") {
      const p = params.path as Record<string, unknown>;
      const from = this.place(p.from);
      const to = this.place(p.to);
      const path = this.path(from, to, typeof p.kind === "string" ? p.kind : "");
      return path
        ? { from: round3(from), to: round3(to), found: true, complete: path.complete, length: round(path.length), points: path.points.map(round3) }
        : { from: round3(from), to: round3(to), found: false, complete: false };
    }
    if (typeof params.entity !== "string") throw new Error("give `show`, `path`, or an agent's `entity` with `to`");
    const found = find(this.game.scene, this.game.camera, params.entity);
    if (!(found instanceof THREE.Object3D)) throw new Error(`nothing is at ${params.entity}`);
    const agent = found.userData.NavAgent as NavAgent | undefined;
    if (!agent) throw new Error(`${params.entity} has no NavAgent`);
    const to = params.to;
    agent.target = to === null || to === undefined ? null : typeof to === "string" ? to : this.place(to);
    return this.describe(params.entity);
  }
}
