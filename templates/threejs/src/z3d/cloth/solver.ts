// z3d's runtime for three.js games: z3d's own cloth solver, the one Z3D's engine has (its
// cloth/solver.rs, written again here): Jolt's cloth (the constraints its
// `SoftBodySharedSettings::CreateConstraints` makes and the update in its
// `SoftBodyMotionProperties`; Jolt 5.7.0, MIT, by Jorrit Rouwe).
//
// It is what the graphics card's solver (solver.wgsl) is checked against, and what runs in
// its place where the graphics card can't: the shader runs the passes of `Solver.run` in the
// same order on the same data.
//
// A step, as Jolt does it: every free particle gets the plane of the nearest collider, once.
// Then the step is cut into `iterations` small steps. Each moves the particles by their
// velocities, runs every constraint once (folds, joints, edges, tethers), takes each
// particle's new velocity from how far it got, and pushes it off its plane.
//
// What differs from Jolt:
// - Constraints run colour by colour: no two of a colour move the same particle, so a
//   graphics card runs a whole colour at once. (Jolt orders them by how far they are from
//   held particles, within patches of 64 particles; here that is the order within a colour
//   and the order colours are handed out in. Under a heavy load, wind several times the
//   cloth's weight pressing it on a shape, this leaves the cloth a few percent more
//   stretched than Jolt's order does.)
// - It collides with the shapes it is given (a cloth's own colliders), not with the physics
//   world, and pushes nothing back.
// - Particles are kept against an origin that follows the cloth, so it is as exact far from
//   the middle of the world as in it.
// - Bouncing off shapes is left out (cloth files have no setting for it).
//
// One thing here Jolt's cloth doesn't have: a cloth can keep off itself (`Job.selfDistance`).
// A step starts by listing, for each free particle, the others near it (found through a grid
// of cells), leaving out those that are nearer than that distance at rest: those are its
// neighbours along the cloth, which its edges keep apart. Each small step then ends by
// moving apart listed particles that are nearer each other than the distance. As with
// shapes, the move adds no velocity, and what the two had towards each other is taken away.
//
// Numbers that decide an order or a colour are rounded as Z3D's engine rounds them (32-bit
// floats), so a cloth's constraints come out in the same order in both.

import * as THREE from "three/webgpu";
import type { Shape } from "./colliders";
import { skinnedPlace, type ClothModel } from "./model";
import { facePush, noPush, settle, type Wind } from "./wind";

/** No particle. */
export const NONE = 0xffffffff;
/** No limit on a distance (the largest 32-bit float). */
export const FREE = 3.4028234663852886e38;
/** Metres the cloth's root may get from the origin before the origin moves to it. */
const RECENTRE = 16;
/** Particles looked at in one cell of the grid (more than that in one cell go unseen). */
export const CELL_MOST = 64;
/** Particles listed as near one for a step (more than that near it go unseen). */
export const NEAR_MOST = 24;
/**
 * How far around a particle others are listed for a step, in the distances the cloth keeps
 * off itself by: two that start a step further apart than this don't meet in it.
 */
export const NEAR_REACH = 1.5;

/** The cells in the grid of a cloth of `particles`: a power of two, at least twice as many. */
export function gridCells(particles: number): number {
  let cells = 1;
  while (cells < Math.max(particles, 8) * 2) cells *= 2;
  return cells;
}

const f = Math.fround;

/** How a cloth resists bending: not at all, by an edge between the far corners of each two triangles that share a side, or by keeping the angle between them as it was at rest. */
export type Bend = "none" | "distance" | "dihedral";
/** What a tether measures. */
export type Tie = "none" | "straight" | "along";

/** What the constraints are made from. */
export interface Setup {
  /** Each particle at rest: x, y, z after each other. */
  rest: Float32Array;
  invMass: Float32Array;
  /** Three particles each. */
  faces: Uint32Array;
  /** Jolt's compliances (0 is rigid): along edges, across quads, and for bending. */
  compliance: number;
  shearCompliance: number;
  /** Negative for no bend constraints. */
  bendCompliance: number;
  bend: Bend;
  tether: Tie;
  /** A tether's length against the distance at rest. */
  tetherStretch: number;
}

// How many 32-bit numbers each of these is, as the graphics card reads them.
/** An edge: its two particles, its length at rest, its compliance. */
export const EDGE = 4;
/** A fold: the side two triangles share (two particles), their far corners (two), the angle at rest, its compliance, and two unused. */
export const FOLD = 8;
/** A tether: the held particle (`NONE` for no tether) and the length. */
export const TETHER = 2;
/** A target: where its joints had a particle (x, y, z), the particle, where they have it now (x, y, z), how far it may go from there, the way the cloth faces there (x, y, z), how far it may go behind, how fast it is drawn back there (per second; 0: not at all), and three unused. */
export const TARGET = 16;

/** A cloth's constraints, in the order they run. Each list is one block of 32-bit numbers, read as whole numbers (`...Index`) or floats (`...Value`). */
export interface Constraints {
  edgeCount: number;
  edgeIndex: Uint32Array;
  edgeValue: Float32Array;
  /** Where each colour of the edges ends. */
  edgeColors: Uint32Array;
  foldCount: number;
  foldIndex: Uint32Array;
  foldValue: Float32Array;
  foldColors: Uint32Array;
  /** One tether for each particle. */
  tetherIndex: Uint32Array;
  tetherValue: Float32Array;
  /** The faces at each particle: `faceList[faceStart[i]]` up to `faceList[faceStart[i + 1]]`. */
  faceStart: Uint32Array;
  faceList: Uint32Array;
}

type Triple = [number, number, number];

interface Edge {
  a: number;
  b: number;
  rest: number;
  compliance: number;
}

interface Fold {
  v: [number, number, number, number];
  angle: number;
  compliance: number;
}

/**
 * Puts `items` in colour order (keeping their order within a colour) and returns them with
 * where each colour ends. `moved` lists the particles an item moves; each item gets the
 * first colour none of them has used.
 */
function byColor<T>(items: T[], count: number, moved: (item: T) => number[]): { sorted: T[]; ends: Uint32Array } {
  // Which colours each particle's constraints have used so far, 32 to a number.
  const used: number[][] = Array.from({ length: count }, () => []);
  const has = (particle: number, color: number): boolean => ((used[particle][color >>> 5] ?? 0) & (1 << (color & 31))) !== 0;
  let most = 0;
  const colors = items.map((item) => {
    const particles = moved(item);
    let color = 0;
    while (particles.some((p) => has(p, color))) color++;
    for (const p of particles) {
      const words = used[p];
      while (words.length <= color >>> 5) words.push(0);
      words[color >>> 5] |= 1 << (color & 31);
    }
    most = Math.max(most, color + 1);
    return color;
  });
  const sorted: T[] = [];
  const ends = new Uint32Array(most);
  for (let color = 0; color < most; color++) {
    for (let i = 0; i < items.length; i++) if (colors[i] === color) sorted.push(items[i]);
    ends[color] = sorted.length;
  }
  return { sorted, ends };
}

/**
 * Makes a cloth's constraints from its triangles, as Jolt's `CreateConstraints` does. The
 * arithmetic is in 32-bit floats, as in Z3D's engine: it decides which edges there are and
 * the order they run in.
 */
export function buildConstraints(setup: Setup): Constraints {
  const { rest, invMass, faces } = setup;
  const count = invMass.length;
  const free = (i: number): boolean => invMass[i] > 0;
  const bend: Bend = setup.bendCompliance < 0 ? "none" : setup.bend;
  const sub = (a: number, b: number): Triple => [f(rest[a * 3] - rest[b * 3]), f(rest[a * 3 + 1] - rest[b * 3 + 1]), f(rest[a * 3 + 2] - rest[b * 3 + 2])];
  const dot = (a: Triple, b: Triple): number => f(f(f(a[0] * b[0]) + f(a[1] * b[1])) + f(a[2] * b[2]));
  const cross = (a: Triple, b: Triple): Triple => [f(f(a[1] * b[2]) - f(b[1] * a[2])), f(f(a[2] * b[0]) - f(b[2] * a[0])), f(f(a[0] * b[1]) - f(b[0] * a[1]))];
  const distance = (a: number, b: number): number => {
    const d = sub(a, b);
    return f(Math.sqrt(dot(d, d)));
  };

  // Every side of every face, sides between the same two particles next to each other.
  // `slot` is its face × 3 + which of the face's sides.
  const sides: { a: number; b: number; slot: number }[] = [];
  for (let slot = 0; slot < faces.length; slot++) {
    const v0 = faces[slot];
    const v1 = faces[slot - (slot % 3) + ((slot + 1) % 3)];
    sides.push({ a: Math.min(v0, v1), b: Math.max(v0, v1), slot });
  }
  sides.sort((x, y) => x.a - y.a || x.b - y.b || x.slot - y.slot);

  let edges: Edge[] = [];
  let folds: Fold[] = [];
  // An edge only where one end can move.
  const addEdge = (a: number, b: number, compliance: number): void => {
    if (free(a) || free(b)) edges.push({ a, b, rest: distance(a, b), compliance });
  };
  // The angle between two triangles on the side x0..x1 with far corners x2 and x3 (how Jolt
  // measures it at rest).
  const restAngle = (x0: number, x1: number, x2: number, x3: number): number => {
    const e0 = sub(x1, x0);
    const n1 = cross(e0, sub(x2, x0));
    const n2 = cross(sub(x3, x0), e0);
    const denom = f(Math.sqrt(f(dot(n1, n1) * dot(n2, n2))));
    if (denom < 1.0e-12) return 0;
    const sign = dot(cross(n2, n1), e0) < 0 ? -1 : 1;
    return f(sign * f(Math.acos(Math.min(Math.max(f(dot(n1, n2) / denom), -1), 1))));
  };
  // Two triangles make a quad when they lie in a plane and their far corners are square to
  // each other, within 8 degrees.
  const tolerance = f(8 * f(f(Math.PI) / 180));
  const sin = f(Math.sin(tolerance));
  const cos = f(Math.cos(tolerance));
  const sqSin = f(sin * sin);
  const sqCos = f(cos * cos);
  const compliance = f(setup.compliance);
  const shearCompliance = f(setup.shearCompliance);
  const bendCompliance = f(setup.bendCompliance);
  for (let i = 0; i < sides.length; ) {
    const e0 = sides[i];
    let isShear = false;
    let j = i + 1;
    while (j < sides.length && sides[j].a === e0.a && sides[j].b === e0.b) {
      const e1 = sides[j];
      j++;
      const f0 = e0.slot - (e0.slot % 3);
      const f1 = e1.slot - (e1.slot % 3);
      const far0 = faces[f0 + ((e0.slot + 2) % 3)];
      const far1 = faces[f1 + ((e1.slot + 2) % 3)];
      // Two triangles back to back.
      if (far0 === far1) continue;
      const n0 = cross(sub(faces[f0 + 2], faces[f0]), sub(faces[f0 + 1], faces[f0]));
      const n1 = cross(sub(faces[f1 + 2], faces[f1]), sub(faces[f1 + 1], faces[f1]));
      const facing = dot(n0, n1);
      if (facing > 0 && f(facing * facing) > f(f(sqCos * dot(n0, n0)) * dot(n1, n1))) {
        const d0 = sub(far0, e0.a);
        const d1 = sub(far1, e0.a);
        const along = dot(d0, d1);
        if (f(along * along) < f(f(sqSin * dot(d0, d0)) * dot(d1, d1))) {
          addEdge(far0, far1, shearCompliance);
          isShear = true;
        }
      }
      if (bend === "distance") {
        if (!isShear) addEdge(far0, far1, bendCompliance);
      } else if (bend === "dihedral") {
        if (free(far0) || free(far1)) folds.push({ v: [e0.a, e0.b, far0, far1], angle: restAngle(e0.a, e0.b, far0, far1), compliance: bendCompliance });
      }
    }
    addEdge(e0.a, e0.b, isShear ? shearCompliance : compliance);
    i = j;
  }

  // For each particle, the nearest held one along the edges and how far that is (`NONE` and
  // `FREE` where no held particle can be reached).
  const around: number[][] = Array.from({ length: count }, () => []);
  for (const edge of edges) {
    around[edge.a].push(edge.b);
    around[edge.b].push(edge.a);
  }
  const nearest = new Uint32Array(count).fill(NONE);
  const far = new Float32Array(count).fill(FREE);
  // Open places, the nearest first (the lowest particle first among equals): a heap.
  const openFar: number[] = [];
  const openAt: number[] = [];
  const before = (x: number, y: number): boolean => openFar[x] < openFar[y] || (openFar[x] === openFar[y] && openAt[x] < openAt[y]);
  const swap = (x: number, y: number): void => {
    [openFar[x], openFar[y]] = [openFar[y], openFar[x]];
    [openAt[x], openAt[y]] = [openAt[y], openAt[x]];
  };
  const open = (soFar: number, at: number): void => {
    openFar.push(soFar);
    openAt.push(at);
    let i = openFar.length - 1;
    while (i > 0) {
      const parent = (i - 1) >> 1;
      if (!before(i, parent)) break;
      swap(i, parent);
      i = parent;
    }
  };
  for (let i = 0; i < count; i++) {
    if (invMass[i] !== 0) continue;
    nearest[i] = i;
    far[i] = 0;
    open(0, i);
  }
  while (openFar.length > 0) {
    const soFar = openFar[0];
    const at = openAt[0];
    const last = openFar.length - 1;
    swap(0, last);
    openFar.pop();
    openAt.pop();
    for (let i = 0; ; ) {
      const left = i * 2 + 1;
      const right = left + 1;
      let first = i;
      if (left < last && before(left, first)) first = left;
      if (right < last && before(right, first)) first = right;
      if (first === i) break;
      swap(i, first);
      i = first;
    }
    if (soFar > far[at]) continue;
    for (const next of around[at]) {
      const reached = f(soFar + distance(next, at));
      if (reached < far[next]) {
        far[next] = reached;
        nearest[next] = nearest[at];
        open(reached, next);
      }
    }
  }

  // Tethers: each free particle stays within its rest distance of the nearest held one.
  const tetherIndex = new Uint32Array(count * TETHER);
  const tetherValue = new Float32Array(tetherIndex.buffer);
  const tetherStretch = f(setup.tetherStretch);
  for (let v = 0; v < count; v++) {
    const anchor = nearest[v];
    if (setup.tether === "none" || !free(v) || anchor === NONE) {
      tetherIndex[v * TETHER] = NONE;
      continue;
    }
    tetherIndex[v * TETHER] = anchor;
    tetherValue[v * TETHER + 1] = f((setup.tether === "straight" ? distance(v, anchor) : far[v]) * tetherStretch);
  }

  // The order they run in: those nearest held particles first, colour by colour.
  const near = (particles: number[]): number => particles.reduce((least, p) => Math.min(least, far[p]), FREE);
  const lowest = (particles: number[]): number => Math.min(...particles);
  const ordered = <T>(items: T[], particles: (item: T) => number[]): T[] =>
    items
      .map((item) => ({ item, near: near(particles(item)), lowest: lowest(particles(item)) }))
      .sort((x, y) => (x.near < y.near ? -1 : x.near > y.near ? 1 : x.lowest - y.lowest))
      .map((keyed) => keyed.item);
  const moved = (particles: number[]): number[] => particles.filter(free);
  const edgesBy = byColor(
    ordered(edges, (e) => [e.a, e.b]),
    count,
    (e) => moved([e.a, e.b]),
  );
  const foldsBy = byColor(
    ordered(folds, (fold) => fold.v),
    count,
    (fold) => moved(fold.v),
  );
  edges = edgesBy.sorted;
  folds = foldsBy.sorted;

  const edgeIndex = new Uint32Array(edges.length * EDGE);
  const edgeValue = new Float32Array(edgeIndex.buffer);
  edges.forEach((edge, i) => {
    edgeIndex[i * EDGE] = edge.a;
    edgeIndex[i * EDGE + 1] = edge.b;
    edgeValue[i * EDGE + 2] = edge.rest;
    edgeValue[i * EDGE + 3] = edge.compliance;
  });
  const foldIndex = new Uint32Array(folds.length * FOLD);
  const foldValue = new Float32Array(foldIndex.buffer);
  folds.forEach((fold, i) => {
    foldIndex.set(fold.v, i * FOLD);
    foldValue[i * FOLD + 4] = fold.angle;
    foldValue[i * FOLD + 5] = fold.compliance;
  });

  // The faces at each particle (the air's push and the backstop's normals go by them).
  const faceStart = new Uint32Array(count + 1);
  for (const v of faces) faceStart[v + 1]++;
  for (let v = 0; v < count; v++) faceStart[v + 1] += faceStart[v];
  const next = faceStart.slice();
  const faceList = new Uint32Array(faces.length);
  for (let slot = 0; slot < faces.length; slot++) faceList[next[faces[slot]]++] = (slot - (slot % 3)) / 3;

  return { edgeCount: edges.length, edgeIndex, edgeValue, edgeColors: edgesBy.ends, foldCount: folds.length, foldIndex, foldValue, foldColors: foldsBy.ends, tetherIndex, tetherValue, faceStart, faceList };
}

/** The air for a step. */
export interface Air {
  wind: Wind;
  time: number;
  drag: number;
  lift: number;
}

/** Numbers in a collider's pose for a step: its place against the origin (x, y, z) and its turn (x, y, z, w). */
export const POSE = 7;

/** Everything one step needs. A cloth's `Driver` makes it, and makes the next step's in the same one. */
export class Job {
  dt = 1 / 60;
  iterations = 6;
  /** With the cloth file's `gravity` already in it. */
  readonly gravity = new THREE.Vector3(0, -9.81, 0);
  damping = 0;
  friction = 0.2;
  /** Metres a particle keeps from a collider. */
  thickness = 0;
  maxSpeed = 500;
  backStopRadius = 40;
  /** What positions are kept against, in the world. */
  readonly origin = new THREE.Vector3();
  /**
   * Before anything else, every particle moves by `all` when `moves` (a jump with the
   * wearer, or the origin moving), stops if `stop`, and free ones then move by `carry`.
   */
  readonly all = new THREE.Matrix4();
  moves = false;
  stop = false;
  readonly carry = new THREE.Vector3();
  /** A place for every particle, to start from at rest (null: where they are). */
  places: Float32Array | null = null;
  /** `targetCount` targets, `TARGET` numbers each. */
  targetIndex = new Uint32Array(0);
  targetValue = new Float32Array(0);
  targetCount = 0;
  /** The colliders' shapes, and their poses (`POSE` numbers each). */
  readonly shapes: Shape[] = [];
  poses = new Float32Array(0);
  air: Air | null = null;
  /** Cloth's own friction (see `settle` in ./wind) against a wearer moving this fast. */
  settle = 0;
  readonly wearerVelocity = new THREE.Vector3();
  /** Metres the cloth's particles keep from each other (0: it passes through itself). */
  selfDistance = 0;

  /** Adds a collider where it is for this step, in the world. */
  collider(shape: Shape, place: THREE.Vector3, turn: THREE.Quaternion): void {
    const at = this.shapes.length * POSE;
    if (this.poses.length < at + POSE) {
      const grown = new Float32Array(Math.max(at + POSE, this.poses.length * 2));
      grown.set(this.poses);
      this.poses = grown;
    }
    this.shapes.push(shape);
    this.poses[at] = place.x - this.origin.x;
    this.poses[at + 1] = place.y - this.origin.y;
    this.poses[at + 2] = place.z - this.origin.z;
    this.poses[at + 3] = turn.x;
    this.poses[at + 4] = turn.y;
    this.poses[at + 5] = turn.z;
    this.poses[at + 6] = turn.w;
  }

  /** As a new one. */
  clear(): void {
    this.dt = 1 / 60;
    this.iterations = 6;
    this.gravity.set(0, -9.81, 0);
    this.damping = 0;
    this.friction = 0.2;
    this.thickness = 0;
    this.maxSpeed = 500;
    this.backStopRadius = 40;
    this.origin.set(0, 0, 0);
    this.all.identity();
    this.moves = false;
    this.stop = false;
    this.carry.set(0, 0, 0);
    this.places = null;
    this.targetCount = 0;
    this.shapes.length = 0;
    this.air = null;
    this.settle = 0;
    this.wearerVelocity.set(0, 0, 0);
    this.selfDistance = 0;
  }
}

const point = new THREE.Vector3();
const shift = new THREE.Matrix4();
const turned = new THREE.Quaternion();

/** Moves each place in `places` (x, y, z after each other) by a matrix. */
function moveAll(places: Float32Array, matrix: THREE.Matrix4): void {
  const m = matrix.elements;
  for (let i = 0; i < places.length; i += 3) {
    const x = places[i];
    const y = places[i + 1];
    const z = places[i + 2];
    places[i] = m[0] * x + m[4] * y + m[8] * z + m[12];
    places[i + 1] = m[1] * x + m[5] * y + m[9] * z + m[13];
    places[i + 2] = m[2] * x + m[6] * y + m[10] * z + m[14];
  }
}

/**
 * Turns where a cloth's joints are into each step's `Job`: the part of driving a cloth that
 * the CPU does whichever solver runs the step.
 */
export class Driver {
  /** What positions are kept against, in the world. */
  readonly origin = new THREE.Vector3();
  // Where the joints had each particle at the step before, and have it now (against the
  // origin), and the way the cloth faces there.
  private readonly before: Float32Array;
  private readonly now: Float32Array;
  private readonly normals: Float32Array;
  private readonly faceNormals: Float32Array;
  /** The particles with a limit: held ones, and those with a reach, a backstop or a drive. */
  private readonly limited: Uint32Array;
  private readonly isLimited: Uint8Array;
  private readonly backStops: boolean;
  /** Whether every particle was placed at the last step (not just the limited ones). */
  private whole = false;
  private started = false;
  private readonly job = new Job();

  constructor(model: ClothModel, origin: THREE.Vector3) {
    const count = model.count;
    this.origin.copy(origin);
    this.before = new Float32Array(count * 3);
    this.now = new Float32Array(count * 3);
    this.normals = new Float32Array(count * 3);
    this.faceNormals = new Float32Array(model.faces.length);
    this.backStops = model.backStop.some((b) => b >= 0);
    this.isLimited = new Uint8Array(count);
    const limited: number[] = [];
    for (let i = 0; i < count; i++) {
      if (model.maxDistance[i] >= 0 || (i < model.backStop.length && model.backStop[i] >= 0) || (i < model.drive.length && model.drive[i] > 0)) {
        limited.push(i);
        this.isLimited[i] = 1;
      }
    }
    this.limited = Uint32Array.from(limited);
    this.job.targetIndex = new Uint32Array(count * TARGET);
    this.job.targetValue = new Float32Array(this.job.targetIndex.buffer);
  }

  /** Starts a step's job. The origin moves to the cloth's root when it has got far from it. */
  begin(root: THREE.Vector3): Job {
    const job = this.job;
    job.clear();
    if (root.distanceTo(this.origin) > RECENTRE) this.moveOrigin(root, job, null);
    job.origin.copy(this.origin);
    return job;
  }

  /**
   * The cloth's wearer jumped from one place and facing to another: the cloth goes along as
   * it hangs, at rest.
   */
  jump(job: Job, fromPlace: THREE.Vector3, fromTurn: THREE.Quaternion, toPlace: THREE.Vector3, toTurn: THREE.Quaternion): void {
    turned.copy(fromTurn).invert().premultiply(toTurn);
    // In the world: to + turned × (place − from).
    const world = new THREE.Matrix4().makeRotationFromQuaternion(turned).setPosition(toPlace).multiply(shift.makeTranslation(-fromPlace.x, -fromPlace.y, -fromPlace.z));
    this.moveOrigin(toPlace, job, world);
    job.stop = true;
  }

  /** Puts the origin at `to`; `world` is how the particles move in the world meanwhile (null: they don't). */
  private moveOrigin(to: THREE.Vector3, job: Job, world: THREE.Matrix4 | null): void {
    const all = new THREE.Matrix4().makeTranslation(-to.x, -to.y, -to.z);
    if (world) all.multiply(world);
    all.multiply(shift.makeTranslation(this.origin.x, this.origin.y, this.origin.z));
    job.all.premultiply(all);
    job.moves = true;
    moveAll(this.before, all);
    moveAll(this.now, all);
    this.origin.copy(to);
    job.origin.copy(to);
  }

  /**
   * Says where the joints are now. `matrices` take the cloth's rest space to the world (each
   * joint's place × its inverse bind; 16 numbers each, column by column). `hold` keeps every
   * particle on its joints, `hard` starts every particle there at rest, and `still` says the
   * joints didn't move here from where they were (they jumped).
   */
  skin(job: Job, model: ClothModel, constraints: Constraints, matrices: Float64Array, hold: boolean, hard: boolean, still: boolean): void {
    const count = model.count;
    const { before, now, normals, origin } = this;
    const whole = hold || hard || this.backStops;
    const place = (i: number): void => {
      before[i * 3] = now[i * 3];
      before[i * 3 + 1] = now[i * 3 + 1];
      before[i * 3 + 2] = now[i * 3 + 2];
      skinnedPlace(model, matrices, i, point);
      now[i * 3] = point.x - origin.x;
      now[i * 3 + 1] = point.y - origin.y;
      now[i * 3 + 2] = point.z - origin.z;
    };
    if (whole) for (let i = 0; i < count; i++) place(i);
    else for (const i of this.limited) place(i);
    // Where there is no "before" to move on from, the joints were here all along.
    if (hard || still || !this.started) {
      before.set(now);
    } else if (whole && !this.whole) {
      for (let i = 0; i < count; i++) {
        if (this.isLimited[i]) continue;
        before[i * 3] = now[i * 3];
        before[i * 3 + 1] = now[i * 3 + 1];
        before[i * 3 + 2] = now[i * 3 + 2];
      }
    }
    this.whole = whole;
    this.started = true;

    // The way the cloth faces at each particle, from the faces around it.
    if (this.backStops) {
      const faces = model.faces;
      const faceNormals = this.faceNormals;
      for (let t = 0; t < faces.length; t += 3) {
        const a = faces[t] * 3;
        const b = faces[t + 1] * 3;
        const c = faces[t + 2] * 3;
        const e1x = now[b] - now[a];
        const e1y = now[b + 1] - now[a + 1];
        const e1z = now[b + 2] - now[a + 2];
        const e2x = now[c] - now[a];
        const e2y = now[c + 1] - now[a + 1];
        const e2z = now[c + 2] - now[a + 2];
        const nx = e1y * e2z - e1z * e2y;
        const ny = e1z * e2x - e1x * e2z;
        const nz = e1x * e2y - e1y * e2x;
        const length = Math.sqrt(nx * nx + ny * ny + nz * nz);
        const scale = length > 0 ? 1 / length : 0;
        faceNormals[t] = nx * scale;
        faceNormals[t + 1] = ny * scale;
        faceNormals[t + 2] = nz * scale;
      }
      for (let i = 0; i < count; i++) {
        let nx = 0;
        let ny = 0;
        let nz = 0;
        for (let k = constraints.faceStart[i]; k < constraints.faceStart[i + 1]; k++) {
          const t = constraints.faceList[k] * 3;
          nx += faceNormals[t];
          ny += faceNormals[t + 1];
          nz += faceNormals[t + 2];
        }
        const length = Math.sqrt(nx * nx + ny * ny + nz * nz);
        const scale = length > 0 ? 1 / length : 0;
        normals[i * 3] = nx * scale;
        normals[i * 3 + 1] = ny * scale;
        normals[i * 3 + 2] = nz * scale;
      }
    }

    const index = job.targetIndex;
    const value = job.targetValue;
    let targets = 0;
    const target = (i: number): void => {
      const at = targets * TARGET;
      const most = model.maxDistance[i];
      value[at] = before[i * 3];
      value[at + 1] = before[i * 3 + 1];
      value[at + 2] = before[i * 3 + 2];
      index[at + 3] = i;
      value[at + 4] = now[i * 3];
      value[at + 5] = now[i * 3 + 1];
      value[at + 6] = now[i * 3 + 2];
      value[at + 7] = hold ? 0 : most < 0 ? FREE : most;
      value[at + 8] = normals[i * 3];
      value[at + 9] = normals[i * 3 + 1];
      value[at + 10] = normals[i * 3 + 2];
      value[at + 11] = i < model.backStop.length && model.backStop[i] >= 0 ? model.backStop[i] : FREE;
      value[at + 12] = i < model.drive.length ? model.drive[i] : 0;
      value[at + 13] = 0;
      value[at + 14] = 0;
      value[at + 15] = 0;
      targets++;
    };
    if (hold) for (let i = 0; i < count; i++) target(i);
    else for (const i of this.limited) target(i);
    job.targetCount = targets;
    // (The solver takes them before the next step's `skin` changes them.)
    if (hard) job.places = now;
  }
}

// A collider's plane nearest a point, as `planeOf` leaves it: how deep the point is in the
// shape (negative outside), a point on the plane and its normal.
let depth = 0;
let onX = 0;
let onY = 0;
let onZ = 0;
let outX = 0;
let outY = 0;
let outZ = 0;

/** A shape's plane nearest a point in its own space, into the numbers above. */
function planeOf(shape: Shape, x: number, y: number, z: number): void {
  if (shape.kind === "sphere") {
    const distance = Math.sqrt(x * x + y * y + z * z);
    if (distance > 0) {
      outX = x / distance;
      outY = y / distance;
      outZ = z / distance;
    } else {
      outX = 0;
      outY = 1;
      outZ = 0;
    }
    depth = shape.radius - distance;
    onX = outX * shape.radius;
    onY = outY * shape.radius;
    onZ = outZ * shape.radius;
  } else if (shape.kind === "capsule") {
    if (Math.abs(y) <= shape.halfLength) {
      const distance = Math.sqrt(x * x + z * z);
      if (distance > 0) {
        outX = x / distance;
        outZ = z / distance;
      } else {
        outX = 1;
        outZ = 0;
      }
      outY = 0;
      depth = shape.radius - distance;
      onX = outX * shape.radius;
      onY = 0;
      onZ = outZ * shape.radius;
    } else {
      const centre = y < 0 || Object.is(y, -0) ? -shape.halfLength : shape.halfLength;
      const dy = y - centre;
      const distance = Math.sqrt(x * x + dy * dy + z * z);
      outX = x / distance;
      outY = dy / distance;
      outZ = z / distance;
      depth = shape.radius - distance;
      onX = outX * shape.radius;
      onY = centre + outY * shape.radius;
      onZ = outZ * shape.radius;
    }
  } else {
    const half = shape.half;
    const cx = Math.min(Math.max(x, -half.x), half.x);
    const cy = Math.min(Math.max(y, -half.y), half.y);
    const cz = Math.min(Math.max(z, -half.z), half.z);
    if (cx === x && cy === y && cz === z) {
      // Inside: out through the nearest face.
      const dx = half.x - Math.abs(x);
      const dy = half.y - Math.abs(y);
      const dz = half.z - Math.abs(z);
      const sign = (value: number): number => (value < 0 || Object.is(value, -0) ? -1 : 1);
      outX = outY = outZ = 0;
      if (dx <= dy && dx <= dz) {
        outX = sign(x);
        depth = dx;
      } else if (dy <= dz) {
        outY = sign(y);
        depth = dy;
      } else {
        outZ = sign(z);
        depth = dz;
      }
      onX = outX * half.x;
      onY = outY * half.y;
      onZ = outZ * half.z;
    } else {
      const dx = x - cx;
      const dy = y - cy;
      const dz = z - cz;
      const distance = Math.sqrt(dx * dx + dy * dy + dz * dz);
      depth = -distance;
      onX = cx;
      onY = cy;
      onZ = cz;
      outX = dx / distance;
      outY = dy / distance;
      outZ = dz / distance;
    }
  }
}

/** For checking `planeOf`: how deep a point is in a shape, a point on the plane nearest it, and the plane's normal. */
export function planeAt(shape: Shape, x: number, y: number, z: number): { depth: number; on: [number, number, number]; normal: [number, number, number] } {
  planeOf(shape, x, y, z);
  return { depth, on: [onX, onY, onZ], normal: [outX, outY, outZ] };
}

const pushed = noPush();

/** A cloth simulated here. Positions are against `origin`: x, y, z after each other. */
export class Solver {
  readonly positions: Float32Array;
  readonly velocities: Float32Array;
  /** What the positions are kept against, in the world. */
  readonly origin = new THREE.Vector3();
  private readonly faces: Uint32Array;
  private readonly invMass: Float32Array;
  private readonly previous: Float32Array;
  /** Each free particle's collider plane for the step, four numbers each (a normal of nothing: none). */
  private readonly planes: Float32Array;
  /** How far inside its colliders each may be (`ClothModel.slack`). */
  private readonly slack: Float32Array;
  private readonly scratch: Float32Array;
  /** Where the particles are at rest (two that are near each other there stay so). */
  private readonly rest: Float32Array;
  // What a cloth keeps off itself by, made when it first does. The grid: the first particle
  // in each cell, then for each particle the next one in its cell. The cell each particle is
  // in (x, y, z). The particles near each one for this step, `NEAR_MOST` apiece (`NONE` ends
  // a list).
  private grid: Uint32Array | null = null;
  private cell: Int32Array | null = null;
  private near: Uint32Array | null = null;

  /** A cloth at rest where `places` say (against `origin`). */
  constructor(
    readonly constraints: Constraints,
    model: ClothModel,
    places: Float32Array,
    origin: THREE.Vector3,
  ) {
    const count = model.count;
    this.faces = model.faces;
    this.invMass = model.invMass;
    this.positions = places.slice();
    this.velocities = new Float32Array(count * 3);
    this.origin.copy(origin);
    this.previous = places.slice();
    this.planes = new Float32Array(count * 4);
    this.slack = model.slack.length === count ? model.slack.slice() : new Float32Array(count);
    this.scratch = new Float32Array(count * 3);
    this.rest = model.rest;
  }

  /** Runs one step. */
  run(job: Job): void {
    this.start(job);
    this.air(job);
    this.findPlanes(job);
    if (job.selfDistance > 0) this.neighbours(job.selfDistance);
    const iterations = Math.max(job.iterations, 1);
    const dt = job.dt / iterations;
    for (let iteration = 1; iteration <= iterations; iteration++) {
      this.integrate(job, dt);
      this.folds(dt);
      this.targets(job, iteration / iterations, dt);
      this.edges(dt);
      this.finish(job, dt);
      if (iteration === iterations) {
        const most = job.maxSpeed * job.maxSpeed;
        const v = this.velocities;
        for (let i = 0; i < v.length; i += 3) {
          const speed = v[i] * v[i] + v[i + 1] * v[i + 1] + v[i + 2] * v[i + 2];
          if (speed <= most) continue;
          const scale = Math.sqrt(most / speed);
          v[i] *= scale;
          v[i + 1] *= scale;
          v[i + 2] *= scale;
        }
      }
      if (job.selfDistance > 0) this.repel(job, dt);
    }
  }

  /** Jumps, the origin moving, being carried along, and starting over. */
  private start(job: Job): void {
    this.origin.copy(job.origin);
    const p = this.positions;
    const v = this.velocities;
    if (job.moves) moveAll(p, job.all);
    if (job.stop) v.fill(0);
    if (job.carry.x !== 0 || job.carry.y !== 0 || job.carry.z !== 0) {
      for (let i = 0; i < this.invMass.length; i++) {
        if (this.invMass[i] <= 0) continue;
        p[i * 3] += job.carry.x;
        p[i * 3 + 1] += job.carry.y;
        p[i * 3 + 2] += job.carry.z;
      }
    }
    if (job.places) {
      p.set(job.places);
      v.fill(0);
    }
  }

  /** The air's push and the cloth's own friction, on the velocities. */
  private air(job: Job): void {
    const air = job.air;
    const p = this.positions;
    const v = this.velocities;
    if (air && (air.drag > 0 || air.lift > 0)) {
      const { faces, scratch, invMass } = this;
      const ox = this.origin.x;
      const oy = this.origin.y;
      const oz = this.origin.z;
      scratch.fill(0);
      for (let t = 0; t < faces.length; t += 3) {
        const a = faces[t] * 3;
        const b = faces[t + 1] * 3;
        const c = faces[t + 2] * 3;
        const ownX = (v[a] + v[b] + v[c]) / 3;
        const ownY = (v[a + 1] + v[b + 1] + v[c + 1]) / 3;
        const ownZ = (v[a + 2] + v[b + 2] + v[c + 2]) / 3;
        if (!facePush(air.wind, air.time, air.drag, air.lift, p[a] + ox, p[a + 1] + oy, p[a + 2] + oz, p[b] + ox, p[b + 1] + oy, p[b + 2] + oz, p[c] + ox, p[c + 1] + oy, p[c + 2] + oz, ownX, ownY, ownZ, pushed)) continue;
        for (let k = 0; k < 3; k++) {
          const particle = faces[t + k];
          const weight = invMass[particle];
          if (weight <= 0) continue;
          const change = (job.dt * weight) / 3;
          const along = Math.min(pushed.dragForce * change, pushed.speed * 0.9);
          const side = Math.min(pushed.liftForce * change, pushed.speed * 0.5);
          scratch[particle * 3] += pushed.alongX * along + pushed.acrossX * side;
          scratch[particle * 3 + 1] += pushed.alongY * along + pushed.acrossY * side;
          scratch[particle * 3 + 2] += pushed.alongZ * along + pushed.acrossZ * side;
        }
      }
      for (let i = 0; i < v.length; i++) v[i] += scratch[i];
    }
    if (job.settle > 0) settle(job.settle, job.dt, job.wearerVelocity, this.invMass, v);
  }

  /** Each free particle's plane: that of the collider it is deepest in, or nearest to. */
  private findPlanes(job: Job): void {
    const planes = this.planes;
    const p = this.positions;
    const poses = job.poses;
    planes.fill(0);
    if (job.shapes.length === 0) return;
    for (let i = 0; i < this.invMass.length; i++) {
      if (this.invMass[i] <= 0) continue;
      let deepest = -Infinity;
      for (let c = 0; c < job.shapes.length; c++) {
        const at = c * POSE;
        const qx = poses[at + 3];
        const qy = poses[at + 4];
        const qz = poses[at + 5];
        const qw = poses[at + 6];
        // Into the collider's own space: its turn, the other way.
        const dx = p[i * 3] - poses[at];
        const dy = p[i * 3 + 1] - poses[at + 1];
        const dz = p[i * 3 + 2] - poses[at + 2];
        let tx = 2 * (dy * qz - dz * qy);
        let ty = 2 * (dz * qx - dx * qz);
        let tz = 2 * (dx * qy - dy * qx);
        planeOf(job.shapes[c], dx + qw * tx + (ty * qz - tz * qy), dy + qw * ty + (tz * qx - tx * qz), dz + qw * tz + (tx * qy - ty * qx));
        if (depth <= deepest) continue;
        deepest = depth;
        // And back out: the normal, and the point on the plane.
        tx = 2 * (qy * outZ - qz * outY);
        ty = 2 * (qz * outX - qx * outZ);
        tz = 2 * (qx * outY - qy * outX);
        const nx = outX + qw * tx + (qy * tz - qz * ty);
        const ny = outY + qw * ty + (qz * tx - qx * tz);
        const nz = outZ + qw * tz + (qx * ty - qy * tx);
        tx = 2 * (qy * onZ - qz * onY);
        ty = 2 * (qz * onX - qx * onZ);
        tz = 2 * (qx * onY - qy * onX);
        const px = poses[at] + onX + qw * tx + (qy * tz - qz * ty);
        const py = poses[at + 1] + onY + qw * ty + (qz * tx - qx * tz);
        const pz = poses[at + 2] + onZ + qw * tz + (qx * ty - qy * tx);
        planes[i * 4] = nx;
        planes[i * 4 + 1] = ny;
        planes[i * 4 + 2] = nz;
        planes[i * 4 + 3] = -(nx * px + ny * py + nz * pz) + this.slack[i];
      }
    }
  }

  /**
   * Lists the particles near each free one for the step: those within `NEAR_REACH` times
   * `distance` of it now that aren't nearer than `distance` at rest.
   */
  private neighbours(distance: number): void {
    const count = this.invMass.length;
    const cells = gridCells(count);
    const p = this.positions;
    const rest = this.rest;
    // (32-bit floats decide the cells, as in Z3D's engine.)
    const reach = f(f(distance) * f(NEAR_REACH));
    const grid = (this.grid ??= new Uint32Array(cells + count));
    const cell = (this.cell ??= new Int32Array(count * 3));
    const near = (this.near ??= new Uint32Array(count * NEAR_MOST));
    const slotOf = (x: number, y: number, z: number): number => ((Math.imul(x, 73856093) ^ Math.imul(y, 19349663) ^ Math.imul(z, 83492791)) & (cells - 1)) >>> 0;
    grid.fill(NONE);
    for (let i = 0; i < count; i++) {
      const x = (cell[i * 3] = Math.floor(f(p[i * 3] / reach)));
      const y = (cell[i * 3 + 1] = Math.floor(f(p[i * 3 + 1] / reach)));
      const z = (cell[i * 3 + 2] = Math.floor(f(p[i * 3 + 2] / reach)));
      const slot = slotOf(x, y, z);
      grid[cells + i] = grid[slot];
      grid[slot] = i;
    }
    near.fill(NONE);
    const reachSq = reach * reach;
    const distanceSq = distance * distance;
    for (let i = 0; i < count; i++) {
      if (this.invMass[i] <= 0) continue;
      const ownX = cell[i * 3];
      const ownY = cell[i * 3 + 1];
      const ownZ = cell[i * 3 + 2];
      const px = p[i * 3];
      const py = p[i * 3 + 1];
      const pz = p[i * 3 + 2];
      let found = 0;
      around: for (let dz = -1; dz <= 1; dz++) {
        for (let dy = -1; dy <= 1; dy++) {
          for (let dx = -1; dx <= 1; dx++) {
            const cx = (ownX + dx) | 0;
            const cy = (ownY + dy) | 0;
            const cz = (ownZ + dz) | 0;
            let other = grid[slotOf(cx, cy, cz)];
            for (let seen = 0; other !== NONE && seen < CELL_MOST; seen++) {
              const j = other;
              other = grid[cells + j];
              // Other cells land in the same place in the grid: only the particles really
              // in this one count, so none counts twice.
              if (j === i || cell[j * 3] !== cx || cell[j * 3 + 1] !== cy || cell[j * 3 + 2] !== cz) continue;
              const ax = px - p[j * 3];
              const ay = py - p[j * 3 + 1];
              const az = pz - p[j * 3 + 2];
              if (ax * ax + ay * ay + az * az >= reachSq) continue;
              const rx = rest[i * 3] - rest[j * 3];
              const ry = rest[i * 3 + 1] - rest[j * 3 + 1];
              const rz = rest[i * 3 + 2] - rest[j * 3 + 2];
              if (rx * rx + ry * ry + rz * rz < distanceSq) continue;
              near[i * NEAR_MOST + found] = j;
              found++;
              if (found === NEAR_MOST) break around;
            }
          }
        }
      }
    }
  }

  /**
   * Keeps the cloth off itself, after a small step's velocities are taken: each free
   * particle moves away from those listed near it that are nearer than the job's
   * `selfDistance`, by the average of what each asks of it, and loses what speed it had
   * towards them (and, by the cloth's friction, across them). All of them go by where the
   * others were before any moved.
   */
  private repel(job: Job, dt: number): void {
    const near = this.near;
    if (!near) return;
    const distance = job.selfDistance;
    const distanceSq = distance * distance;
    const p = this.positions;
    const v = this.velocities;
    const w = this.invMass;
    // The moves go where the places before the small step were (the next one sets those
    // again), the changes of velocity into the scratch list.
    const moves = this.previous;
    const slows = this.scratch;
    for (let i = 0; i < w.length; i++) {
      const at = i * 3;
      moves[at] = moves[at + 1] = moves[at + 2] = 0;
      slows[at] = slows[at + 1] = slows[at + 2] = 0;
      const weight = w[i];
      if (weight <= 0) continue;
      let pushX = 0;
      let pushY = 0;
      let pushZ = 0;
      let slowX = 0;
      let slowY = 0;
      let slowZ = 0;
      let pushes = 0;
      for (let k = i * NEAR_MOST; k < (i + 1) * NEAR_MOST; k++) {
        const j = near[k];
        if (j === NONE) break;
        const dx = p[at] - p[j * 3];
        const dy = p[at + 1] - p[j * 3 + 1];
        const dz = p[at + 2] - p[j * 3 + 2];
        const nowSq = dx * dx + dy * dy + dz * dz;
        if (nowSq >= distanceSq || nowSq < 1.0e-12) continue;
        const now = Math.sqrt(nowSq);
        const awayX = dx / now;
        const awayY = dy / now;
        const awayZ = dz / now;
        const share = weight / (weight + w[j]);
        const deep = distance - now;
        pushX += awayX * (deep * share);
        pushY += awayY * (deep * share);
        pushZ += awayZ * (deep * share);
        const againstX = v[at] - v[j * 3];
        const againstY = v[at + 1] - v[j * 3 + 1];
        const againstZ = v[at + 2] - v[j * 3 + 2];
        const towards = againstX * awayX + againstY * awayY + againstZ * awayZ;
        const acrossX = againstX - awayX * towards;
        const acrossY = againstY - awayY * towards;
        const acrossZ = againstZ - awayZ * towards;
        const speed = Math.sqrt(acrossX * acrossX + acrossY * acrossY + acrossZ * acrossZ);
        if (speed > 0) {
          const lost = share * Math.min((job.friction * deep) / (speed * dt), 1);
          slowX -= acrossX * lost;
          slowY -= acrossY * lost;
          slowZ -= acrossZ * lost;
        }
        if (towards < 0) {
          slowX -= awayX * (towards * share);
          slowY -= awayY * (towards * share);
          slowZ -= awayZ * (towards * share);
        }
        pushes++;
      }
      if (pushes > 0) {
        moves[at] = pushX / pushes;
        moves[at + 1] = pushY / pushes;
        moves[at + 2] = pushZ / pushes;
        slows[at] = slowX / pushes;
        slows[at + 1] = slowY / pushes;
        slows[at + 2] = slowZ / pushes;
      }
    }
    for (let i = 0; i < p.length; i++) {
      p[i] += moves[i];
      v[i] += slows[i];
    }
  }

  private integrate(job: Job, dt: number): void {
    const keep = Math.max(1 - job.damping * dt, 0);
    const p = this.positions;
    const v = this.velocities;
    const gx = job.gravity.x * dt;
    const gy = job.gravity.y * dt;
    const gz = job.gravity.z * dt;
    for (let i = 0; i < this.invMass.length; i++) {
      const at = i * 3;
      if (this.invMass[i] > 0) {
        v[at] = (v[at] + gx) * keep;
        v[at + 1] = (v[at + 1] + gy) * keep;
        v[at + 2] = (v[at + 2] + gz) * keep;
      }
      this.previous[at] = p[at];
      this.previous[at + 1] = p[at + 1];
      this.previous[at + 2] = p[at + 2];
      p[at] += v[at] * dt;
      p[at + 1] += v[at + 1] * dt;
      p[at + 2] += v[at + 2] * dt;
    }
  }

  private folds(dt: number): void {
    const { foldCount, foldIndex, foldValue } = this.constraints;
    if (foldCount === 0) return;
    const invDtSq = 1 / (dt * dt);
    const p = this.positions;
    const w = this.invMass;
    for (let k = 0; k < foldCount; k++) {
      const at = k * FOLD;
      const i0 = foldIndex[at];
      const i1 = foldIndex[at + 1];
      const i2 = foldIndex[at + 2];
      const i3 = foldIndex[at + 3];
      const a = i0 * 3;
      const b = i1 * 3;
      const c = i2 * 3;
      const d = i3 * 3;
      // The side the two triangles share.
      const ex = p[b] - p[a];
      const ey = p[b + 1] - p[a + 1];
      const ez = p[b + 2] - p[a + 2];
      const eLength = Math.sqrt(ex * ex + ey * ey + ez * ez);
      if (eLength < 1.0e-6) continue;
      const x1x2x = p[c] - p[b];
      const x1x2y = p[c + 1] - p[b + 1];
      const x1x2z = p[c + 2] - p[b + 2];
      const x1x3x = p[d] - p[b];
      const x1x3y = p[d + 1] - p[b + 1];
      const x1x3z = p[d + 2] - p[b + 2];
      const x0x2x = p[c] - p[a];
      const x0x2y = p[c + 1] - p[a + 1];
      const x0x2z = p[c + 2] - p[a + 2];
      const x0x3x = p[d] - p[a];
      const x0x3y = p[d + 1] - p[a + 1];
      const x0x3z = p[d + 2] - p[a + 2];
      // Each triangle's normal: (x2 − x0) × (x2 − x1) and (x3 − x1) × (x3 − x0).
      let n1x = x0x2y * x1x2z - x0x2z * x1x2y;
      let n1y = x0x2z * x1x2x - x0x2x * x1x2z;
      let n1z = x0x2x * x1x2y - x0x2y * x1x2x;
      let n2x = x1x3y * x0x3z - x1x3z * x0x3y;
      let n2y = x1x3z * x0x3x - x1x3x * x0x3z;
      let n2z = x1x3x * x0x3y - x1x3y * x0x3x;
      const n1Sq = n1x * n1x + n1y * n1y + n1z * n1z;
      const n2Sq = n2x * n2x + n2y * n2y + n2z * n2z;
      if (n1Sq * n2Sq < 1.0e-24) continue;
      // Which way it folds: (n2 × n1) · e.
      const side = (n2y * n1z - n2z * n1y) * ex + (n2z * n1x - n2x * n1z) * ey + (n2x * n1y - n2y * n1x) * ez;
      const cosine = Math.min(Math.max((n1x * n2x + n1y * n2y + n1z * n2z) / Math.sqrt(n1Sq * n2Sq), -1), 1);
      let error = (side < 0 ? -1 : 1) * Math.acos(cosine) - foldValue[at + 4];
      if (error > Math.PI) error -= 2 * Math.PI;
      else if (error < -Math.PI) error += 2 * Math.PI;
      n1x /= n1Sq;
      n1y /= n1Sq;
      n1z /= n1Sq;
      n2x /= n2Sq;
      n2y /= n2Sq;
      n2z /= n2Sq;
      const along2 = x1x2x * ex + x1x2y * ey + x1x2z * ez;
      const along3 = x1x3x * ex + x1x3y * ey + x1x3z * ez;
      const d0x = (n1x * along2 + n2x * along3) / eLength;
      const d0y = (n1y * along2 + n2y * along3) / eLength;
      const d0z = (n1z * along2 + n2z * along3) / eLength;
      const d2x = n1x * eLength;
      const d2y = n1y * eLength;
      const d2z = n1z * eLength;
      const d3x = n2x * eLength;
      const d3y = n2y * eLength;
      const d3z = n2z * eLength;
      const d1x = -d0x - d2x - d3x;
      const d1y = -d0y - d2y - d3y;
      const d1z = -d0z - d2z - d3z;
      const w0 = w[i0];
      const w1 = w[i1];
      const w2 = w[i2];
      const w3 = w[i3];
      const denom = w0 * (d0x * d0x + d0y * d0y + d0z * d0z) + w1 * (d1x * d1x + d1y * d1y + d1z * d1z) + w2 * (d2x * d2x + d2y * d2y + d2z * d2z) + w3 * (d3x * d3x + d3y * d3y + d3z * d3z) + foldValue[at + 5] * invDtSq;
      if (denom < 1.0e-12) continue;
      const lambda = error / denom;
      p[a] -= d0x * (lambda * w0);
      p[a + 1] -= d0y * (lambda * w0);
      p[a + 2] -= d0z * (lambda * w0);
      p[b] -= d1x * (lambda * w1);
      p[b + 1] -= d1y * (lambda * w1);
      p[b + 2] -= d1z * (lambda * w1);
      p[c] -= d2x * (lambda * w2);
      p[c + 1] -= d2y * (lambda * w2);
      p[c + 2] -= d2z * (lambda * w2);
      p[d] -= d3x * (lambda * w3);
      p[d + 1] -= d3y * (lambda * w3);
      p[d + 2] -= d3z * (lambda * w3);
    }
  }

  /**
   * Keeps particles by where their joints put them. `along` is how far through the step
   * this is: the joints' places go from where they were to where they are over it. `dt` is
   * the small step's.
   */
  private targets(job: Job, along: number, dt: number): void {
    const index = job.targetIndex;
    const value = job.targetValue;
    const p = this.positions;
    const radius = job.backStopRadius;
    for (let k = 0; k < job.targetCount; k++) {
      const at = k * TARGET;
      const i = index[at + 3] * 3;
      const sx = value[at] * (1 - along) + value[at + 4] * along;
      const sy = value[at + 1] * (1 - along) + value[at + 5] * along;
      const sz = value[at + 2] * (1 - along) + value[at + 6] * along;
      const most = value[at + 7];
      if (most <= 0) {
        p[i] = sx;
        p[i + 1] = sy;
        p[i + 2] = sz;
        continue;
      }
      const drive = value[at + 12];
      if (drive > 0) {
        // Drawn back towards where its joints put it.
        const pull = 1 - Math.exp(-drive * dt);
        p[i] += (sx - p[i]) * pull;
        p[i + 1] += (sy - p[i + 1]) * pull;
        p[i + 2] += (sz - p[i + 2]) * pull;
      }
      const backStop = value[at + 11];
      if (backStop < most) {
        // A ball behind the cloth that the particle stays out of.
        const nx = value[at + 8];
        const ny = value[at + 9];
        const nz = value[at + 10];
        const cx = sx - nx * (backStop + radius);
        const cy = sy - ny * (backStop + radius);
        const cz = sz - nz * (backStop + radius);
        const dx = p[i] - cx;
        const dy = p[i + 1] - cy;
        const dz = p[i + 2] - cz;
        const distanceSq = dx * dx + dy * dy + dz * dz;
        if (distanceSq < radius * radius) {
          const distance = Math.sqrt(distanceSq);
          if (distance > 0) {
            p[i] = cx + dx * (radius / distance);
            p[i + 1] = cy + dy * (radius / distance);
            p[i + 2] = cz + dz * (radius / distance);
          } else {
            p[i] = cx + nx * radius;
            p[i + 1] = cy + ny * radius;
            p[i + 2] = cz + nz * radius;
          }
        }
      }
      if (most < FREE) {
        const dx = p[i] - sx;
        const dy = p[i + 1] - sy;
        const dz = p[i + 2] - sz;
        const distanceSq = dx * dx + dy * dy + dz * dz;
        if (distanceSq > most * most) {
          const scale = Math.sqrt((most * most) / distanceSq);
          p[i] = sx + dx * scale;
          p[i + 1] = sy + dy * scale;
          p[i + 2] = sz + dz * scale;
        }
      }
    }
  }

  private edges(dt: number): void {
    const { edgeCount, edgeIndex, edgeValue } = this.constraints;
    const invDtSq = 1 / (dt * dt);
    const p = this.positions;
    const w = this.invMass;
    for (let k = 0; k < edgeCount; k++) {
      const at = k * EDGE;
      const i0 = edgeIndex[at];
      const i1 = edgeIndex[at + 1];
      const a = i0 * 3;
      const b = i1 * 3;
      const w0 = w[i0];
      const w1 = w[i1];
      const dx = p[b] - p[a];
      const dy = p[b + 1] - p[a + 1];
      const dz = p[b + 2] - p[a + 2];
      const length = Math.sqrt(dx * dx + dy * dy + dz * dz);
      const denom = length * (w0 + w1 + edgeValue[at + 3] * invDtSq);
      if (denom < 1.0e-12) continue;
      const scale = (length - edgeValue[at + 2]) / denom;
      p[a] += dx * scale * w0;
      p[a + 1] += dy * scale * w0;
      p[a + 2] += dz * scale * w0;
      p[b] -= dx * scale * w1;
      p[b + 1] -= dy * scale * w1;
      p[b + 2] -= dz * scale * w1;
    }
  }

  /** Tethers, each free particle's new velocity, and its collider's plane. */
  private finish(job: Job, dt: number): void {
    const { tetherIndex, tetherValue } = this.constraints;
    const p = this.positions;
    const v = this.velocities;
    const planes = this.planes;
    for (let i = 0; i < this.invMass.length; i++) {
      if (this.invMass[i] <= 0) continue;
      const at = i * 3;
      const anchor = tetherIndex[i * TETHER];
      if (anchor !== NONE) {
        const length = tetherValue[i * TETHER + 1];
        const dx = p[at] - p[anchor * 3];
        const dy = p[at + 1] - p[anchor * 3 + 1];
        const dz = p[at + 2] - p[anchor * 3 + 2];
        const distanceSq = dx * dx + dy * dy + dz * dz;
        if (distanceSq > length * length) {
          const scale = length / Math.sqrt(distanceSq);
          p[at] = p[anchor * 3] + dx * scale;
          p[at + 1] = p[anchor * 3 + 1] + dy * scale;
          p[at + 2] = p[anchor * 3 + 2] + dz * scale;
        }
      }
      let vx = (p[at] - this.previous[at]) / dt;
      let vy = (p[at + 1] - this.previous[at + 1]) / dt;
      let vz = (p[at + 2] - this.previous[at + 2]) / dt;
      const nx = planes[i * 4];
      const ny = planes[i * 4 + 1];
      const nz = planes[i * 4 + 2];
      if (nx * nx + ny * ny + nz * nz > 0.5) {
        const deep = -(nx * p[at] + ny * p[at + 1] + nz * p[at + 2] + planes[i * 4 + 3]) + job.thickness;
        if (deep > 0) {
          // Out of the shape. The velocity is already taken, so this adds none.
          p[at] += nx * deep;
          p[at + 1] += ny * deep;
          p[at + 2] += nz * deep;
          const into = nx * vx + ny * vy + nz * vz;
          const ax = vx - nx * into;
          const ay = vy - ny * into;
          const az = vz - nz * into;
          const speed = Math.sqrt(ax * ax + ay * ay + az * az);
          if (speed > 0) {
            const lost = Math.min((job.friction * deep) / (speed * dt), 1);
            vx -= ax * lost;
            vy -= ay * lost;
            vz -= az * lost;
          }
          vx -= nx * into;
          vy -= ny * into;
          vz -= nz * into;
        }
      }
      v[at] = vx;
      v[at + 1] = vy;
      v[at + 2] = vz;
    }
  }
}
