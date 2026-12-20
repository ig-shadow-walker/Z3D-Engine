// z3d's runtime for three.js games: what physics, navigation and z3d's commands work out from
// a collider's shape without the physics engine: a heightfield's samples and triangles, a
// mesh's triangles, a shape's outline (`z3d shot --colliders`), its triangles (what the
// navmesh is built from), and shapes written as text (`z3d physics cast "Sphere { radius: 0.5 }"`).

import * as THREE from "three/webgpu";
import { colliderFields, colliderKind, type Collider, type Heightfield, type XYZ } from "./components";

// ---------------------------------------------------------------------------------------
// Heightfields

/** Why a heightfield's fields don't make one, if they don't. */
export function heightfieldProblem(field: Heightfield): string | null {
  const { heights, columns, rows, scale, holes } = field;
  if (!(columns >= 2 && rows >= 2)) return `a Heightfield collider needs at least 2 columns and 2 rows of samples; it has ${columns} by ${rows}`;
  const samples = columns * rows;
  if (samples > 0xffffffff) return `a Heightfield collider of ${columns} by ${rows} samples is too big; split it into several`;
  if (heights.length !== samples) return `a Heightfield collider of ${columns} by ${rows} samples needs ${samples} heights; it has ${heights.length}`;
  if (holes.length !== 0 && holes.length !== samples) return `a Heightfield collider's holes are either empty or one per sample (${samples}); it has ${holes.length}`;
  const fine = (n: number) => Number.isFinite(n) && n > 0;
  if (!(fine(scale.x) && fine(scale.y) && fine(scale.z))) return `a Heightfield collider's scale must be more than 0 on every axis; it's [${scale.x}, ${scale.y}, ${scale.z}]`;
  for (let i = 0; i < samples; i++) {
    if (!Number.isFinite(heights[i])) return `a Heightfield collider's height ${i} is ${heights[i]}; mark holes in \`holes\` instead`;
  }
  return null;
}

/** Where sample (`column`, `row`) is, in the collider's own space. */
export function heightfieldPoint(field: Heightfield, column: number, row: number, out: number[] = []): number[] {
  out[0] = (column - (field.columns - 1) / 2) * field.scale.x;
  out[1] = field.heights[row * field.columns + column] * field.scale.y;
  out[2] = (row - (field.rows - 1) / 2) * field.scale.z;
  return out;
}

/**
 * A heightfield's triangles, without the holes: three sample indices each, counter-clockwise
 * seen from above. Each square splits along the diagonal from (column, row) to (column + 1,
 * row + 1); a hole takes away every triangle it's a corner of.
 */
export function heightfieldTriangles(field: Heightfield): Uint32Array {
  const { columns, rows, holes } = field;
  if (heightfieldProblem(field)) return new Uint32Array(0);
  const out = new Uint32Array(6 * (columns - 1) * (rows - 1));
  const hole = (c: number, r: number) => holes.length !== 0 && Boolean(holes[r * columns + c]);
  let n = 0;
  for (let row = 0; row < rows - 1; row++) {
    for (let column = 0; column < columns - 1; column++) {
      const corner = row * columns + column;
      const opposite = corner + columns + 1;
      const diagonal = hole(column, row) || hole(column + 1, row + 1);
      if (!(diagonal || hole(column, row + 1))) {
        out[n++] = corner;
        out[n++] = corner + columns;
        out[n++] = opposite;
      }
      if (!(diagonal || hole(column + 1, row))) {
        out[n++] = corner;
        out[n++] = opposite;
        out[n++] = corner + 1;
      }
    }
  }
  return out.subarray(0, n);
}

// ---------------------------------------------------------------------------------------
// Meshes

export interface MeshArrays {
  /** x, y, z after each other, in the mesh's own space. */
  positions: Float32Array;
  /** Three to a triangle. */
  indices: Uint32Array;
}

/** A mesh's positions and triangles (for the shapes from a mesh), or null when `object` isn't a mesh of triangles. */
export function meshArrays(object: THREE.Object3D): MeshArrays | null {
  const mesh = object as THREE.Mesh;
  if (!mesh.isMesh || !mesh.geometry) return null;
  const position = mesh.geometry.getAttribute("position") as THREE.BufferAttribute | THREE.InterleavedBufferAttribute | undefined;
  if (!position || position.count === 0) return null;
  let positions: Float32Array;
  const plain = position as THREE.BufferAttribute;
  if (!(position as THREE.InterleavedBufferAttribute).isInterleavedBufferAttribute && plain.array instanceof Float32Array && plain.itemSize === 3 && !plain.normalized) {
    positions = plain.array.subarray(0, position.count * 3);
  } else {
    positions = new Float32Array(position.count * 3);
    for (let i = 0; i < position.count; i++) {
      positions[i * 3] = position.getX(i);
      positions[i * 3 + 1] = position.getY(i);
      positions[i * 3 + 2] = position.getZ(i);
    }
  }
  const index = mesh.geometry.index;
  let indices: Uint32Array;
  if (index) {
    const count = Math.floor(index.count / 3) * 3;
    indices = index.array instanceof Uint32Array ? index.array.subarray(0, count) : Uint32Array.from(Array.prototype.slice.call(index.array, 0, count) as number[]);
  } else {
    const count = Math.floor(position.count / 3) * 3;
    indices = new Uint32Array(count);
    for (let i = 0; i < count; i++) indices[i] = i;
  }
  if (indices.length === 0) return null;
  return { positions, indices };
}

// ---------------------------------------------------------------------------------------
// Outlines

function ring(lines: number[], centre: number[], u: number[], v: number[], radius: number, from: number, to: number, segments: number): void {
  let last: number[] | null = null;
  for (let i = 0; i <= segments; i++) {
    const angle = from + ((to - from) * i) / segments;
    const c = Math.cos(angle) * radius;
    const s = Math.sin(angle) * radius;
    const p = [centre[0] + u[0] * c + v[0] * s, centre[1] + u[1] * c + v[1] * s, centre[2] + u[2] * c + v[2] * s];
    if (last) lines.push(last[0], last[1], last[2], p[0], p[1], p[2]);
    last = p;
  }
}

function boxed(lines: number[], centre: number[], half: number[]): void {
  const corner = (x: number, y: number, z: number) => [centre[0] + half[0] * x, centre[1] + half[1] * y, centre[2] + half[2] * z];
  const around = [
    [-1, -1],
    [-1, 1],
    [1, 1],
    [1, -1],
  ];
  for (let i = 0; i < 4; i++) {
    const a = around[i];
    const b = around[(i + 1) % 4];
    // Bottom, top, and the upright edges.
    lines.push(...corner(a[0], -1, a[1]), ...corner(b[0], -1, b[1]));
    lines.push(...corner(a[0], 1, a[1]), ...corner(b[0], 1, b[1]));
    lines.push(...corner(a[0], -1, a[1]), ...corner(a[0], 1, a[1]));
  }
}

const X = [1, 0, 0];
const Y = [0, 1, 0];
const Z = [0, 0, 1];
const DOWN = [0, -1, 0];
const SIDES = [X, [-1, 0, 0], Z, [0, 0, -1]];

/**
 * A collider's outline as lines in its object's own space: six numbers a line (two points).
 * `bounds`: its mesh's box, drawn for the shapes from a mesh.
 */
export function outline(shape: Collider, bounds: THREE.Box3 | null): number[] {
  const N = 32;
  const lines: number[] = [];
  const kind = colliderKind(shape);
  const f = colliderFields(shape) as Record<string, number> & { half_size: XYZ; points: ArrayLike<number>; vertices: ArrayLike<number>; indices: ArrayLike<number> };
  const circle = (centre: number[], u: number[], v: number[], radius: number) => ring(lines, centre, u, v, radius, 0, Math.PI * 2, N);
  if (kind === "Sphere") {
    circle([0, 0, 0], X, Y, f.radius);
    circle([0, 0, 0], Y, Z, f.radius);
    circle([0, 0, 0], X, Z, f.radius);
  } else if (kind === "Cuboid") {
    boxed(lines, [0, 0, 0], [f.half_size.x, f.half_size.y, f.half_size.z]);
  } else if (kind === "Capsule" || kind === "Cylinder") {
    const half = kind === "Capsule" ? f.half_length : f.half_height;
    const top = [0, half, 0];
    const bottom = [0, -half, 0];
    circle(top, X, Z, f.radius);
    circle(bottom, X, Z, f.radius);
    for (const side of SIDES) lines.push(side[0] * f.radius, half, side[2] * f.radius, side[0] * f.radius, -half, side[2] * f.radius);
    if (kind === "Capsule") {
      for (const u of [X, Z]) {
        ring(lines, top, u, Y, f.radius, 0, Math.PI, N / 2);
        ring(lines, bottom, u, DOWN, f.radius, 0, Math.PI, N / 2);
      }
    }
  } else if (kind === "Cone") {
    const base = [0, -f.height / 2, 0];
    circle(base, X, Z, f.radius);
    for (const side of SIDES) lines.push(side[0] * f.radius, base[1], side[2] * f.radius, 0, f.height / 2, 0);
  } else if (kind === "ConvexHull") {
    // The box around the points: working out the hull's own faces isn't worth it here.
    const box = pointsBox(f.points);
    if (box) boxed(lines, box.centre, box.half);
  } else if (kind === "TriMesh") {
    const triangles = Math.min(Math.floor(f.indices.length / 3), 20000);
    const at = (i: number) => [f.vertices[i * 3] ?? 0, f.vertices[i * 3 + 1] ?? 0, f.vertices[i * 3 + 2] ?? 0];
    for (let t = 0; t < triangles; t++) {
      const a = at(f.indices[t * 3]);
      const b = at(f.indices[t * 3 + 1]);
      const c = at(f.indices[t * 3 + 2]);
      lines.push(...a, ...b, ...b, ...c, ...c, ...a);
    }
  } else if (kind === "Heightfield") {
    // Lines over the ground along rows and columns of samples: all of them on a small
    // heightfield, every few on a big one (about 60,000 lines in all). Lines touching a hole
    // are left out, so holes show as gaps.
    const field = f as unknown as Heightfield;
    const { columns, rows, holes } = field;
    if (heightfieldProblem(field)) return lines;
    const every = Math.max(1, Math.ceil((2 * columns * rows) / 60000));
    const picked = (count: number) => {
      const list: number[] = [];
      for (let i = 0; i < count; i += every) list.push(i);
      if (count > 0 && list[list.length - 1] !== count - 1) list.push(count - 1);
      return list;
    };
    const solid = (c: number, r: number) => holes.length === 0 || !holes[r * columns + c];
    const segment = (ac: number, ar: number, bc: number, br: number) => {
      if (solid(ac, ar) && solid(bc, br)) lines.push(...heightfieldPoint(field, ac, ar), ...heightfieldPoint(field, bc, br));
    };
    for (const row of picked(rows)) for (let column = 1; column < columns; column++) segment(column - 1, row, column, row);
    for (const column of picked(columns)) for (let row = 1; row < rows; row++) segment(column, row - 1, column, row);
  } else if (bounds && !bounds.isEmpty()) {
    // The mesh's bounds; the shape itself is made inside the physics engine.
    const centre = bounds.getCenter(new THREE.Vector3());
    const half = bounds.getSize(new THREE.Vector3()).multiplyScalar(0.5);
    boxed(lines, [centre.x, centre.y, centre.z], [half.x, half.y, half.z]);
  }
  return lines;
}

function pointsBox(points: ArrayLike<number>): { centre: number[]; half: number[]; min: number[]; max: number[] } | null {
  if (points.length < 3) return null;
  const min = [Infinity, Infinity, Infinity];
  const max = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i + 2 < points.length; i += 3) {
    for (let a = 0; a < 3; a++) {
      min[a] = Math.min(min[a], points[i + a]);
      max[a] = Math.max(max[a], points[i + a]);
    }
  }
  return { min, max, centre: min.map((lo, a) => (lo + max[a]) / 2), half: min.map((lo, a) => (max[a] - lo) / 2) };
}

/** The box around a shape, in its object's own space (`bounds`: its mesh's, for the shapes from a mesh). */
export function shapeBox(shape: Collider, bounds: THREE.Box3 | null): { min: number[]; max: number[] } | null {
  const kind = colliderKind(shape);
  const f = colliderFields(shape) as Record<string, number> & { half_size: XYZ; points: ArrayLike<number>; vertices: ArrayLike<number> };
  switch (kind) {
    case "Sphere":
      return { min: [-f.radius, -f.radius, -f.radius], max: [f.radius, f.radius, f.radius] };
    case "Cuboid":
      return { min: [-f.half_size.x, -f.half_size.y, -f.half_size.z], max: [f.half_size.x, f.half_size.y, f.half_size.z] };
    case "Capsule":
      return { min: [-f.radius, -f.radius - f.half_length, -f.radius], max: [f.radius, f.radius + f.half_length, f.radius] };
    case "Cylinder":
      return { min: [-f.radius, -f.half_height, -f.radius], max: [f.radius, f.half_height, f.radius] };
    case "Cone":
      return { min: [-f.radius, -f.height / 2, -f.radius], max: [f.radius, f.height / 2, f.radius] };
    case "ConvexHull":
      return pointsBox(f.points);
    case "TriMesh":
      return pointsBox(f.vertices);
    case "Heightfield": {
      const field = f as unknown as Heightfield;
      if (heightfieldProblem(field)) return null;
      let low = Infinity;
      let high = -Infinity;
      for (let i = 0; i < field.heights.length; i++) {
        low = Math.min(low, field.heights[i] * field.scale.y);
        high = Math.max(high, field.heights[i] * field.scale.y);
      }
      const first = heightfieldPoint(field, 0, 0);
      const last = heightfieldPoint(field, field.columns - 1, field.rows - 1);
      return { min: [first[0], low, first[2]], max: [last[0], high, last[2]] };
    }
    default:
      if (!bounds || bounds.isEmpty()) return null;
      return { min: [bounds.min.x, bounds.min.y, bounds.min.z], max: [bounds.max.x, bounds.max.y, bounds.max.z] };
  }
}

// ---------------------------------------------------------------------------------------
// Triangles (what the navmesh is built from)

function cuboidSoup(min: number[], max: number[]): MeshArrays {
  const positions = new Float32Array(24);
  for (let i = 0; i < 8; i++) {
    positions[i * 3] = i & 1 ? max[0] : min[0];
    positions[i * 3 + 1] = i & 2 ? max[1] : min[1];
    positions[i * 3 + 2] = i & 4 ? max[2] : min[2];
  }
  const faces = [
    [0, 4, 6, 2],
    [1, 3, 7, 5],
    [0, 1, 5, 4],
    [2, 6, 7, 3],
    [0, 2, 3, 1],
    [4, 5, 7, 6],
  ];
  const indices: number[] = [];
  for (const q of faces) indices.push(q[0], q[1], q[2], q[0], q[2], q[3]);
  return { positions, indices: Uint32Array.from(indices) };
}

function sphereSoup(radius: number, halfLength: number): MeshArrays {
  const rings = 8;
  const segments = 12;
  const positions: number[] = [];
  for (let r = 0; r <= rings; r++) {
    const phi = (r / rings) * Math.PI;
    const y = -Math.cos(phi) * radius + (r * 2 < rings ? -halfLength : halfLength);
    for (let s = 0; s < segments; s++) {
      const theta = (s / segments) * Math.PI * 2;
      positions.push(Math.sin(phi) * Math.cos(theta) * radius, y, Math.sin(phi) * Math.sin(theta) * radius);
    }
  }
  const indices: number[] = [];
  for (let r = 0; r < rings; r++) {
    for (let s = 0; s < segments; s++) {
      const a = r * segments + s;
      const b = r * segments + ((s + 1) % segments);
      indices.push(a, a + segments, b, b, a + segments, b + segments);
    }
  }
  return { positions: Float32Array.from(positions), indices: Uint32Array.from(indices) };
}

function cylinderSoup(bottom: number, top: number, y0: number, y1: number): MeshArrays {
  const n = 12;
  const positions: number[] = [];
  for (let i = 0; i < n; i++) {
    const a = (i / n) * Math.PI * 2;
    positions.push(Math.cos(a) * bottom, y0, Math.sin(a) * bottom, Math.cos(a) * top, y1, Math.sin(a) * top);
  }
  positions.push(0, y0, 0, 0, y1, 0);
  const indices: number[] = [];
  for (let i = 0; i < n; i++) {
    const j = (i + 1) % n;
    indices.push(2 * i, 2 * i + 1, 2 * j, 2 * j, 2 * i + 1, 2 * j + 1, 2 * n, 2 * i, 2 * j, 2 * n + 1, 2 * j + 1, 2 * i + 1);
  }
  return { positions: Float32Array.from(positions), indices: Uint32Array.from(indices) };
}

/**
 * A collider's shape as triangles in its object's own space, as the navmesh is built from
 * it (round shapes with a few sides, a convex hull as the box around its points). Null when
 * it has none (a shape from a mesh on an object without one).
 */
export function shapeTriangles(shape: Collider, object: THREE.Object3D): MeshArrays | null {
  const kind = colliderKind(shape);
  const f = colliderFields(shape) as Record<string, number> & { half_size: XYZ; points: ArrayLike<number>; vertices: ArrayLike<number>; indices: ArrayLike<number> };
  switch (kind) {
    case "Cuboid":
      return cuboidSoup([-f.half_size.x, -f.half_size.y, -f.half_size.z], [f.half_size.x, f.half_size.y, f.half_size.z]);
    case "Sphere":
      return sphereSoup(f.radius, 0);
    case "Capsule":
      return sphereSoup(f.radius, f.half_length);
    case "Cylinder":
      return cylinderSoup(f.radius, f.radius, -f.half_height, f.half_height);
    case "Cone":
      return cylinderSoup(f.radius, 0, -f.height / 2, f.height / 2);
    case "ConvexHull": {
      const box = pointsBox(f.points);
      return box ? cuboidSoup(box.min, box.max) : null;
    }
    case "TriMesh":
      return { positions: f.vertices instanceof Float32Array ? f.vertices : Float32Array.from(f.vertices as ArrayLike<number>), indices: f.indices instanceof Uint32Array ? f.indices : Uint32Array.from(f.indices as ArrayLike<number>) };
    case "Heightfield": {
      const field = f as unknown as Heightfield;
      if (heightfieldProblem(field)) return null;
      const positions = new Float32Array(field.columns * field.rows * 3);
      const p: number[] = [];
      for (let row = 0; row < field.rows; row++) {
        for (let column = 0; column < field.columns; column++) {
          heightfieldPoint(field, column, row, p);
          positions.set(p, (row * field.columns + column) * 3);
        }
      }
      return { positions, indices: heightfieldTriangles(field) };
    }
    default:
      return meshArrays(object);
  }
}

// ---------------------------------------------------------------------------------------
// Characters' reach

/** The shape grown by `skin` on every side (the simple shapes a character has), or null for the others. */
export function grown(shape: Collider, skin: number): Collider | null {
  const f = colliderFields(shape) as Record<string, number> & { half_size: XYZ };
  switch (colliderKind(shape)) {
    case "Sphere":
      return { Sphere: { radius: f.radius + skin } };
    case "Capsule":
      return { Capsule: { radius: f.radius + skin, half_length: f.half_length } };
    case "Cylinder":
      return { Cylinder: { radius: f.radius + skin, half_height: f.half_height + skin } };
    case "Cuboid":
      return { Cuboid: { half_size: { x: f.half_size.x + skin, y: f.half_size.y + skin, z: f.half_size.z + skin } } };
    default:
      return null;
  }
}

// ---------------------------------------------------------------------------------------
// Shapes as text

type Parsed = number | boolean | string | null | Parsed[] | { [key: string]: Parsed } | { path: string[]; fields?: { [key: string]: Parsed }; args?: Parsed[] };

class Reader {
  at = 0;
  constructor(readonly text: string) {}

  skip(): void {
    while (this.at < this.text.length && /[\s]/.test(this.text[this.at])) this.at++;
  }

  peek(): string {
    this.skip();
    return this.text[this.at] ?? "";
  }

  take(char: string): boolean {
    if (this.peek() !== char) return false;
    this.at++;
    return true;
  }

  expect(char: string): void {
    if (!this.take(char)) throw new Error(`expected \`${char}\` at ${this.at + 1}`);
  }

  value(): Parsed {
    const c = this.peek();
    if (c === "[") {
      this.at++;
      const list: Parsed[] = [];
      while (!this.take("]")) {
        list.push(this.value());
        if (!this.take(",") && this.peek() !== "]") throw new Error(`expected \`,\` or \`]\` at ${this.at + 1}`);
      }
      return list;
    }
    if (c === "{") return this.fields();
    const number = /^-?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?/.exec(this.text.slice(this.at));
    if (number) {
      this.at += number[0].length;
      return Number(number[0]);
    }
    const name = /^[A-Za-z_][A-Za-z0-9_]*(::[A-Za-z_][A-Za-z0-9_]*)*/.exec(this.text.slice(this.at));
    if (!name) throw new Error(c === "" ? "it ends early" : `\`${c}\` at ${this.at + 1} isn't expected`);
    this.at += name[0].length;
    const path = name[0].split("::");
    if (path.length === 1 && (path[0] === "true" || path[0] === "false")) return path[0] === "true";
    if (path.length === 1 && path[0] === "None") return null;
    if (this.peek() === "{") return { path, fields: this.fields() };
    if (this.take("(")) {
      const args: Parsed[] = [];
      while (!this.take(")")) {
        args.push(this.value());
        if (!this.take(",") && this.peek() !== ")") throw new Error(`expected \`,\` or \`)\` at ${this.at + 1}`);
      }
      if (path.length === 1 && path[0] === "Some" && args.length === 1) return args[0];
      return { path, args };
    }
    return { path };
  }

  fields(): { [key: string]: Parsed } {
    this.expect("{");
    const out: { [key: string]: Parsed } = {};
    while (!this.take("}")) {
      const name = /^[A-Za-z_][A-Za-z0-9_]*/.exec(this.text.slice(this.at));
      if (!name) throw new Error(`expected a field's name at ${this.at + 1}`);
      this.at += name[0].length;
      this.expect(":");
      out[name[0]] = this.value();
      if (!this.take(",") && this.peek() !== "}") throw new Error(`expected \`,\` or \`}\` at ${this.at + 1}`);
    }
    return out;
  }
}

const CONSTANTS: Record<string, [number, number, number]> = {
  ZERO: [0, 0, 0],
  ONE: [1, 1, 1],
  X: [1, 0, 0],
  Y: [0, 1, 0],
  Z: [0, 0, 1],
  NEG_X: [-1, 0, 0],
  NEG_Y: [0, -1, 0],
  NEG_Z: [0, 0, -1],
};

function number(value: Parsed | undefined, what: string): number {
  if (typeof value !== "number" || !Number.isFinite(value)) throw new Error(`${what} must be a number`);
  return value;
}

function vector(value: Parsed | undefined, what: string): [number, number, number] {
  if (Array.isArray(value) && value.length === 3) return [number(value[0], what), number(value[1], what), number(value[2], what)];
  if (value !== null && typeof value === "object" && !Array.isArray(value)) {
    const named = value as { path?: string[]; fields?: { [key: string]: Parsed }; args?: Parsed[] };
    if (named.path) {
      const last = named.path[named.path.length - 1];
      if (named.fields) return vector(named.fields, what);
      if (named.args && last === "new" && named.args.length === 3) return [number(named.args[0], what), number(named.args[1], what), number(named.args[2], what)];
      if (named.args && last === "splat" && named.args.length === 1) {
        const n = number(named.args[0], what);
        return [n, n, n];
      }
      if (!named.args && CONSTANTS[last]) return CONSTANTS[last];
    } else {
      const fields = value as { [key: string]: Parsed };
      return [number(fields.x ?? 0, what), number(fields.y ?? 0, what), number(fields.z ?? 0, what)];
    }
  }
  throw new Error(`${what} must be a vector, such as Vec3 { x: 1.0, y: 1.0, z: 1.0 }`);
}

const TWO_D = ["Circle", "Rectangle", "Capsule2d", "ConvexPolygon", "Polyline"];

/**
 * A collider's shape written as in Z3D's scene files: `Sphere { radius: 0.5 }`,
 * `Collider::Cuboid { half_size: Vec3 { x: 1.0, y: 0.5, z: 1.0 } }`. Throws when it isn't one.
 */
export function parseShape(text: string): Collider {
  const trimmed = text.trim();
  let parsed: Parsed;
  try {
    const reader = new Reader(trimmed);
    parsed = reader.value();
    if (reader.peek() !== "") throw new Error(`\`${reader.peek()}\` at ${reader.at + 1} isn't expected`);
  } catch (error) {
    throw new Error(`the shape \`${trimmed}\`: ${(error as Error).message}`);
  }
  const named = parsed as { path?: string[]; fields?: { [key: string]: Parsed } };
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed) || !named.path) throw new Error(`\`${trimmed}\` isn't a collider shape`);
  const path = named.path[0] === "Collider" ? named.path.slice(1) : named.path;
  const kind = path[0];
  if (path.length !== 1) throw new Error(`\`${trimmed}\` isn't a collider shape`);
  if (kind === "ConvexHullFromMesh" || kind === "TriMeshFromMesh") {
    throw new Error("a shape from a mesh can't be cast; give its size, such as Cuboid { half_size: Vec3 { x: 1.0, y: 1.0, z: 1.0 } }");
  }
  if (TWO_D.includes(kind)) throw new Error(`\`Collider::${kind}\` is a 2D shape, and Jolt is 3D only`);
  const f = named.fields ?? {};
  const need = (...names: string[]) => {
    for (const name of names) if (f[name] === undefined) throw new Error(`the shape \`${trimmed}\`: ${kind} needs \`${name}\``);
    for (const name of Object.keys(f)) if (!names.includes(name)) throw new Error(`the shape \`${trimmed}\`: ${kind} has no \`${name}\` (it has ${names.join(", ")})`);
  };
  const what = (name: string) => `the shape \`${trimmed}\`: \`${name}\``;
  switch (kind) {
    case "Sphere":
      need("radius");
      return { Sphere: { radius: number(f.radius, what("radius")) } };
    case "Cuboid": {
      need("half_size");
      const [x, y, z] = vector(f.half_size, what("half_size"));
      return { Cuboid: { half_size: new THREE.Vector3(x, y, z) } };
    }
    case "Capsule":
      need("radius", "half_length");
      return { Capsule: { radius: number(f.radius, what("radius")), half_length: number(f.half_length, what("half_length")) } };
    case "Cylinder":
      need("radius", "half_height");
      return { Cylinder: { radius: number(f.radius, what("radius")), half_height: number(f.half_height, what("half_height")) } };
    case "Cone":
      need("radius", "height");
      return { Cone: { radius: number(f.radius, what("radius")), height: number(f.height, what("height")) } };
    case "ConvexHull": {
      need("points");
      if (!Array.isArray(f.points)) throw new Error(`${what("points")} must be a list of vectors`);
      const points: number[] = [];
      for (const p of f.points) points.push(...vector(p, what("points")));
      return { ConvexHull: { points: Float32Array.from(points) } };
    }
    case "TriMesh": {
      need("vertices", "indices");
      if (!Array.isArray(f.vertices) || !Array.isArray(f.indices)) throw new Error(`${what("vertices")} and \`indices\` must be lists`);
      const vertices: number[] = [];
      for (const p of f.vertices) vertices.push(...vector(p, what("vertices")));
      const indices: number[] = [];
      for (const t of f.indices) indices.push(...vector(t, what("indices")));
      return { TriMesh: { vertices: Float32Array.from(vertices), indices: Uint32Array.from(indices) } };
    }
    case "Heightfield": {
      need("heights", "columns", "rows", "scale", "holes");
      if (!Array.isArray(f.heights) || !Array.isArray(f.holes)) throw new Error(`${what("heights")} and \`holes\` must be lists`);
      const [x, y, z] = vector(f.scale, what("scale"));
      return {
        Heightfield: {
          heights: Float32Array.from(f.heights.map((h) => number(h, what("heights")))),
          columns: number(f.columns, what("columns")),
          rows: number(f.rows, what("rows")),
          scale: new THREE.Vector3(x, y, z),
          holes: Uint8Array.from(f.holes.map((h) => (h ? 1 : 0))),
        },
      };
    }
    default:
      throw new Error(`\`${trimmed}\` isn't a collider shape (Sphere, Cuboid, Capsule, Cylinder, Cone, ConvexHull, TriMesh or Heightfield)`);
  }
}
