// z3d's runtime for three.js games: a cloth's model, worked out once from its mesh and its
// file: the particles (the mesh's vertices, welded where several share a place), the
// triangles between them, each particle's mass, the joints that move it, and which are held.
//
// Positions here are in the mesh's own space at rest, scaled to the size the mesh has in the
// world ("rest space"), so lengths are real metres whatever scale the model was made at.
// Nothing here touches the physics engine: every solver starts from this model. Particles
// are numbered as Z3D's engine numbers them, and numbers that decide something (which
// vertices weld, which are held) are rounded as it rounds them (32-bit floats).

import * as THREE from "three/webgpu";
import { channelIndex, edgeAxis, type ClothDef } from "./def";

/** Vertices closer than this (in metres) are one particle. */
const WELD = Math.fround(1.0e-4);
/** No particle, no slot: a vertex no triangle uses. */
export const NONE = 0xffffffff;

const f = Math.fround;

/** One mesh of the cloth (a glTF mesh has one for each of its materials). */
export interface PartInput {
  /** In the mesh's own space: x, y, z after each other. */
  positions: Float32Array;
  normals: Float32Array | null;
  /** Red, green, blue, alpha after each other. */
  colors: Float32Array | null;
  /** Each vertex's four joints (as the mesh numbers them) and weights. */
  skin: { joints: Uint16Array; weights: Float32Array } | null;
  /** The cloth's joint for each of the mesh's. */
  jointMap: number[];
  indices: Uint32Array;
}

/** How one mesh's vertices map onto the cloth. */
export interface PartMap {
  /** Each vertex's particle (`NONE` for a vertex no triangle uses). */
  particle: Uint32Array;
  /**
   * Each vertex's normal slot: vertices of one particle that faced the same way at rest
   * share one, so seams shade smoothly and the two faces of a doubled sheet stay apart.
   */
  slot: Uint32Array;
  /** The mesh's triangles, three vertices each. */
  triangles: Uint32Array;
}

export interface ClothModel {
  /** How many particles. */
  count: number;
  /** What takes the mesh's space to rest space. */
  scale: THREE.Vector3;
  /** Each particle at rest: x, y, z after each other. */
  rest: Float32Array;
  /** 1 / mass; 0 for held particles. */
  invMass: Float32Array;
  /** Three particles each. */
  faces: Uint32Array;
  /** Four joints and four weights a particle; unused entries have weight 0, at the end. */
  skinJoints: Uint32Array;
  skinWeights: Float32Array;
  /** How far each may go from where its joints put it: 0 held, negative anywhere. */
  maxDistance: Float32Array;
  /** How far behind its skinned place each may go (negative: anywhere); empty for no backstop. */
  backStop: Float32Array;
  /** How fast each is drawn back to its skinned place, per second (0: not at all); empty for no drive. */
  drive: Float32Array;
  /** Pieces of the mesh that nothing held, held whole (`[pin] loose`). */
  loose: number;
  /**
   * Metres each may be inside its collision shapes: as deep as it was when the cloth started
   * (a garment modelled tight to the body sits inside shapes that only roughly follow it,
   * and isn't pushed out through what is worn over it). Empty: none. Filled when the cloth
   * starts (./index), not here.
   */
  slack: Float32Array;
  /**
   * 0 at held particles, rising to 1 a little way into the free cloth: how much of the
   * simulation (against the animation) shows there.
   */
  free: Float32Array;
  pinned: number;
  /** Each pair of particles a triangle joins, once, with its length at rest. */
  edges: Uint32Array;
  edgeRest: Float32Array;
  parts: PartMap[];
  slots: number;
  /** Square metres. */
  area: number;
  /** Kilograms. */
  mass: number;
  meanEdge: number;
  /** The box around the particles at rest. */
  min: THREE.Vector3;
  max: THREE.Vector3;
}

// Rounds halves away from zero, as Rust's `round` does.
function round(value: number): number {
  return Math.sign(value) * Math.round(Math.abs(value));
}

// A vertex's joints and weights as the cloth numbers them: no empty entries first, weights
// adding up to 1.
function skinOf(joints: Uint16Array, weights: Float32Array, vertex: number, jointMap: number[], outJoints: number[], outWeights: number[]): void {
  const pairs: [number, number][] = [];
  for (let k = 0; k < 4; k++) {
    const weight = weights[vertex * 4 + k];
    const joint = jointMap[joints[vertex * 4 + k]];
    if (weight > 0 && joint !== undefined) pairs.push([joint, weight]);
  }
  pairs.sort((a, b) => b[1] - a[1]);
  let total = 0;
  for (const pair of pairs) total = f(total + pair[1]);
  if (total <= 0) {
    outJoints.push(0, 0, 0, 0);
    outWeights.push(1, 0, 0, 0);
    return;
  }
  for (let k = 0; k < 4; k++) {
    outJoints.push(pairs[k]?.[0] ?? 0);
    outWeights.push(pairs[k] ? f(pairs[k][1] / total) : 0);
  }
}

function smooth(t: number): number {
  return t * t * (3 - 2 * t);
}

// Each particle's distance along the cloth's edges from the nearest `held` one (infinite
// where no path leads to one).
function distanceAlong(count: number, edges: Uint32Array, lengths: Float32Array, held: Uint8Array): Float64Array {
  // Each particle's neighbours, packed: `first[i]` to `first[i + 1]` in `to` and `far`.
  const first = new Uint32Array(count + 1);
  for (let e = 0; e < edges.length; e++) first[edges[e] + 1]++;
  for (let i = 0; i < count; i++) first[i + 1] += first[i];
  const fill = first.slice(0, count);
  const to = new Uint32Array(edges.length);
  const far = new Float32Array(edges.length);
  for (let e = 0; e < edges.length; e += 2) {
    const a = edges[e];
    const b = edges[e + 1];
    to[fill[a]] = b;
    far[fill[a]++] = lengths[e / 2];
    to[fill[b]] = a;
    far[fill[b]++] = lengths[e / 2];
  }
  const distance = new Float64Array(count).fill(Infinity);
  // A heap of [distance, particle], the nearest first.
  const heap: [number, number][] = [];
  const push = (d: number, i: number) => {
    heap.push([d, i]);
    let at = heap.length - 1;
    while (at > 0) {
      const parent = (at - 1) >> 1;
      if (heap[parent][0] <= heap[at][0]) break;
      [heap[parent], heap[at]] = [heap[at], heap[parent]];
      at = parent;
    }
  };
  const pop = (): [number, number] => {
    const top = heap[0];
    const last = heap.pop()!;
    if (heap.length > 0) {
      heap[0] = last;
      let at = 0;
      for (;;) {
        const left = at * 2 + 1;
        const right = left + 1;
        let least = at;
        if (left < heap.length && heap[left][0] < heap[least][0]) least = left;
        if (right < heap.length && heap[right][0] < heap[least][0]) least = right;
        if (least === at) break;
        [heap[least], heap[at]] = [heap[at], heap[least]];
        at = least;
      }
    }
    return top;
  };
  for (let i = 0; i < count; i++) {
    if (held[i]) {
      distance[i] = 0;
      push(0, i);
    }
  }
  while (heap.length > 0) {
    const [d, i] = pop();
    if (d > distance[i]) continue;
    for (let n = first[i]; n < first[i + 1]; n++) {
      const through = f(d + far[n]);
      if (through < distance[to[n]]) {
        distance[to[n]] = through;
        push(through, to[n]);
      }
    }
  }
  return distance;
}

/**
 * Builds the model. `jointNames` are the cloth's joints' names (for `[pin] bones`). Throws
 * what's wrong with the mesh or the file, as a sentence about "its mesh".
 */
export function buildModel(parts: readonly PartInput[], scale: THREE.Vector3, def: ClothDef, jointNames: readonly string[]): ClothModel {
  const skinned = parts.some((p) => p.skin !== null);
  const scales = [scale.x, scale.y, scale.z];

  // Particles: vertices that triangles use, welded by place.
  const byPlace = new Map<string, number>();
  const rest: number[] = [];
  const skinJoints: number[] = [];
  const skinWeights: number[] = [];
  const colors: (number[] | null)[] = [];
  // Each particle's normal slots: the way each faced (x, y, z) and its number.
  const firstNormal: number[][] = [];
  const faceSet = new Set<string>();
  const faces: number[] = [];
  const maps: PartMap[] = [];
  let slots = 0;
  for (const part of parts) {
    const vertices = part.positions.length / 3;
    if (part.indices.length % 3 !== 0) throw new Error("its mesh isn't a list of triangles");
    for (const index of part.indices) {
      if (index >= vertices) throw new Error(`its mesh's index ${index} is past its ${vertices} vertices`);
    }
    const map: PartMap = { particle: new Uint32Array(vertices).fill(NONE), slot: new Uint32Array(vertices).fill(NONE), triangles: part.indices.slice() };
    // Particles are numbered in the order of the mesh's vertices (every solver, on every
    // engine, then numbers them the same way).
    const used = new Uint8Array(vertices);
    for (const index of part.indices) used[index] = 1;
    for (let v = 0; v < vertices; v++) {
      if (!used[v]) continue;
      const x = f(part.positions[v * 3] * scales[0]);
      const y = f(part.positions[v * 3 + 1] * scales[1]);
      const z = f(part.positions[v * 3 + 2] * scales[2]);
      const key = `${round(f(x / WELD))},${round(f(y / WELD))},${round(f(z / WELD))}`;
      let particle = byPlace.get(key);
      if (particle === undefined) {
        particle = rest.length / 3;
        byPlace.set(key, particle);
        rest.push(x, y, z);
        if (part.skin) skinOf(part.skin.joints, part.skin.weights, v, part.jointMap, skinJoints, skinWeights);
        else {
          skinJoints.push(0, 0, 0, 0);
          skinWeights.push(1, 0, 0, 0);
        }
        colors.push(part.colors ? [part.colors[v * 4], part.colors[v * 4 + 1], part.colors[v * 4 + 2], part.colors[v * 4 + 3]] : null);
        firstNormal.push([]);
      }
      map.particle[v] = particle;
      // Its normal slot: one that faced much the same way at rest, or a new one.
      let nx = 0;
      let ny = 0;
      let nz = 0;
      if (part.normals) {
        nx = part.normals[v * 3];
        ny = part.normals[v * 3 + 1];
        nz = part.normals[v * 3 + 2];
        const length = Math.sqrt(nx * nx + ny * ny + nz * nz);
        if (length > 0 && Number.isFinite(1 / length)) {
          nx /= length;
          ny /= length;
          nz /= length;
        } else {
          nx = ny = nz = 0;
        }
      }
      const none = nx === 0 && ny === 0 && nz === 0;
      const groups = firstNormal[particle];
      let slot = NONE;
      for (let g = 0; g < groups.length; g += 4) {
        if (none || f(groups[g] * nx + groups[g + 1] * ny + groups[g + 2] * nz) > 0.5) {
          slot = groups[g + 3];
          break;
        }
      }
      if (slot === NONE) {
        slot = slots++;
        groups.push(nx, ny, nz, slot);
      }
      map.slot[v] = slot;
    }
    for (let t = 0; t < part.indices.length; t += 3) {
      const a = map.particle[part.indices[t]];
      const b = map.particle[part.indices[t + 1]];
      const c = map.particle[part.indices[t + 2]];
      if (a === b || b === c || a === c) continue;
      // The same triangle twice (the back face of a doubled sheet) is one face.
      const sorted = [a, b, c].sort((p, q) => p - q).join(",");
      if (!faceSet.has(sorted)) {
        faceSet.add(sorted);
        faces.push(a, b, c);
      }
    }
    maps.push(map);
  }
  const count = rest.length / 3;
  if (faces.length === 0) throw new Error("its mesh has no triangles");
  if (count > 65_000) throw new Error(`its mesh has ${count} vertices to simulate: cloth takes up to 65,000 (a few thousand is plenty for a cape)`);

  const model: ClothModel = {
    count,
    scale: scale.clone(),
    rest: Float32Array.from(rest),
    invMass: new Float32Array(count),
    faces: Uint32Array.from(faces),
    skinJoints: Uint32Array.from(skinJoints),
    skinWeights: Float32Array.from(skinWeights),
    maxDistance: new Float32Array(count),
    backStop: new Float32Array(0),
    drive: new Float32Array(0),
    loose: 0,
    slack: new Float32Array(0),
    free: new Float32Array(count),
    pinned: 0,
    edges: new Uint32Array(0),
    edgeRest: new Float32Array(0),
    parts: maps,
    slots,
    area: 0,
    mass: 0,
    meanEdge: 0,
    min: new THREE.Vector3(Infinity, Infinity, Infinity),
    max: new THREE.Vector3(-Infinity, -Infinity, -Infinity),
  };
  const at = model.rest;

  // Mass: each triangle's weight, a third to each corner.
  const area = new Float32Array(count);
  const edgeSet = new Set<number>();
  const edges: number[] = [];
  const edgeRest: number[] = [];
  let whole = 0;
  for (let t = 0; t < faces.length; t += 3) {
    const a = faces[t] * 3;
    const b = faces[t + 1] * 3;
    const c = faces[t + 2] * 3;
    const e1x = at[b] - at[a];
    const e1y = at[b + 1] - at[a + 1];
    const e1z = at[b + 2] - at[a + 2];
    const e2x = at[c] - at[a];
    const e2y = at[c + 1] - at[a + 1];
    const e2z = at[c + 2] - at[a + 2];
    const faceArea = f(Math.hypot(e1y * e2z - e1z * e2y, e1z * e2x - e1x * e2z, e1x * e2y - e1y * e2x) * 0.5);
    whole = f(whole + faceArea);
    for (let k = 0; k < 3; k++) area[faces[t + k]] += f(faceArea / 3);
    for (let k = 0; k < 3; k++) {
      const i = faces[t + k];
      const j = faces[t + ((k + 1) % 3)];
      const low = Math.min(i, j);
      const high = Math.max(i, j);
      const key = low * 65536 + high;
      if (edgeSet.has(key)) continue;
      edgeSet.add(key);
      edges.push(low, high);
      edgeRest.push(Math.hypot(at[low * 3] - at[high * 3], at[low * 3 + 1] - at[high * 3 + 1], at[low * 3 + 2] - at[high * 3 + 2]));
    }
  }
  model.area = whole;
  if (model.area <= 1.0e-8) throw new Error("its mesh has no area (every triangle is flat to a line)");
  model.edges = Uint32Array.from(edges);
  model.edgeRest = Float32Array.from(edgeRest);
  model.mass = model.area * def.weight;
  let sum = 0;
  for (const length of model.edgeRest) sum += length;
  model.meanEdge = f(sum / model.edgeRest.length);
  for (let i = 0; i < count; i++) {
    model.min.set(Math.min(model.min.x, at[i * 3]), Math.min(model.min.y, at[i * 3 + 1]), Math.min(model.min.z, at[i * 3 + 2]));
    model.max.set(Math.max(model.max.x, at[i * 3]), Math.max(model.max.y, at[i * 3 + 1]), Math.max(model.max.z, at[i * 3 + 2]));
  }

  // Held particles.
  const held = new Uint8Array(count);
  const pin = def.pin;
  if (pin.bones.length > 0) {
    if (!skinned) throw new Error("[pin] bones: its mesh has no skeleton; hold it by an `edge` or a `color`");
    const pinJoints = new Uint8Array(jointNames.length);
    for (const bone of pin.bones) {
      let found = jointNames.indexOf(bone);
      if (found < 0) found = jointNames.findIndex((n) => n.toLowerCase() === bone.toLowerCase());
      if (found < 0) throw new Error(`[pin] bones: its mesh isn't moved by a bone named ${JSON.stringify(bone)}. The bones that move it: ${[...jointNames].sort().join(", ")}`);
      pinJoints[found] = 1;
    }
    const least = f(pin.bone_weight);
    for (let i = 0; i < count; i++) {
      let share = 0;
      for (let k = 0; k < 4; k++) {
        if (pinJoints[model.skinJoints[i * 4 + k]]) share = f(share + model.skinWeights[i * 4 + k]);
      }
      if (share >= least) held[i] = 1;
    }
  }
  if (pin.edge !== null) {
    const [axis, high] = edgeAxis(pin.edge);
    const lowEnd = model.min.getComponent(axis);
    const highEnd = model.max.getComponent(axis);
    const size = f(highEnd - lowEnd);
    if (size <= WELD) throw new Error(`[pin] edge: its mesh is flat along that side's axis (${["X", "Y", "Z"][axis]})`);
    // At least the outermost row is held, however small the amount.
    const band = Math.max(f(size * f(pin.amount)), f(WELD * 2));
    const from = f(highEnd - band);
    const upTo = f(lowEnd + band);
    for (let i = 0; i < count; i++) {
      const place = at[i * 3 + axis];
      if (high ? place >= from : place <= upTo) held[i] = 1;
    }
  }
  if (pin.color !== null) {
    if (colors.every((c) => c === null)) throw new Error("[pin] color: its mesh has no vertex colours");
    const channel = channelIndex(pin.color);
    const painted = f(0.02);
    for (let i = 0; i < count; i++) {
      const color = colors[i];
      if (color && f(color[channel]) < painted) held[i] = 1;
    }
  }
  // A piece of the mesh (a pouch, a buckle) that nothing holds would fall off the body: it
  // goes with the body whole, as it is modelled.
  if (pin.loose && held.includes(1)) {
    const root = new Uint32Array(count);
    for (let i = 0; i < count; i++) root[i] = i;
    const find = (i: number): number => {
      while (root[i] !== i) {
        root[i] = root[root[i]];
        i = root[i];
      }
      return i;
    };
    for (let e = 0; e < model.edges.length; e += 2) {
      const ra = find(model.edges[e]);
      const rb = find(model.edges[e + 1]);
      if (ra !== rb) root[ra] = rb;
    }
    const piece = new Uint32Array(count);
    for (let i = 0; i < count; i++) piece[i] = find(i);
    const pieceHeld = new Uint8Array(count);
    for (let i = 0; i < count; i++) pieceHeld[piece[i]] |= held[i];
    const loose = new Set<number>();
    for (let i = 0; i < count; i++) {
      if (!pieceHeld[piece[i]]) {
        held[i] = 1;
        loose.add(piece[i]);
      }
    }
    model.loose = loose.size;
  }
  for (let i = 0; i < count; i++) model.pinned += held[i];
  if (model.pinned === count) throw new Error("[pin] holds every vertex of its mesh, so nothing would move: hold fewer bones, or a smaller `amount`");

  // How far along the cloth each particle is from a held one.
  const fromHeld = distanceAlong(count, model.edges, model.edgeRest, held);
  const blend = Math.max(pin.falloff, model.meanEdge * 3);
  const backstop = def.collide.backstop > 0;
  if (backstop) model.backStop = new Float32Array(count);
  for (let i = 0; i < count; i++) {
    model.free[i] = smooth(Math.min(fromHeld[i] / blend, 1));
    model.invMass[i] = held[i] ? 0 : 1 / Math.max(area[i] * def.weight, 1.0e-6);
    if (held[i]) {
      model.maxDistance[i] = 0;
    } else if (pin.reach <= 0) {
      model.maxDistance[i] = -1;
    } else {
      const along = pin.falloff > 0 ? Math.min(fromHeld[i] / pin.falloff, 1) : 1;
      const color = pin.color !== null ? colors[i] : null;
      const painted = color ? Math.min(Math.max(color[channelIndex(pin.color!)], 0), 1) : 1;
      model.maxDistance[i] = Math.max(pin.reach * along * painted, 1.0e-3);
    }
    if (backstop) model.backStop[i] = held[i] ? -1 : def.collide.backstop;
  }
  // Painted cloth is drawn back to the body the less free it was painted: not at all at 1,
  // firmly near 0 (as Zetta 3D's cloth and Unreal's animation drive do).
  if (pin.drive > 0 && pin.color !== null) {
    const channel = channelIndex(pin.color);
    model.drive = new Float32Array(count);
    for (let i = 0; i < count; i++) {
      const freedom = colors[i] ? colors[i]![channel] : 1;
      model.drive[i] = held[i] || freedom >= 1 ? 0 : (pin.drive * (1 - freedom)) / Math.max(freedom, 0.02);
    }
  }
  return model;
}

/**
 * How much longer than at rest the cloth's edges are now: the most stretched edge and the
 * average, as shares (0.05 = 5% longer). `positions`: x, y, z after each other.
 */
export function stretch(model: ClothModel, positions: Float32Array): [number, number] {
  let most = 0;
  let sum = 0;
  const pairs = model.edges.length / 2;
  for (let e = 0; e < pairs; e++) {
    const a = model.edges[e * 2] * 3;
    const b = model.edges[e * 2 + 1] * 3;
    const rest = model.edgeRest[e];
    const now = Math.hypot(positions[a] - positions[b], positions[a + 1] - positions[b + 1], positions[a + 2] - positions[b + 2]);
    const share = rest > 0 ? now / rest - 1 : 0;
    most = Math.max(most, share);
    sum += Math.max(share, 0);
  }
  return [most, sum / Math.max(pairs, 1)];
}

/**
 * Where a particle's joints put it, into `out`. `matrices`: each joint's matrix from rest
 * space to the world (16 numbers each, column by column).
 */
export function skinnedPlace(model: ClothModel, matrices: Float64Array, particle: number, out: THREE.Vector3): THREE.Vector3 {
  const x = model.rest[particle * 3];
  const y = model.rest[particle * 3 + 1];
  const z = model.rest[particle * 3 + 2];
  let px = 0;
  let py = 0;
  let pz = 0;
  for (let k = 0; k < 4; k++) {
    const weight = model.skinWeights[particle * 4 + k];
    if (weight <= 0) break;
    const m = model.skinJoints[particle * 4 + k] * 16;
    px += (matrices[m] * x + matrices[m + 4] * y + matrices[m + 8] * z + matrices[m + 12]) * weight;
    py += (matrices[m + 1] * x + matrices[m + 5] * y + matrices[m + 9] * z + matrices[m + 13]) * weight;
    pz += (matrices[m + 2] * x + matrices[m + 6] * y + matrices[m + 10] * z + matrices[m + 14]) * weight;
  }
  return out.set(px, py, pz);
}
