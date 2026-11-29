//! The look's surface lighting (`shading`): every mesh's [`StandardMaterial`] is drawn by a
//! [`LookMaterial`] made from it, whose shader is the look's surface shader (a built-in style
//! such as `"toon"`, or the game's own WGSL file) put together with the engine's part, which
//! reads Bevy's lighting and shadows. With `shading = "standard"` meshes keep their materials.
//!
//! The mesh's own material stays its material: it's kept on the mesh in [`ShadedOf`], and
//! changes to it (`Assets<StandardMaterial>`) show at once. Giving a mesh a new
//! `MeshMaterial3d<StandardMaterial>` works as anywhere else; it's taken over the same way.
//! When the look goes back to standard lighting, every mesh gets its material back.

use std::collections::HashMap;

use bevy::asset::uuid_handle;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::{Shader, ShaderRef};
use z3d_presets::effects::{ShaderSource, Shading};
use z3d_presets::shader::{self, HELPERS, MAX_PARAMS, Param, SURFACE_STRUCT};

use super::RenderPresets;
use super::looks::{LookText, ShaderFiles};

/// A StandardMaterial lit by the look's surface shader.
pub type LookMaterial = ExtendedMaterial<StandardMaterial, LookSurface>;

/// The look's surface shader's values, on top of a [`StandardMaterial`].
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct LookSurface {
    #[uniform(100)]
    pub uniform: SurfaceUniform,
}

/// What every [`LookSurface`] gives its shader.
#[derive(ShaderType, Reflect, Debug, Clone, Copy, Default, PartialEq)]
pub struct SurfaceUniform {
    /// z: the game's time in seconds.
    pub frame: Vec4,
    pub values: [Vec4; MAX_PARAMS],
}

/// The surface shader every [`LookMaterial`] uses; the engine puts the look's into it.
const SURFACE_SHADER: Handle<Shader> = uuid_handle!("6d1f0f4e-2b0a-4a3e-9d6c-5f1b7c0e3a21");

impl MaterialExtension for LookSurface {
    fn fragment_shader() -> ShaderRef {
        SURFACE_SHADER.into()
    }

    fn deferred_fragment_shader() -> ShaderRef {
        SURFACE_SHADER.into()
    }
}

/// The material a mesh has, while the look's surface shader draws it with a [`LookMaterial`].
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
pub struct ShadedOf(pub Handle<StandardMaterial>);

/// The surface lighting in use and the materials made for it.
#[derive(Resource, Default)]
struct Shaded {
    /// The look material made for each StandardMaterial, so meshes sharing one share the other.
    made: HashMap<AssetId<StandardMaterial>, Handle<LookMaterial>>,
    /// The shader in the materials now: where it came from and the file's version.
    shader: Option<(ShaderSource, u64)>,
    params: Vec<Param>,
    /// Whether its code reads `frame.time` (then the materials get the time every frame).
    timed: bool,
    uniform: SurfaceUniform,
    /// The last shader that failed, so the mistake is said once.
    failed: Option<(ShaderSource, u64)>,
}

pub struct SurfacePlugin;

impl Plugin for SurfacePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((MaterialPlugin::<LookMaterial>::default(), super::textures::MaterialTexturesPlugin::<LookMaterial>::default()))
            .register_type::<ShadedOf>()
            .init_resource::<Shaded>()
            .add_systems(PostUpdate, (keep_shader, (give_back, take_over, follow_changes, keep_values)).chain());
    }
}

/// The engine's part around a surface shader's code: Bevy's lighting in, `shade` called, its
/// colour out (with fog and the like after it).
fn compose(code: &str, params: &[Param]) -> String {
    let mut source = String::from(
        r#"// z3d surface lighting: the engine's part. The look's surface shader follows it.
import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::alpha_discard,
};

@if(PREPASS_PIPELINE)
import bevy_pbr::{
    prepass::io::{VertexOutput, FragmentOutput},
    deferred::functions::deferred_output,
};
@else
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_view_bindings::view,
};

struct Z3dSurfaceUniform {
    frame: vec4<f32>,
    values: array<vec4<f32>, 16>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> z3d_surface: Z3dSurfaceUniform;
"#,
    );
    source.push_str(SURFACE_STRUCT);
    source.push_str(HELPERS);
    source.push_str("\n// ---- the look's surface shader ----\n");
    source.push_str(code);
    source.push_str("\n// ---- the engine's part ----\n");
    if !params.is_empty() {
        source.push_str("var<private> params: Params;\n");
    }
    let light = if code.contains("light") {
        "    var white = pbr_input;
    white.material.base_color = vec4<f32>(1.0, 1.0, 1.0, base.a);
    white.material.emissive = vec4<f32>(0.0);
    light = apply_pbr_lighting(white).rgb;
"
    } else {
        ""
    };
    source.push_str(&format!(
        r#"
@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {{
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );

    var out: FragmentOutput;
@if(PREPASS_PIPELINE) {{
    out = deferred_output(in, pbr_input);
}} @else {{
    frame = Frame(view.viewport.zw, z3d_surface.frame.z);
{params}    let base = pbr_input.material.base_color;
    let emissive = pbr_input.material.emissive;
    // The light reaching the surface, as on a white surface without glow.
    var light = vec3<f32>(1.0);
{light}    var uv = vec2<f32>(0.0);
    @if(VERTEX_UVS_A) {{
        uv = in.uv;
    }}
    let glow = emissive.rgb * mix(1.0, view.exposure, emissive.a);
    out.color = shade(Surface(base, glow, light, pbr_input.N, pbr_input.V, pbr_input.world_position.xyz, uv, in.position.xy));
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
}}
    return out;
}}
"#,
        params = shader::fill_params(params, "z3d_surface.values"),
    ));
    source
}

/// Puts the look's surface shader into the materials' shader when the look (or its file)
/// changes, and works out its values.
#[allow(clippy::too_many_arguments)]
fn keep_shader(
    presets: Res<RenderPresets>,
    mut shaded: ResMut<Shaded>,
    mut files: ResMut<ShaderFiles>,
    texts: Res<Assets<LookText>>,
    assets: Res<AssetServer>,
    mut shaders: ResMut<Assets<Shader>>,
    time: Res<Time>,
) {
    let resolved = presets.resolved();
    let source = match &resolved.shading {
        Shading::Standard => {
            shaded.shader = None;
            return;
        }
        Shading::Shader(source) => source.clone(),
    };
    let (code, version) = match &source {
        ShaderSource::Builtin(_, code) => (code.to_string(), 0),
        ShaderSource::File(path) => match files.text(path, &assets, &texts) {
            Some(text) => (text.to_string(), files.version(path)),
            None => return,
        },
    };
    let wanted = (source.clone(), version);
    if shaded.shader.as_ref() != Some(&wanted) && shaded.failed.as_ref() != Some(&wanted) {
        let params = match &source {
            ShaderSource::Builtin(key, _) => Ok(z3d_presets::effects::builtin_params(key).to_vec()),
            ShaderSource::File(path) => shader::check_surface(&code).map_err(|e| {
                crate::scene::report_file_error(path, e.line, e.column, &e.message);
                format!("assets/{path}: {e}")
            }),
        };
        match params {
            Ok(params) => {
                if let ShaderSource::File(path) = &source {
                    crate::scene::report_file_loaded(path);
                }
                let _ = shaders.insert(SURFACE_SHADER.id(), Shader::from_wesl(compose(&code, &params), "embedded://z3d_engine/render/look_surface.wesl"));
                shaded.timed = code.contains("frame.time");
                shaded.params = params;
                shaded.shader = Some(wanted);
                shaded.failed = None;
            }
            Err(error) => {
                error!("{error}");
                shaded.failed = Some(wanted);
                return;
            }
        }
    }
    if shaded.shader.is_none() {
        return;
    }
    let values = shaded_values(&presets, &source, &shaded.params);
    let frame = Vec4::new(0.0, 0.0, if shaded.timed { time.elapsed_secs_wrapped() } else { 0.0 }, 0.0);
    let uniform = SurfaceUniform { frame, values };
    if shaded.uniform != uniform {
        shaded.uniform = uniform;
    }
}

fn shaded_values(presets: &RenderPresets, source: &ShaderSource, params: &[Param]) -> [Vec4; MAX_PARAMS] {
    let values = z3d_presets::effects::surface_values(presets.settings(), source);
    match shader::pack(params, &values, "surface", &[]) {
        Ok((slots, _)) => slots.map(Vec4::from_array),
        Err(error) => {
            warn!("{error}");
            [Vec4::ZERO; MAX_PARAMS]
        }
    }
}

/// Standard lighting again: every mesh gets its own material back.
fn give_back(mut commands: Commands, mut shaded: ResMut<Shaded>, meshes: Query<(Entity, &ShadedOf)>) {
    if shaded.shader.is_some() || shaded.made.is_empty() && meshes.is_empty() {
        return;
    }
    for (entity, own) in &meshes {
        commands.entity(entity).remove::<(MeshMaterial3d<LookMaterial>, ShadedOf)>().insert(MeshMaterial3d(own.0.clone()));
    }
    shaded.made.clear();
}

/// Draws meshes given a StandardMaterial with the look's surface shader instead.
#[allow(clippy::type_complexity)]
fn take_over(
    mut commands: Commands,
    mut shaded: ResMut<Shaded>,
    changed: Query<(Entity, &MeshMaterial3d<StandardMaterial>), Changed<MeshMaterial3d<StandardMaterial>>>,
    all: Query<(Entity, &MeshMaterial3d<StandardMaterial>)>,
    standard: Res<Assets<StandardMaterial>>,
    mut looks: ResMut<Assets<LookMaterial>>,
    mut was_on: Local<bool>,
) {
    let on = shaded.shader.is_some();
    // Just switched on: every mesh, not only new ones.
    let every = on && !*was_on;
    *was_on = on;
    if !on {
        return;
    }
    let uniform = shaded.uniform;
    let meshes: Vec<(Entity, Handle<StandardMaterial>)> =
        if every { all.iter().map(|(e, m)| (e, m.0.clone())).collect() } else { changed.iter().map(|(e, m)| (e, m.0.clone())).collect() };
    for (entity, material) in meshes {
        let handle = shaded
            .made
            .entry(material.id())
            .or_insert_with(|| {
                // Not loaded yet: it's filled in when it is (follow_changes).
                let base = standard.get(&material).cloned().unwrap_or_default();
                looks.add(LookMaterial { base, extension: LookSurface { uniform } })
            })
            .clone();
        commands.entity(entity).remove::<MeshMaterial3d<StandardMaterial>>().insert((MeshMaterial3d(handle), ShadedOf(material)));
    }
}

/// Changes to a StandardMaterial show in its look version.
fn follow_changes(
    mut events: MessageReader<AssetEvent<StandardMaterial>>,
    standard: Res<Assets<StandardMaterial>>,
    mut looks: ResMut<Assets<LookMaterial>>,
    mut shaded: ResMut<Shaded>,
) {
    for event in events.read() {
        match *event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                if let (Some(handle), Some(base)) = (shaded.made.get(&id), standard.get(id))
                    && let Some(mut material) = looks.get_mut(handle)
                {
                    material.base = base.clone();
                }
            }
            AssetEvent::Removed { id } => {
                shaded.made.remove(&id);
            }
            _ => {}
        }
    }
}

/// New values (a setting changed, or time passed for a shader that reads it): every look
/// material follows.
fn keep_values(shaded: Res<Shaded>, mut looks: ResMut<Assets<LookMaterial>>, mut last: Local<SurfaceUniform>) {
    if shaded.uniform == *last {
        return;
    }
    *last = shaded.uniform;
    for handle in shaded.made.values() {
        if let Some(mut material) = looks.get_mut(handle) {
            material.extension.uniform = shaded.uniform;
        }
    }
}
