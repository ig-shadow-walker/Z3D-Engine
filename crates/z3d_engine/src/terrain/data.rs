//! A terrain's data: its regions and their maps, and questions about them (heights, normals,
//! textures, holes) from anywhere in the world.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `terrain_3d_data`, `terrain_3d_region` and the
//! helpers they use from `terrain_3d_util`.
//!
//! The world is a grid of up to 32×32 regions, from -16 to 15 on each axis, each
//! `region_size` vertices across. One map pixel is one vertex (LOD0), `vertex_spacing` metres
//! apart. Positions given to the API are world positions; they're divided by the spacing
//! inside ("global positions are absolute", as Terrain3D puts it).
//!
//! - The *vertex grid* (vgrid) is a world position divided by the spacing and floored.
//! - A *region location* is the vgrid divided by the region size and floored.
//! - A *pixel* is the vgrid's remainder in its region (always 0..region_size).

use std::collections::HashMap;

use bevy::asset::Asset;
use bevy::math::{IVec2, UVec2, Vec2, Vec3};
use bevy::prelude::{Handle, Image};
use bevy::reflect::TypePath;

use super::control::{Control, CONTROL_DEFAULT};
use super::settings::{TerrainSettings, WorldBackground};

/// Regions per side of the region map: locations run from -16 to 15.
pub const REGION_MAP_SIZE: i32 = 32;

/// What a new region's colour map holds: white, roughness modifier 0.5 (none; Terrain3D's
/// `COLOR_ROUGHNESS`).
pub const COLOR_DEFAULT: [u8; 4] = [255, 255, 255, 128];

/// Terrain3D's three map types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MapType {
    Height,
    Control,
    Color,
}

/// One region: `size`×`size` pixels of each map, row by row from -Z to +Z, each row -X to +X.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub location: IVec2,
    pub size: u32,
    /// Heights in metres.
    pub height: Vec<f32>,
    pub control: Vec<u32>,
    /// sRGB colour (multiplied onto the ground) and, in alpha, a roughness modifier: 0.5 none,
    /// lower is wetter.
    pub color: Vec<[u8; 4]>,
    /// The lowest and highest height in the region.
    pub height_range: Vec2,
    /// The meshes scattered on it (grass, rocks), by mesh and cell (see [`super::instancer`]).
    pub instances: super::instancer::Instances,
    /// Changed since it was loaded or saved.
    pub modified: bool,
}

impl Region {
    /// A flat region at height 0 with the autoshader on (Terrain3D's blank region).
    pub fn blank(location: IVec2, size: u32) -> Self {
        let n = (size * size) as usize;
        Region {
            location,
            size,
            height: vec![0.0; n],
            control: vec![CONTROL_DEFAULT.0; n],
            color: vec![COLOR_DEFAULT; n],
            height_range: Vec2::ZERO,
            instances: Default::default(),
            modified: true,
        }
    }

    fn index(&self, pixel: UVec2) -> usize {
        (pixel.y * self.size + pixel.x) as usize
    }

    pub fn height_at(&self, pixel: UVec2) -> f32 {
        self.height[self.index(pixel)]
    }
    pub fn control_at(&self, pixel: UVec2) -> Control {
        Control(self.control[self.index(pixel)])
    }
    pub fn color_at(&self, pixel: UVec2) -> [u8; 4] {
        self.color[self.index(pixel)]
    }
    pub fn set_height_at(&mut self, pixel: UVec2, height: f32) {
        let i = self.index(pixel);
        self.height[i] = height;
        self.update_height(height);
        self.modified = true;
    }
    pub fn set_control_at(&mut self, pixel: UVec2, control: Control) {
        let i = self.index(pixel);
        self.control[i] = control.0;
        self.modified = true;
    }
    pub fn set_color_at(&mut self, pixel: UVec2, color: [u8; 4]) {
        let i = self.index(pixel);
        self.color[i] = color;
        self.modified = true;
    }

    /// Widens the height range to take in `height` (Terrain3D's `update_height`).
    pub fn update_height(&mut self, height: f32) {
        if height < self.height_range.x {
            self.height_range.x = height;
        } else if height > self.height_range.y {
            self.height_range.y = height;
        }
    }

    /// Works the height range out from every pixel.
    pub fn calc_height_range(&mut self) {
        let mut range = Vec2::new(f32::MAX, f32::MIN);
        for &h in self.height.iter().filter(|h| h.is_finite()) {
            range.x = range.x.min(h);
            range.y = range.y.max(h);
        }
        self.height_range = if range.x > range.y { Vec2::ZERO } else { range };
    }

    /// Makes every map the right length, filling missing or wrongly sized ones with the
    /// defaults (Terrain3D's `sanitize_maps`). Returns whether anything changed.
    pub fn sanitize(&mut self) -> bool {
        let n = (self.size * self.size) as usize;
        let mut changed = false;
        if self.height.len() != n {
            self.height = vec![0.0; n];
            changed = true;
        }
        if self.control.len() != n {
            self.control = vec![CONTROL_DEFAULT.0; n];
            changed = true;
        }
        if self.color.len() != n {
            self.color = vec![COLOR_DEFAULT; n];
            changed = true;
        }
        changed
    }
}

/// A terrain: its settings (`terrain.toml`) and regions. Loaded as an asset from
/// `assets/terrain/<name>/terrain.toml` (see FORMAT.md); changing it in `Assets<TerrainData>`
/// redraws the terrain, and [`super::format::save`] writes it back.
#[derive(Asset, TypePath, Clone, Debug)]
pub struct TerrainData {
    pub settings: TerrainSettings,
    regions: HashMap<IVec2, Region>,
    /// The active regions in id order (the GPU arrays' layers).
    region_locations: Vec<IVec2>,
    /// Region map index → region id + 1 (0: no region).
    region_map: Vec<i32>,
    /// Regions removed since loading, whose files saving deletes.
    pub(crate) removed: Vec<IVec2>,
    height_range: Vec2,
    /// The ground textures as GPU arrays, made by the loader from `[[textures]]` (none: z3d's
    /// built-in procedural textures).
    #[dependency]
    pub textures_albedo: Option<Handle<Image>>,
    #[dependency]
    pub textures_normal: Option<Handle<Image>>,
}

impl Default for TerrainData {
    fn default() -> Self {
        TerrainData::new(TerrainSettings::default())
    }
}

impl TerrainData {
    /// An empty terrain with these settings (their `regions` list is ignored: add regions).
    pub fn new(mut settings: TerrainSettings) -> Self {
        settings.regions.clear();
        TerrainData {
            settings,
            regions: HashMap::new(),
            region_locations: Vec::new(),
            region_map: vec![0; (REGION_MAP_SIZE * REGION_MAP_SIZE) as usize],
            removed: Vec::new(),
            height_range: Vec2::ZERO,
            textures_albedo: None,
            textures_normal: None,
        }
    }

    pub fn region_size(&self) -> u32 {
        self.settings.region_size
    }
    pub fn vertex_spacing(&self) -> f32 {
        self.settings.vertex_spacing
    }
    /// Changes the spacing; the maps stay as they are, so the world stretches or shrinks.
    pub fn set_vertex_spacing(&mut self, spacing: f32) {
        self.settings.vertex_spacing = spacing.clamp(0.25, 100.0);
    }
    pub fn region_count(&self) -> usize {
        self.region_locations.len()
    }
    /// The active regions' locations, in id order.
    pub fn region_locations(&self) -> &[IVec2] {
        &self.region_locations
    }
    /// The region map: 32×32 entries, row by row from location (-16, -16), each the region's
    /// id + 1, or 0 where there's none.
    pub fn region_map(&self) -> &[i32] {
        &self.region_map
    }
    pub fn regions(&self) -> impl Iterator<Item = &Region> {
        self.region_locations.iter().filter_map(|l| self.regions.get(l))
    }

    /// Where a region location sits in the region map, or `None` outside -16..15.
    pub fn region_map_index(location: IVec2) -> Option<usize> {
        let l = location + IVec2::splat(REGION_MAP_SIZE / 2);
        if (l.x | l.y) as u32 & !0x1F != 0 {
            return None;
        }
        Some((l.y * REGION_MAP_SIZE + l.x) as usize)
    }

    /// A world position on the vertex grid (descaled and floored).
    pub fn world_to_vgrid(&self, position: Vec3) -> IVec2 {
        let s = self.settings.vertex_spacing;
        IVec2::new((position.x / s).floor() as i32, (position.z / s).floor() as i32)
    }
    /// A vertex grid position's pixel within its region.
    pub fn vgrid_to_pixel(&self, vgrid: IVec2) -> UVec2 {
        let size = self.settings.region_size as i32;
        UVec2::new(vgrid.x.rem_euclid(size) as u32, vgrid.y.rem_euclid(size) as u32)
    }
    pub fn world_to_pixel(&self, position: Vec3) -> UVec2 {
        self.vgrid_to_pixel(self.world_to_vgrid(position))
    }
    /// The region location a world position is in.
    pub fn region_location(&self, position: Vec3) -> IVec2 {
        self.vgrid_region(self.world_to_vgrid(position))
    }
    fn vgrid_region(&self, vgrid: IVec2) -> IVec2 {
        vgrid.div_euclid(IVec2::splat(self.settings.region_size as i32))
    }
    /// The world position of a region's corner (its pixel 0, 0).
    pub fn region_origin(&self, location: IVec2) -> Vec3 {
        let w = (location * self.settings.region_size as i32).as_vec2() * self.settings.vertex_spacing;
        Vec3::new(w.x, 0.0, w.y)
    }

    /// The region's id (its layer on the GPU), if it's active.
    pub fn region_id(&self, location: IVec2) -> Option<usize> {
        let id = *self.region_map.get(Self::region_map_index(location)?)? - 1;
        (id >= 0 && (id as usize) < self.region_locations.len()).then_some(id as usize)
    }
    pub fn region_id_at(&self, position: Vec3) -> Option<usize> {
        self.region_id(self.region_location(position))
    }
    pub fn has_region(&self, location: IVec2) -> bool {
        self.region_id(location).is_some()
    }
    pub fn has_region_at(&self, position: Vec3) -> bool {
        self.region_id_at(position).is_some()
    }
    pub fn region(&self, location: IVec2) -> Option<&Region> {
        self.has_region(location).then(|| self.regions.get(&location)).flatten()
    }
    /// A region to change. Changing it marks it modified (its setters do); the terrain on
    /// screen follows when this asset is changed through `Assets::get_mut`.
    pub fn region_mut(&mut self, location: IVec2) -> Option<&mut Region> {
        if !self.has_region(location) {
            return None;
        }
        self.regions.get_mut(&location)
    }
    pub fn region_at(&self, position: Vec3) -> Option<&Region> {
        self.region(self.region_location(position))
    }

    /// Adds a flat region at a location (or returns the one there).
    pub fn add_region_blank(&mut self, location: IVec2) -> Result<&mut Region, String> {
        if !self.has_region(location) {
            self.add_region(Region::blank(location, self.settings.region_size))?;
        }
        Ok(self.regions.get_mut(&location).expect("just added"))
    }
    pub fn add_region_blank_at(&mut self, position: Vec3) -> Result<&mut Region, String> {
        self.add_region_blank(self.region_location(position))
    }

    /// Adds a region, replacing any at its location. Its maps are sized to the region size.
    pub fn add_region(&mut self, mut region: Region) -> Result<(), String> {
        let location = region.location;
        if Self::region_map_index(location).is_none() {
            return Err(format!("region location ({}, {}) is outside -16..15", location.x, location.y));
        }
        if region.size != self.settings.region_size {
            return Err(format!("the region is {} across; this terrain's regions are {}", region.size, self.settings.region_size));
        }
        if region.sanitize() {
            region.modified = true;
        }
        region.calc_height_range();
        if !self.region_locations.contains(&location) {
            self.region_locations.push(location);
        }
        self.removed.retain(|l| *l != location);
        self.regions.insert(location, region);
        self.update_region_map();
        self.calc_height_range(false);
        Ok(())
    }

    /// Removes a region; its files go when the terrain is next saved.
    pub fn remove_region(&mut self, location: IVec2) -> Option<Region> {
        let i = self.region_locations.iter().position(|l| *l == location)?;
        self.region_locations.remove(i);
        let region = self.regions.remove(&location);
        self.removed.push(location);
        self.update_region_map();
        self.calc_height_range(false);
        region
    }
    pub fn remove_region_at(&mut self, position: Vec3) -> Option<Region> {
        self.remove_region(self.region_location(position))
    }

    fn update_region_map(&mut self) {
        self.region_map.iter_mut().for_each(|v| *v = 0);
        for (id, location) in self.region_locations.iter().enumerate() {
            if let Some(i) = Self::region_map_index(*location) {
                self.region_map[i] = id as i32 + 1;
            }
        }
        self.settings.regions = self.region_locations.iter().map(|l| super::format::location_to_string(*l)).collect();
    }

    // ---- Pixels ----

    fn region_pixel(&self, vgrid: IVec2) -> Option<(&Region, UVec2)> {
        let region = self.region(self.vgrid_region(vgrid))?;
        Some((region, self.vgrid_to_pixel(vgrid)))
    }
    fn region_pixel_mut(&mut self, vgrid: IVec2) -> Option<(&mut Region, UVec2)> {
        let pixel = self.vgrid_to_pixel(vgrid);
        let location = self.vgrid_region(vgrid);
        Some((self.region_mut(location)?, pixel))
    }

    /// The height map's value at a vertex grid position (NaN outside regions).
    pub fn height_descaled(&self, vgrid: IVec2) -> f32 {
        self.region_pixel(vgrid).map_or(f32::NAN, |(r, p)| r.height_at(p))
    }
    pub fn control_descaled(&self, vgrid: IVec2) -> Option<Control> {
        self.region_pixel(vgrid).map(|(r, p)| r.control_at(p))
    }
    pub fn color_descaled(&self, vgrid: IVec2) -> Option<[u8; 4]> {
        self.region_pixel(vgrid).map(|(r, p)| r.color_at(p))
    }

    /// The height map's value at the pixel under a world position, without interpolation
    /// (NaN outside regions; Terrain3D's `get_height`).
    pub fn height(&self, position: Vec3) -> f32 {
        self.height_descaled(self.world_to_vgrid(position))
    }
    /// Sets the height of the pixel under a world position. False outside regions.
    pub fn set_height(&mut self, position: Vec3, height: f32) -> bool {
        let vgrid = self.world_to_vgrid(position);
        let Some((region, pixel)) = self.region_pixel_mut(vgrid) else { return false };
        region.set_height_at(pixel, height);
        let range = region.height_range;
        self.update_heights(range);
        true
    }
    pub fn control(&self, position: Vec3) -> Option<Control> {
        self.control_descaled(self.world_to_vgrid(position))
    }
    pub fn set_control(&mut self, position: Vec3, control: Control) -> bool {
        let vgrid = self.world_to_vgrid(position);
        let Some((region, pixel)) = self.region_pixel_mut(vgrid) else { return false };
        region.set_control_at(pixel, control);
        true
    }
    /// Changes the control pixel under a world position (`|c| c.with_hole(true)`).
    pub fn update_control(&mut self, position: Vec3, change: impl FnOnce(Control) -> Control) -> bool {
        match self.control(position) {
            Some(c) => self.set_control(position, change(c)),
            None => false,
        }
    }
    pub fn hole(&self, position: Vec3) -> bool {
        self.control(position).is_some_and(Control::hole)
    }
    pub fn set_hole(&mut self, position: Vec3, hole: bool) -> bool {
        self.update_control(position, |c| c.with_hole(hole))
    }
    pub fn navigation(&self, position: Vec3) -> bool {
        self.control(position).is_some_and(Control::navigation)
    }
    pub fn set_navigation(&mut self, position: Vec3, navigation: bool) -> bool {
        self.update_control(position, |c| c.with_navigation(navigation))
    }
    /// The colour map's pixel (sRGB, alpha the roughness modifier).
    pub fn color(&self, position: Vec3) -> Option<[u8; 4]> {
        self.color_descaled(self.world_to_vgrid(position))
    }
    pub fn set_color(&mut self, position: Vec3, color: [u8; 4]) -> bool {
        let vgrid = self.world_to_vgrid(position);
        let Some((region, pixel)) = self.region_pixel_mut(vgrid) else { return false };
        region.set_color_at(pixel, color);
        true
    }
    /// Sets the colour, keeping the roughness modifier (Terrain3D's `set_color`).
    pub fn set_rgb(&mut self, position: Vec3, rgb: [u8; 3]) -> bool {
        match self.color(position) {
            Some(c) => self.set_color(position, [rgb[0], rgb[1], rgb[2], c[3]]),
            None => false,
        }
    }
    /// The roughness modifier, 0-1 (0.5: none).
    pub fn roughness(&self, position: Vec3) -> f32 {
        self.color(position).map_or(f32::NAN, |c| c[3] as f32 / 255.0)
    }
    pub fn set_roughness(&mut self, position: Vec3, roughness: f32) -> bool {
        match self.color(position) {
            Some(c) => self.set_color(position, [c[0], c[1], c[2], (roughness.clamp(0.0, 1.0) * 255.0).round() as u8]),
            None => false,
        }
    }

    // ---- Heights as the terrain shows them ----

    /// The height at a vertex grid position as drawn: NaN in holes and outside regions,
    /// blended to the flat background's ground level near region edges (Terrain3D's
    /// `get_modified_height`).
    pub fn modified_height(&self, vgrid: IVec2) -> f32 {
        let Some((region, pixel)) = self.region_pixel(vgrid) else { return f32::NAN };
        if region.control_at(pixel).hole() {
            return f32::NAN;
        }
        let mut height = region.height_at(pixel);
        let material = &self.settings.material;
        if material.world_background != WorldBackground::None {
            let uv2 = vgrid.as_vec2() / self.settings.region_size as f32;
            height = lerp(height, material.ground_level, smoothstep(0.0, 1.0, self.region_blend(uv2)));
        }
        height
    }

    /// How far into the background a region-space position is, 0-2 (Terrain3D's
    /// `get_region_blend`; the shader's twin).
    pub fn region_blend(&self, uv2: Vec2) -> f32 {
        let check = |p: Vec2| -> f32 {
            let l = IVec2::new(p.x.floor() as i32, p.y.floor() as i32);
            Self::region_map_index(l).map_or(0.0, |i| if self.region_map[i] > 0 { 1.0 } else { 0.0 })
        };
        // The floating point bias the shader uses too.
        let uv2 = uv2 - Vec2::splat(0.5011);
        let a = check(uv2 + Vec2::new(0.0, 1.0));
        let b = check(uv2 + Vec2::new(1.0, 1.0));
        let c = check(uv2 + Vec2::new(1.0, 0.0));
        let d = check(uv2);
        let blend_factor = 2.0 + 126.0 * (1.0 - self.settings.material.region_blend);
        let f = (uv2 - uv2.floor()).clamp(Vec2::splat(1e-8), Vec2::splat(1.0 - 1e-8));
        let w = Vec2::new(1.0 / (1.0 + (blend_factor * ((1.0 - f.x) / f.x).ln()).exp()), 1.0 / (1.0 + (blend_factor * ((1.0 - f.y) / f.y).ln()).exp()));
        let blend = lerp(lerp(d, c, w.x), lerp(a, b, w.x), w.y);
        (1.0 - blend) * 2.0
    }

    /// The ground's height under a world position, interpolated between the four vertices
    /// around it as the mesh is (NaN in holes and outside regions; Terrain3D's
    /// `get_surface_height`).
    pub fn surface_height(&self, position: Vec3) -> f32 {
        let step = self.settings.vertex_spacing;
        let p = Vec2::new(position.x, position.z) / step;
        let rounded = p.round();
        if (p - rounded).length_squared() * step * step < 0.0001 {
            return self.modified_height(rounded.as_ivec2());
        }
        let v00 = p.floor().as_ivec2();
        let h00 = self.modified_height(v00);
        let h01 = self.modified_height(v00 + IVec2::new(0, 1));
        let h10 = self.modified_height(v00 + IVec2::new(1, 0));
        let h11 = self.modified_height(v00 + IVec2::new(1, 1));
        bilerp(h00, h01, h10, h11, v00.as_vec2(), (v00 + IVec2::ONE).as_vec2(), p)
    }

    /// The ground's normal under a world position (NaN in holes and outside regions;
    /// Terrain3D's `get_normal`).
    pub fn normal(&self, position: Vec3) -> Vec3 {
        if !self.has_region_at(position) || self.hole(position) {
            return Vec3::NAN;
        }
        let step = self.settings.vertex_spacing;
        let h = self.surface_height(position);
        let hx = self.surface_height(position + Vec3::new(step, 0.0, 0.0));
        let hz = self.surface_height(position + Vec3::new(0.0, 0.0, step));
        if !(h.is_finite() && hx.is_finite() && hz.is_finite()) {
            return Vec3::NAN;
        }
        Vec3::new(h - hx, step, h - hz).normalize()
    }

    /// Whether the slope under a position is within a range of degrees (0 flat, 90 a wall).
    pub fn is_in_slope(&self, position: Vec3, slope_range: Vec2, normal: Option<Vec3>) -> bool {
        let range = slope_range.clamp(Vec2::ZERO, Vec2::splat(90.0));
        if range.y - range.x > 89.99 {
            return true;
        }
        let n = match normal {
            Some(n) if n.length_squared() > 1e-12 => n.normalize(),
            _ => self.normal(position),
        };
        if !n.is_finite() {
            return false;
        }
        let degrees = n.angle_between(Vec3::Y).to_degrees();
        range.x <= degrees && degrees <= range.y
    }

    /// The ground textures at a position: base id, overlay id and the blend between them, as
    /// the material picks them (the autoshader's choice where it's on; NaN in holes and
    /// outside regions; Terrain3D's `get_texture_id`).
    pub fn texture_id(&self, position: Vec3) -> Vec3 {
        let vgrid = self.world_to_vgrid(position);
        let Some(control) = self.control_descaled(vgrid) else { return Vec3::NAN };
        if control.hole() {
            return Vec3::NAN;
        }
        let m = &self.settings.material;
        if m.auto_shader && control.auto() {
            let height = self.modified_height(vgrid);
            let normal = self.normal(position);
            let blend = ((m.auto_slope * 2.0 * (normal.y - 1.0) + 1.0) - m.auto_height_reduction * 0.01 * height).clamp(0.0, 1.0);
            return Vec3::new(m.auto_base_texture as f32, m.auto_overlay_texture as f32, blend);
        }
        Vec3::new(control.base() as f32, control.overlay() as f32, control.blend())
    }

    /// A vertex's height at a level of detail (Terrain3D's `get_mesh_vertex_height`): the
    /// height there, or with `minimum` the lowest of the `2^lod` square around it (for
    /// collision and navigation meshes that must not float above the ground).
    pub fn mesh_vertex_height(&self, lod: u32, minimum: bool, vgrid: IVec2) -> f32 {
        let mut height = self.modified_height(vgrid);
        if !minimum || height.is_nan() {
            return height;
        }
        let half = (1i32 << lod.min(8)) / 2;
        for dx in -half..half {
            for dz in -half..half {
                let h = self.modified_height(vgrid + IVec2::new(dx, dz));
                if h.is_nan() {
                    return f32::NAN;
                }
                height = height.min(h);
            }
        }
        height
    }

    // ---- Height range ----

    /// The lowest and highest height over every region.
    pub fn height_range(&self) -> Vec2 {
        self.height_range
    }
    pub fn update_heights(&mut self, low_high: Vec2) {
        self.height_range.x = self.height_range.x.min(low_high.x);
        self.height_range.y = self.height_range.y.max(low_high.y);
    }
    /// Works the range out again from the regions' ranges (`recursive`: from every pixel).
    pub fn calc_height_range(&mut self, recursive: bool) {
        self.height_range = Vec2::ZERO;
        let locations = self.region_locations.clone();
        for location in locations {
            if let Some(region) = self.regions.get_mut(&location) {
                if recursive {
                    region.calc_height_range();
                }
                let range = region.height_range;
                self.update_heights(range);
            }
        }
    }

    /// Marks every region saved.
    pub fn clear_modified(&mut self) {
        self.regions.values_mut().for_each(|r| r.modified = false);
        self.removed.clear();
    }
}

pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Bilinear interpolation between four corners (Terrain3D's `bilerp`).
pub fn bilerp(v00: f32, v01: f32, v10: f32, v11: f32, p00: Vec2, p11: Vec2, p: Vec2) -> f32 {
    let x2x1 = p11.x - p00.x;
    let y2y1 = p11.y - p00.y;
    let x2x = p11.x - p.x;
    let y2y = p11.y - p.y;
    let xx1 = p.x - p00.x;
    let yy1 = p.y - p00.y;
    (v00 * x2x * y2y + v01 * x2x * yy1 + v10 * xx1 * y2y + v11 * xx1 * yy1) / (x2x1 * y2y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terrain(region_size: u32, spacing: f32) -> TerrainData {
        let mut s = TerrainSettings { region_size, vertex_spacing: spacing, ..Default::default() };
        s.material.world_background = WorldBackground::None;
        TerrainData::new(s)
    }

    #[test]
    fn world_region_pixel_maths() {
        let mut t = terrain(256, 1.0);
        assert_eq!(t.region_location(Vec3::new(0.0, 0.0, 0.0)), IVec2::new(0, 0));
        assert_eq!(t.region_location(Vec3::new(255.9, 0.0, -0.1)), IVec2::new(0, -1));
        assert_eq!(t.region_location(Vec3::new(-256.0, 0.0, 256.0)), IVec2::new(-1, 1));
        assert_eq!(t.region_location(Vec3::new(-256.1, 0.0, 0.0)), IVec2::new(-2, 0));
        assert_eq!(t.world_to_pixel(Vec3::new(-0.5, 0.0, 3.2)), UVec2::new(255, 3));
        // Terrain3D's documented example: region size 1024, (2500, 3700) is in region (2, 3).
        let big = terrain(1024, 1.0);
        assert_eq!(big.region_location(Vec3::new(2500.0, 0.0, 3700.0)), IVec2::new(2, 3));
        // Vertex spacing scales everything: with 2 m spacing a 256 region covers 512 m.
        t.set_vertex_spacing(2.0);
        assert_eq!(t.region_location(Vec3::new(511.0, 0.0, 0.0)), IVec2::new(0, 0));
        assert_eq!(t.world_to_pixel(Vec3::new(511.0, 0.0, 3.0)), UVec2::new(255, 1));
        assert_eq!(t.region_origin(IVec2::new(-1, 2)), Vec3::new(-512.0, 0.0, 1024.0));
        // The region map's bounds.
        assert_eq!(TerrainData::region_map_index(IVec2::new(-16, -16)), Some(0));
        assert_eq!(TerrainData::region_map_index(IVec2::new(15, 15)), Some(1023));
        assert_eq!(TerrainData::region_map_index(IVec2::new(16, 0)), None);
        assert_eq!(TerrainData::region_map_index(IVec2::new(0, -17)), None);
    }

    #[test]
    fn regions_come_and_go() {
        let mut t = terrain(64, 1.0);
        t.add_region_blank(IVec2::new(0, 0)).unwrap();
        t.add_region_blank(IVec2::new(-1, 0)).unwrap();
        assert!(t.add_region_blank(IVec2::new(16, 0)).is_err());
        assert_eq!(t.region_count(), 2);
        assert_eq!(t.region_id(IVec2::new(-1, 0)), Some(1));
        assert_eq!(t.region_map()[TerrainData::region_map_index(IVec2::new(-1, 0)).unwrap()], 2);
        assert_eq!(t.settings.regions, vec!["_00_00".to_string(), "-01_00".to_string()]);
        assert!(t.has_region_at(Vec3::new(-10.0, 0.0, 10.0)));
        assert!(!t.has_region_at(Vec3::new(-10.0, 0.0, -10.0)));
        t.remove_region(IVec2::new(0, 0)).unwrap();
        assert_eq!(t.region_id(IVec2::new(-1, 0)), Some(0), "ids close up");
        assert!(!t.has_region(IVec2::new(0, 0)));
        assert_eq!(t.removed, vec![IVec2::new(0, 0)]);
        // A wrongly sized region is refused; one with short maps is filled out.
        assert!(t.add_region(Region::blank(IVec2::new(3, 3), 128)).is_err());
        let mut short = Region::blank(IVec2::new(3, 3), 64);
        short.color.clear();
        t.add_region(short).unwrap();
        assert_eq!(t.region(IVec2::new(3, 3)).unwrap().color.len(), 64 * 64);
    }

    #[test]
    fn heights_are_sampled_and_interpolated() {
        let mut t = terrain(64, 1.0);
        t.add_region_blank(IVec2::ZERO).unwrap();
        // A slope rising 1 m per metre along +X, and 2 m per metre along +Z.
        for z in 0..64 {
            for x in 0..64 {
                t.set_height(Vec3::new(x as f32, 0.0, z as f32), x as f32 + 2.0 * z as f32);
            }
        }
        assert_eq!(t.height_range(), Vec2::new(0.0, 63.0 * 3.0));
        assert_eq!(t.height(Vec3::new(3.7, 0.0, 2.2)), 3.0 + 4.0, "nearest pixel: floored");
        assert!((t.surface_height(Vec3::new(3.5, 0.0, 2.25)) - (3.5 + 4.5)).abs() < 1e-4, "bilinear");
        assert_eq!(t.surface_height(Vec3::new(10.0, 0.0, 10.0)), 30.0, "on a vertex");
        assert!(t.surface_height(Vec3::new(-1.0, 0.0, 5.0)).is_nan(), "outside regions");
        let n = t.normal(Vec3::new(10.0, 0.0, 10.0));
        assert!((n - Vec3::new(-1.0, 1.0, -2.0).normalize()).length() < 1e-4, "{n}");
        assert!(t.is_in_slope(Vec3::new(10.0, 0.0, 10.0), Vec2::new(60.0, 70.0), None));
        // Holes have no height, and neither do the corners next to them.
        t.set_hole(Vec3::new(20.0, 0.0, 20.0), true);
        assert!(t.hole(Vec3::new(20.5, 0.0, 20.5)));
        assert!(t.surface_height(Vec3::new(20.5, 0.0, 20.5)).is_nan());
        assert!(t.surface_height(Vec3::new(19.5, 0.0, 19.5)).is_nan());
        assert!(t.surface_height(Vec3::new(18.5, 0.0, 18.5)).is_finite());
        assert!(t.normal(Vec3::new(20.0, 0.0, 20.0)).is_nan());
        // With 2 m spacing the same pixels cover twice the ground.
        t.set_vertex_spacing(2.0);
        assert!((t.surface_height(Vec3::new(7.0, 0.0, 4.5)) - (3.5 + 4.5)).abs() < 1e-4);
    }

    #[test]
    fn flat_background_blends_heights_at_region_edges() {
        let mut s = TerrainSettings { region_size: 64, ..Default::default() };
        s.material.ground_level = -5.0;
        let mut t = TerrainData::new(s);
        t.add_region_blank(IVec2::ZERO).unwrap();
        for z in 0..64 {
            for x in 0..64 {
                t.set_height(Vec3::new(x as f32, 0.0, z as f32), 10.0);
            }
        }
        assert!((t.modified_height(IVec2::new(32, 32)) - 10.0).abs() < 1e-3, "inside: the map's height");
        // The region's edge meets the background at ground level, and the blend is narrow at
        // region_blend 0.25: two pixels in, it's the map's height again.
        assert!((t.modified_height(IVec2::new(0, 32)) + 5.0).abs() < 1e-3);
        let near = t.modified_height(IVec2::new(1, 32));
        assert!(near > 9.0 && near < 10.0, "{near}");
        assert!((t.modified_height(IVec2::new(2, 32)) - 10.0).abs() < 1e-3);
        // A wider blend reaches further in.
        t.settings.material.region_blend = 1.0;
        let wide = t.modified_height(IVec2::new(4, 32));
        assert!(wide > -5.0 && wide < 9.0, "{wide}");
    }

    #[test]
    fn controls_and_texture_ids() {
        let mut t = terrain(64, 1.0);
        t.add_region_blank(IVec2::ZERO).unwrap();
        let p = Vec3::new(5.0, 0.0, 5.0);
        assert_eq!(t.control(p), Some(CONTROL_DEFAULT));
        // Flat ground under the autoshader is the overlay texture.
        assert_eq!(t.texture_id(p), Vec3::new(0.0, 1.0, 1.0));
        t.set_control(p, Control::new(4, 9, 0.25, 0.0, 0.0, false, true, false));
        let id = t.texture_id(p);
        assert_eq!((id.x, id.y), (4.0, 9.0));
        assert!((id.z - 64.0 / 255.0).abs() < 1e-6);
        assert!(t.navigation(p));
        t.set_roughness(p, 0.2);
        assert!((t.roughness(p) - 0.2).abs() < 0.01);
        t.set_rgb(p, [10, 20, 30]);
        assert_eq!(t.color(p).unwrap()[..3], [10, 20, 30]);
    }
}
