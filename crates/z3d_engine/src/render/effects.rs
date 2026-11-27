//! The look's image effects (`effects` and `[effect.<name>]`, see
//! [`z3d_presets::effects`]): full-screen passes over each game camera's picture, in order,
//! each a WGSL shader (a built-in one, or a file in `assets/`) with its values.
//!
//! Effects at the `scene` stage run before tonemapping and anti-aliasing, those at the `screen`
//! stage after them, in 2D and 3D cameras alike. An effect that reads depth or normals has the
//! camera draw them (3D cameras without MSAA; on others its depth is 0).

use std::collections::{HashMap, HashSet};

use bevy::anti_alias::fxaa::fxaa;
use bevy::anti_alias::smaa::smaa;
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass, ViewPrepassTextures};
use bevy::core_pipeline::tonemapping::tonemapping;
use bevy::core_pipeline::{Core2d, Core2dSystems, Core3d, Core3dSystems, FullscreenShader};
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_resource::binding_types::{sampler, texture_2d, texture_depth_2d, uniform_buffer};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, CachedRenderPipelineId, ColorTargetState, ColorWrites, DynamicUniformBuffer,
    FragmentState, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, TextureFormat, TextureSampleType,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;
use z3d_presets::effects::ShaderSource;
use z3d_presets::shader::{self, MAX_PARAMS, Param};
use z3d_presets::Stage;

use super::looks::{LookText, ShaderFiles};
use super::{GameCamera, RenderPresets};

/// The image effects a camera draws, from the look's settings (and copied to the render world).
#[derive(Component, ExtractComponent, Clone, Default, Debug, PartialEq)]
#[extract_app(RenderApp)]
pub struct LookEffects {
    pub passes: Vec<EffectPass>,
}

/// One image effect on one camera.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectPass {
    /// Its name in the look's `effects`.
    pub name: String,
    pub shader: Handle<Shader>,
    pub stage: Stage,
    /// Whether it reads the camera's depth and normals.
    pub prepass: bool,
    pub values: [Vec4; MAX_PARAMS],
    pub perspective: bool,
    pub time: f32,
}

/// Values the game's code gives the look's image effects while it runs, over the look's own:
/// a shockwave's centre and strength, a hit flash fading out, a vignette that tightens with
/// low health. Set them in the frames they change:
///
/// ```ignore
/// fn flash(mut values: ResMut<EffectValues>, hit: Res<HitFlash>) {
///     values.set("flash", "strength", hit.left / hit.length);
///     values.set("shockwave", "center", Vec2::new(0.5, 0.4));
/// }
/// ```
///
/// They aren't render settings: nothing saves them, `z3d look save` leaves them out, and
/// `z3d render` doesn't show them as changes. A value the effect's shader doesn't take, or an
/// effect the look doesn't have (once its file is read), is left out with a warning (once).
#[derive(Resource, Default, Debug, Clone)]
pub struct EffectValues {
    effects: HashMap<String, toml::Table>,
}

/// A number, or 2, 3 or 4 of them, for an effect's value (an `f32`, `vec2`, `vec3` or `vec4`
/// in its shader). Colours give their linear red, green, blue and alpha.
pub struct EffectValue(Vec<f32>);

impl From<f32> for EffectValue {
    fn from(value: f32) -> Self {
        EffectValue(vec![value])
    }
}
impl From<Vec2> for EffectValue {
    fn from(value: Vec2) -> Self {
        EffectValue(value.to_array().to_vec())
    }
}
impl From<Vec3> for EffectValue {
    fn from(value: Vec3) -> Self {
        EffectValue(value.to_array().to_vec())
    }
}
impl From<Vec4> for EffectValue {
    fn from(value: Vec4) -> Self {
        EffectValue(value.to_array().to_vec())
    }
}
impl From<Color> for EffectValue {
    fn from(value: Color) -> Self {
        EffectValue(value.to_linear().to_f32_array().to_vec())
    }
}

impl EffectValues {
    /// Gives `effect` (its name in the look's `effects`) the value `value` until it's set
    /// again or cleared.
    pub fn set(&mut self, effect: &str, value: &str, to: impl Into<EffectValue>) {
        let numbers = to.into().0;
        let toml_value = match numbers.as_slice() {
            [one] => toml::Value::Float(*one as f64),
            many => toml::Value::Array(many.iter().map(|n| toml::Value::Float(*n as f64)).collect()),
        };
        self.effects.entry(effect.to_string()).or_default().insert(value.to_string(), toml_value);
    }

    /// What `effect`'s `value` was set to, if it was.
    pub fn get(&self, effect: &str, value: &str) -> Option<Vec<f32>> {
        let value = self.effects.get(effect)?.get(value)?;
        shader::numbers(value)
    }

    /// Goes back to the look's values for `effect`.
    pub fn clear(&mut self, effect: &str) {
        self.effects.remove(effect);
    }

    /// Goes back to the look's values for every effect.
    pub fn clear_all(&mut self) {
        self.effects.clear();
    }
}

/// Marks a camera whose effects read depth and normals, so the presets keep its prepasses.
#[derive(Component)]
pub(crate) struct EffectsReadDepth;

/// The GPU shaders made from effect code: one for each code and whether it reads depth.
#[derive(Resource, Default)]
struct EffectShaders {
    made: HashMap<(ShaderSource, bool), Made>,
}

struct Made {
    /// The file's version it was made from (0 for built-in ones).
    version: u64,
    result: Result<(Handle<Shader>, Vec<Param>, bool), String>,
}

pub struct EffectsPlugin;

impl Plugin for EffectsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EffectShaders>()
            .init_resource::<EffectValues>()
            .add_plugins(ExtractComponentPlugin::<LookEffects>::default())
            .add_systems(PostUpdate, update_effects.after(super::apply_to_cameras));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .init_resource::<EffectUniforms>()
            .add_systems(RenderStartup, make_layouts)
            .add_systems(Render, prepare_effects.in_set(RenderSystems::Prepare))
            .add_systems(Core3d, draw_scene_effects.in_set(Core3dSystems::PostProcess).before(tonemapping))
            .add_systems(Core3d, draw_screen_effects.in_set(Core3dSystems::PostProcess).after(fxaa).after(smaa))
            .add_systems(Core2d, draw_scene_effects.in_set(Core2dSystems::PostProcess).before(tonemapping))
            .add_systems(Core2d, draw_screen_effects.in_set(Core2dSystems::PostProcess).after(fxaa).after(smaa));
    }
}

/// The effect's GPU shader, made (or made again, after its file changed) as needed. Mistakes
/// are logged once per version of the file, and the effect is left out until it's fixed.
fn shader_for(
    made: &mut EffectShaders,
    source: &ShaderSource,
    code: &str,
    version: u64,
    prepass: bool,
    shaders: &mut Assets<Shader>,
) -> Result<(Handle<Shader>, Vec<Param>, bool), String> {
    let key = (source.clone(), prepass);
    if let Some(found) = made.made.get(&key)
        && found.version == version
    {
        return found.result.clone();
    }
    let result = (|| {
        let params = match source {
            // Built-in shaders are checked by z3d's own tests.
            ShaderSource::Builtin(key, _) => z3d_presets::effects::builtin_params(key).to_vec(),
            ShaderSource::File(path) => {
                let params = shader::check_effect(code).map_err(|e| {
                    crate::scene::report_file_error(path, e.line, e.column, &e.message);
                    format!("assets/{path}: {e}")
                })?;
                crate::scene::report_file_loaded(path);
                params
            }
        };
        let composed = shader::compose_effect(code, &params, prepass);
        let name = match source {
            ShaderSource::Builtin(key, _) => format!("z3d_effect_{key}{}.wgsl", if prepass { "_depth" } else { "" }),
            ShaderSource::File(path) => format!("{path}{}", if prepass { " (with depth)" } else { "" }),
        };
        let shader = Shader::from_wgsl(composed.source, name);
        // The same handle keeps its pipelines' place; a new version replaces the shader in it.
        let handle = match made.made.get(&key).and_then(|m| m.result.as_ref().ok()) {
            Some((handle, _, _)) => {
                let _ = shaders.insert(handle.id(), shader);
                handle.clone()
            }
            None => shaders.add(shader),
        };
        Ok((handle, params, shader::reads_depth(code)))
    })();
    if let Err(error) = &result {
        error!("{error}");
    }
    made.made.insert(key, Made { version, result: result.clone() });
    result
}

/// The values a shader takes, such as `strength (f32), center (vec2<f32>)`.
fn describe_params(params: &[Param]) -> String {
    if params.is_empty() {
        return "no values".into();
    }
    params.iter().map(|p| format!("{} ({})", p.name, p.ty.wgsl())).collect::<Vec<_>>().join(", ")
}

/// Gives each game camera the effects of the settings in effect, with their values.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_effects(
    mut commands: Commands,
    presets: Res<RenderPresets>,
    code_values: Res<EffectValues>,
    time: Res<Time>,
    mut made: ResMut<EffectShaders>,
    mut files: ResMut<ShaderFiles>,
    texts: Res<Assets<LookText>>,
    assets: Res<AssetServer>,
    mut shaders: ResMut<Assets<Shader>>,
    mut cameras: Query<(Entity, Has<Camera3d>, Option<&Msaa>, Option<&Projection>, Option<&mut LookEffects>, Has<EffectsReadDepth>), GameCamera>,
    mut warned: Local<HashSet<String>>,
) {
    let setups = &presets.resolved().effects;
    // Each effect's shader and values, once for every camera.
    struct Ready {
        name: String,
        stage: Stage,
        reads_depth: bool,
        values: [Vec4; MAX_PARAMS],
        plain: Handle<Shader>,
        source: ShaderSource,
        code: String,
        version: u64,
    }
    let mut ready: Vec<Ready> = Vec::new();
    for setup in setups {
        let (code, version) = match &setup.shader {
            ShaderSource::Builtin(_, code) => (code.to_string(), 0),
            ShaderSource::File(path) => match files.text(path, &assets, &texts) {
                Some(text) => (text.to_string(), files.version(path)),
                None => continue,
            },
        };
        let Ok((plain, params, reads_depth)) = shader_for(&mut made, &setup.shader, &code, version, false, &mut shaders) else {
            continue;
        };
        let owner = format!("effect.{}", setup.name);
        // The game's code's values over the look's: only values the shader takes, as many
        // numbers as it takes.
        let mut given = setup.values.clone();
        for (key, value) in code_values.effects.get(&setup.name).into_iter().flatten() {
            let fits = params.iter().find(|p| &p.name == key).map(|p| shader::numbers(value).is_some_and(|n| n.len() == p.ty.len()));
            match fits {
                Some(true) => {
                    given.insert(key.clone(), value.clone());
                }
                _ => {
                    let note = format!("EffectValues: {owner}.{key} = {value} doesn't fit its shader, which takes {}", describe_params(&params));
                    if warned.insert(note.clone()) {
                        warn!("{note}");
                    }
                }
            }
        }
        let values = match shader::pack(&params, &given, &owner, &[]) {
            Ok((slots, notes)) => {
                for note in notes {
                    if warned.insert(note.clone()) {
                        warn!("{note}");
                    }
                }
                slots.map(Vec4::from_array)
            }
            Err(error) => {
                if warned.insert(error.clone()) {
                    error!("{error}");
                }
                continue;
            }
        };
        ready.push(Ready { name: setup.name.clone(), stage: setup.stage, reads_depth, values, plain, source: setup.shader.clone(), code, version });
    }
    // Only once the look is read and in use: before that, its effects aren't there yet.
    let look_ready = presets.has_look() && presets.pending_look().is_none();
    for name in code_values.effects.keys().filter(|_| look_ready) {
        if !setups.iter().any(|s| &s.name == name) {
            let note = format!("EffectValues: the look has no effect `{name}`, so its values are left out");
            if warned.insert(note.clone()) {
                warn!("{note}");
            }
        }
    }
    let now = time.elapsed_secs_wrapped();
    for (entity, is_3d, msaa, projection, effects, reads_depth_now) in &mut cameras {
        let msaa_on = msaa.is_some_and(|m| *m != Msaa::Off);
        let mut passes = Vec::new();
        let mut wants_depth = false;
        for effect in &ready {
            let prepass = effect.reads_depth && is_3d;
            if prepass && msaa_on {
                let note = format!("msaa-{}", effect.name);
                if warned.insert(note) {
                    warn!(
                        "The {} effect reads depth, which doesn't work with MSAA anti-aliasing: the game draws without it (pick another anti_aliasing to have both).",
                        effect.name
                    );
                }
                continue;
            }
            let shader = if prepass {
                wants_depth = true;
                match shader_for(&mut made, &effect.source, &effect.code, effect.version, true, &mut shaders) {
                    Ok((handle, _, _)) => handle,
                    Err(_) => continue,
                }
            } else {
                effect.plain.clone()
            };
            passes.push(EffectPass {
                name: effect.name.clone(),
                shader,
                stage: effect.stage,
                prepass,
                values: effect.values,
                perspective: !matches!(projection, Some(Projection::Orthographic(_))),
                time: now,
            });
        }
        let mut camera = commands.entity(entity);
        if wants_depth && !reads_depth_now {
            camera.insert((EffectsReadDepth, DepthPrepass, NormalPrepass));
        } else if !wants_depth && reads_depth_now {
            // The presets drop the prepasses when nothing else reads them.
            camera.remove::<EffectsReadDepth>();
        }
        match (effects, passes.is_empty()) {
            (Some(_), true) => {
                camera.remove::<LookEffects>();
            }
            (None, true) => {}
            (Some(mut effects), false) => {
                if effects.passes != passes {
                    effects.passes = passes;
                }
            }
            (None, false) => {
                camera.insert(LookEffects { passes });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// The render world

/// One effect's values on the GPU.
#[derive(ShaderType, Clone, Copy, Default)]
struct EffectUniform {
    /// xy: the picture's size in pixels; z: time; w: 1 for a perspective camera.
    frame: Vec4,
    values: [Vec4; MAX_PARAMS],
}

#[derive(Resource, Default)]
struct EffectUniforms(DynamicUniformBuffer<EffectUniform>);

#[derive(Resource)]
struct EffectLayouts {
    plain: BindGroupLayoutDescriptor,
    with_depth: BindGroupLayoutDescriptor,
    sampler: Sampler,
    pipelines: HashMap<(AssetId<Shader>, TextureFormat, bool), CachedRenderPipelineId>,
}

/// A camera's effect passes this frame, in order.
#[derive(Component, Default)]
struct ViewEffectDraws {
    scene: Vec<Draw>,
    screen: Vec<Draw>,
}

struct Draw {
    pipeline: CachedRenderPipelineId,
    offset: u32,
    prepass: bool,
}

fn make_layouts(mut commands: Commands, device: Res<RenderDevice>) {
    let plain = BindGroupLayoutDescriptor::new(
        "z3d_effect_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (texture_2d(TextureSampleType::Float { filterable: true }), sampler(SamplerBindingType::Filtering), uniform_buffer::<EffectUniform>(true)),
        ),
    );
    let with_depth = BindGroupLayoutDescriptor::new(
        "z3d_effect_depth_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<EffectUniform>(true),
                texture_depth_2d(),
                texture_2d(TextureSampleType::Float { filterable: false }),
            ),
        ),
    );
    commands.insert_resource(EffectLayouts { plain, with_depth, sampler: device.create_sampler(&SamplerDescriptor::default()), pipelines: HashMap::new() });
}

#[allow(clippy::too_many_arguments)]
fn prepare_effects(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    mut layouts: ResMut<EffectLayouts>,
    fullscreen: Res<FullscreenShader>,
    mut uniforms: ResMut<EffectUniforms>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    views: Query<(Entity, &ExtractedView, &LookEffects)>,
    stale: Query<Entity, (With<ViewEffectDraws>, Without<LookEffects>)>,
) {
    for entity in &stale {
        commands.entity(entity).remove::<ViewEffectDraws>();
    }
    uniforms.0.clear();
    for (entity, view, effects) in &views {
        let mut draws = ViewEffectDraws::default();
        let size = view.viewport.zw().as_vec2();
        for pass in &effects.passes {
            let key = (pass.shader.id(), view.target_format, pass.prepass);
            let layout = if pass.prepass { layouts.with_depth.clone() } else { layouts.plain.clone() };
            let pipeline = *layouts.pipelines.entry(key).or_insert_with(|| {
                cache.queue_render_pipeline(RenderPipelineDescriptor {
                    label: Some(format!("z3d_effect_{}", pass.name).into()),
                    layout: vec![layout],
                    vertex: fullscreen.to_vertex_state(),
                    fragment: Some(FragmentState {
                        shader: pass.shader.clone(),
                        entry_point: Some("z3d_fragment".into()),
                        targets: vec![Some(ColorTargetState { format: view.target_format, blend: None, write_mask: ColorWrites::ALL })],
                        ..default()
                    }),
                    ..default()
                })
            });
            let offset = uniforms.0.push(&EffectUniform {
                frame: Vec4::new(size.x, size.y, pass.time, if pass.perspective { 1.0 } else { 0.0 }),
                values: pass.values,
            });
            let draw = Draw { pipeline, offset, prepass: pass.prepass };
            match pass.stage {
                Stage::Scene => draws.scene.push(draw),
                Stage::Screen => draws.screen.push(draw),
            }
        }
        commands.entity(entity).insert(draws);
    }
    uniforms.0.write_buffer(&device, &queue);
}

fn draw_scene_effects(
    view: ViewQuery<(&ViewTarget, &ViewEffectDraws, Option<&ViewPrepassTextures>)>,
    layouts: Res<EffectLayouts>,
    cache: Res<PipelineCache>,
    uniforms: Res<EffectUniforms>,
    device: Res<RenderDevice>,
    ctx: RenderContext,
) {
    let (target, draws, prepass) = view.into_inner();
    draw(&draws.scene, target, prepass, &layouts, &cache, &uniforms, &device, ctx);
}

fn draw_screen_effects(
    view: ViewQuery<(&ViewTarget, &ViewEffectDraws, Option<&ViewPrepassTextures>)>,
    layouts: Res<EffectLayouts>,
    cache: Res<PipelineCache>,
    uniforms: Res<EffectUniforms>,
    device: Res<RenderDevice>,
    ctx: RenderContext,
) {
    let (target, draws, prepass) = view.into_inner();
    draw(&draws.screen, target, prepass, &layouts, &cache, &uniforms, &device, ctx);
}

#[allow(clippy::too_many_arguments)]
fn draw(
    draws: &[Draw],
    target: &ViewTarget,
    prepass: Option<&ViewPrepassTextures>,
    layouts: &EffectLayouts,
    cache: &PipelineCache,
    uniforms: &EffectUniforms,
    device: &RenderDevice,
    mut ctx: RenderContext<'_, '_>,
) {
    let Some(binding) = uniforms.0.binding() else { return };
    for draw in draws {
        // Still being compiled (or failed): the picture goes on without it.
        let Some(pipeline) = cache.get_render_pipeline(draw.pipeline) else { continue };
        let depth = prepass.and_then(|p| p.depth_only_view().zip(p.normal_view()));
        if draw.prepass && depth.is_none() {
            continue;
        }
        let post_process = target.post_process_write();
        let bind_group = match depth {
            Some((depth, normals)) if draw.prepass => device.create_bind_group(
                "z3d_effect_bind_group",
                &cache.get_bind_group_layout(&layouts.with_depth),
                &BindGroupEntries::sequential((post_process.source, &layouts.sampler, binding.clone(), depth, normals)),
            ),
            _ => device.create_bind_group(
                "z3d_effect_bind_group",
                &cache.get_bind_group_layout(&layouts.plain),
                &BindGroupEntries::sequential((post_process.source, &layouts.sampler, binding.clone())),
            ),
        };
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("z3d_effect"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post_process.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[draw.offset]);
        pass.draw(0..3, 0..1);
    }
}
