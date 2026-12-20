// z3d's runtime for three.js games: what `z3d physics` asks the game's physics, and the
// collider outlines `z3d shot --colliders` draws. The same commands, answers and words as
// Z3D's. Loaded only in development (`import.meta.env.DEV`), like the bridge.
//
// - `physics`: the engine, gravity, steps a second, and how many bodies, colliders and
//   touching pairs there are.
// - `physics_ray`, `physics_cast`, `physics_overlaps`: rays, moving shapes and overlap tests.
// - `physics_touching`: what touches an object, or every touching pair.
// - `physics_push`: a push (impulse) on a body, applied at the next physics step.
// - `physics_gravity`: reads or changes gravity.
// - `physics_events`: the collisions that started and ended, with when.
// - `physics_outlines`: draws every collider's outline (in pictures too).
//
// Places are `[x, y, z]`, or an object's address, meaning where that object is.

import * as THREE from "three/webgpu";
import type { Game } from "../game";
import { addressOf, find } from "../world";
import { colliderKind, type Collider } from "./components";
import { grown, outline, parseShape } from "./geometry";
import type { Collision, Physics, PhysicsFilter, RayHit } from "./index";

type Params = Record<string, unknown>;

/** How many collisions the log keeps. */
const LOG_SIZE = 1000;
/** How far around a character's collider what's there counts as touching it. */
const CHARACTER_SKIN = 0.02;

/** To 4 decimals, and never -0. */
function rounded(x: number): number {
  return (Math.sign(x) * Math.round(Math.abs(x) * 10000)) / 10000 + 0;
}

function round(v: { x: number; y: number; z: number }): number[] {
  return [rounded(v.x), rounded(v.y), rounded(v.z)];
}

/** `[x, y, z]` (or `[x, y]`). */
function vector(value: unknown, what: string): THREE.Vector3 {
  if (Array.isArray(value) && (value.length === 3 || value.length === 2) && value.every((n) => typeof n === "number")) {
    return new THREE.Vector3(value[0] as number, value[1] as number, value.length === 3 ? (value[2] as number) : 0);
  }
  throw new Error(`give \`${what}\` as [x, y, z] (or [x, y] in 2D)`);
}

/** A direction, which mustn't be zero. */
function direction(value: unknown): THREE.Vector3 {
  const d = vector(value, "direction");
  const length = d.length();
  if (!(length > 0) || !Number.isFinite(length)) throw new Error("the direction can't be zero");
  return d.divideScalar(length);
}

/** A rotation in degrees around X, Y and Z (in that order), or none. */
function rotation(value: unknown): THREE.Quaternion {
  if (value === null || value === undefined) return new THREE.Quaternion();
  const degrees = vector(value, "rotation");
  const radians = Math.PI / 180;
  return new THREE.Quaternion().setFromEuler(new THREE.Euler(degrees.x * radians, degrees.y * radians, degrees.z * radians, "XYZ"));
}

/** A collider's shape as z3d writes it: `Sphere { radius: 0.5 }`. */
function shape(physics: Physics, value: unknown): Collider {
  if (typeof value !== "string") throw new Error("give a `shape`, such as Sphere { radius: 0.5 }");
  const parsed = parseShape(value);
  const problem = physics.shapeProblem(parsed);
  if (problem) throw new Error(`the shape \`${value.trim()}\`: ${problem}`);
  return parsed;
}

/** Whether `object` is somewhere under `ancestor`. */
function isUnder(object: THREE.Object3D, ancestor: THREE.Object3D): boolean {
  for (let at = object.parent; at; at = at.parent) if (at === ancestor) return true;
  return false;
}

/** The nearest object at or above `object` with a `RigidBody`. */
function bodyOf(object: THREE.Object3D): THREE.Object3D | null {
  for (let at: THREE.Object3D | null = object; at; at = at.parent) if (at.userData.RigidBody !== undefined) return at;
  return null;
}

// Colours: dynamic bodies green, kinematic yellow, static grey-blue, sensors magenta, joints orange.
const colour = (r: number, g: number, b: number) => new THREE.Color().setRGB(r, g, b, THREE.SRGBColorSpace);
const DYNAMIC = colour(0.2, 1, 0.3);
const KINEMATIC = colour(1, 0.85, 0.1);
const STATIC = colour(0.45, 0.65, 1);
const SENSOR = colour(1, 0.2, 0.9);
const JOINT = colour(1, 0.55, 0.1);

/** Every collider's outline, and every joint, drawn over the game. */
class Outlines {
  readonly group = new THREE.Group();
  private readonly lines: THREE.LineSegments;
  private readonly point = new THREE.Vector3();

  constructor(
    private readonly physics: Physics,
    private readonly game: Game,
  ) {
    this.group.name = "PhysicsDebug";
    this.group.userData.NavIgnore = {};
    const material = new THREE.LineBasicMaterial({ vertexColors: true, depthTest: false, depthWrite: false, transparent: true, toneMapped: false });
    this.lines = new THREE.LineSegments(new THREE.BufferGeometry(), material);
    this.lines.renderOrder = 1002;
    this.lines.frustumCulled = false;
    this.group.add(this.lines);
  }

  get shown(): boolean {
    return this.group.parent !== null;
  }

  show(on: boolean): void {
    if (on && !this.group.parent) this.game.scene.add(this.group);
    if (!on && this.group.parent) this.group.removeFromParent();
  }

  /** Draws them anew, where things are now. */
  update(): void {
    if (!this.shown) return;
    const positions: number[] = [];
    const colours: number[] = [];
    const p = this.point;
    this.game.scene.traverse((object) => {
      const collider = object.userData.Collider as Collider | undefined;
      if (collider === undefined || collider === null) return;
      const kind = bodyOf(object)?.userData.RigidBody as string | undefined;
      const tint = object.userData.Sensor !== undefined ? SENSOR : kind === "Dynamic" ? DYNAMIC : kind === "Kinematic" ? KINEMATIC : STATIC;
      let bounds: THREE.Box3 | null = null;
      const geometry = (object as THREE.Mesh).geometry as THREE.BufferGeometry | undefined;
      if (typeof collider === "string" && geometry) {
        if (!geometry.boundingBox) geometry.computeBoundingBox();
        bounds = geometry.boundingBox;
      }
      let lines: number[];
      try {
        lines = outline(collider, bounds);
      } catch {
        return;
      }
      object.updateWorldMatrix(true, false);
      for (let i = 0; i + 2 < lines.length; i += 3) {
        p.set(lines[i], lines[i + 1], lines[i + 2]).applyMatrix4(object.matrixWorld);
        positions.push(p.x, p.y, p.z);
        colours.push(tint.r, tint.g, tint.b);
      }
    });
    // Each joint: a cross at its point, with its axis (hinges, sliders) or a line to its
    // other end (distance joints).
    const size = 0.15 * this.physics.settings.length_unit;
    const line = (a: THREE.Vector3, b: THREE.Vector3) => {
      positions.push(a.x, a.y, a.z, b.x, b.y, b.z);
      colours.push(JOINT.r, JOINT.g, JOINT.b, JOINT.r, JOINT.g, JOINT.b);
    };
    const from = new THREE.Vector3();
    const to = new THREE.Vector3();
    for (const joint of this.physics.jointEnds()) {
      for (const axis of [new THREE.Vector3(size, 0, 0), new THREE.Vector3(0, size, 0), new THREE.Vector3(0, 0, size)]) {
        line(from.copy(joint.point2).sub(axis), to.copy(joint.point2).add(axis));
      }
      if (joint.kind === "Hinge" || joint.kind === "Slider") {
        const along = joint.axis.clone().multiplyScalar(size * 3);
        line(from.copy(joint.point2).sub(along), to.copy(joint.point2).add(along));
      } else if (joint.kind === "Distance") {
        line(joint.point1, joint.point2);
      }
    }
    const geometry = this.lines.geometry;
    geometry.setAttribute("position", new THREE.Float32BufferAttribute(positions, 3));
    geometry.setAttribute("color", new THREE.Float32BufferAttribute(colours, 3));
  }
}

interface Logged {
  kind: "started" | "ended";
  a: string;
  b: string;
  body_a: string;
  body_b: string;
  game_time: number;
  frame: number;
  tick: number;
  n: number;
}

class Agent {
  private readonly outlines: Outlines;
  // Collisions as they happened, named for z3d.
  private pendingStarted: Collision[] = [];
  private pendingEnded: Collision[] = [];
  private kept: Logged[] = [];
  /** How many collisions were logged in all; each one's number. */
  private count = 0;
  /** The last one `z3d physics events` showed. */
  private shown = 0;

  constructor(
    private readonly physics: Physics,
    private readonly game: Game,
  ) {
    this.outlines = new Outlines(physics, game);
    physics.onCollisionStarted((collision) => this.pendingStarted.push(collision));
    physics.onCollisionEnded((collision) => this.pendingEnded.push(collision));
    // Named at the end of the tick they happened in.
    game.each(() => this.name());
    game.beforeDraw(() => this.outlines.update());
  }

  private address(object: THREE.Object3D): string {
    return addressOf(object, this.game.scene);
  }

  private object(address: unknown): THREE.Object3D {
    const found = find(this.game.scene, this.game.camera, String(address));
    if (!(found instanceof THREE.Object3D)) throw new Error(`nothing is at ${String(address)}`);
    return found;
  }

  private name(): void {
    if (this.pendingStarted.length === 0 && this.pendingEnded.length === 0) return;
    const log = (kind: "started" | "ended", c: Collision) => {
      this.count++;
      this.kept.push({
        kind,
        a: this.address(c.a),
        b: this.address(c.b),
        body_a: this.address(c.bodyA),
        body_b: this.address(c.bodyB),
        game_time: this.game.clock.elapsed,
        frame: this.game.frame,
        tick: this.game.clock.tick,
        n: this.count,
      });
    };
    for (const c of this.pendingStarted) log("started", c);
    for (const c of this.pendingEnded) log("ended", c);
    this.pendingStarted = [];
    this.pendingEnded = [];
    if (this.kept.length > LOG_SIZE) this.kept.splice(0, this.kept.length - LOG_SIZE);
  }

  /** A place: `[x, y, z]`, or an object's address (where it is, and the object). */
  private place(value: unknown, what: string): [THREE.Vector3, THREE.Object3D | null] {
    if (typeof value === "string") {
      const object = this.object(value);
      object.updateWorldMatrix(true, false);
      return [new THREE.Vector3().setFromMatrixPosition(object.matrixWorld), object];
    }
    return [vector(value, what), null];
  }

  /** The filter: `layers` (a bit mask), `exclude` (addresses), `sensors` (whether they count). */
  private filter(params: Params, also: THREE.Object3D | null = null): PhysicsFilter {
    const exclude: THREE.Object3D[] = [];
    if (Array.isArray(params.exclude)) {
      for (const address of params.exclude) if (typeof address === "string") exclude.push(this.object(address));
    }
    if (also) exclude.push(also);
    return { layers: typeof params.layers === "number" ? params.layers >>> 0 : undefined, includeSensors: params.sensors === true, exclude };
  }

  private hit(hit: RayHit) {
    return { collider: this.address(hit.object), body: this.address(hit.body), distance: rounded(hit.distance), point: round(hit.point), normal: round(hit.normal) };
  }

  /**
   * What each character's colliders touch: the colliders overlapping its shape grown by
   * `CHARACTER_SKIN`. A character moves without Jolt's contacts (it stops short of what it
   * walks into), so Jolt reports none for it; this is the wall it's pressed against and the
   * floor it stands on.
   */
  private characterContacts(): [THREE.Object3D, THREE.Object3D[]][] {
    const found: [THREE.Object3D, THREE.Object3D[]][] = [];
    const at = new THREE.Vector3();
    const turn = new THREE.Quaternion();
    const scale = new THREE.Vector3();
    this.game.scene.traverse((character) => {
      if (character.userData.CharacterController === undefined) return;
      // Its colliders: on it, or on children that aren't bodies of their own.
      const own: THREE.Object3D[] = [];
      const stack = [character];
      while (stack.length > 0) {
        const object = stack.pop()!;
        if (object.userData.Collider !== undefined) own.push(object);
        for (const child of object.children) if (child.userData.RigidBody === undefined) stack.push(child);
      }
      for (const collider of own) {
        const bigger = grown(collider.userData.Collider as Collider, CHARACTER_SKIN);
        if (!bigger) continue;
        collider.updateWorldMatrix(true, false);
        collider.matrixWorld.decompose(at, turn, scale);
        found.push([collider, this.physics.overlaps(bigger, at, turn, { exclude: [...own, character] })]);
      }
    });
    return found;
  }

  /** Every pair of colliders touching now, each pair once (characters' contacts included). */
  private pairs(): [THREE.Object3D, THREE.Object3D][] {
    const pairs = new Map<string, [THREE.Object3D, THREE.Object3D]>();
    const add = (a: THREE.Object3D, b: THREE.Object3D) => {
      const pair: [THREE.Object3D, THREE.Object3D] = a.id < b.id ? [a, b] : [b, a];
      pairs.set(`${pair[0].id}:${pair[1].id}`, pair);
    };
    this.game.scene.traverse((object) => {
      if (object.userData.Collider === undefined) return;
      for (const touched of this.physics.touching(object)) add(object, touched);
    });
    for (const [collider, touched] of this.characterContacts()) for (const one of touched) add(collider, one);
    return Array.from(pairs.values());
  }

  info(): unknown {
    let dynamic = 0;
    let kinematic = 0;
    let fixed = 0;
    let colliders = 0;
    let sensors = 0;
    let joints = 0;
    let characters = 0;
    this.game.scene.traverse((object) => {
      const data = object.userData;
      if (data.RigidBody === "Dynamic") dynamic++;
      else if (data.RigidBody === "Kinematic") kinematic++;
      else if (data.RigidBody !== undefined) fixed++;
      if (data.Collider !== undefined) {
        colliders++;
        if (data.Sensor !== undefined) sensors++;
      }
      if (data.Joint !== undefined) joints++;
      if (data.CharacterController !== undefined) characters++;
    });
    return {
      engine: "Jolt",
      dimensions: 3,
      gravity: round(this.physics.gravity),
      steps_per_second: this.physics.settings.steps_per_second,
      length_unit: this.physics.settings.length_unit,
      gpu: null,
      bodies: { dynamic, kinematic, static: fixed },
      colliders,
      sensors,
      touching_pairs: this.pairs().length,
      joints,
      characters,
    };
  }

  /** `{ from: [x, y, z] | "<address>", direction, max: 1000, all: false, layers, exclude, sensors }` → the hits, nearest first. From an object, the object itself is left out. */
  ray(params: Params): unknown {
    const [origin, from] = this.place(params.from, "from");
    const along = direction(params.direction);
    const max = typeof params.max === "number" ? params.max : 1000;
    const filter = this.filter(params, from);
    let hits: RayHit[];
    if (params.all === true) hits = this.physics.castRayAll(origin, along, max, filter);
    else {
      const hit = this.physics.castRay(origin, along, max, filter);
      hits = hit ? [hit] : [];
    }
    return { from: round(origin), direction: round(along), hits: hits.map((hit) => this.hit(hit)) };
  }

  /** `{ shape: "Sphere { radius: 0.5 }", from, direction, rotation: [degrees], max, ... }` → where the moving shape first touches something. */
  cast(params: Params): unknown {
    const made = shape(this.physics, params.shape);
    const [origin, from] = this.place(params.from, "from");
    const along = direction(params.direction);
    const turn = rotation(params.rotation);
    const max = typeof params.max === "number" ? params.max : 1000;
    const hit = this.physics.castShape(made, origin, turn, along, max, this.filter(params, from));
    return { shape: colliderKind(made), from: round(origin), direction: round(along), hit: hit ? this.hit(hit) : null };
  }

  /** `{ shape, at: [x, y, z] | "<address>", rotation, ... }` → the colliders overlapping the shape there. */
  overlaps(params: Params): unknown {
    const made = shape(this.physics, params.shape);
    const [at] = this.place(params.at, "at");
    const found = this.physics.overlaps(made, at, rotation(params.rotation), this.filter(params));
    return { shape: colliderKind(made), at: round(at), colliders: found.map((object) => this.address(object)).sort() };
  }

  /** `{ address }` → what touches that collider or body now; with `with`, also whether that object (or a collider under it) is one of them; without an address, every touching pair. */
  touching(params: Params): unknown {
    if (typeof params.address === "string") {
      const object = this.object(params.address);
      const found = this.physics.touching(object);
      // Characters' contacts, both ways: what a character touches, and the characters
      // touching this object (or a collider under it).
      for (const [collider, touched] of this.characterContacts()) {
        if (collider === object || isUnder(collider, object)) found.push(...touched);
        else if (touched.some((one) => one === object || isUnder(one, object))) found.push(collider);
      }
      const other = typeof params.with === "string" ? this.object(params.with) : null;
      const touches = other ? found.some((collider) => collider === other || isUnder(collider, other)) : null;
      const colliders = Array.from(new Set(found.map((collider) => this.address(collider)))).sort();
      return { address: this.address(object), touching: colliders, with: other ? this.address(other) : null, touches };
    }
    const named = this.pairs().map(([a, b]) => {
      const one = this.address(a);
      const two = this.address(b);
      return one <= two ? [one, two] : [two, one];
    });
    named.sort((x, y) => (x[0] < y[0] ? -1 : x[0] > y[0] ? 1 : x[1] < y[1] ? -1 : x[1] > y[1] ? 1 : 0));
    return { pairs: named };
  }

  /** `{ address, impulse: [x, y, z], angular: [x, y, z], at: [x, y, z] }` → pushes the object's body at the next physics step (a change of momentum, in kg·m/s). */
  push(params: Params): unknown {
    if (typeof params.address !== "string") throw new Error("give the `address` of the body to push");
    const object = this.object(params.address);
    const body = bodyOf(object);
    if (!body) throw new Error(`\`${params.address}\` isn't a body or part of one (it has no RigidBody)`);
    const kind = String(body.userData.RigidBody);
    if (kind !== "Dynamic") throw new Error(`\`${this.address(body)}\` is a ${kind} body, which pushes don't move; only Dynamic bodies are pushed`);
    const none = (value: unknown) => value === null || value === undefined;
    const linear = none(params.impulse) ? new THREE.Vector3() : vector(params.impulse, "impulse");
    const angular = none(params.angular) ? new THREE.Vector3() : vector(params.angular, "angular");
    const at = none(params.at) ? null : vector(params.at, "at");
    if (linear.lengthSq() === 0 && angular.lengthSq() === 0) throw new Error("give an `impulse` (or `angular` impulse) that isn't zero");
    this.physics.push(body, linear, angular, at);
    return { body: this.address(body), impulse: round(linear), angular: round(angular), at: at ? round(at) : null };
  }

  /** `{ gravity: [x, y, z] }` → sets gravity; `{ reset: true }` puts back z3d.toml's; without either, reads it. */
  gravity(params: Params): unknown {
    if (params.reset === true) this.physics.resetGravity();
    else if (params.gravity !== null && params.gravity !== undefined) this.physics.gravity.copy(vector(params.gravity, "gravity"));
    return { gravity: round(this.physics.gravity) };
  }

  /** `{ all: false }` → the collisions that started or ended since the last time this was asked (or all the log keeps, the last 1000), oldest first. */
  events(params: Params): unknown {
    const since = params.all === true ? 0 : this.shown;
    const events = this.kept.filter((event) => event.n > since);
    const missed = Math.max(0, this.count - this.kept.length - since);
    this.shown = this.count;
    return { events, missed };
  }

  /** `{ show: true | false }` → draws (or stops drawing) every collider's outline; without `show`, says whether they're drawn. */
  showOutlines(params: Params): unknown {
    if (typeof params.show === "boolean") this.outlines.show(params.show);
    return { shown: this.outlines.shown };
  }
}

/** Lets z3d's commands ask `physics` (`Game.commands`; the bridge passes them on). */
export function install(physics: Physics, game: Game): void {
  const agent = new Agent(physics, game);
  game.commands.set("physics", () => agent.info());
  game.commands.set("physics_ray", (params) => agent.ray(params));
  game.commands.set("physics_cast", (params) => agent.cast(params));
  game.commands.set("physics_overlaps", (params) => agent.overlaps(params));
  game.commands.set("physics_touching", (params) => agent.touching(params));
  game.commands.set("physics_push", (params) => agent.push(params));
  game.commands.set("physics_gravity", (params) => agent.gravity(params));
  game.commands.set("physics_events", (params) => agent.events(params));
  game.commands.set("physics_outlines", (params) => agent.showOutlines(params));
}
