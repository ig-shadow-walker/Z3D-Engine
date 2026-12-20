// z3d's runtime for three.js games: cloth files, `public/cloth/<name>.cloth.toml`. The same
// files Z3D's engine reads, with the same values, defaults and checks.
//
//   weight = 0.25          # kilograms a square metre (silk 0.08, cotton 0.2, wool 0.4, leather 0.9)
//   stretch = 0.005        # how much longer a hanging metre of it gets under its own weight (0.005 = half a percent)
//   shear = 0.01           # the same, across its weave (leave out: as stretch)
//   bend = 0.5             # 0 stiff as card ... 1 folds freely
//   keep_folds = false     # true: it springs back to the folds it was modelled with
//   damping = 0.3          # how fast it stops swinging (per second)
//   settle = 2.0           # how fast slow movement dies away, as cloth's own friction does (per second; 0 for never)
//   friction = 0.2         # against what it touches
//   thickness = 0.02       # metres it keeps from what it touches
//   gravity = 1.0          # 0 floats, 1 falls as everything does
//   iterations = 6         # solver passes a step: more stretches less and costs more
//   tether = "along"       # stops it stretching in fast moves: "along" the cloth, "straight", "none"
//   inherit_motion = 0.0   # 0 trails behind its wearer ... 1 is carried along with them
//   solver = "auto"        # what simulates it: "cpu", "gpu" or "auto" (see `Solver`)
//   sleep_distance = 0.0   # metres from the camera past which it isn't simulated (0: always is)
//
//   [pin]                  # which vertices stay where the animation (or the object) puts them
//   bones = ["Spine2"]     # those these bones move ...
//   bone_weight = 0.5      # ... by at least this share
//   edge = "top"           # and/or a side of the mesh: top, bottom, left, right, front, back ...
//   amount = 0.05          # ... this share of its size
//   color = "red"          # and/or painted in its vertex colours: 0 held ... 1 free
//   reach = 0.0            # metres free cloth may go from where the animation puts it (0: anywhere)
//   falloff = 0.3          # metres of cloth from held to the full reach
//   drive = 0.0            # how hard painted cloth (colour between 0 and 1) is drawn back to where
//                          # the animation puts it, per second at half freedom (0: not at all;
//                          # Jolt's cloth has none, so a cloth with a drive runs on z3d's own)
//   loose = true           # pieces of the mesh with nothing held on them go with the body whole
//
//   [collide]
//   world = true           # the game's physics bodies
//   body = true            # shapes fitted to its wearer's skeleton, made when it starts
//   backstop = 0.0         # metres it may go behind where the animation puts it (0: off)
//   self = false           # true: it keeps off itself (see `CollideDef.self` for what that costs)
//   self_distance = 0.05   # metres its vertices then keep from each other (leave out: its triangles' average side)
//
//   [[collider]]           # a shape of your own (`z3d cloth colliders` writes the fitted ones here)
//   bone = "Hips"          # the bone it follows (leave out: the cloth's own object)
//   shape = "capsule"      # sphere, capsule or box
//   radius = 0.14
//   length = 0.3           # a capsule's, between the centres of its round ends (along its Y)
//   size = [0.3, 0.2, 0.1] # a box's
//   offset = [0, 0, 0]     # from the bone, in metres
//   rotation = [0, 0, 0]   # degrees around X, Y and Z
//
//   [wind]
//   drag = 1.0             # how hard air pushes it (the wind, and its own moving through air)
//   lift = 0.3             # how much it rides the air sideways (flags flutter with more)

import { parseToml, type Table, type Value } from "../terrain/toml";

export type Triple = [number, number, number];

/**
 * What simulates a cloth.
 * - "auto" (the default): "gpu" for a cloth of 3,000 vertices or more that gives nothing up
 *   by it (its file has `[collide] world = false`), and for one of 1,000 or more that keeps
 *   off itself (`[collide] self`); "cpu" for the rest.
 * - "cpu": Jolt's own cloth, in the game's physics: it meets the game's physics bodies and
 *   pushes the ones that move. For a cloth that keeps off itself (Jolt's can't), z3d's
 *   solver (the one "gpu" runs; ./solver) on the CPU. Its cost grows with the cloth: about
 *   0.2 ms a step for 300 vertices, 7 ms for 10,000 (z3d's solver: 0.13 and 5 ms).
 * - "gpu": z3d's solver on the graphics card (./gpu, with the shader Z3D's engine runs): a
 *   step costs about the same for 300 vertices as for 10,000 (0.2 ms of the card's time
 *   and 0.1 ms of the page's). It meets only its own shapes (those fitted to its wearer
 *   and its `[[collider]]`s, 64 at most), pushes nothing, and is drawn a frame or two
 *   behind its simulation. Where the game draws with WebGL2 (a browser without WebGPU), and
 *   in the windowless games z3d starts for playtests, checks and pictures, the same solver
 *   runs on the CPU, with the same limits.
 * (Times: Chrome on an M4 Pro.)
 */
export type Solver = "auto" | "cpu" | "gpu";
/** What stops a cloth stretching in fast moves: each free vertex stays within its rest distance of the nearest held one, "along" the cloth or in a "straight" line. */
export type Tether = "along" | "straight" | "none";
/** A side of the mesh, in its own space (at rest). */
export type Edge = "top" | "bottom" | "left" | "right" | "front" | "back";
/** A channel of the mesh's vertex colours. */
export type Channel = "red" | "green" | "blue" | "alpha";
export type ColliderShape = "sphere" | "capsule" | "box";

/** Which vertices are held. */
export interface PinDef {
  bones: string[];
  bone_weight: number;
  edge: Edge | null;
  amount: number;
  color: Channel | null;
  reach: number;
  falloff: number;
  /**
   * How hard painted cloth (colour between 0 and 1) is drawn back to where the animation
   * puts it, per second at half freedom: not at all at 1, firmly near 0. 0: not at all.
   * Jolt's cloth has none, so a cloth with a drive runs on z3d's own solver.
   */
  drive: number;
  /** Pieces of the mesh with nothing held on them (a pouch, a buckle) go with the body whole. */
  loose: boolean;
}

/** What a cloth collides with. */
export interface CollideDef {
  world: boolean;
  body: boolean;
  backstop: number;
  /**
   * The cloth keeps off itself: its folds and layers lie on each other and don't pass
   * through. Only z3d's solver does this, so such a cloth runs on it: it then doesn't meet
   * the game's physics bodies, only its own shapes. A step costs about twice as much on the
   * CPU (1,000 vertices: 1 ms instead of 0.5) and one and a half times on the graphics card
   * (0.26 ms instead of 0.18). Vertices nearer each other than `self_distance` in the mesh
   * itself never push each other, and each vertex goes by the 24 others nearest it at most.
   */
  self: boolean;
  /**
   * Metres its vertices keep from each other when it keeps off itself. Null (left out): its
   * triangles' average side, the least that stops a vertex slipping between its neighbours.
   * Less lets layers lie closer, and through each other sooner; the cloth lies this thick
   * on itself either way.
   */
  self_distance: number | null;
}

/** A shape only this cloth collides with, following a bone. */
export interface ColliderDef {
  bone: string | null;
  shape: ColliderShape;
  radius: number;
  length: number;
  size: Triple;
  offset: Triple;
  rotation: Triple;
}

/** How air moves a cloth. */
export interface WindDef {
  drag: number;
  lift: number;
}

/** Everything a cloth file says. */
export interface ClothDef {
  weight: number;
  stretch: number;
  shear: number | null;
  bend: number;
  keep_folds: boolean;
  damping: number;
  settle: number;
  friction: number;
  thickness: number;
  gravity: number;
  iterations: number;
  tether: Tether;
  inherit_motion: number;
  solver: Solver;
  /**
   * Metres from the camera past which the cloth isn't simulated: it follows its animation as
   * the rest of its model does and costs nothing but that, and starts again at rest on its
   * animation when the camera comes within nine tenths of this. 0: always simulated.
   * Whether a cloth is asleep is in its `ClothStatus`.
   */
  sleep_distance: number;
  pin: PinDef;
  collide: CollideDef;
  colliders: ColliderDef[];
  wind: WindDef;
}

export function defaultCollider(): ColliderDef {
  return { bone: null, shape: "capsule", radius: 0.1, length: 0.2, size: [0.2, 0.2, 0.2], offset: [0, 0, 0], rotation: [0, 0, 0] };
}

export function defaultCloth(): ClothDef {
  return {
    weight: 0.25,
    stretch: 0.005,
    shear: null,
    bend: 0.5,
    keep_folds: false,
    damping: 0.3,
    settle: 2.0,
    friction: 0.2,
    thickness: 0.02,
    gravity: 1.0,
    iterations: 6,
    tether: "along",
    inherit_motion: 0.0,
    solver: "auto",
    sleep_distance: 0.0,
    pin: { bones: [], bone_weight: 0.5, edge: null, amount: 0.05, color: null, reach: 0.0, falloff: 0.3, drive: 0.0, loose: true },
    collide: { world: true, body: true, backstop: 0.0, self: false, self_distance: null },
    colliders: [],
    wind: { drag: 1.0, lift: 0.3 },
  };
}

const EDGES: Record<string, Edge> = { top: "top", "+y": "top", bottom: "bottom", "-y": "bottom", left: "left", "-x": "left", right: "right", "+x": "right", front: "front", "+z": "front", back: "back", "-z": "back" };

/** The axis an edge is on (0 X, 1 Y, 2 Z) and whether it's that axis' high end. */
export function edgeAxis(edge: Edge): [number, boolean] {
  switch (edge) {
    case "top":
      return [1, true];
    case "bottom":
      return [1, false];
    case "left":
      return [0, false];
    case "right":
      return [0, true];
    case "front":
      return [2, true];
    case "back":
      return [2, false];
  }
}

/** A colour channel's place in a colour: red 0 ... alpha 3. */
export function channelIndex(channel: Channel): number {
  return ["red", "green", "blue", "alpha"].indexOf(channel);
}

// --- Reading ---------------------------------------------------------------------------

function named(names: readonly string[]): string {
  return names.map((n) => `\`${n}\``).join(", ");
}

function kind(value: Value): string {
  if (typeof value === "string") return `string ${JSON.stringify(value)}`;
  if (typeof value === "number") return Number.isInteger(value) ? `integer \`${value}\`` : `floating point \`${value}\``;
  if (typeof value === "boolean") return `boolean \`${value}\``;
  return Array.isArray(value) ? "sequence" : "map";
}

// A table's values by name, each read once; a name the table has and nothing reads is a mistake.
class Fields {
  constructor(
    private readonly source: Table,
    names: readonly string[],
  ) {
    for (const key of Object.keys(source)) {
      if (!names.includes(key)) throw new Error(`unknown field \`${key}\`, expected one of ${named(names)}`);
    }
  }

  private wrong(name: string, value: Value, expected: string): never {
    throw new Error(`${name}: invalid type: ${kind(value)}, expected ${expected}`);
  }

  number(name: string, otherwise: number): number {
    const value = this.source[name];
    if (value === undefined) return otherwise;
    if (typeof value !== "number") this.wrong(name, value, "a number");
    return value;
  }

  maybeNumber(name: string): number | null {
    return this.source[name] === undefined ? null : this.number(name, 0);
  }

  whole(name: string, otherwise: number): number {
    const value = this.source[name];
    if (value === undefined) return otherwise;
    if (typeof value !== "number" || !Number.isInteger(value)) this.wrong(name, value, "a whole number");
    return value;
  }

  flag(name: string, otherwise: boolean): boolean {
    const value = this.source[name];
    if (value === undefined) return otherwise;
    if (typeof value !== "boolean") this.wrong(name, value, "a boolean");
    return value;
  }

  text(name: string): string | null {
    const value = this.source[name];
    if (value === undefined) return null;
    if (typeof value !== "string") this.wrong(name, value, "a string");
    return value;
  }

  texts(name: string): string[] {
    const value = this.source[name];
    if (value === undefined) return [];
    if (!Array.isArray(value)) this.wrong(name, value, "a sequence");
    return value.map((item) => {
      if (typeof item !== "string") this.wrong(name, item, "a string");
      return item;
    });
  }

  triple(name: string, otherwise: Triple): Triple {
    const value = this.source[name];
    if (value === undefined) return otherwise;
    if (!Array.isArray(value)) this.wrong(name, value, "an array of length 3");
    if (value.length !== 3) throw new Error(`${name}: invalid length ${value.length}, expected an array of length 3`);
    return value.map((item) => {
      if (typeof item !== "number") this.wrong(name, item, "a number");
      return item;
    }) as Triple;
  }

  /** One of `choices` (a value and the names it goes by). */
  choice<T extends string>(name: string, choices: Record<string, T>, listed: readonly string[]): T | null {
    const value = this.text(name);
    if (value === null) return null;
    const found = choices[value];
    if (found === undefined) throw new Error(`${name}: unknown variant \`${value}\`, expected one of ${named(listed)}`);
    return found;
  }

  table(name: string): Table {
    const value = this.source[name];
    if (value === undefined) return {};
    if (typeof value !== "object" || Array.isArray(value)) this.wrong(name, value, "a table");
    return value;
  }

  tables(name: string): Table[] {
    const value = this.source[name];
    if (value === undefined) return [];
    if (!Array.isArray(value)) this.wrong(name, value, "a sequence");
    return value.map((item) => {
      if (typeof item !== "object" || Array.isArray(item)) this.wrong(name, item, "a table");
      return item;
    });
  }
}

function same<T extends string>(names: readonly T[]): Record<string, T> {
  return Object.fromEntries(names.map((n) => [n, n])) as Record<string, T>;
}

const SOLVERS = ["auto", "cpu", "gpu"] as const;
const TETHERS = ["along", "straight", "none"] as const;
const CHANNELS = ["red", "green", "blue", "alpha"] as const;
const SHAPES = ["sphere", "capsule", "box"] as const;
const EDGE_NAMES = ["top", "+y", "bottom", "-y", "left", "-x", "right", "+x", "front", "+z", "back", "-z"] as const;

function within(name: string, value: number, low: number, high: number): void {
  if (!(Number.isFinite(value) && value >= low && value <= high)) throw new Error(`${name} = ${value}: it goes from ${low} to ${high}`);
}

function check(def: ClothDef): void {
  within("weight", def.weight, 0.01, 50);
  within("stretch", def.stretch, 0, 1);
  if (def.shear !== null) within("shear", def.shear, 0, 1);
  within("bend", def.bend, 0, 1);
  within("damping", def.damping, 0, 20);
  within("settle", def.settle, 0, 20);
  within("friction", def.friction, 0, 2);
  within("thickness", def.thickness, 0, 0.5);
  within("gravity", def.gravity, -5, 5);
  within("inherit_motion", def.inherit_motion, 0, 1);
  within("sleep_distance", def.sleep_distance, 0, 1.0e6);
  if (!(def.iterations >= 1 && def.iterations <= 64)) throw new Error(`iterations = ${def.iterations}: it goes from 1 to 64`);
  within("[pin] bone_weight", def.pin.bone_weight, 0.01, 1);
  within("[pin] amount", def.pin.amount, 0, 1);
  within("[pin] reach", def.pin.reach, 0, 100);
  within("[pin] falloff", def.pin.falloff, 0, 100);
  within("[pin] drive", def.pin.drive, 0, 1000);
  within("[collide] backstop", def.collide.backstop, 0, 10);
  if (def.collide.self_distance !== null) within("[collide] self_distance", def.collide.self_distance, 0.001, 10);
  within("[wind] drag", def.wind.drag, 0, 20);
  within("[wind] lift", def.wind.lift, 0, 20);
  def.colliders.forEach((collider, i) => {
    const at = `[[collider]] ${i + 1}`;
    if (collider.shape === "sphere") {
      within(`${at}: radius`, collider.radius, 0.001, 100);
    } else if (collider.shape === "capsule") {
      within(`${at}: radius`, collider.radius, 0.001, 100);
      within(`${at}: length`, collider.length, 0, 100);
    } else {
      for (const v of collider.size) within(`${at}: size`, v, 0.001, 100);
    }
  });
}

/** Reads a cloth file's text, checking every value. Throws what's wrong with it. */
export function parseCloth(text: string): ClothDef {
  const def = defaultCloth();
  const top = new Fields(parseToml(text), ["weight", "stretch", "shear", "bend", "keep_folds", "damping", "settle", "friction", "thickness", "gravity", "iterations", "tether", "inherit_motion", "solver", "sleep_distance", "pin", "collide", "collider", "wind"]);
  def.weight = top.number("weight", def.weight);
  def.stretch = top.number("stretch", def.stretch);
  def.shear = top.maybeNumber("shear");
  def.bend = top.number("bend", def.bend);
  def.keep_folds = top.flag("keep_folds", def.keep_folds);
  def.damping = top.number("damping", def.damping);
  def.settle = top.number("settle", def.settle);
  def.friction = top.number("friction", def.friction);
  def.thickness = top.number("thickness", def.thickness);
  def.gravity = top.number("gravity", def.gravity);
  def.iterations = top.whole("iterations", def.iterations);
  def.tether = top.choice("tether", same(TETHERS), TETHERS) ?? def.tether;
  def.inherit_motion = top.number("inherit_motion", def.inherit_motion);
  def.solver = top.choice("solver", same(SOLVERS), SOLVERS) ?? def.solver;
  def.sleep_distance = top.number("sleep_distance", def.sleep_distance);

  const pin = new Fields(top.table("pin"), ["bones", "bone_weight", "edge", "amount", "color", "reach", "falloff", "drive", "loose"]);
  def.pin.bones = pin.texts("bones");
  def.pin.bone_weight = pin.number("bone_weight", def.pin.bone_weight);
  def.pin.edge = pin.choice("edge", EDGES, EDGE_NAMES);
  def.pin.amount = pin.number("amount", def.pin.amount);
  def.pin.color = pin.choice("color", same(CHANNELS), CHANNELS);
  def.pin.reach = pin.number("reach", def.pin.reach);
  def.pin.falloff = pin.number("falloff", def.pin.falloff);
  def.pin.drive = pin.number("drive", def.pin.drive);
  def.pin.loose = pin.flag("loose", def.pin.loose);

  const collide = new Fields(top.table("collide"), ["world", "body", "backstop", "self", "self_distance"]);
  def.collide.world = collide.flag("world", def.collide.world);
  def.collide.body = collide.flag("body", def.collide.body);
  def.collide.backstop = collide.number("backstop", def.collide.backstop);
  def.collide.self = collide.flag("self", def.collide.self);
  def.collide.self_distance = collide.maybeNumber("self_distance");

  def.colliders = top.tables("collider").map((table) => {
    const fields = new Fields(table, ["bone", "shape", "radius", "length", "size", "offset", "rotation"]);
    const collider = defaultCollider();
    collider.bone = fields.text("bone");
    collider.shape = fields.choice("shape", same(SHAPES), SHAPES) ?? collider.shape;
    collider.radius = fields.number("radius", collider.radius);
    collider.length = fields.number("length", collider.length);
    collider.size = fields.triple("size", collider.size);
    collider.offset = fields.triple("offset", collider.offset);
    collider.rotation = fields.triple("rotation", collider.rotation);
    return collider;
  });

  const wind = new Fields(top.table("wind"), ["drag", "lift"]);
  def.wind.drag = wind.number("drag", def.wind.drag);
  def.wind.lift = wind.number("lift", def.wind.lift);

  check(def);
  return def;
}

/** Whether anything in `[pin]` holds vertices. */
export function pinsSomething(def: ClothDef): boolean {
  return def.pin.bones.length > 0 || def.pin.edge !== null || def.pin.color !== null;
}

/** A number as files and readouts show it: three decimals. */
export function rounded(value: number): number {
  const r = (Math.sign(value) * Math.round(Math.abs(value) * 1000)) / 1000;
  return r === 0 ? 0 : r;
}

/** A collider as lines of a cloth file. */
export function colliderToml(collider: ColliderDef): string {
  const n = (v: number) => String(rounded(v));
  const list = (v: Triple) => `[${n(v[0])}, ${n(v[1])}, ${n(v[2])}]`;
  let out = "[[collider]]\n";
  if (collider.bone !== null) out += `bone = ${JSON.stringify(collider.bone)}\n`;
  if (collider.shape === "sphere") out += `shape = "sphere"\nradius = ${n(collider.radius)}\n`;
  else if (collider.shape === "capsule") out += `shape = "capsule"\nradius = ${n(collider.radius)}\nlength = ${n(collider.length)}\n`;
  else out += `shape = "box"\nsize = ${list(collider.size)}\n`;
  out += `offset = ${list(collider.offset)}\n`;
  if (collider.rotation[0] !== 0 || collider.rotation[1] !== 0 || collider.rotation[2] !== 0) out += `rotation = ${list(collider.rotation)}\n`;
  return out;
}

/**
 * What a cloth file names and how it reads, for `z3d cloth check`: `{ files: [], pins }`, or
 * throws what's wrong with it.
 */
export function checkCloth(source: string): { files: string[]; pins: boolean } {
  const def = parseCloth(source);
  return { files: [], pins: pinsSomething(def) };
}
