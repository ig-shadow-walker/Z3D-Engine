//! What `terrain.toml` says: the region grid, the clipmap mesh, the material and the ground
//! textures. The settings and their defaults are Terrain3D's (its `Terrain3D` node, its
//! `Terrain3DMaterial` and its texture assets), with three exceptions noted below where z3d's
//! default differs so a terrain without textures still looks like ground.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt).

use serde::{Deserialize, Serialize};

/// The format version this engine writes (see FORMAT.md). Version 1 files read too.
pub const FORMAT_VERSION: u32 = 2;

/// Region sizes Terrain3D allows: powers of two from 64 to 2048.
pub const REGION_SIZES: [u32; 6] = [64, 128, 256, 512, 1024, 2048];

/// Everything in `terrain.toml`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainSettings {
    /// The file format's version (2; 1 before `files`).
    pub version: u32,
    /// Pixels (and vertices) along a region's side: 64, 128, 256, 512, 1024 or 2048.
    pub region_size: u32,
    /// Metres between vertices (and between map pixels).
    pub vertex_spacing: f32,
    /// The regions there are, as their location names (`_00_00`, `-01_02`; see FORMAT.md).
    pub regions: Vec<String>,
    /// Which regions have each of their files, so readers fetch only those (no missing files
    /// asked for on the web). `None` in version 1 files: every region's files are tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<RegionFiles>,
    pub mesh: MeshSettings,
    pub material: MaterialSettings,
    /// Physics collision and the navmesh's ground (see [`CollisionSettings`]).
    pub collision: CollisionSettings,
    /// The ground textures, by id (the control map's texture ids index this list).
    pub textures: Vec<TextureSettings>,
    /// The instancer's mesh assets, by id (see [`super::instance_assets`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub meshes: Vec<super::instance_assets::MeshAssetSettings>,
}

impl Default for TerrainSettings {
    fn default() -> Self {
        TerrainSettings {
            version: FORMAT_VERSION,
            region_size: 256,
            vertex_spacing: 1.0,
            regions: Vec::new(),
            files: None,
            mesh: MeshSettings::default(),
            material: MaterialSettings::default(),
            collision: CollisionSettings::default(),
            textures: Vec::new(),
            meshes: Vec::new(),
        }
    }
}

impl TerrainSettings {
    /// Reads `terrain.toml`'s text, saying what's wrong when it isn't right.
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: TerrainSettings = toml::from_str(text).map_err(|e| e.to_string().trim().to_string())?;
        settings.check()?;
        Ok(settings)
    }

    /// The settings as `terrain.toml`'s text.
    pub fn to_text(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!("# A Z3D terrain (format: z3d_engine/src/terrain/FORMAT.md).\n{body}")
    }

    pub fn check(&self) -> Result<(), String> {
        if self.version > FORMAT_VERSION {
            return Err(format!("version {} is newer than this engine reads ({FORMAT_VERSION})", self.version));
        }
        if !REGION_SIZES.contains(&self.region_size) {
            return Err(format!("region_size is {}; it's 64, 128, 256, 512, 1024 or 2048", self.region_size));
        }
        if !(self.vertex_spacing > 0.0 && self.vertex_spacing.is_finite()) {
            return Err("vertex_spacing must be more than 0".into());
        }
        for name in &self.regions {
            if super::format::string_to_location(name).is_none() {
                return Err(format!("regions: \"{name}\" isn't a region location (like \"_00_00\" or \"-01_02\")"));
            }
        }
        if let Some(files) = &self.files {
            for (map, names) in files.lists() {
                if let Some(name) = names.iter().find(|n| super::format::string_to_location(n).is_none()) {
                    return Err(format!("[files] {map}: \"{name}\" isn't a region location (like \"_00_00\" or \"-01_02\")"));
                }
            }
        }
        if !(8..=256).contains(&self.mesh.size) || !self.mesh.size.is_multiple_of(2) {
            return Err(format!("[mesh] size is {}; it's an even number from 8 to 256", self.mesh.size));
        }
        if !(1..=10).contains(&self.mesh.lods) {
            return Err(format!("[mesh] lods is {}; it's 1 to 10", self.mesh.lods));
        }
        self.collision.check()?;
        if self.textures.len() > 32 {
            return Err(format!("there are {} [[textures]]; at most 32", self.textures.len()));
        }
        if self.meshes.len() > super::instance_assets::MAX_MESHES {
            return Err(format!("there are {} [[meshes]]; at most {}", self.meshes.len(), super::instance_assets::MAX_MESHES));
        }
        for (id, mesh) in self.meshes.iter().enumerate() {
            mesh.check().map_err(|e| format!("[[meshes]] {id}: {e}"))?;
        }
        Ok(())
    }
}

/// `[files]`: the regions that have each of a region's files, by location name. A region not
/// listed for a map has no file for it (the map holds its default).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RegionFiles {
    /// `<location>.height.r32`
    pub height: Vec<String>,
    /// `<location>.control.u32`
    pub control: Vec<String>,
    /// `<location>.color.png`
    pub color: Vec<String>,
    /// `<location>.instances.bin`
    pub instances: Vec<String>,
}

impl RegionFiles {
    /// The four lists with their keys, in the order of a region's files.
    pub fn lists(&self) -> [(&'static str, &Vec<String>); 4] {
        [("height", &self.height), ("control", &self.control), ("color", &self.color), ("instances", &self.instances)]
    }

    /// Whether the region `name` has a file for `map` (`height`, `control`, `color` or
    /// `instances`).
    pub fn has(&self, map: &str, name: &str) -> bool {
        self.lists().iter().any(|(m, names)| *m == map && names.iter().any(|n| n == name))
    }
}

/// The clipmap mesh (Terrain3D's `mesh_size`, `mesh_lods`, `cull_margin`, `cast_shadows`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MeshSettings {
    /// Vertices along a clipmap tile's side (even, 8-256). LOD0 is 4 tiles across.
    pub size: u32,
    /// How many rings of detail, each twice as coarse and twice as wide as the last (1-10).
    pub lods: u32,
    /// Metres added above and below the height range for culling (for shaders that move
    /// vertices, and the world noise background, which the CPU doesn't see).
    pub cull_margin: f32,
    pub cast_shadows: bool,
}

impl Default for MeshSettings {
    fn default() -> Self {
        MeshSettings { size: 48, lods: 7, cull_margin: 0.0, cast_shadows: true }
    }
}

/// How the terrain collides (Terrain3D's `Terrain3DCollision`; see `collision.rs`). Collision
/// needs a 3D physics engine (`[physics]` in z3d.toml); without one it's off whatever this says.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CollisionSettings {
    pub mode: CollisionMode,
    /// `dynamic`: how far around the target the ground collides, in vertices (16-256).
    pub radius: u32,
    /// `dynamic`: vertices along each collision piece's side (8-64, a multiple of 8).
    pub shape_size: u32,
    /// The physics layers the ground is in and the layers it collides with (z3d's
    /// `CollisionLayers`; Terrain3D's `layer` and `mask`).
    pub member_of: u32,
    pub collides_with: u32,
    /// The ground's grip (0 ice, 1 rubber) and bounciness (Terrain3D's default physics
    /// material: friction 1, no bounce).
    pub friction: f32,
    pub restitution: f32,
    /// Seconds to wait after the terrain's data last changed before rebuilding its collision
    /// and navmesh ground. A rebuild is whole pieces at once, so edits arriving one after another
    /// (a brush stroke, files saved in a row) rebuild once, when they stop. 0 rebuilds at once.
    pub rebuild_delay: f32,
}

impl Default for CollisionSettings {
    fn default() -> Self {
        CollisionSettings {
            mode: CollisionMode::Full,
            radius: 64,
            shape_size: 16,
            member_of: 1,
            collides_with: u32::MAX,
            friction: 1.0,
            restitution: 0.0,
            rebuild_delay: 0.25,
        }
    }
}

impl CollisionSettings {
    pub fn check(&self) -> Result<(), String> {
        if !(16..=256).contains(&self.radius) {
            return Err(format!("[collision] radius is {}; it's 16 to 256 vertices", self.radius));
        }
        if !(8..=64).contains(&self.shape_size) || !self.shape_size.is_multiple_of(8) {
            return Err(format!("[collision] shape_size is {}; it's 8 to 64 vertices, a multiple of 8", self.shape_size));
        }
        // As Terrain3D keeps them: at least one piece always fits inside the radius.
        if self.shape_size + 8 > self.radius {
            return Err(format!("[collision] shape_size ({}) must be at least 8 less than radius ({})", self.shape_size, self.radius));
        }
        if !(self.friction >= 0.0 && self.friction.is_finite() && self.restitution >= 0.0 && self.restitution.is_finite()) {
            return Err("[collision] friction and restitution are 0 or more".into());
        }
        if !(self.rebuild_delay >= 0.0 && self.rebuild_delay.is_finite()) {
            return Err("[collision] rebuild_delay is 0 or more seconds".into());
        }
        Ok(())
    }
}

/// Where the terrain collides (Terrain3D's collision modes; the editor variants are the
/// same here, since z3d's collision is always plain entities).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CollisionMode {
    /// No collision.
    Off,
    /// One heightfield per region, for the whole terrain: everything collides everywhere, at
    /// the cost of memory on big terrains. z3d's default (Terrain3D's is `dynamic`), so bodies
    /// far from the camera land on the ground too.
    #[default]
    Full,
    /// Small heightfields only within `radius` of the target (the `TerrainTarget`, else the
    /// camera), following it: little memory, but bodies further away fall through.
    Dynamic,
}

/// What lies between regions (Terrain3D's `WorldBackground`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorldBackground {
    /// Nothing: the mesh stops at the regions' edges.
    None,
    /// Flat ground at `ground_level`, blended into the regions' edges.
    #[default]
    Flat,
    /// Flat ground with shader noise hills on it (no collision there).
    Noise,
}

impl WorldBackground {
    pub fn shader_mode(self) -> u32 {
        match self {
            WorldBackground::None => 0,
            WorldBackground::Flat => 1,
            WorldBackground::Noise => 2,
        }
    }
}

/// How ground textures are filtered (Terrain3D's `TextureFiltering`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextureFiltering {
    #[default]
    LinearAnisotropic,
    Linear,
    NearestAnisotropic,
    Nearest,
}

impl TextureFiltering {
    pub fn linear(self) -> bool {
        matches!(self, TextureFiltering::Linear | TextureFiltering::LinearAnisotropic)
    }
    pub fn anisotropic(self) -> bool {
        matches!(self, TextureFiltering::LinearAnisotropic | TextureFiltering::NearestAnisotropic)
    }
}

/// Terrain3D's debug views: one replaces the material to show a map or a channel.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum DebugView {
    #[default]
    None,
    Checkered,
    Grey,
    Heightmap,
    Jaggedness,
    Autoshader,
    ControlTexture,
    ControlBlend,
    ControlAngle,
    ControlScale,
    Colormap,
    Roughmap,
    TextureAlbedo,
    TextureHeight,
    TextureNormal,
    TextureRoughness,
    TextureAo,
    /// z3d's own: a colour per clipmap LOD ring, darker where its vertices morph to the next.
    Lod,
}

impl DebugView {
    pub fn shader_value(self) -> u32 {
        self as u32
    }
}

/// The material: Terrain3D's `Terrain3DMaterial` and the default shader's uniforms.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialSettings {
    pub world_background: WorldBackground,
    pub texture_filtering: TextureFiltering,
    /// Height of the flat background, and how wide its blend into the regions is (0-1).
    pub ground_level: f32,
    pub region_blend: f32,

    /// The autoshader: where the control map says "auto", the base texture on slopes and the
    /// overlay on flat ground. On by default in z3d (Terrain3D's default is off), so a fresh
    /// terrain shows rock on its slopes and grass on the flat.
    pub auto_shader: bool,
    pub auto_slope: f32,
    pub auto_height_reduction: f32,
    pub auto_base_texture: u32,
    pub auto_overlay_texture: u32,

    /// Draws one texture at a second, larger scale far away to hide tiling.
    pub dual_scaling: bool,
    pub dual_scale_texture: u32,
    pub dual_scale_reduction: f32,
    pub tri_scale_reduction: f32,
    pub dual_scale_far: f32,
    pub dual_scale_near: f32,

    /// Tints the ground by two noise layers to break up repetition. On by default in z3d
    /// (Terrain3D's is off), with mild tints.
    pub macro_variation: bool,
    pub macro_variation1: [f32; 3],
    pub macro_variation2: [f32; 3],
    pub macro_variation_slope: f32,
    pub noise1_scale: f32,
    pub noise1_angle: f32,
    pub noise1_offset: [f32; 2],
    pub noise2_scale: f32,

    /// Projects textures sideways on steep slopes instead of stretching them. On by default in
    /// z3d (Terrain3D's is off).
    pub projection: bool,

    pub flat_terrain_normals: bool,
    pub distant_normal_scale: f32,
    pub blend_sharpness: f32,
    pub bias_distance: f32,
    pub mipmap_bias: f32,
    pub depth_blur: f32,

    pub world_noise_max_octaves: u32,
    pub world_noise_min_octaves: u32,
    pub world_noise_lod_distance: f32,
    pub world_noise_scale: f32,
    pub world_noise_height: f32,
    pub world_noise_offset: [f32; 3],

    pub debug_view: DebugView,
    pub heightmap_black_height: f32,
    pub heightmap_white_height: f32,
    /// Overlays drawn on top of the material.
    pub show_vertex_grid: bool,
    pub show_region_grid: bool,
    pub show_contours: bool,
    pub contour_interval: f32,
    pub show_slope: bool,
    pub slope_angle_low: f32,
    pub slope_angle_high: f32,
}

impl Default for MaterialSettings {
    fn default() -> Self {
        MaterialSettings {
            world_background: WorldBackground::Flat,
            texture_filtering: TextureFiltering::LinearAnisotropic,
            ground_level: 0.0,
            region_blend: 0.25,
            auto_shader: true,
            auto_slope: 1.0,
            auto_height_reduction: 0.1,
            auto_base_texture: 0,
            auto_overlay_texture: 1,
            dual_scaling: false,
            dual_scale_texture: 0,
            dual_scale_reduction: 0.3,
            tri_scale_reduction: 0.3,
            dual_scale_far: 170.0,
            dual_scale_near: 100.0,
            macro_variation: true,
            macro_variation1: [0.88, 0.94, 0.85],
            macro_variation2: [0.96, 0.9, 0.84],
            macro_variation_slope: 0.333,
            noise1_scale: 0.04,
            noise1_angle: 0.0,
            noise1_offset: [0.5, 0.5],
            noise2_scale: 0.076,
            projection: true,
            flat_terrain_normals: false,
            distant_normal_scale: 2.0,
            blend_sharpness: 0.5,
            bias_distance: 512.0,
            mipmap_bias: 1.0,
            depth_blur: 0.0,
            world_noise_max_octaves: 4,
            world_noise_min_octaves: 2,
            world_noise_lod_distance: 7500.0,
            world_noise_scale: 5.0,
            world_noise_height: 32.0,
            world_noise_offset: [0.0, 0.0, 0.0],
            debug_view: DebugView::None,
            heightmap_black_height: -100.0,
            heightmap_white_height: 300.0,
            show_vertex_grid: false,
            show_region_grid: false,
            show_contours: false,
            contour_interval: 100.0,
            show_slope: false,
            slope_angle_low: 15.0,
            slope_angle_high: 45.0,
        }
    }
}

/// One ground texture set (Terrain3D's `Terrain3DTextureAsset`), channel packed as Terrain3D
/// packs it: `albedo` RGB colour and A height, `normal` RGB normal (OpenGL, +Y) and A roughness.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TextureSettings {
    pub name: String,
    /// PNG files, relative to `assets/`. All albedo files must be the same size, and all normal
    /// files the same size. Without an albedo file the texture is plain `albedo_color` (height
    /// 0.5); without a normal file it's flat with roughness 1 (Terrain3D's `COLOR_NORMAL`).
    pub albedo: String,
    pub normal: String,
    pub albedo_color: [f32; 4],
    pub normal_depth: f32,
    pub ao_strength: f32,
    pub ao_light_affect: f32,
    /// Added to the texture's roughness (-1 to 1).
    pub roughness: f32,
    /// Texture repeats per metre.
    pub uv_scale: f32,
    pub detiling_rotation: f32,
    pub detiling_shift: f32,
}

impl Default for TextureSettings {
    fn default() -> Self {
        TextureSettings {
            name: String::new(),
            albedo: String::new(),
            normal: String::new(),
            albedo_color: [1.0, 1.0, 1.0, 1.0],
            normal_depth: 1.0,
            ao_strength: 0.5,
            ao_light_affect: 0.0,
            roughness: 0.0,
            uv_scale: 0.1,
            detiling_rotation: 0.0,
            detiling_shift: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_read_and_write() {
        let s = TerrainSettings::parse("").unwrap();
        assert_eq!(s, TerrainSettings::default());
        let back = TerrainSettings::parse(&s.to_text()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn says_whats_wrong() {
        assert!(TerrainSettings::parse("region_size = 300").unwrap_err().contains("64, 128"));
        assert!(TerrainSettings::parse("regions = [\"x\"]").unwrap_err().contains("isn't a region location"));
        assert!(TerrainSettings::parse("[mesh]\nsize = 7").unwrap_err().contains("even"));
        assert!(TerrainSettings::parse("[material]\nauto_shadr = true").unwrap_err().contains("auto_shadr"));
        assert!(TerrainSettings::parse("[material]\nworld_background = \"hills\"").is_err());
        assert!(TerrainSettings::parse("[files]\ncolor = [\"x\"]").unwrap_err().contains("[files] color"));
        assert!(TerrainSettings::parse("[files]\nnormal = []").unwrap_err().contains("normal"));
        assert!(TerrainSettings::parse("version = 3").unwrap_err().contains("newer"));
        assert!(TerrainSettings::parse("[collision]\nshape_size = 12").unwrap_err().contains("multiple of 8"));
        assert!(TerrainSettings::parse("[collision]\nradius = 16\nshape_size = 16").unwrap_err().contains("at least 8 less"));
        let c = TerrainSettings::parse("[collision]\nmode = \"dynamic\"\nmember_of = 4\ncollides_with = 0xFFFF").unwrap().collision;
        assert_eq!((c.mode, c.member_of, c.collides_with), (CollisionMode::Dynamic, 4, 0xFFFF));
    }
}
