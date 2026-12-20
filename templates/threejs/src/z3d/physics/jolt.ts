// z3d's runtime for three.js games: z3d's interface to Jolt Physics (JoltPhysics.js, Jolt's
// own WebAssembly build): what z3d's physics components need, set up the way Z3D's engine
// sets up Jolt (the same layers, friction and bounce rules, contacts, joints and characters),
// so a game behaves the same in both.
//
// Everything here works on plain numbers and Jolt's own objects; index.ts turns the game's
// components into these calls.

import type Jolt from "jolt-physics/wasm";
import wasmUrl from "jolt-physics/jolt-physics.wasm.wasm?url";

/** Jolt's module, once loaded: its classes (`Jolt.Vec3`, `Jolt.BodyCreationSettings`...) and helpers. */
export type JoltModule = typeof Jolt;

let loading: Promise<JoltModule> | null = null;

/**
 * Loads Jolt (once). Its code and its WebAssembly are files of their own, downloaded side by
 * side the first time this is called: a game that never calls it downloads neither.
 */
export function loadJolt(): Promise<JoltModule> {
  loading ??= (async () => {
    const wasm = fetch(wasmUrl, { credentials: "same-origin" });
    const start = (await import("jolt-physics/wasm")).default;
    return start({
      // Compiled as it downloads; from its bytes where a host sends it without the wasm type.
      instantiateWasm: (imports: WebAssembly.Imports, done: (instance: WebAssembly.Instance) => void) => {
        void (async () => {
          const response = await wasm;
          if (!response.ok) throw new Error(`Jolt's WebAssembly didn't load (${response.status} from ${wasmUrl})`);
          let made: WebAssembly.WebAssemblyInstantiatedSource;
          try {
            made = await WebAssembly.instantiateStreaming(response.clone(), imports);
          } catch {
            made = await WebAssembly.instantiate(await response.arrayBuffer(), imports);
          }
          done(made.instance);
        })();
        return {};
      },
    }) as Promise<JoltModule>;
  })();
  return loading;
}

/** No body (a joint's other end: the world; a character in the air). */
export const NO_BODY = 0xffffffff;

export const STATIC = 0;
export const KINEMATIC = 1;
export const DYNAMIC = 2;
export type Motion = 0 | 1 | 2;

/** How many bodies a world holds. */
export const MAX_BODIES = 65536;
/** How many pairs of touching colliders a step works out (Jolt's buffer for a step is 10 MB in this build). */
export const MAX_CONTACTS = 10240;
/** How many different (member of, collides with) layer pairs a game's colliders can have. */
export const MAX_LAYER_PAIRS = 128;

// What a layer is for, as in Z3D's engine. Bodies meet as their masks say. A cloth (a soft
// body) meets bodies as its masks say and never another cloth; a cloth collider (a shape
// following a bone) meets cloth and nothing else. Rays, casts, overlaps and characters meet
// neither. A character looks for what it walks into with a layer of its own kind.
export const LAYER_BODY = 0;
export const LAYER_CLOTH = 1;
export const LAYER_CLOTH_COLLIDER = 2;
export const LAYER_CHARACTER = 3;
export type LayerKind = typeof LAYER_BODY | typeof LAYER_CLOTH | typeof LAYER_CLOTH_COLLIDER | typeof LAYER_CHARACTER;

interface LayerInfo {
  member: number;
  collides: number;
  kind: LayerKind;
}

/** Whether two layers' colliders meet. */
function layersMeet(a: LayerInfo, b: LayerInfo): boolean {
  if (a.kind === LAYER_CLOTH_COLLIDER || b.kind === LAYER_CLOTH_COLLIDER) return a.kind === LAYER_CLOTH || b.kind === LAYER_CLOTH;
  if (a.kind === LAYER_CLOTH && b.kind === LAYER_CLOTH) return false;
  // A character's own layer has nothing in it and sees bodies only.
  if (a.kind === LAYER_CHARACTER || b.kind === LAYER_CHARACTER) {
    if (a.kind !== LAYER_BODY && b.kind !== LAYER_BODY) return false;
  }
  return (a.member & b.collides) !== 0 && (b.member & a.collides) !== 0;
}

type Triple = readonly [number, number, number];
type Quad = readonly [number, number, number, number];

export interface BodySettings {
  position: Triple;
  rotation: Quad;
  linear: Triple;
  angular: Triple;
  member: number;
  collides: number;
  friction: number;
  restitution: number;
  gravityScale: number;
  linearDamping: number;
  angularDamping: number;
  /** Kilograms in place of the mass the shapes' sizes and densities give; 0 for none. */
  mass: number;
  motion: Motion;
  sensor: boolean;
  ccd: boolean;
  /** Jolt's EAllowedDOFs bits. */
  allowedDofs: number;
}

/** Which bodies a ray, cast or overlap test can find. */
export interface QueryFilter {
  layers: number;
  includeSensors: boolean;
  /** Body ids left out. */
  exclude: readonly number[];
}

export interface Hit {
  body: number;
  /** Which of the body's colliders (its part of a compound shape). */
  sub: number;
  distance: number;
  point: [number, number, number];
  normal: [number, number, number];
}

/** A joint's settings in world space: the points on each body, each body's axis and a direction across it. */
export interface JointSettings {
  /** 0 fixed, 1 hinge, 2 slider, 3 ball, 4 distance. */
  kind: 0 | 1 | 2 | 3 | 4;
  point1: Triple;
  point2: Triple;
  axis1: Triple;
  normal1: Triple;
  axis2: Triple;
  normal2: Triple;
  /** Radians for hinges, length units for sliders and distances. */
  limitMin: number;
  limitMax: number;
  hasLimits: boolean;
  /** 0 none, 1 speed, 2 position. */
  motor: 0 | 1 | 2;
  motorTarget: number;
  maxForce: number;
  collide: boolean;
}

export interface MadeJoint {
  constraint: Jolt.TwoBodyConstraint;
  body1: number;
  body2: number;
  ignoring: boolean;
}

export interface CharacterSettings {
  position: Triple;
  rotation: Quad;
  up: Triple;
  /** Radians. */
  maxSlope: number;
  stepHeight: number;
  snapDown: number;
  /** The most force it pushes bodies with (N); 0 for not at all. */
  maxStrength: number;
  mass: number;
  member: number;
  collides: number;
}

export interface MadeCharacter {
  character: Jolt.CharacterVirtual;
  /** Its inner body, which queries and other bodies see. */
  inner: number;
  layer: number;
  update: Jolt.ExtendedUpdateSettings;
  broadPhase: Jolt.DefaultBroadPhaseLayerFilter;
  layers: Jolt.DefaultObjectLayerFilter;
  itself: Jolt.IgnoreSingleBodyFilter;
}

export interface CharacterResult {
  position: [number, number, number];
  groundNormal: [number, number, number];
  /** `NO_BODY` when it stands on nothing. */
  groundBody: number;
  /** 0 on the ground, 1 on ground too steep, 2 touching something that doesn't hold it, 3 in the air. */
  groundState: number;
}

export interface ContactEvent {
  body1: number;
  sub1: number;
  body2: number;
  sub2: number;
  added: boolean;
}

interface Live {
  body: Jolt.Body;
  id: Jolt.BodyID;
  motion: Motion;
  friction: number;
  sensor: boolean;
  /** How many bits of a sub-shape id name the collider (0: the body's shape isn't a compound). */
  subBits: number;
}

interface Known {
  body1: number;
  body2: number;
  sub1: number;
  sub2: number;
  asleep: boolean;
  unconfirmed: number;
}

const INDEX_MASK = 0x7fffff;
const FLT_MAX = 3.4028234663852886e38;
const DEFAULT_CONVEX_RADIUS = 0.05;

/** A Jolt world, set up as Z3D's engine sets Jolt up. */
export class JoltWorld {
  readonly jolt: Jolt.JoltInterface;
  readonly system: Jolt.PhysicsSystem;
  readonly bodies: Jolt.BodyInterface;

  private readonly pairs: Jolt.ObjectLayerPairFilterTable;
  private readonly combos: LayerInfo[] = [];
  private readonly comboOf = new Map<string, number>();
  // Whether queries must look at layers one by one: some collider is a member of no layer, or
  // there's cloth (which queries never find).
  private memberless = false;

  private readonly live = new Map<number, Live>();
  private readonly frictions = new Map<number, number>();
  private mixedFriction = false;

  private readonly known = new Map<string, Known>();
  private asleep = 0;
  private events: ContactEvent[] = [];

  private readonly ignored = new Set<string>();
  private readonly ignoredFilter: Jolt.GroupFilterJS;
  private readonly listener: Jolt.ContactListenerJS;

  // Reused for every call.
  private readonly v: Jolt.Vec3;
  private readonly v2: Jolt.Vec3;
  private readonly r: Jolt.RVec3;
  private readonly q: Jolt.Quat;
  private readonly one: Jolt.Vec3;
  private readonly zero: Jolt.RVec3;
  private readonly noBody: Jolt.BodyID;
  private readonly ray: Jolt.RRayCast;
  private readonly raySolid: Jolt.RayCastSettings;
  private readonly rayFront: Jolt.RayCastSettings;
  private readonly rayClosest: Jolt.CastRayClosestHitCollisionCollector;
  private readonly rayAll: Jolt.CastRayAllHitCollisionCollector;
  private readonly castSettings: Jolt.ShapeCastSettings;
  private readonly castClosest: Jolt.CastShapeClosestHitCollisionCollector;
  private readonly collideSettings: Jolt.CollideShapeSettings;
  private readonly collideAll: Jolt.CollideShapeAllHitCollisionCollector;
  private readonly anyBroadPhase: Jolt.BroadPhaseLayerFilter;
  private readonly anyLayer: Jolt.ObjectLayerFilter;
  private readonly anyShape: Jolt.ShapeFilter;
  private readonly queryLayers: Jolt.ObjectLayerFilterJS;
  private readonly queryBodies: Jolt.BodyFilterJS;
  private queryMask = 0xffffffff;
  private querySensors = false;
  private queryExclude: readonly number[] = [];

  constructor(readonly Jolt: JoltModule) {
    const J = Jolt;
    // Layers. z3d's collision layers are two 32-bit masks per collider (member of, collides
    // with). Jolt gives each body one object layer, so each distinct pair of masks gets two
    // (even: bodies that don't move, odd: bodies that do), kept in Jolt's own tables. Things
    // that don't move never meet each other; otherwise two layers meet when each one's member
    // mask shares a bit with the other's collides-with mask.
    const layers = MAX_LAYER_PAIRS * 2;
    this.pairs = new J.ObjectLayerPairFilterTable(layers);
    const broadPhase = new J.BroadPhaseLayerInterfaceTable(layers, 2);
    const still = new J.BroadPhaseLayer(0);
    const moving = new J.BroadPhaseLayer(1);
    for (let layer = 0; layer < layers; layer++) broadPhase.MapObjectToBroadPhaseLayer(layer, layer & 1 ? moving : still);
    J.destroy(still);
    J.destroy(moving);
    // Jolt works out which broad phase layers a layer meets from the pairs when this table is
    // made: moving layers meet both, still layers only the moving one. Made with every moving
    // layer meeting every layer, which are then taken apart again.
    for (let a = 1; a < layers; a += 2) for (let b = 0; b < layers; b++) this.pairs.EnableCollision(a, b);
    const objectVsBroadPhase = new J.ObjectVsBroadPhaseLayerFilterTable(broadPhase, 2, this.pairs, layers);
    for (let a = 1; a < layers; a += 2) for (let b = 0; b < layers; b++) this.pairs.DisableCollision(a, b);

    const settings = new J.JoltSettings();
    settings.mMaxBodies = MAX_BODIES;
    settings.mMaxBodyPairs = 65536;
    settings.mMaxContactConstraints = MAX_CONTACTS;
    settings.mObjectLayerPairFilter = this.pairs;
    settings.mBroadPhaseLayerInterface = broadPhase;
    settings.mObjectVsBroadPhaseLayerFilter = objectVsBroadPhase;
    this.jolt = new J.JoltInterface(settings);
    J.destroy(settings);
    this.system = this.jolt.GetPhysicsSystem();
    this.bodies = this.system.GetBodyInterface();

    this.v = new J.Vec3(0, 0, 0);
    this.v2 = new J.Vec3(0, 0, 0);
    this.r = new J.RVec3(0, 0, 0);
    this.q = new J.Quat(0, 0, 0, 1);
    this.one = new J.Vec3(1, 1, 1);
    this.zero = new J.RVec3(0, 0, 0);
    this.noBody = new J.BodyID();
    this.ray = new J.RRayCast();
    // A single nearest hit counts triangles' back faces too; "every hit" doesn't (as in Z3D).
    this.raySolid = new J.RayCastSettings();
    this.raySolid.mBackFaceModeTriangles = J.EBackFaceMode_CollideWithBackFaces;
    this.rayFront = new J.RayCastSettings();
    this.rayClosest = new J.CastRayClosestHitCollisionCollector();
    this.rayAll = new J.CastRayAllHitCollisionCollector();
    this.castSettings = new J.ShapeCastSettings();
    this.castClosest = new J.CastShapeClosestHitCollisionCollector();
    this.collideSettings = new J.CollideShapeSettings();
    this.collideAll = new J.CollideShapeAllHitCollisionCollector();
    this.anyBroadPhase = new J.BroadPhaseLayerFilter();
    this.anyLayer = new J.ObjectLayerFilter();
    this.anyShape = new J.ShapeFilter();
    this.queryLayers = new J.ObjectLayerFilterJS();
    this.queryLayers.ShouldCollide = (layer: number) => {
      const combo = this.combos[layer >> 1];
      return combo.kind === LAYER_BODY && (combo.member & this.queryMask) !== 0;
    };
    this.queryBodies = new J.BodyFilterJS();
    this.queryBodies.ShouldCollide = (pointer: number) => {
      const id = J.wrapPointer(pointer, J.BodyID).GetIndexAndSequenceNumber() >>> 0;
      if (this.queryExclude.includes(id)) return false;
      return this.querySensors || !(this.live.get(id)?.sensor ?? false);
    };
    this.queryBodies.ShouldCollideLocked = () => true;

    // Joined bodies don't collide with each other (unless the joint says so): pairs of body
    // indexes, and a group on each such body whose id is its index.
    this.ignoredFilter = new J.GroupFilterJS();
    this.ignoredFilter.AddRef();
    this.ignoredFilter.CanCollide = (pointer1: number, pointer2: number) => {
      if (this.ignored.size === 0) return true;
      const a = J.wrapPointer(pointer1, J.CollisionGroup).GetGroupID() >>> 0;
      const b = J.wrapPointer(pointer2, J.CollisionGroup).GetGroupID() >>> 0;
      if (a === 0xffffffff || b === 0xffffffff) return true;
      return !this.ignored.has(a < b ? `${a}:${b}` : `${b}:${a}`);
    };

    // Contacts, per collider. Jolt reports contacts as removed when a body falls asleep, and
    // added again when it wakes. For z3d a resting ball still touches the floor, so a sleeping
    // body's contacts are kept ("asleep") and only reported ended once the bodies are awake
    // and Jolt didn't find them again.
    this.listener = new J.ContactListenerJS();
    this.listener.OnContactValidate = () => J.ValidateResult_AcceptAllContactsForThisBodyPair;
    this.listener.OnContactAdded = (body1: number, body2: number, manifold: number, settings: number) => {
      const a = J.wrapPointer(body1, J.Body);
      const b = J.wrapPointer(body2, J.Body);
      if (this.mixedFriction) this.averageFriction(a, b, settings);
      const m = J.wrapPointer(manifold, J.ContactManifold);
      const id1 = a.GetID().GetIndexAndSequenceNumber() >>> 0;
      const id2 = b.GetID().GetIndexAndSequenceNumber() >>> 0;
      const raw1 = m.mSubShapeID1.GetValue() >>> 0;
      const raw2 = m.mSubShapeID2.GetValue() >>> 0;
      const key = `${id1}:${raw1}:${id2}:${raw2}`;
      const found = this.known.get(key);
      if (found) {
        // Woke up still touching.
        if (found.asleep) this.asleep--;
        found.asleep = false;
        found.unconfirmed = 0;
        return;
      }
      const sub1 = this.subIndex(id1, raw1);
      const sub2 = this.subIndex(id2, raw2);
      this.known.set(key, { body1: id1, body2: id2, sub1, sub2, asleep: false, unconfirmed: 0 });
      this.events.push({ body1: id1, sub1, body2: id2, sub2, added: true });
    };
    this.listener.OnContactPersisted = (body1: number, body2: number, _manifold: number, settings: number) => {
      if (this.mixedFriction) this.averageFriction(J.wrapPointer(body1, J.Body), J.wrapPointer(body2, J.Body), settings);
    };
    this.listener.OnContactRemoved = (pointer: number) => {
      const pair = J.wrapPointer(pointer, J.SubShapeIDPair);
      const id1 = pair.GetBody1ID().GetIndexAndSequenceNumber() >>> 0;
      const id2 = pair.GetBody2ID().GetIndexAndSequenceNumber() >>> 0;
      const key = `${id1}:${pair.GetSubShapeID1().GetValue() >>> 0}:${id2}:${pair.GetSubShapeID2().GetValue() >>> 0}`;
      const found = this.known.get(key);
      if (!found) return;
      if (this.sleeping(id1) || this.sleeping(id2)) {
        if (!found.asleep) this.asleep++;
        found.asleep = true;
        found.unconfirmed = 0;
        return;
      }
      this.ended(key, found);
    };
    this.system.SetContactListener(this.listener);
  }

  /** Frees the world and everything in it. */
  dispose(): void {
    const J = this.Jolt;
    for (const live of this.live.values()) {
      this.bodies.RemoveBody(live.id);
      this.bodies.DestroyBody(live.id);
    }
    this.live.clear();
    J.destroy(this.jolt);
  }

  // --- Layers ---------------------------------------------------------------------------

  /**
   * The object layer of colliders with these masks: for bodies, or for cloth
   * (`LAYER_CLOTH`, with `moving`) and cloth colliders (`LAYER_CLOTH_COLLIDER`, with
   * `moving`; their masks don't matter).
   */
  layer(member: number, collides: number, moving: boolean, kind: LayerKind = LAYER_BODY): number {
    member >>>= 0;
    collides >>>= 0;
    const key = kind === LAYER_BODY ? `${member}:${collides}` : `${member}:${collides}:${kind}`;
    let combo = this.comboOf.get(key);
    if (combo === undefined) {
      if (this.combos.length >= MAX_LAYER_PAIRS) return moving ? 1 : 0;
      combo = this.combos.length;
      const made: LayerInfo = { member, collides, kind };
      this.combos.push(made);
      this.comboOf.set(key, combo);
      if (member === 0 || kind === LAYER_CLOTH || kind === LAYER_CLOTH_COLLIDER) this.memberless = true;
      for (let other = 0; other <= combo; other++) {
        const o = this.combos[other];
        if (layersMeet(made, o)) {
          this.pairs.EnableCollision(combo * 2 + 1, other * 2 + 1);
          this.pairs.EnableCollision(combo * 2 + 1, other * 2);
          this.pairs.EnableCollision(combo * 2, other * 2 + 1);
        }
      }
    }
    return combo * 2 + (moving ? 1 : 0);
  }

  /** Whether the game's colliders have more different layer pairs than fit (`MAX_LAYER_PAIRS`). */
  layersFull(member: number, collides: number): boolean {
    return this.combos.length >= MAX_LAYER_PAIRS && !this.comboOf.has(`${member >>> 0}:${collides >>> 0}`);
  }

  // --- Shapes. Each is the caller's to release (`release`). -----------------------------

  private make(settings: Jolt.ShapeSettings): Jolt.Shape {
    const result = settings.Create();
    if (result.HasError()) {
      const message = result.GetError().c_str();
      result.Clear();
      this.Jolt.destroy(settings);
      throw new Error(message);
    }
    const shape = result.Get();
    shape.AddRef();
    result.Clear();
    this.Jolt.destroy(settings);
    return shape;
  }

  release(shape: Jolt.Shape): void {
    shape.Release();
  }

  sphere(radius: number, density: number): Jolt.Shape {
    const settings = new this.Jolt.SphereShapeSettings(radius);
    settings.mDensity = density;
    return this.make(settings);
  }

  cuboid(hx: number, hy: number, hz: number, density: number): Jolt.Shape {
    this.v.Set(hx, hy, hz);
    const settings = new this.Jolt.BoxShapeSettings(this.v, Math.min(DEFAULT_CONVEX_RADIUS, hx, hy, hz));
    settings.mDensity = density;
    return this.make(settings);
  }

  capsule(halfLength: number, radius: number, density: number): Jolt.Shape {
    const settings = new this.Jolt.CapsuleShapeSettings(halfLength, radius);
    settings.mDensity = density;
    return this.make(settings);
  }

  cylinder(halfHeight: number, radius: number, density: number): Jolt.Shape {
    const settings = new this.Jolt.CylinderShapeSettings(halfHeight, radius, Math.min(DEFAULT_CONVEX_RADIUS, halfHeight, radius));
    settings.mDensity = density;
    return this.make(settings);
  }

  /** The smallest convex shape around `points` (x, y, z after each other). */
  convexHull(points: ArrayLike<number>, density: number): Jolt.Shape {
    const settings = new this.Jolt.ConvexHullShapeSettings();
    const list = settings.mPoints;
    const count = Math.floor(points.length / 3);
    list.reserve(count);
    for (let i = 0; i < count; i++) {
      this.v.Set(points[i * 3], points[i * 3 + 1], points[i * 3 + 2]);
      list.push_back(this.v);
    }
    settings.mDensity = density;
    return this.make(settings);
  }

  /** Triangles: `vertices` x, y, z after each other, `indices` three to a triangle. */
  mesh(vertices: ArrayLike<number>, indices: ArrayLike<number>): Jolt.Shape {
    const J = this.Jolt;
    const list = new J.VertexList();
    const count = Math.floor(vertices.length / 3);
    list.reserve(count);
    const vertex = new J.Float3(0, 0, 0);
    for (let i = 0; i < count; i++) {
      vertex.x = vertices[i * 3];
      vertex.y = vertices[i * 3 + 1];
      vertex.z = vertices[i * 3 + 2];
      list.push_back(vertex);
    }
    const triangles = new J.IndexedTriangleList();
    const triangleCount = Math.floor(indices.length / 3);
    triangles.reserve(triangleCount);
    const triangle = new J.IndexedTriangle(0, 0, 0, 0);
    const corner = triangle as unknown as { set_mIdx(index: number, value: number): void };
    for (let i = 0; i < triangleCount; i++) {
      corner.set_mIdx(0, indices[i * 3]);
      corner.set_mIdx(1, indices[i * 3 + 1]);
      corner.set_mIdx(2, indices[i * 3 + 2]);
      triangles.push_back(triangle);
    }
    const materials = new J.PhysicsMaterialList();
    const settings = new J.MeshShapeSettings(list, triangles, materials);
    J.destroy(vertex);
    J.destroy(triangle);
    J.destroy(list);
    J.destroy(triangles);
    J.destroy(materials);
    return this.make(settings);
  }

  /**
   * Ground from a grid of heights: `columns` samples along X by `rows` along Z, row after row,
   * `sx` and `sz` apart, heights times `sy`, the grid centred in X and Z. A hole takes away
   * every triangle it's a corner of (Jolt's "no collision" height). Jolt splits each square
   * along the diagonal from sample (x, y) to (x + 1, y + 1), as z3d does. Jolt's grid is
   * square and at least 4 samples a side, so a grid that isn't is padded with holes on its +X
   * or +Z side; nothing is resampled.
   */
  heightfield(heights: ArrayLike<number>, holes: ArrayLike<number | boolean>, columns: number, rows: number, sx: number, sy: number, sz: number): Jolt.Shape {
    const J = this.Jolt;
    const n = Math.max(columns, rows, 4);
    const settings = new J.HeightFieldShapeSettings();
    settings.mSampleCount = n;
    this.v.Set(-0.5 * (columns - 1) * sx, 0, -0.5 * (rows - 1) * sz);
    settings.mOffset = this.v;
    this.v.Set(sx, sy, sz);
    settings.mScale = this.v;
    // Jolt stores heights as steps of a 65535th of the height range; 16 bits keeps every step.
    settings.mBitsPerSample = 16;
    settings.mHeightSamples.resize(n * n);
    const samples = new Float32Array(J.HEAPF32.buffer, J.getPointer(settings.mHeightSamples.data()), n * n);
    samples.fill(FLT_MAX);
    const holed = holes.length !== 0;
    for (let row = 0; row < rows; row++) {
      for (let column = 0; column < columns; column++) {
        const i = row * columns + column;
        if (!holed || !holes[i]) samples[row * n + column] = heights[i];
      }
    }
    return this.make(settings);
  }

  scaled(shape: Jolt.Shape, sx: number, sy: number, sz: number): Jolt.Shape {
    this.v.Set(sx, sy, sz);
    const scaled = new this.Jolt.ScaledShape(shape, this.v);
    scaled.AddRef();
    return scaled;
  }

  /** A shape made of several, each placed in the body's space. The parts' order is their collider index in contacts and hits. */
  compound(parts: readonly { shape: Jolt.Shape; position: Triple; rotation: Quad }[]): Jolt.Shape {
    const settings = new this.Jolt.StaticCompoundShapeSettings();
    for (const part of parts) {
      this.v.Set(part.position[0], part.position[1], part.position[2]);
      this.setQuat(part.rotation);
      settings.AddShapeShape(this.v, this.q, part.shape, 0);
    }
    return this.make(settings);
  }

  private setQuat(rotation: Quad): void {
    const length = Math.hypot(rotation[0], rotation[1], rotation[2], rotation[3]) || 1;
    this.q.Set(rotation[0] / length, rotation[1] / length, rotation[2] / length, rotation[3] / length);
  }

  // --- The world ------------------------------------------------------------------------

  setGravity(x: number, y: number, z: number): void {
    this.v.Set(x, y, z);
    this.system.SetGravity(this.v);
  }

  optimize(): void {
    this.system.OptimizeBroadPhase();
  }

  /** One step of `dt` seconds. */
  step(dt: number): void {
    this.jolt.Step(dt, 1);
    // Contacts kept for sleeping bodies whose bodies are awake again but that Jolt hasn't
    // found again for two steps have ended.
    if (this.asleep > 0) {
      for (const [key, known] of this.known) {
        if (!known.asleep) continue;
        const a = this.live.get(known.body1);
        const b = this.live.get(known.body2);
        const gone = !a || !b;
        const awake = (a?.body.IsActive() ?? false) || (b?.body.IsActive() ?? false);
        if (gone || (awake && ++known.unconfirmed >= 2)) this.ended(key, known);
      }
    }
  }

  /** Contacts that started or ended since the last call, in an order that's the same for the same steps. */
  contactEvents(): ContactEvent[] {
    const events = this.events;
    this.events = [];
    events.sort((a, b) => a.body1 - b.body1 || a.sub1 - b.sub1 || a.body2 - b.body2 || a.sub2 - b.sub2 || Number(a.added) - Number(b.added));
    return events;
  }

  private ended(key: string, known: Known): void {
    if (known.asleep) this.asleep--;
    this.known.delete(key);
    this.events.push({ body1: known.body1, sub1: known.sub1, body2: known.body2, sub2: known.sub2, added: false });
  }

  /** A moving body that's asleep (static bodies are never active, nor asleep). */
  private sleeping(id: number): boolean {
    const live = this.live.get(id);
    return live !== undefined && live.motion !== STATIC && !live.body.IsActive();
  }

  /** Which of a body's colliders a sub-shape id is: a compound shape's ids start with its part's index. */
  private subIndex(id: number, raw: number): number {
    const bits = this.live.get(id)?.subBits ?? 0;
    return bits === 0 ? 0 : raw & ((1 << bits) - 1);
  }

  // Two touching bodies use the average of their friction (z3d's rule on every engine);
  // restitution keeps Jolt's default, the larger of the two (also z3d's rule). Jolt's own
  // friction rule gives the same for two bodies with the same friction.
  private averageFriction(a: Jolt.Body, b: Jolt.Body, settings: number): void {
    const f1 = a.GetFriction();
    const f2 = b.GetFriction();
    if (f1 !== f2) this.Jolt.wrapPointer(settings, this.Jolt.ContactSettings).mCombinedFriction = 0.5 * (f1 + f2);
  }

  private register(id: number, body: Jolt.Body, motion: Motion, sensor: boolean, parts: number): void {
    const friction = body.GetFriction();
    this.live.set(id, { body, id: body.GetID(), motion, friction, sensor, subBits: parts > 1 ? 32 - Math.clz32(parts - 1) : 0 });
    this.frictions.set(friction, (this.frictions.get(friction) ?? 0) + 1);
    this.mixedFriction = this.frictions.size > 1;
  }

  private unregister(id: number): void {
    const live = this.live.get(id);
    if (!live) return;
    this.live.delete(id);
    const left = (this.frictions.get(live.friction) ?? 1) - 1;
    if (left <= 0) this.frictions.delete(live.friction);
    else this.frictions.set(live.friction, left);
    this.mixedFriction = this.frictions.size > 1;
    // Its index can be used again: forget the pairs it was in.
    const index = id & INDEX_MASK;
    for (const pair of this.ignored) {
      const [a, b] = pair.split(":");
      if (Number(a) === index || Number(b) === index) this.ignored.delete(pair);
    }
  }

  // --- Bodies. Ids are Jolt's (index and sequence number). ------------------------------

  /** Adds a body. `parts`: how many colliders its shape is made of (more than one: a compound). Returns `NO_BODY` when the world is full. */
  addBody(shape: Jolt.Shape, s: BodySettings, parts: number): number {
    const J = this.Jolt;
    const motion = s.motion === DYNAMIC ? J.EMotionType_Dynamic : s.motion === KINEMATIC ? J.EMotionType_Kinematic : J.EMotionType_Static;
    const moving = s.motion !== STATIC;
    this.r.Set(s.position[0], s.position[1], s.position[2]);
    this.setQuat(s.rotation);
    const settings = new J.BodyCreationSettings(shape, this.r, this.q, motion, this.layer(s.member, s.collides, moving));
    settings.mIsSensor = s.sensor;
    settings.mMotionQuality = s.ccd ? J.EMotionQuality_LinearCast : J.EMotionQuality_Discrete;
    settings.mAllowedDOFs = s.allowedDofs;
    settings.mFriction = s.friction;
    settings.mRestitution = s.restitution;
    settings.mGravityFactor = s.gravityScale;
    settings.mLinearDamping = s.linearDamping;
    settings.mAngularDamping = s.angularDamping;
    this.v.Set(s.linear[0], s.linear[1], s.linear[2]);
    settings.mLinearVelocity = this.v;
    this.v.Set(s.angular[0], s.angular[1], s.angular[2]);
    settings.mAngularVelocity = this.v;
    if (s.mass > 0) {
      settings.mOverrideMassProperties = J.EOverrideMassProperties_CalculateInertia;
      settings.mMassPropertiesOverride.mMass = s.mass;
    }
    // Kinematic bodies can sense static ones, like dynamic bodies can.
    settings.mCollideKinematicVsNonDynamic = s.sensor;
    const body = this.bodies.CreateBody(settings);
    J.destroy(settings);
    if (J.getPointer(body) === 0) return NO_BODY;
    const id = body.GetID().GetIndexAndSequenceNumber() >>> 0;
    this.bodies.AddBody(body.GetID(), moving ? J.EActivation_Activate : J.EActivation_DontActivate);
    this.register(id, body, s.motion, s.sensor, parts);
    return id;
  }

  removeBody(id: number): void {
    const live = this.live.get(id);
    if (!live) return;
    this.unregister(id);
    this.bodies.RemoveBody(live.id);
    this.bodies.DestroyBody(live.id);
  }

  /** Jolt's own body for an id (its `Jolt.Body`), while it's in the world. */
  body(id: number): Jolt.Body | undefined {
    return this.live.get(id)?.body;
  }

  /** Jolt's own id object for an id, while its body is in the world. */
  bodyId(id: number): Jolt.BodyID | undefined {
    return this.live.get(id)?.id;
  }

  isActive(id: number): boolean {
    return this.live.get(id)?.body.IsActive() ?? false;
  }

  setTransform(id: number, position: Triple, rotation: Quad): void {
    const live = this.live.get(id);
    if (!live) return;
    this.r.Set(position[0], position[1], position[2]);
    this.setQuat(rotation);
    this.bodies.SetPositionAndRotation(live.id, this.r, this.q, this.Jolt.EActivation_Activate);
  }

  setVelocity(id: number, linear: Triple, angular: Triple): void {
    const live = this.live.get(id);
    if (!live) return;
    this.v.Set(linear[0], linear[1], linear[2]);
    this.v2.Set(angular[0], angular[1], angular[2]);
    this.bodies.SetLinearAndAngularVelocity(live.id, this.v, this.v2);
  }

  addForce(id: number, force: Triple, torque: Triple): void {
    const live = this.live.get(id);
    if (!live) return;
    this.v.Set(force[0], force[1], force[2]);
    this.v2.Set(torque[0], torque[1], torque[2]);
    this.bodies.AddForceAndTorque(live.id, this.v, this.v2, this.Jolt.EActivation_Activate);
  }

  /** `point` (world space) may be null: the centre of mass. */
  addImpulse(id: number, impulse: Triple, point: Triple | null, angular: Triple): void {
    const live = this.live.get(id);
    if (!live) return;
    this.v.Set(impulse[0], impulse[1], impulse[2]);
    if (point) {
      this.r.Set(point[0], point[1], point[2]);
      this.bodies.AddImpulse(live.id, this.v, this.r);
    } else {
      this.bodies.AddImpulse(live.id, this.v);
    }
    this.v.Set(angular[0], angular[1], angular[2]);
    this.bodies.AddAngularImpulse(live.id, this.v);
  }

  /** A body's place and velocities into `out`: position (3), rotation (4), linear (3), angular (3). */
  state(id: number, out: Float64Array | number[]): boolean {
    const live = this.live.get(id);
    if (!live) return false;
    const body = live.body;
    const p = body.GetPosition();
    out[0] = p.GetX();
    out[1] = p.GetY();
    out[2] = p.GetZ();
    const q = body.GetRotation();
    out[3] = q.GetX();
    out[4] = q.GetY();
    out[5] = q.GetZ();
    out[6] = q.GetW();
    if (live.motion === STATIC) {
      out[7] = out[8] = out[9] = out[10] = out[11] = out[12] = 0;
      return true;
    }
    const l = body.GetLinearVelocity();
    out[7] = l.GetX();
    out[8] = l.GetY();
    out[9] = l.GetZ();
    const a = body.GetAngularVelocity();
    out[10] = a.GetX();
    out[11] = a.GetY();
    out[12] = a.GetZ();
    return true;
  }

  // --- Questions. `direction` has the ray's (or cast's) length. -------------------------

  private filters(filter: QueryFilter): Jolt.ObjectLayerFilter {
    this.queryMask = filter.layers >>> 0;
    this.querySensors = filter.includeSensors;
    this.queryExclude = filter.exclude;
    return this.queryMask === 0xffffffff && !this.memberless ? this.anyLayer : this.queryLayers;
  }

  private rayHit(result: Jolt.RayCastResult, length: number): Hit | null {
    const id = result.mBodyID.GetIndexAndSequenceNumber() >>> 0;
    const live = this.live.get(id);
    if (!live) return null;
    const fraction = result.mFraction;
    const at = this.ray.GetPointOnRay(fraction);
    const point: [number, number, number] = [at.GetX(), at.GetY(), at.GetZ()];
    const sub = result.mSubShapeID2;
    const hit: Hit = { body: id, sub: this.subIndex(id, sub.GetValue() >>> 0), distance: Math.fround(fraction * length), point, normal: [0, 0, 0] };
    this.r.Set(point[0], point[1], point[2]);
    const normal = live.body.GetWorldSpaceSurfaceNormal(sub, this.r);
    hit.normal = [normal.GetX(), normal.GetY(), normal.GetZ()];
    return hit;
  }

  private aim(origin: Triple, direction: Triple): number {
    this.r.Set(origin[0], origin[1], origin[2]);
    this.ray.mOrigin = this.r;
    this.v.Set(direction[0], direction[1], direction[2]);
    this.ray.mDirection = this.v;
    return Math.fround(Math.hypot(Math.fround(direction[0]), Math.fround(direction[1]), Math.fround(direction[2])));
  }

  /** The first thing a ray hits. */
  castRay(origin: Triple, direction: Triple, filter: QueryFilter): Hit | null {
    const length = this.aim(origin, direction);
    const layers = this.filters(filter);
    this.rayClosest.Reset();
    this.system.GetNarrowPhaseQuery().CastRay(this.ray, this.raySolid, this.rayClosest, this.anyBroadPhase, layers, this.queryBodies, this.anyShape);
    if (!this.rayClosest.HadHit()) return null;
    return this.rayHit(this.rayClosest.mHit, length);
  }

  /** Everything a ray hits, nearest first. */
  castRayAll(origin: Triple, direction: Triple, filter: QueryFilter): Hit[] {
    const length = this.aim(origin, direction);
    const layers = this.filters(filter);
    this.rayAll.Reset();
    this.system.GetNarrowPhaseQuery().CastRay(this.ray, this.rayFront, this.rayAll, this.anyBroadPhase, layers, this.queryBodies, this.anyShape);
    this.rayAll.Sort();
    const hits: Hit[] = [];
    const found = this.rayAll.mHits;
    const count = found.size();
    for (let i = 0; i < count; i++) {
      const hit = this.rayHit(found.at(i), length);
      if (hit) hits.push(hit);
    }
    found.clear();
    return hits;
  }

  /** Where a shape moving from `position` along `direction` first touches something. */
  castShape(shape: Jolt.Shape, position: Triple, rotation: Quad, direction: Triple, filter: QueryFilter): Hit | null {
    const J = this.Jolt;
    this.r.Set(position[0], position[1], position[2]);
    this.setQuat(rotation);
    const start = J.RMat44.prototype.sRotationTranslation(this.q, this.r).PreTranslated(shape.GetCenterOfMass());
    this.v.Set(direction[0], direction[1], direction[2]);
    const cast = new J.RShapeCast(shape, this.one, start, this.v);
    const layers = this.filters(filter);
    this.castClosest.Reset();
    this.system.GetNarrowPhaseQuery().CastShape(cast, this.castSettings, this.zero, this.castClosest, this.anyBroadPhase, layers, this.queryBodies, this.anyShape);
    J.destroy(cast);
    if (!this.castClosest.HadHit()) return null;
    const result = this.castClosest.mHit;
    const id = result.mBodyID2.GetIndexAndSequenceNumber() >>> 0;
    const at = result.mContactPointOn2;
    const point: [number, number, number] = [at.GetX(), at.GetY(), at.GetZ()];
    const axis = result.mPenetrationAxis;
    const [ax, ay, az] = [axis.GetX(), axis.GetY(), axis.GetZ()];
    const size = Math.hypot(ax, ay, az);
    const length = Math.fround(Math.hypot(Math.fround(direction[0]), Math.fround(direction[1]), Math.fround(direction[2])));
    return {
      body: id,
      sub: this.subIndex(id, result.mSubShapeID2.GetValue() >>> 0),
      distance: Math.fround(result.mFraction * length),
      point,
      normal: size * size <= 1e-12 ? [0, 0, 0] : [Math.fround(-ax / size), Math.fround(-ay / size), Math.fround(-az / size)],
    };
  }

  /** The bodies' colliders overlapping a shape placed at `position`. */
  overlaps(shape: Jolt.Shape, position: Triple, rotation: Quad, filter: QueryFilter): { body: number; sub: number }[] {
    const J = this.Jolt;
    this.r.Set(position[0], position[1], position[2]);
    this.setQuat(rotation);
    const transform = J.RMat44.prototype.sRotationTranslation(this.q, this.r).PreTranslated(shape.GetCenterOfMass());
    const layers = this.filters(filter);
    this.collideAll.Reset();
    this.system.GetNarrowPhaseQuery().CollideShape(shape, this.one, transform, this.collideSettings, this.zero, this.collideAll, this.anyBroadPhase, layers, this.queryBodies, this.anyShape);
    const found = this.collideAll.mHits;
    const count = found.size();
    const hits: { body: number; sub: number }[] = [];
    for (let i = 0; i < count; i++) {
      const result = found.at(i);
      const id = result.mBodyID2.GetIndexAndSequenceNumber() >>> 0;
      hits.push({ body: id, sub: this.subIndex(id, result.mSubShapeID2.GetValue() >>> 0) });
    }
    found.clear();
    return hits;
  }

  // --- Joints. `body1` may be `NO_BODY`: the world. -------------------------------------

  private setIgnored(body1: number, body2: number, ignore: boolean): void {
    if (body1 === NO_BODY || body2 === NO_BODY) return;
    const a = body1 & INDEX_MASK;
    const b = body2 & INDEX_MASK;
    const key = a < b ? `${a}:${b}` : `${b}:${a}`;
    if (!ignore) {
      this.ignored.delete(key);
      return;
    }
    this.ignored.add(key);
    for (const id of [body1, body2]) {
      const live = this.live.get(id);
      const group = new this.Jolt.CollisionGroup(this.ignoredFilter, id & INDEX_MASK, 0);
      if (live) {
        this.bodies.SetCollisionGroup(live.id, group);
      } else {
        // A body made outside this class (a cloth's soft body).
        const other = new this.Jolt.BodyID(id);
        if (this.bodies.IsAdded(other)) this.bodies.SetCollisionGroup(other, group);
        this.Jolt.destroy(other);
      }
      this.Jolt.destroy(group);
    }
  }

  /**
   * Makes two bodies pass through each other (`ignore`), or collide again. Also for bodies
   * made on Jolt directly, such as a cloth's soft body and the body that wears it. Forgotten
   * when one of this class's bodies in the pair is removed.
   */
  ignorePair(body1: number, body2: number, ignore: boolean): void {
    this.setIgnored(body1, body2, ignore);
  }

  /** Adds a joint. Returns null if a body isn't there. */
  addJoint(body1: number, body2: number, s: JointSettings): MadeJoint | null {
    const J = this.Jolt;
    const second = this.live.get(body2);
    const first = body1 === NO_BODY ? null : this.live.get(body1);
    if (!second || first === undefined) return null;
    const point = (target: Jolt.RVec3, value: Triple) => target.Set(value[0], value[1], value[2]);
    const axis = (target: Jolt.Vec3, value: Triple) => target.Set(value[0], value[1], value[2]);
    const motor = (settings: Jolt.MotorSettings) => {
      settings.mSpringSettings.mFrequency = 5;
      settings.mSpringSettings.mDamping = 1;
      settings.mMinForceLimit = -s.maxForce;
      settings.mMaxForceLimit = s.maxForce;
      settings.mMinTorqueLimit = -s.maxForce;
      settings.mMaxTorqueLimit = s.maxForce;
    };
    let settings: Jolt.TwoBodyConstraintSettings;
    if (s.kind === 1) {
      const hinge = new J.HingeConstraintSettings();
      point(hinge.mPoint1, s.point1);
      point(hinge.mPoint2, s.point2);
      axis(hinge.mHingeAxis1, s.axis1);
      axis(hinge.mNormalAxis1, s.normal1);
      axis(hinge.mHingeAxis2, s.axis2);
      axis(hinge.mNormalAxis2, s.normal2);
      if (s.hasLimits) {
        // Jolt's hinge limits include the starting angle (0).
        hinge.mLimitsMin = Math.min(Math.max(s.limitMin, -Math.PI), 0);
        hinge.mLimitsMax = Math.min(Math.max(s.limitMax, 0), Math.PI);
      }
      motor(hinge.mMotorSettings);
      settings = hinge;
    } else if (s.kind === 2) {
      const slider = new J.SliderConstraintSettings();
      point(slider.mPoint1, s.point1);
      point(slider.mPoint2, s.point2);
      axis(slider.mSliderAxis1, s.axis1);
      axis(slider.mNormalAxis1, s.normal1);
      axis(slider.mSliderAxis2, s.axis2);
      axis(slider.mNormalAxis2, s.normal2);
      if (s.hasLimits) {
        slider.mLimitsMin = Math.min(s.limitMin, 0);
        slider.mLimitsMax = Math.max(s.limitMax, 0);
      }
      motor(slider.mMotorSettings);
      settings = slider;
    } else if (s.kind === 3) {
      const ball = new J.PointConstraintSettings();
      point(ball.mPoint1, s.point1);
      point(ball.mPoint2, s.point2);
      settings = ball;
    } else if (s.kind === 4) {
      const distance = new J.DistanceConstraintSettings();
      point(distance.mPoint1, s.point1);
      point(distance.mPoint2, s.point2);
      distance.mMinDistance = s.limitMin;
      distance.mMaxDistance = s.limitMax;
      settings = distance;
    } else {
      const fixed = new J.FixedConstraintSettings();
      point(fixed.mPoint1, s.point1);
      point(fixed.mPoint2, s.point2);
      axis(fixed.mAxisX1, s.normal1);
      axis(fixed.mAxisY1, s.axis1);
      axis(fixed.mAxisX2, s.normal2);
      axis(fixed.mAxisY2, s.axis2);
      settings = fixed;
    }
    // A motor pushing against limits: more solver passes, so the limits hold.
    if (s.hasLimits && s.motor !== 0) {
      settings.mNumVelocityStepsOverride = 30;
      settings.mNumPositionStepsOverride = 10;
    }
    const made = this.bodies.CreateConstraint(settings, first ? first.id : this.noBody, second.id);
    J.destroy(settings);
    if (J.getPointer(made) === 0) return null;
    made.AddRef();
    this.system.AddConstraint(made);
    if (s.motor !== 0) {
      const state = s.motor === 1 ? J.EMotorState_Velocity : J.EMotorState_Position;
      if (s.kind === 1) {
        const hinge = J.castObject(made, J.HingeConstraint);
        hinge.SetMotorState(state);
        if (s.motor === 1) hinge.SetTargetAngularVelocity(s.motorTarget);
        else hinge.SetTargetAngle(s.motorTarget);
      } else if (s.kind === 2) {
        const slider = J.castObject(made, J.SliderConstraint);
        slider.SetMotorState(state);
        if (s.motor === 1) slider.SetTargetVelocity(s.motorTarget);
        else slider.SetTargetPosition(s.motorTarget);
      }
    }
    const joint: MadeJoint = { constraint: made, body1, body2, ignoring: !s.collide };
    if (joint.ignoring) this.setIgnored(body1, body2, true);
    this.bodies.ActivateConstraint(made);
    return joint;
  }

  removeJoint(joint: MadeJoint): void {
    // Bodies a joint held still may be asleep: wake them, so they move on their own again.
    this.bodies.ActivateConstraint(joint.constraint);
    this.system.RemoveConstraint(joint.constraint);
    if (joint.ignoring) this.setIgnored(joint.body1, joint.body2, false);
    joint.constraint.Release();
  }

  // --- Characters: Jolt's CharacterVirtual, with an inner body so queries and other bodies
  // see it. Updated between steps, one at a time. ----------------------------------------

  addCharacter(shape: Jolt.Shape, s: CharacterSettings, parts: number): MadeCharacter {
    const J = this.Jolt;
    const layer = this.layer(s.member, s.collides, true);
    // What the character itself looks for: what its layer meets, never cloth.
    const looking = this.layer(s.member, s.collides, true, LAYER_CHARACTER);
    const settings = new J.CharacterVirtualSettings();
    settings.mShape = shape;
    this.v.Set(s.up[0], s.up[1], s.up[2]);
    settings.mUp = this.v;
    settings.mMaxSlopeAngle = s.maxSlope;
    settings.mMaxStrength = s.maxStrength;
    settings.mMass = s.mass;
    settings.mInnerBodyShape = shape;
    settings.mInnerBodyLayer = layer;
    this.r.Set(s.position[0], s.position[1], s.position[2]);
    this.setQuat(s.rotation);
    const character = new J.CharacterVirtual(settings, this.r, this.q, this.system);
    character.AddRef();
    J.destroy(settings);
    const innerId = character.GetInnerBodyID();
    const inner = innerId.GetIndexAndSequenceNumber() >>> 0;
    const body = this.system.GetBodyLockInterfaceNoLock().TryGetBody(innerId);
    this.register(inner, body, KINEMATIC, false, parts);
    const update = new J.ExtendedUpdateSettings();
    this.v.Set(-s.up[0] * s.snapDown, -s.up[1] * s.snapDown, -s.up[2] * s.snapDown);
    update.mStickToFloorStepDown = this.v;
    this.v.Set(s.up[0] * s.stepHeight, s.up[1] * s.stepHeight, s.up[2] * s.stepHeight);
    update.mWalkStairsStepUp = this.v;
    return {
      character,
      inner,
      layer,
      update,
      broadPhase: new J.DefaultBroadPhaseLayerFilter(this.jolt.GetObjectVsBroadPhaseLayerFilter(), looking),
      layers: new J.DefaultObjectLayerFilter(this.jolt.GetObjectLayerPairFilter(), looking),
      itself: new J.IgnoreSingleBodyFilter(this.live.get(inner)!.id),
    };
  }

  removeCharacter(made: MadeCharacter): void {
    const J = this.Jolt;
    this.unregister(made.inner);
    J.destroy(made.update);
    J.destroy(made.broadPhase);
    J.destroy(made.layers);
    J.destroy(made.itself);
    made.character.Release();
  }

  setCharacterPosition(made: MadeCharacter, position: Triple): void {
    this.r.Set(position[0], position[1], position[2]);
    made.character.SetPosition(this.r);
  }

  /** Moves a character for one step at `velocity`; `gravity` presses it on what it stands on. */
  updateCharacter(made: MadeCharacter, dt: number, velocity: Triple, gravity: Triple, out: CharacterResult): void {
    const character = made.character;
    this.v.Set(velocity[0], velocity[1], velocity[2]);
    character.SetLinearVelocity(this.v);
    this.v.Set(gravity[0], gravity[1], gravity[2]);
    character.ExtendedUpdate(dt, this.v, made.update, made.broadPhase, made.layers, made.itself, this.anyShape, this.jolt.GetTempAllocator());
    const position = character.GetPosition();
    out.position[0] = position.GetX();
    out.position[1] = position.GetY();
    out.position[2] = position.GetZ();
    const normal = character.GetGroundNormal();
    out.groundNormal[0] = normal.GetX();
    out.groundNormal[1] = normal.GetY();
    out.groundNormal[2] = normal.GetZ();
    out.groundState = character.GetGroundState();
    out.groundBody = character.GetGroundBodyID().GetIndexAndSequenceNumber() >>> 0;
  }
}
