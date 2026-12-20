// z3d's runtime for three.js games: physics. Jolt Physics (JoltPhysics.js, Jolt's own
// WebAssembly build), behind the same components, settings and z3d commands as Z3D's
// physics: bodies, colliders, sensors, layers, joints, characters, rays and collisions. A
// game that doesn't import this file doesn't download Jolt.
//
//   import { Physics, rigidBody, collider, character, linearVelocity } from "./z3d/physics";
//   const physics = await Physics.create(game);             // z3d.toml's [physics]
//   rigidBody(ball, "Dynamic");
//   collider(ball, { Sphere: { radius: 0.5 } }, { restitution: 0.6 });
//   collider(floor, { Cuboid: { half_size: [10, 0.5, 10] } });   // no body: stays where it is
//   physics.onCollisionStarted((hit) => { ... });
//   physics.castRay(from, [0, -1, 0], 10)?.object;
//
// Components (in `userData`, so `z3d query`, `z3d describe` and playtests see them; see
// components.ts): `RigidBody`, `Collider`, `LinearVelocity`, `AngularVelocity`, `Mass`,
// `Density`, `Friction`, `Restitution`, `GravityScale`, `LinearDamping`, `AngularDamping`,
// `LockedAxes`, `Ccd`, `Sensor`, `CollisionLayers`, `ConstantForce`, `ConstantTorque`,
// `Joint` with `JointState`, `CharacterController` with `CharacterState`.
//
// Physics steps a fixed number of times a second (`steps_per_second`) on the game's clock.
// Each step: bodies whose components changed are made again, objects the game moved are
// teleported, velocities it set are passed on, characters move, Jolt steps, and bodies'
// places and velocities come back.

import * as THREE from "three/webgpu";
import type Jolt from "jolt-physics/wasm";
import settingsText from "../../../z3d.toml?raw";
import type { Game } from "../game";
import { parseToml, type Table } from "../terrain/toml";
import { addressOf, find } from "../world";
import {
  characterState,
  colliderFields,
  colliderKind,
  jointState,
  linearVelocity,
  angularVelocity,
  vec3,
  type CharacterController,
  type Collider,
  type Heightfield,
  type Joint,
  type Vec3Like,
  type XYZ,
} from "./components";
import { heightfieldProblem, meshArrays } from "./geometry";
import { DYNAMIC, JoltWorld, KINEMATIC, MAX_BODIES, MAX_LAYER_PAIRS, NO_BODY, STATIC, loadJolt, type CharacterResult, type JoltModule, type MadeCharacter, type MadeJoint, type Motion, type QueryFilter } from "./jolt";

export * from "./components";
export { JoltWorld, loadJolt, LAYER_BODY, LAYER_CHARACTER, LAYER_CLOTH, LAYER_CLOTH_COLLIDER, type JoltModule, type LayerKind } from "./jolt";

/** `[physics]` in z3d.toml. */
export interface PhysicsSettings {
  /** Length units per second squared. Default: 9.81 m/s² down (−Y). */
  gravity: [number, number, number];
  /** Physics steps a second. Default 60. */
  steps_per_second: number;
  /** How many of the game's length units make a metre. Default 1. */
  length_unit: number;
}

export interface PhysicsOptions {
  /** `[physics]`'s settings, in place of z3d.toml's. */
  settings?: Table;
}

/** Which colliders a ray, shape cast or overlap test can find. */
export interface PhysicsFilter {
  /** Only colliders that are members of these layers (bits). Default: every layer. */
  layers?: number;
  /** Colliders (or bodies, meaning all their colliders) to leave out, such as the one casting. */
  exclude?: readonly THREE.Object3D[];
  /** Whether sensors count. Default: no. */
  includeSensors?: boolean;
}

/** Where a ray or a moving shape hit. */
export interface RayHit {
  /** The collider's object. */
  object: THREE.Object3D;
  /** Its body's object (the collider's own when it has no body). */
  body: THREE.Object3D;
  distance: number;
  point: THREE.Vector3;
  normal: THREE.Vector3;
}

export type ShapeHit = RayHit;

/** Two colliders started or stopped touching (or overlapping, for a sensor). */
export interface Collision {
  /** The colliders' objects. */
  a: THREE.Object3D;
  b: THREE.Object3D;
  /** Their bodies' objects (the collider's own when it has no body). */
  bodyA: THREE.Object3D;
  bodyB: THREE.Object3D;
}

/** The other collider of a collision, when `object` is one of the two (a collider or its body). */
export function other(collision: Collision, object: THREE.Object3D): THREE.Object3D | null {
  if (object === collision.a || object === collision.bodyA) return collision.b;
  if (object === collision.b || object === collision.bodyB) return collision.a;
  return null;
}

type Triple = [number, number, number];
type Quad = [number, number, number, number];

interface Entry {
  owner: THREE.Object3D;
  id: number;
  /** The colliders its body is made of; a contact's or hit's `sub` is the index. */
  colliders: THREE.Object3D[];
  /** The colliders found under it this step. */
  found: THREE.Object3D[];
  motion: Motion;
  character: MadeCharacter | null;
  /** What its body was last made from. */
  madeA: number;
  madeB: number;
  made: boolean;
  /** The place z3d last wrote (position, rotation): a different one means the game moved it. */
  written: Float32Array;
  /** The velocities z3d last wrote (linear, angular): different ones mean the game set them. */
  velocity: Float32Array;
  wasActive: boolean;
  seen: number;
  forced: number;
}

interface Frames {
  /** The other body's object; null for the world. */
  body1: THREE.Object3D | null;
  body2: THREE.Object3D;
  p1: THREE.Vector3;
  r1: THREE.Quaternion;
  p2: THREE.Vector3;
  r2: THREE.Quaternion;
  restLength: number;
}

interface JointRecord {
  object: THREE.Object3D;
  seen: number;
  fromA: number;
  fromB: number;
  frames: Frames | null;
  version: number;
  madeA: number;
  madeB: number;
  made: MadeJoint | null;
  waiting: boolean;
}

interface Impulse {
  body: THREE.Object3D;
  linear: Triple;
  angular: Triple;
  at: Triple | null;
}

const KINDS: Record<string, Motion> = { Dynamic: DYNAMIC, Static: STATIC, Kinematic: KINEMATIC };
const JOINT_KINDS: Record<string, 0 | 1 | 2 | 3 | 4> = { Fixed: 0, Hinge: 1, Slider: 2, Ball: 3, Distance: 4 };
const TWO_D = ["Circle", "Rectangle", "Capsule2d", "ConvexPolygon", "Polyline"];
const FLT_MAX = 3.4028234663852886e38;
const SETTINGS = ["engine", "dimensions", "gravity", "steps_per_second", "length_unit", "gpu"];

// A running hash of numbers: what a body was made from, so a change is noticed.
const f64 = new Float64Array(1);
const u32 = new Uint32Array(f64.buffer);
let hashA = 0;
let hashB = 0;
function mix(value: number): void {
  f64[0] = value;
  hashA = (Math.imul(hashA ^ u32[0], 0x01000193) + u32[1]) | 0;
  hashB = Math.imul(hashB ^ u32[1], 0x5bd1e995) ^ (hashA >>> 15);
}

const references = new WeakMap<object, number>();
let nextReference = 1;
function reference(value: unknown): number {
  if (value === null || typeof value !== "object") return 0;
  let id = references.get(value);
  if (id === undefined) {
    id = nextReference++;
    references.set(value, id);
  }
  return id;
}

function scalar(value: unknown, fallback: number): number {
  if (typeof value === "number") return value;
  if (value !== null && typeof value === "object") {
    const n = (value as Record<number, unknown>)[0];
    if (typeof n === "number") return n;
  }
  return fallback;
}

function triple(value: unknown, out: Triple, fx = 0, fy = 0, fz = 0): Triple {
  if (Array.isArray(value)) {
    out[0] = Number(value[0] ?? fx);
    out[1] = Number(value[1] ?? fy);
    out[2] = Number(value[2] ?? fz);
  } else if (value !== null && typeof value === "object") {
    const v = value as Partial<XYZ>;
    out[0] = Number(v.x ?? fx);
    out[1] = Number(v.y ?? fy);
    out[2] = Number(v.z ?? fz);
  } else {
    out[0] = fx;
    out[1] = fy;
    out[2] = fz;
  }
  return out;
}

function readSettings(table: Table | undefined): PhysicsSettings {
  const t = table ?? {};
  for (const key of Object.keys(t)) {
    if (!SETTINGS.includes(key)) throw new Error(`z3d.toml: [physics] has no \`${key}\` (it has ${SETTINGS.join(", ")})`);
  }
  if (t.engine !== undefined && t.engine !== "jolt") {
    throw new Error(`z3d.toml: [physics] engine = ${JSON.stringify(t.engine)}, but a three.js game's physics is Jolt: leave \`engine\` out, or write "jolt"`);
  }
  if (t.dimensions !== undefined && t.dimensions !== 3) {
    throw new Error(`z3d.toml: [physics] dimensions = ${JSON.stringify(t.dimensions)}, but Jolt is 3D only: leave \`dimensions\` out, or write 3`);
  }
  if (t.gpu !== undefined && t.gpu !== "off") {
    throw new Error(`z3d.toml: [physics] gpu = ${JSON.stringify(t.gpu)}, but Jolt runs on the CPU: leave \`gpu\` out`);
  }
  const steps = t.steps_per_second === undefined ? 60 : Number(t.steps_per_second);
  if (!Number.isInteger(steps) || steps < 1) throw new Error(`z3d.toml: [physics] steps_per_second must be a whole number, 1 or more; it's ${JSON.stringify(t.steps_per_second)}`);
  const unit = t.length_unit === undefined ? 1 : Number(t.length_unit);
  if (!(Number.isFinite(unit) && unit > 0)) throw new Error(`z3d.toml: [physics] length_unit must be more than 0; it's ${JSON.stringify(t.length_unit)}`);
  let gravity: [number, number, number] = [0, -9.81 * unit, 0];
  if (t.gravity !== undefined) {
    const g = t.gravity as unknown;
    if (!Array.isArray(g) || g.length !== 3 || !g.every((n) => typeof n === "number" && Number.isFinite(n))) {
      throw new Error(`z3d.toml: [physics] gravity must be [x, y, z]; it's ${JSON.stringify(t.gravity)}`);
    }
    gravity = [g[0], g[1], g[2]];
  }
  return { gravity, steps_per_second: steps, length_unit: unit };
}

const position = new THREE.Vector3();
const rotation = new THREE.Quaternion();
const scale = new THREE.Vector3();
const inverse = new THREE.Matrix4();
const v1 = new THREE.Vector3();
const v2 = new THREE.Vector3();
const v3 = new THREE.Vector3();
const q1 = new THREE.Quaternion();
const q2 = new THREE.Quaternion();
const UNIT_X = new THREE.Vector3(1, 0, 0);
const UNIT_Y = new THREE.Vector3(0, 1, 0);

/** Where an object is in the world, from the transforms up its hierarchy: into `position`, `rotation` and `scale`. */
function global(object: THREE.Object3D): void {
  object.updateWorldMatrix(true, false);
  object.matrixWorld.decompose(position, rotation, scale);
}

/** A game's physics. Make one with `await Physics.create(game)`. */
export class Physics {
  /** Jolt's module: its classes (`Jolt.Vec3`, `Jolt.SoftBodyCreationSettings`...), for code that works on Jolt directly. */
  readonly Jolt: JoltModule;
  /** z3d's Jolt world (`world.jolt` is Jolt's `JoltInterface`). */
  readonly world: JoltWorld;
  /** Jolt's `PhysicsSystem`. */
  readonly system: Jolt.PhysicsSystem;
  /** Jolt's `BodyInterface`. */
  readonly bodyInterface: Jolt.BodyInterface;
  readonly settings: PhysicsSettings;
  /** Seconds a step. */
  readonly dt: number;
  /** Gravity now, in length units per second squared. Change it in place; `resetGravity()` puts z3d.toml's back. */
  readonly gravity = new THREE.Vector3();
  /** Steps taken since physics started. */
  steps = 0;

  private readonly entries = new Map<THREE.Object3D, Entry>();
  private order: Entry[] = [];
  private readonly byId = new Map<number, Entry>();
  private readonly ownerOf = new Map<THREE.Object3D, THREE.Object3D>();
  /** Colliders touching now, each pair once, with how many of Jolt's contacts make it up. */
  private readonly touchingPairs = new Map<string, { a: THREE.Object3D; b: THREE.Object3D; count: number }>();
  private readonly joints = new Map<THREE.Object3D, JointRecord>();
  private jointOrder: JointRecord[] = [];
  private readonly reported = new Set<string>();
  private impulses: Impulse[] = [];
  private readonly setGravity: Triple = [NaN, NaN, NaN];
  private stamp = 0;
  private carried = 0;
  private rootIsPlain = true;

  private readonly before: ((dt: number) => void)[] = [];
  private readonly beforeJolt: ((dt: number) => void)[] = [];
  private readonly after: ((dt: number) => void)[] = [];
  private readonly started: ((collision: Collision) => void)[] = [];
  private readonly ended: ((collision: Collision) => void)[] = [];

  private readonly state = new Float64Array(13);
  private readonly characterResult: CharacterResult = { position: [0, 0, 0], groundNormal: [0, 0, 0], groundBody: NO_BODY, groundState: 3 };

  private constructor(
    readonly game: Game,
    jolt: JoltModule,
    settings: PhysicsSettings,
  ) {
    this.Jolt = jolt;
    this.world = new JoltWorld(jolt);
    this.system = this.world.system;
    this.bodyInterface = this.world.bodies;
    this.settings = settings;
    this.dt = 1 / settings.steps_per_second;
    this.gravity.set(settings.gravity[0], settings.gravity[1], settings.gravity[2]);
  }

  /** Loads Jolt (its WebAssembly) and starts physics for `game`. Its steps run where this is called in the order of the game's systems. */
  static async create(game: Game, options: PhysicsOptions = {}): Promise<Physics> {
    const table = options.settings ?? (parseToml(settingsText).physics as Table | undefined);
    const settings = readSettings(table);
    const physics = new Physics(game, await loadJolt(), settings);
    game.each((time) => physics.update(time.delta));
    if (import.meta.env.DEV) (await import("./agent")).install(physics, game);
    return physics;
  }

  // --- Hooks and events -----------------------------------------------------------------

  /** Runs `hook` at the start of every physics step, before the game's changes go to Jolt: the place for code that must run once a step (setting a platform's velocity). */
  beforeStep(hook: (dt: number) => void): void {
    this.before.push(hook);
  }

  /** Runs `hook` right before Jolt's own step, once this step's bodies are made and moved: for code that works on Jolt directly. */
  beforeSolve(hook: (dt: number) => void): void {
    this.beforeJolt.push(hook);
  }

  /** Runs `hook` after every physics step, once bodies' places and velocities are back and collisions are told. */
  afterStep(hook: (dt: number) => void): void {
    this.after.push(hook);
  }

  /** Calls `listener` when two colliders start touching (or overlapping, for a sensor). */
  onCollisionStarted(listener: (collision: Collision) => void): void {
    this.started.push(listener);
  }

  /** Calls `listener` when two colliders stop touching. Also when one of them is removed. */
  onCollisionEnded(listener: (collision: Collision) => void): void {
    this.ended.push(listener);
  }

  // --- Pushes ---------------------------------------------------------------------------

  /** Changes a dynamic body's momentum at once (a kick, a jump), at its centre of mass: newton-seconds. Applied at the next step. */
  applyImpulse(object: THREE.Object3D, impulse: Vec3Like): void {
    this.impulses.push({ body: object, linear: triple(impulse, [0, 0, 0]), angular: [0, 0, 0], at: null });
  }

  /** Changes a dynamic body's momentum at a point in the world, which also turns it. */
  applyImpulseAt(object: THREE.Object3D, impulse: Vec3Like, point: Vec3Like): void {
    this.impulses.push({ body: object, linear: triple(impulse, [0, 0, 0]), angular: [0, 0, 0], at: triple(point, [0, 0, 0]) });
  }

  /** Changes how fast a dynamic body turns, at once. */
  applyAngularImpulse(object: THREE.Object3D, impulse: Vec3Like): void {
    this.impulses.push({ body: object, linear: [0, 0, 0], angular: triple(impulse, [0, 0, 0]), at: null });
  }

  /** A push with every part at once: a change of momentum (at `at` in the world, or the centre of mass) and of turning. */
  push(object: THREE.Object3D, impulse: Vec3Like, angular: Vec3Like, at: Vec3Like | null = null): void {
    this.impulses.push({ body: object, linear: triple(impulse, [0, 0, 0]), angular: triple(angular, [0, 0, 0]), at: at ? triple(at, [0, 0, 0]) : null });
  }

  /** Puts gravity back to z3d.toml's. */
  resetGravity(): void {
    this.gravity.set(this.settings.gravity[0], this.settings.gravity[1], this.settings.gravity[2]);
  }

  /** Makes `object`'s body again at the next step: after changing a long list (a TriMesh's vertices, a heightfield's heights) in place, or its scale or its colliders' places under it. */
  changed(object: THREE.Object3D): void {
    const entry = this.entries.get(object) ?? this.entries.get(this.ownerOf.get(object) ?? object);
    if (entry) entry.forced++;
  }

  // --- Jolt's own objects ---------------------------------------------------------------

  /** The object whose body `object` belongs to: itself or the nearest object above it with a `RigidBody`; a collider without one is its own. */
  bodyObject(object: THREE.Object3D): THREE.Object3D | null {
    if (this.entries.has(object)) return object;
    return this.ownerOf.get(object) ?? null;
  }

  /** Jolt's id of an object's body (its index and sequence number), once made. */
  bodyId(object: THREE.Object3D): number | null {
    const entry = this.entries.get(object) ?? this.entries.get(this.ownerOf.get(object) ?? object);
    return entry && entry.id !== NO_BODY ? entry.id : null;
  }

  /** Jolt's own `Body` of an object, once made (a character's is its inner body). */
  body(object: THREE.Object3D): Jolt.Body | null {
    const id = this.bodyId(object);
    return id === null ? null : (this.world.body(id) ?? null);
  }

  /** The object whose body has this Jolt id. */
  objectOf(bodyId: number): THREE.Object3D | null {
    return this.byId.get(bodyId >>> 0)?.owner ?? null;
  }

  /** Every object with a Jolt body, with its Jolt id. */
  bodyObjects(): [THREE.Object3D, number][] {
    const out: [THREE.Object3D, number][] = [];
    for (const entry of this.entries.values()) if (entry.id !== NO_BODY) out.push([entry.owner, entry.id]);
    return out;
  }

  // --- Stepping -------------------------------------------------------------------------

  /** One tick of the game: as many fixed steps as `seconds` of the game's clock hold. */
  update(seconds: number): void {
    this.carried += seconds;
    while (this.carried >= this.dt - 1e-9) {
      this.carried -= this.dt;
      this.step();
    }
    if (this.carried < 0) this.carried = 0;
  }

  private report(object: THREE.Object3D, problem: string): void {
    const key = `${object.id}:${problem}`;
    if (this.reported.has(key)) return;
    this.reported.add(key);
    console.error(`${addressOf(object, this.game.scene) || object.name || "An object"}: ${problem}.`);
  }

  private entry(owner: THREE.Object3D): Entry {
    let entry = this.entries.get(owner);
    if (!entry) {
      entry = { owner, id: NO_BODY, colliders: [], found: [], motion: STATIC, character: null, madeA: 0, madeB: 0, made: false, written: new Float32Array(7), velocity: new Float32Array(6), wasActive: false, seen: 0, forced: 0 };
      this.entries.set(owner, entry);
    }
    if (entry.seen !== this.stamp) {
      entry.seen = this.stamp;
      entry.found.length = 0;
      this.order.push(entry);
    }
    return entry;
  }

  /** Finds the scene's bodies, colliders and joints, in the scene's order. */
  private gather(): void {
    this.stamp++;
    this.order = [];
    this.jointOrder = [];
    const visit = (object: THREE.Object3D, body: Entry | null) => {
      const data = object.userData;
      if (data.RigidBody !== undefined) {
        body = this.entry(object);
        // A body has its velocities, and a character its state, as in Z3D.
        if (!(data.LinearVelocity instanceof THREE.Vector3)) linearVelocity(object);
        if (!(data.AngularVelocity instanceof THREE.Vector3)) angularVelocity(object);
        if (data.CharacterController !== undefined && data.CharacterState === undefined) characterState(object);
      }
      if (data.Collider !== undefined) (body ?? this.entry(object)).found.push(object);
      if (data.Joint !== undefined) {
        let record = this.joints.get(object);
        if (!record) {
          record = { object, seen: 0, fromA: 0, fromB: 0, frames: null, version: 0, madeA: 0, madeB: 0, made: null, waiting: false };
          this.joints.set(object, record);
          jointState(object);
        }
        record.seen = this.stamp;
        this.jointOrder.push(record);
      }
      const children = object.children;
      for (let i = 0; i < children.length; i++) visit(children[i], body);
    };
    const scene = this.game.scene;
    this.rootIsPlain = scene.position.lengthSq() === 0 && scene.quaternion.x === 0 && scene.quaternion.y === 0 && scene.quaternion.z === 0 && scene.scale.x === 1 && scene.scale.y === 1 && scene.scale.z === 1;
    for (const child of scene.children) visit(child, null);
  }

  private mixShape(object: THREE.Object3D, shape: unknown): void {
    if (typeof shape === "string") {
      mix(shape === "ConvexHullFromMesh" ? 101 : shape === "TriMeshFromMesh" ? 102 : 199);
      const geometry = (object as THREE.Mesh).geometry as THREE.BufferGeometry | undefined;
      const at = geometry?.getAttribute?.("position") as THREE.BufferAttribute | THREE.InterleavedBufferAttribute | undefined;
      if (!geometry || !at) return mix(-1);
      mix(geometry.id);
      mix(at.count);
      mix((at as THREE.InterleavedBufferAttribute).isInterleavedBufferAttribute ? (at as THREE.InterleavedBufferAttribute).data.version : (at as THREE.BufferAttribute).version);
      mix(geometry.index ? geometry.index.version + geometry.index.count * 4096 : -1);
      return;
    }
    if (shape === null || typeof shape !== "object") return mix(198);
    const kind = Object.keys(shape)[0] ?? "";
    const f = ((shape as Record<string, unknown>)[kind] ?? {}) as Record<string, unknown>;
    for (let i = 0; i < kind.length; i++) mix(kind.charCodeAt(i));
    for (const name in f) {
      const value = f[name];
      if (typeof value === "number") mix(value);
      else if (typeof value === "boolean") mix(value ? 1 : 0);
      else if (value !== null && typeof value === "object") {
        const list = value as ArrayLike<number> & Partial<XYZ>;
        if (typeof list.length === "number") {
          // A long list is told apart by which list it is and its length; a short one by its numbers.
          mix(list.length);
          if (list.length <= 64) for (let i = 0; i < list.length; i++) mix(Number(list[i]));
          else mix(reference(value));
        } else {
          mix(Number(list.x ?? 0));
          mix(Number(list.y ?? 0));
          mix(Number(list.z ?? 0));
        }
      }
    }
  }

  /** What an entry's body is made from, as a hash (in `hashA` and `hashB`). */
  private signature(entry: Entry): void {
    hashA = 0x811c9dc5 | 0;
    hashB = 0x1b873593 | 0;
    const data = entry.owner.userData;
    const kind = data.RigidBody as unknown;
    mix(kind === undefined ? 0 : kind === "Dynamic" ? 1 : kind === "Static" ? 2 : kind === "Kinematic" ? 3 : 4);
    mix(entry.forced);
    mix(scalar(data.Mass, -1));
    mix(scalar(data.GravityScale, 1));
    mix(scalar(data.LinearDamping, 0));
    mix(scalar(data.AngularDamping, 0));
    const locked = data.LockedAxes as Record<string, unknown> | undefined;
    mix(locked ? (locked.translate_x ? 1 : 0) | (locked.translate_y ? 2 : 0) | (locked.translate_z ? 4 : 0) | (locked.rotate_x ? 8 : 0) | (locked.rotate_y ? 16 : 0) | (locked.rotate_z ? 32 : 0) : 0);
    mix(data.Ccd !== undefined ? 1 : 0);
    const controller = data.CharacterController as Partial<CharacterController> | undefined;
    if (controller) {
      mix(Number(controller.max_slope));
      mix(Number(controller.step_height));
      mix(Number(controller.snap_to_ground));
      const up = controller.up as Partial<XYZ> | undefined;
      mix(Number(up?.x ?? 0));
      mix(Number(up?.y ?? 1));
      mix(Number(up?.z ?? 0));
      mix(controller.push_bodies === false ? 0 : 1);
    } else {
      mix(-7);
    }
    for (const object of entry.found) {
      const own = object.userData;
      mix(object.id);
      this.mixShape(object, own.Collider);
      mix(scalar(own.Density, 1));
      mix(scalar(own.Friction, 0.5));
      mix(scalar(own.Restitution, 0));
      mix(own.Sensor !== undefined ? 1 : 0);
      const layers = own.CollisionLayers as { member_of?: number; collides_with?: number } | undefined;
      mix(layers ? Number(layers.member_of ?? 1) >>> 0 : 1);
      mix(layers ? Number(layers.collides_with ?? 0xffffffff) >>> 0 : 0xffffffff);
    }
  }

  /** Jolt's shape for a collider (for the shapes from a mesh, the object's mesh). Throws why there's none. */
  private shape(shape: unknown, object: THREE.Object3D | null, density: number): Jolt.Shape {
    const world = this.world;
    if (shape === "ConvexHullFromMesh" || shape === "TriMeshFromMesh") {
      if (!object) throw new Error(`\`Collider::${shape}\` needs an object's mesh; use ConvexHull or TriMesh here`);
      if (!(object as THREE.Mesh).isMesh) throw new Error(`\`Collider::${shape}\` needs a mesh: put it on a THREE.Mesh`);
      const mesh = meshArrays(object);
      if (!mesh) throw new Error("its mesh has no triangles with 3D positions");
      if (shape === "ConvexHullFromMesh") return this.hull(mesh.positions, density);
      return world.mesh(mesh.positions, mesh.indices);
    }
    if (shape === null || typeof shape !== "object") throw new Error(`its Collider isn't a shape (${JSON.stringify(shape)}); write it as { Sphere: { radius: 0.5 } }`);
    const kind = colliderKind(shape as Collider);
    const f = colliderFields(shape as Collider) as Record<string, number>;
    const size = (name: string): number => {
      const n = Number(f[name]);
      if (!(Number.isFinite(n) && n > 0)) throw new Error(`a ${kind} collider's ${name} must be more than 0; it's ${String(f[name])}`);
      return n;
    };
    switch (kind) {
      case "Sphere":
        return world.sphere(size("radius"), density);
      case "Cuboid": {
        const half = triple(f.half_size, [0, 0, 0]);
        if (!half.every((n) => Number.isFinite(n) && n > 0)) throw new Error(`a Cuboid collider's half_size must be more than 0 on every axis; it's [${half.join(", ")}]`);
        return world.cuboid(half[0], half[1], half[2], density);
      }
      case "Capsule":
        return world.capsule(size("half_length"), size("radius"), density);
      case "Cylinder":
        return world.cylinder(size("half_height"), size("radius"), density);
      case "Cone": {
        // Jolt has no cone: the convex shape around its base circle and point.
        const radius = size("radius");
        const height = size("height");
        const points = new Float32Array(33 * 3);
        for (let i = 0; i < 32; i++) {
          const angle = Math.fround((i / 32) * Math.PI * 2);
          points[i * 3] = radius * Math.cos(angle);
          points[i * 3 + 1] = -height / 2;
          points[i * 3 + 2] = radius * Math.sin(angle);
        }
        points[97] = height / 2;
        return world.convexHull(points, density);
      }
      case "ConvexHull":
        return this.hull((f as unknown as { points: ArrayLike<number> }).points ?? [], density);
      case "TriMesh": {
        const { vertices, indices } = f as unknown as { vertices: ArrayLike<number>; indices: ArrayLike<number> };
        if (!vertices || !indices) throw new Error("a TriMesh collider needs `vertices` and `indices`");
        const count = Math.floor(vertices.length / 3);
        for (let i = 0; i < indices.length; i++) {
          if (!(indices[i] >= 0 && indices[i] < count)) throw new Error(`a TriMesh collider's index ${indices[i]} is past its ${count} vertices`);
        }
        return world.mesh(vertices, indices);
      }
      case "Heightfield": {
        const field = f as unknown as Heightfield;
        const full: Heightfield = { heights: field.heights ?? [], columns: Number(field.columns), rows: Number(field.rows), scale: vec3((field.scale ?? [1, 1, 1]) as Vec3Like), holes: field.holes ?? [] };
        const problem = heightfieldProblem(full);
        if (problem) throw new Error(problem);
        try {
          return world.heightfield(full.heights, full.holes, full.columns, full.rows, full.scale.x, full.scale.y, full.scale.z);
        } catch (error) {
          throw new Error(`a Heightfield collider: ${(error as Error).message}`);
        }
      }
      default:
        if (TWO_D.includes(kind)) throw new Error(`\`Collider::${kind}\` is a 2D shape, and Jolt is 3D only`);
        throw new Error(`\`Collider::${kind}\` isn't a shape (Sphere, Cuboid, Capsule, Cylinder, Cone, ConvexHull, TriMesh, ConvexHullFromMesh, TriMeshFromMesh or Heightfield)`);
    }
  }

  private hull(points: ArrayLike<number>, density: number): Jolt.Shape {
    try {
      return this.world.convexHull(points, density);
    } catch (error) {
      throw new Error(`the points of a ConvexHull collider don't make a shape (${(error as Error).message})`);
    }
  }

  /** Jolt's shape for a query (`castShape`, `overlaps`): the caller releases it. */
  private queryShape(shape: Collider): Jolt.Shape {
    return this.shape(shape, null, 1);
  }

  /** Why a shape can't be cast or tested for overlaps (a size of 0, a shape from a mesh), or null when it can. */
  shapeProblem(shape: Collider): string | null {
    try {
      this.world.release(this.queryShape(shape));
      return null;
    } catch (error) {
      return (error as Error).message;
    }
  }

  /** Removes an entry's Jolt body, ending its contacts. */
  private remove(entry: Entry, ended: Collision[]): void {
    if (entry.id === NO_BODY) return;
    if (entry.character) this.world.removeCharacter(entry.character);
    else this.world.removeBody(entry.id);
    this.byId.delete(entry.id);
    entry.character = null;
    entry.id = NO_BODY;
    for (const collider of entry.colliders) {
      if (this.ownerOf.get(collider) === entry.owner) this.ownerOf.delete(collider);
    }
    for (const [key, pair] of this.touchingPairs) {
      if (entry.colliders.includes(pair.a) || entry.colliders.includes(pair.b)) {
        this.touchingPairs.delete(key);
        ended.push(this.collision(pair.a, pair.b));
      }
    }
    entry.colliders = [];
  }

  private collision(a: THREE.Object3D, b: THREE.Object3D): Collision {
    return { a, b, bodyA: this.ownerOf.get(a) ?? a, bodyB: this.ownerOf.get(b) ?? b };
  }

  /** The collider a contact or hit is on. */
  private colliderOf(id: number, sub: number): THREE.Object3D | undefined {
    const entry = this.byId.get(id);
    return entry ? (entry.colliders[sub] ?? entry.colliders[0]) : undefined;
  }

  /** Makes an entry's Jolt body (again). */
  private build(entry: Entry): void {
    const owner = entry.owner;
    const data = owner.userData;
    const colliders = entry.found.slice();
    if (colliders.length === 0) return;
    global(owner);
    const ownerPosition: Triple = [position.x, position.y, position.z];
    const ownerRotation: Quad = [rotation.x, rotation.y, rotation.z, rotation.w];
    q1.copy(rotation).invert();
    v1.copy(position);
    const parts: { shape: Jolt.Shape; position: Triple; rotation: Quad }[] = [];
    const release = () => {
      for (const part of parts) this.world.release(part.shape);
    };
    for (const collider of colliders) {
      let made: Jolt.Shape;
      try {
        made = this.shape(collider.userData.Collider, collider, scalar(collider.userData.Density, 1));
      } catch (error) {
        release();
        this.report(collider, (error as Error).message);
        return;
      }
      let local: Triple = [0, 0, 0];
      let turn: Quad = [0, 0, 0, 1];
      if (collider !== owner) {
        global(collider);
        v2.copy(position).sub(v1).applyQuaternion(q1);
        q2.copy(q1).multiply(rotation);
        local = [v2.x, v2.y, v2.z];
        turn = [q2.x, q2.y, q2.z, q2.w];
      }
      if (Math.max(Math.abs(scale.x - 1), Math.abs(scale.y - 1), Math.abs(scale.z - 1)) > 1e-6) {
        const scaled = this.world.scaled(made, scale.x, scale.y, scale.z);
        this.world.release(made);
        made = scaled;
      }
      parts.push({ shape: made, position: local, rotation: turn });
    }
    const inPlace = parts.length === 1 && Math.hypot(...parts[0].position) < 1e-6 && 2 * Math.acos(Math.min(1, Math.abs(parts[0].rotation[3]))) < 1e-6;
    let shape: Jolt.Shape;
    if (inPlace) {
      shape = parts[0].shape;
      shape.AddRef();
    } else {
      try {
        shape = this.world.compound(parts);
      } catch (error) {
        release();
        this.report(owner, `its colliders don't make a shape together (${(error as Error).message})`);
        return;
      }
    }
    release();
    const done = () => this.world.release(shape);

    const first = colliders[0].userData;
    const kind = data.RigidBody as string | undefined;
    if (kind !== undefined && KINDS[kind] === undefined) this.report(owner, `its RigidBody is ${JSON.stringify(kind)}; it's "Dynamic", "Static" or "Kinematic" (it's made Static)`);
    let motion: Motion = kind === undefined ? STATIC : (KINDS[kind] ?? STATIC);
    const kindOf = (object: THREE.Object3D) => {
      const c = object.userData.Collider as unknown;
      return typeof c === "string" ? c : c && typeof c === "object" ? Object.keys(c)[0] : "";
    };
    if (motion === DYNAMIC && colliders.some((c) => kindOf(c) === "TriMesh" || kindOf(c) === "TriMeshFromMesh")) {
      this.report(owner, "a dynamic body can't be made of triangles (TriMesh) in Jolt; use ConvexHull, or make it Static or Kinematic");
      return done();
    }
    if (motion === DYNAMIC && colliders.some((c) => kindOf(c) === "Heightfield")) {
      this.report(owner, "a dynamic body can't be made of a Heightfield in Jolt; make it Static or Kinematic");
      return done();
    }
    const locked = (data.LockedAxes ?? {}) as Record<string, unknown>;
    let allowed = 0;
    ["translate_x", "translate_y", "translate_z", "rotate_x", "rotate_y", "rotate_z"].forEach((name, i) => {
      if (!locked[name]) allowed |= 1 << i;
    });
    // Jolt can't move a body locked every way; that's a kinematic body standing still.
    if (allowed === 0 && motion === DYNAMIC) motion = KINEMATIC;
    const layers = first.CollisionLayers as { member_of?: number; collides_with?: number } | undefined;
    const member = layers ? Number(layers.member_of ?? 1) >>> 0 : 1;
    const collides = layers ? Number(layers.collides_with ?? 0xffffffff) >>> 0 : 0xffffffff;
    if (this.world.layersFull(member, collides)) {
      this.report(owner, `the game's colliders have more than ${MAX_LAYER_PAIRS} different CollisionLayers; this one is made with the default layers`);
    }
    const linear = triple(data.LinearVelocity, [0, 0, 0]);
    const angular = triple(data.AngularVelocity, [0, 0, 0]);
    const controller = data.CharacterController as Partial<CharacterController> | undefined;
    let id: number;
    let character: MadeCharacter | null = null;
    if (controller && motion === KINEMATIC) {
      const up = this.upOf(controller);
      character = this.world.addCharacter(
        shape,
        {
          position: ownerPosition,
          rotation: ownerRotation,
          up,
          maxSlope: (Number(controller.max_slope ?? 45) * Math.PI) / 180,
          stepHeight: Number(controller.step_height ?? 0.3),
          snapDown: Number(controller.snap_to_ground ?? 0.2),
          maxStrength: controller.push_bodies === false ? 0 : 100,
          mass: 70,
          member,
          collides,
        },
        inPlace ? 1 : parts.length,
      );
      id = character.inner;
    } else {
      if (controller) this.report(owner, "a CharacterController needs RigidBody \"Kinematic\"; it's made as a plain body");
      id = this.world.addBody(
        shape,
        {
          position: ownerPosition,
          rotation: ownerRotation,
          linear,
          angular,
          member,
          collides,
          friction: scalar(first.Friction, 0.5),
          restitution: scalar(first.Restitution, 0),
          gravityScale: scalar(data.GravityScale, 1),
          linearDamping: scalar(data.LinearDamping, 0),
          angularDamping: scalar(data.AngularDamping, 0),
          mass: scalar(data.Mass, 0),
          motion,
          sensor: first.Sensor !== undefined,
          ccd: data.Ccd !== undefined,
          allowedDofs: allowed === 0 ? 0b111111 : allowed,
        },
        inPlace ? 1 : parts.length,
      );
    }
    done();
    if (id === NO_BODY) {
      this.report(owner, `Jolt's world is full (${MAX_BODIES} bodies)`);
      return;
    }
    entry.id = id;
    entry.character = character;
    entry.colliders = colliders;
    entry.motion = motion;
    entry.wasActive = true;
    this.byId.set(id, entry);
    for (const collider of colliders) this.ownerOf.set(collider, owner);
    this.wrote(entry);
    entry.velocity.set(linear, 0);
    entry.velocity.set(angular, 3);
  }

  /** Notes an object's place as the one z3d last wrote. */
  private wrote(entry: Entry): void {
    const { position: p, quaternion: q } = entry.owner;
    const w = entry.written;
    w[0] = p.x;
    w[1] = p.y;
    w[2] = p.z;
    w[3] = q.x;
    w[4] = q.y;
    w[5] = q.z;
    w[6] = q.w;
  }

  private movedByGame(entry: Entry): boolean {
    const { position: p, quaternion: q } = entry.owner;
    const w = entry.written;
    return Math.fround(p.x) !== w[0] || Math.fround(p.y) !== w[1] || Math.fround(p.z) !== w[2] || Math.fround(q.x) !== w[3] || Math.fround(q.y) !== w[4] || Math.fround(q.z) !== w[5] || Math.fround(q.w) !== w[6];
  }

  /** The direction "up" for a character, never zero. */
  private upOf(controller: Partial<CharacterController>): Triple {
    const up = triple(controller.up, [0, 1, 0], 0, 1, 0);
    const length = Math.hypot(up[0], up[1], up[2]);
    return length > 1e-12 && Number.isFinite(length) ? [up[0] / length, up[1] / length, up[2] / length] : [0, 1, 0];
  }

  // --- Joints ---------------------------------------------------------------------------

  /** The object whose body `object` belongs to: itself, or the nearest object above it with a `RigidBody`. */
  private bodyAbove(object: THREE.Object3D | null): THREE.Object3D | null {
    for (let at = object; at; at = at.parent) if (at.userData.RigidBody !== undefined) return at;
    return null;
  }

  private target(joint: Joint, from: THREE.Object3D): THREE.Object3D | null | undefined {
    const to = joint.to as unknown;
    if (to === null || to === undefined || to === "") return null;
    if (to instanceof THREE.Object3D) return to;
    if (typeof to === "string") {
      const found = find(this.game.scene, this.game.camera, to);
      if (found instanceof THREE.Object3D) return found;
      this.report(from, `its Joint's \`to\` is ${JSON.stringify(to)}, and nothing has that name or address`);
      return undefined;
    }
    this.report(from, "its Joint's `to` must be an object, a name or address, or null");
    return undefined;
  }

  /** Works out a joint's frames on its two bodies, from where things are now. Each frame's Y axis is the joint's axis. */
  private frames(record: JointRecord, joint: Joint): Frames | null {
    const object = record.object;
    const body2 = this.bodyAbove(object);
    if (!body2) {
      this.report(object, "its Joint does nothing: it needs a RigidBody on its object or above it");
      return null;
    }
    const to = this.target(joint, object);
    if (to === undefined) return null;
    const body1 = this.bodyAbove(to);
    if (body1 === body2) {
      this.report(object, "its Joint connects its body to itself, which does nothing");
      return null;
    }
    global(object);
    const here = position.clone();
    const hereTurn = rotation.clone();
    const point = triple(joint.anchor, [0, 0, 0]);
    const at = new THREE.Vector3(point[0], point[1], point[2]).applyQuaternion(hereTurn).add(here);
    const axisIn = triple(joint.axis, [0, 1, 0], 0, 1, 0);
    const axis = new THREE.Vector3(axisIn[0], axisIn[1], axisIn[2]);
    if (axis.lengthSq() < 1e-24 || !Number.isFinite(axis.lengthSq())) axis.set(0, 1, 0);
    axis.normalize().applyQuaternion(hereTurn).normalize();
    const turn = new THREE.Quaternion().setFromUnitVectors(UNIT_Y, axis);
    // The other end of a distance joint is its own point; for other kinds, the same point.
    let otherAt = at.clone();
    if (joint.kind === "Distance") {
      const far = triple(joint.to_anchor, [0, 0, 0]);
      otherAt = new THREE.Vector3(far[0], far[1], far[2]);
      if (to) {
        global(to);
        otherAt.applyQuaternion(rotation).add(position);
      }
    }
    const local = (body: THREE.Object3D | null, where: THREE.Vector3): [THREE.Vector3, THREE.Quaternion] => {
      if (!body) return [where.clone(), turn.clone()];
      global(body);
      const back = rotation.clone().invert();
      return [where.clone().sub(position).applyQuaternion(back), back.multiply(turn)];
    };
    const [p1, r1] = local(body1, otherAt);
    const [p2, r2] = local(body2, at);
    return { body1, body2, p1, r1, p2, r2, restLength: otherAt.distanceTo(at) };
  }

  /** A joint's frames in the world, from where Jolt has its bodies now. */
  private worldFrame(id: number, p: THREE.Vector3, r: THREE.Quaternion, outP: THREE.Vector3, outR: THREE.Quaternion): void {
    if (id === NO_BODY) {
      outP.copy(p);
      outR.copy(r);
      return;
    }
    this.world.state(id, this.state);
    const s = this.state;
    q1.set(s[3], s[4], s[5], s[6]);
    outP.copy(p).applyQuaternion(q1).add(v1.set(s[0], s[1], s[2]));
    outR.copy(q1).multiply(r);
  }

  /** Makes a joint's Jolt joint. False when its bodies aren't made yet. */
  private makeJoint(record: JointRecord): boolean {
    const joint = record.object.userData.Joint as Joint | undefined;
    const frames = record.frames;
    if (!joint || !frames) return true;
    const id2 = this.entries.get(frames.body2)?.id ?? NO_BODY;
    if (id2 === NO_BODY) return false;
    let id1 = NO_BODY;
    if (frames.body1) {
      id1 = this.entries.get(frames.body1)?.id ?? NO_BODY;
      if (id1 === NO_BODY) return false;
    }
    const p1 = new THREE.Vector3();
    const r1 = new THREE.Quaternion();
    const p2 = new THREE.Vector3();
    const r2 = new THREE.Quaternion();
    this.worldFrame(id1, frames.p1, frames.r1, p1, r1);
    this.worldFrame(id2, frames.p2, frames.r2, p2, r2);
    const kind = JOINT_KINDS[joint.kind] ?? 0;
    const angular = kind === 1;
    const unit = (x: number) => (angular ? (x * Math.PI) / 180 : x);
    let limitMin = 0;
    let limitMax = 0;
    let hasLimits = false;
    const limits = joint.limits as { x?: number; y?: number } | [number, number] | null | undefined;
    if (limits) {
      const a = Number(Array.isArray(limits) ? limits[0] : limits.x);
      const b = Number(Array.isArray(limits) ? limits[1] : limits.y);
      limitMin = unit(Math.min(a, b));
      limitMax = unit(Math.max(a, b));
      hasLimits = true;
    } else if (kind === 4) {
      limitMin = limitMax = frames.restLength;
      hasLimits = true;
    }
    let motor: 0 | 1 | 2 = 0;
    let motorTarget = 0;
    let maxForce = FLT_MAX;
    if (joint.motor && (kind === 1 || kind === 2)) {
      maxForce = Number(joint.motor.max_force ?? FLT_MAX);
      if (joint.motor.target !== null && joint.motor.target !== undefined) {
        motor = 2;
        motorTarget = unit(Number(joint.motor.target));
      } else {
        motor = 1;
        motorTarget = unit(Number(joint.motor.speed ?? 0));
      }
    }
    const along = (r: THREE.Quaternion, axis: THREE.Vector3): Triple => {
      v2.copy(axis).applyQuaternion(r);
      return [v2.x, v2.y, v2.z];
    };
    const made = this.world.addJoint(id1, id2, {
      kind,
      point1: [p1.x, p1.y, p1.z],
      point2: [p2.x, p2.y, p2.z],
      axis1: along(r1, UNIT_Y),
      normal1: along(r1, UNIT_X),
      axis2: along(r2, UNIT_Y),
      normal2: along(r2, UNIT_X),
      limitMin,
      limitMax,
      hasLimits,
      motor,
      motorTarget,
      maxForce,
      collide: joint.collide === true,
    });
    if (!made) return false;
    record.made = made;
    return true;
  }

  /** What a joint's frames are worked out from, and what its Jolt joint is made from, as hashes. */
  private jointSignatures(record: JointRecord, joint: Joint): { fromA: number; fromB: number } {
    hashA = 0x811c9dc5 | 0;
    hashB = 0x1b873593 | 0;
    const kind = String(joint.kind);
    for (let i = 0; i < kind.length; i++) mix(kind.charCodeAt(i));
    const to = joint.to as unknown;
    if (typeof to === "string") for (let i = 0; i < to.length; i++) mix(to.charCodeAt(i));
    else mix(to instanceof THREE.Object3D ? to.id : -1);
    const t: Triple = [0, 0, 0];
    for (const v of [triple(joint.anchor, t), triple(joint.to_anchor, t), triple(joint.axis, t, 0, 1, 0)]) {
      mix(v[0]);
      mix(v[1]);
      mix(v[2]);
    }
    const from = { fromA: hashA, fromB: hashB };
    mix(record.version);
    const limits = joint.limits as { x?: number; y?: number } | [number, number] | null | undefined;
    if (limits) {
      mix(Number(Array.isArray(limits) ? limits[0] : limits.x));
      mix(Number(Array.isArray(limits) ? limits[1] : limits.y));
    } else {
      mix(-3);
    }
    if (joint.motor) {
      mix(Number(joint.motor.speed ?? 0));
      mix(joint.motor.target === null || joint.motor.target === undefined ? 0.5 : Number(joint.motor.target));
      mix(joint.motor.target === null || joint.motor.target === undefined ? 0 : 1);
      mix(Number(joint.motor.max_force ?? FLT_MAX));
    } else {
      mix(-5);
    }
    mix(joint.collide === true ? 1 : 0);
    return from;
  }

  /** Keeps each joint's `JointState` up to date, from where its bodies are. */
  private jointStates(): void {
    for (const record of this.jointOrder) {
      const frames = record.frames;
      const joint = record.object.userData.Joint as Joint | undefined;
      if (!frames || !joint) continue;
      const state = jointState(record.object);
      const p1 = v1;
      const r1 = q1;
      if (frames.body1) {
        global(frames.body1);
        r1.copy(rotation).multiply(frames.r1);
        p1.copy(frames.p1).applyQuaternion(rotation).add(position);
      } else {
        r1.copy(frames.r1);
        p1.copy(frames.p1);
      }
      global(frames.body2);
      const r2 = q2.copy(rotation).multiply(frames.r2);
      const p2 = v2.copy(frames.p2).applyQuaternion(rotation).add(position);
      let angle = 0;
      let place = 0;
      if (joint.kind === "Hinge") {
        const axis = new THREE.Vector3(0, 1, 0).applyQuaternion(r1);
        const x1 = new THREE.Vector3(1, 0, 0).applyQuaternion(r1);
        const x2 = v3.set(1, 0, 0).applyQuaternion(r2);
        angle = (Math.atan2(new THREE.Vector3().crossVectors(x1, x2).dot(axis), x1.dot(x2)) * 180) / Math.PI;
      } else if (joint.kind === "Slider") {
        place = p2.clone().sub(p1).dot(v3.set(0, 1, 0).applyQuaternion(r1));
      } else if (joint.kind === "Distance") {
        place = p1.distanceTo(p2);
      }
      // Rounded a little, so a resting joint doesn't count as changing every frame.
      state.angle = Math.round(angle * 1e4) / 1e4 + 0;
      state.position = Math.round(place * 1e4) / 1e4 + 0;
    }
  }

  /** Where each joint's two ends are in the world now, with its axis (for drawing them). */
  jointEnds(): { object: THREE.Object3D; kind: string; point1: THREE.Vector3; point2: THREE.Vector3; axis: THREE.Vector3 }[] {
    const ends: { object: THREE.Object3D; kind: string; point1: THREE.Vector3; point2: THREE.Vector3; axis: THREE.Vector3 }[] = [];
    for (const record of this.jointOrder) {
      const frames = record.frames;
      const joint = record.object.userData.Joint as Joint | undefined;
      if (!frames || !joint) continue;
      const point1 = frames.p1.clone();
      if (frames.body1) {
        global(frames.body1);
        point1.applyQuaternion(rotation).add(position);
      }
      global(frames.body2);
      const point2 = frames.p2.clone().applyQuaternion(rotation).add(position);
      const axis = new THREE.Vector3(0, 1, 0).applyQuaternion(frames.r2).applyQuaternion(rotation);
      ends.push({ object: record.object, kind: String(joint.kind), point1, point2, axis });
    }
    return ends;
  }

  // --- One step -------------------------------------------------------------------------

  /** One physics step: the game's changes to Jolt, Jolt's step, and its results back. */
  step(): void {
    const dt = this.dt;
    const world = this.world;
    for (const hook of this.before) hook(dt);
    const started: Collision[] = [];
    const ended: Collision[] = [];

    this.gather();

    // Joints: frames for new and changed ones, and which Jolt joints must be made again.
    const remake = new Set<JointRecord>();
    for (const record of this.jointOrder) {
      const joint = record.object.userData.Joint as Joint;
      let signature = this.jointSignatures(record, joint);
      if (!record.frames || signature.fromA !== record.fromA || signature.fromB !== record.fromB) {
        record.fromA = signature.fromA;
        record.fromB = signature.fromB;
        record.frames = this.frames(record, joint);
        record.version++;
        signature = this.jointSignatures(record, joint);
      }
      if (hashA !== record.madeA || hashB !== record.madeB) {
        record.madeA = hashA;
        record.madeB = hashB;
        remake.add(record);
      }
    }

    // Bodies to make again: those whose components changed, in the scene's order (the same
    // steps must make the same bodies in the same order).
    const dirty: Entry[] = [];
    for (const entry of this.order) {
      this.signature(entry);
      if (!entry.made || hashA !== entry.madeA || hashB !== entry.madeB) {
        entry.made = true;
        entry.madeA = hashA;
        entry.madeB = hashB;
        dirty.push(entry);
      }
    }
    const gone: Entry[] = [];
    for (const entry of this.entries.values()) if (entry.seen !== this.stamp) gone.push(entry);

    // Joints come off before their bodies (Jolt needs that), and go back on once the bodies
    // are made again.
    const changing = new Set<THREE.Object3D>();
    for (const entry of dirty) changing.add(entry.owner);
    for (const entry of gone) changing.add(entry.owner);
    for (const record of this.joints.values()) {
      const frames = record.frames;
      const here = record.seen === this.stamp;
      if (record.made && (!here || remake.has(record) || (frames && ((frames.body1 && changing.has(frames.body1)) || changing.has(frames.body2))))) {
        world.removeJoint(record.made);
        record.made = null;
        if (here) remake.add(record);
      }
      if (!here) this.joints.delete(record.object);
      else if (record.waiting) remake.add(record);
    }

    for (const entry of gone) {
      this.remove(entry, ended);
      this.entries.delete(entry.owner);
    }
    let added = 0;
    for (const entry of dirty) {
      this.remove(entry, ended);
      this.build(entry);
      if (entry.id !== NO_BODY) added++;
    }
    if (added >= 16) world.optimize();
    for (const record of this.jointOrder) {
      if (!remake.has(record)) continue;
      record.waiting = !this.makeJoint(record);
    }

    // Bodies the game moved, and velocities it set.
    for (const entry of this.order) {
      if (entry.id === NO_BODY) continue;
      if (this.movedByGame(entry)) {
        global(entry.owner);
        if (entry.character) world.setCharacterPosition(entry.character, [position.x, position.y, position.z]);
        else world.setTransform(entry.id, [position.x, position.y, position.z], [rotation.x, rotation.y, rotation.z, rotation.w]);
        this.wrote(entry);
        entry.wasActive = true;
      }
      if (entry.character) continue;
      const data = entry.owner.userData;
      const linear = data.LinearVelocity as XYZ | undefined;
      const angular = data.AngularVelocity as XYZ | undefined;
      const w = entry.velocity;
      const lx = Math.fround(linear?.x ?? 0);
      const ly = Math.fround(linear?.y ?? 0);
      const lz = Math.fround(linear?.z ?? 0);
      const ax = Math.fround(angular?.x ?? 0);
      const ay = Math.fround(angular?.y ?? 0);
      const az = Math.fround(angular?.z ?? 0);
      if (lx !== w[0] || ly !== w[1] || lz !== w[2] || ax !== w[3] || ay !== w[4] || az !== w[5]) {
        world.setVelocity(entry.id, [lx, ly, lz], [ax, ay, az]);
        w[0] = lx;
        w[1] = ly;
        w[2] = lz;
        w[3] = ax;
        w[4] = ay;
        w[5] = az;
        entry.wasActive = true;
      }
    }

    // Forces for this step, and pushes.
    const force: Triple = [0, 0, 0];
    const torque: Triple = [0, 0, 0];
    for (const entry of this.order) {
      const data = entry.owner.userData;
      if (entry.id === NO_BODY || entry.motion !== DYNAMIC || (data.ConstantForce === undefined && data.ConstantTorque === undefined)) continue;
      world.addForce(entry.id, triple(data.ConstantForce, force), triple(data.ConstantTorque, torque));
      entry.wasActive = true;
    }
    const impulses = this.impulses;
    this.impulses = [];
    for (const impulse of impulses) {
      const entry = this.entries.get(impulse.body) ?? this.entries.get(this.ownerOf.get(impulse.body) ?? impulse.body);
      if (entry && entry.id !== NO_BODY && entry.motion === DYNAMIC && !entry.character) {
        world.addImpulse(entry.id, impulse.linear, impulse.at, impulse.angular);
        entry.wasActive = true;
      } else {
        console.warn(`${addressOf(impulse.body, this.game.scene) || impulse.body.name || "An object"} isn't a dynamic body, so it can't be pushed.`);
      }
    }
    const g = this.gravity;
    if (g.x !== this.setGravity[0] || g.y !== this.setGravity[1] || g.z !== this.setGravity[2]) {
      world.setGravity(g.x, g.y, g.z);
      this.setGravity[0] = g.x;
      this.setGravity[1] = g.y;
      this.setGravity[2] = g.z;
    }

    // Characters move first, one at a time.
    const walked: { entry: Entry; up: Triple; wanted: Triple; before: Triple; after: Triple; grounded: boolean; normal: Triple; ground: number }[] = [];
    for (const entry of this.order) {
      const made = entry.character;
      if (!made) continue;
      const data = entry.owner.userData;
      const controller = data.CharacterController as Partial<CharacterController> | undefined;
      if (!controller) continue;
      const state = characterState(entry.owner);
      const up = this.upOf(controller);
      const pullScale = scalar(data.GravityScale, 1);
      const pull: Triple = [g.x * pullScale, g.y * pullScale, g.z * pullScale];
      const velocity = triple(data.LinearVelocity, [0, 0, 0]);
      // The velocity to move with this step: the game's, plus gravity while it's in the air.
      // Standing on the ground, it doesn't fall (keeping to the ground going down slopes is
      // the snapping's job), so walking into a low edge doesn't also press into the floor.
      const rising = velocity[0] * up[0] + velocity[1] * up[1] + velocity[2] * up[2];
      const wanted: Triple =
        state.grounded && rising <= 0
          ? [velocity[0] - up[0] * rising, velocity[1] - up[1] * rising, velocity[2] - up[2] * rising]
          : [velocity[0] + pull[0] * dt, velocity[1] + pull[1] * dt, velocity[2] + pull[2] * dt];
      global(entry.owner);
      const before: Triple = [position.x, position.y, position.z];
      const result = this.characterResult;
      world.updateCharacter(made, dt, wanted, pull, result);
      walked.push({ entry, up, wanted, before, after: [result.position[0], result.position[1], result.position[2]], grounded: result.groundState === 0, normal: [result.groundNormal[0], result.groundNormal[1], result.groundNormal[2]], ground: result.groundBody });
    }

    for (const hook of this.beforeJolt) hook(dt);
    world.step(dt);
    this.steps++;

    // Results back: places and velocities of moving bodies.
    const s = this.state;
    for (const entry of this.order) {
      if (entry.id === NO_BODY || entry.motion === STATIC || entry.character) continue;
      const active = world.isActive(entry.id);
      if (!active && !entry.wasActive) continue;
      entry.wasActive = active;
      world.state(entry.id, s);
      this.place(entry.owner, s[0], s[1], s[2], true);
      this.wrote(entry);
      const data = entry.owner.userData;
      const linear = data.LinearVelocity as THREE.Vector3 | undefined;
      const angular = data.AngularVelocity as THREE.Vector3 | undefined;
      if (linear) linear.set(s[7], s[8], s[9]);
      if (angular) angular.set(s[10], s[11], s[12]);
      const w = entry.velocity;
      w[0] = linear ? s[7] : 0;
      w[1] = linear ? s[8] : 0;
      w[2] = linear ? s[9] : 0;
      w[3] = angular ? s[10] : 0;
      w[4] = angular ? s[11] : 0;
      w[5] = angular ? s[12] : 0;
    }

    // Characters: where they went, how fast, and what they stand on.
    for (const { entry, up, wanted, before, after, grounded, normal, ground } of walked) {
      const made = entry.character;
      if (!made) continue;
      const data = entry.owner.userData;
      const state = characterState(entry.owner);
      const standsOn = grounded ? (this.colliderOf(ground, 0) ?? null) : null;
      // Riding what it stands on: carried as far as that moved this step.
      const carry: Triple = [0, 0, 0];
      if (grounded) {
        // The collider, or the body above it that it belongs to.
        let at: THREE.Object3D | null = standsOn;
        for (let i = 0; i < 8 && at; i++, at = at.parent) {
          const kind = at.userData.RigidBody as string | undefined;
          if (kind === undefined) continue;
          if (kind !== "Static") {
            const linear = triple(at.userData.LinearVelocity, [0, 0, 0]);
            const angular = triple(at.userData.AngularVelocity, [0, 0, 0]);
            global(at);
            const rx = after[0] - position.x;
            const ry = after[1] - position.y;
            const rz = after[2] - position.z;
            carry[0] = (linear[0] + angular[1] * rz - angular[2] * ry) * dt;
            carry[1] = (linear[1] + angular[2] * rx - angular[0] * rz) * dt;
            carry[2] = (linear[2] + angular[0] * ry - angular[1] * rx) * dt;
          }
          break;
        }
      }
      const to: Triple = [after[0] + carry[0], after[1] + carry[1], after[2] + carry[2]];
      if (carry[0] !== 0 || carry[1] !== 0 || carry[2] !== 0) world.setCharacterPosition(made, to);
      this.place(entry.owner, to[0], to[1], to[2], false);
      this.wrote(entry);
      // How it really moved, without any falling speed while it stands on the ground, and
      // never rising faster than it asked to (so climbing a step doesn't launch it).
      const velocity = data.LinearVelocity as THREE.Vector3 | undefined;
      if (velocity) {
        const mx = (after[0] - before[0]) / dt;
        const my = (after[1] - before[1]) / dt;
        const mz = (after[2] - before[2]) / dt;
        const rising = mx * up[0] + my * up[1] + mz * up[2];
        const kept = grounded ? 0 : Math.min(rising, Math.max(wanted[0] * up[0] + wanted[1] * up[1] + wanted[2] * up[2], 0));
        velocity.set(mx + up[0] * (kept - rising), my + up[1] * (kept - rising), mz + up[2] * (kept - rising));
      }
      state.grounded = grounded;
      if (!(state.ground_normal instanceof THREE.Vector3)) state.ground_normal = new THREE.Vector3();
      if (grounded) state.ground_normal.set(normal[0], normal[1], normal[2]);
      else state.ground_normal.set(0, 0, 0);
      state.ground = standsOn;
    }

    // Contacts, as collider pairs.
    for (const event of world.contactEvents()) {
      const one = this.colliderOf(event.body1, event.sub1);
      const two = this.colliderOf(event.body2, event.sub2);
      if (!one || !two) continue;
      const [a, b] = one.id < two.id ? [one, two] : [two, one];
      const key = `${a.id}:${b.id}`;
      const pair = this.touchingPairs.get(key);
      if (event.added) {
        if (pair) pair.count++;
        else {
          this.touchingPairs.set(key, { a, b, count: 1 });
          started.push(this.collision(a, b));
        }
      } else if (pair) {
        pair.count--;
        if (pair.count === 0) {
          this.touchingPairs.delete(key);
          ended.push(this.collision(a, b));
        }
      }
    }

    this.jointStates();
    for (const collision of ended) for (const listener of this.ended) listener(collision);
    for (const collision of started) for (const listener of this.started) listener(collision);
    for (const hook of this.after) hook(dt);
  }

  /** Puts an object at a place in the world (and, with `turn`, at the rotation in `this.state`), in its parent's space. */
  private place(object: THREE.Object3D, x: number, y: number, z: number, turn: boolean): void {
    const s = this.state;
    const parent = object.parent;
    if (!parent || (parent === this.game.scene && this.rootIsPlain)) {
      object.position.set(x, y, z);
      if (turn) object.quaternion.set(s[3], s[4], s[5], s[6]);
      return;
    }
    parent.updateWorldMatrix(true, false);
    object.position.set(x, y, z).applyMatrix4(inverse.copy(parent.matrixWorld).invert());
    if (turn) {
      parent.matrixWorld.decompose(position, rotation, scale);
      object.quaternion.set(s[3], s[4], s[5], s[6]).premultiply(rotation.invert());
    }
  }

  // --- Questions ------------------------------------------------------------------------

  private filter(filter: PhysicsFilter | undefined): QueryFilter {
    const exclude: number[] = [];
    for (const object of filter?.exclude ?? []) {
      const entry = this.entries.get(object) ?? this.entries.get(this.ownerOf.get(object) ?? object);
      if (entry && entry.id !== NO_BODY && !exclude.includes(entry.id)) exclude.push(entry.id);
    }
    return { layers: filter?.layers ?? 0xffffffff, includeSensors: filter?.includeSensors ?? false, exclude };
  }

  private direction(direction: Vec3Like, maxDistance: number): Triple | null {
    const d = triple(direction, [0, 0, 0]);
    const length = Math.hypot(d[0], d[1], d[2]);
    if (!(length > 0) || !Number.isFinite(length)) return null;
    return [(d[0] / length) * maxDistance, (d[1] / length) * maxDistance, (d[2] / length) * maxDistance];
  }

  private hit(hit: { body: number; sub: number; distance: number; point: Triple; normal: Triple }): RayHit | null {
    const object = this.colliderOf(hit.body, hit.sub);
    if (!object) return null;
    return { object, body: this.ownerOf.get(object) ?? object, distance: hit.distance, point: new THREE.Vector3(...hit.point), normal: new THREE.Vector3(...hit.normal) };
  }

  /** The first collider a ray hits. */
  castRay(origin: Vec3Like, direction: Vec3Like, maxDistance: number, filter?: PhysicsFilter): RayHit | null {
    const along = this.direction(direction, maxDistance);
    if (!along) return null;
    const hit = this.world.castRay(triple(origin, [0, 0, 0]), along, this.filter(filter));
    return hit ? this.hit(hit) : null;
  }

  /** Every collider a ray hits, nearest first. */
  castRayAll(origin: Vec3Like, direction: Vec3Like, maxDistance: number, filter?: PhysicsFilter): RayHit[] {
    const along = this.direction(direction, maxDistance);
    if (!along) return [];
    const hits: RayHit[] = [];
    for (const found of this.world.castRayAll(triple(origin, [0, 0, 0]), along, this.filter(filter))) {
      const hit = this.hit(found);
      if (hit) hits.push(hit);
    }
    return hits.sort((a, b) => a.distance - b.distance);
  }

  /** The first collider a shape moving from `origin` along `direction` touches. `rotation`: the shape's, or null for none. */
  castShape(shape: Collider, origin: Vec3Like, rotation: THREE.Quaternion | null, direction: Vec3Like, maxDistance: number, filter?: PhysicsFilter): ShapeHit | null {
    const along = this.direction(direction, maxDistance);
    if (!along) return null;
    let made: Jolt.Shape;
    try {
      made = this.queryShape(shape);
    } catch (error) {
      console.error(`castShape: ${(error as Error).message}.`);
      return null;
    }
    const hit = this.world.castShape(made, triple(origin, [0, 0, 0]), rotation ? [rotation.x, rotation.y, rotation.z, rotation.w] : [0, 0, 0, 1], along, this.filter(filter));
    this.world.release(made);
    return hit ? this.hit(hit) : null;
  }

  /** The colliders overlapping a shape placed at `position`. */
  overlaps(shape: Collider, position: Vec3Like, rotation: THREE.Quaternion | null = null, filter?: PhysicsFilter): THREE.Object3D[] {
    let made: Jolt.Shape;
    try {
      made = this.queryShape(shape);
    } catch (error) {
      console.error(`overlaps: ${(error as Error).message}.`);
      return [];
    }
    const hits = this.world.overlaps(made, triple(position, [0, 0, 0]), rotation ? [rotation.x, rotation.y, rotation.z, rotation.w] : [0, 0, 0, 1], this.filter(filter));
    this.world.release(made);
    const found: THREE.Object3D[] = [];
    for (const hit of hits) {
      const object = this.colliderOf(hit.body, hit.sub);
      if (object && !found.includes(object)) found.push(object);
    }
    return found.sort((a, b) => a.id - b.id);
  }

  /** The colliders touching this collider, or any collider of this body, now. */
  touching(object: THREE.Object3D): THREE.Object3D[] {
    const own = this.entries.get(object)?.colliders ?? [object];
    const found: THREE.Object3D[] = [];
    for (const pair of this.touchingPairs.values()) {
      const hasA = own.includes(pair.a);
      const hasB = own.includes(pair.b);
      const touched = hasA && !hasB ? pair.b : hasB && !hasA ? pair.a : null;
      if (touched && !found.includes(touched)) found.push(touched);
    }
    return found.sort((a, b) => a.id - b.id);
  }

  /** Every pair of colliders touching now, each pair once. */
  touchingAll(): [THREE.Object3D, THREE.Object3D][] {
    return Array.from(this.touchingPairs.values(), (pair) => [pair.a, pair.b] as [THREE.Object3D, THREE.Object3D]);
  }
}
