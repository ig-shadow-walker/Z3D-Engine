//! Effect shapes: meshes drawn with an effect's own shader (a beam's core, a shock ring, a
//! glowing sigil, a sheet of refracting ice), kept in [`FxShapes`] and steered from code.
//!
//! Effects add their shapes once (when they set up) and then, each frame, move them, show or hide
//! them and set their numbers. The shapes' shaders import `z3d_engine::vfx::fx` (its uniforms,
//! the baked noise, `emit`) and draw with Bevy's mesh vertex shader unless they bring their own.
//!
//! ```ignore
//! let ring = shapes.add(ShapeDesc::new("Shock ring", Plane3d::default().mesh().size(2.0, 2.0).into(), "embedded://my_pack/ring.wesl", FxBlend::Add));
//! let shape = shapes.get_mut(ring);
//! shape.visible = true;
//! shape.transform = Transform::from_translation(at).with_scale(Vec3::splat(radius));
//! shape.params[0] = Vec4::new(age, intensity, 0.0, 0.0);
//! ```

use std::sync::RwLock;

use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{MeshVertexAttribute, MeshVertexBufferLayoutRef};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, Face, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, VertexFormat};
use bevy::shader::ShaderRef;

/// Per-vertex data for shapes with a vertex shader of their own (ribbons, trails): vec4s at
/// shader locations 2..8 (position is at 0, uv at 1). A mesh that has the first gets this layout.
pub const ATTRIBUTE_FX: [MeshVertexAttribute; 6] = [
    MeshVertexAttribute::new("FxData0", 7_310_441_300, VertexFormat::Float32x4),
    MeshVertexAttribute::new("FxData1", 7_310_441_301, VertexFormat::Float32x4),
    MeshVertexAttribute::new("FxData2", 7_310_441_302, VertexFormat::Float32x4),
    MeshVertexAttribute::new("FxData3", 7_310_441_303, VertexFormat::Float32x4),
    MeshVertexAttribute::new("FxData4", 7_310_441_304, VertexFormat::Float32x4),
    MeshVertexAttribute::new("FxData5", 7_310_441_305, VertexFormat::Float32x4),
];

/// The shader shapes fall back to while theirs loads (draws nothing).
pub const FALLBACK_SHADER: &str = "embedded://z3d_engine/vfx/shape_fallback.wesl";

/// How a shape is drawn over the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum FxBlend {
    /// Added light (glows, sparks, plasma).
    #[default]
    Add,
    /// Premultiplied colour and coverage (smoke, liquids, dark matter).
    Premultiplied,
    /// Ordinary transparency.
    Blend,
    /// Solid, writing depth (rock, ice that hides what's behind it).
    Opaque,
    /// Reads the scene behind it (`view_transmission_texture`): refraction and heat haze.
    /// Premultiplied over the scene.
    Refract,
}

/// A shape to add: its mesh, its shader and how it's drawn.
#[derive(Clone)]
pub struct ShapeDesc {
    pub name: String,
    pub mesh: Mesh,
    /// The fragment shader's asset path (`embedded://...` for a pack's own).
    pub shader: String,
    /// A vertex shader of its own (its asset path), or Bevy's mesh one.
    pub vertex: Option<String>,
    pub blend: FxBlend,
    /// Drawn from both sides.
    pub double_sided: bool,
    /// Its own texture (the shader's `texture_at`), if any.
    pub texture: Option<Handle<Image>>,
    /// A second texture of its own (the shader's `texture2_at`), if any.
    pub texture2: Option<Handle<Image>>,
    /// Kept in front of (positive) or behind other transparent things at the same depth.
    pub depth_bias: f32,
    /// The fragment shader's WESL source, made in code (volumes splice a spell's medium into
    /// their march); `shader` is then only its name. `None`: `shader` is loaded.
    pub code: Option<String>,
    /// Drawn from inside: back faces only and no depth test, so a raymarched volume's proxy gives
    /// each pixel it covers exactly one fragment even with the camera inside it (the shader finds
    /// where its ray enters and leaves, and stops at the scene's depth itself).
    pub inside: bool,
    /// Its shader reads the scene's depth (`z3d_engine::vfx::scene`): shown, it gives 3D cameras
    /// the depth prepass.
    pub reads_depth: bool,
    /// Casts and receives shadows (solid shapes lit with `z3d_engine::vfx::lit`). Shadows are
    /// drawn with Bevy's mesh vertex shader: a shape placed by a vertex shader of its own casts
    /// its mesh's shadow, not its drawn shape's.
    pub shadows: bool,
    /// A transparent shape that writes depth as well (folded paper, shells of glass): what it
    /// covers is hidden from transparent things drawn after it, at the price of hard edges
    /// against them. Opaque shapes always write depth.
    pub depth_write: bool,
    /// Drawn whatever is in front of it (no depth test), from whichever faces `double_sided`
    /// gives: a hole in the floor seen through the floor. With `depth_write` it also hides
    /// what's drawn after it behind its surface.
    pub depth_always: bool,
}

impl ShapeDesc {
    pub fn new(name: impl Into<String>, mesh: Mesh, shader: impl Into<String>, blend: FxBlend) -> Self {
        ShapeDesc { name: name.into(), mesh, shader: shader.into(), vertex: None, blend, double_sided: true, texture: None, texture2: None, depth_bias: 0.0, code: None, inside: false, reads_depth: false, shadows: false, depth_write: false, depth_always: false }
    }
}

/// One shape, as effects steer it.
pub struct FxShape {
    pub visible: bool,
    pub transform: Transform,
    /// Its shader's own numbers (`param(i)` in the shader).
    pub params: [Vec4; 16],
    /// More of its shader's own numbers (`more(i)` in the shader), for shaders with many.
    pub more: [Vec4; FX_MORE],
    /// The height of the floor it stands on: added to its transform's height, and given to its
    /// shader (`floor_height()`). An effect written for a floor at height 0 sets this to stand on
    /// another.
    pub floor: f32,
    /// 0..1, the shader's `fx.globals.z` (shaders multiply by it).
    pub opacity: f32,
    pub texture: Option<Handle<Image>>,
    pub texture2: Option<Handle<Image>>,
    desc: ShapeDesc,
    mesh_changed: bool,
    entity: Option<Entity>,
}

impl FxShape {
    /// Replaces its mesh (ribbons and other shapes rebuilt as they move).
    pub fn set_mesh(&mut self, mesh: Mesh) {
        self.desc.mesh = mesh;
        self.mesh_changed = true;
    }

    pub fn mesh(&self) -> &Mesh {
        &self.desc.mesh
    }
}

/// A shape's number in [`FxShapes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShapeId(pub usize);

/// Every effect shape.
#[derive(Resource, Default)]
pub struct FxShapes {
    shapes: Vec<FxShape>,
}

impl FxShapes {
    /// Adds a shape (hidden until shown).
    pub fn add(&mut self, desc: ShapeDesc) -> ShapeId {
        self.shapes.push(FxShape { visible: false, transform: Transform::IDENTITY, params: [Vec4::ZERO; 16], more: [Vec4::ZERO; FX_MORE], floor: 0.0, opacity: 1.0, texture: desc.texture.clone(), texture2: desc.texture2.clone(), desc, mesh_changed: false, entity: None });
        ShapeId(self.shapes.len() - 1)
    }

    pub fn get(&self, id: ShapeId) -> &FxShape {
        &self.shapes[id.0]
    }

    pub fn get_mut(&mut self, id: ShapeId) -> &mut FxShape {
        &mut self.shapes[id.0]
    }

    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// Whether any shown shape reads the scene behind it (`FxBlend::Refract`).
    pub fn refracting(&self) -> bool {
        self.shapes.iter().any(|s| s.visible && s.desc.blend == FxBlend::Refract)
    }

    /// Whether any shown shape reads the scene's depth.
    pub fn reading_depth(&self) -> bool {
        self.shapes.iter().any(|s| s.visible && s.desc.reads_depth)
    }
}

/// Gives 3D cameras the transmission texture once a refracting shape shows (refraction reads it),
/// and keeps it after (taking it away would rebuild every pipeline).
pub fn ensure_transmission(
    mut commands: Commands,
    shapes: Res<FxShapes>,
    cameras: Query<Entity, (With<Camera3d>, Without<bevy::pbr::ScreenSpaceTransmission>)>,
    flat: Query<Entity, (With<Camera3d>, Without<bevy::core_pipeline::prepass::DepthPrepass>)>,
) {
    if !cameras.is_empty() && shapes.refracting() {
        for camera in &cameras {
            commands.entity(camera).insert(bevy::pbr::ScreenSpaceTransmission::default());
        }
    }
    // The same for the depth prepass, once a shape that reads the scene's depth shows.
    if !flat.is_empty() && shapes.reading_depth() {
        for camera in &flat {
            commands.entity(camera).insert(bevy::core_pipeline::prepass::DepthPrepass);
        }
    }
}

/// The baked noise effect shaders sample (see `fx.wesl`). Whoever has the textures sets them
/// (the elements pack loads its baked ones); until then shaders get white.
#[derive(Resource, Default, Clone)]
pub struct FxTextures {
    /// 3D, repeating: r Perlin-Worley fbm, g/b/a inverted Worley fbm at 2/4/8 cells.
    pub noise: Option<Handle<Image>>,
    /// 3D, repeating: curl * 0.5 + 0.5.
    pub curl: Option<Handle<Image>>,
    /// 256 x 1: blackbody colours from 500 K to 20 000 K (log), luminance 1.
    pub blackbody: Option<Handle<Image>>,
}

/// How many numbers a shape has beyond its first 16 (`FxShape::more`).
pub const FX_MORE: usize = 64;

#[derive(ShaderType, Clone, Copy, Debug)]
pub struct FxUniform {
    pub params: [Vec4; 16],
    pub globals: Vec4,
    pub sun_dir: Vec4,
    pub sun_color: Vec4,
    pub ambient: Vec4,
    pub more: [Vec4; FX_MORE],
}

impl Default for FxUniform {
    fn default() -> Self {
        FxUniform { params: [Vec4::ZERO; 16], globals: Vec4::ZERO, sun_dir: Vec4::ZERO, sun_color: Vec4::ZERO, ambient: Vec4::ZERO, more: [Vec4::ZERO; FX_MORE] }
    }
}

/// Shaders by number, for the pipeline key (handles can't be in it).
static SHADERS: RwLock<Vec<Handle<Shader>>> = RwLock::new(Vec::new());

fn shader_number(handle: Handle<Shader>) -> u32 {
    let mut list = SHADERS.write().unwrap();
    if let Some(i) = list.iter().position(|h| h.id() == handle.id()) {
        return i as u32 + 1;
    }
    list.push(handle);
    list.len() as u32
}

fn shader_by_number(n: u32) -> Option<Handle<Shader>> {
    if n == 0 { None } else { SHADERS.read().unwrap().get(n as usize - 1).cloned() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShapeKey {
    blend: FxBlend,
    fragment: u32,
    vertex: u32,
    double_sided: bool,
    inside: bool,
    depth_write: bool,
    depth_always: bool,
}

impl From<&ShapeMaterial> for ShapeKey {
    fn from(m: &ShapeMaterial) -> Self {
        ShapeKey { blend: m.blend, fragment: m.fragment, vertex: m.vertex, double_sided: m.double_sided, inside: m.inside, depth_write: m.depth_write, depth_always: m.depth_always }
    }
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
#[bind_group_data(ShapeKey)]
pub struct ShapeMaterial {
    #[uniform(0)]
    pub fx: FxUniform,
    #[texture(1, dimension = "3d")]
    #[sampler(2)]
    pub noise: Option<Handle<Image>>,
    #[texture(3, dimension = "3d")]
    pub curl: Option<Handle<Image>>,
    #[texture(4)]
    #[sampler(5)]
    pub blackbody: Option<Handle<Image>>,
    #[texture(6)]
    #[sampler(7)]
    pub texture: Option<Handle<Image>>,
    #[texture(8)]
    #[sampler(9)]
    pub texture2: Option<Handle<Image>>,
    pub blend: FxBlend,
    pub fragment: u32,
    pub vertex: u32,
    pub double_sided: bool,
    pub inside: bool,
    pub depth_write: bool,
    pub depth_always: bool,
    pub bias: f32,
}

impl Material for ShapeMaterial {
    fn fragment_shader() -> ShaderRef {
        FALLBACK_SHADER.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        match self.blend {
            FxBlend::Add => AlphaMode::Add,
            FxBlend::Premultiplied | FxBlend::Refract => AlphaMode::Premultiplied,
            FxBlend::Blend => AlphaMode::Blend,
            FxBlend::Opaque => AlphaMode::Opaque,
        }
    }

    fn reads_view_transmission_texture(&self) -> bool {
        self.blend == FxBlend::Refract
    }

    fn depth_bias(&self) -> f32 {
        self.bias
    }

    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, mesh: &MeshVertexBufferLayoutRef, key: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        let k = key.bind_group_data;
        // The depth prepass (on when a shape reads depth) specialises opaque shapes too: it keeps
        // Bevy's own shaders and vertex layout (a shape's fragment shader doesn't match the prepass
        // vertex outputs; swapping it in made the pipeline invalid and quit the game).
        let prepass = descriptor.label.as_deref().is_some_and(|l| l.contains("prepass"));
        if prepass {
            descriptor.primitive.cull_mode = if k.double_sided || k.inside { None } else { Some(Face::Back) };
            return Ok(());
        }
        // Meshes with effect attributes (for a vertex shader of their own): position at 0, uv at
        // 1, and ATTRIBUTE_FX[i] at 2 + i, each that the mesh has.
        if mesh.0.contains(ATTRIBUTE_FX[0].id) {
            let mut wanted = vec![Mesh::ATTRIBUTE_POSITION.at_shader_location(0)];
            if mesh.0.contains(Mesh::ATTRIBUTE_UV_0.id) {
                wanted.push(Mesh::ATTRIBUTE_UV_0.at_shader_location(1));
            }
            for (i, a) in ATTRIBUTE_FX.iter().enumerate() {
                if mesh.0.contains(a.id) {
                    wanted.push(a.at_shader_location(2 + i as u32));
                }
            }
            descriptor.vertex.buffers = vec![mesh.0.get_layout(&wanted)?];
        }
        if let (Some(shader), Some(fragment)) = (shader_by_number(k.fragment), descriptor.fragment.as_mut()) {
            fragment.shader = shader;
        }
        if let Some(shader) = shader_by_number(k.vertex) {
            descriptor.vertex.shader = shader;
        }
        descriptor.primitive.cull_mode = if k.inside {
            Some(Face::Front)
        } else if k.double_sided {
            None
        } else {
            Some(Face::Back)
        };
        if k.inside
            && let Some(depth) = descriptor.depth_stencil.as_mut()
        {
            depth.depth_compare = Some(bevy::render::render_resource::CompareFunction::Always);
            depth.depth_write_enabled = Some(false);
        }
        if k.depth_always
            && let Some(depth) = descriptor.depth_stencil.as_mut()
        {
            depth.depth_compare = Some(bevy::render::render_resource::CompareFunction::Always);
        }
        if k.depth_write
            && !k.inside
            && let Some(depth) = descriptor.depth_stencil.as_mut()
        {
            depth.depth_write_enabled = Some(true);
        }
        // Bevy's AlphaMode::Add is premultiplied blending that needs the shader to write alpha 0;
        // added light here adds whatever alpha a shape's shader writes.
        if k.blend == FxBlend::Add
            && let Some(fragment) = descriptor.fragment.as_mut()
        {
            for target in fragment.targets.iter_mut().flatten() {
                target.blend = Some(BlendState { color: BlendComponent { src_factor: BlendFactor::One, dst_factor: BlendFactor::One, operation: BlendOperation::Add }, alpha: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::One, operation: BlendOperation::Add } });
            }
        }
        Ok(())
    }
}

#[derive(Component)]
pub struct ShapeEntity(pub usize);

/// Spawns new shapes and passes each one's state to its entity and material.
#[allow(clippy::too_many_arguments)]
pub fn draw_shapes(
    mut commands: Commands,
    mut shapes: ResMut<FxShapes>,
    textures: Res<FxTextures>,
    server: Res<AssetServer>,
    time: Res<Time>,
    settings: Res<super::VfxSettings>,
    suns: Query<(&DirectionalLight, &GlobalTransform)>,
    ambient: Option<Res<GlobalAmbientLight>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ShapeMaterial>>,
    mut entities: Query<(&mut Transform, &mut Visibility, &Mesh3d, &MeshMaterial3d<ShapeMaterial>), With<ShapeEntity>>,
    mut made: Local<std::collections::HashMap<u64, Handle<Shader>>>,
) {
    let (sun_dir, sun_color) = super::render::sun(&suns);
    let ambient = super::render::ambient(ambient.as_deref());
    let globals_time = time.elapsed_secs_wrapped() % 3600.0;
    let gain = settings.brightness * super::VfxSettings::NITS_PER_UNIT;
    for (i, shape) in shapes.shapes.iter_mut().enumerate() {
        let uniform = FxUniform { params: shape.params, globals: Vec4::new(globals_time, gain, shape.opacity, shape.floor), sun_dir, sun_color, ambient, more: shape.more };
        let placed = if shape.floor == 0.0 { shape.transform } else { shape.transform.with_translation(shape.transform.translation + Vec3::Y * shape.floor) };
        let Some(entity) = shape.entity else {
            let d = &shape.desc;
            let material = ShapeMaterial {
                fx: uniform,
                noise: textures.noise.clone(),
                curl: textures.curl.clone(),
                blackbody: textures.blackbody.clone(),
                texture: shape.texture.clone(),
                texture2: shape.texture2.clone(),
                blend: d.blend,
                fragment: 0,
                vertex: 0,
                double_sided: d.double_sided,
                inside: d.inside,
                depth_write: d.depth_write,
                depth_always: d.depth_always,
                bias: d.depth_bias,
            };
            // A shader made in code is the vertex shader too when `vertex` names it.
            let mut material = material;
            // (Shapes with the same code share one shader, and so one pipeline.)
            let fragment = match &d.code {
                Some(code) => {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    std::hash::Hash::hash(&(d.shader.as_str(), code.as_str()), &mut hasher);
                    made.entry(std::hash::Hasher::finish(&hasher)).or_insert_with(|| server.add(Shader::from_wesl(code.clone(), d.shader.clone()))).clone()
                }
                None => server.load(d.shader.clone()),
            };
            material.vertex = match &d.vertex {
                Some(v) if d.code.is_some() && *v == d.shader => shader_number(fragment.clone()),
                Some(v) => shader_number(server.load(v.clone())),
                None => 0,
            };
            material.fragment = shader_number(fragment);
            let shadows = d.shadows;
            let mut entity = commands.spawn((
                    Name::new(d.name.clone()),
                    Mesh3d(meshes.add(d.mesh.clone())),
                    MeshMaterial3d(materials.add(material)),
                    placed,
                    if shape.visible { Visibility::Visible } else { Visibility::Hidden },
                    NoFrustumCulling,
                    ShapeEntity(i),
                ));
            if !shadows {
                entity.insert((NotShadowCaster, NotShadowReceiver));
            }
            let entity = entity.id();
            shape.entity = Some(entity);
            shape.mesh_changed = false;
            continue;
        };
        let Ok((mut transform, mut visibility, mesh, material)) = entities.get_mut(entity) else { continue };
        let wanted = if shape.visible { Visibility::Visible } else { Visibility::Hidden };
        if *visibility != wanted {
            *visibility = wanted;
        }
        if !shape.visible {
            continue;
        }
        if *transform != placed {
            *transform = placed;
        }
        if shape.mesh_changed {
            shape.mesh_changed = false;
            if let Some(mut m) = meshes.get_mut(&mesh.0) {
                *m = shape.desc.mesh.clone();
            }
        }
        if let Some(mut m) = materials.get_mut(&material.0) {
            m.fx = uniform;
            if m.noise != textures.noise {
                m.noise = textures.noise.clone();
                m.curl = textures.curl.clone();
                m.blackbody = textures.blackbody.clone();
            }
            if m.texture != shape.texture {
                m.texture = shape.texture.clone();
            }
            if m.texture2 != shape.texture2 {
                m.texture2 = shape.texture2.clone();
            }
        }
    }
}
