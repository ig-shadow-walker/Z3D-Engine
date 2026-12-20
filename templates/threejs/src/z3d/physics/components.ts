// z3d's runtime for three.js games: physics components. The same components, with the same
// fields, as Z3D's physics, kept in `userData` so `z3d query`, `z3d describe` and playtests
// see them. The functions here add them; physics (index.ts) reads them every step, so
// changing one in place (or with `z3d set --live`) changes the body.
//
// This file doesn't load the physics engine: terrain and navigation read colliders through it.

import * as THREE from "three/webgpu";
import { component } from "../world";

export interface XYZ {
  x: number;
  y: number;
  z: number;
}

/** A vector as the functions here take it: a `THREE.Vector3` (or any `{ x, y, z }`), or `[x, y, z]`. */
export type Vec3Like = XYZ | readonly [number, number, number];

/** Turns a `Vec3Like` into a `THREE.Vector3` (a vector is kept as it is). */
export function vec3(value: Vec3Like | undefined, fallback: readonly [number, number, number] = [0, 0, 0]): THREE.Vector3 {
  if (value === undefined) return new THREE.Vector3(fallback[0], fallback[1], fallback[2]);
  if (value instanceof THREE.Vector3) return value;
  if (Array.isArray(value)) return new THREE.Vector3(Number(value[0] ?? 0), Number(value[1] ?? 0), Number(value[2] ?? 0));
  const v = value as XYZ;
  return new THREE.Vector3(Number(v.x ?? 0), Number(v.y ?? 0), Number(v.z ?? 0));
}

// ---------------------------------------------------------------------------------------
// Bodies

/**
 * What physics does with an object (the `RigidBody` component). "Dynamic": moved by gravity,
 * forces and collisions. "Static": never moves (floors, walls); moving it teleports it.
 * "Kinematic": moves only as its velocity says, pushing dynamic bodies but never pushed
 * (moving platforms, doors).
 */
export type RigidBody = "Dynamic" | "Static" | "Kinematic";

/** A component holding one number (`Mass`, `Friction`...): `{ 0: value }`, as `Mass(2.0)` in Z3D. */
export interface Scalar {
  0: number;
}

/** Stops a body moving along or turning around some axes (the `LockedAxes` component). */
export interface LockedAxes {
  translate_x: boolean;
  translate_y: boolean;
  translate_z: boolean;
  rotate_x: boolean;
  rotate_y: boolean;
  rotate_z: boolean;
}

export interface BodyOptions {
  /** Kilograms, in place of the mass its colliders' sizes and densities give it. */
  mass?: number;
  /** How much gravity pulls it: 1 normal, 0 floats. */
  gravityScale?: number;
  /** Slows its movement over time, like air resistance. Default 0. */
  linearDamping?: number;
  /** Slows its turning over time. Default 0. */
  angularDamping?: number;
  /** Axes it can't move along or turn around: `{ rotate_x: true, rotate_z: true }`. */
  lockedAxes?: Partial<LockedAxes>;
  /** Checked along its whole path each step, so a fast, small body can't pass through thin walls. */
  ccd?: boolean;
  /** Where it starts moving, in length units a second. */
  velocity?: Vec3Like;
  /** How it starts turning, in radians a second around each axis. */
  angularVelocity?: Vec3Like;
}

/**
 * Makes `object` a body that physics moves. It needs a collider (on it or on its children)
 * to touch anything. Its `LinearVelocity` and `AngularVelocity` are kept up to date every
 * step; write them to set it moving.
 */
export function rigidBody(object: THREE.Object3D, kind: RigidBody = "Dynamic", options: BodyOptions = {}): void {
  object.userData.RigidBody = kind;
  const linear = linearVelocity(object);
  const angular = angularVelocity(object);
  if (options.velocity !== undefined) linear.copy(vec3(options.velocity));
  if (options.angularVelocity !== undefined) angular.copy(vec3(options.angularVelocity));
  if (options.mass !== undefined) mass(object, options.mass);
  if (options.gravityScale !== undefined) gravityScale(object, options.gravityScale);
  if (options.linearDamping !== undefined) linearDamping(object, options.linearDamping);
  if (options.angularDamping !== undefined) angularDamping(object, options.angularDamping);
  if (options.lockedAxes !== undefined) lockedAxes(object, options.lockedAxes);
  if (options.ccd !== undefined) ccd(object, options.ccd);
}

/** The body's `LinearVelocity` (made if it has none): length units a second. */
export function linearVelocity(object: THREE.Object3D): THREE.Vector3 {
  return vectorComponent(object, "LinearVelocity");
}

/** The body's `AngularVelocity` (made if it has none): radians a second around each axis. */
export function angularVelocity(object: THREE.Object3D): THREE.Vector3 {
  return vectorComponent(object, "AngularVelocity");
}

/** A force pushing the body every step, in newtons (the `ConstantForce` component), until changed or deleted. */
export function constantForce(object: THREE.Object3D, force?: Vec3Like): THREE.Vector3 {
  const v = vectorComponent(object, "ConstantForce");
  if (force !== undefined) v.copy(vec3(force));
  return v;
}

/** A torque turning the body every step (the `ConstantTorque` component), until changed or deleted. */
export function constantTorque(object: THREE.Object3D, torque?: Vec3Like): THREE.Vector3 {
  const v = vectorComponent(object, "ConstantTorque");
  if (torque !== undefined) v.copy(vec3(torque));
  return v;
}

function vectorComponent(object: THREE.Object3D, name: string): THREE.Vector3 {
  const found = object.userData[name] as XYZ | undefined;
  if (found instanceof THREE.Vector3) return found;
  const made = found ? new THREE.Vector3(Number(found.x ?? 0), Number(found.y ?? 0), Number(found.z ?? 0)) : new THREE.Vector3();
  object.userData[name] = made;
  return made;
}

function scalar(object: THREE.Object3D, name: string, value: number): void {
  const found = object.userData[name] as Scalar | undefined;
  if (found && typeof found === "object") found[0] = value;
  else component(object, name, { 0: value });
}

/** The body's mass in kilograms, in place of the mass its colliders' sizes and `Density` give it. */
export function mass(object: THREE.Object3D, kilograms: number): void {
  scalar(object, "Mass", kilograms);
}

/** How heavy a collider is for its size: kilograms per cubic metre. Default 1. */
export function density(object: THREE.Object3D, value: number): void {
  scalar(object, "Density", value);
}

/** How much a collider grips what it slides on: 0 is ice, 1 is rubber. Default 0.5. Two touching colliders use the average. */
export function friction(object: THREE.Object3D, value: number): void {
  scalar(object, "Friction", value);
}

/** How bouncy a collider is: 0 (the default) doesn't bounce, 1 bounces back as fast as it came. Two touching colliders use the bouncier one. */
export function restitution(object: THREE.Object3D, value: number): void {
  scalar(object, "Restitution", value);
}

/** How much gravity pulls a body: 1 is normal, 0 floats, 2 is twice as strong. */
export function gravityScale(object: THREE.Object3D, value: number): void {
  scalar(object, "GravityScale", value);
}

/** Slows a body's movement over time, like air resistance: 0 (the default) is none. */
export function linearDamping(object: THREE.Object3D, value: number): void {
  scalar(object, "LinearDamping", value);
}

/** Slows a body's turning over time: 0 (the default) is none. */
export function angularDamping(object: THREE.Object3D, value: number): void {
  scalar(object, "AngularDamping", value);
}

/** Stops a body moving along or turning around the axes given: `lockedAxes(player, { rotate_x: true, rotate_z: true })`. */
export function lockedAxes(object: THREE.Object3D, axes: Partial<LockedAxes>): LockedAxes {
  return component<LockedAxes>(object, "LockedAxes", {
    translate_x: false,
    translate_y: false,
    translate_z: false,
    rotate_x: false,
    rotate_y: false,
    rotate_z: false,
    ...axes,
  });
}

function marker(object: THREE.Object3D, name: string, on: boolean): void {
  if (on) object.userData[name] ??= {};
  else delete object.userData[name];
}

/** Continuous collision detection for a fast, small body (a bullet): checked along its whole path each step. */
export function ccd(object: THREE.Object3D, on = true): void {
  marker(object, "Ccd", on);
}

// ---------------------------------------------------------------------------------------
// Shapes

/**
 * A shape that collides (the `Collider` component), written as in Z3D: one of
 * `{ Sphere: { radius } }`, `{ Cuboid: { half_size } }`, `{ Capsule: { radius, half_length } }`,
 * `{ Cylinder: { radius, half_height } }`, `{ Cone: { radius, height } }` (all along Y),
 * `{ ConvexHull: { points } }`, `{ TriMesh: { vertices, indices } }`, `"ConvexHullFromMesh"`,
 * `"TriMeshFromMesh"` (the object's own mesh) and `{ Heightfield: { ... } }`.
 *
 * Sizes are in the object's own units, and the object's scale applies. `points` and
 * `vertices` are x, y, z after each other; `indices` three to a triangle.
 */
export type Collider =
  | { Sphere: { radius: number } }
  | { Cuboid: { half_size: XYZ } }
  | { Capsule: { radius: number; half_length: number } }
  | { Cylinder: { radius: number; half_height: number } }
  | { Cone: { radius: number; height: number } }
  | { ConvexHull: { points: ArrayLike<number> } }
  | { TriMesh: { vertices: ArrayLike<number>; indices: ArrayLike<number> } }
  | "ConvexHullFromMesh"
  | "TriMeshFromMesh"
  | { Heightfield: Heightfield };

/**
 * Ground from a grid of heights: `columns` samples along X by `rows` along Z, row after row
 * (sample (column, row) is `heights[row * columns + column]`). `scale.x` and `scale.z` are
 * the distances between samples and `scale.y` multiplies each height. The grid is centred on
 * the object in X and Z. Each square splits into two triangles along the diagonal from
 * sample (column, row) to (column + 1, row + 1). `holes` is empty or has one entry per
 * sample: a hole takes away every triangle it's a corner of. For static or kinematic bodies.
 */
export interface Heightfield {
  heights: ArrayLike<number>;
  columns: number;
  rows: number;
  scale: XYZ;
  holes: ArrayLike<number | boolean>;
}

/** A collider as `collider()` takes it: vectors may be `[x, y, z]`. */
export type ColliderInput =
  | Collider
  | { Cuboid: { half_size: Vec3Like } }
  | { Heightfield: Omit<Heightfield, "scale" | "holes"> & { scale: Vec3Like; holes?: ArrayLike<number | boolean> } };

/** Which colliders collide (the `CollisionLayers` component): layers are bits, `0b1` layer 0, `0b10` layer 1. */
export interface CollisionLayers {
  member_of: number;
  collides_with: number;
}

export interface ColliderOptions {
  /** 0 is ice, 1 is rubber. Default 0.5. */
  friction?: number;
  /** 0 doesn't bounce, 1 bounces back as fast as it came. Default 0. */
  restitution?: number;
  /** Kilograms per cubic metre. Default 1. */
  density?: number;
  /** Detects what overlaps it without anything bumping into it: trigger zones, pickups. */
  sensor?: boolean;
  /** The layers it's a member of and the layers it collides with. Default: member of layer 0, collides with every layer. */
  layers?: Partial<CollisionLayers>;
}

/** The variant's name: "Sphere", "TriMeshFromMesh"... */
export function colliderKind(shape: Collider): string {
  return typeof shape === "string" ? shape : (Object.keys(shape)[0] ?? "");
}

/** The variant's fields (none for the shapes from a mesh). */
export function colliderFields(shape: Collider): Record<string, unknown> {
  if (typeof shape === "string") return {};
  return ((shape as Record<string, unknown>)[colliderKind(shape)] ?? {}) as Record<string, unknown>;
}

const FLAT_FIELDS = ["points", "vertices", "heights"];

/**
 * Gives `object` a shape that collides. On a body's object or its children; without a body
 * above it, it stays where it is (like a static body):
 *
 *   collider(ball, { Sphere: { radius: 0.5 } }, { restitution: 0.8 });
 *   collider(floor, { Cuboid: { half_size: [10, 0.5, 10] } });
 *   collider(level, "TriMeshFromMesh");
 */
export function collider(object: THREE.Object3D, shape: ColliderInput, options: ColliderOptions = {}): Collider {
  // Vectors as `THREE.Vector3`s and long lists as typed arrays, so z3d reads them as in Z3D.
  if (typeof shape !== "string") {
    const fields = colliderFields(shape as Collider);
    if ("half_size" in fields) fields.half_size = vec3(fields.half_size as Vec3Like);
    if ("scale" in fields) fields.scale = vec3(fields.scale as Vec3Like, [1, 1, 1]);
    for (const name of FLAT_FIELDS) {
      if (Array.isArray(fields[name])) fields[name] = Float32Array.from(fields[name] as number[]);
    }
    if (Array.isArray(fields.indices)) fields.indices = Uint32Array.from(fields.indices as number[]);
    if (colliderKind(shape as Collider) === "Heightfield") {
      const holes = fields.holes as ArrayLike<number | boolean> | undefined;
      fields.holes = holes === undefined ? new Uint8Array(0) : Array.isArray(holes) ? Uint8Array.from(holes as (number | boolean)[], (h) => (h ? 1 : 0)) : holes;
    }
  }
  object.userData.Collider = shape;
  if (options.friction !== undefined) friction(object, options.friction);
  if (options.restitution !== undefined) restitution(object, options.restitution);
  if (options.density !== undefined) density(object, options.density);
  if (options.sensor !== undefined) sensor(object, options.sensor);
  if (options.layers !== undefined) collisionLayers(object, options.layers.member_of ?? 1, options.layers.collides_with ?? 0xffffffff);
  return shape as Collider;
}

/** Makes a collider a sensor: it detects what overlaps it (collision callbacks, `touching`) without anything bumping into it. */
export function sensor(object: THREE.Object3D, on = true): void {
  marker(object, "Sensor", on);
}

/**
 * Which colliders a collider collides with: two collide when each one's `member_of` shares
 * a layer with the other's `collides_with`. `collisionLayers(ghost, 0b10, 0b01)`: on layer 1,
 * colliding with layer 0 only.
 */
export function collisionLayers(object: THREE.Object3D, memberOf: number, collidesWith: number): CollisionLayers {
  return component<CollisionLayers>(object, "CollisionLayers", { member_of: memberOf >>> 0, collides_with: collidesWith >>> 0 });
}

// ---------------------------------------------------------------------------------------
// Joints

/**
 * What a joint lets move. "Fixed": nothing, the two bodies move as one. "Hinge": turning
 * around `axis` only, as a door (`limits` in degrees). "Slider": sliding along `axis` only,
 * as a drawer (`limits` are distances). "Ball": turning any way around the point. "Distance":
 * the two points kept apart by a distance between the `limits`, or the distance they start at.
 */
export type JointKind = "Fixed" | "Hinge" | "Slider" | "Ball" | "Distance";

/** A motor turning a hinge or moving a slider. */
export interface JointMotor {
  /** Degrees a second (hinge) or length units a second (slider), when there's no `target`. */
  speed: number;
  /** Where to turn (degrees) or slide to, and hold. `null` keeps turning at `speed`. */
  target: number | null;
  /** The most force (sliders, newtons) or torque (hinges, newton-metres) it uses. */
  max_force: number;
}

/** The largest force a motor can be given (no limit). */
export const MAX_FORCE = 3.4028234663852886e38;

/**
 * Connects this object's body (its own, or the nearest above it) to another body, or to the
 * world (the `Joint` component). The point (`anchor`) and `axis` are in the object's own
 * space; on the other body they're wherever they are when the joint is made, so the bodies
 * keep the places they have then. Angles are in degrees, measured from that starting pose.
 */
export interface Joint {
  kind: JointKind;
  /** The object whose body this one is connected to (or its name or address); `null` for the world. */
  to: THREE.Object3D | string | null;
  anchor: XYZ;
  /** For "Distance": the point on the other end, in `to`'s own space (or in the world). */
  to_anchor: XYZ;
  axis: XYZ;
  /** `x` the least and `y` the most: degrees for a hinge, distances for a slider (from where it started) and a distance joint. */
  limits: { x: number; y: number } | null;
  motor: JointMotor | null;
  /** Whether the two bodies still collide with each other. Default: no. */
  collide: boolean;
}

/** Where a joint is now (the `JointState` component; physics keeps it): a hinge's angle in degrees, a slider's position, or a distance joint's length (in `position`). */
export interface JointState {
  angle: number;
  position: number;
}

export interface JointOptions {
  kind?: JointKind;
  to?: THREE.Object3D | string | null;
  anchor?: Vec3Like;
  to_anchor?: Vec3Like;
  axis?: Vec3Like;
  limits?: readonly [number, number] | { x: number; y: number } | null;
  motor?: Partial<JointMotor> | null;
  collide?: boolean;
}

/**
 * Adds a joint to `object` (a body, or an object under one: several joints on one body each
 * go on their own child):
 *
 *   joint(door, { kind: "Hinge", to: frame, anchor: [-0.5, 0, 0], limits: [0, 110] });
 */
export function joint(object: THREE.Object3D, options: JointOptions = {}): Joint {
  const limits = options.limits;
  const made: Joint = {
    kind: options.kind ?? "Fixed",
    to: options.to ?? null,
    anchor: vec3(options.anchor),
    to_anchor: vec3(options.to_anchor),
    axis: vec3(options.axis, [0, 1, 0]),
    limits: limits ? (Array.isArray(limits) ? new THREE.Vector2(limits[0], limits[1]) : new THREE.Vector2((limits as XYZ).x, (limits as XYZ).y)) : null,
    motor: options.motor ? { speed: 0, target: null, max_force: MAX_FORCE, ...options.motor } : null,
    collide: options.collide ?? false,
  };
  component(object, "Joint", made);
  jointState(object);
  return made;
}

/** The joint's `JointState` (made if it has none). */
export function jointState(object: THREE.Object3D): JointState {
  return (object.userData.JointState ??= { angle: 0, position: 0 }) as JointState;
}

// ---------------------------------------------------------------------------------------
// Characters

/**
 * Moves a kinematic body as a character (the `CharacterController` component): the game
 * sets its `LinearVelocity` (to walk, and to jump: an upward velocity while on the ground);
 * each step physics adds gravity, moves it, sliding along walls, walking up slopes and steps
 * and keeping it on the ground going down them, then sets `LinearVelocity` to how it really
 * moved and `CharacterState` to whether it stands on the ground. Standing on a body that
 * moves by its velocity (a kinematic platform), it rides along.
 */
export interface CharacterController {
  /** The steepest slope it walks up, in degrees; steeper ones are walls. */
  max_slope: number;
  /** The highest step it walks up. 0 for none. */
  step_height: number;
  /** How far down it keeps to the ground when walking down slopes and steps. 0 for not at all. */
  snap_to_ground: number;
  /** Which way is up for it. */
  up: XYZ;
  /** Whether it pushes the dynamic bodies it walks into. */
  push_bodies: boolean;
}

/** Where a character is (the `CharacterState` component; physics keeps it). */
export interface CharacterState {
  /** Standing on ground it can walk on (not too steep). */
  grounded: boolean;
  /** The ground's direction, pointing out of it, while grounded. */
  ground_normal: THREE.Vector3;
  /** What it stands on (a collider's object), while grounded. */
  ground: THREE.Object3D | null;
}

export interface CharacterOptions {
  max_slope?: number;
  step_height?: number;
  snap_to_ground?: number;
  up?: Vec3Like;
  push_bodies?: boolean;
}

/**
 * Makes `object` a character: a kinematic body moved as games want players moved. Give it a
 * collider too (a capsule, usually), on the same object:
 *
 *   const controller = character(player);
 *   collider(player, { Capsule: { radius: 0.4, half_length: 0.5 } });
 */
export function character(object: THREE.Object3D, options: CharacterOptions = {}): CharacterController {
  object.userData.RigidBody = "Kinematic";
  linearVelocity(object);
  angularVelocity(object);
  characterState(object);
  return component<CharacterController>(object, "CharacterController", {
    max_slope: options.max_slope ?? 45,
    step_height: options.step_height ?? 0.3,
    snap_to_ground: options.snap_to_ground ?? 0.2,
    up: vec3(options.up, [0, 1, 0]),
    push_bodies: options.push_bodies ?? true,
  });
}

/** The character's `CharacterState` (made if it has none). */
export function characterState(object: THREE.Object3D): CharacterState {
  return (object.userData.CharacterState ??= { grounded: false, ground_normal: new THREE.Vector3(), ground: null }) as CharacterState;
}

const COMPONENTS = [
  "RigidBody",
  "Collider",
  "LinearVelocity",
  "AngularVelocity",
  "Mass",
  "Density",
  "Friction",
  "Restitution",
  "GravityScale",
  "LinearDamping",
  "AngularDamping",
  "LockedAxes",
  "Ccd",
  "Sensor",
  "CollisionLayers",
  "ConstantForce",
  "ConstantTorque",
  "Joint",
  "JointState",
  "CharacterController",
  "CharacterState",
];

/** Takes every physics component off `object` (not its children): its body and colliders go at the next step. */
export function removePhysics(object: THREE.Object3D): void {
  for (const name of COMPONENTS) delete object.userData[name];
}
