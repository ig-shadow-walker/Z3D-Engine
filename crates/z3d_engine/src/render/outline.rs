//! Outlines (`outline.width`, `outline.color`): lines where an object's edge meets what's
//! behind it, or its surface turns sharply, drawn over the lit picture of a 3D camera. They're
//! found from the depth and normal prepasses, so cameras with outlines draw those too.

use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::core_pipeline::tonemapping::tonemapping;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::ecs::error::BevyError;
use bevy::prelude::*;
use bevy::render::extract_component::{ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin, UniformComponentPlugin};
use bevy::render::render_resource::binding_types::{sampler, texture_2d, texture_depth_2d, uniform_buffer};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, CachedRenderPipelineId, Canonical, ColorTargetState, ColorWrites,
    FragmentState, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline, RenderPipelineDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, Specializer, SpecializerKey, TextureFormat, TextureSampleType, Variants,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};

/// A camera's outlines. The presets put it on 3D cameras when `outline.width` is above 0.
#[derive(Component, ExtractComponent, Clone, Copy, ShaderType, Default, Debug, PartialEq)]
#[extract_app(RenderApp)]
pub struct Outline {
    /// Linear colour; alpha is how strongly the line covers the picture.
    pub color: Vec4,
    /// x: width in pixels; y: 1 for a perspective camera, 0 for orthographic; z: the depth jump
    /// that's an edge (a share of the distance); w: the turn of the surface that's an edge
    /// (1 − the cosine of the angle).
    pub params: Vec4,
}

impl Outline {
    pub fn new(width: f32, color: Color, perspective: bool) -> Self {
        Outline {
            color: color.to_linear().to_vec4(),
            params: Vec4::new(width, if perspective { 1.0 } else { 0.0 }, 0.08, 0.4),
        }
    }
}

pub struct OutlinePlugin;

impl Plugin for OutlinePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "outline.wesl");
        app.add_plugins((ExtractComponentPlugin::<Outline>::default(), UniformComponentPlugin::<Outline>::default()));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .add_systems(RenderStartup, make_pipeline)
            .add_systems(Render, prepare_pipelines.in_set(RenderSystems::Prepare))
            // Before tonemapping, so anti-aliasing (FXAA, SMAA) smooths the lines too.
            .add_systems(Core3d, draw_outlines.in_set(Core3dSystems::PostProcess).before(tonemapping));
    }
}

#[derive(Resource)]
struct OutlinePipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    variants: Variants<RenderPipeline, ForTarget>,
}

/// Makes the pipeline for the format of the picture it draws on.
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

fn make_pipeline(mut commands: Commands, device: Res<RenderDevice>, assets: Res<AssetServer>, fullscreen: Res<FullscreenShader>) {
    let layout = BindGroupLayoutDescriptor::new(
        "z3d_outline_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                texture_depth_2d(),
                texture_2d(TextureSampleType::Float { filterable: false }),
                uniform_buffer::<Outline>(true),
            ),
        ),
    );
    let descriptor = RenderPipelineDescriptor {
        label: Some("z3d_outline_pipeline".into()),
        layout: vec![layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: load_embedded_asset!(assets.as_ref(), "outline.wesl"),
            targets: vec![Some(ColorTargetState { format: TextureFormat::Rgba8UnormSrgb, blend: None, write_mask: ColorWrites::ALL })],
            ..default()
        }),
        ..default()
    };
    commands.insert_resource(OutlinePipeline {
        layout,
        sampler: device.create_sampler(&SamplerDescriptor::default()),
        variants: Variants::new(ForTarget, descriptor),
    });
}

#[derive(Component)]
struct OutlinePipelineId(CachedRenderPipelineId);

fn prepare_pipelines(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    mut pipeline: ResMut<OutlinePipeline>,
    views: Query<(Entity, &ExtractedView), With<Outline>>,
) -> Result<(), BevyError> {
    for (entity, view) in &views {
        let id = pipeline.variants.specialize(&cache, TargetKey { format: view.target_format })?;
        commands.entity(entity).insert(OutlinePipelineId(id));
    }
    Ok(())
}

fn draw_outlines(
    view: ViewQuery<(&ViewTarget, &ViewPrepassTextures, &DynamicUniformIndex<Outline>, &OutlinePipelineId)>,
    pipeline: Res<OutlinePipeline>,
    cache: Res<PipelineCache>,
    uniforms: Res<ComponentUniforms<Outline>>,
    device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    let (target, prepass, index, id) = view.into_inner();
    let (Some(render_pipeline), Some(depth), Some(normal), Some(settings)) =
        (cache.get_render_pipeline(id.0), prepass.depth_only_view(), prepass.normal_view(), uniforms.uniforms().binding())
    else {
        return;
    };
    let post_process = target.post_process_write();
    let bind_group = device.create_bind_group(
        "z3d_outline_bind_group",
        &cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((post_process.source, &pipeline.sampler, depth, normal, settings)),
    );
    let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("z3d_outline"),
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
    pass.set_pipeline(render_pipeline);
    pass.set_bind_group(0, &bind_group, &[index.index()]);
    pass.draw(0..3, 0..1);
}
