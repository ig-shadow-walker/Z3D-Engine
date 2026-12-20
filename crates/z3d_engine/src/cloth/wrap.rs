//! A detailed mesh riding a coarser simulated one (`Cloth::sim`).
//!
//! When a cloth starts, each vertex of the detailed mesh is tied to the nearest triangle of
//! the simulated mesh: its share of the triangle's three corners, and how far it is from
//! that point along the cloth's own directions there (along it, across it, out of it). Each
//! frame the vertex is put back the same way on the triangle as it is now. The "out of it"
//! direction is the corners' normals blended, not the flat triangle's, so the detailed mesh
//! bends smoothly over the simulated mesh's edges and keeps its own normals and tangents.

use bevy::math::{Mat3, Mat4, Vec3};

/// How a mesh's vertices ride a simulated mesh.
#[derive(Debug, Clone, Default)]
pub struct Wrap {
    /// The triangle of the simulated mesh each vertex is on.
    pub face: Vec<u32>,
    /// Its share of each of the triangle's corners (they add up to 1; one can be under 0
    /// for a vertex past the triangle's side).
    pub shares: Vec<[f32; 3]>,
    /// From that point to the vertex, along the cloth's directions there.
    pub offset: Vec<Vec3>,
    /// The vertex's normal, along those directions.
    pub normal: Vec<Vec3>,
    /// Its tangent (empty: the mesh has none).
    pub tangent: Vec<Vec3>,
}

/// Each particle's normal: those of the triangles at it, weighted by their size.
pub fn particle_normals(faces: &[[u32; 3]], places: &[Vec3], out: &mut Vec<Vec3>) {
    out.clear();
    out.resize(places.len(), Vec3::ZERO);
    for face in faces {
        let [a, b, c] = face.map(|v| places[v as usize]);
        let normal = (b - a).cross(c - a);
        for &v in face {
            out[v as usize] += normal;
        }
    }
    for normal in out.iter_mut() {
        *normal = normal.normalize_or_zero();
    }
}

/// A point of a triangle by its shares of the corners, and the cloth's directions there as
/// the columns of a matrix: along the cloth, across it, and out of it.
fn frame(corners: [Vec3; 3], normals: [Vec3; 3], shares: [f32; 3]) -> (Vec3, Mat3) {
    let [a, b, c] = corners;
    let point = a * shares[0] + b * shares[1] + c * shares[2];
    let flat = (b - a).cross(c - a).normalize_or_zero();
    let mut out = (normals[0] * shares[0] + normals[1] * shares[1] + normals[2] * shares[2]).normalize_or_zero();
    // Past the triangle's side the blend can point the wrong way.
    if out.dot(flat) <= 0.0 {
        out = if flat == Vec3::ZERO { Vec3::Y } else { flat };
    }
    let flatten = |v: Vec3| (v - out * v.dot(out)).normalize_or_zero();
    let mut along = flatten(b - a);
    if along == Vec3::ZERO {
        along = flatten(c - a);
    }
    if along == Vec3::ZERO {
        along = out.any_orthonormal_vector();
    }
    (point, Mat3::from_cols(along, out.cross(along), out))
}

/// The point of a triangle nearest `p`.
fn nearest_on(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// The shares of a triangle's corners at the point of its plane under `p`.
fn shares_of(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> [f32; 3] {
    let (v0, v1, v2) = (b - a, c - a, p - a);
    let (d00, d01, d11, d20, d21) = (v0.dot(v0), v0.dot(v1), v1.dot(v1), v2.dot(v0), v2.dot(v1));
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() < 1.0e-20 {
        return [1.0, 0.0, 0.0];
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    [1.0 - v - w, v, w]
}

impl Wrap {
    /// Ties a mesh's vertices to a simulated mesh at rest. `faces`, `rest` and `rest_normals`
    /// are the simulated mesh's (in its rest space); `into` takes the mesh's own vertices
    /// there.
    pub fn bind(faces: &[[u32; 3]], rest: &[Vec3], rest_normals: &[Vec3], positions: &[Vec3], normals: Option<&[Vec3]>, tangents: Option<&[[f32; 4]]>, into: Mat4) -> Wrap {
        // Each triangle's middle and how far its corners are from it: most triangles are too
        // far from a vertex to be its nearest, which this tells without measuring them.
        let around: Vec<(Vec3, f32)> = faces
            .iter()
            .map(|face| {
                let [a, b, c] = face.map(|v| rest[v as usize]);
                let middle = (a + b + c) / 3.0;
                (middle, middle.distance(a).max(middle.distance(b)).max(middle.distance(c)))
            })
            .collect();
        // Directions go over as places do, less the move.
        let turn = Mat3::from_mat4(into);
        let direction = |v: Vec3| (turn * v).normalize_or_zero();
        let mut wrap = Wrap::default();
        for (v, position) in positions.iter().enumerate() {
            let p = into.transform_point3(*position);
            let mut nearest = (f32::MAX, 0usize);
            for (f, face) in faces.iter().enumerate() {
                let (middle, radius) = around[f];
                let least = (p.distance(middle) - radius).max(0.0);
                if least * least >= nearest.0 {
                    continue;
                }
                let [a, b, c] = face.map(|i| rest[i as usize]);
                let distance = p.distance_squared(nearest_on(p, a, b, c));
                if distance < nearest.0 {
                    nearest = (distance, f);
                }
            }
            let face = faces.get(nearest.1).copied().unwrap_or([0; 3]);
            let corners = face.map(|i| rest.get(i as usize).copied().unwrap_or(Vec3::ZERO));
            let shares = shares_of(p, corners[0], corners[1], corners[2]);
            let (point, directions) = frame(corners, face.map(|i| rest_normals.get(i as usize).copied().unwrap_or(Vec3::ZERO)), shares);
            let back = directions.transpose();
            wrap.face.push(nearest.1 as u32);
            wrap.shares.push(shares);
            wrap.offset.push(back * (p - point));
            wrap.normal.push(back * normals.and_then(|n| n.get(v)).map_or(directions.z_axis, |n| direction(*n)));
            if let Some(tangents) = tangents {
                wrap.tangent.push(back * tangents.get(v).map_or(directions.x_axis, |t| direction(Vec3::new(t[0], t[1], t[2]))));
            }
        }
        wrap
    }

    /// Where a vertex is now, with its normal and its tangent (zero where the mesh has
    /// none): `places` and `normals` are the simulated particles'.
    pub fn place(&self, vertex: usize, faces: &[[u32; 3]], places: &[Vec3], normals: &[Vec3]) -> (Vec3, Vec3, Vec3) {
        let face = faces[self.face[vertex] as usize];
        let (point, directions) = frame(face.map(|i| places[i as usize]), face.map(|i| normals[i as usize]), self.shares[vertex]);
        (point + directions * self.offset[vertex], directions * self.normal[vertex], self.tangent.get(vertex).map_or(Vec3::ZERO, |t| directions * *t))
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::sheet;
    use super::*;
    use bevy::math::Quat;

    /// A coarse sheet's faces and places, and a fine one's vertices (a little off the
    /// coarse one's plane, and reaching a little past its sides).
    fn sheets() -> (Vec<[u32; 3]>, Vec<Vec3>, Vec<Vec3>) {
        let coarse = sheet(4, 6, 0.25);
        let fine = sheet(22, 32, 0.05);
        let faces = coarse.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        let vertices = fine.positions.iter().map(|p| *p + Vec3::new(-0.05, 0.04, 0.01 * (p.x * 9.0).sin())).collect();
        (faces, coarse.positions, vertices)
    }

    #[test]
    fn a_mesh_rides_a_coarser_one_where_it_was_and_as_it_moves() {
        let (faces, rest, vertices) = sheets();
        let mut normals = Vec::new();
        particle_normals(&faces, &rest, &mut normals);
        let wrap = Wrap::bind(&faces, &rest, &normals, &vertices, None, None, Mat4::IDENTITY);
        // At rest every vertex is where it was, to a hundredth of a millimetre.
        for (v, vertex) in vertices.iter().enumerate() {
            let (place, normal, _) = wrap.place(v, &faces, &rest, &normals);
            assert!(place.distance(*vertex) < 1.0e-5, "{v}: {place} for {vertex}");
            assert!((normal.length() - 1.0).abs() < 1.0e-4);
        }
        // The coarse mesh turned and moved as a whole: so is the fine one, normals and all.
        let (turn, by) = (Quat::from_euler(bevy::math::EulerRot::XYZ, 0.4, -1.1, 0.7), Vec3::new(3.0, -2.0, 5.0));
        let moved: Vec<Vec3> = rest.iter().map(|p| turn * *p + by).collect();
        particle_normals(&faces, &moved, &mut normals);
        for (v, vertex) in vertices.iter().enumerate() {
            let (place, normal, _) = wrap.place(v, &faces, &moved, &normals);
            assert!(place.distance(turn * *vertex + by) < 1.0e-4, "{v}");
            assert!(normal.distance(turn * Vec3::Z) < 1.0e-3, "{v}: {normal}");
        }
        // Rolled into a tube: each fine vertex stays as near the coarse mesh as it was (it
        // bends with it), and neighbours stay neighbours (no tears at the coarse mesh's edges).
        let rolled: Vec<Vec3> = rest.iter().map(|p| Vec3::new((p.x * 2.0).sin() * 0.5, p.y, (p.x * 2.0).cos() * 0.5)).collect();
        particle_normals(&faces, &rolled, &mut normals);
        let now: Vec<Vec3> = (0..vertices.len()).map(|v| wrap.place(v, &faces, &rolled, &normals).0).collect();
        for v in 1..vertices.len() {
            if (vertices[v] - vertices[v - 1]).length() < 0.06 {
                let gap = now[v].distance(now[v - 1]);
                assert!(gap > 0.03 && gap < 0.08, "{v}: neighbours 0.05 apart are {gap} apart");
            }
        }
        let radius = now.iter().map(|p| Vec3::new(p.x, 0.0, p.z).length()).fold((f32::MAX, f32::MIN), |r, d| (r.0.min(d), r.1.max(d)));
        assert!(radius.0 > 0.43 && radius.1 < 0.56, "the tube's radius goes from {} to {}", radius.0, radius.1);
    }

    #[test]
    fn it_takes_a_meshs_own_space_normals_and_tangents_along() {
        let (faces, rest, vertices) = sheets();
        let mut normals = Vec::new();
        particle_normals(&faces, &rest, &mut normals);
        // The fine mesh is kept at a tenth of the size, turned a quarter round its X.
        let into = Mat4::from_scale(Vec3::splat(10.0)) * Mat4::from_quat(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2));
        let back = into.inverse();
        let own: Vec<Vec3> = vertices.iter().map(|p| back.transform_point3(*p)).collect();
        // Its normals point along its own Z turned back (the coarse mesh's Z), its tangents
        // along its X.
        let own_normals = vec![Mat3::from_mat4(back).mul_vec3(Vec3::Z).normalize(); own.len()];
        let own_tangents = vec![[1.0, 0.0, 0.0, -1.0]; own.len()];
        let wrap = Wrap::bind(&faces, &rest, &normals, &own, Some(&own_normals), Some(&own_tangents), into);
        for (v, vertex) in vertices.iter().enumerate() {
            let (place, normal, tangent) = wrap.place(v, &faces, &rest, &normals);
            assert!(place.distance(*vertex) < 1.0e-4, "{v}: {place} for {vertex}");
            assert!(normal.distance(Vec3::Z) < 1.0e-4 && tangent.distance(Vec3::X) < 1.0e-4, "{v}: {normal} {tangent}");
        }
    }
}
