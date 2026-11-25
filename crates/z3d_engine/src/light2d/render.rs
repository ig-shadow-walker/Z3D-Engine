//! 2D lighting's passes on lit 2D cameras: the shadow field and the light map (at the budget's
//! resolution), then the picture blended with them, before tonemapping.

use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::core_pipeline::{Core2d, Core2dSystems, FullscreenShader};
use bevy::ecs::error::BevyError;
use bevy::prelude::*;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{sampler, texture_2d, uniform_buffer};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, CachedRenderPipelineId, Canonical, ColorTargetState, ColorWrites,
    Extent3d, FragmentState, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor,
    Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, Specializer, SpecializerKey, TextureDescriptor, TextureDimension,
    TextureFormat, TextureSampleType, TextureUsages, UniformBuffer, Variants,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::texture::{CachedTexture, GpuImage, TextureCache};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};

use super::{LightUniform, LitView, OccluderUniform, Scene2d};

#[derive(ShaderType, Clone)]
struct LightingUniform {
    clip_from_world: Mat4,
    world_from_clip: Mat4,
    ambient: Vec4,
    params: Vec4,
    lights: [LightUniform; 64],
    occluders: [OccluderUniform; 256],
}

impl Default for LightingUniform {
    fn default() -> Self {
        LightingUniform {
            clip_from_world: Mat4::IDENTITY,
            world_from_clip: Mat4::IDENTITY,
            ambient: Vec4::ONE,
            params: Vec4::ZERO,
            lights: [LightUniform::default(); 64],
            occluders: [OccluderUniform::default(); 256],
        }
    }
}

pub fn build(app: &mut App) {
    embedded_asset!(app, "light2d.wesl");
    app.add_plugins((ExtractResourcePlugin::<Scene2d>::default(), ExtractComponentPlugin::<LitView>::default()));
}

pub fn finish(app: &mut App) {
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
    render_app
        .add_systems(RenderStartup, make_pipelines)
        .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
        .add_systems(Core2d, draw.in_set(Core2dSystems::EarlyPostProcess));
}

#[derive(Resource)]
struct Pipelines {
    field_layout: BindGroupLayoutDescriptor,
    light_layout: BindGroupLayoutDescriptor,
    blend_layout: BindGroupLayoutDescriptor,
    field: CachedRenderPipelineId,
    light: CachedRenderPipelineId,
    blend: Variants<RenderPipeline, ForTarget>,
    sampler: Sampler,
    /// Stands in for helper images not there (transparent black).
    blank: Option<(bevy::render::render_resource::Texture, bevy::render::render_resource::TextureView)>,
}

struct ForTarget;

#[derive(PartialEq, Eq, Hash, Clone, Copy, SpecializerKey)]
struct TargetKey {
    format: TextureFormat,
}

impl Specializer<RenderPipeline> for ForTarget {
    type Key = TargetKey;
    fn specialize(&self, key: TargetKey, descriptor: &mut RenderPipelineDescriptor) -> Result<Canonical<TargetKey>, BevyError> {
        descriptor.fragment_mut()?.set_target(0, ColorTargetState { format: key.format, blend: None, write_mask: ColorWrites::ALL });
        Ok(key)
    }
}

const FIELD_FORMAT: TextureFormat = TextureFormat::R16Float;
const LIGHT_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

fn make_pipelines(mut commands: Commands, device: Res<RenderDevice>, queue: Res<RenderQueue>, assets: Res<AssetServer>, fullscreen: Res<FullscreenShader>, cache: Res<PipelineCache>) {
    let shader = load_embedded_asset!(assets.as_ref(), "light2d.wesl");
    let filtered = || texture_2d(TextureSampleType::Float { filterable: true });
    let field_layout = BindGroupLayoutDescriptor::new("z3d_light2d_field", &BindGroupLayoutEntries::single(ShaderStages::FRAGMENT, uniform_buffer::<LightingUniform>(false)));
    let light_layout = BindGroupLayoutDescriptor::new(
        "z3d_light2d_light",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (uniform_buffer::<LightingUniform>(false), filtered(), sampler(SamplerBindingType::Filtering), filtered())),
    );
    let blend_layout = BindGroupLayoutDescriptor::new(
        "z3d_light2d_blend",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (uniform_buffer::<LightingUniform>(false), filtered(), filtered(), filtered(), sampler(SamplerBindingType::Filtering))),
    );
    let pass = |label: &'static str, entry: &'static str, layout: &BindGroupLayoutDescriptor, format: TextureFormat| RenderPipelineDescriptor {
        label: Some(label.into()),
        layout: vec![layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.clone(),
            entry_point: Some(entry.into()),
            targets: vec![Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })],
            ..default()
        }),
        ..default()
    };
    let field = cache.queue_render_pipeline(pass("z3d_light2d_field", "field", &field_layout, FIELD_FORMAT));
    let light = cache.queue_render_pipeline(pass("z3d_light2d_light", "light", &light_layout, LIGHT_FORMAT));
    let blend = Variants::new(ForTarget, pass("z3d_light2d_blend", "blend", &blend_layout, TextureFormat::Rgba8UnormSrgb));
    // A 1×1 transparent black image.
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("z3d_light2d_blank"),
        size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(texture.as_image_copy(), &[0, 0, 0, 0], bevy::render::render_resource::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: None }, Extent3d { width: 1, height: 1, depth_or_array_layers: 1 });
    let view = texture.create_view(&default());
    commands.insert_resource(Pipelines {
        field_layout,
        light_layout,
        blend_layout,
        field,
        light,
        blend,
        sampler: device.create_sampler(&SamplerDescriptor { mag_filter: bevy::render::render_resource::FilterMode::Linear, min_filter: bevy::render::render_resource::FilterMode::Linear, ..default() }),
        blank: Some((texture, view)),
    });
}

/// A lit view's light map, field, uniform and blend pipeline this frame.
#[derive(Component)]
struct Prepared {
    field: CachedTexture,
    light: CachedTexture,
    uniform: UniformBuffer<LightingUniform>,
    blend: CachedRenderPipelineId,
    has_normals: bool,
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<Pipelines>,
    mut textures: ResMut<TextureCache>,
    scene: Res<Scene2d>,
    views: Query<(Entity, &ExtractedView, &LitView)>,
) -> Result<(), BevyError> {
    for (entity, view, lit) in &views {
        let size = UVec2::new(view.viewport.z, view.viewport.w).max(UVec2::ONE);
        let small = (size.as_vec2() * lit.resolution).ceil().as_uvec2().max(UVec2::ONE);
        let texture = |format: TextureFormat, label: &'static str, textures: &mut TextureCache| {
            textures.get(
                &device,
                TextureDescriptor {
                    label: Some(label),
                    size: Extent3d { width: small.x, height: small.y, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        };
        let field = texture(FIELD_FORMAT, "z3d_light2d_field", &mut textures);
        let light = texture(LIGHT_FORMAT, "z3d_light2d_lightmap", &mut textures);

        let clip_from_world = view.clip_from_world.unwrap_or_else(|| view.clip_from_view * view.world_from_view.to_matrix().inverse());
        let mut value = LightingUniform { clip_from_world, world_from_clip: clip_from_world.inverse(), ambient: lit.ambient, ..default() };
        // The lights nearest the camera, up to the budget.
        let centre = view.world_from_view.translation().truncate();
        let mut lights: Vec<&(LightUniform, Vec2, f32)> = scene.lights.iter().collect();
        lights.sort_by(|a, b| (a.1.distance(centre) - a.0.position.w).total_cmp(&(b.1.distance(centre) - b.0.position.w)));
        let count = lights.len().min(lit.max_lights as usize).min(64);
        for (i, l) in lights.iter().take(count).enumerate() {
            value.lights[i] = l.0;
        }
        let occluders = scene.occluders.len().min(256);
        value.occluders[..occluders].copy_from_slice(&scene.occluders[..occluders]);
        value.params = Vec4::new(count as f32, occluders as f32, if lit.show_light_map { 1.0 } else { 0.0 }, if lit.normals.is_some() { 1.0 } else { 0.0 });
        let mut uniform = UniformBuffer::from(value);
        uniform.write_buffer(&device, &queue);

        let blend = pipelines.blend.specialize(&cache, TargetKey { format: view.target_format })?;
        commands.entity(entity).insert(Prepared { field, light, uniform, blend, has_normals: lit.normals.is_some() });
    }
    Ok(())
}

fn draw(view: ViewQuery<(&ViewTarget, &Prepared, &LitView)>, pipelines: Res<Pipelines>, cache: Res<PipelineCache>, images: Res<RenderAssets<GpuImage>>, device: Res<RenderDevice>, mut ctx: RenderContext) {
    let (target, prepared, lit) = view.into_inner();
    let (Some(field_pipeline), Some(light_pipeline), Some(blend_pipeline), Some(uniform), Some((_, blank))) =
        (cache.get_render_pipeline(pipelines.field), cache.get_render_pipeline(pipelines.light), cache.get_render_pipeline(prepared.blend), prepared.uniform.binding(), pipelines.blank.as_ref())
    else {
        return;
    };
    let image = |handle: &Option<Handle<Image>>| handle.as_ref().and_then(|h| images.get(h)).map(|g| &g.texture_view);
    let glow = image(&lit.glow).map(|v| &**v).unwrap_or(&**blank);
    let normals = if prepared.has_normals { image(&lit.normals).map(|v| &**v).unwrap_or(&**blank) } else { &**blank };

    let run = |label: &'static str, pipeline: &RenderPipeline, layout: &BindGroupLayoutDescriptor, entries: &[bevy::render::render_resource::BindGroupEntry<'_>], out: &bevy::render::render_resource::TextureView, ctx: &mut RenderContext| {
        let bind_group = device.create_bind_group(label, &cache.get_bind_group_layout(layout), entries);
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(RenderPassColorAttachment { view: out, depth_slice: None, resolve_target: None, ops: Operations::default() })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    };
    run("z3d_light2d_field", field_pipeline, &pipelines.field_layout, &BindGroupEntries::single(uniform.clone()), &prepared.field.default_view, &mut ctx);
    run(
        "z3d_light2d_light",
        light_pipeline,
        &pipelines.light_layout,
        &BindGroupEntries::sequential((uniform.clone(), &prepared.field.default_view, &pipelines.sampler, normals)),
        &prepared.light.default_view,
        &mut ctx,
    );
    let post = target.post_process_write();
    run(
        "z3d_light2d_blend",
        blend_pipeline,
        &pipelines.blend_layout,
        &BindGroupEntries::sequential((uniform, post.source, &prepared.light.default_view, glow, &pipelines.sampler)),
        post.destination,
        &mut ctx,
    );
}
