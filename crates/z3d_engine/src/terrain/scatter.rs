//! Scattering instances over the terrain by rules: density, height and slope ranges, a noise
//! mask, the ground textures, a minimum spacing, and random scale, rotation, tilt and tint. For
//! the recipes, the editor's brush ([`TerrainData::add_at`]) and game code.
//!
//! The same rules and seed give the same instances on every machine: candidates come from a
//! jittered grid fixed to the world (one per grid square, `1 / sqrt(density)` metres across),
//! each square drawing its own random numbers from the seed and its coordinates. So a
//! scatter over a smaller area gives the same instances there as one over the whole terrain.
//! The grid already spreads them evenly (blue noise); `spacing` also keeps a minimum distance,
//! from each other and from the mesh's instances already there.
//!
//! Terrain3D's brush placement (`Terrain3DInstancer::add_instances`, MIT) is where the
//! transform rules come from: spin about the up axis (or the ground's normal with
//! `align_to_normal`), tilt about the instance's X, scale, then a height offset along its up
//! axis.
//!
//! ```toml
//! # A recipe's scatter rules (every key optional):
//! seed = 7
//! density = 0.8               # per square metre (default: the mesh's `density`)
//! height_range = [0.0, 60.0]  # metres
//! slope_range = [0.0, 30.0]   # degrees
//! spacing = 0.0               # metres kept between instances
//! scale = [0.8, 1.3]
//! rotation = 360.0            # random spin, degrees
//! tilt = 5.0                  # random tilt either way, degrees
//! align_to_normal = false
//! noise = { scale = 40.0, threshold = 0.5, softness = 0.15 }
//! ```

use std::collections::HashMap;

use bevy::color::{Color, ColorToPacked, Hsva, Srgba};
use bevy::math::{IVec2, Quat, Vec2, Vec3};
use bevy::prelude::Transform;
use serde::{Deserialize, Serialize};

use super::data::TerrainData;
use super::instancer::{Area, WHITE};

/// Candidates one scatter may look at, so a mistyped density can't hang the game.
pub const MAX_CANDIDATES: u64 = 20_000_000;

/// How to scatter one mesh.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ScatterRules {
    /// The same seed gives the same instances.
    pub seed: u64,
    /// Instances per square metre before the filters; `None`: the mesh's `density`.
    pub density: Option<f32>,
    /// Where (default: the whole terrain).
    pub area: Area,
    /// Only on ground between these heights, in metres.
    pub height_range: Option<[f32; 2]>,
    /// Only on slopes between these angles, in degrees (0 flat, 90 a wall).
    pub slope_range: [f32; 2],
    /// Only where a noise pattern is high enough: patches and clearings.
    pub noise: Option<NoiseMask>,
    /// Only where the ground's main texture (the stronger of the two the material blends) is
    /// one of these ids; empty: anywhere.
    pub textures: Vec<u32>,
    /// Metres kept between instances of this mesh (0: none beyond the grid's spread).
    pub spacing: f32,
    /// Each instance's size, picked between these.
    pub scale: [f32; 2],
    /// A fixed spin about the up axis, in degrees, plus a random one up to `rotation`.
    pub fixed_rotation: f32,
    pub rotation: f32,
    /// A fixed tilt, plus a random one up to `tilt` either way, in degrees.
    pub fixed_tilt: f32,
    pub tilt: f32,
    /// Stand on the ground's normal instead of straight up.
    pub align_to_normal: bool,
    /// Metres up (along the instance's up axis), plus a random amount up to `random_height`
    /// either way; the mesh's own `height_offset` is added too.
    pub height_offset: f32,
    pub random_height: f32,
    /// The tint (sRGB), then a random darkening (0-1) and hue shift (degrees either way).
    pub color: [u8; 4],
    pub random_darken: f32,
    pub random_hue: f32,
}

impl Default for ScatterRules {
    fn default() -> Self {
        ScatterRules {
            seed: 0,
            density: None,
            area: Area::Everywhere,
            height_range: None,
            slope_range: [0.0, 90.0],
            noise: None,
            textures: Vec::new(),
            spacing: 0.0,
            scale: [1.0, 1.0],
            fixed_rotation: 0.0,
            rotation: 360.0,
            fixed_tilt: 0.0,
            tilt: 0.0,
            align_to_normal: false,
            height_offset: 0.0,
            random_height: 0.0,
            color: WHITE,
            random_darken: 0.0,
            random_hue: 0.0,
        }
    }
}

/// A noise pattern that thins instances out: fractal value noise, 0-1.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct NoiseMask {
    /// The size of its patches, in metres.
    pub scale: f32,
    /// Instances go where the noise is above this (0-1; 0.5 covers about half the ground).
    pub threshold: f32,
    /// How gradually they thin out around the threshold (0: a sharp edge).
    pub softness: f32,
    /// Layers of finer detail.
    pub octaves: u32,
    /// Moves the pattern without changing the rest (0: from the scatter's seed).
    pub seed: u64,
    /// Swap where instances go and where they don't.
    pub invert: bool,
}

impl Default for NoiseMask {
    fn default() -> Self {
        NoiseMask { scale: 32.0, threshold: 0.5, softness: 0.1, octaves: 3, seed: 0, invert: false }
    }
}

impl NoiseMask {
    /// The noise at a world position (X, Z), 0-1.
    pub fn value(&self, p: Vec2, seed: u64) -> f32 {
        let seed = if self.seed != 0 { self.seed } else { seed ^ 0x05EE_D0FA_0153 };
        let mut sum = 0.0;
        let mut total = 0.0;
        let mut amplitude = 1.0;
        let mut frequency = 1.0 / self.scale.max(0.01);
        for octave in 0..self.octaves.clamp(1, 8) {
            sum += amplitude * value_noise(p * frequency, seed.wrapping_add(octave as u64 * 0x9E37_79B9));
            total += amplitude;
            amplitude *= 0.5;
            frequency *= 2.0;
        }
        let v = sum / total;
        if self.invert { 1.0 - v } else { v }
    }

    /// The chance an instance is kept at a noise value.
    pub fn keep_chance(&self, value: f32) -> f32 {
        let soft = self.softness.max(0.0);
        if soft <= 0.0 {
            return if value >= self.threshold { 1.0 } else { 0.0 };
        }
        ((value - (self.threshold - soft)) / (2.0 * soft)).clamp(0.0, 1.0)
    }
}

/// A 64-bit mix of a seed and grid coordinates (SplitMix64's finaliser).
fn hash(seed: u64, x: i64, z: i64) -> u64 {
    let mut h = seed ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

fn unit(h: u64) -> f32 {
    (h >> 40) as f32 / (1u64 << 24) as f32
}

/// Smooth value noise, 0-1, the same on every platform.
fn value_noise(p: Vec2, seed: u64) -> f32 {
    let i = p.floor();
    let f = p - i;
    let (x, z) = (i.x as i64, i.y as i64);
    let corner = |dx: i64, dz: i64| unit(hash(seed, x + dx, z + dz));
    let u = f * f * (Vec2::splat(3.0) - 2.0 * f);
    let a = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * u.x;
    let b = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * u.x;
    a + (b - a) * u.y
}

/// A small generator for one candidate's random numbers.
struct Draws(u64);

impl Draws {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        unit(hash(self.0, 0, 0))
    }
    /// -1 to 1.
    fn signed(&mut self) -> f32 {
        self.next() * 2.0 - 1.0
    }
}

/// Where the rules put a mesh's instances, as world transforms (the mesh's own height offset
/// not yet added: [`TerrainData::add_instances_colored`] adds it) with their tints. Doesn't
/// change the terrain.
pub fn scatter_transforms(data: &TerrainData, mesh: u32, rules: &ScatterRules) -> Result<Vec<(Transform, [u8; 4])>, String> {
    let Some(asset) = data.settings.meshes.get(mesh as usize) else {
        return Err(format!("mesh {mesh}: terrain.toml has {} [[meshes]]", data.settings.meshes.len()));
    };
    let density = rules.density.unwrap_or(asset.density);
    if !(density > 0.0 && density.is_finite()) {
        return Ok(Vec::new());
    }
    let step = 1.0 / density.sqrt();
    let size = data.region_size() as f32 * data.vertex_spacing();
    let slope = Vec2::from(rules.slope_range).clamp(Vec2::ZERO, Vec2::splat(90.0));

    // The spacing grid, seeded with the mesh's instances already near the area.
    let spacing = rules.spacing.max(0.0);
    let mut taken: HashMap<IVec2, Vec<Vec2>> = HashMap::new();
    let key = |p: Vec2| (p / spacing).floor().as_ivec2();
    if spacing > 0.0 {
        let near = match rules.area.bounds() {
            Some((min, max)) => Area::rect(min - spacing, max + spacing),
            None => Area::Everywhere,
        };
        for (_, t, _) in data.instances_in(near, Some(mesh)) {
            let p = Vec2::new(t.translation.x, t.translation.z);
            taken.entry(key(p)).or_default().push(p);
        }
    }

    let mut placed = Vec::new();
    let mut candidates = 0u64;
    for location in data.instance_regions(rules.area) {
        // This region's rectangle, cut to the area's.
        let mut min = Vec2::new(location.x as f32, location.y as f32) * size;
        let mut max = min + size;
        if let Some((a, b)) = rules.area.bounds() {
            min = min.max(a);
            max = max.min(b);
        }
        if min.x >= max.x || min.y >= max.y {
            continue;
        }
        let (g0, g1) = ((min / step).floor().as_i64vec2(), (max / step).ceil().as_i64vec2());
        candidates += ((g1.x - g0.x).max(0) as u64) * ((g1.y - g0.y).max(0) as u64);
        if candidates > MAX_CANDIDATES {
            return Err(format!("a density of {density} per m² over this area is more than {MAX_CANDIDATES} candidates; lower it or scatter a smaller area"));
        }
        for gz in g0.y..g1.y {
            for gx in g0.x..g1.x {
                let mut draw = Draws(hash(rules.seed, gx, gz));
                let p = Vec2::new((gx as f32 + draw.next()) * step, (gz as f32 + draw.next()) * step);
                // Each point belongs to the region it's in, so region edges get no doubles.
                if data.region_location(Vec3::new(p.x, 0.0, p.y)) != location || !rules.area.contains(p) {
                    continue;
                }
                let Some(t) = place(data, rules, slope, p, &mut draw) else { continue };
                if spacing > 0.0 {
                    let k = key(p);
                    let crowded = (-1..=1).any(|dz| (-1..=1).any(|dx| taken.get(&(k + IVec2::new(dx, dz))).is_some_and(|ps| ps.iter().any(|q| q.distance_squared(p) < spacing * spacing))));
                    if crowded {
                        continue;
                    }
                    taken.entry(k).or_default().push(p);
                }
                placed.push(t);
            }
        }
    }
    Ok(placed)
}

/// One candidate through the filters and, if it passes, its transform and tint.
fn place(data: &TerrainData, rules: &ScatterRules, slope: Vec2, p: Vec2, draw: &mut Draws) -> Option<(Transform, [u8; 4])> {
    let ground = Vec3::new(p.x, 0.0, p.y);
    let height = data.surface_height(ground);
    if !height.is_finite() {
        return None; // a hole, or off the terrain
    }
    if let Some([lo, hi]) = rules.height_range
        && !(lo..=hi).contains(&height)
    {
        return None;
    }
    let normal = data.normal(ground);
    if slope.y - slope.x < 89.99 {
        if !normal.is_finite() {
            return None;
        }
        let degrees = normal.angle_between(Vec3::Y).to_degrees();
        if degrees < slope.x || degrees > slope.y {
            return None;
        }
    }
    // Drawn whether or not they're used, so changing one rule doesn't reshuffle the others.
    let (keep, spin, tilt, scale, lift, darken, hue) = (draw.next(), draw.next(), draw.signed(), draw.next(), draw.signed(), draw.next(), draw.signed());
    if let Some(noise) = &rules.noise
        && keep >= noise.keep_chance(noise.value(p, rules.seed))
    {
        return None;
    }
    if !rules.textures.is_empty() {
        let id = data.texture_id(ground);
        if !id.is_finite() {
            return None;
        }
        let main = if id.z > 0.5 { id.y } else { id.x } as u32;
        if !rules.textures.contains(&main) {
            return None;
        }
    }

    // Orientation: up, or the ground's normal; spin about it; tilt about the instance's X.
    let up = if rules.align_to_normal && normal.is_finite() { normal.normalize() } else { Vec3::Y };
    let mut rotation = Quat::from_rotation_arc(Vec3::Y, up);
    let spin = (rules.fixed_rotation + rules.rotation * spin).to_radians();
    rotation = Quat::from_axis_angle(up, spin) * rotation;
    let tilt = (rules.fixed_tilt + rules.tilt * tilt).to_radians();
    if tilt.abs() > 1e-5 {
        rotation = Quat::from_axis_angle(rotation * Vec3::X, tilt) * rotation;
    }
    let [s0, s1] = rules.scale;
    let s = (s0 + (s1 - s0) * scale).clamp(0.01, 100.0);
    let offset = rules.height_offset + rules.random_height * lift;
    let translation = Vec3::new(p.x, height, p.y) + rotation * Vec3::Y * s * offset;

    // Tint: darker, and the hue turned, by random amounts (Terrain3D's random_darken and
    // random_hue).
    let mut color = rules.color;
    if rules.random_darken > 0.0 || rules.random_hue > 0.0 {
        let c = Srgba::from_u8_array(rules.color);
        let mut hsva = Hsva::from(c);
        hsva.value = (hsva.value - rules.random_darken.clamp(0.0, 1.0) * darken).clamp(0.0, 1.0);
        hsva.hue = (hsva.hue + rules.random_hue * hue).rem_euclid(360.0);
        color = Srgba::from(Color::from(hsva)).to_u8_array();
    }
    Some((Transform { translation, rotation, scale: Vec3::splat(s) }, color))
}

/// Scatters a mesh over the terrain (or the rules' area) and adds the instances. Returns how
/// many were added. For the recipes: the same rules and seed always give the same result.
pub fn scatter(data: &mut TerrainData, mesh: u32, rules: &ScatterRules) -> Result<usize, String> {
    let placed = scatter_transforms(data, mesh, rules)?;
    data.add_instances_colored(mesh, &placed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::instance_assets::MeshAssetSettings;
    use crate::terrain::settings::{TerrainSettings, WorldBackground};
    use bevy::math::Vec3Swizzles;

    /// Two 64 m regions: flat at 0 for x < 32, then a 45° ramp rising along +X.
    fn terrain() -> TerrainData {
        let mut s = TerrainSettings { region_size: 64, ..Default::default() };
        s.material.world_background = WorldBackground::None;
        s.meshes = vec![MeshAssetSettings { density: 1.0, ..Default::default() }];
        let mut t = TerrainData::new(s);
        t.add_region_blank(IVec2::new(0, 0)).unwrap();
        t.add_region_blank(IVec2::new(1, 0)).unwrap();
        for z in 0..64 {
            for x in 0..128 {
                t.set_height(Vec3::new(x as f32, 0.0, z as f32), (x as f32 - 32.0).max(0.0));
            }
        }
        t
    }

    #[test]
    fn deterministic_by_seed() {
        let t = terrain();
        let rules = ScatterRules { seed: 42, density: Some(0.5), scale: [0.5, 2.0], tilt: 10.0, random_hue: 20.0, ..Default::default() };
        let a = scatter_transforms(&t, 0, &rules).unwrap();
        let b = scatter_transforms(&t, 0, &rules).unwrap();
        assert_eq!(a, b);
        // About density × area (128 × 64 m at 0.5 per m²), minus the region edges' last metres.
        assert!((3600..4400).contains(&a.len()), "{}", a.len());
        let c = scatter_transforms(&t, 0, &ScatterRules { seed: 43, ..rules.clone() }).unwrap();
        assert_ne!(a, c);
        // A smaller area gives the same instances there as the whole terrain.
        let area = Area::rect(Vec2::new(10.0, 10.0), Vec2::new(40.0, 30.0));
        let part = scatter_transforms(&t, 0, &ScatterRules { area, ..rules.clone() }).unwrap();
        let inside: Vec<_> = a.iter().filter(|(tr, _)| area.contains(Vec2::new(tr.translation.x, tr.translation.z))).cloned().collect();
        assert_eq!(part, inside);
        // Every instance is on the ground, scaled within range.
        for (tr, _) in &a {
            assert!((tr.translation.y - t.surface_height(tr.translation)).abs() < 1e-3);
            assert!(tr.scale.x >= 0.5 && tr.scale.x <= 2.0);
        }
    }

    #[test]
    fn height_and_slope_filters() {
        let t = terrain();
        let flat = scatter_transforms(&t, 0, &ScatterRules { slope_range: [0.0, 10.0], ..Default::default() }).unwrap();
        assert!(!flat.is_empty());
        assert!(flat.iter().all(|(tr, _)| tr.translation.x <= 33.0), "only the flat part");
        let steep = scatter_transforms(&t, 0, &ScatterRules { slope_range: [40.0, 50.0], ..Default::default() }).unwrap();
        assert!(!steep.is_empty());
        assert!(steep.iter().all(|(tr, _)| tr.translation.x >= 31.0), "only the ramp");
        let band = scatter_transforms(&t, 0, &ScatterRules { height_range: Some([10.0, 20.0]), ..Default::default() }).unwrap();
        assert!(!band.is_empty());
        assert!(band.iter().all(|(tr, _)| (10.0..=20.0).contains(&tr.translation.y)));
        // Aligned to the 45° ramp's normal.
        let aligned = scatter_transforms(&t, 0, &ScatterRules { slope_range: [44.0, 46.0], align_to_normal: true, rotation: 0.0, ..Default::default() }).unwrap();
        let up = aligned[0].0.rotation * Vec3::Y;
        assert!((up - Vec3::new(-1.0, 1.0, 0.0).normalize()).length() < 1e-3, "{up}");
    }

    #[test]
    fn noise_spacing_and_holes() {
        let mut t = terrain();
        let all = scatter_transforms(&t, 0, &ScatterRules::default()).unwrap().len();
        let noise = NoiseMask { scale: 16.0, threshold: 0.5, softness: 0.0, ..Default::default() };
        let masked = scatter_transforms(&t, 0, &ScatterRules { noise: Some(noise.clone()), ..Default::default() }).unwrap();
        assert!(masked.len() > all / 5 && masked.len() < all * 4 / 5, "{} of {all}", masked.len());
        assert!(masked.iter().all(|(tr, _)| noise.value(Vec2::new(tr.translation.x, tr.translation.z), 0) >= 0.5));
        let inverted = scatter_transforms(&t, 0, &ScatterRules { noise: Some(NoiseMask { invert: true, ..noise }), ..Default::default() }).unwrap();
        assert_eq!(masked.len() + inverted.len(), all);

        // Spacing: no two closer than 3 m, and none closer than 3 m to those already there.
        let spaced = scatter_transforms(&t, 0, &ScatterRules { density: Some(2.0), spacing: 3.0, ..Default::default() }).unwrap();
        for (i, (a, _)) in spaced.iter().enumerate() {
            for (b, _) in &spaced[i + 1..] {
                assert!(a.translation.xz().distance(b.translation.xz()) >= 3.0);
            }
        }
        t.add_instances_colored(0, &spaced).unwrap();
        let more = scatter_transforms(&t, 0, &ScatterRules { seed: 9, density: Some(2.0), spacing: 3.0, ..Default::default() }).unwrap();
        assert!(more.len() < spaced.len() / 4, "{} after {}", more.len(), spaced.len());

        // Holes get nothing.
        let mut holed = terrain();
        for z in 0..64 {
            for x in 0..64 {
                holed.set_hole(Vec3::new(x as f32, 0.0, z as f32), true);
            }
        }
        let rest = scatter_transforms(&holed, 0, &ScatterRules::default()).unwrap();
        assert!(rest.iter().all(|(tr, _)| tr.translation.x >= 64.0));
        // The brush: add_at puts them in its circle only.
        let n = holed.add_at(0, Area::circle(Vec2::new(90.0, 30.0), 5.0), 2.0, &ScatterRules::default()).unwrap();
        assert!(n > 100 && n < 220, "{n}");
        assert!(holed.instances_in(Area::Everywhere, None).iter().all(|(_, tr, _)| tr.translation.xz().distance(Vec2::new(90.0, 30.0)) < 5.0));
    }
}
