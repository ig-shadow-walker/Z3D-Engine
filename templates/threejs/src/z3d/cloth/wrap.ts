// z3d's runtime for three.js games: a detailed mesh riding a coarser simulated one (`Cloth.add`'s
// `sim`). Z3D's engine does the same in its cloth/wrap.rs.
//
// When a cloth starts, each vertex of the detailed mesh is tied to the nearest triangle of
// the simulated mesh: its share of the triangle's three corners, and how far it is from
// that point along the cloth's own directions there (along it, across it, out of it). Each
// frame the vertex is put back the same way on the triangle as it is now. The "out of it"
// direction is the corners' normals blended, not the flat triangle's, so the detailed mesh
// bends smoothly over the simulated mesh's edges and keeps its own normals and tangents.

/** How a mesh's vertices ride a simulated mesh. Three numbers a vertex in each list but `face`. */
export interface Wrap {
  /** The mesh's vertices. */
  count: number;
  /** The triangle of the simulated mesh each vertex is on. */
  face: Uint32Array;
  /** Its share of each of the triangle's corners (they add up to 1; one can be under 0 for a vertex past the triangle's side). */
  shares: Float32Array;
  /** From that point to the vertex, along the cloth's directions there. */
  offset: Float32Array;
  /** The vertex's normal, along those directions. */
  normal: Float32Array;
  /** Its tangent (null: the mesh has none). */
  tangent: Float32Array | null;
}

/** Each particle's normal: those of the triangles at it, weighted by their size. `faces`: three particles a triangle. */
export function particleNormals(faces: Uint32Array, places: Float32Array, out: Float32Array): void {
  const count = Math.min(places.length, out.length);
  out.fill(0, 0, count);
  for (let t = 0; t + 2 < faces.length; t += 3) {
    const a = faces[t] * 3;
    const b = faces[t + 1] * 3;
    const c = faces[t + 2] * 3;
    const e1x = places[b] - places[a];
    const e1y = places[b + 1] - places[a + 1];
    const e1z = places[b + 2] - places[a + 2];
    const e2x = places[c] - places[a];
    const e2y = places[c + 1] - places[a + 1];
    const e2z = places[c + 2] - places[a + 2];
    const nx = e1y * e2z - e1z * e2y;
    const ny = e1z * e2x - e1x * e2z;
    const nz = e1x * e2y - e1y * e2x;
    for (const v of [a, b, c]) {
      out[v] += nx;
      out[v + 1] += ny;
      out[v + 2] += nz;
    }
  }
  for (let i = 0; i + 2 < count; i += 3) {
    const length = Math.hypot(out[i], out[i + 1], out[i + 2]);
    const by = length > 0 && Number.isFinite(1 / length) ? 1 / length : 0;
    out[i] *= by;
    out[i + 1] *= by;
    out[i + 2] *= by;
  }
}

// What `frame` works out: the point (0..3), then the directions as a matrix's columns: along
// the cloth (3..6), across it (6..9) and out of it (9..12).
const F = new Float64Array(12);
// A triangle's corners and their normals, for `frame`.
const corners = new Float64Array(9);
const blend = new Float64Array(9);
const v3 = new Float64Array(3);

/** Makes (x, y, z) one long in `out` at `at`, or nothing where it has no length. Returns whether it has one. */
function unit(out: Float64Array, at: number, x: number, y: number, z: number): boolean {
  const length = Math.sqrt(x * x + y * y + z * z);
  if (length > 0 && Number.isFinite(1 / length)) {
    out[at] = x / length;
    out[at + 1] = y / length;
    out[at + 2] = z / length;
    return true;
  }
  out[at] = 0;
  out[at + 1] = 0;
  out[at + 2] = 0;
  return false;
}

/**
 * A point of a triangle by its shares of the corners, and the cloth's directions there, into
 * `F`. The triangle's corners are in `corners` and their normals in `blend`.
 */
function frame(s0: number, s1: number, s2: number): void {
  const ax = corners[0];
  const ay = corners[1];
  const az = corners[2];
  const abx = corners[3] - ax;
  const aby = corners[4] - ay;
  const abz = corners[5] - az;
  const acx = corners[6] - ax;
  const acy = corners[7] - ay;
  const acz = corners[8] - az;
  F[0] = ax * s0 + corners[3] * s1 + corners[6] * s2;
  F[1] = ay * s0 + corners[4] * s1 + corners[7] * s2;
  F[2] = az * s0 + corners[5] * s1 + corners[8] * s2;
  const flat = unit(v3, 0, aby * acz - abz * acy, abz * acx - abx * acz, abx * acy - aby * acx);
  const fx = v3[0];
  const fy = v3[1];
  const fz = v3[2];
  unit(F, 9, blend[0] * s0 + blend[3] * s1 + blend[6] * s2, blend[1] * s0 + blend[4] * s1 + blend[7] * s2, blend[2] * s0 + blend[5] * s1 + blend[8] * s2);
  // Past the triangle's side the blend can point the wrong way.
  if (F[9] * fx + F[10] * fy + F[11] * fz <= 0) {
    F[9] = flat ? fx : 0;
    F[10] = flat ? fy : 1;
    F[11] = flat ? fz : 0;
  }
  const ox = F[9];
  const oy = F[10];
  const oz = F[11];
  // Along the cloth: a side of the triangle, laid flat against "out".
  let d = abx * ox + aby * oy + abz * oz;
  let along = unit(F, 3, abx - ox * d, aby - oy * d, abz - oz * d);
  if (!along) {
    d = acx * ox + acy * oy + acz * oz;
    along = unit(F, 3, acx - ox * d, acy - oy * d, acz - oz * d);
  }
  if (!along) {
    // Any direction square to "out".
    const sign = oz < 0 || Object.is(oz, -0) ? -1 : 1;
    const a = -1 / (sign + oz);
    const b = ox * oy * a;
    F[3] = b;
    F[4] = sign + oy * oy * a;
    F[5] = -oy;
  }
  F[6] = oy * F[5] - oz * F[4];
  F[7] = oz * F[3] - ox * F[5];
  F[8] = ox * F[4] - oy * F[3];
}

/** The square of how far `p` is from the nearest point of a triangle. */
function nearestOn(px: number, py: number, pz: number, a: number, b: number, c: number, rest: Float32Array): number {
  const ax = rest[a];
  const ay = rest[a + 1];
  const az = rest[a + 2];
  const abx = rest[b] - ax;
  const aby = rest[b + 1] - ay;
  const abz = rest[b + 2] - az;
  const acx = rest[c] - ax;
  const acy = rest[c + 1] - ay;
  const acz = rest[c + 2] - az;
  const apx = px - ax;
  const apy = py - ay;
  const apz = pz - az;
  const far = (x: number, y: number, z: number): number => (px - x) * (px - x) + (py - y) * (py - y) + (pz - z) * (pz - z);
  const d1 = abx * apx + aby * apy + abz * apz;
  const d2 = acx * apx + acy * apy + acz * apz;
  if (d1 <= 0 && d2 <= 0) return far(ax, ay, az);
  const bpx = px - rest[b];
  const bpy = py - rest[b + 1];
  const bpz = pz - rest[b + 2];
  const d3 = abx * bpx + aby * bpy + abz * bpz;
  const d4 = acx * bpx + acy * bpy + acz * bpz;
  if (d3 >= 0 && d4 <= d3) return far(rest[b], rest[b + 1], rest[b + 2]);
  const vc = d1 * d4 - d3 * d2;
  if (vc <= 0 && d1 >= 0 && d3 <= 0) {
    const t = d1 / (d1 - d3);
    return far(ax + abx * t, ay + aby * t, az + abz * t);
  }
  const cpx = px - rest[c];
  const cpy = py - rest[c + 1];
  const cpz = pz - rest[c + 2];
  const d5 = abx * cpx + aby * cpy + abz * cpz;
  const d6 = acx * cpx + acy * cpy + acz * cpz;
  if (d6 >= 0 && d5 <= d6) return far(rest[c], rest[c + 1], rest[c + 2]);
  const vb = d5 * d2 - d1 * d6;
  if (vb <= 0 && d2 >= 0 && d6 <= 0) {
    const t = d2 / (d2 - d6);
    return far(ax + acx * t, ay + acy * t, az + acz * t);
  }
  const va = d3 * d6 - d5 * d4;
  if (va <= 0 && d4 - d3 >= 0 && d5 - d6 >= 0) {
    const t = (d4 - d3) / (d4 - d3 + (d5 - d6));
    return far(rest[b] + (rest[c] - rest[b]) * t, rest[b + 1] + (rest[c + 1] - rest[b + 1]) * t, rest[b + 2] + (rest[c + 2] - rest[b + 2]) * t);
  }
  const denom = 1 / (va + vb + vc);
  const v = vb * denom;
  const w = vc * denom;
  return far(ax + abx * v + acx * w, ay + aby * v + acy * w, az + abz * v + acz * w);
}

/** A triangle's corners (from `places`) and their normals, for `frame`. */
function take(faces: Uint32Array, face: number, places: Float32Array, normals: Float32Array): void {
  if (face * 3 + 2 >= faces.length) {
    // No such triangle (a simulated mesh with none): everything at nothing.
    corners.fill(0);
    blend.fill(0);
    return;
  }
  for (let k = 0; k < 3; k++) {
    const i = faces[face * 3 + k] * 3;
    corners[k * 3] = places[i];
    corners[k * 3 + 1] = places[i + 1];
    corners[k * 3 + 2] = places[i + 2];
    blend[k * 3] = normals[i];
    blend[k * 3 + 1] = normals[i + 1];
    blend[k * 3 + 2] = normals[i + 2];
  }
}

/**
 * Ties a mesh's vertices to a simulated mesh at rest. `faces`, `rest` and `restNormals` are
 * the simulated mesh's (in its rest space); `into` (a matrix's 16 numbers) takes the mesh's
 * own vertices there. `tangents`: four numbers a vertex.
 */
export function bindWrap(faces: Uint32Array, rest: Float32Array, restNormals: Float32Array, positions: Float32Array, normals: Float32Array | null, tangents: Float32Array | null, into: ArrayLike<number>): Wrap {
  const triangles = Math.floor(faces.length / 3);
  // Each triangle's middle and how far its corners are from it: most triangles are too far
  // from a vertex to be its nearest, which this tells without measuring them.
  const around = new Float64Array(triangles * 4);
  for (let f = 0; f < triangles; f++) {
    const a = faces[f * 3] * 3;
    const b = faces[f * 3 + 1] * 3;
    const c = faces[f * 3 + 2] * 3;
    const mx = (rest[a] + rest[b] + rest[c]) / 3;
    const my = (rest[a + 1] + rest[b + 1] + rest[c + 1]) / 3;
    const mz = (rest[a + 2] + rest[b + 2] + rest[c + 2]) / 3;
    around[f * 4] = mx;
    around[f * 4 + 1] = my;
    around[f * 4 + 2] = mz;
    around[f * 4 + 3] = Math.max(Math.hypot(mx - rest[a], my - rest[a + 1], mz - rest[a + 2]), Math.hypot(mx - rest[b], my - rest[b + 1], mz - rest[b + 2]), Math.hypot(mx - rest[c], my - rest[c + 1], mz - rest[c + 2]));
  }
  const count = Math.floor(positions.length / 3);
  const wrap: Wrap = { count, face: new Uint32Array(count), shares: new Float32Array(count * 3), offset: new Float32Array(count * 3), normal: new Float32Array(count * 3), tangent: tangents ? new Float32Array(count * 3) : null };
  const m = into;
  // Directions go over as places do, less the move. Then along the cloth's own directions.
  const direction = (x: number, y: number, z: number, out: Float32Array, at: number): void => {
    unit(v3, 0, m[0] * x + m[4] * y + m[8] * z, m[1] * x + m[5] * y + m[9] * z, m[2] * x + m[6] * y + m[10] * z);
    out[at] = F[3] * v3[0] + F[4] * v3[1] + F[5] * v3[2];
    out[at + 1] = F[6] * v3[0] + F[7] * v3[1] + F[8] * v3[2];
    out[at + 2] = F[9] * v3[0] + F[10] * v3[1] + F[11] * v3[2];
  };
  for (let v = 0; v < count; v++) {
    const x = positions[v * 3];
    const y = positions[v * 3 + 1];
    const z = positions[v * 3 + 2];
    const px = m[0] * x + m[4] * y + m[8] * z + m[12];
    const py = m[1] * x + m[5] * y + m[9] * z + m[13];
    const pz = m[2] * x + m[6] * y + m[10] * z + m[14];
    let nearest = Infinity;
    let on = 0;
    for (let f = 0; f < triangles; f++) {
      const least = Math.max(Math.hypot(px - around[f * 4], py - around[f * 4 + 1], pz - around[f * 4 + 2]) - around[f * 4 + 3], 0);
      if (least * least >= nearest) continue;
      const distance = nearestOn(px, py, pz, faces[f * 3] * 3, faces[f * 3 + 1] * 3, faces[f * 3 + 2] * 3, rest);
      if (distance < nearest) {
        nearest = distance;
        on = f;
      }
    }
    take(faces, on, rest, restNormals);
    // The shares of the triangle's corners at the point of its plane under the vertex.
    const v0x = corners[3] - corners[0];
    const v0y = corners[4] - corners[1];
    const v0z = corners[5] - corners[2];
    const v1x = corners[6] - corners[0];
    const v1y = corners[7] - corners[1];
    const v1z = corners[8] - corners[2];
    const v2x = px - corners[0];
    const v2y = py - corners[1];
    const v2z = pz - corners[2];
    const d00 = v0x * v0x + v0y * v0y + v0z * v0z;
    const d01 = v0x * v1x + v0y * v1y + v0z * v1z;
    const d11 = v1x * v1x + v1y * v1y + v1z * v1z;
    const d20 = v2x * v0x + v2y * v0y + v2z * v0z;
    const d21 = v2x * v1x + v2y * v1y + v2z * v1z;
    const denom = d00 * d11 - d01 * d01;
    let s1 = 0;
    let s2 = 0;
    if (Math.abs(denom) >= 1.0e-20) {
      s1 = (d11 * d20 - d01 * d21) / denom;
      s2 = (d00 * d21 - d01 * d20) / denom;
    }
    const s0 = 1 - s1 - s2;
    frame(s0, s1, s2);
    wrap.face[v] = on;
    wrap.shares[v * 3] = s0;
    wrap.shares[v * 3 + 1] = s1;
    wrap.shares[v * 3 + 2] = s2;
    const ox = px - F[0];
    const oy = py - F[1];
    const oz = pz - F[2];
    wrap.offset[v * 3] = F[3] * ox + F[4] * oy + F[5] * oz;
    wrap.offset[v * 3 + 1] = F[6] * ox + F[7] * oy + F[8] * oz;
    wrap.offset[v * 3 + 2] = F[9] * ox + F[10] * oy + F[11] * oz;
    if (normals && v * 3 + 2 < normals.length) direction(normals[v * 3], normals[v * 3 + 1], normals[v * 3 + 2], wrap.normal, v * 3);
    else {
      // The cloth's own "out" there.
      wrap.normal[v * 3] = 0;
      wrap.normal[v * 3 + 1] = 0;
      wrap.normal[v * 3 + 2] = 1;
    }
    if (tangents && wrap.tangent) {
      if (v * 4 + 2 < tangents.length) direction(tangents[v * 4], tangents[v * 4 + 1], tangents[v * 4 + 2], wrap.tangent, v * 3);
      else {
        wrap.tangent[v * 3] = 1;
        wrap.tangent[v * 3 + 1] = 0;
        wrap.tangent[v * 3 + 2] = 0;
      }
    }
  }
  return wrap;
}

/**
 * Where a vertex is now, with its normal and its tangent (zero where the mesh has none), into
 * `out` (nine numbers): `places` and `normals` are the simulated particles'.
 */
export function placeWrap(wrap: Wrap, vertex: number, faces: Uint32Array, places: Float32Array, normals: Float32Array, out: Float64Array): void {
  const s = vertex * 3;
  take(faces, wrap.face[vertex], places, normals);
  frame(wrap.shares[s], wrap.shares[s + 1], wrap.shares[s + 2]);
  // Each is kept along the cloth's directions: along it, across it, out of it.
  let x = wrap.offset[s];
  let y = wrap.offset[s + 1];
  let z = wrap.offset[s + 2];
  out[0] = F[0] + F[3] * x + F[6] * y + F[9] * z;
  out[1] = F[1] + F[4] * x + F[7] * y + F[10] * z;
  out[2] = F[2] + F[5] * x + F[8] * y + F[11] * z;
  x = wrap.normal[s];
  y = wrap.normal[s + 1];
  z = wrap.normal[s + 2];
  out[3] = F[3] * x + F[6] * y + F[9] * z;
  out[4] = F[4] * x + F[7] * y + F[10] * z;
  out[5] = F[5] * x + F[8] * y + F[11] * z;
  const tangent = wrap.tangent;
  if (tangent) {
    x = tangent[s];
    y = tangent[s + 1];
    z = tangent[s + 2];
    out[6] = F[3] * x + F[6] * y + F[9] * z;
    out[7] = F[4] * x + F[7] * y + F[10] * z;
    out[8] = F[5] * x + F[8] * y + F[11] * z;
  } else {
    out[6] = 0;
    out[7] = 0;
    out[8] = 0;
  }
}
