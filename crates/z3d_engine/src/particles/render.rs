//! Drawing particles: one material for 3D and one for 2D, both on `particles.wesl`, blending
//! premultiplied (so glowing and see-through particles share a pipeline).

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, MeshVertexAttribute, MeshVertexBufferLayoutRef, PrimitiveTopology};
#[cfg(feature = "3d")]
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, BlendState, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, VertexFormat};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{AlphaMode2d, Material2d, Material2dKey, Material2dPipeline};

use super::def::{EffectDef, Facing, Shape};
use super::sim::Quads;

pub const SHADER: &str = "embedded://z3d_engine/particles/particles.wesl";

/// Size, rotation, frame and kind (or, on the GPU, the particle's number).
pub const ATTRIBUTE_DATA: MeshVertexAttribute = MeshVertexAttribute::new("ParticleData", 5_120_771_903, VertexFormat::Float32x4);

#[derive(ShaderType, Clone, Copy, Debug, Default)]
pub struct LookUniform {
    pub params: Vec4,
    pub frames: Vec4,
    pub flags: Vec4,
}

#[derive(ShaderType, Clone, Copy, Debug, Default)]
pub struct SimUniform {
    pub clock: Vec4,
    pub life: Vec4,
    pub shape: Vec4,
    pub shape2: Vec4,
    pub direction: Vec4,
    pub speed_size: Vec4,
    pub rot_spin: Vec4,
    pub color_a: Vec4,
    pub color_b: Vec4,
    pub gravity: Vec4,
    pub wind: Vec4,
    pub turbulence: Vec4,
    pub bursts: [Vec4; 4],
    pub size_keys: [Vec4; 8],
    pub color_keys: [Vec4; 8],
    pub color_times: [Vec4; 2],
    pub counts: Vec4,
}

/// 3D particles.
#[cfg(feature = "3d")]
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub struct ParticleMaterial {
    #[uniform(0)]
    pub look: LookUniform,
    #[uniform(1)]
    pub sim: SimUniform,
    #[texture(2)]
    #[sampler(3)]
    pub image: Option<Handle<Image>>,
}

fn layout(layout: &MeshVertexBufferLayoutRef) -> Result<bevy::mesh::VertexBufferLayout, SpecializedMeshPipelineError> {
    Ok(layout.0.get_layout(&[
        Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
        Mesh::ATTRIBUTE_UV_0.at_shader_location(1),
        Mesh::ATTRIBUTE_COLOR.at_shader_location(2),
        ATTRIBUTE_DATA.at_shader_location(3),
        Mesh::ATTRIBUTE_NORMAL.at_shader_location(4),
    ])?)
}

#[cfg(feature = "3d")]
impl Material for ParticleMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }
    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, mesh: &MeshVertexBufferLayoutRef, _: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![layout(mesh)?];
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// 2D particles.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub struct ParticleMaterial2d {
    #[uniform(0)]
    pub look: LookUniform,
    #[uniform(1)]
    pub sim: SimUniform,
    #[texture(2)]
    #[sampler(3)]
    pub image: Option<Handle<Image>>,
}

impl Material2d for ParticleMaterial2d {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
    fn specialize(_: &Material2dPipeline, descriptor: &mut RenderPipelineDescriptor, mesh: &MeshVertexBufferLayoutRef, _: Material2dKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![layout(mesh)?];
        descriptor.vertex.shader_defs.push("PARTICLES_2D".into());
        descriptor.primitive.cull_mode = None;
        if let Some(fragment) = &mut descriptor.fragment {
            fragment.shader_defs.push("PARTICLES_2D".into());
            for target in fragment.targets.iter_mut().flatten() {
                target.blend = Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING);
            }
        }
        Ok(())
    }
}

/// The look's uniform.
pub fn look_uniform(def: &EffectDef, gpu: bool, two_d: bool) -> LookUniform {
    let facing = match def.look.facing {
        Facing::Camera | Facing::Mesh => 0.0,
        Facing::Velocity => 1.0,
        Facing::Up => 2.0,
    };
    LookUniform {
        params: Vec4::new(def.look.texture.key() as f32, if def.look.additive { 1.0 } else { 0.0 }, def.look.glow, def.look.soft),
        frames: Vec4::new(def.look.frames.x as f32, def.look.frames.y as f32, facing, def.look.stretch),
        flags: Vec4::new(if gpu { 1.0 } else { 0.0 }, if two_d { 1.0 } else { 0.0 }, def.look.fps, if def.look.random_frame { 1.0 } else { 0.0 }),
    }
}

/// How many slots a GPU effect's rate needs, and its bursts' first slots.
pub fn gpu_slots(def: &EffectDef) -> (u32, Vec<u32>, u32) {
    let rate_slots = if def.rate > 0.0 { (def.rate * def.lifetime.1).ceil() as u32 + 1 } else { 0 };
    let mut first = Vec::new();
    let mut next = rate_slots;
    for b in def.bursts.iter().take(4) {
        first.push(next);
        next += b.count;
    }
    (rate_slots, first, next.max(1))
}

/// The GPU effect's uniform at `time` seconds, with `share` of its particles allowed.
pub fn sim_uniform(def: &EffectDef, time: f32, share: f32, seed: u64) -> SimUniform {
    let (rate_slots, first, total) = gpu_slots(def);
    let (kind, radius, angle, surface, size, length) = match &def.shape {
        Shape::Point => (0.0, 0.0, 0.0, false, Vec3::ZERO, 0.0),
        Shape::Sphere { radius, surface } => (1.0, *radius, 0.0, *surface, Vec3::ZERO, 0.0),
        Shape::Hemisphere { radius, surface } => (2.0, *radius, 0.0, *surface, Vec3::ZERO, 0.0),
        Shape::Cone { radius, angle } => (3.0, *radius, angle.to_radians(), false, Vec3::ZERO, 0.0),
        Shape::Box { size } => (4.0, 0.0, 0.0, false, *size, 0.0),
        Shape::Circle { radius, surface } => (5.0, *radius, 0.0, *surface, Vec3::ZERO, 0.0),
        Shape::Line { length } => (6.0, 0.0, 0.0, false, Vec3::ZERO, *length),
        Shape::Mesh { .. } => (0.0, 0.0, 0.0, false, Vec3::ZERO, 0.0),
    };
    let mut bursts = [Vec4::ZERO; 4];
    for (i, b) in def.bursts.iter().take(4).enumerate() {
        bursts[i] = Vec4::new(b.at, b.count as f32, b.every, first[i] as f32);
    }
    let mut size_keys = [Vec4::ZERO; 8];
    for (i, (t, v)) in def.size_curve.iter().take(8).enumerate() {
        size_keys[i] = Vec4::new(*t, *v, 0.0, 0.0);
    }
    let mut color_keys = [Vec4::ZERO; 8];
    let mut color_times = [Vec4::ZERO; 2];
    for (i, (t, c)) in def.color_curve.iter().take(8).enumerate() {
        color_keys[i] = c.to_vec4();
        color_times[i / 4][i % 4] = *t;
    }
    let turbulence = def.turbulence.map(|t| Vec3::new(t.strength, t.scale, t.speed)).unwrap_or(Vec3::ZERO);
    SimUniform {
        clock: Vec4::new(time, def.rate, rate_slots as f32, share),
        life: Vec4::new(def.lifetime.0, def.lifetime.1, def.duration, if def.looping { 1.0 } else { 0.0 }),
        shape: Vec4::new(kind, radius, angle, if surface { 1.0 } else { 0.0 }),
        shape2: size.extend(length),
        direction: def.direction.extend(def.spread.to_radians()),
        speed_size: Vec4::new(def.speed.0, def.speed.1, def.size.0, def.size.1),
        rot_spin: Vec4::new(def.rotation.0.to_radians(), def.rotation.1.to_radians(), def.spin.0.to_radians(), def.spin.1.to_radians()),
        color_a: def.color.0.to_vec4(),
        color_b: def.color.1.to_vec4(),
        gravity: def.gravity.extend(def.drag),
        wind: def.wind.extend((seed % 1_000_000) as f32),
        turbulence: turbulence.extend(def.delay),
        bursts,
        size_keys,
        color_keys,
        color_times,
        counts: Vec4::new(def.size_curve.len().min(8) as f32, def.color_curve.len().min(8) as f32, def.bursts.len().min(4) as f32, total as f32),
    }
}

/// An empty mesh with the particle layout.
pub fn empty_mesh() -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    write(&mut mesh, Quads::default());
    mesh
}

/// Puts CPU particles' quads in a mesh.
pub fn write(mesh: &mut Mesh, q: Quads) {
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, q.center);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, q.corner);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, q.color);
    mesh.insert_attribute(ATTRIBUTE_DATA, q.data);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, q.velocity);
    mesh.insert_indices(Indices::U32(q.indices));
}

/// A GPU effect's mesh: a quad per slot, carrying only its number.
pub fn gpu_mesh(slots: u32) -> Mesh {
    let mut q = Quads::default();
    let n = slots as usize;
    q.center = vec![[0.0; 3]; n * 4];
    q.color = vec![[1.0; 4]; n * 4];
    q.velocity = vec![[0.0; 3]; n * 4];
    q.corner.reserve(n * 4);
    q.data.reserve(n * 4);
    q.indices.reserve(n * 6);
    for i in 0..slots {
        for corner in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
            q.corner.push(corner);
            q.data.push([i as f32, 0.0, 0.0, 0.0]);
        }
        let b = i * 4;
        q.indices.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    write(&mut mesh, q);
    mesh
}
