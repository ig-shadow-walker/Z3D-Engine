// z3d's runtime for three.js games: cloth. Capes, skirts, flags, banners: a mesh whose
// vertices are simulated, as in Z3D's engine (the same cloth files, the same behaviour).
// A game that doesn't import this file doesn't download it.
//
//   import { Physics } from "./z3d/physics";
//   import { Cloth, wind } from "./z3d/cloth";
//
//   const physics = await Physics.create(game);
//   const cloth = await Cloth.add(physics, hero, { file: "cloth/cape.cloth.toml", mesh: "Cape" });
//   const flag = await Cloth.add(physics, banner, { file: "cloth/flag.cloth.toml" });
//   wind.speed = 6;                 // the game's wind, read at the start from z3d.toml's [wind]
//   cloth.enabled = false;          // held on its animation (a cutscene); true lets it go again
//   cloth.reset();                  // back on its animation, at rest
//   cloth.status.settled;           // what it's doing
//   cloth.remove();                 // the model's own mesh comes back
//
// A cloth file (`public/cloth/<name>.cloth.toml`, see def.ts) says how the cloth behaves and
// which vertices are held. `mesh` names the mesh (or node) of the model on the object, or on
// its parent, that is the cloth; without it the object's own mesh, or its model's only one.
// A mesh on a skeleton keeps following its bones where it's held; the body it's worn on (the
// other meshes on that skeleton) gets shapes fitted to it that the cloth collides with, and
// the cloth passes through the physics body that wears it. `sim` names a coarser mesh of the
// same model to simulate in the mesh's place, hidden while `mesh` is drawn riding it (./wrap).
// A file's `sleep_distance` leaves a cloth far from the camera on its animation, unsimulated.
//
// How it runs: each cloth takes one step for every physics step, on Jolt's own cloth (a soft
// body in the game's physics world, ./jolt), on z3d's solver on the CPU (./solver) or on the
// same solver on the graphics card (./gpu): its file's `solver` chooses (`chooseSolver`).
// Before a step the cloth is told where its joints and shapes are and the air pushes it;
// after it, its vertices are read back (from the graphics card they come a frame or two
// later); every frame they're written into a plain copy of the mesh, which stands in for
// the model's own while the cloth lives.

import * as THREE from "three/webgpu";
import type { Physics } from "../physics";
import { addressOf, component } from "../world";
import { bound, choose, distance, fit, poseOf, shapeOf, type Fitted, type Shape } from "./colliders";
import { parseCloth, type ClothDef, type Solver as SolverChoice } from "./def";
import type { ClothDrawing } from "./draw";
import { buildModel, NONE, skinnedPlace, stretch, type ClothModel, type PartInput } from "./model";
import { Gpu, MAX_COLLIDERS, type GpuCloth } from "./gpu";
import { compliances, JoltCloth } from "./jolt";
import { buildConstraints, Driver, Solver, type Constraints } from "./solver";
import { push, settle, wind } from "./wind";
import { bindWrap, particleNormals, placeWrap, type Wrap } from "./wrap";

export { Wind, wind } from "./wind";
export { parseCloth, checkCloth, colliderToml, type ClothDef, type ColliderDef, type PinDef, type CollideDef, type WindDef } from "./def";
export { buildConstraints, Driver, Job, Solver, type Constraints } from "./solver";
export type { ClothModel } from "./model";
export type { Shape } from "./colliders";

/** Metres a second under which a cloth counts as still, and the steps it must stay so to have settled. */
const CALM_SPEED = 0.05;
const CALM_STEPS = 30;
/** The steps its speed is measured over. */
const SPEED_STEPS = 15;
/**
 * From this many particles, `solver = "auto"` picks the graphics card where there is one. A
 * step there costs much the same however big the cloth; on the CPU it grows with the cloth.
 */
export const AUTO_GPU_PARTICLES = 3000;
/** The same for a cloth that keeps off itself, which costs the CPU more. */
export const AUTO_GPU_SELF_PARTICLES = 1000;
/**
 * The game runs with no window (the one z3d starts for a playtest, a check or a picture when
 * none is running): cloth stays on the CPU there, which gives the same result every time.
 */
const WINDOWLESS = new URLSearchParams(location.search).has("z3d-headless");

/** What `Cloth.add` takes. */
export interface ClothOptions {
  /** The cloth file, in public/: `cloth/cape.cloth.toml`. */
  file: string;
  /**
   * Which mesh is the cloth: the name of a mesh (or a node) of the model on the object or on
   * its parent. Left out: the object's own mesh, or its model's only mesh.
   */
  mesh?: string;
  /**
   * A coarser mesh of the same model to simulate in `mesh`'s place: `mesh` is then drawn
   * riding it, and this one isn't drawn. A detailed mesh costs what its simulated one does
   * (plus placing its vertices each frame), and the file's `[pin]` goes by this one's bones,
   * sides and colours. Left out: `mesh` itself is simulated.
   */
  sim?: string;
  /** `false` holds the whole cloth on its animation from the start. Default true. */
  enabled?: boolean;
}

/** The `Cloth` component an object with cloth has (`z3d query` shows it; `enabled` can be set). */
export interface ClothComponent {
  file: string;
  mesh: string;
  sim: string;
  enabled: boolean;
}

/** What a cloth is doing (the `ClothStatus` component; the cloth sets it, changing it does nothing). */
export interface ClothStatus {
  ready: boolean;
  error: string | null;
  /** What simulates it: "jolt" (the physics engine's own cloth), "z3d" (z3d's solver, on the CPU) or "gpu" (z3d's solver, on the graphics card). */
  solver: string;
  /** Simulated vertices (the mesh's, welded where several share a place). */
  vertices: number;
  /** Vertices of the mesh that is drawn riding the simulated one (0: the simulated mesh is the one drawn). */
  shown_vertices: number;
  triangles: number;
  /** Vertices held where the animation puts them. */
  pinned: number;
  /** Pieces of the mesh nothing held, held whole (`[pin] loose`). */
  loose: number;
  /** Shapes it collides with beside the game's physics bodies. */
  colliders: number;
  /** It meets the game's physics bodies: it's on Jolt's cloth and its file has `[collide] world`. */
  world: boolean;
  /** Metres its vertices keep from each other (0: it passes through itself). */
  self_distance: number;
  /** How much longer than at rest its most stretched edge is (0.05 = 5%). */
  stretch: number;
  /** The same, averaged over its edges. */
  mean_stretch: number;
  /** How fast its free vertices move against its wearer on average, in metres a second, measured over the last quarter of a second. */
  speed: number;
  /** It has hung still for half a second. */
  settled: boolean;
  /** It is further from the camera than its file's `sleep_distance`: it follows its animation and isn't simulated. */
  asleep: boolean;
  /** Vertices inside one of its body shapes now (deeper than its thickness). */
  inside_body: number;
  /** Physics steps it has run. */
  steps: number;
}

function noStatus(): ClothStatus {
  return { ready: false, error: null, solver: "", vertices: 0, shown_vertices: 0, triangles: 0, pinned: 0, loose: 0, colliders: 0, world: false, self_distance: 0, stretch: 0, mean_stretch: 0, speed: 0, settled: false, asleep: false, inside_body: 0, steps: 0 };
}

/** One of a cloth's meshes while it's simulated. */
export interface LivePart {
  /** The mesh that shows the cloth: a plain mesh standing in for a skinned one, or the model's own mesh with the copy as its geometry. */
  shown: THREE.Mesh;
  /** The model's own mesh and geometry, put back when the cloth goes. */
  original: THREE.Mesh;
  originalGeometry: THREE.BufferGeometry;
  /** The copy the simulation writes. */
  geometry: THREE.BufferGeometry;
  /** Texture coordinates and each tangent's side, when the mesh has tangents. */
  uvs: Float32Array | null;
  sides: Float32Array | null;
  /** How it rides the simulated mesh, when it isn't that mesh itself. */
  wrap: Wrap | null;
}

/** A shape a cloth collides with, on a bone. */
export interface LiveCollider {
  /** The object it follows. */
  joint: THREE.Object3D;
  /** The joint's name, for `z3d cloth colliders`. */
  bone: string | null;
  shape: Shape;
  /** Its place on the joint, in metres. */
  offset: THREE.Vector3;
  rotation: THREE.Quaternion;
  /** Fitted to the body (not listed in the file). */
  fitted: boolean;
  /** Where it was put for the last step. */
  place: THREE.Vector3;
  turn: THREE.Quaternion;
  /** What turns the world into its own space. */
  back: THREE.Quaternion;
  /** Its number in Jolt's cloth (-1 on z3d's solver, which needs no body for it). */
  handle: number;
}

/**
 * What a step on the graphics card was run with: its places come back a frame or two later,
 * and are drawn and measured against these.
 */
interface Sent {
  step: number;
  /** What its places are kept against. */
  origin: THREE.Vector3;
  root: THREE.Vector3;
  /** Where the joints put each of `Live.nearHeld`: x, y, z after each other. */
  skin: Float32Array;
  /** Each collider's place (x, y, z) and what turns the world into its own space (x, y, z, w). */
  colliders: Float32Array;
}

/** A cloth on the graphics card. */
interface OnGpu {
  kind: "gpu";
  driver: Driver;
  constraints: Constraints;
  cloth: GpuCloth;
  /** What each step still on its way back was run with, the oldest first; and ones to use again. */
  sent: Sent[];
  spare: Sent[];
  /** Steps before this one are not shown when they come back (the cloth jumped since). */
  from: number;
  /** The last step that came back. */
  seen: number;
}

/**
 * What simulates a cloth: Jolt's own cloth (a body in the game's physics world), or z3d's
 * solver on the CPU or on the graphics card. `kind` is what `ClothStatus.solver` says.
 */
export type Backend = { kind: "jolt"; body: JoltCloth } | { kind: "z3d"; driver: Driver; solver: Solver } | OnGpu;

/** Metres a cloth's vertices keep from each other (0: it passes through itself). */
function selfDistance(live: Live): number {
  // (Jolt's cloth can't.)
  if (live.backend.kind === "jolt" || !live.def.collide.self) return 0;
  return live.def.collide.self_distance ?? live.model.meanEdge;
}

/** A cloth being simulated. */
export interface Live {
  def: ClothDef;
  model: ClothModel;
  /** The object its meshes and bones were found under. */
  root: THREE.Object3D;
  /** The meshes it is drawn in. */
  parts: LivePart[];
  /** The simulated meshes that aren't drawn (`sim`), and whether each was visible. */
  hidden: { mesh: THREE.Mesh; visible: boolean }[];
  /** The joints its vertices follow, and what takes rest space into each one's (16 numbers each). */
  joints: THREE.Object3D[];
  invBinds: Float32Array;
  colliders: LiveCollider[];
  backend: Backend;
  /** The object whose physics body wears it. */
  wearer: THREE.Object3D | null;
  /** Every particle in the world after the last step: x, y, z after each other. */
  positions: Float32Array;
  velocities: Float32Array;
  /** Where the joints put each particle for the last step (those near held ones). */
  skinAtStep: Float32Array;
  rootAtStep: THREE.Vector3;
  lastRoot: { place: THREE.Vector3; turn: THREE.Quaternion } | null;
  /** Particles that show some of the animation (`free` under 1). */
  nearHeld: Uint32Array;
  /** The next step starts it on its joints, at rest. */
  reset: boolean;
  enabled: boolean;
  /** Too far from the camera to be simulated (the file's `sleep_distance`). */
  asleep: boolean;
  /** Where each particle was against the root when the speed was last measured, the steps since, and that speed. */
  window: Float32Array | null;
  windowSteps: number;
  speed: number;
  calmSteps: number;
  steps: number;
  /** The joints' matrices in the world, and with the inverse binds (rest space to the world). */
  jointsWorld: Float32Array;
  matrices: Float64Array;
  /** Joints and collider joints that aren't under `root`. */
  outside: THREE.Object3D[];
}

// --- Finding the cloth's meshes --------------------------------------------------------

function isMesh(object: THREE.Object3D): object is THREE.Mesh {
  return (object as THREE.Mesh).isMesh === true && (object as THREE.Mesh).geometry instanceof THREE.BufferGeometry;
}

function isSkinned(object: THREE.Object3D): object is THREE.SkinnedMesh {
  return (object as THREE.SkinnedMesh).isSkinnedMesh === true && (object as THREE.SkinnedMesh).skeleton !== undefined;
}

/** An object's name as its model gave it (three.js's loader changes some: spaces, dots). */
function nameOf(object: THREE.Object3D): string {
  const given = object.userData.name;
  return typeof given === "string" && given !== "" ? given : object.name;
}

/** The first of `objects` named `name`: exactly, then whatever the case. */
function named(objects: readonly THREE.Object3D[], name: string): THREE.Object3D | undefined {
  const lower = name.toLowerCase();
  return (
    objects.find((o) => nameOf(o) === name) ?? objects.find((o) => o.name === name) ?? objects.find((o) => nameOf(o).toLowerCase() === lower) ?? objects.find((o) => o.name.toLowerCase() === lower)
  );
}

/** An object and everything under it, parents before children. */
function below(object: THREE.Object3D): THREE.Object3D[] {
  const out = [object];
  for (let i = 0; i < out.length; i++) out.push(...out[i].children);
  return out;
}

function isUnder(object: THREE.Object3D, ancestor: THREE.Object3D): boolean {
  for (let at: THREE.Object3D | null = object; at; at = at.parent) if (at === ancestor) return true;
  return false;
}

/** The node a mesh belongs to: a model's mesh with several materials is a group of meshes. */
function nodeOf(mesh: THREE.Object3D): THREE.Object3D {
  const parent = mesh.parent;
  return parent && !isMesh(parent) && parent.children.length > 1 && parent.children.every(isMesh) ? parent : mesh;
}

/**
 * The meshes that are a cloth, and the object they were found under. `null`: the model
 * hasn't appeared yet. Throws what's wrong.
 */
function findParts(object: THREE.Object3D, mesh: string): { root: THREE.Object3D; parts: THREE.Mesh[] } | null {
  const roots = [object];
  if (object.parent && !(object.parent as THREE.Scene).isScene) roots.push(object.parent);
  const seen: string[] = [];
  for (const root of roots) {
    const all = below(root);
    const meshes = all.filter(isMesh);
    if (meshes.length === 0) continue;
    if (mesh === "") {
      if (root !== object) continue;
      if (isMesh(object)) return { root, parts: [object] };
      // Its model's only mesh.
      const nodes = new Set(meshes.map(nodeOf));
      if (nodes.size === 1) return { root, parts: meshes };
      const names = [...nodes].map((n) => nameOf(n) || n.type).sort();
      throw new Error(`its model has several meshes, so Cloth needs \`mesh\`: one of ${names.join(", ")}`);
    }
    const node = named(all, mesh);
    if (node) {
      const parts: THREE.Mesh[] = [];
      if (isMesh(node)) parts.push(node);
      parts.push(...node.children.filter(isMesh));
      if (parts.length === 0) throw new Error(`${JSON.stringify(mesh)} in its model is not a mesh`);
      return { root, parts };
    }
    for (const found of meshes) {
      const group = nodeOf(found);
      seen.push(nameOf(group === root ? found : group) || found.type);
    }
  }
  if (seen.length === 0) return null;
  const names = [...new Set(seen)].sort();
  throw new Error(`its model has no mesh named ${JSON.stringify(mesh)}: it has ${names.join(", ")}`);
}

// --- Reading meshes --------------------------------------------------------------------

type Attribute = THREE.BufferAttribute | THREE.InterleavedBufferAttribute;

/** An attribute's values as plain numbers, `size` a vertex (missing ones are `fill`). */
function floats(attribute: Attribute, size: number, fill = 0): Float32Array {
  const out = new Float32Array(attribute.count * size);
  for (let i = 0; i < attribute.count; i++) {
    for (let k = 0; k < size; k++) out[i * size + k] = k < attribute.itemSize ? attribute.getComponent(i, k) : fill;
  }
  return out;
}

interface MeshData {
  positions: Float32Array;
  normals: Float32Array | null;
  colors: Float32Array | null;
  skin: { joints: Uint16Array; weights: Float32Array } | null;
  indices: Uint32Array;
}

/** A mesh's vertices and who moves them, read for the cloth or for fitting body shapes. */
function readMesh(geometry: THREE.BufferGeometry): MeshData {
  const position = geometry.getAttribute("position") as Attribute | undefined;
  if (!position || position.itemSize !== 3) throw new Error("its mesh has no plain 3D positions (compressed meshes can't be cloth)");
  const positions = floats(position, 3);
  const normal = geometry.getAttribute("normal") as Attribute | undefined;
  const color = geometry.getAttribute("color") as Attribute | undefined;
  const skinIndex = geometry.getAttribute("skinIndex") as Attribute | undefined;
  const skinWeight = geometry.getAttribute("skinWeight") as Attribute | undefined;
  const index = geometry.getIndex();
  const indices = new Uint32Array(index ? index.count : position.count);
  for (let i = 0; i < indices.length; i++) indices[i] = index ? index.getX(i) : i;
  return {
    positions,
    normals: normal && normal.itemSize === 3 ? floats(normal, 3) : null,
    colors: color && color.itemSize >= 3 ? floats(color, 4, 1) : null,
    skin: skinIndex && skinWeight && skinIndex.itemSize === 4 && skinWeight.itemSize === 4 ? { joints: Uint16Array.from(floats(skinIndex, 4)), weights: floats(skinWeight, 4) } : null,
    indices,
  };
}

const position = new THREE.Vector3();
const quaternion = new THREE.Quaternion();
const scale = new THREE.Vector3();
const matrix = new THREE.Matrix4();
const point = new THREE.Vector3();

/** What a skinned mesh's joint does to its vertices: the bone's place now, from where it was bound. */
function jointMatrix(mesh: THREE.SkinnedMesh, k: number, out: THREE.Matrix4): THREE.Matrix4 {
  const bone = mesh.skeleton.bones[k];
  const inverse = mesh.skeleton.boneInverses[k];
  if (!bone || !inverse) return out.identity();
  return out.multiplyMatrices(bone.matrixWorld, inverse).multiply(mesh.bindMatrix);
}

// --- Gathering -------------------------------------------------------------------------

interface Listed {
  joint: THREE.Object3D;
  bone: string | null;
  shape: Shape;
  offset: THREE.Vector3;
  rotation: THREE.Quaternion;
  fitted: boolean;
}

/** Everything a cloth is built from, gathered from the scene. */
interface Gathered {
  root: THREE.Object3D;
  /** The meshes it is drawn in, and how each rides the simulated mesh (null: it is that). */
  parts: { mesh: THREE.Mesh; wrap: Wrap | null }[];
  /** The simulated meshes that aren't drawn. */
  hidden: THREE.Mesh[];
  joints: THREE.Object3D[];
  invBinds: Float32Array;
  model: ClothModel;
  colliders: Listed[];
  /** The object whose physics body wears the cloth. */
  wearer: THREE.Object3D | null;
  /** Every particle's place in the world now, on its joints. */
  start: Float32Array;
}

/** The joints' matrices from rest space to the world, 16 numbers each. */
function skinMatrices(joints: readonly THREE.Object3D[], invBinds: Float32Array, world: Float32Array, out: Float64Array): void {
  for (let j = 0; j < joints.length; j++) {
    const m = joints[j].matrixWorld.elements;
    const o = j * 16;
    for (let k = 0; k < 16; k++) world[o + k] = m[k];
    // world × inverse bind, column by column.
    for (let c = 0; c < 4; c++) {
      const b0 = invBinds[o + c * 4];
      const b1 = invBinds[o + c * 4 + 1];
      const b2 = invBinds[o + c * 4 + 2];
      const b3 = invBinds[o + c * 4 + 3];
      for (let r = 0; r < 4; r++) out[o + c * 4 + r] = m[r] * b0 + m[4 + r] * b1 + m[8 + r] * b2 + m[12 + r] * b3;
    }
  }
}

/**
 * Shapes fitted to the body a cloth is worn on: for each bone, the shape around the vertices
 * it moves most, in the world as it stands now.
 */
function fitBody(body: readonly THREE.SkinnedMesh[]): { joint: THREE.Object3D; fit: Fitted }[] {
  const clouds = new Map<THREE.Object3D, number[]>();
  let total = 0;
  const low = new THREE.Vector3(Infinity, Infinity, Infinity);
  const high = new THREE.Vector3(-Infinity, -Infinity, -Infinity);
  for (const mesh of body) {
    let data: MeshData;
    try {
      data = readMesh(mesh.geometry);
    } catch {
      continue;
    }
    if (!data.skin) continue;
    const matrices = mesh.skeleton.bones.map((_, k) => jointMatrix(mesh, k, new THREE.Matrix4()));
    const { joints, weights } = data.skin;
    for (let v = 0; v < data.positions.length / 3; v++) {
      // The joint that moves it most (the last of those that move it equally).
      let most = 0;
      for (let k = 1; k < 4; k++) if (weights[v * 4 + k] >= weights[v * 4 + most]) most = k;
      const k = joints[v * 4 + most];
      const joint = mesh.skeleton.bones[k];
      if (!joint) continue;
      point.set(data.positions[v * 3], data.positions[v * 3 + 1], data.positions[v * 3 + 2]).applyMatrix4(matrices[k]);
      low.min(point);
      high.max(point);
      total++;
      let cloud = clouds.get(joint);
      if (!cloud) clouds.set(joint, (cloud = []));
      cloud.push(point.x, point.y, point.z);
    }
  }
  if (total === 0) return [];
  const few = Math.max(Math.floor(total / 500), 8);
  const fitted: { joint: THREE.Object3D; fit: Fitted }[] = [];
  for (const [joint, cloud] of clouds) {
    if (cloud.length / 3 < few) continue;
    const found = fit(cloud);
    if (found) fitted.push({ joint, fit: found });
  }
  // Thin shapes (fingers, toes) are left out: thinner than about a wrist.
  const thin = Math.max(high.x - low.x, high.y - low.y, high.z - low.z) * 0.012;
  return choose(
    fitted.map((f) => f.fit),
    thin,
    24,
  ).map((i) => fitted[i]);
}

/** `null`: something it needs isn't there yet. Throws what's wrong. */
function gather(scene: THREE.Object3D, object: THREE.Object3D, mesh: string, sim: string, def: ClothDef, others: readonly Cloth[]): Gathered | null {
  const found = findParts(object, mesh);
  if (!found) return null;
  // With `sim`, that mesh is simulated and `mesh` rides it.
  let { root, parts } = found;
  let shown: THREE.Mesh[] = [];
  if (sim !== "") {
    let simulated: ReturnType<typeof findParts>;
    try {
      simulated = findParts(object, sim);
    } catch (error) {
      throw new Error(`\`sim\`: ${error instanceof Error ? error.message : String(error)}`);
    }
    if (!simulated) return null;
    if (simulated.parts.some((part) => found.parts.includes(part))) throw new Error("its `sim` is its `mesh`: leave `sim` out to simulate the mesh itself");
    shown = found.parts;
    ({ root, parts } = simulated);
  }
  root.updateWorldMatrix(true, true);

  // The cloth's meshes, and the joints that move them (each joint once).
  const joints: THREE.Object3D[] = [];
  const rawBinds: THREE.Matrix4[] = [];
  const inputs: PartInput[] = [];
  const anchor = parts[0];
  const skinned = isSkinned(anchor);
  for (const part of parts) {
    const data = readMesh(part.geometry);
    const input: PartInput = { positions: data.positions, normals: data.normals, colors: data.colors, indices: data.indices, skin: null, jointMap: [] };
    if (isSkinned(part) && data.skin && skinned) {
      part.skeleton.bones.forEach((bone, k) => {
        let at = joints.indexOf(bone);
        if (at < 0) {
          bone.updateWorldMatrix(true, false);
          joints.push(bone);
          rawBinds.push(new THREE.Matrix4().multiplyMatrices(part.skeleton.boneInverses[k] ?? new THREE.Matrix4(), part.bindMatrix));
          at = joints.length - 1;
        }
        input.jointMap.push(at);
      });
      input.skin = data.skin;
    } else if (!isSkinned(part) && !skinned) {
      // Follows the first mesh's object: its vertices go into that one's space.
      if (part !== anchor) {
        matrix.copy(anchor.matrixWorld).invert().multiply(part.matrixWorld);
        for (let v = 0; v < input.positions.length; v += 3) {
          point.set(input.positions[v], input.positions[v + 1], input.positions[v + 2]).applyMatrix4(matrix);
          input.positions[v] = point.x;
          input.positions[v + 1] = point.y;
          input.positions[v + 2] = point.z;
        }
      }
    } else {
      throw new Error("some of its meshes follow a skeleton and some don't");
    }
    inputs.push(input);
  }
  if (!skinned) {
    joints.push(anchor);
    rawBinds.push(new THREE.Matrix4());
  }
  if (joints.length === 0) throw new Error("its mesh's skeleton has no joints");

  // Rest space: the mesh's own, at the size it has in the world.
  matrix.multiplyMatrices(joints[0].matrixWorld, rawBinds[0]).decompose(position, quaternion, scale);
  if (!(Number.isFinite(scale.x) && Number.isFinite(scale.y) && Number.isFinite(scale.z)) || Math.min(scale.x, scale.y, scale.z) <= 1.0e-6) throw new Error("its model is scaled to nothing");
  const size = scale.clone();
  const invBinds = new Float32Array(joints.length * 16);
  const smaller = new THREE.Matrix4().makeScale(1 / size.x, 1 / size.y, 1 / size.z);
  rawBinds.forEach((raw, j) => invBinds.set(matrix.multiplyMatrices(raw, smaller).elements, j * 16));
  // Bones named as the cloth file may name them: as the model did, or as three.js does.
  const jointNames = joints.map(nameOf);
  const asked = def.pin.bones.map((bone) => {
    const lower = bone.toLowerCase();
    if (jointNames.some((n) => n === bone || n.toLowerCase() === lower)) return bone;
    const other = joints.find((j) => j.name === bone) ?? joints.find((j) => j.name.toLowerCase() === lower);
    return other ? nameOf(other) : bone;
  });
  const model = buildModel(inputs, size, { ...def, pin: { ...def.pin, bones: asked } }, jointNames);

  const world = new Float32Array(joints.length * 16);
  const matrices = new Float64Array(joints.length * 16);
  skinMatrices(joints, invBinds, world, matrices);
  const start = new Float32Array(model.count * 3);
  for (let i = 0; i < model.count; i++) skinnedPlace(model, matrices, i, point).toArray(start, i * 3);

  // The mesh that rides the simulated one: each of its vertices tied to a triangle of it.
  const drawn: Gathered["parts"] = parts.map((part) => ({ mesh: part, wrap: null }));
  const hidden: THREE.Mesh[] = [];
  if (shown.length > 0) {
    const restNormals = new Float32Array(model.count * 3);
    particleNormals(model.faces, model.rest, restNormals);
    hidden.push(...parts);
    drawn.length = 0;
    const grow = new THREE.Matrix4().makeScale(size.x, size.y, size.z);
    for (const part of shown) {
      part.updateWorldMatrix(true, false);
      const data = readMesh(part.geometry);
      // What takes its vertices into the simulated mesh's rest space.
      const own = new THREE.Matrix4();
      if (isSkinned(part) && skinned) {
        // Both are bound to one skeleton in one pose, so any joint they share says how
        // one's space lies in the other's.
        const k = part.skeleton.bones.findIndex((bone) => joints.includes(bone));
        if (k < 0) throw new Error("its `mesh` and its `sim` are on different skeletons");
        own.copy(rawBinds[joints.indexOf(part.skeleton.bones[k])]).invert().multiply(matrix.multiplyMatrices(part.skeleton.boneInverses[k] ?? new THREE.Matrix4(), part.bindMatrix));
      } else if (!isSkinned(part) && !skinned) {
        own.copy(anchor.matrixWorld).invert().multiply(part.matrixWorld);
      } else {
        throw new Error("one of its `mesh` and its `sim` follows a skeleton and the other doesn't");
      }
      const tangent = part.geometry.getAttribute("tangent") as Attribute | undefined;
      const tangents = tangent && tangent.itemSize === 4 ? floats(tangent, 4) : null;
      drawn.push({ mesh: part, wrap: bindWrap(model.faces, model.rest, restNormals, data.positions, data.normals, tangents, own.premultiply(grow).elements) });
    }
  }

  // The body it's worn on: the other meshes on its skeleton (a mesh with no skeleton of its
  // own is worn by the skeleton its object hangs on: a cape that is a child of a bone).
  const on = new Set<THREE.Object3D>(joints);
  if (!skinned) for (let at = anchor.parent; at; at = at.parent) on.add(at);
  // Not the meshes of other cloths: those that haven't started yet (a skirt beside this
  // cape), and the simulated meshes of those that have.
  const theirs = new Set<THREE.Object3D>([...parts, ...shown]);
  for (const other of others) {
    if (other.object === object) continue;
    if (other.live) {
      for (const { mesh: simulated } of other.live.hidden) theirs.add(simulated);
      continue;
    }
    for (const name of other.sim === "" ? [other.mesh] : [other.mesh, other.sim]) {
      try {
        for (const part of findParts(other.object, name)?.parts ?? []) theirs.add(part);
      } catch {
        // Its own problem, told when it starts.
      }
    }
  }
  const body: THREE.SkinnedMesh[] = [];
  scene.traverse((o) => {
    if (isSkinned(o) && isMesh(o) && !theirs.has(o) && o.skeleton.bones.some((bone) => on.has(bone))) body.push(o);
  });

  // Its colliders: the file's own, then shapes fitted to the body.
  const colliders: Listed[] = [];
  const everything = below(root);
  for (const mesh of body) everything.push(...mesh.skeleton.bones);
  def.colliders.forEach((collider, i) => {
    let joint: THREE.Object3D = anchor;
    if (collider.bone !== null) {
      const bone = named(everything, collider.bone);
      if (!bone) throw new Error(`[[collider]] ${i + 1}: its model has no bone named ${JSON.stringify(collider.bone)}`);
      joint = bone;
    }
    const { offset, rotation } = poseOf(collider);
    colliders.push({ joint, bone: collider.bone, shape: shapeOf(collider), offset, rotation, fitted: false });
  });
  if (def.collide.body && body.length > 0) {
    for (const mesh of body) mesh.skeleton.bones.forEach((bone) => bone.updateWorldMatrix(true, false));
    // Those the cloth can reach: within its own size of where it hangs now.
    const low = new THREE.Vector3(Infinity, Infinity, Infinity);
    const high = new THREE.Vector3(-Infinity, -Infinity, -Infinity);
    for (let i = 0; i < model.count; i++) {
      point.fromArray(start, i * 3);
      low.min(point);
      high.max(point);
    }
    const reach = high.distanceTo(low) * 0.5;
    for (const { joint, fit: shape } of fitBody(body)) {
      const nearest = point.copy(shape.center).clamp(low, high);
      if (nearest.distanceTo(shape.center) > bound(shape.shape) + reach) continue;
      joint.matrixWorld.decompose(position, quaternion, scale);
      const back = quaternion.clone().invert();
      colliders.push({ joint, bone: nameOf(joint) || null, shape: shape.shape, offset: shape.center.clone().sub(position).applyQuaternion(back), rotation: back.clone().multiply(shape.rotation), fitted: true });
    }
  }

  // Who wears it: the nearest physics body at or above its model.
  let wearer: THREE.Object3D | null = null;
  for (let at: THREE.Object3D | null = root; at; at = at.parent) {
    const data = at.userData;
    if (data.RigidBody !== undefined || data.CharacterController !== undefined || data.Collider !== undefined) {
      wearer = at;
      break;
    }
  }
  return { root, parts: drawn, hidden, joints, invBinds, model, colliders, wearer, start };
}

// --- A cloth's meshes while it's simulated ---------------------------------------------

/** Gives a mesh a copy the simulation writes: plain vertices, no skeleton. `wrap`: how it rides the simulated mesh, when it isn't that. */
function takeOver(part: THREE.Mesh, wrap: Wrap | null): LivePart {
  const source = part.geometry;
  const copy = new THREE.BufferGeometry();
  copy.name = source.name;
  for (const [name, attribute] of Object.entries(source.attributes)) {
    if (name === "position" || name === "normal" || name === "tangent" || name === "skinIndex" || name === "skinWeight") continue;
    copy.setAttribute(name, attribute);
  }
  copy.setIndex(source.getIndex());
  for (const group of source.groups) copy.addGroup(group.start, group.count, group.materialIndex);
  copy.setDrawRange(source.drawRange.start, source.drawRange.count);
  const places = new THREE.BufferAttribute(floats(source.getAttribute("position") as Attribute, 3), 3);
  places.setUsage(THREE.DynamicDrawUsage);
  copy.setAttribute("position", places);
  const normal = source.getAttribute("normal") as Attribute | undefined;
  const normals = new THREE.BufferAttribute(normal && normal.itemSize === 3 ? floats(normal, 3) : new Float32Array(places.count * 3).map((_, i) => (i % 3 === 2 ? 1 : 0)), 3);
  normals.setUsage(THREE.DynamicDrawUsage);
  copy.setAttribute("normal", normals);
  const tangent = source.getAttribute("tangent") as Attribute | undefined;
  const uv = source.getAttribute("uv") as Attribute | undefined;
  let uvs: Float32Array | null = null;
  let sides: Float32Array | null = null;
  if (tangent && tangent.itemSize === 4) {
    const tangents = new THREE.BufferAttribute(floats(tangent, 4), 4);
    copy.setAttribute("tangent", tangents);
    // (A mesh that rides the simulated one keeps its own tangents, turned with it.)
    if (wrap) tangents.setUsage(THREE.DynamicDrawUsage);
    else if (uv && uv.itemSize === 2) {
      tangents.setUsage(THREE.DynamicDrawUsage);
      uvs = floats(uv, 2);
      sides = new Float32Array(tangents.count);
      for (let v = 0; v < sides.length; v++) sides[v] = tangents.getW(v);
    }
  }

  if (!isSkinned(part)) {
    part.geometry = copy;
    return { shown: part, original: part, originalGeometry: source, geometry: copy, uvs, sides, wrap };
  }
  // A skinned mesh draws its vertices on its bones whatever they hold: a plain mesh takes
  // its place in the model while the cloth lives.
  const shown = new THREE.Mesh(copy, part.material);
  shown.name = part.name;
  shown.userData = part.userData;
  shown.position.copy(part.position);
  shown.quaternion.copy(part.quaternion);
  shown.scale.copy(part.scale);
  shown.matrixAutoUpdate = part.matrixAutoUpdate;
  shown.matrix.copy(part.matrix);
  shown.visible = part.visible;
  shown.castShadow = part.castShadow;
  shown.receiveShadow = part.receiveShadow;
  shown.renderOrder = part.renderOrder;
  shown.frustumCulled = part.frustumCulled;
  shown.layers.mask = part.layers.mask;
  swap(part, shown);
  return { shown, original: part, originalGeometry: source, geometry: copy, uvs, sides, wrap };
}

/** Puts `to` where `from` is in the scene: the same parent, the same place among its children, `from`'s children. */
function swap(from: THREE.Object3D, to: THREE.Object3D): void {
  const parent = from.parent;
  if (parent) {
    const at = parent.children.indexOf(from);
    if (at >= 0) parent.children[at] = to;
    to.parent = parent;
    from.parent = null;
  }
  for (const child of [...from.children]) to.add(child);
}

/** Gives a cloth's mesh back to the model. */
function giveBack(part: LivePart): void {
  if (part.shown === part.original) {
    // Something else gave the mesh another geometry meanwhile: it stays as it is now.
    if (part.original.geometry === part.geometry) part.original.geometry = part.originalGeometry;
  } else if (part.shown.parent) {
    part.original.position.copy(part.shown.position);
    part.original.quaternion.copy(part.shown.quaternion);
    part.original.scale.copy(part.shown.scale);
    part.original.visible = part.shown.visible;
    swap(part.shown, part.original);
  }
  part.geometry.dispose();
}

// --- The game's cloths ------------------------------------------------------------------

/** A cloth file as read: its text (null when it didn't come), and what it says or why it can't be used. */
type Loaded = ({ def: ClothDef } | { error: string }) & { text: string | null };

/** Reads a cloth file from public/. `again` asks the server, not the browser's cache, and gives null when the server doesn't answer. */
async function readFile(file: string, again: boolean): Promise<Loaded | null> {
  let text: string;
  try {
    const response = await fetch(file, again ? { cache: "no-store" } : undefined);
    // A page instead of the file: the dev server's answer for a file that isn't there.
    if (!response.ok || (response.headers.get("content-type") ?? "").includes("text/html")) return { error: `its file didn't load: ${file} isn't in public/`, text: null };
    text = await response.text();
  } catch (error) {
    return again ? null : { error: `its file didn't load: ${file}: ${error instanceof Error ? error.message : String(error)}`, text: null };
  }
  try {
    return { def: parseCloth(text), text };
  } catch (error) {
    return { error: `its file didn't load: ${file}: ${error instanceof Error ? error.message : String(error)}`, text };
  }
}

/**
 * What a cloth file's `solver` comes to in a game: Jolt's own cloth ("jolt"), z3d's solver on
 * the CPU ("z3d") or on the graphics card ("gpu"). `world` says the file wants the cloth to
 * meet the game's physics bodies (only Jolt's cloth does), `itself` that it keeps off itself
 * (Jolt's cloth can't), `jolt` that Jolt's cloth can run it otherwise (it has no `[pin]
 * drive`), `gpu` that there's a graphics card to compute on.
 */
export function chooseSolver(asked: SolverChoice, particles: number, world: boolean, itself: boolean, jolt: boolean, gpu: boolean): "jolt" | "z3d" | "gpu" {
  jolt = jolt && !itself;
  const big = itself ? AUTO_GPU_SELF_PARTICLES : AUTO_GPU_PARTICLES;
  const onCpu = jolt ? "jolt" : "z3d";
  if (asked === "cpu") return onCpu;
  // Where the graphics card can't run it, the CPU runs the same solver the same way.
  if (asked === "gpu") return gpu ? "gpu" : "z3d";
  // By itself it never gives up meeting the game's bodies for speed.
  return gpu && particles >= big && !(jolt && world) ? "gpu" : onCpu;
}

/** A cloth's constraints for z3d's solver, from its file. `gravity`: metres a second squared. */
function constraintsOf(def: ClothDef, model: ClothModel, gravity: number): Constraints {
  const { stretch, shear, bend } = compliances(def, gravity);
  return buildConstraints({
    rest: model.rest,
    invMass: model.invMass,
    faces: model.faces,
    compliance: stretch,
    shearCompliance: shear,
    bendCompliance: bend,
    bend: def.keep_folds ? "dihedral" : "distance",
    tether: def.tether,
    tetherStretch: Math.fround(1 + Math.fround(def.stretch)),
  });
}

/** Every cloth of one game's physics: starts them, drives them before each physics step, reads them after, and draws them. */
export class Cloths {
  readonly list: Cloth[] = [];
  /** Cloth drawn over the game (`z3d cloth draw`), once asked for. */
  drawing: ClothDrawing | null = null;
  private readonly files = new Map<string, Promise<Loaded>>();
  // Reused every frame.
  private places = new Float32Array(0);
  private normals = new Float32Array(0);
  private localNormals = new Float32Array(0);
  /** Each particle's own normal, and where a riding mesh's vertex is (with its normal and tangent). */
  private particleNormals = new Float32Array(0);
  private readonly wrapped = new Float64Array(9);
  private readonly eye = new THREE.Vector3();
  private tangents = new Float32Array(0);
  private readonly wearerVelocity = new THREE.Vector3();
  private readonly toLocal = new THREE.Matrix4();
  private readonly place = new THREE.Vector3();
  private readonly turn = new THREE.Quaternion();
  /** The graphics card's side of cloth, once a cloth runs there. */
  private gpu: Gpu | null = null;
  /** The graphics card turned out not to run cloth here (its shader failed): the CPU does. */
  private noGpu = false;
  /** Places that came back from the graphics card. */
  private back = new Float32Array(0);

  constructor(readonly physics: Physics) {
    physics.beforeSolve((dt) => this.drive(dt));
    physics.afterStep((dt) => this.read(dt));
    physics.game.beforeDraw(() => this.draw());
  }

  /** Whether cloth is drawn over the game. */
  get shown(): boolean {
    return this.drawing?.shown ?? false;
  }

  /**
   * Draws cloth over the game (`z3d cloth draw`), or stops: every cloth's edges (cyan), its
   * held vertices (red) and the shapes it collides with (fitted green, listed yellow).
   */
  async show(on: boolean): Promise<void> {
    if (!this.drawing) {
      if (!on) return;
      this.drawing = new (await import("./draw")).ClothDrawing(this.physics.game);
    }
    this.drawing.show(on);
  }

  /** A cloth file, read once. */
  load(file: string): Promise<Loaded> {
    let loading = this.files.get(file);
    if (!loading) {
      loading = readFile(file, false) as Promise<Loaded>;
      this.files.set(file, loading);
    }
    return loading;
  }

  /**
   * Reads every cloth file again, and starts the cloths of a changed one again on it. A game
   * on the dev server does it every second (see ./agent), so a cloth file can be changed
   * while the game runs.
   */
  async reread(): Promise<void> {
    for (const [file, loading] of [...this.files]) {
      const before = await loading;
      const now = await readFile(file, true);
      // The server didn't answer (it's restarting), or the file was read again meanwhile.
      if (!now || this.files.get(file) !== loading) continue;
      if (now.text === before.text && ("error" in now ? now.error : null) === ("error" in before ? before.error : null)) continue;
      this.files.set(file, Promise.resolve(now));
      for (const cloth of this.list) if (!cloth.removed && cloth.file === file) this.again(cloth);
    }
  }

  /** Starts a cloth again from its file. */
  private again(cloth: Cloth): void {
    this.retire(cloth);
    cloth.failed = false;
    cloth.def = null;
    Object.assign(cloth.status, noStatus());
    void cloth.begin();
  }

  /** Says why a cloth can't run: in its status and in the console. */
  fail(cloth: Cloth, problem: string): void {
    const scene = this.physics.game.scene;
    console.error(`${addressOf(cloth.object, scene) || cloth.object.name || "An object"}: Cloth ${JSON.stringify(cloth.file)}: ${problem}.`);
    Object.assign(cloth.status, noStatus(), { error: problem });
    cloth.failed = true;
  }

  /** Starts a cloth if everything it needs is there. */
  start(cloth: Cloth): void {
    if (cloth.live || cloth.failed || cloth.removed || !cloth.def) return;
    const scene = this.physics.game.scene;
    if (!isUnder(cloth.object, scene)) return;
    try {
      const gathered = gather(scene, cloth.object, cloth.mesh, cloth.sim, cloth.def, this.list);
      if (!gathered) return;
      cloth.live = this.make(cloth.def, gathered);
    } catch (error) {
      this.fail(cloth, error instanceof Error ? error.message : String(error));
      return;
    }
    const live = cloth.live;
    Object.assign(cloth.status, noStatus(), { ready: true, solver: live.backend.kind, vertices: live.model.count, shown_vertices: live.parts.reduce((sum, part) => sum + (part.wrap?.count ?? 0), 0), triangles: live.model.faces.length / 3, pinned: live.model.pinned, loose: live.model.loose, colliders: live.colliders.length, world: live.backend.kind === "jolt" && live.def.collide.world, self_distance: selfDistance(live) });
    if (live.model.pinned === 0) console.warn(`${addressOf(cloth.object, scene) || cloth.object.name || "An object"}: its cloth file's [pin] holds nothing, so the whole cloth falls free.`);
  }

  private make(def: ClothDef, gathered: Gathered): Live {
    const { model, joints, invBinds, start, wearer } = gathered;
    let root = gathered.root;
    root.matrixWorld.decompose(position, quaternion, scale);
    const origin = position.clone();
    // Where each listed collider is in the world now.
    const colliders: LiveCollider[] = gathered.colliders.map((listed) => {
      listed.joint.matrixWorld.decompose(position, quaternion, scale);
      const place = listed.offset.clone().applyQuaternion(quaternion).add(position);
      const turn = quaternion.clone().multiply(listed.rotation);
      return { ...listed, place, turn, back: turn.clone().invert(), handle: -1 };
    });
    // How deep each particle starts inside its shapes, which it may stay (`ClothModel.slack`).
    if (colliders.length > 0) {
      model.slack = new Float32Array(model.count);
      for (let i = 0; i < model.count; i++) {
        if (model.invMass[i] <= 0) continue;
        let nearest = Infinity;
        for (const collider of colliders) {
          point.fromArray(start, i * 3).sub(collider.place).applyQuaternion(collider.back);
          nearest = Math.min(nearest, distance(collider.shape, point.x, point.y, point.z));
        }
        model.slack[i] = Math.max(def.thickness - nearest, 0);
      }
    }
    let backend: Backend;
    // Jolt's cloth has no drive back to the body, so a cloth with one runs on z3d's own.
    const which = chooseSolver(def.solver, model.count, def.collide.world, def.collide.self, model.drive.length === 0, this.device() !== null);
    if (which === "jolt") {
      const body = new JoltCloth(this.physics, def, model, invBinds, origin);
      try {
        body.ignore(wearer ? this.physics.bodyId(wearer) : null);
        for (const collider of colliders) collider.handle = body.addCollider(collider.shape, collider.place, collider.turn, def.friction);
      } catch (error) {
        body.remove();
        throw error;
      }
      backend = { kind: "jolt", body };
    } else {
      // Kept against an origin, where the cloth is.
      const places = start.slice();
      for (let i = 0; i < places.length; i += 3) {
        places[i] -= origin.x;
        places[i + 1] -= origin.y;
        places[i + 2] -= origin.z;
      }
      const constraints = constraintsOf(def, model, this.physics.gravity.length());
      const driver = new Driver(model, origin);
      const device = this.device();
      if (which === "gpu" && device) {
        if (!this.gpu) {
          this.gpu = new Gpu(device);
          this.physics.game.settlers.push(() => this.settle());
        }
        if (colliders.length > MAX_COLLIDERS) console.warn(`A cloth on the graphics card collides with its first ${MAX_COLLIDERS} shapes; this one has ${colliders.length}.`);
        backend = { kind: "gpu", driver, constraints, cloth: this.gpu.add(constraints, model, places), sent: [], spare: [], from: 0, seen: 0 };
      } else {
        backend = { kind: "z3d", driver, solver: new Solver(constraints, model, places, origin) };
      }
    }

    // Each mesh gets a copy the simulation writes.
    const parts = gathered.parts.map((part) => takeOver(part.mesh, part.wrap));
    // The simulated meshes that something else is drawn for aren't drawn themselves.
    const hidden = gathered.hidden.map((mesh) => {
      const visible = mesh.visible;
      mesh.visible = false;
      return { mesh, visible };
    });
    // The mesh the cloth was found on may be one that a stand-in took the place of.
    root = parts.find((part) => part.original === root)?.shown ?? root;
    const nearHeld: number[] = [];
    for (let i = 0; i < model.count; i++) if (model.free[i] < 1) nearHeld.push(i);
    const outside = [...joints, ...colliders.map((c) => c.joint), ...parts.map((part) => part.shown)].filter((joint, i, all) => !isUnder(joint, root) && all.indexOf(joint) === i);
    root.matrixWorld.decompose(position, quaternion, scale);
    return {
      def,
      model,
      root,
      parts,
      hidden,
      joints,
      invBinds,
      colliders,
      backend,
      wearer,
      positions: start.slice(),
      velocities: new Float32Array(start.length),
      skinAtStep: start.slice(),
      rootAtStep: position.clone(),
      lastRoot: null,
      nearHeld: Uint32Array.from(nearHeld),
      reset: true,
      enabled: true,
      asleep: false,
      window: null,
      windowSteps: 0,
      speed: 0,
      calmSteps: 0,
      steps: 0,
      jointsWorld: new Float32Array(joints.length * 16),
      matrices: new Float64Array(joints.length * 16),
      outside,
    };
  }

  /** Takes a cloth out of the physics world and gives its meshes back to the model. */
  retire(cloth: Cloth): void {
    const live = cloth.live;
    if (!live) return;
    cloth.live = null;
    if (live.backend.kind === "jolt") live.backend.body.remove();
    else if (live.backend.kind === "gpu") this.gpu?.remove(live.backend.cloth);
    for (const { mesh, visible } of live.hidden) mesh.visible = visible;
    for (const part of live.parts) giveBack(part);
  }

  /**
   * The graphics card cloth can compute on: the one three.js draws with, when that is WebGPU,
   * the game has a window, and it can run the solver. Null where there's none.
   */
  private device(): GPUDevice | null {
    const game = this.physics.game;
    if (this.noGpu || WINDOWLESS || game.backend !== "webgpu") return null;
    const device = (game.renderer.backend as { device?: GPUDevice | null }).device;
    return device && Gpu.supported(device) ? device : null;
  }

  /** A record of a step for the graphics card, as a new one. */
  private sentFor(on: OnGpu, origin: THREE.Vector3, root: THREE.Vector3, held: number, colliders: number): Sent {
    const sent = on.spare.pop() ?? { step: 0, origin: new THREE.Vector3(), root: new THREE.Vector3(), skin: new Float32Array(held * 3), colliders: new Float32Array(colliders * 7) };
    sent.step = 0;
    sent.origin.copy(origin);
    sent.root.copy(root);
    return sent;
  }

  /** Whether a living cloth's model is still what it was started on. */
  private stale(live: Live): boolean {
    const scene = this.physics.game.scene;
    for (const part of live.parts) if (!isUnder(part.shown, scene) || part.shown.geometry !== part.geometry) return true;
    for (const joint of live.joints) if (!isUnder(joint, scene)) return true;
    return false;
  }

  /** Brings a cloth's joints up to where they are now. */
  private refresh(live: Live): void {
    live.root.updateWorldMatrix(true, true);
    for (const joint of live.outside) joint.updateWorldMatrix(true, false);
  }

  /**
   * Before each physics step: starts cloths that wait, tells every cloth where its joints
   * and colliders are now, carries it along when its wearer jumped, and lets the air push it.
   * Cloths on z3d's own solver take their step here.
   */
  private drive(dt: number): void {
    if (dt <= 0) return;
    const gpu = this.gpu;
    if (gpu?.failed && !this.noGpu) {
      // The cloths there start again, on the CPU.
      this.noGpu = true;
      console.error(`Cloth can't run on the graphics card here, so it runs on the CPU: ${gpu.failed}`);
      for (const cloth of this.list) if (cloth.live?.backend.kind === "gpu") this.again(cloth);
    }
    const time = (this.physics.steps + 1) * this.physics.dt;
    // Where the game's camera is: cloth far from it can sleep.
    const eye = this.physics.game.camera;
    eye.updateWorldMatrix(true, false);
    const camera = this.eye.setFromMatrixPosition(eye.matrixWorld);
    const last = new THREE.Vector3();
    const step = new THREE.Vector3();
    const turned = new THREE.Quaternion();
    for (const cloth of this.list) {
      this.follow(cloth);
      const live = cloth.live;
      if (!live) continue;
      this.refresh(live);
      skinMatrices(live.joints, live.invBinds, live.jointsWorld, live.matrices);
      const place = this.place;
      const turn = this.turn;
      live.root.matrixWorld.decompose(place, turn, scale);
      const model = live.model;
      const backend = live.backend;
      const body = backend.kind === "jolt" ? backend.body : null;

      // Further from the camera than its file says: it isn't simulated, and is drawn where
      // its joints put it. It starts again, there and at rest, a little nearer.
      const reach = live.def.sleep_distance * (live.asleep ? 0.9 : 1);
      const far = reach > 0 && camera.distanceTo(place) > reach;
      if (far !== live.asleep) {
        live.asleep = far;
        if (!far) live.reset = true;
        body?.sleep(far);
        if (backend.kind === "gpu") {
          // Steps on their way back are from before: they aren't shown.
          backend.spare.push(...backend.sent.splice(0));
          backend.from = backend.cloth.steps + 1;
        }
      }
      if (live.asleep) {
        for (let i = 0; i < model.count; i++) skinnedPlace(model, live.matrices, i, point).toArray(live.positions, i * 3);
        for (const i of live.nearHeld) {
          live.skinAtStep[i * 3] = live.positions[i * 3];
          live.skinAtStep[i * 3 + 1] = live.positions[i * 3 + 1];
          live.skinAtStep[i * 3 + 2] = live.positions[i * 3 + 2];
        }
        live.velocities.fill(0);
        live.rootAtStep.copy(place);
        if (live.lastRoot) {
          live.lastRoot.place.copy(place);
          live.lastRoot.turn.copy(turn);
        } else {
          live.lastRoot = { place: place.clone(), turn: turn.clone() };
        }
        continue;
      }
      // z3d's solver takes everything about the step as one job.
      const own = backend.kind === "jolt" ? null : backend;
      const job = own ? own.driver.begin(place) : null;
      // A cloth on the graphics card is drawn from a step that came back, not this one.
      const on = backend.kind === "gpu" ? backend : null;
      body?.ignore(live.wearer ? this.physics.bodyId(live.wearer) : null);

      // A jump (a teleport, a respawn): the cloth goes along as it hangs, at rest.
      const hard = live.reset;
      let jumped = hard;
      if (live.lastRoot && !hard) {
        last.copy(live.lastRoot.place);
        step.copy(place).sub(last);
        if (step.length() > Math.max(40 * dt, 1)) {
          turned.copy(live.lastRoot.turn).invert().premultiply(turn);
          for (let i = 0; i < model.count; i++) {
            point.fromArray(live.positions, i * 3).sub(last).applyQuaternion(turned).add(place).toArray(live.positions, i * 3);
          }
          body?.setPositions(live.positions);
          if (own && job) own.driver.jump(job, last, live.lastRoot.turn, place, turn);
          if (on) {
            // It is drawn as it was, moved along, until a step from after the jump comes back.
            on.spare.push(...on.sent.splice(0));
            on.from = on.cloth.steps + 1;
            live.rootAtStep.copy(place);
            for (const i of live.nearHeld) point.fromArray(live.skinAtStep, i * 3).sub(last).applyQuaternion(turned).add(place).toArray(live.skinAtStep, i * 3);
          }
          live.velocities.fill(0);
          jumped = true;
        } else if (live.def.inherit_motion > 0 && step.lengthSq() > 0) {
          step.multiplyScalar(live.def.inherit_motion);
          if (!on) {
            for (let i = 0; i < model.count; i++) {
              if (model.invMass[i] <= 0) continue;
              live.positions[i * 3] += step.x;
              live.positions[i * 3 + 1] += step.y;
              live.positions[i * 3 + 2] += step.z;
            }
          }
          body?.carry(live.positions);
          job?.carry.copy(step);
        }
      }
      // How fast its wearer moves (nothing across a jump).
      if (live.lastRoot && !jumped) this.wearerVelocity.copy(place).sub(live.lastRoot.place).divideScalar(dt);
      else this.wearerVelocity.set(0, 0, 0);
      if (live.lastRoot) {
        live.lastRoot.place.copy(place);
        live.lastRoot.turn.copy(turn);
      } else {
        live.lastRoot = { place: place.clone(), turn: turn.clone() };
      }
      if (!on) live.rootAtStep.copy(place);

      if (body) {
        body.skin(live.jointsWorld, hard);
        // Held vertices move from where the joints were to where they are over a step:
        // after a jump they were here already.
        if (jumped && !hard) body.skin(live.jointsWorld, false);
      }
      if (hard) live.velocities.fill(0);
      live.reset = false;

      // What the game says now.
      const changed = cloth.enabled !== live.enabled;
      live.enabled = cloth.enabled;

      // Where the joints put the particles (the frame's drawing shows how the animation
      // moved on from here near held ones).
      const sent = on && job ? this.sentFor(on, job.origin, place, live.nearHeld.length, live.colliders.length) : null;
      if (sent) {
        let at = 0;
        for (const i of live.nearHeld) {
          skinnedPlace(model, live.matrices, i, point).toArray(sent.skin, at);
          at += 3;
        }
      } else {
        for (const i of live.nearHeld) skinnedPlace(model, live.matrices, i, point).toArray(live.skinAtStep, i * 3);
      }
      if (own && job) own.driver.skin(job, model, own.kind === "gpu" ? own.constraints : own.solver.constraints, live.matrices, !live.enabled, hard, jumped);

      for (let c = 0; c < live.colliders.length; c++) {
        const collider = live.colliders[c];
        collider.joint.matrixWorld.decompose(position, quaternion, scale);
        collider.place.copy(collider.offset).applyQuaternion(quaternion).add(position);
        collider.turn.copy(quaternion).multiply(collider.rotation);
        collider.back.copy(collider.turn).invert();
        body?.moveCollider(collider.handle, collider.place, collider.turn, jumped);
        job?.collider(collider.shape, collider.place, collider.turn);
        if (sent) {
          collider.place.toArray(sent.colliders, c * 7);
          collider.back.toArray(sent.colliders, c * 7 + 3);
        }
      }

      if (changed) body?.set(live.def.iterations, live.def.damping, live.def.gravity, live.enabled ? 1 : 0);

      const air = live.enabled && (live.def.wind.drag > 0 || live.def.wind.lift > 0);
      const settling = live.enabled ? live.def.settle : 0;
      if (body) {
        if (air) push(wind, time, dt, live.def.wind.drag, live.def.wind.lift, model.faces, model.invMass, live.positions, live.velocities);
        if (settling > 0) settle(settling, dt, this.wearerVelocity, model.invMass, live.velocities);
        if (air || settling > 0) body.setVelocities(live.velocities);
      } else if (job) {
        job.dt = dt;
        job.iterations = live.def.iterations;
        job.gravity.copy(this.physics.gravity).multiplyScalar(live.def.gravity);
        job.damping = live.def.damping;
        job.friction = live.def.friction;
        job.thickness = live.def.thickness;
        job.air = air ? { wind, time, drag: live.def.wind.drag, lift: live.def.wind.lift } : null;
        job.settle = settling;
        job.wearerVelocity.copy(this.wearerVelocity);
        // Held on its animation, it lies where that puts it, in itself or not.
        job.selfDistance = live.enabled ? selfDistance(live) : 0;
        if (backend.kind === "z3d") {
          backend.solver.run(job);
        } else if (on && sent && gpu) {
          gpu.run(on.cloth, job);
          sent.step = on.cloth.steps;
          on.sent.push(sent);
          // Steps that never come back (the graphics card fell behind) are let go.
          while (on.sent.length > 16) on.spare.push(on.sent.shift()!);
        }
      }
    }
  }

  /** Starts a cloth that waits, and starts one again whose model or component changed. */
  private follow(cloth: Cloth): void {
    if (cloth.removed) return;
    const key = `${cloth.file}\n${cloth.mesh}\n${cloth.sim}`;
    if (cloth.live && (!isUnder(cloth.anchor, this.physics.game.scene) || this.stale(cloth.live))) this.retire(cloth);
    if (cloth.key !== key) {
      // Another file or mesh: it starts again on those.
      cloth.key = key;
      this.again(cloth);
      return;
    }
    if (!cloth.live) this.start(cloth);
  }

  /**
   * After each physics step: reads every cloth back and works out what it reports. (Cloths
   * on the graphics card come back later: see `collect`.)
   */
  private read(dt: number): void {
    if (dt <= 0) return;
    for (const cloth of this.list) {
      const live = cloth.live;
      if (!live) continue;
      if (live.asleep) {
        // On its animation: nothing stretched, nothing moving against its wearer.
        if (!cloth.status.asleep) {
          live.window = null;
          Object.assign(cloth.status, { asleep: true, stretch: 0, mean_stretch: 0, speed: 0, settled: false, inside_body: 0 });
        }
        continue;
      }
      const places = live.positions;
      const backend = live.backend;
      if (backend.kind === "gpu") continue;
      if (backend.kind === "jolt") {
        backend.body.read(places, live.velocities);
      } else {
        // From against its origin, into the world.
        const { positions, velocities, origin } = backend.solver;
        for (let i = 0; i < places.length; i += 3) {
          places[i] = positions[i] + origin.x;
          places[i + 1] = positions[i + 1] + origin.y;
          places[i + 2] = positions[i + 2] + origin.z;
        }
        live.velocities.set(velocities);
      }
      this.report(cloth, live, null, 1, dt);
    }
  }

  /**
   * Every frame, before cloths are drawn: takes the steps that came back from the graphics
   * card. A cloth there is drawn and measured a frame or two behind its simulation, against
   * where its wearer and joints were at that step.
   */
  private collect(): void {
    const gpu = this.gpu;
    if (!gpu) return;
    for (const cloth of this.list) {
      const live = cloth.live;
      if (!live || live.backend.kind !== "gpu") continue;
      const on = live.backend;
      const count = live.model.count;
      if (this.back.length < count * 3) this.back = new Float32Array(count * 3);
      const back = this.back;
      const step = gpu.collect(on.cloth, back);
      // (A last step that isn't on its way back yet is from here on.)
      gpu.read(on.cloth);
      if (step === null) continue;
      while (on.sent.length > 0 && on.sent[0].step < step) on.spare.push(on.sent.shift()!);
      if (step < on.from || on.sent.length === 0 || on.sent[0].step !== step) continue;
      const sent = on.sent.shift()!;
      const steps = step - on.seen;
      on.seen = step;
      const places = live.positions;
      for (let i = 0; i < count * 3; i += 3) {
        places[i] = back[i] + sent.origin.x;
        places[i + 1] = back[i + 1] + sent.origin.y;
        places[i + 2] = back[i + 2] + sent.origin.z;
      }
      live.rootAtStep.copy(sent.root);
      let at = 0;
      for (const i of live.nearHeld) {
        live.skinAtStep[i * 3] = sent.skin[at];
        live.skinAtStep[i * 3 + 1] = sent.skin[at + 1];
        live.skinAtStep[i * 3 + 2] = sent.skin[at + 2];
        at += 3;
      }
      this.report(cloth, live, sent.colliders, steps, this.physics.dt);
      on.spare.push(sent);
    }
  }

  /**
   * Done when every cloth on the graphics card shows its last step: z3d waits for this after
   * each step it takes the game through itself, so its steps are seen one by one as they are
   * in play, and what it looks at next is their doing.
   */
  private async settle(): Promise<void> {
    const gpu = this.gpu;
    if (!gpu) return;
    const behind = (): GpuCloth[] => this.list.flatMap((cloth) => (cloth.live?.backend.kind === "gpu" && cloth.live.backend.seen < cloth.live.backend.cloth.steps ? [cloth.live.backend.cloth] : []));
    // (Twice where the last step's read-back had to wait for a buffer; no more than that.)
    for (let round = 0; round < 3; round++) {
      const cloths = behind();
      if (cloths.length === 0) return;
      await Promise.all(cloths.map((cloth) => gpu.arrived(cloth)));
      this.collect();
    }
  }

  /**
   * What a cloth reports after `steps` more steps: how stretched it is, how fast it moves,
   * whether it has settled and how much of it is inside its body shapes. `poses`: where
   * those shapes were (each one's place and what turns the world into its own space, 7
   * numbers), or null for where they are now.
   */
  private report(cloth: Cloth, live: Live, poses: Float32Array | null, steps: number, dt: number): void {
    const model = live.model;
    const places = live.positions;
    live.steps += steps;

    const [most, mean] = stretch(model, places);
    // How fast it moves against its wearer, measured over a quarter of a second. (From one
    // step to the next a hanging cloth trembles by a fraction of a millimetre as the solver
    // holds it up; over the window that comes to nothing.)
    const root = live.rootAtStep;
    if (!live.window) {
      live.window = new Float32Array(places.length);
      for (let i = 0; i < model.count; i++) {
        live.window[i * 3] = places[i * 3] - root.x;
        live.window[i * 3 + 1] = places[i * 3 + 1] - root.y;
        live.window[i * 3 + 2] = places[i * 3 + 2] - root.z;
      }
      live.windowSteps = 0;
      live.speed = 0;
      live.calmSteps = 0;
    }
    live.windowSteps += steps;
    if (live.windowSteps >= SPEED_STEPS) {
      let moved = 0;
      let free = 0;
      const window = live.window;
      for (let i = 0; i < model.count; i++) {
        const x = places[i * 3] - root.x;
        const y = places[i * 3 + 1] - root.y;
        const z = places[i * 3 + 2] - root.z;
        if (model.invMass[i] > 0) {
          moved += Math.hypot(x - window[i * 3], y - window[i * 3 + 1], z - window[i * 3 + 2]);
          free++;
        }
        window[i * 3] = x;
        window[i * 3 + 1] = y;
        window[i * 3 + 2] = z;
      }
      live.speed = moved / Math.max(free, 1) / (live.windowSteps * dt);
      live.calmSteps = live.speed < CALM_SPEED ? live.calmSteps + live.windowSteps : 0;
      live.windowSteps = 0;
    }
    // Deeper in a body shape than the cloth's own thickness (or half a centimetre).
    const deep = -Math.max(live.def.thickness, 0.005);
    let inside = 0;
    if (live.colliders.length > 0) {
      for (let i = 0; i < model.count; i++) {
        if (model.invMass[i] <= 0) continue;
        for (let c = 0; c < live.colliders.length; c++) {
          const collider = live.colliders[c];
          point.set(places[i * 3], places[i * 3 + 1], places[i * 3 + 2]);
          if (poses) point.sub(position.fromArray(poses, c * 7)).applyQuaternion(quaternion.fromArray(poses, c * 7 + 3));
          else point.sub(collider.place).applyQuaternion(collider.back);
          if (distance(collider.shape, point.x, point.y, point.z) < deep) {
            inside++;
            break;
          }
        }
      }
    }
    const status = cloth.status;
    status.stretch = most;
    status.mean_stretch = mean;
    status.speed = live.speed;
    status.settled = live.calmSteps >= CALM_STEPS;
    status.asleep = false;
    status.inside_body = inside;
    status.steps = live.steps;
  }

  /** Puts each cloth's particles in its meshes, every frame. */
  private draw(): void {
    this.collect();
    for (const cloth of this.list) {
      if (!cloth.live) this.start(cloth);
      const live = cloth.live;
      if (!live) continue;
      const model = live.model;
      const count = model.count;
      this.refresh(live);

      // Where each particle shows: the simulation's place, carried along with its wearer
      // since the last physics step; near held vertices, the animation's place now.
      live.root.matrixWorld.decompose(position, quaternion, scale);
      const mx = position.x - live.rootAtStep.x;
      const my = position.y - live.rootAtStep.y;
      const mz = position.z - live.rootAtStep.z;
      if (this.places.length < count * 3) this.places = new Float32Array(count * 3);
      const places = this.places;
      for (let i = 0; i < count; i++) {
        places[i * 3] = live.positions[i * 3] + mx;
        places[i * 3 + 1] = live.positions[i * 3 + 1] + my;
        places[i * 3 + 2] = live.positions[i * 3 + 2] + mz;
      }
      if (live.nearHeld.length > 0) {
        skinMatrices(live.joints, live.invBinds, live.jointsWorld, live.matrices);
        for (const i of live.nearHeld) {
          const free = model.free[i];
          skinnedPlace(model, live.matrices, i, point);
          places[i * 3] = live.positions[i * 3] + mx * free + (point.x - live.skinAtStep[i * 3]) * (1 - free);
          places[i * 3 + 1] = live.positions[i * 3 + 1] + my * free + (point.y - live.skinAtStep[i * 3 + 1]) * (1 - free);
          places[i * 3 + 2] = live.positions[i * 3 + 2] + mz * free + (point.z - live.skinAtStep[i * 3 + 2]) * (1 - free);
        }
      }

      // Normals: each triangle's, weighted by its size, shared by the vertices of a slot.
      if (this.normals.length < model.slots * 3) this.normals = new Float32Array(model.slots * 3);
      const normals = this.normals.fill(0, 0, model.slots * 3);
      for (const map of model.parts) {
        const { particle, slot, triangles } = map;
        for (let t = 0; t < triangles.length; t += 3) {
          const a = particle[triangles[t]] * 3;
          const b = particle[triangles[t + 1]] * 3;
          const c = particle[triangles[t + 2]] * 3;
          const e1x = places[b] - places[a];
          const e1y = places[b + 1] - places[a + 1];
          const e1z = places[b + 2] - places[a + 2];
          const e2x = places[c] - places[a];
          const e2y = places[c + 1] - places[a + 1];
          const e2z = places[c + 2] - places[a + 2];
          const nx = e1y * e2z - e1z * e2y;
          const ny = e1z * e2x - e1x * e2z;
          const nz = e1x * e2y - e1y * e2x;
          for (let k = 0; k < 3; k++) {
            const s = slot[triangles[t + k]] * 3;
            normals[s] += nx;
            normals[s + 1] += ny;
            normals[s + 2] += nz;
          }
        }
      }
      for (let s = 0; s < model.slots; s++) {
        const length = Math.hypot(normals[s * 3], normals[s * 3 + 1], normals[s * 3 + 2]);
        if (length > 0 && Number.isFinite(1 / length)) {
          normals[s * 3] /= length;
          normals[s * 3 + 1] /= length;
          normals[s * 3 + 2] /= length;
        } else {
          normals[s * 3] = 0;
          normals[s * 3 + 1] = 1;
          normals[s * 3 + 2] = 0;
        }
      }

      if (live.parts.some((part) => part.wrap)) {
        if (this.particleNormals.length < count * 3) this.particleNormals = new Float32Array(count * 3);
        particleNormals(model.faces, places.subarray(0, count * 3), this.particleNormals);
      }
      live.parts.forEach((part, index) => {
        if (part.wrap) {
          this.drawWrapped(model, part, part.wrap, places);
          return;
        }
        const map = model.parts[index];
        const vertices = map.particle.length;
        const world = part.shown.matrixWorld.elements;
        const local = this.toLocal.copy(part.shown.matrixWorld).invert().elements;
        const geometry = part.geometry;
        const out = geometry.getAttribute("position") as THREE.BufferAttribute;
        const array = out.array as Float32Array;
        let lx = Infinity;
        let ly = Infinity;
        let lz = Infinity;
        let hx = -Infinity;
        let hy = -Infinity;
        let hz = -Infinity;
        for (let v = 0; v < vertices; v++) {
          const particle = map.particle[v];
          if (particle === NONE) continue;
          const x = places[particle * 3];
          const y = places[particle * 3 + 1];
          const z = places[particle * 3 + 2];
          const px = local[0] * x + local[4] * y + local[8] * z + local[12];
          const py = local[1] * x + local[5] * y + local[9] * z + local[13];
          const pz = local[2] * x + local[6] * y + local[10] * z + local[14];
          array[v * 3] = px;
          array[v * 3 + 1] = py;
          array[v * 3 + 2] = pz;
          lx = Math.min(lx, px);
          ly = Math.min(ly, py);
          lz = Math.min(lz, pz);
          hx = Math.max(hx, px);
          hy = Math.max(hy, py);
          hz = Math.max(hz, pz);
        }
        out.needsUpdate = true;

        // A normal goes into the mesh's space by the transpose of what takes the mesh's
        // vertices out of it.
        if (this.localNormals.length < vertices * 3) this.localNormals = new Float32Array(vertices * 3);
        const localNormals = this.localNormals;
        const normalOut = geometry.getAttribute("normal") as THREE.BufferAttribute;
        const normalArray = normalOut.array as Float32Array;
        for (let v = 0; v < vertices; v++) {
          const slot = map.slot[v];
          if (slot === NONE) {
            localNormals[v * 3] = 0;
            localNormals[v * 3 + 1] = 0;
            localNormals[v * 3 + 2] = 1;
            continue;
          }
          const x = normals[slot * 3];
          const y = normals[slot * 3 + 1];
          const z = normals[slot * 3 + 2];
          let nx = world[0] * x + world[1] * y + world[2] * z;
          let ny = world[4] * x + world[5] * y + world[6] * z;
          let nz = world[8] * x + world[9] * y + world[10] * z;
          const length = Math.hypot(nx, ny, nz);
          if (length > 0 && Number.isFinite(1 / length)) {
            nx /= length;
            ny /= length;
            nz /= length;
          } else {
            nx = 0;
            ny = 0;
            nz = 1;
          }
          localNormals[v * 3] = normalArray[v * 3] = nx;
          localNormals[v * 3 + 1] = normalArray[v * 3 + 1] = ny;
          localNormals[v * 3 + 2] = normalArray[v * 3 + 2] = nz;
        }
        normalOut.needsUpdate = true;
        if (part.uvs && part.sides) this.writeTangents(map, part.uvs, part.sides, geometry, localNormals);
        if (lx <= hx) {
          const box = (geometry.boundingBox ??= new THREE.Box3());
          box.min.set(lx, ly, lz);
          box.max.set(hx, hy, hz);
          const sphere = (geometry.boundingSphere ??= new THREE.Sphere());
          box.getCenter(sphere.center);
          sphere.radius = box.min.distanceTo(box.max) / 2;
        }
      });
    }
    this.drawing?.update(this.list);
  }

  /** A mesh riding the simulated one: each vertex goes where its triangle is, with its normal and tangent. */
  private drawWrapped(model: ClothModel, part: LivePart, wrap: Wrap, places: Float32Array): void {
    const world = part.shown.matrixWorld.elements;
    const local = this.toLocal.copy(part.shown.matrixWorld).invert().elements;
    const geometry = part.geometry;
    const out = geometry.getAttribute("position") as THREE.BufferAttribute;
    const array = out.array as Float32Array;
    const normalOut = geometry.getAttribute("normal") as THREE.BufferAttribute;
    const normalArray = normalOut.array as Float32Array;
    const tangentOut = wrap.tangent ? (geometry.getAttribute("tangent") as THREE.BufferAttribute | undefined) : undefined;
    const tangentArray = tangentOut && tangentOut.itemSize === 4 ? (tangentOut.array as Float32Array) : null;
    const at = this.wrapped;
    const count = Math.min(wrap.count, out.count);
    let lx = Infinity;
    let ly = Infinity;
    let lz = Infinity;
    let hx = -Infinity;
    let hy = -Infinity;
    let hz = -Infinity;
    for (let v = 0; v < count; v++) {
      placeWrap(wrap, v, model.faces, places, this.particleNormals, at);
      const px = local[0] * at[0] + local[4] * at[1] + local[8] * at[2] + local[12];
      const py = local[1] * at[0] + local[5] * at[1] + local[9] * at[2] + local[13];
      const pz = local[2] * at[0] + local[6] * at[1] + local[10] * at[2] + local[14];
      array[v * 3] = px;
      array[v * 3 + 1] = py;
      array[v * 3 + 2] = pz;
      lx = Math.min(lx, px);
      ly = Math.min(ly, py);
      lz = Math.min(lz, pz);
      hx = Math.max(hx, px);
      hy = Math.max(hy, py);
      hz = Math.max(hz, pz);
      // A direction goes into the mesh's space by the transpose of what takes the mesh's
      // vertices out of it.
      for (let k = 3; k <= (tangentArray ? 6 : 3); k += 3) {
        let x = world[0] * at[k] + world[1] * at[k + 1] + world[2] * at[k + 2];
        let y = world[4] * at[k] + world[5] * at[k + 1] + world[6] * at[k + 2];
        let z = world[8] * at[k] + world[9] * at[k + 1] + world[10] * at[k + 2];
        const length = Math.hypot(x, y, z);
        if (length > 0 && Number.isFinite(1 / length)) {
          x /= length;
          y /= length;
          z /= length;
        } else {
          // A normal that came to nothing points along Z, a tangent along X.
          x = k === 3 ? 0 : 1;
          y = 0;
          z = k === 3 ? 1 : 0;
        }
        if (k === 3) {
          normalArray[v * 3] = x;
          normalArray[v * 3 + 1] = y;
          normalArray[v * 3 + 2] = z;
        } else if (tangentArray) {
          // (Its side, the fourth number, stays.)
          tangentArray[v * 4] = x;
          tangentArray[v * 4 + 1] = y;
          tangentArray[v * 4 + 2] = z;
        }
      }
    }
    out.needsUpdate = true;
    normalOut.needsUpdate = true;
    if (tangentOut && tangentArray) tangentOut.needsUpdate = true;
    if (lx <= hx) {
      const box = (geometry.boundingBox ??= new THREE.Box3());
      box.min.set(lx, ly, lz);
      box.max.set(hx, hy, hz);
      const sphere = (geometry.boundingSphere ??= new THREE.Sphere());
      box.getCenter(sphere.center);
      sphere.radius = box.min.distanceTo(box.max) / 2;
    }
  }

  /**
   * New tangents for a cloth mesh: along the texture's U direction over each triangle,
   * averaged at each vertex and squared up against its normal. Each keeps its side.
   */
  private writeTangents(map: ClothModel["parts"][number], uvs: Float32Array, sides: Float32Array, geometry: THREE.BufferGeometry, normals: Float32Array): void {
    const vertices = map.particle.length;
    if (this.tangents.length < vertices * 3) this.tangents = new Float32Array(vertices * 3);
    const sums = this.tangents.fill(0, 0, vertices * 3);
    const places = (geometry.getAttribute("position") as THREE.BufferAttribute).array as Float32Array;
    const triangles = map.triangles;
    for (let t = 0; t < triangles.length; t += 3) {
      const a = triangles[t];
      const b = triangles[t + 1];
      const c = triangles[t + 2];
      const u1 = uvs[b * 2] - uvs[a * 2];
      const v1 = uvs[b * 2 + 1] - uvs[a * 2 + 1];
      const u2 = uvs[c * 2] - uvs[a * 2];
      const v2 = uvs[c * 2 + 1] - uvs[a * 2 + 1];
      const det = u1 * v2 - u2 * v1;
      if (Math.abs(det) < 1.0e-12) continue;
      const tx = ((places[b * 3] - places[a * 3]) * v2 - (places[c * 3] - places[a * 3]) * v1) / det;
      const ty = ((places[b * 3 + 1] - places[a * 3 + 1]) * v2 - (places[c * 3 + 1] - places[a * 3 + 1]) * v1) / det;
      const tz = ((places[b * 3 + 2] - places[a * 3 + 2]) * v2 - (places[c * 3 + 2] - places[a * 3 + 2]) * v1) / det;
      for (const v of [a, b, c]) {
        sums[v * 3] += tx;
        sums[v * 3 + 1] += ty;
        sums[v * 3 + 2] += tz;
      }
    }
    const out = geometry.getAttribute("tangent") as THREE.BufferAttribute;
    const array = out.array as Float32Array;
    for (let v = 0; v < vertices; v++) {
      if (map.slot[v] === NONE) continue;
      const nx = normals[v * 3];
      const ny = normals[v * 3 + 1];
      const nz = normals[v * 3 + 2];
      const along = nx * sums[v * 3] + ny * sums[v * 3 + 1] + nz * sums[v * 3 + 2];
      let tx = sums[v * 3] - nx * along;
      let ty = sums[v * 3 + 1] - ny * along;
      let tz = sums[v * 3 + 2] - nz * along;
      const length = Math.hypot(tx, ty, tz);
      if (length > 0 && Number.isFinite(1 / length)) {
        tx /= length;
        ty /= length;
        tz /= length;
      } else {
        // Any direction square to the normal.
        const sign = nz >= 0 ? 1 : -1;
        const a = -1 / (sign + nz);
        tx = nx * ny * a;
        ty = sign + ny * ny * a;
        tz = -ny;
      }
      array[v * 4] = tx;
      array[v * 4 + 1] = ty;
      array[v * 4 + 2] = tz;
      array[v * 4 + 3] = sides[v];
    }
    out.needsUpdate = true;
  }
}

const managers = new WeakMap<Physics, Cloths>();
const owners = new WeakMap<THREE.Object3D, Cloth>();

/** The cloths of a game's physics (made when first asked for). */
export function clothsOf(physics: Physics): Cloths {
  let cloths = managers.get(physics);
  if (!cloths) {
    cloths = new Cloths(physics);
    managers.set(physics, cloths);
  }
  return cloths;
}

/** A mesh made cloth. Make one with `await Cloth.add(physics, object, { file })`. */
export class Cloth {
  /** What it's doing (the object's `ClothStatus` component). */
  readonly status: ClothStatus;
  /** Its simulation, while it runs. */
  live: Live | null = null;
  /** Its file, once read. */
  def: ClothDef | null = null;
  /** It can't run: `status.error` says why. */
  failed = false;
  removed = false;
  /** The file and mesh it was started for. */
  key: string;
  private readonly data: ClothComponent;

  private constructor(
    private readonly cloths: Cloths,
    /** The object the cloth was added to. */
    readonly object: THREE.Object3D,
    options: ClothOptions,
  ) {
    this.data = component<ClothComponent>(object, "Cloth", { file: options.file, mesh: options.mesh ?? "", sim: options.sim ?? "", enabled: options.enabled ?? true });
    this.status = component<ClothStatus>(object, "ClothStatus", noStatus());
    this.key = `${this.file}\n${this.mesh}\n${this.sim}`;
  }

  /**
   * Makes a mesh of `object`'s model cloth: `await Cloth.add(physics, hero, { file:
   * "cloth/cape.cloth.toml", mesh: "Cape" })`. Its file is read and it starts at once when its
   * model is in the scene (otherwise when it appears). What goes wrong is in `status.error`
   * (and in the console), as in Z3D's engine: this doesn't throw.
   */
  static async add(physics: Physics, object: THREE.Object3D, options: ClothOptions | string): Promise<Cloth> {
    const cloths = clothsOf(physics);
    owners.get(object)?.remove();
    const cloth = new Cloth(cloths, object, typeof options === "string" ? { file: options } : options);
    owners.set(object, cloth);
    cloths.list.push(cloth);
    if (import.meta.env.DEV) (await import("./agent")).install(cloths);
    await cloth.begin();
    return cloth;
  }

  /** The cloth on an object, if it has one. */
  static of(object: THREE.Object3D): Cloth | undefined {
    const cloth = owners.get(object);
    return cloth && !cloth.removed ? cloth : undefined;
  }

  /** Every cloth of a game's physics. */
  static all(physics: Physics): readonly Cloth[] {
    return clothsOf(physics).list;
  }

  /** Reads its file and starts it. */
  async begin(): Promise<void> {
    const key = this.key;
    if (this.file === "") {
      this.cloths.fail(this, "it names no cloth file");
      return;
    }
    const loaded = await this.cloths.load(this.file);
    // Removed, or given another file, meanwhile.
    if (this.removed || this.key !== key) return;
    if ("error" in loaded) {
      this.cloths.fail(this, loaded.error);
      return;
    }
    this.def = loaded.def;
    this.cloths.start(this);
  }

  /** The cloth file, in public/. Another one starts the cloth again on it. */
  get file(): string {
    return this.data.file;
  }

  set file(file: string) {
    this.data.file = file;
  }

  /** The mesh (or node) of the model that is the cloth. */
  get mesh(): string {
    return this.data.mesh;
  }

  set mesh(mesh: string) {
    this.data.mesh = mesh;
  }

  /** A coarser mesh (or node) of the model that is simulated in `mesh`'s place ("": `mesh` itself is). */
  get sim(): string {
    return this.data.sim ?? "";
  }

  set sim(sim: string) {
    this.data.sim = sim;
  }

  /** `false` holds the whole cloth on its animation (for a cutscene, or while it's packed away); `true` lets it go again. */
  get enabled(): boolean {
    return this.data.enabled !== false;
  }

  set enabled(on: boolean) {
    this.data.enabled = on;
  }

  /** The object in the scene that stands for `object` now (a skinned mesh that is itself the cloth is stood in for). */
  get anchor(): THREE.Object3D {
    return this.live?.parts.find((part) => part.original === this.object)?.shown ?? this.object;
  }

  /**
   * Puts the cloth back on its animation, at rest (after its wearer was moved somewhere else
   * by hand; jumps by teleport are caught by themselves).
   */
  reset(): void {
    if (this.live) this.live.reset = true;
  }

  /** Takes the cloth away: the model's own mesh comes back. */
  remove(): void {
    if (this.removed) return;
    this.cloths.retire(this);
    this.removed = true;
    const at = this.cloths.list.indexOf(this);
    if (at >= 0) this.cloths.list.splice(at, 1);
    if (owners.get(this.object) === this) owners.delete(this.object);
    if (this.object.userData.Cloth === this.data) delete this.object.userData.Cloth;
    if (this.object.userData.ClothStatus === this.status) delete this.object.userData.ClothStatus;
  }
}
