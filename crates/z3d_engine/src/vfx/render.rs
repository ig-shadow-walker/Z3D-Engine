//! Drawing the effect particle pool: each frame its particles become two meshes, glow (added
//! light) and media (soft, lit, blended), drawn with `pool.wesl`.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, MeshVertexAttribute, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, VertexFormat};
use bevy::shader::ShaderRef;

use super::pool::{Drawn, ParticlePool, Style};

pub const SHADER: &str = "embedded://z3d_engine/vfx/pool.wesl";

pub const ATTRIBUTE_TAIL: MeshVertexAttribute = MeshVertexAttribute::new("VfxTail", 7_310_441_201, VertexFormat::Float32x3);
pub const ATTRIBUTE_DATA: MeshVertexAttribute = MeshVertexAttribute::new("VfxData", 7_310_441_202, VertexFormat::Float32x4);
pub const ATTRIBUTE_DATA2: MeshVertexAttribute = MeshVertexAttribute::new("VfxData2", 7_310_441_203, VertexFormat::Float32x4);

#[derive(ShaderType, Clone, Copy, Debug, Default)]
pub struct PoolLook {
    pub mode: Vec4,
    pub sun_dir: Vec4,
    pub sun_color: Vec4,
    pub ambient: Vec4,
    // x: glowing effects' brightness, times nits per unit.
    pub gain: Vec4,
    /// The effect lights media puffs scatter (the original's spellLightScatter), 8 at most, three
    /// vec4s each: position and range, colour times intensity (the original's units) and whether
    /// it's a line, its other end.
    pub lights: [Vec4; 24],
    /// x: how many of `lights`.
    pub light_count: Vec4,
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub struct PoolMaterial {
    #[uniform(0)]
    pub look: PoolLook,
    /// The baked 3D noise media puffs are eroded by (`FxTextures::noise`).
    #[texture(1, dimension = "3d")]
    #[sampler(2)]
    pub noise: Option<Handle<Image>>,
    #[allow(dead_code)]
    pub additive: bool,
}

impl Material for PoolMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        if self.additive { AlphaMode::Add } else { AlphaMode::Premultiplied }
    }
    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, mesh: &MeshVertexBufferLayoutRef, _: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![mesh.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            ATTRIBUTE_TAIL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(3),
            ATTRIBUTE_DATA.at_shader_location(4),
            ATTRIBUTE_DATA2.at_shader_location(5),
        ])?];
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// The two entities that draw the pool.
#[derive(Component)]
pub struct PoolDrawing {
    style: Style,
    /// Its mesh holds no particles (so it needn't be written again until some appear).
    empty: bool,
}

#[derive(Resource, Default)]
pub struct PoolScratch {
    drawn: Vec<Drawn>,
}

/// The mesh while there are no particles: one triangle of no size (the renderer warns about a
/// mesh with no vertices each time it's given one).
fn empty_mesh() -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3]);
    mesh.insert_attribute(ATTRIBUTE_TAIL, vec![[0.0f32; 3]; 3]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]; 3]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]; 3]);
    mesh.insert_attribute(ATTRIBUTE_DATA, vec![[0.0f32; 4]; 3]);
    mesh.insert_attribute(ATTRIBUTE_DATA2, vec![[0.0f32; 4]; 3]);
    mesh.insert_indices(Indices::U32(vec![0, 1, 2]));
    mesh
}

pub fn spawn_drawing(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<PoolMaterial>>) {
    for (style, additive, mode) in [(Style::Glow, true, 0.0), (Style::Media, false, 1.0)] {
        let material = materials.add(PoolMaterial { look: PoolLook { mode: Vec4::new(mode, 0.0, 0.0, 0.0), ..default() }, noise: None, additive });
        commands.spawn((
            Name::new(if additive { "Effect particles (glow)" } else { "Effect particles (media)" }),
            Mesh3d(meshes.add(empty_mesh())),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            NoFrustumCulling,
            NotShadowCaster,
            NotShadowReceiver,
            PoolDrawing { style, empty: true },
        ));
    }
}

/// Rebuilds the two meshes from the pool, and passes the sun, ambient and effect lights to the media.
#[allow(clippy::too_many_arguments)]
pub fn update_drawing(
    pool: Res<ParticlePool>,
    mut scratch: ResMut<PoolScratch>,
    mut drawings: Query<(&Mesh3d, &MeshMaterial3d<PoolMaterial>, &mut PoolDrawing)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PoolMaterial>>,
    suns: Query<(&DirectionalLight, &GlobalTransform)>,
    ambient: Option<Res<GlobalAmbientLight>>,
    settings: Res<super::VfxSettings>,
    textures: Res<super::FxTextures>,
    effect_lights: Res<super::EffectLights>,
) {
    let mut lights = [Vec4::ZERO; 24];
    let mut list: Vec<&super::EffectLight> = effect_lights.active().filter(|l| l.intensity > 0.0).collect();
    list.sort_by(|a, b| b.intensity.total_cmp(&a.intensity));
    let count = list.len().min(8);
    for (i, l) in list.iter().take(8).enumerate() {
        let c = l.color * l.intensity * settings.light;
        lights[i * 3] = l.pos.extend(l.range);
        lights[i * 3 + 1] = Vec4::new(c.red, c.green, c.blue, if l.end.is_some() { 1.0 } else { 0.0 });
        lights[i * 3 + 2] = l.end.unwrap_or(l.pos).extend(0.0);
    }
    pool.drawn(&mut scratch.drawn);
    let (sun_dir, sun_color) = sun(&suns);
    let ambient = self::ambient(ambient.as_deref());
    for (mesh, material, mut drawing) in &mut drawings {
        if let Some(mut m) = materials.get_mut(&material.0) {
            m.look.sun_dir = sun_dir;
            m.look.sun_color = sun_color;
            m.look.ambient = ambient;
            m.look.gain = Vec4::new(settings.brightness * super::VfxSettings::NITS_PER_UNIT, 0.0, 0.0, 0.0);
            m.look.lights = lights;
            m.look.light_count = Vec4::new(count as f32, 0.0, 0.0, 0.0);
            if m.noise != textures.noise {
                m.noise = textures.noise.clone();
            }
        }
        let wanted = |d: &&Drawn| match drawing.style {
            Style::Media => d.style == Style::Media,
            _ => d.style != Style::Media,
        };
        let parts: Vec<&Drawn> = scratch.drawn.iter().filter(wanted).collect();
        let n = parts.len();
        // Nothing to draw: the empty mesh, written once.
        if n == 0 {
            if !drawing.empty {
                drawing.empty = true;
                if let Some(mut m) = meshes.get_mut(&mesh.0) {
                    *m = empty_mesh();
                }
            }
            continue;
        }
        drawing.empty = false;
        let mut position = Vec::with_capacity(n * 4);
        let mut tail = Vec::with_capacity(n * 4);
        let mut uv = Vec::with_capacity(n * 4);
        let mut color = Vec::with_capacity(n * 4);
        let mut data = Vec::with_capacity(n * 4);
        let mut data2 = Vec::with_capacity(n * 4);
        let mut indices = Vec::with_capacity(n * 6);
        for (i, d) in parts.iter().enumerate() {
            for corner in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]] {
                position.push(d.pos.to_array());
                tail.push(d.tail.to_array());
                uv.push(corner);
                color.push([d.color.red, d.color.green, d.color.blue, d.alpha]);
                data.push([d.size, d.emissive, d.seed, d.density]);
                data2.push([d.erosion, d.light_response, d.smoke, d.smoke_albedo]);
            }
            let b = (i * 4) as u32;
            indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        if let Some(mut m) = meshes.get_mut(&mesh.0) {
            m.insert_attribute(Mesh::ATTRIBUTE_POSITION, position);
            m.insert_attribute(ATTRIBUTE_TAIL, tail);
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
            m.insert_attribute(Mesh::ATTRIBUTE_COLOR, color);
            m.insert_attribute(ATTRIBUTE_DATA, data);
            m.insert_attribute(ATTRIBUTE_DATA2, data2);
            m.insert_indices(Indices::U32(indices));
        }
    }
}

/// The sun's direction (towards it) and colour times strength, for effects lit by it.
pub(super) fn sun(suns: &Query<(&DirectionalLight, &GlobalTransform)>) -> (Vec4, Vec4) {
    suns.iter()
        .next()
        .map(|(light, transform)| {
            let c = light.color.to_linear();
            let strength = (light.illuminance / 10_000.0).clamp(0.05, 4.0);
            ((-transform.forward().as_vec3()).extend(0.0), Vec4::new(c.red, c.green, c.blue, 1.0) * strength)
        })
        .unwrap_or((Vec4::new(0.3, 0.9, 0.2, 0.0), Vec4::new(0.8, 0.8, 0.8, 1.0)))
}

/// The ambient light, for effects lit by it.
pub(super) fn ambient(ambient: Option<&GlobalAmbientLight>) -> Vec4 {
    ambient
        .map(|a| {
            let c = a.color.to_linear();
            let k = (a.brightness / 500.0).clamp(0.05, 2.0);
            Vec4::new(c.red * k, c.green * k, c.blue * k, 1.0)
        })
        .unwrap_or(Vec4::new(0.25, 0.27, 0.32, 1.0))
}
