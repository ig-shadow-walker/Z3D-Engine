//! The terrain's material: Bevy's StandardMaterial (so the terrain gets the engine's lighting,
//! shadows and fog) extended with Terrain3D's shader, `terrain.wesl`, and the maps as texture
//! arrays, one layer per region.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `terrain_3d_material.cpp`'s uniforms and
//! `Terrain3DData::update_maps`.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
};
use bevy::shader::ShaderRef;

use super::data::TerrainData;
use super::settings::MaterialSettings;

pub const SHADER: &str = "embedded://z3d_engine/terrain/terrain.wesl";

/// The terrain's material.
pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainExtension>;

/// One ground texture's settings for the shader.
#[derive(ShaderType, Reflect, Debug, Clone, Copy, Default, PartialEq)]
pub struct TextureParams {
    /// rgb: albedo tint.
    pub color: Vec4,
    /// normal depth, AO strength, AO light affect, roughness modifier.
    pub params: Vec4,
    /// UV scale, detiling rotation, detiling shift.
    pub scale: Vec4,
}

/// What the shader is given (Terrain3D's uniforms, packed in vec4s).
#[derive(ShaderType, Reflect, Debug, Clone, PartialEq)]
pub struct TerrainUniform {
    /// xyz: the clipmap's target (the camera).
    pub target_pos: Vec4,
    /// vertex spacing, vertex density, region size, region texel size.
    pub grid: Vec4,
    /// mesh size, subdivisions, cull margin, -.
    pub mesh: Vec4,
    /// background mode, feature bits, debug view, overlay bits.
    pub modes: UVec4,
    /// blend sharpness, distant normal scale, flat terrain normals, texture count.
    pub general: Vec4,
    /// bias distance, mipmap bias, depth blur, -.
    pub mips: Vec4,
    /// ground level, region blend.
    pub flat: Vec4,
    /// auto slope, auto height reduction, auto base, auto overlay.
    pub auto_shader: Vec4,
    /// dual scale texture, reduction, tri reduction, far.
    pub dual: Vec4,
    /// dual scale near.
    pub dual2: Vec4,
    /// rgb: macro variation 1; a: macro variation slope.
    pub macro1: Vec4,
    /// rgb: macro variation 2; a: noise 1 scale.
    pub macro2: Vec4,
    /// noise 1 angle, noise 1 offset (xy), noise 2 scale.
    pub macro3: Vec4,
    /// world noise: max octaves, min octaves, LOD distance, scale.
    pub noise1: Vec4,
    /// world noise: height; offset xyz in noise3.
    pub noise2: Vec4,
    pub noise3: Vec4,
    /// xyz: towards the sun.
    pub light: Vec4,
    /// heightmap view black and white heights, slope overlay low and high angles.
    pub debug1: Vec4,
    /// contour interval.
    pub debug2: Vec4,
    pub textures: [TextureParams; 32],
    /// The region map, four entries per vec4: region id + 1, or 0.
    pub region_map: [IVec4; 256],
}

impl Default for TerrainUniform {
    fn default() -> Self {
        TerrainUniform {
            target_pos: Vec4::ZERO,
            grid: Vec4::new(1.0, 1.0, 256.0, 1.0 / 256.0),
            mesh: Vec4::new(48.0, 1.0, 0.0, 0.0),
            modes: UVec4::ZERO,
            general: Vec4::ZERO,
            mips: Vec4::ZERO,
            flat: Vec4::ZERO,
            auto_shader: Vec4::ZERO,
            dual: Vec4::ZERO,
            dual2: Vec4::ZERO,
            macro1: Vec4::ONE,
            macro2: Vec4::ONE,
            macro3: Vec4::ZERO,
            noise1: Vec4::ZERO,
            noise2: Vec4::ZERO,
            noise3: Vec4::ZERO,
            light: Vec4::new(0.0, 1.0, 0.0, 0.0),
            debug1: Vec4::ZERO,
            debug2: Vec4::ZERO,
            textures: [TextureParams::default(); 32],
            region_map: [IVec4::ZERO; 256],
        }
    }
}

// Feature bits in modes.y (the shader's twin constants).
pub const FEATURE_AUTO_SHADER: u32 = 1;
pub const FEATURE_DUAL_SCALING: u32 = 2;
pub const FEATURE_MACRO_VARIATION: u32 = 4;
pub const FEATURE_PROJECTION: u32 = 8;
pub const FEATURE_FILTER_LINEAR: u32 = 16;
// Overlay bits in modes.w.
pub const OVERLAY_VERTEX_GRID: u32 = 1;
pub const OVERLAY_CONTOURS: u32 = 2;
pub const OVERLAY_SLOPE: u32 = 4;
pub const OVERLAY_REGION_GRID: u32 = 8;

impl TerrainUniform {
    /// The uniform for a terrain's settings and regions.
    pub fn from_data(data: &TerrainData, texture_count: usize) -> Self {
        let s = &data.settings;
        let m: &MaterialSettings = &s.material;
        let mut u = TerrainUniform {
            grid: Vec4::new(s.vertex_spacing, 1.0 / s.vertex_spacing, s.region_size as f32, 1.0 / s.region_size as f32),
            mesh: Vec4::new(s.mesh.size as f32, 1.0, s.mesh.cull_margin, 0.0),
            ..Default::default()
        };
        let mut features = 0;
        for (on, bit) in [(m.auto_shader, FEATURE_AUTO_SHADER), (m.dual_scaling, FEATURE_DUAL_SCALING), (m.macro_variation, FEATURE_MACRO_VARIATION), (m.projection, FEATURE_PROJECTION), (m.texture_filtering.linear(), FEATURE_FILTER_LINEAR)] {
            if on {
                features |= bit;
            }
        }
        let mut overlays = 0;
        for (on, bit) in [(m.show_vertex_grid, OVERLAY_VERTEX_GRID), (m.show_contours, OVERLAY_CONTOURS), (m.show_slope, OVERLAY_SLOPE), (m.show_region_grid, OVERLAY_REGION_GRID)] {
            if on {
                overlays |= bit;
            }
        }
        u.modes = UVec4::new(m.world_background.shader_mode(), features, m.debug_view.shader_value(), overlays);
        u.general = Vec4::new(m.blend_sharpness, m.distant_normal_scale, if m.flat_terrain_normals { 1.0 } else { 0.0 }, texture_count as f32);
        u.mips = Vec4::new(m.bias_distance, m.mipmap_bias, m.depth_blur, 0.0);
        u.flat = Vec4::new(m.ground_level, m.region_blend.clamp(0.001, 1.0), 0.0, 0.0);
        u.auto_shader = Vec4::new(m.auto_slope, m.auto_height_reduction, m.auto_base_texture.min(31) as f32, m.auto_overlay_texture.min(31) as f32);
        u.dual = Vec4::new(m.dual_scale_texture.min(31) as f32, m.dual_scale_reduction, m.tri_scale_reduction, m.dual_scale_far);
        u.dual2 = Vec4::new(m.dual_scale_near, 0.0, 0.0, 0.0);
        u.macro1 = Vec3::from(m.macro_variation1).extend(m.macro_variation_slope);
        u.macro2 = Vec3::from(m.macro_variation2).extend(m.noise1_scale);
        u.macro3 = Vec4::new(m.noise1_angle, m.noise1_offset[0], m.noise1_offset[1], m.noise2_scale);
        u.noise1 = Vec4::new(m.world_noise_max_octaves as f32, m.world_noise_min_octaves as f32, m.world_noise_lod_distance, m.world_noise_scale);
        u.noise2 = Vec4::new(m.world_noise_height, 0.0, 0.0, 0.0);
        u.noise3 = Vec3::from(m.world_noise_offset).extend(0.0);
        u.debug1 = Vec4::new(m.heightmap_black_height, m.heightmap_white_height, m.slope_angle_low, m.slope_angle_high);
        u.debug2 = Vec4::new(m.contour_interval, 0.0, 0.0, 0.0);
        for (i, t) in s.textures.iter().take(32).enumerate() {
            u.textures[i] = TextureParams {
                color: Vec4::from(t.albedo_color),
                params: Vec4::new(t.normal_depth, t.ao_strength.clamp(0.0, 1.0), t.ao_light_affect, t.roughness),
                scale: Vec4::new(t.uv_scale, t.detiling_rotation, t.detiling_shift, 0.0),
            };
        }
        if s.textures.is_empty() {
            // z3d's procedural set: the same settings for each.
            for t in u.textures.iter_mut().take(4) {
                *t = TextureParams { color: Vec4::ONE, params: Vec4::new(1.0, 0.5, 0.0, 0.0), scale: Vec4::new(0.1, 0.0, 0.0, 0.0) };
            }
        }
        for (i, v) in data.region_map().iter().enumerate() {
            u.region_map[i / 4][i % 4] = *v;
        }
        u
    }
}

/// Terrain3D's shader on top of the StandardMaterial: the maps, the ground textures and the
/// noise.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct TerrainExtension {
    #[uniform(100)]
    pub uniform: TerrainUniform,
    /// Heights, one layer per region (R32Float, read texel by texel).
    #[texture(101, dimension = "2d_array", sample_type = "float", filterable = false)]
    pub height_maps: Handle<Image>,
    /// Control pixels, one layer per region (R32Uint).
    #[texture(102, dimension = "2d_array", sample_type = "u_int")]
    pub control_maps: Handle<Image>,
    /// Colour maps, one layer per region (sRGB, with mipmaps).
    #[texture(103, dimension = "2d_array")]
    #[sampler(104)]
    pub color_maps: Handle<Image>,
    /// Ground textures: albedo and height.
    #[texture(105, dimension = "2d_array")]
    #[sampler(106)]
    pub albedo: Handle<Image>,
    /// Ground textures: normal and roughness.
    #[texture(107, dimension = "2d_array")]
    pub normal: Handle<Image>,
    /// The macro variation noise.
    #[texture(108)]
    #[sampler(109)]
    pub noise: Handle<Image>,
}

impl MaterialExtension for TerrainExtension {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn deferred_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn deferred_fragment_shader() -> ShaderRef {
        SHADER.into()
    }

    fn specialize(_: &MaterialExtensionPipeline, descriptor: &mut RenderPipelineDescriptor, layout: &MeshVertexBufferLayoutRef, _: MaterialExtensionKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        // The shader reads positions only; it makes the rest.
        descriptor.vertex.buffers = vec![layout.0.get_layout(&[Mesh::ATTRIBUTE_POSITION.at_shader_location(0)])?];
        Ok(())
    }
}

fn array_descriptor(image: &mut Image) {
    image.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..Default::default() });
}

/// The three map arrays for a terrain's regions, layer i being region id i (Terrain3D's
/// generated texture arrays). With no regions, one empty layer, so the shader still binds.
pub fn map_images(data: &TerrainData) -> [Image; 3] {
    let size = data.region_size();
    let layers = data.region_count().max(1) as u32;
    let extent = Extent3d { width: size, height: size, depth_or_array_layers: layers };
    let n = (size * size) as usize;
    let (mut heights, mut controls) = (Vec::with_capacity(n * 4 * layers as usize), Vec::with_capacity(n * 4 * layers as usize));
    let mut color_layers = Vec::new();
    for region in data.regions() {
        heights.extend(region.height.iter().flat_map(|h| h.to_le_bytes()));
        controls.extend(region.control.iter().flat_map(|c| c.to_le_bytes()));
        color_layers.push(region.color.iter().flatten().copied().collect::<Vec<u8>>());
    }
    if data.region_count() == 0 {
        heights = vec![0; n * 4];
        controls = vec![0; n * 4];
        color_layers.push(super::data::COLOR_DEFAULT.repeat(n));
    }
    let mut height = Image::new(extent, TextureDimension::D2, heights, TextureFormat::R32Float, RenderAssetUsages::RENDER_WORLD);
    array_descriptor(&mut height);
    let mut control = Image::new(extent, TextureDimension::D2, controls, TextureFormat::R32Uint, RenderAssetUsages::RENDER_WORLD);
    array_descriptor(&mut control);
    let color_sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..Default::default()
    });
    let color = super::textures::array_image(&color_layers, size, true, color_sampler);
    [height, control, color]
}
