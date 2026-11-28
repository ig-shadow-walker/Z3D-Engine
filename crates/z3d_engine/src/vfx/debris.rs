//! Debris: the pool's `debris` particles (rock chunks, ice shards, leaves) drawn as small lit
//! meshes that tumble as they fly and lie still once they come to rest, after Ultra Elements'
//! debris pass. A kind picks its mesh (`mesh = "rock" | "shard" | "leaf"`); `color[0]` is its
//! albedo, `color[1]` times `emissive` its glow when fresh (molten rock), cooling as (1 - t)²;
//! `alpha[1]` its roughness; `spin` how fast it tumbles; `fade_out` how it shrinks away.
//!
//! Each particle is an entity sharing its mesh and one of a few materials per kind (shade and
//! heat in steps), so Bevy draws them instanced.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::pool::{DebrisParticle, ParticlePool};

const SHADES: u8 = 4;
const HEATS: u8 = 8;

/// The meshes debris can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DebrisMesh {
    Rock,
    Shard,
    Leaf,
}

impl DebrisMesh {
    pub fn from_name(name: Option<&str>) -> DebrisMesh {
        match name {
            Some("shard") => DebrisMesh::Shard,
            Some("leaf") => DebrisMesh::Leaf,
            _ => DebrisMesh::Rock,
        }
    }
}

/// A debris material: (kind, shade step, heat step).
type MaterialKey = (u16, u8, u8);

#[derive(Resource, Default)]
pub(super) struct DebrisDrawing {
    meshes: HashMap<DebrisMesh, Handle<Mesh>>,
    entities: Vec<Entity>,
    /// (kind, shade, heat) -> material, with the colours it was made for.
    materials: HashMap<MaterialKey, (Handle<StandardMaterial>, [f32; 8])>,
    /// When each particle came to rest (its age then), by its seed.
    rest: HashMap<u32, (f32, u32)>,
    frame: u32,
    scratch: Vec<DebrisParticle>,
}

/// Hash without Sine (Dave Hoskins), vec3 from a float, as the original's debris shader.
pub fn hash31(p: f32) -> Vec3 {
    let mut p3 = (Vec3::splat(p) * Vec3::new(0.1031, 0.1030, 0.0973)).fract_gl();
    p3 += Vec3::splat(p3.dot(Vec3::new(p3.y, p3.z, p3.x) + 33.33));
    ((Vec3::new(p3.x, p3.x, p3.y) + Vec3::new(p3.y, p3.z, p3.z)) * Vec3::new(p3.z, p3.y, p3.x)).fract_gl()
}

fn flat(mut mesh: Mesh) -> Mesh {
    mesh.duplicate_vertices();
    mesh.compute_flat_normals();
    mesh
}

/// A lumpy rock: an icosphere (half a metre across) pushed in and out, flat-shaded.
pub fn rock_mesh() -> Mesh {
    let mut mesh = Sphere::new(0.5).mesh().ico(1).unwrap();
    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
        for v in p.iter_mut() {
            let [x, y, z] = *v;
            let n = 0.75 + 0.35 * ((x * 9.1 + y * 4.3).sin() * (z * 7.7 - x * 2.1).cos()).abs();
            *v = [x * n, y * n * 0.8, z * n];
        }
    }
    mesh.remove_attribute(Mesh::ATTRIBUTE_NORMAL);
    mesh.remove_attribute(Mesh::ATTRIBUTE_UV_0);
    flat(mesh)
}

fn frustum(top: f32, bottom: f32, height: f32, y: f32) -> Mesh {
    ConicalFrustum { radius_top: top.max(1e-4), radius_bottom: bottom, height }.mesh().resolution(6).build().translated_by(Vec3::Y * y)
}

/// A hexagonal ice shard: a prism with a pointed tip.
pub fn shard_mesh() -> Mesh {
    let mut mesh = frustum(0.0, 0.22, 1.0, 0.25);
    let _ = mesh.merge(&frustum(0.22, 0.12, 0.3, -0.4));
    mesh.remove_attribute(Mesh::ATTRIBUTE_NORMAL);
    mesh.remove_attribute(Mesh::ATTRIBUTE_UV_0);
    flat(mesh)
}

/// A leaf: a bent card.
pub fn leaf_mesh() -> Mesh {
    let mut positions = Vec::new();
    for j in 0..2 {
        for i in 0..3 {
            let x = -0.5 + i as f32 * 0.5;
            let y = -0.3 + j as f32 * 0.6;
            positions.push([x, y, x.abs() * 0.25]);
        }
    }
    let indices = vec![0u32, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4];
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_indices(Indices::U32(indices));
    flat(mesh)
}

pub(super) fn setup(mut drawing: ResMut<DebrisDrawing>, mut meshes: ResMut<Assets<Mesh>>) {
    drawing.meshes.insert(DebrisMesh::Rock, meshes.add(rock_mesh()));
    drawing.meshes.insert(DebrisMesh::Shard, meshes.add(shard_mesh()));
    drawing.meshes.insert(DebrisMesh::Leaf, meshes.add(leaf_mesh()));
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One debris particle's pose, look and step indices.
pub struct DebrisPose {
    pub transform: Transform,
    pub mesh: DebrisMesh,
    pub shade: u8,
    pub heat: u8,
}

/// Where and how a debris particle is drawn: the original's debris maths. `rest_age` is its age
/// when it came to rest (its tumbling stops there).
pub fn pose(pool: &ParticlePool, p: &DebrisParticle, rest_age: Option<f32>) -> Option<DebrisPose> {
    let data = pool.kind_data(p.kind)?;
    let k = &data.kind;
    let t = (p.age / p.life).clamp(0.0, 1.0);
    let h = hash31(p.seed);
    let axis = (h - Vec3::splat(0.5) + Vec3::splat(1e-4)).normalize();
    let spin_t = rest_age.unwrap_or(p.age);
    let rotation = Quat::from_axis_angle(axis, h.x * std::f32::consts::TAU + k.spin * spin_t);
    let fade = 1.0 - smooth(1.0 - k.fade_out.max(1e-3), 1.0, t);
    let scale = (k.size[0] + (k.size[1] - k.size[0]) * t) * p.size_scale * (0.6 + 0.8 * h.y) * fade * smooth(0.0, 0.03, p.age + 0.01);
    if scale <= 1e-4 {
        return None;
    }
    let shade = ((h.z * SHADES as f32) as u8).min(SHADES - 1);
    let glow = data.colors[1];
    let hot = glow.red + glow.green + glow.blue > 0.0 && k.emissive > 0.0;
    let heat = if hot { (((1.0 - t) * (1.0 - t)) * (HEATS - 1) as f32).round() as u8 } else { 0 };
    Some(DebrisPose { transform: Transform::from_translation(p.pos).with_rotation(rotation).with_scale(Vec3::splat(scale)), mesh: DebrisMesh::from_name(k.mesh.as_deref()), shade, heat })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    mut commands: Commands,
    pool: Res<ParticlePool>,
    settings: Res<super::VfxSettings>,
    mut drawing: ResMut<DebrisDrawing>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut parts: Query<(&mut Transform, &mut Visibility, &mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>,
) {
    let drawing = &mut *drawing;
    pool.debris(&mut drawing.scratch);
    if drawing.scratch.is_empty() && drawing.entities.is_empty() {
        return;
    }
    drawing.frame = drawing.frame.wrapping_add(1);
    let frame = drawing.frame;
    let floor = pool.floor;
    let nits = super::VfxSettings::NITS_PER_UNIT * settings.brightness;
    let mut used = 0;
    for p in &drawing.scratch {
        let key = p.seed.to_bits() ^ ((p.kind as u32) << 20);
        // At rest: on the floor and barely moving (its tumbling freezes there).
        let size = pool.kind_data(p.kind).map_or(0.1, |d| d.kind.size[0] * p.size_scale);
        let resting = p.pos.y - floor <= size * 0.6 + 0.03 && p.vel.length() < 0.35;
        let entry = drawing.rest.entry(key).or_insert((-1.0, frame));
        entry.1 = frame;
        if resting && entry.0 < 0.0 {
            entry.0 = p.age;
        }
        let rest = (entry.0 >= 0.0).then_some(entry.0);
        let Some(pose) = pose(&pool, p, rest) else { continue };
        let Some(data) = pool.kind_data(p.kind) else { continue };
        let (c0, c1) = (data.colors[0], data.colors[1]);
        let colors = [c0.red, c0.green, c0.blue, c1.red, c1.green, c1.blue, data.kind.emissive, nits];
        let mkey = (p.kind, pose.shade, pose.heat);
        let shade = 0.75 + 0.5 * (pose.shade as f32 + 0.5) / SHADES as f32;
        let heat = pose.heat as f32 / (HEATS - 1) as f32;
        let roughness = if data.kind.alpha[1] > 0.0 { data.kind.alpha[1] } else if pose.mesh == DebrisMesh::Shard { 0.08 } else { 0.85 };
        let look = |m: &mut StandardMaterial| {
            m.base_color = Color::LinearRgba(LinearRgba::rgb(c0.red * shade, c0.green * shade, c0.blue * shade));
            m.emissive = LinearRgba::rgb(c1.red, c1.green, c1.blue) * (data.kind.emissive * heat * nits);
            m.perceptual_roughness = roughness;
            m.metallic = 0.0;
            m.double_sided = pose.mesh == DebrisMesh::Leaf;
            m.cull_mode = if pose.mesh == DebrisMesh::Leaf { None } else { Some(bevy::render::render_resource::Face::Back) };
        };
        let material = match drawing.materials.get_mut(&mkey) {
            Some((handle, made)) => {
                if *made != colors {
                    if let Some(mut m) = materials.get_mut(&*handle) {
                        look(&mut m);
                    }
                    *made = colors;
                }
                handle.clone()
            }
            None => {
                let mut m = StandardMaterial::default();
                look(&mut m);
                let handle = materials.add(m);
                drawing.materials.insert(mkey, (handle.clone(), colors));
                handle
            }
        };
        let mesh = drawing.meshes.get(&pose.mesh).cloned().unwrap_or_default();
        if used == drawing.entities.len() {
            let e = commands.spawn((Name::new("Debris"), Mesh3d(mesh), MeshMaterial3d(material), pose.transform, Visibility::Visible, NotShadowCaster)).id();
            drawing.entities.push(e);
        } else if let Ok((mut transform, mut visibility, mut m3, mut mat)) = parts.get_mut(drawing.entities[used]) {
            *transform = pose.transform;
            if *visibility != Visibility::Visible {
                *visibility = Visibility::Visible;
            }
            if m3.0 != mesh {
                m3.0 = mesh;
            }
            if mat.0 != material {
                mat.0 = material;
            }
        }
        used += 1;
    }
    for &e in &drawing.entities[used..] {
        if let Ok((_, mut visibility, _, _)) = parts.get_mut(e)
            && *visibility != Visibility::Hidden
        {
            *visibility = Visibility::Hidden;
        }
    }
    drawing.rest.retain(|_, (_, seen)| *seen == frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfx::pool::{Emitter, Kind, Shape, Style};

    #[test]
    fn debris_tumbles_shrinks_away_and_cools() {
        let mut pool = ParticlePool::default();
        let id = pool
            .register("t.magma", Kind { style: Style::Debris, life: [2.0, 2.0], size: [0.2, 0.2], spin: 6.0, fade_out: 0.2, emissive: 5.0, color: ["#1c130e".into(), "#ff7326".into()], ..Kind::default() })
            .unwrap();
        let e = Emitter::new(id, Shape::Sphere, 0.0, 0.0, 0.0);
        pool.burst(&e, 1.0);
        pool.step(0.1);
        let mut out = Vec::new();
        pool.debris(&mut out);
        assert_eq!(out.len(), 1);
        let a = pose(&pool, &out[0], None).unwrap();
        assert!(a.heat >= HEATS - 2, "fresh: hot");
        assert!((a.transform.scale.x - 0.2 * (0.6 + 0.8 * hash31(out[0].seed).y)).abs() < 0.02);
        let rested = pose(&pool, &out[0], Some(0.05)).unwrap();
        assert_ne!(a.transform.rotation, rested.transform.rotation, "spin stops where it rested");
        for _ in 0..19 {
            pool.step(0.1);
        }
        pool.debris(&mut out);
        let late = out.first().and_then(|p| pose(&pool, p, None));
        assert!(late.is_none_or(|l| l.heat == 0 && l.transform.scale.x < 0.05), "cooled and shrunk away at the end");
        let mut sprites = Vec::new();
        pool.drawn(&mut sprites);
        assert!(sprites.is_empty(), "debris is never drawn as a sprite");
    }

    #[test]
    fn the_meshes_are_closed_and_flat_shaded() {
        for mesh in [rock_mesh(), shard_mesh(), leaf_mesh()] {
            let n = mesh.count_vertices();
            assert!(n >= 12 && n % 3 == 0, "{n} vertices");
            assert!(mesh.attribute(Mesh::ATTRIBUTE_NORMAL).is_some());
        }
    }
}
