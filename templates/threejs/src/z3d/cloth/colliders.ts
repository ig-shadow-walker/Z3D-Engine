// z3d's runtime for three.js games: the shapes a cloth collides with beside the game's
// physics bodies: spheres, capsules and boxes that follow its wearer's bones. They're fitted
// to the wearer's body by themselves (`[collide] body = true`) or listed in the cloth file
// (`[[collider]]`).
//
// Fitting: every vertex of the body's meshes belongs to the bone that moves it most. Each
// bone's vertices get the capsule (or sphere) that follows their longest direction. Bones
// with few vertices or thin shapes (fingers, toes, the face's bones) get none.

import * as THREE from "three/webgpu";
import { defaultCollider, type ColliderDef } from "./def";

/** A collider's shape, in metres. A capsule is along its own Y axis; `halfLength` is from its middle to the centre of a round end. */
export type Shape = { kind: "sphere"; radius: number } | { kind: "capsule"; radius: number; halfLength: number } | { kind: "box"; half: THREE.Vector3 };

/** How far a point (in the shape's own space) is from its surface: negative inside. */
export function distance(shape: Shape, x: number, y: number, z: number): number {
  if (shape.kind === "sphere") return Math.sqrt(x * x + y * y + z * z) - shape.radius;
  if (shape.kind === "capsule") {
    const onAxis = Math.min(Math.max(y, -shape.halfLength), shape.halfLength);
    const dy = y - onAxis;
    return Math.sqrt(x * x + dy * dy + z * z) - shape.radius;
  }
  const qx = Math.abs(x) - shape.half.x;
  const qy = Math.abs(y) - shape.half.y;
  const qz = Math.abs(z) - shape.half.z;
  const ox = Math.max(qx, 0);
  const oy = Math.max(qy, 0);
  const oz = Math.max(qz, 0);
  return Math.sqrt(ox * ox + oy * oy + oz * oz) + Math.min(Math.max(qx, qy, qz), 0);
}

/** The radius of the ball around a shape. */
export function bound(shape: Shape): number {
  if (shape.kind === "sphere") return shape.radius;
  if (shape.kind === "capsule") return shape.radius + shape.halfLength;
  return shape.half.length();
}

export function volume(shape: Shape): number {
  if (shape.kind === "sphere") return (4 / 3) * Math.PI * shape.radius ** 3;
  if (shape.kind === "capsule") return (4 / 3) * Math.PI * shape.radius ** 3 + Math.PI * shape.radius * shape.radius * 2 * shape.halfLength;
  return 8 * shape.half.x * shape.half.y * shape.half.z;
}

/** The shape a cloth file's `[[collider]]` describes. */
export function shapeOf(def: ColliderDef): Shape {
  if (def.shape === "sphere") return { kind: "sphere", radius: def.radius };
  if (def.shape === "capsule") return { kind: "capsule", radius: def.radius, halfLength: def.length / 2 };
  return { kind: "box", half: new THREE.Vector3(def.size[0] / 2, def.size[1] / 2, def.size[2] / 2) };
}

/** A fitted shape, in the space its points were given in. `rotation` turns the shape's own Y axis along its length. */
export interface Fitted {
  shape: Shape;
  center: THREE.Vector3;
  rotation: THREE.Quaternion;
}

function share(sorted: Float64Array, s: number): number {
  return sorted[Math.round((sorted.length - 1) * s)];
}

/**
 * The capsule (or, for a round cloud, the sphere) around most of a cloud of points (x, y, z
 * after each other): along their longest direction, as thick as most of them are from that
 * line. `null` for too few points to tell.
 */
export function fit(points: ArrayLike<number>): Fitted | null {
  const count = Math.floor(points.length / 3);
  if (count < 8) return null;
  let cx = 0;
  let cy = 0;
  let cz = 0;
  for (let i = 0; i < count; i++) {
    cx += points[i * 3];
    cy += points[i * 3 + 1];
    cz += points[i * 3 + 2];
  }
  cx /= count;
  cy /= count;
  cz /= count;
  // Their longest direction: the strongest direction of their spread (power iteration on
  // the covariance matrix).
  let xx = 0;
  let xy = 0;
  let xz = 0;
  let yy = 0;
  let yz = 0;
  let zz = 0;
  for (let i = 0; i < count; i++) {
    const dx = points[i * 3] - cx;
    const dy = points[i * 3 + 1] - cy;
    const dz = points[i * 3 + 2] - cz;
    xx += dx * dx;
    xy += dx * dy;
    xz += dx * dz;
    yy += dy * dy;
    yz += dy * dz;
    zz += dz * dz;
  }
  let ax = 0;
  let ay = 0;
  let az = 0;
  if (xx >= yy && xx >= zz) ax = 1;
  else if (yy >= zz) ay = 1;
  else az = 1;
  for (let i = 0; i < 48; i++) {
    const nx = xx * ax + xy * ay + xz * az;
    const ny = xy * ax + yy * ay + yz * az;
    const nz = xz * ax + yz * ay + zz * az;
    const squared = nx * nx + ny * ny + nz * nz;
    if (squared < 1.0e-20) break;
    const length = Math.sqrt(squared);
    ax = nx / length;
    ay = ny / length;
    az = nz / length;
  }
  const along = new Float64Array(count);
  const away = new Float64Array(count);
  for (let i = 0; i < count; i++) {
    const dx = points[i * 3] - cx;
    const dy = points[i * 3 + 1] - cy;
    const dz = points[i * 3 + 2] - cz;
    const on = dx * ax + dy * ay + dz * az;
    along[i] = on;
    away[i] = Math.hypot(dx - ax * on, dy - ay * on, dz - az * on);
  }
  along.sort();
  away.sort();
  const low = share(along, 0.03);
  const high = share(along, 0.97);
  const radius = share(away, 0.65);
  if (radius <= 0) return null;
  const middle = (low + high) / 2;
  const halfLength = (high - low) / 2 - radius;
  if (halfLength < radius * 0.2) {
    // As wide as long: a sphere, as big as most of the points are from its middle.
    const fromMiddle = new Float64Array(count);
    for (let i = 0; i < count; i++) fromMiddle[i] = Math.hypot(points[i * 3] - cx, points[i * 3 + 1] - cy, points[i * 3 + 2] - cz);
    fromMiddle.sort();
    return { shape: { kind: "sphere", radius: share(fromMiddle, 0.65) }, center: new THREE.Vector3(cx, cy, cz), rotation: new THREE.Quaternion() };
  }
  return {
    shape: { kind: "capsule", radius, halfLength },
    center: new THREE.Vector3(cx + ax * middle, cy + ay * middle, cz + az * middle),
    rotation: new THREE.Quaternion().setFromUnitVectors(new THREE.Vector3(0, 1, 0), new THREE.Vector3(ax, ay, az)),
  };
}

/**
 * Which of a body's fitted shapes a cloth gets: not the thin ones (under `thin` metres:
 * fingers), and at most `most`, the biggest first. Returns their indices.
 */
export function choose(fitted: readonly Fitted[], thin: number, most: number): number[] {
  const radius = (f: Fitted) => (f.shape.kind === "box" ? Math.min(f.shape.half.x, f.shape.half.y, f.shape.half.z) : f.shape.radius);
  const chosen: number[] = [];
  fitted.forEach((f, i) => {
    if (radius(f) >= thin) chosen.push(i);
  });
  chosen.sort((a, b) => volume(fitted[b].shape) - volume(fitted[a].shape) || a - b);
  chosen.length = Math.min(chosen.length, most);
  return chosen.sort((a, b) => a - b);
}

const euler = new THREE.Euler();

/** A fitted or listed collider as a cloth file's `[[collider]]`. */
export function toDef(bone: string | null, shape: Shape, offset: THREE.Vector3, rotation: THREE.Quaternion): ColliderDef {
  euler.setFromQuaternion(rotation, "XYZ");
  const degrees = [euler.x, euler.y, euler.z].map((radians) => {
    const d = THREE.MathUtils.radToDeg(radians);
    return Math.abs(d) < 0.05 ? 0 : d;
  }) as [number, number, number];
  const def = defaultCollider();
  def.bone = bone;
  def.offset = [offset.x, offset.y, offset.z];
  def.rotation = degrees;
  if (shape.kind === "sphere") {
    def.shape = "sphere";
    def.radius = shape.radius;
    def.rotation = [0, 0, 0];
  } else if (shape.kind === "capsule") {
    def.shape = "capsule";
    def.radius = shape.radius;
    def.length = shape.halfLength * 2;
  } else {
    def.shape = "box";
    def.size = [shape.half.x * 2, shape.half.y * 2, shape.half.z * 2];
  }
  return def;
}

/** A listed collider's place on its bone. */
export function poseOf(def: ColliderDef): { offset: THREE.Vector3; rotation: THREE.Quaternion } {
  const [x, y, z] = def.rotation.map((d) => THREE.MathUtils.degToRad(d));
  return { offset: new THREE.Vector3(def.offset[0], def.offset[1], def.offset[2]), rotation: new THREE.Quaternion().setFromEuler(new THREE.Euler(x, y, z, "XYZ")) };
}
