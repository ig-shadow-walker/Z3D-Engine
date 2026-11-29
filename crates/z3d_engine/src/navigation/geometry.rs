//! What a navmesh is baked from: colliders and meshes turned into triangles in Recast's space.
//! 3D shapes give their surfaces; 2D shapes stand up as tall walls on the ground plane.

use bevy::mesh::{Mesh, VertexAttributeValues};
use bevy::prelude::*;
use z3d_physics::Collider;

/// Triangles in Recast's space.
#[derive(Debug, Clone, Default)]
pub struct Triangles {
    pub verts: Vec<Vec3>,
    pub tris: Vec<[u32; 3]>,
}

impl Triangles {
    pub fn aabb(&self) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        for v in &self.verts {
            min = min.min(*v);
            max = max.max(*v);
        }
        (min, max)
    }

    fn push(&mut self, verts: &[Vec3], tris: &[[u32; 3]]) {
        let base = self.verts.len() as u32;
        self.verts.extend_from_slice(verts);
        self.tris.extend(tris.iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
    }
}

/// How tall 2D walls stand: above anything the mesh is built for.
pub const WALL_2D: f32 = 50.0;

/// A collider's triangles in the world (3D), or as walls on the ground (2D, in Recast's XZ).
pub fn collider(shape: &Collider, transform: &GlobalTransform, mesh: Option<&Mesh>, two_d: bool) -> Option<Triangles> {
    let affine = transform.affine();
    let mut local = Triangles::default();
    if two_d || shape.is_2d() {
        let outline: Vec<Vec2> = match shape {
            Collider::Circle { radius } => circle(*radius, 16),
            Collider::Rectangle { half_size } => vec![Vec2::new(-half_size.x, -half_size.y), Vec2::new(half_size.x, -half_size.y), Vec2::new(half_size.x, half_size.y), Vec2::new(-half_size.x, half_size.y)],
            Collider::Capsule2d { radius, half_length } => {
                let mut pts: Vec<Vec2> = circle(*radius, 16);
                for p in &mut pts {
                    p.y += if p.y >= 0.0 { *half_length } else { -half_length };
                }
                pts
            }
            Collider::ConvexPolygon { points } => points.clone(),
            Collider::Polyline { points } => {
                // Each segment a thin wall.
                let mut out = Triangles::default();
                for w in points.windows(2) {
                    let (a, b) = (affine.transform_point3(w[0].extend(0.0)), affine.transform_point3(w[1].extend(0.0)));
                    let side = (b - a).truncate().perp().normalize_or_zero() * 0.05;
                    let quad = [a.truncate() - side, b.truncate() - side, b.truncate() + side, a.truncate() + side];
                    prism(&mut out, &quad);
                }
                return Some(out);
            }
            // A 3D shape in a 2D game: its footprint's box.
            _ => {
                let (min, max) = shape_aabb(shape)?;
                vec![Vec2::new(min.x, min.y), Vec2::new(max.x, min.y), Vec2::new(max.x, max.y), Vec2::new(min.x, max.y)]
            }
        };
        let world: Vec<Vec2> = outline.iter().map(|p| affine.transform_point3(p.extend(0.0)).truncate()).collect();
        let mut out = Triangles::default();
        prism(&mut out, &world);
        return Some(out);
    }
    match shape {
        Collider::Cuboid { half_size } => cuboid(&mut local, -*half_size, *half_size),
        Collider::Sphere { radius } => sphere(&mut local, *radius, 0.0),
        Collider::Capsule { radius, half_length } => sphere(&mut local, *radius, *half_length),
        Collider::Cylinder { radius, half_height } => cylinder(&mut local, *radius, *radius, -*half_height, *half_height),
        Collider::Cone { radius, height } => cylinder(&mut local, *radius, 0.0, -height / 2.0, height / 2.0),
        Collider::ConvexHull { points } => {
            let (min, max) = points.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
            cuboid(&mut local, min, max);
        }
        Collider::TriMesh { vertices, indices } => local.push(vertices, indices),
        Collider::ConvexHullFromMesh | Collider::TriMeshFromMesh => local = mesh_triangles(mesh?)?,
        Collider::Heightfield { columns, rows, .. } => {
            // Every sample, row after row, so the triangles' sample indices are vertex indices.
            let verts: Vec<Vec3> = (0..*rows).flat_map(|r| (0..*columns).map(move |c| (c, r))).filter_map(|(c, r)| shape.heightfield_point(c, r)).collect();
            local.push(&verts, &shape.heightfield_triangles());
        }
        _ => return None,
    }
    Some(Triangles { verts: local.verts.iter().map(|v| affine.transform_point3(*v)).collect(), tris: local.tris })
}

/// A mesh's triangles in the world.
pub fn mesh(mesh: &Mesh, transform: &GlobalTransform) -> Option<Triangles> {
    let local = mesh_triangles(mesh)?;
    let affine = transform.affine();
    Some(Triangles { verts: local.verts.iter().map(|v| affine.transform_point3(*v)).collect(), tris: local.tris })
}

fn mesh_triangles(mesh: &Mesh) -> Option<Triangles> {
    let VertexAttributeValues::Float32x3(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else { return None };
    let verts: Vec<Vec3> = positions.iter().map(|p| Vec3::from(*p)).collect();
    let indices: Vec<u32> = match mesh.indices() {
        Some(i) => i.iter().map(|i| i as u32).collect(),
        None => (0..verts.len() as u32).collect(),
    };
    let tris = indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    Some(Triangles { verts, tris })
}

/// A shape's box, in its own space.
pub fn shape_aabb(shape: &Collider) -> Option<(Vec3, Vec3)> {
    Some(match shape {
        Collider::Cuboid { half_size } => (-*half_size, *half_size),
        Collider::Sphere { radius } => (Vec3::splat(-radius), Vec3::splat(*radius)),
        Collider::Capsule { radius, half_length } => (Vec3::new(-radius, -radius - half_length, -radius), Vec3::new(*radius, radius + half_length, *radius)),
        Collider::Cylinder { radius, half_height } => (Vec3::new(-radius, -half_height, -radius), Vec3::new(*radius, *half_height, *radius)),
        Collider::Cone { radius, height } => (Vec3::new(-radius, -height / 2.0, -radius), Vec3::new(*radius, height / 2.0, *radius)),
        Collider::ConvexHull { points } => points.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(*p), b.max(*p))),
        Collider::TriMesh { vertices, .. } => vertices.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(*p), b.max(*p))),
        Collider::Heightfield { columns, rows, .. } => {
            let (first, last) = (shape.heightfield_point(0, 0)?, shape.heightfield_point(columns - 1, rows - 1)?);
            let (low, high) = (0..*rows)
                .flat_map(|r| (0..*columns).map(move |c| (c, r)))
                .filter_map(|(c, r)| shape.heightfield_point(c, r))
                .fold((f32::MAX, f32::MIN), |(low, high), p| (low.min(p.y), high.max(p.y)));
            (Vec3::new(first.x, low, first.z), Vec3::new(last.x, high, last.z))
        }
        Collider::Circle { radius } => (Vec3::new(-radius, -radius, 0.0), Vec3::new(*radius, *radius, 0.0)),
        Collider::Rectangle { half_size } => (-half_size.extend(0.0), half_size.extend(0.0)),
        Collider::Capsule2d { radius, half_length } => (Vec3::new(-radius, -radius - half_length, 0.0), Vec3::new(*radius, radius + half_length, 0.0)),
        Collider::ConvexPolygon { points } | Collider::Polyline { points } => {
            points.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(p.extend(0.0)), b.max(p.extend(0.0))))
        }
        _ => return None,
    })
}

/// A shape's box in the world, in Recast's space.
pub fn world_box(shape: &Collider, transform: &GlobalTransform, two_d: bool) -> Option<(Vec3, Vec3)> {
    let (min, max) = shape_aabb(shape)?;
    let affine = transform.affine();
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for i in 0..8 {
        let c = Vec3::new(if i & 1 == 0 { min.x } else { max.x }, if i & 2 == 0 { min.y } else { max.y }, if i & 4 == 0 { min.z } else { max.z });
        let p = affine.transform_point3(c);
        let p = if two_d { Vec3::new(p.x, 0.0, p.y) } else { p };
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if two_d {
        lo.y = -1.0;
        hi.y = WALL_2D;
    }
    Some((lo, hi))
}

/// The ground a 2D game's agents walk on: a flat rectangle (Recast's XZ).
pub fn ground_2d(min: Vec2, max: Vec2) -> Triangles {
    Triangles { verts: vec![Vec3::new(min.x, 0.0, min.y), Vec3::new(max.x, 0.0, min.y), Vec3::new(max.x, 0.0, max.y), Vec3::new(min.x, 0.0, max.y)], tris: vec![[0, 2, 1], [0, 3, 2]] }
}

/// A 2D outline (the game's XY) stood up as a wall in Recast's XZ.
fn prism(out: &mut Triangles, outline: &[Vec2]) {
    let n = outline.len() as u32;
    if n < 3 {
        return;
    }
    let base = out.verts.len() as u32;
    for p in outline {
        out.verts.push(Vec3::new(p.x, -1.0, p.y));
    }
    for p in outline {
        out.verts.push(Vec3::new(p.x, WALL_2D, p.y));
    }
    for i in 0..n {
        let j = (i + 1) % n;
        out.tris.push([base + i, base + j, base + n + j]);
        out.tris.push([base + i, base + n + j, base + n + i]);
    }
    for i in 1..n - 1 {
        out.tris.push([base + n, base + n + i, base + n + i + 1]);
    }
}

fn circle(radius: f32, n: usize) -> Vec<Vec2> {
    (0..n).map(|i| Vec2::from_angle(i as f32 / n as f32 * std::f32::consts::TAU) * radius).collect()
}

fn cuboid(out: &mut Triangles, min: Vec3, max: Vec3) {
    let v: Vec<Vec3> = (0..8).map(|i| Vec3::new(if i & 1 == 0 { min.x } else { max.x }, if i & 2 == 0 { min.y } else { max.y }, if i & 4 == 0 { min.z } else { max.z })).collect();
    // Faces wound so their outsides face out (Recast takes counter-clockwise from above as up).
    let faces = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
    let mut tris = Vec::new();
    for f in faces {
        tris.push([f[0], f[1], f[2]]);
        tris.push([f[0], f[2], f[3]]);
    }
    out.push(&v, &tris);
}

fn sphere(out: &mut Triangles, radius: f32, half_length: f32) {
    let (rings, segments) = (8u32, 12u32);
    let mut v = Vec::new();
    for r in 0..=rings {
        let phi = r as f32 / rings as f32 * std::f32::consts::PI;
        let y = -phi.cos() * radius + if r * 2 < rings { -half_length } else { half_length };
        for s in 0..segments {
            let theta = s as f32 / segments as f32 * std::f32::consts::TAU;
            v.push(Vec3::new(phi.sin() * theta.cos() * radius, y, phi.sin() * theta.sin() * radius));
        }
    }
    let mut tris = Vec::new();
    for r in 0..rings {
        for s in 0..segments {
            let (a, b) = (r * segments + s, r * segments + (s + 1) % segments);
            let (c, d) = (a + segments, b + segments);
            tris.push([a, c, b]);
            tris.push([b, c, d]);
        }
    }
    out.push(&v, &tris);
}

fn cylinder(out: &mut Triangles, bottom: f32, top: f32, y0: f32, y1: f32) {
    let n = 12u32;
    let mut v = Vec::new();
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        v.push(Vec3::new(a.cos() * bottom, y0, a.sin() * bottom));
        v.push(Vec3::new(a.cos() * top, y1, a.sin() * top));
    }
    v.push(Vec3::new(0.0, y0, 0.0));
    v.push(Vec3::new(0.0, y1, 0.0));
    let (cb, ct) = (2 * n, 2 * n + 1);
    let mut tris = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        tris.push([2 * i, 2 * i + 1, 2 * j]);
        tris.push([2 * j, 2 * i + 1, 2 * j + 1]);
        tris.push([cb, 2 * i, 2 * j]);
        tris.push([ct, 2 * j + 1, 2 * i + 1]);
    }
    out.push(&v, &tris);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_become_triangles() {
        let t = collider(&Collider::Cuboid { half_size: Vec3::ONE }, &GlobalTransform::from_translation(Vec3::new(5.0, 0.0, 0.0)), None, false).unwrap();
        assert_eq!(t.tris.len(), 12);
        let (min, max) = t.aabb();
        assert_eq!((min, max), (Vec3::new(4.0, -1.0, -1.0), Vec3::new(6.0, 1.0, 1.0)));
        // 2D: a wall on the ground plane, in Recast's XZ.
        let w = collider(&Collider::Rectangle { half_size: Vec2::new(2.0, 1.0) }, &GlobalTransform::from_translation(Vec3::new(0.0, 10.0, 0.0)), None, true).unwrap();
        let (min, max) = w.aabb();
        assert_eq!((min.x, min.z, max.x, max.z), (-2.0, 9.0, 2.0, 11.0));
        assert!(max.y >= WALL_2D);
    }
}
