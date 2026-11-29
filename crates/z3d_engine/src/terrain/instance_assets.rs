//! The instancer's mesh assets: `[[meshes]]` in `terrain.toml` (Terrain3D's
//! `Terrain3DMeshAsset`), the generated texture card, the grass picture z3d puts on it, and
//! the material every instanced mesh is drawn with.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `terrain_3d_mesh_asset.cpp`. z3d's differences:
//! the card stands on its base (Terrain3D's is centred, with a 0.5 m height offset), its
//! normals point up so it's lit like the ground under it, a card without a picture gets
//! z3d's grass, and meshes can sway in the wind (Terrain3D leaves wind to the mesh's own
//! shader).
//!
//! ```toml
//! [[meshes]]              # mesh 0, then 1, ... (an instance's mesh id is its place here)
//! name = "grass"
//! enabled = true
//! scene = ""              # a glTF file in assets/ (empty: a generated texture card). Its
//!                         # meshes named *LOD0, *LOD1, ... are the LODs, else its meshes in order
//! lods = []               # or one glTF file per LOD, nearest first (its first mesh each)
//! generated_faces = 2     # the card's crossed quads, 1-3
//! generated_size = [1.0, 1.0]     # the card's width and height, metres
//! height_offset = 0.0     # metres up along each instance's up axis
//! density = 1.0           # instances per square metre when scattered without a density
//! cast_shadows = true
//! last_lod = 9            # the farthest LOD drawn
//! last_shadow_lod = 9     # the farthest LOD casting shadows
//! lod_ranges = []         # each LOD's far distance, metres (default 32, 64, ...; the last
//!                         # at least 128; 0: no limit)
//! wind_strength = 0.0     # metres the top sways
//! wind_speed = 1.0
//! wind_direction = [1.0, 1.0]     # on X and Z
//! [meshes.material]       # replaces the mesh's own material (Terrain3D's material_override)
//! albedo = ""             # a picture in assets/ (a card without one gets z3d's grass)
//! albedo_color = [1.0, 1.0, 1.0, 1.0]
//! normal_map = ""         # a normal map (OpenGL, +Y up), e.g. a `_nrm_rgh` picture's RGB
//! roughness_map = ""      # roughness in green, or a channel list: "rock_nrm_rgh.png#roughness=a"
//! roughness = 0.8         # multiplies roughness_map
//! metallic = 0.0
//! alpha_cutoff = 0.0      # see-through below this alpha (0: opaque)
//! double_sided = false
//! ```

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Extent3d, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, TextureDimension, TextureFormat};
use bevy::shader::ShaderRef;
use serde::{Deserialize, Serialize};

/// The most LODs a mesh asset has (Terrain3D's `MAX_LOD_COUNT`).
pub const MAX_LODS: usize = 10;
/// The most mesh assets a terrain has (Terrain3D's `MAX_MESHES`).
pub const MAX_MESHES: usize = 256;

pub const SHADER: &str = "embedded://z3d_engine/terrain/instance.wesl";

/// One `[[meshes]]` entry: a mesh to scatter, and how it's drawn.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MeshAssetSettings {
    pub name: String,
    /// Off: its instances stay in the data but aren't drawn.
    pub enabled: bool,
    /// A glTF file in `assets/` (empty: a generated texture card).
    pub scene: String,
    /// One glTF file per LOD, nearest first, instead of the scene's LODs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lods: Vec<String>,
    pub generated_faces: u32,
    pub generated_size: [f32; 2],
    pub height_offset: f32,
    pub density: f32,
    pub cast_shadows: bool,
    pub last_lod: u32,
    pub last_shadow_lod: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lod_ranges: Vec<f32>,
    pub wind_strength: f32,
    pub wind_speed: f32,
    pub wind_direction: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<MeshMaterialSettings>,
}

impl Default for MeshAssetSettings {
    fn default() -> Self {
        MeshAssetSettings {
            name: String::new(),
            enabled: true,
            scene: String::new(),
            lods: Vec::new(),
            generated_faces: 2,
            generated_size: [1.0, 1.0],
            height_offset: 0.0,
            density: 1.0,
            cast_shadows: true,
            last_lod: MAX_LODS as u32 - 1,
            last_shadow_lod: MAX_LODS as u32 - 1,
            lod_ranges: Vec::new(),
            wind_strength: 0.0,
            wind_speed: 1.0,
            wind_direction: [1.0, 1.0],
            material: None,
        }
    }
}

/// A material replacing a mesh's own.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MeshMaterialSettings {
    pub albedo: String,
    pub albedo_color: [f32; 4],
    /// A normal map (read linear; its RGB, OpenGL convention).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub normal_map: String,
    /// A metallic-roughness texture, or a picture's channel with a channel list
    /// (`"rock_nrm_rgh.png#roughness=a"`; see `render::textures`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub roughness_map: String,
    pub roughness: f32,
    pub metallic: f32,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
}

impl Default for MeshMaterialSettings {
    fn default() -> Self {
        MeshMaterialSettings { albedo: String::new(), albedo_color: [1.0; 4], normal_map: String::new(), roughness_map: String::new(), roughness: 0.8, metallic: 0.0, alpha_cutoff: 0.0, double_sided: false }
    }
}

impl MeshAssetSettings {
    /// A generated texture card rather than a glTF file.
    pub fn is_card(&self) -> bool {
        self.scene.is_empty() && self.lods.is_empty()
    }

    pub fn check(&self) -> Result<(), String> {
        if !(1..=3).contains(&self.generated_faces) {
            return Err(format!("generated_faces is {}; it's 1, 2 or 3", self.generated_faces));
        }
        if !self.generated_size.iter().all(|v| *v > 0.0 && v.is_finite()) {
            return Err("generated_size must be more than 0".into());
        }
        if self.lods.len() > MAX_LODS || self.lod_ranges.len() > MAX_LODS {
            return Err(format!("at most {MAX_LODS} lods and lod_ranges"));
        }
        if !self.lod_ranges.iter().all(|v| *v >= 0.0 && v.is_finite()) {
            return Err("lod_ranges must be 0 or more".into());
        }
        if self.last_lod as usize >= MAX_LODS || self.last_shadow_lod as usize >= MAX_LODS {
            return Err(format!("last_lod and last_shadow_lod are 0 to {}", MAX_LODS - 1));
        }
        if !(self.density >= 0.0 && self.density.is_finite()) {
            return Err("density must be 0 or more".into());
        }
        if let Some(m) = &self.material
            && !(0.0..=1.0).contains(&m.alpha_cutoff)
        {
            return Err("material.alpha_cutoff is 0 to 1".into());
        }
        Ok(())
    }

    /// The last LOD drawn, of the `lod_count` the mesh has.
    pub fn last_drawn_lod(&self, lod_count: usize) -> usize {
        (self.last_lod as usize).min(lod_count.max(1) - 1)
    }

    /// LOD `lod`'s far distance in metres (0: no limit). Unset ones are Terrain3D's defaults:
    /// 32 m apart, the last at least 128 m.
    pub fn lod_range(&self, lod: usize, lod_count: usize) -> f32 {
        if let Some(r) = self.lod_ranges.get(lod) {
            return *r;
        }
        let range = (lod as f32 + 1.0) * super::instancer::CELL_SIZE as f32;
        if lod == self.last_drawn_lod(lod_count) { range.max(128.0) } else { range }
    }

    /// The LOD to draw at a distance, or `None` when it's past the last one's range.
    pub fn lod_for_distance(&self, lod_count: usize, distance: f32) -> Option<usize> {
        (0..=self.last_drawn_lod(lod_count)).find(|&lod| {
            let end = self.lod_range(lod, lod_count);
            end <= 0.0 || distance < end
        })
    }

    /// Whether a LOD casts shadows.
    pub fn lod_casts_shadows(&self, lod: usize) -> bool {
        self.cast_shadows && lod <= self.last_shadow_lod as usize
    }
}

/// The distance from a point to a box (0 inside it): how far a cell is, for its LOD.
pub fn distance_to_box(p: Vec3, min: Vec3, max: Vec3) -> f32 {
    (p.clamp(min, max) - p).length()
}

// ---- The generated texture card ----

/// Terrain3D's generated texture card: `faces` quads crossed about the up axis, `size` wide and
/// tall, standing on its base at the origin. UV (0, 0) is the picture's top left.
pub fn card_mesh(faces: u32, size: [f32; 2]) -> Mesh {
    let faces = faces.clamp(1, 3);
    let (w, h) = (size[0], size[1]);
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for m in 0..faces {
        let angle = m as f32 * std::f32::consts::PI / faces as f32;
        let turn = Quat::from_rotation_y(angle);
        let base = positions.len() as u32;
        for (x, y, u, v) in [(-0.5, 0.0, 0.0, 1.0), (0.5, 0.0, 1.0, 1.0), (-0.5, 1.0, 0.0, 0.0), (0.5, 1.0, 1.0, 0.0)] {
            positions.push((turn * Vec3::new(x * w, y * h, 0.0)).to_array());
            uvs.push([u, v]);
        }
        indices.extend([base, base + 1, base + 2, base + 1, base + 3, base + 2]);
    }
    // Up, so the grass is lit as the ground it stands on (Terrain3D's face +Z).
    let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U32(indices))
}

/// A small fixed-seed hash, 0-1, for the grass picture.
fn rand(i: u32, salt: u32) -> f32 {
    let mut h = i.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// The grass picture z3d puts on a card without one: a tuft of tapering, curving blades on
/// a clear background (sRGB, alpha the coverage), with mipmaps that keep the tuft as full far
/// away as near.
pub fn grass_texture() -> Image {
    const SIZE: u32 = 128;
    let n = (SIZE * SIZE) as usize;
    let mut rgba = vec![[0.0f32; 4]; n];
    for blade in 0..22u32 {
        let base_x = 0.12 + 0.76 * rand(blade, 1);
        let height = 0.55 + 0.45 * rand(blade, 2);
        let lean = (rand(blade, 3) - 0.5) * 0.45;
        let width = 0.025 + 0.025 * rand(blade, 4);
        let shade = 0.75 + 0.35 * rand(blade, 5);
        let yellow = rand(blade, 6) * 0.25;
        for py in 0..SIZE {
            // t: 0 at the bottom of the picture, 1 at its top.
            let t = 1.0 - (py as f32 + 0.5) / SIZE as f32;
            if t > height {
                continue;
            }
            let k = t / height;
            let center = base_x + lean * k * k;
            let half = width * (1.0 - k).powf(0.7) + 0.002;
            for px in 0..SIZE {
                let x = (px as f32 + 0.5) / SIZE as f32;
                // Anti-aliased edge: coverage over the pixel's width.
                let cover = ((half - (x - center).abs()) * SIZE as f32 + 0.5).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                // Darker at the root, lighter towards the tip.
                let light = (0.45 + 0.55 * k) * shade;
                let c = [(0.20 + yellow) * light, 0.42 * light + yellow * 0.3, 0.08 * light];
                let i = (py * SIZE + px) as usize;
                let a = cover.max(rgba[i][3]);
                for ch in 0..3 {
                    rgba[i][ch] = rgba[i][ch] * (1.0 - cover) + c[ch] * cover;
                }
                rgba[i][3] = a;
            }
        }
    }
    // sRGB bytes, with the colour bled out into clear pixels so filtering doesn't darken edges.
    let mut level: Vec<[f32; 4]> = rgba;
    let mut mean = [0.0f32; 3];
    let mut weight = 0.0;
    for p in &level {
        for ch in 0..3 {
            mean[ch] += p[ch] * p[3];
        }
        weight += p[3];
    }
    for p in level.iter_mut().filter(|p| p[3] == 0.0) {
        for ch in 0..3 {
            p[ch] = mean[ch] / weight.max(1.0);
        }
    }
    let coverage = |l: &[[f32; 4]]| l.iter().filter(|p| p[3] >= 0.5).count() as f32 / l.len() as f32;
    let target = coverage(&level);
    let mut data = Vec::new();
    let mut size = SIZE;
    let mut levels = 0;
    loop {
        data.extend(level.iter().flat_map(|p| [srgb_byte(p[0]), srgb_byte(p[1]), srgb_byte(p[2]), (p[3].clamp(0.0, 1.0) * 255.0).round() as u8]));
        levels += 1;
        if size == 1 {
            break;
        }
        let half = size / 2;
        let mut next = vec![[0.0f32; 4]; (half * half) as usize];
        for y in 0..half {
            for x in 0..half {
                let mut sum = [0.0f32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = level[((y * 2 + dy) * size + x * 2 + dx) as usize];
                    for ch in 0..4 {
                        sum[ch] += p[ch] * 0.25;
                    }
                }
                next[(y * half + x) as usize] = sum;
            }
        }
        // Keep the same share of pixels above the alpha cutoff: averaged alpha alone would
        // thin the grass out with distance.
        let (mut lo, mut hi) = (1.0f32, 8.0f32);
        for _ in 0..16 {
            let mid = (lo + hi) / 2.0;
            let scaled: Vec<[f32; 4]> = next.iter().map(|p| [p[0], p[1], p[2], (p[3] * mid).min(1.0)]).collect();
            if coverage(&scaled) < target { lo = mid } else { hi = mid }
        }
        for p in &mut next {
            p[3] = (p[3] * hi).min(1.0);
        }
        level = next;
        size = half;
    }
    let level0 = data[..(SIZE * SIZE * 4) as usize].to_vec();
    let mut image = Image::new(Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 }, TextureDimension::D2, level0, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 4,
        ..default()
    });
    image
}

fn srgb_byte(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

// ---- The material ----

/// Every instanced mesh's material: the mesh's StandardMaterial (so instances get the
/// engine's lighting, shadows and fog), plus wind sway and the instance's tint
/// (`instance.wesl`).
pub type InstanceMaterial = ExtendedMaterial<StandardMaterial, InstanceExtension>;

/// What the instance shader is given.
#[derive(ShaderType, Reflect, Debug, Clone, Copy, Default, PartialEq)]
pub struct InstanceUniform {
    /// The wind's direction on X and Z (normalised), strength (metres the top sways), speed.
    pub wind: Vec4,
    /// The mesh's lowest local Y and 1 / its height: where the sway starts and how it grows.
    pub shape: Vec4,
}

impl InstanceUniform {
    /// The uniform for a mesh asset whose meshes span `bottom` to `top` on local Y.
    pub fn new(settings: &MeshAssetSettings, bottom: f32, top: f32) -> Self {
        let dir = Vec2::from(settings.wind_direction).try_normalize().unwrap_or(Vec2::X);
        InstanceUniform {
            wind: Vec4::new(dir.x, dir.y, settings.wind_strength.max(0.0), settings.wind_speed),
            shape: Vec4::new(bottom, 1.0 / (top - bottom).max(0.01), 0.0, 0.0),
        }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct InstanceExtension {
    #[uniform(100)]
    pub uniform: InstanceUniform,
}

impl MaterialExtension for InstanceExtension {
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

    fn specialize(_: &MaterialExtensionPipeline, descriptor: &mut RenderPipelineDescriptor, _: &MeshVertexBufferLayoutRef, _: MaterialExtensionKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        // The fragment reads the instance's tint from its mesh tag, by instance index.
        descriptor.vertex.shader_defs.push("VERTEX_OUTPUT_INSTANCE_INDEX".into());
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader_defs.push("VERTEX_OUTPUT_INSTANCE_INDEX".into());
        }
        Ok(())
    }
}

/// An instance's tint as its mesh tag: inverted, so a mesh without a tag (0) is untinted.
pub fn tint_tag(color: [u8; 4]) -> u32 {
    !u32::from_le_bytes(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::primitives::MeshAabb;

    #[test]
    fn lod_and_visibility_selection() {
        // Terrain3D's defaults: 32 m apart, the last at least 128 m.
        let m = MeshAssetSettings::default();
        assert_eq!(m.lod_for_distance(1, 0.0), Some(0));
        assert_eq!(m.lod_for_distance(1, 127.0), Some(0));
        assert_eq!(m.lod_for_distance(1, 128.0), None);
        assert_eq!((m.lod_range(0, 3), m.lod_range(1, 3), m.lod_range(2, 3)), (32.0, 64.0, 128.0));
        assert_eq!(m.lod_for_distance(3, 31.0), Some(0));
        assert_eq!(m.lod_for_distance(3, 40.0), Some(1));
        assert_eq!(m.lod_for_distance(3, 100.0), Some(2));
        assert_eq!(m.lod_for_distance(3, 200.0), None);
        // Set ranges, a last_lod below the count, and 0 for no limit.
        let set = MeshAssetSettings { lod_ranges: vec![10.0, 50.0, 0.0], last_lod: 1, ..Default::default() };
        assert_eq!(set.lod_for_distance(3, 49.0), Some(1));
        assert_eq!(set.lod_for_distance(3, 51.0), None, "LOD 2 is past last_lod");
        let endless = MeshAssetSettings { lod_ranges: vec![10.0, 0.0], ..Default::default() };
        assert_eq!(endless.lod_for_distance(2, 5000.0), Some(1));
        // Shadows stop at last_shadow_lod.
        let shadows = MeshAssetSettings { last_shadow_lod: 0, ..Default::default() };
        assert!(shadows.lod_casts_shadows(0) && !shadows.lod_casts_shadows(1));
        // A cell's distance is to its nearest point.
        assert_eq!(distance_to_box(Vec3::new(5.0, 1.0, 5.0), Vec3::ZERO, Vec3::splat(32.0)), 0.0);
        assert_eq!(distance_to_box(Vec3::new(-3.0, 0.0, 36.0), Vec3::ZERO, Vec3::splat(32.0)), 5.0);
    }

    #[test]
    fn settings_check_and_card() {
        assert!(MeshAssetSettings::default().check().is_ok());
        assert!(MeshAssetSettings { generated_faces: 4, ..Default::default() }.check().unwrap_err().contains("generated_faces"));
        assert!(MeshAssetSettings { lod_ranges: vec![-1.0], ..Default::default() }.check().is_err());
        let card = card_mesh(3, [1.0, 2.0]);
        assert_eq!(card.count_vertices(), 12);
        let aabb = card.get_aabb().unwrap();
        assert!((aabb.min().y - 0.0).abs() < 1e-6 && (aabb.max().y - 2.0).abs() < 1e-6, "stands on its base");
        assert_eq!(tint_tag([255; 4]), 0);
        let grass = grass_texture();
        assert_eq!(grass.texture_descriptor.mip_level_count, 8);
        assert_eq!(grass.data.as_ref().unwrap().len(), (128 * 128 + 64 * 64 + 32 * 32 + 16 * 16 + 64 + 16 + 4 + 1) * 4);
    }
}
