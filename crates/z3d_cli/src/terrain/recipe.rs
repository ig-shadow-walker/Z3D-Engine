//! Terrain recipes: `assets/terrain/<name>/recipe.toml` describes land as layers applied in
//! order (noise, an island's shore, plateaus and terraces, roads, rivers, craters, mountains,
//! flattened sites, erosion, holes), then texturing rules (by height, slope and noise) written into
//! the control map, then scatter rules the engine's instancer applies. `z3d terrain generate`
//! makes the terrain from it; the same recipe and seed give the same terrain every time.
//!
//! ```toml
//! # assets/terrain/hills/recipe.toml
//! seed = 7
//! size = 512            # metres across (or [width, depth]), centred on `center`
//! base_height = 0.0     # the height before the first layer
//!
//! [[layers]]
//! type = "noise"
//! kind = "fbm"          # fbm, ridged, billow or value
//! scale = 200.0         # metres across the biggest features
//! height = 40.0         # the noise goes from 0 to this many metres
//!
//! [[textures]]
//! texture = 0           # rock on steep ground
//! slope = [35.0, 90.0]
//! ```
//!
//! Every layer and rule, with its settings and defaults, is in the structs below.

use serde::Deserialize;

use super::files::{CONTROL_DEFAULT, COLOR_DEFAULT, Grid, control_with_textures};
use super::noise::{Kind, Noise, Random};
use crate::engine::Result;

fn d_scale() -> f32 {
    200.0
}
fn d_height() -> f32 {
    40.0
}
fn d_octaves() -> u32 {
    5
}
fn d_lacunarity() -> f32 {
    2.0
}
fn d_gain() -> f32 {
    0.5
}
fn d_one() -> f32 {
    1.0
}
fn d_true() -> bool {
    true
}

/// A recipe.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// The seed every layer's own seed is added to: change it for different land of the same kind.
    #[serde(default)]
    pub seed: u64,
    /// Metres across (a number) or [width, depth]; the regions covering it are made. Default:
    /// the terrain's regions as they are (512 m if it has none).
    pub size: Option<Size>,
    /// The middle of the land, [x, z] in metres.
    #[serde(default)]
    pub center: [f32; 2],
    /// The height everywhere before the first layer.
    #[serde(default)]
    pub base_height: f32,
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// Texturing rules, in order: later rules paint over earlier ones where they overlap.
    #[serde(default)]
    pub textures: Vec<TextureRule>,
    /// Instances scattered by the engine's instancer after the land is made: each is a mesh
    /// (`mesh`, its id or name in terrain.toml's [[meshes]]) and the instancer's scatter
    /// rules (`density`, `height_range`, `slope_range`, `scale`, `noise`, ...).
    #[serde(default)]
    pub scatter: Vec<toml::Table>,
}

#[derive(Deserialize, Debug, Clone, Copy)]
#[serde(untagged)]
pub enum Size {
    Square(f32),
    Rect([f32; 2]),
}

/// One layer of land, applied to the heights the layers before it made.
#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Layer {
    Noise(NoiseLayer),
    Island(Island),
    Plateau(Plateau),
    Terraces(Terraces),
    Flatten(Flatten),
    Mountain(Mountain),
    Crater(Crater),
    Path(PathLayer),
    River(River),
    Erosion(Erosion),
    Hole(Hole),
}

/// How a layer's heights combine with those below.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Blend {
    #[default]
    Add,
    Subtract,
    Max,
    Min,
    Multiply,
    Replace,
}

impl Blend {
    fn apply(self, below: f32, value: f32) -> f32 {
        match self {
            Blend::Add => below + value,
            Blend::Subtract => below - value,
            Blend::Max => below.max(value),
            Blend::Min => below.min(value),
            Blend::Multiply => below * value,
            Blend::Replace => value,
        }
    }
}

/// Fractal noise: hills (fbm), ridges, puffy bumps (billow) or blocky value noise.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct NoiseLayer {
    #[serde(default = "d_kind")]
    pub kind: Kind,
    /// Metres across the biggest features.
    #[serde(default = "d_scale")]
    pub scale: f32,
    /// The noise goes from 0 to this many metres (`low` moves the bottom).
    #[serde(default = "d_height")]
    pub height: f32,
    #[serde(default)]
    pub low: f32,
    /// Layers of finer detail, each `lacunarity` times smaller and `gain` times weaker.
    #[serde(default = "d_octaves")]
    pub octaves: u32,
    #[serde(default = "d_lacunarity")]
    pub lacunarity: f32,
    #[serde(default = "d_gain")]
    pub gain: f32,
    /// Added to the recipe's seed.
    #[serde(default)]
    pub seed: u64,
    /// Moves the pattern, in metres.
    #[serde(default)]
    pub offset: [f32; 2],
    /// Bends the pattern by up to this many metres, for less regular shapes.
    #[serde(default)]
    pub warp: f32,
    /// Shapes the noise: values are raised to this power (above 1 flattens lowlands and
    /// sharpens peaks).
    #[serde(default = "d_one")]
    pub power: f32,
    #[serde(default)]
    pub blend: Blend,
}

fn d_kind() -> Kind {
    Kind::Fbm
}

/// An island: the land falls to `floor` beyond `radius` from the centre, over `falloff`
/// metres, along a coast roughened by noise.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Island {
    /// Default: 40% of the land's smaller side.
    pub radius: Option<f32>,
    /// Default: 40% of the radius.
    pub falloff: Option<f32>,
    #[serde(default = "d_floor")]
    pub floor: f32,
    /// Default: the land's centre.
    pub center: Option<[f32; 2]>,
    /// How much the coast wanders, as a fraction of the radius.
    #[serde(default = "d_coast")]
    pub coast_noise: f32,
    #[serde(default)]
    pub seed: u64,
}

fn d_floor() -> f32 {
    -10.0
}
fn d_coast() -> f32 {
    0.25
}

/// Presses down everything above `height` (all of it, or within `radius` of `at`): mesas and
/// table lands.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Plateau {
    pub height: f32,
    /// 1 flat, 0 no change.
    #[serde(default = "d_one")]
    pub strength: f32,
    /// Metres over which the edge rounds off.
    #[serde(default = "d_knee")]
    pub smoothness: f32,
    pub at: Option<[f32; 2]>,
    #[serde(default = "d_radius")]
    pub radius: f32,
    #[serde(default = "d_falloff")]
    pub falloff: f32,
}

fn d_knee() -> f32 {
    3.0
}
fn d_radius() -> f32 {
    50.0
}
fn d_falloff() -> f32 {
    20.0
}

/// Steps in the land every `step` metres; `sharpness` 0 smooth to 1 hard steps.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Terraces {
    #[serde(default = "d_step")]
    pub step: f32,
    #[serde(default = "d_sharp")]
    pub sharpness: f32,
    /// Only between these heights.
    pub range: Option<[f32; 2]>,
}

fn d_step() -> f32 {
    8.0
}
fn d_sharp() -> f32 {
    0.7
}

/// A flat site (a village, an arena): the ground within `radius` of `at` set to `height`
/// (default: the height there), blending back over `falloff` metres.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Flatten {
    pub at: [f32; 2],
    #[serde(default = "d_radius")]
    pub radius: f32,
    #[serde(default = "d_falloff")]
    pub falloff: f32,
    pub height: Option<f32>,
    /// Paint the site with this texture.
    pub texture: Option<u32>,
}

/// A mountain at a point: `height` metres up, `radius` wide, its slopes shaped by `sharpness`
/// and roughened with ridged noise.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Mountain {
    pub at: [f32; 2],
    #[serde(default = "d_mountain_radius")]
    pub radius: f32,
    #[serde(default = "d_mountain_height")]
    pub height: f32,
    #[serde(default = "d_one")]
    pub sharpness: f32,
    /// 0 a smooth cone to 1 all ridges.
    #[serde(default = "d_rough")]
    pub roughness: f32,
    #[serde(default)]
    pub seed: u64,
}

fn d_mountain_radius() -> f32 {
    100.0
}
fn d_mountain_height() -> f32 {
    80.0
}
fn d_rough() -> f32 {
    0.4
}

/// A crater: a bowl `depth` metres deep and `radius` wide, with a rim around it.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Crater {
    pub at: [f32; 2],
    #[serde(default = "d_crater_radius")]
    pub radius: f32,
    #[serde(default = "d_crater_depth")]
    pub depth: f32,
    /// The rim's height (default: a third of the depth) and width (default: 40% of the radius).
    pub rim: Option<f32>,
    pub rim_width: Option<f32>,
}

fn d_crater_radius() -> f32 {
    30.0
}
fn d_crater_depth() -> f32 {
    10.0
}

/// A road or track along points: the ground under it levelled to a smoothed height along
/// its length, cut `depth` below, its sides blended back over `falloff` metres, and painted.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct PathLayer {
    /// [x, z] points in metres.
    pub points: Vec<[f32; 2]>,
    #[serde(default = "d_path_width")]
    pub width: f32,
    #[serde(default = "d_path_falloff")]
    pub falloff: f32,
    #[serde(default = "d_path_depth")]
    pub depth: f32,
    /// Metres along the path its height is averaged over: more makes gentler climbs.
    #[serde(default = "d_path_smooth")]
    pub smooth: f32,
    /// Curve smoothly through the points (else straight lines between them).
    #[serde(default = "d_true")]
    pub curve: bool,
    /// The texture painted along it.
    pub texture: Option<u32>,
}

fn d_path_width() -> f32 {
    6.0
}
fn d_path_falloff() -> f32 {
    5.0
}
fn d_path_depth() -> f32 {
    0.2
}
fn d_path_smooth() -> f32 {
    40.0
}

/// A river along points, from its source to its mouth: a bed `depth` below the land that only
/// ever runs downhill, `width` wide, with banks `banks` metres wide. It only cuts, never fills.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct River {
    pub points: Vec<[f32; 2]>,
    #[serde(default = "d_river_width")]
    pub width: f32,
    #[serde(default = "d_river_depth")]
    pub depth: f32,
    #[serde(default = "d_river_banks")]
    pub banks: f32,
    #[serde(default = "d_river_smooth")]
    pub smooth: f32,
    #[serde(default = "d_true")]
    pub curve: bool,
    /// The bed's texture, and the banks'.
    pub texture: Option<u32>,
    pub bank_texture: Option<u32>,
}

fn d_river_width() -> f32 {
    10.0
}
fn d_river_depth() -> f32 {
    3.0
}
fn d_river_banks() -> f32 {
    8.0
}
fn d_river_smooth() -> f32 {
    60.0
}

/// A hole in the ground (a cave's mouth, a tunnel, a well): every pixel within `radius` metres
/// of `at` gets the control map's hole flag, so the ground there isn't drawn, doesn't collide
/// and isn't walkable. Put a mesh (a cave, a tunnel) where it is.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Hole {
    pub at: [f32; 2],
    #[serde(default = "d_hole_radius")]
    pub radius: f32,
}

fn d_hole_radius() -> f32 {
    3.0
}

/// Weathering. `hydraulic`: raindrops run downhill carrying soil, cutting gullies and leaving
/// sediment in valleys. `thermal`: slopes steeper than `talus` crumble until they aren't.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Erosion {
    #[serde(default)]
    pub kind: ErosionKind,
    /// Hydraulic: raindrops (default: one per 4 pixels). Thermal: passes (default 40).
    pub amount: Option<u32>,
    /// How much soil moves, 0-1.
    #[serde(default = "d_half")]
    pub strength: f32,
    /// Thermal: the steepest stable slope, in degrees.
    #[serde(default = "d_talus")]
    pub talus: f32,
    /// Hydraulic: the radius, in pixels, a raindrop wears away.
    #[serde(default = "d_erosion_radius")]
    pub radius: u32,
    #[serde(default)]
    pub seed: u64,
}

fn d_half() -> f32 {
    0.5
}
fn d_talus() -> f32 {
    35.0
}
fn d_erosion_radius() -> u32 {
    3
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ErosionKind {
    #[default]
    Hydraulic,
    Thermal,
}

/// A texturing rule: paint `texture` where the height, slope, noise and area allow, with soft
/// edges. Where no rule paints, the autoshader stays on.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct TextureRule {
    /// The texture's id (its place in terrain.toml's [[textures]]; without any, z3d's own:
    /// 0 rock, 1 grass, 2 dirt, 3 snow).
    pub texture: Option<u32>,
    /// Leave the autoshader on here instead of painting a texture.
    #[serde(default)]
    pub auto: bool,
    /// Heights in metres.
    pub height: Option<[f32; 2]>,
    /// Slopes in degrees.
    pub slope: Option<[f32; 2]>,
    /// Only where noise is high enough: patches.
    pub noise: Option<NoiseMask>,
    /// Only within `radius` metres of `at`.
    pub at: Option<[f32; 2]>,
    pub radius: Option<f32>,
    /// How wide the edges fade, in metres (height) and degrees (slope).
    #[serde(default = "d_soft")]
    pub softness: f32,
    /// 0-1: how strongly it paints.
    #[serde(default = "d_one")]
    pub strength: f32,
    /// The texture's turn (degrees) and scale change (percent, -60 to 80) where it paints.
    pub uv_angle: Option<f32>,
    pub uv_scale: Option<f32>,
}

fn d_soft() -> f32 {
    4.0
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct NoiseMask {
    #[serde(default = "d_mask_scale")]
    pub scale: f32,
    /// Paints where the noise (0-1) is above this.
    #[serde(default = "d_half")]
    pub threshold: f32,
    #[serde(default = "d_mask_soft")]
    pub softness: f32,
    #[serde(default)]
    pub seed: u64,
}

fn d_mask_scale() -> f32 {
    40.0
}
fn d_mask_soft() -> f32 {
    0.1
}

/// A recipe from recipe.toml's text.
pub fn parse(text: &str) -> Result<Recipe> {
    let recipe: Recipe = toml::from_str(text).map_err(|e| e.to_string().trim().to_string())?;
    for (i, layer) in recipe.layers.iter().enumerate() {
        let points = match layer {
            Layer::Path(p) => Some(&p.points),
            Layer::River(r) => Some(&r.points),
            _ => None,
        };
        if points.is_some_and(|p| p.len() < 2) {
            return Err(format!("layer {} needs at least two `points`", i + 1));
        }
    }
    for (i, rule) in recipe.textures.iter().enumerate() {
        if rule.texture.is_none() && !rule.auto {
            return Err(format!("[[textures]] rule {} needs a `texture` (or `auto = true`)", i + 1));
        }
        if rule.texture.is_some_and(|t| t > 31) {
            return Err(format!("[[textures]] rule {}: texture ids go up to 31", i + 1));
        }
    }
    for (i, rule) in recipe.scatter.iter().enumerate() {
        if !rule.contains_key("mesh") {
            return Err(format!("[[scatter]] rule {} needs a `mesh` (its id or name in terrain.toml's [[meshes]])", i + 1));
        }
    }
    Ok(recipe)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 1 inside [lo, hi], fading to 0 over `soft` outside each end (so a range starting at 0°
/// covers flat ground fully).
fn in_range(v: f32, range: [f32; 2], soft: f32) -> f32 {
    let (lo, hi) = (range[0].min(range[1]), range[0].max(range[1]));
    let soft = soft.max(0.0);
    smoothstep(lo - soft, lo, v) * (1.0 - smoothstep(hi, hi + soft, v))
}

/// What a recipe made, besides the maps.
#[derive(Debug, Default)]
pub struct Made {
    /// The pixels each texture ended up showing most (by id), and the autoshader's.
    pub coverage: Vec<(u32, usize)>,
    pub auto_pixels: usize,
}

/// The land being made: the grid and what's been painted on it.
struct Land<'a> {
    grid: &'a mut Grid,
    seed: u64,
    /// Paint from layers (roads, rivers, sites): texture and weight, laid over the rules'.
    paint: Vec<Option<(u32, f32)>>,
}

/// Makes the land a recipe describes over a grid (whose heights it replaces). Same recipe, same
/// result.
pub fn build(recipe: &Recipe, grid: &mut Grid) -> Result<Made> {
    let n = grid.width * grid.depth;
    grid.height.iter_mut().for_each(|h| *h = recipe.base_height);
    grid.control.iter_mut().for_each(|c| *c = CONTROL_DEFAULT);
    grid.color.iter_mut().for_each(|c| *c = COLOR_DEFAULT);
    let extent = (grid.width as f32 * grid.spacing, grid.depth as f32 * grid.spacing);
    let size = match recipe.size {
        Some(Size::Square(s)) => (s, s),
        Some(Size::Rect([w, d])) => (w, d),
        None => extent,
    };
    let mut land = Land { grid, seed: recipe.seed, paint: vec![None; n] };
    for layer in &recipe.layers {
        match layer {
            Layer::Noise(l) => land.noise(l),
            Layer::Island(l) => land.island(l, recipe.center, size),
            Layer::Plateau(l) => land.plateau(l),
            Layer::Terraces(l) => land.terraces(l),
            Layer::Flatten(l) => land.flatten(l),
            Layer::Mountain(l) => land.mountain(l),
            Layer::Crater(l) => land.crater(l),
            Layer::Path(l) => land.path(l),
            Layer::River(l) => land.river(l),
            Layer::Erosion(l) => land.erosion(l),
            Layer::Hole(l) => land.hole(l),
        }
    }
    Ok(land.texture(&recipe.textures))
}

impl Land<'_> {
    fn each(&mut self, mut f: impl FnMut(f32, f32, f32) -> f32) {
        for z in 0..self.grid.depth {
            for x in 0..self.grid.width {
                let (wx, wz) = self.grid.world(x, z);
                let i = self.grid.index(x, z);
                self.grid.height[i] = f(wx, wz, self.grid.height[i]);
            }
        }
    }

    fn noise(&mut self, l: &NoiseLayer) {
        let noise = Noise::new(self.seed.wrapping_add(l.seed));
        let warp = Noise::new(self.seed.wrapping_add(l.seed).wrapping_add(0x5EED));
        let scale = l.scale.max(0.01);
        self.each(|wx, wz, h| {
            let (mut x, mut z) = ((wx + l.offset[0]) / scale, (wz + l.offset[1]) / scale);
            if l.warp != 0.0 {
                let w = l.warp / scale;
                x += (warp.fractal(Kind::Fbm, x * 0.5, z * 0.5, 3, 2.0, 0.5) - 0.5) * 2.0 * w;
                z += (warp.fractal(Kind::Fbm, x * 0.5 + 31.7, z * 0.5 - 12.3, 3, 2.0, 0.5) - 0.5) * 2.0 * w;
            }
            let v = noise.fractal(l.kind, x, z, l.octaves, l.lacunarity, l.gain).powf(l.power.max(0.01));
            l.blend.apply(h, l.low + v * (l.height - l.low))
        });
    }

    fn island(&mut self, l: &Island, center: [f32; 2], size: (f32, f32)) {
        let radius = l.radius.unwrap_or(size.0.min(size.1) * 0.4).max(1.0);
        let falloff = l.falloff.unwrap_or(radius * 0.4).max(0.01);
        let c = l.center.unwrap_or(center);
        let noise = Noise::new(self.seed.wrapping_add(l.seed).wrapping_add(0x1514));
        self.each(|wx, wz, h| {
            let (dx, dz) = (wx - c[0], wz - c[1]);
            let d = (dx * dx + dz * dz).sqrt();
            // The coast wanders with the direction from the centre, so it's the same shape at
            // any size.
            let angle = dz.atan2(dx);
            let wander = noise.fractal(Kind::Fbm, angle.cos() * 2.0 + 10.0, angle.sin() * 2.0 + 10.0, 4, 2.0, 0.5) - 0.5;
            let r = radius * (1.0 + l.coast_noise * wander * 2.0);
            lerp(h, l.floor, smoothstep(r - falloff, r, d))
        });
    }

    fn plateau(&mut self, l: &Plateau) {
        self.each(|wx, wz, h| {
            let pressed = if h > l.height { l.height + (h - l.height) * (1.0 - l.strength.clamp(0.0, 1.0)) } else { h };
            let k = l.smoothness.max(0.01);
            let flat = lerp(h, pressed, smoothstep(l.height - k, l.height + k, h));
            match l.at {
                Some(at) => {
                    let d = ((wx - at[0]).powi(2) + (wz - at[1]).powi(2)).sqrt();
                    lerp(h, flat, 1.0 - smoothstep(l.radius, l.radius + l.falloff, d))
                }
                None => flat,
            }
        });
    }

    fn terraces(&mut self, l: &Terraces) {
        let step = l.step.max(0.01);
        // The rise takes up this part of each step; the rest is flat.
        let rise = (1.0 - l.sharpness.clamp(0.0, 1.0)).max(0.02);
        self.each(|_, _, h| {
            if let Some(range) = l.range
                && (h < range[0].min(range[1]) || h > range[0].max(range[1]))
            {
                return h;
            }
            let level = (h / step).floor();
            let f = h / step - level;
            step * (level + smoothstep(1.0 - rise, 1.0, f))
        });
    }

    fn flatten(&mut self, l: &Flatten) {
        let (x, z) = self.grid.pixel(l.at[0], l.at[1]);
        let height = l.height.unwrap_or(self.grid.height[self.grid.index(x, z)]);
        let mut weights = Vec::new();
        self.each(|wx, wz, h| {
            let d = ((wx - l.at[0]).powi(2) + (wz - l.at[1]).powi(2)).sqrt();
            let w = 1.0 - smoothstep(l.radius, l.radius + l.falloff, d);
            weights.push(w);
            lerp(h, height, w)
        });
        if let Some(t) = l.texture {
            for (i, w) in weights.into_iter().enumerate() {
                let w = smoothstep(0.5, 1.0, w);
                if w > 0.0 {
                    self.lay(i, t, w);
                }
            }
        }
    }

    fn mountain(&mut self, l: &Mountain) {
        let noise = Noise::new(self.seed.wrapping_add(l.seed).wrapping_add(0x7A11));
        let radius = l.radius.max(1.0);
        self.each(|wx, wz, h| {
            let d = ((wx - l.at[0]).powi(2) + (wz - l.at[1]).powi(2)).sqrt();
            if d >= radius {
                return h;
            }
            let t = smoothstep(0.0, 1.0, 1.0 - d / radius).powf(l.sharpness.max(0.05));
            let ridges = noise.fractal(Kind::Ridged, wx / (radius * 0.5), wz / (radius * 0.5), 5, 2.0, 0.5);
            let rough = l.roughness.clamp(0.0, 1.0);
            h + l.height * t * (1.0 - rough + rough * ridges * 1.6).max(0.0)
        });
    }

    fn crater(&mut self, l: &Crater) {
        let radius = l.radius.max(0.5);
        let rim = l.rim.unwrap_or(l.depth / 3.0);
        let rim_width = l.rim_width.unwrap_or(radius * 0.4).max(0.1);
        self.each(|wx, wz, h| {
            let d = ((wx - l.at[0]).powi(2) + (wz - l.at[1]).powi(2)).sqrt();
            let bowl = if d < radius { -l.depth * (1.0 - (d / radius).powi(2)) } else { 0.0 };
            h + bowl + rim * (-((d - radius) / rim_width).powi(2)).exp()
        });
    }

    /// Lays a texture over a pixel with a weight (the strongest wins).
    fn lay(&mut self, i: usize, texture: u32, weight: f32) {
        match self.paint[i] {
            Some((_, w)) if w >= weight => {}
            _ => self.paint[i] = Some((texture, weight)),
        }
    }

    fn path(&mut self, l: &PathLayer) {
        let line = polyline(&l.points, l.curve, self.grid.spacing);
        let target = along_heights(self.grid, &line, l.smooth, false);
        let core = l.width * 0.5;
        let reach = core + l.falloff.max(0.0);
        let near = nearest(self.grid, &line, reach);
        for (i, found) in near.into_iter().enumerate() {
            let Some((d, s)) = found else { continue };
            let ht = interpolate(&target, s);
            let w = if d <= core { 1.0 } else { 1.0 - smoothstep(core, reach, d) };
            let cut = 1.0 - smoothstep(core * 0.7, core, d);
            self.grid.height[i] = lerp(self.grid.height[i], ht - l.depth * cut, w);
            if let Some(t) = l.texture {
                let pw = 1.0 - smoothstep(core, core + l.falloff * 0.4, d);
                if pw > 0.0 {
                    self.lay(i, t, pw);
                }
            }
        }
    }

    fn river(&mut self, l: &River) {
        let line = polyline(&l.points, l.curve, self.grid.spacing);
        let target = along_heights(self.grid, &line, l.smooth, true);
        let core = l.width * 0.5;
        let reach = core + l.banks.max(0.0);
        let near = nearest(self.grid, &line, reach);
        for (i, found) in near.into_iter().enumerate() {
            let Some((d, s)) = found else { continue };
            let bed = interpolate(&target, s) - l.depth;
            let h = self.grid.height[i];
            // A rounded bed, rising through the banks to the land.
            let profile = if d <= core { bed + l.depth * 0.25 * (d / core.max(0.01)).powi(2) } else { lerp(bed + l.depth * 0.25, h, smoothstep(core, reach, d)) };
            self.grid.height[i] = h.min(profile);
            if let Some(t) = l.texture {
                let w = 1.0 - smoothstep(core * 0.9, core * 1.1, d);
                if w > 0.0 {
                    self.lay(i, t, w);
                }
            }
            if let Some(t) = l.bank_texture {
                let w = smoothstep(core * 0.9, core * 1.1, d) * (1.0 - smoothstep(core + l.banks * 0.6, reach, d));
                if w > 0.0 {
                    self.lay(i, t, w * 0.99);
                }
            }
        }
    }

    fn hole(&mut self, l: &Hole) {
        let r2 = l.radius.max(0.0).powi(2);
        for z in 0..self.grid.depth {
            for x in 0..self.grid.width {
                let (wx, wz) = self.grid.world(x, z);
                if (wx - l.at[0]).powi(2) + (wz - l.at[1]).powi(2) <= r2 {
                    let i = self.grid.index(x, z);
                    self.grid.control[i] |= 1 << 2;
                }
            }
        }
    }

    fn erosion(&mut self, l: &Erosion) {
        let seed = self.seed.wrapping_add(l.seed).wrapping_add(0xE905);
        match l.kind {
            ErosionKind::Thermal => thermal(self.grid, l.amount.unwrap_or(40), l.talus, l.strength),
            ErosionKind::Hydraulic => {
                let droplets = l.amount.unwrap_or((self.grid.width * self.grid.depth / 4) as u32);
                hydraulic(self.grid, droplets, l.radius, l.strength, seed);
            }
        }
    }

    /// The texturing rules, then the layers' paint, into the control map.
    fn texture(&mut self, rules: &[TextureRule]) -> Made {
        let n = self.grid.width * self.grid.depth;
        let masks: Vec<Option<Noise>> = rules.iter().map(|r| r.noise.as_ref().map(|m| Noise::new(self.seed.wrapping_add(m.seed).wrapping_add(0x7E47)))).collect();
        let mut coverage = [0usize; 32];
        let mut auto_pixels = 0;
        for z in 0..self.grid.depth {
            for x in 0..self.grid.width {
                let i = self.grid.index(x, z);
                let (wx, wz) = self.grid.world(x, z);
                let h = self.grid.height[i];
                let slope = self.grid.slope(x, z);
                // Each rule paints over the ones before: what's left of each is its weight
                // times what the later rules left uncovered. Index 32 is the autoshader.
                let mut share = [0.0f32; 33];
                let mut uncovered = 1.0f32;
                for (rule, mask) in rules.iter().zip(&masks).rev() {
                    let mut w = rule.strength.clamp(0.0, 1.0);
                    if let Some(range) = rule.height {
                        w *= in_range(h, range, rule.softness);
                    }
                    if let Some(range) = rule.slope {
                        w *= in_range(slope, range, rule.softness);
                    }
                    if let (Some(m), Some(noise)) = (&rule.noise, mask) {
                        let v = noise.fractal(Kind::Fbm, wx / m.scale.max(0.01), wz / m.scale.max(0.01), 4, 2.0, 0.5);
                        w *= smoothstep(m.threshold - m.softness, m.threshold + m.softness, v);
                    }
                    if let Some(at) = rule.at {
                        let d = ((wx - at[0]).powi(2) + (wz - at[1]).powi(2)).sqrt();
                        let r = rule.radius.unwrap_or(50.0);
                        w *= 1.0 - smoothstep(r - rule.softness * 0.5, r + rule.softness * 0.5, d);
                    }
                    if w <= 0.0 {
                        continue;
                    }
                    let slot = if rule.auto { 32 } else { rule.texture.unwrap_or(0) as usize };
                    share[slot] += w * uncovered;
                    uncovered *= 1.0 - w;
                }
                share[32] += uncovered;
                // The layers' paint (roads, rivers) goes over the rules'.
                if let Some((t, w)) = self.paint[i] {
                    for s in share.iter_mut() {
                        *s *= 1.0 - w;
                    }
                    share[t as usize] += w;
                }
                let mut order: Vec<usize> = (0..32).filter(|&t| share[t] > 0.0).collect();
                order.sort_by(|a, b| share[*b].total_cmp(&share[*a]).then(a.cmp(b)));
                let c = self.grid.control[i];
                if order.is_empty() || share[32] >= share[order[0]] {
                    auto_pixels += 1;
                    continue;
                }
                let first = order[0];
                let second = order.get(1).copied().unwrap_or(first);
                let blend = if second == first { 0.0 } else { share[second] / (share[first] + share[second]) };
                let mut control = control_with_textures(c, first as u32, second as u32, blend, false);
                // A rule's texture angle and scale where it paints most.
                if let Some(rule) = rules.iter().rev().find(|r| r.texture == Some(first as u32)) {
                    if let Some(a) = rule.uv_angle {
                        control = (control & !(0xF << 10)) | (((a / 22.5).round().clamp(0.0, 15.0) as u32) << 10);
                    }
                    if let Some(s) = rule.uv_scale {
                        const ALIGN: [u32; 8] = [5, 6, 7, 0, 1, 2, 3, 4];
                        control = (control & !(0x7 << 7)) | (ALIGN[((s + 60.0) / 20.0).round().clamp(0.0, 7.0) as usize] << 7);
                    }
                }
                self.grid.control[i] = control;
                coverage[first] += 1;
            }
        }
        let _ = n;
        Made { coverage: coverage.iter().enumerate().filter(|(_, c)| **c > 0).map(|(t, c)| (t as u32, *c)).collect(), auto_pixels }
    }
}

/// A line through points: straight, or a Catmull-Rom curve through them, in steps of about
/// one pixel.
fn polyline(points: &[[f32; 2]], curve: bool, spacing: f32) -> Vec<[f32; 2]> {
    if !curve || points.len() < 3 {
        return points.to_vec();
    }
    let mut out = Vec::new();
    for i in 0..points.len() - 1 {
        let p0 = points[i.saturating_sub(1)];
        let (p1, p2) = (points[i], points[i + 1]);
        let p3 = points[(i + 2).min(points.len() - 1)];
        let length = ((p2[0] - p1[0]).powi(2) + (p2[1] - p1[1]).powi(2)).sqrt();
        let steps = ((length / (spacing * 2.0)).ceil() as usize).max(1);
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - a - 3.0 * c + d) * t3);
            out.push([f(p0[0], p1[0], p2[0], p3[0]), f(p0[1], p1[1], p2[1], p3[1])]);
        }
    }
    out.push(*points.last().unwrap());
    out
}

/// The heights along a line, each averaged with those within `smooth` metres along it
/// (`downhill`: then never rising from the start to the end, for rivers): (distance along,
/// height) at each of its points.
fn along_heights(grid: &Grid, line: &[[f32; 2]], smooth: f32, downhill: bool) -> Vec<(f32, f32)> {
    let mut along = Vec::with_capacity(line.len());
    let mut s = 0.0;
    for (i, p) in line.iter().enumerate() {
        if i > 0 {
            s += ((p[0] - line[i - 1][0]).powi(2) + (p[1] - line[i - 1][1]).powi(2)).sqrt();
        }
        let h = grid.sample(p[0] / grid.spacing - grid.start.0 as f32, p[1] / grid.spacing - grid.start.1 as f32);
        along.push((s, h));
    }
    let half = smooth.max(0.0) * 0.5;
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(along.len());
    let (mut lo, mut hi, mut sum) = (0usize, 0usize, 0.0f32);
    for &(s, _) in &along {
        // A window sliding along the line.
        while hi < along.len() && along[hi].0 <= s + half {
            sum += along[hi].1;
            hi += 1;
        }
        while along[lo].0 < s - half {
            sum -= along[lo].1;
            lo += 1;
        }
        out.push((s, sum / (hi - lo).max(1) as f32));
    }
    if downhill {
        for i in 1..out.len() {
            out[i].1 = out[i].1.min(out[i - 1].1);
        }
    }
    out
}

/// The height at a distance along a line.
fn interpolate(along: &[(f32, f32)], s: f32) -> f32 {
    let i = along.partition_point(|(d, _)| *d < s);
    if i == 0 {
        return along[0].1;
    }
    if i >= along.len() {
        return along[along.len() - 1].1;
    }
    let (a, b) = (along[i - 1], along[i]);
    let t = if b.0 > a.0 { (s - a.0) / (b.0 - a.0) } else { 0.0 };
    lerp(a.1, b.1, t)
}

/// For each pixel within `reach` metres of a line: its distance and how far along the line
/// the nearest point is.
fn nearest(grid: &Grid, line: &[[f32; 2]], reach: f32) -> Vec<Option<(f32, f32)>> {
    let mut out: Vec<Option<(f32, f32)>> = vec![None; grid.width * grid.depth];
    let mut start = 0.0;
    for seg in line.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dz * dz;
        let len = len2.sqrt();
        let (x0, z0) = grid.pixel(a[0].min(b[0]) - reach, a[1].min(b[1]) - reach);
        let (x1, z1) = grid.pixel(a[0].max(b[0]) + reach, a[1].max(b[1]) + reach);
        for z in z0..=z1 {
            for x in x0..=x1 {
                let (wx, wz) = grid.world(x, z);
                let t = if len2 > 0.0 { (((wx - a[0]) * dx + (wz - a[1]) * dz) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let (px, pz) = (a[0] + dx * t, a[1] + dz * t);
                let d = ((wx - px).powi(2) + (wz - pz).powi(2)).sqrt();
                if d > reach {
                    continue;
                }
                let i = grid.index(x, z);
                if out[i].is_none_or(|(best, _)| d < best) {
                    out[i] = Some((d, start + t * len));
                }
            }
        }
        start += len;
    }
    out
}

/// Thermal erosion: wherever ground is steeper than `talus` degrees towards a neighbour, some of
/// the difference slides down to it.
fn thermal(grid: &mut Grid, passes: u32, talus: f32, strength: f32) {
    let limit = talus.clamp(1.0, 89.0).to_radians().tan() * grid.spacing;
    let (w, d) = (grid.width, grid.depth);
    let mut delta = vec![0.0f32; w * d];
    for _ in 0..passes.min(1000) {
        delta.iter_mut().for_each(|v| *v = 0.0);
        for z in 0..d {
            for x in 0..w {
                let i = z * w + x;
                let h = grid.height[i];
                let neighbours = [(x.wrapping_sub(1), z), (x + 1, z), (x, z.wrapping_sub(1)), (x, z + 1)];
                let mut total = 0.0;
                let mut drops = [0.0f32; 4];
                for (k, &(nx, nz)) in neighbours.iter().enumerate() {
                    if nx < w && nz < d {
                        let diff = h - grid.height[nz * w + nx];
                        if diff > limit {
                            drops[k] = diff - limit;
                            total += drops[k];
                        }
                    }
                }
                if total <= 0.0 {
                    continue;
                }
                let moved = total * 0.5 * strength.clamp(0.0, 1.0) * 0.5;
                delta[i] -= moved;
                for (k, &(nx, nz)) in neighbours.iter().enumerate() {
                    if drops[k] > 0.0 {
                        delta[nz * w + nx] += moved * drops[k] / total;
                    }
                }
            }
        }
        for (h, dv) in grid.height.iter_mut().zip(&delta) {
            *h += dv;
        }
    }
}

/// Hydraulic erosion by raindrops: each runs downhill, picking up soil where it speeds up and
/// dropping it where it slows or climbs. A version of the particle method Hans Theobald Beyer
/// describes ("Implementation of a method for hydraulic erosion", 2015), written for z3d.
fn hydraulic(grid: &mut Grid, droplets: u32, radius: u32, strength: f32, seed: u64) {
    const INERTIA: f32 = 0.05;
    const CAPACITY: f32 = 4.0;
    const MIN_CAPACITY: f32 = 0.01;
    const DEPOSITION: f32 = 0.3;
    const GRAVITY: f32 = 4.0;
    const EVAPORATION: f32 = 0.01;
    const STEPS: usize = 40;
    let erosion = 0.3 * strength.clamp(0.0, 1.0) * 2.0;
    let (w, d) = (grid.width, grid.depth);
    if w < 3 || d < 3 {
        return;
    }
    // Work in pixel units, so the spacing doesn't change how the water behaves.
    let s = grid.spacing;
    let mut h: Vec<f32> = grid.height.iter().map(|v| v / s).collect();
    // Where a raindrop wears the ground: every pixel within the radius, weighted to the middle.
    let r = radius.clamp(1, 8) as i32;
    let mut brush: Vec<(i32, i32, f32)> = Vec::new();
    for dz in -r..=r {
        for dx in -r..=r {
            let dist = ((dx * dx + dz * dz) as f32).sqrt();
            if dist < r as f32 {
                brush.push((dx, dz, r as f32 - dist));
            }
        }
    }
    let total: f32 = brush.iter().map(|b| b.2).sum();
    brush.iter_mut().for_each(|b| b.2 /= total);
    let height_and_gradient = |h: &[f32], x: f32, z: f32| -> (f32, f32, f32) {
        let (xi, zi) = (x as usize, z as usize);
        let (u, v) = (x - xi as f32, z - zi as f32);
        let i = zi * w + xi;
        let (nw, ne, sw, se) = (h[i], h[i + 1], h[i + w], h[i + w + 1]);
        let gx = (ne - nw) * (1.0 - v) + (se - sw) * v;
        let gz = (sw - nw) * (1.0 - u) + (se - ne) * u;
        (nw * (1.0 - u) * (1.0 - v) + ne * u * (1.0 - v) + sw * (1.0 - u) * v + se * u * v, gx, gz)
    };
    let mut random = Random::new(seed);
    for _ in 0..droplets {
        let (mut x, mut z) = (random.next_f32() * (w - 2) as f32, random.next_f32() * (d - 2) as f32);
        let (mut dir_x, mut dir_z, mut speed, mut water, mut sediment) = (0.0f32, 0.0f32, 1.0f32, 1.0f32, 0.0f32);
        for _ in 0..STEPS {
            let (xi, zi) = (x as usize, z as usize);
            let (u, v) = (x - xi as f32, z - zi as f32);
            let (height, gx, gz) = height_and_gradient(&h, x, z);
            dir_x = dir_x * INERTIA - gx * (1.0 - INERTIA);
            dir_z = dir_z * INERTIA - gz * (1.0 - INERTIA);
            let len = (dir_x * dir_x + dir_z * dir_z).sqrt();
            if len < 1e-6 {
                break;
            }
            dir_x /= len;
            dir_z /= len;
            let (nx, nz) = (x + dir_x, z + dir_z);
            if nx < 0.0 || nz < 0.0 || nx >= (w - 2) as f32 || nz >= (d - 2) as f32 {
                break;
            }
            let (new_height, _, _) = height_and_gradient(&h, nx, nz);
            let dh = new_height - height;
            let capacity = (-dh * speed * water * CAPACITY).max(MIN_CAPACITY);
            if sediment > capacity || dh > 0.0 {
                // Drop soil: to fill the pit it climbs out of, or what it can't carry.
                let drop = if dh > 0.0 { dh.min(sediment) } else { (sediment - capacity) * DEPOSITION };
                sediment -= drop;
                let i = zi * w + xi;
                h[i] += drop * (1.0 - u) * (1.0 - v);
                h[i + 1] += drop * u * (1.0 - v);
                h[i + w] += drop * (1.0 - u) * v;
                h[i + w + 1] += drop * u * v;
            } else {
                // Pick soil up, never digging deeper than the drop it just went down.
                let take = ((capacity - sediment) * erosion).min(-dh);
                for &(bx, bz, weight) in &brush {
                    let (px, pz) = (xi as i32 + bx, zi as i32 + bz);
                    if px < 0 || pz < 0 || px >= w as i32 || pz >= d as i32 {
                        continue;
                    }
                    let j = pz as usize * w + px as usize;
                    let amount = take * weight;
                    h[j] -= amount;
                    sediment += amount;
                }
            }
            speed = (speed * speed + dh * GRAVITY).max(0.0).sqrt();
            water *= 1.0 - EVAPORATION;
            x = nx;
            z = nz;
        }
    }
    for (out, v) in grid.height.iter_mut().zip(h) {
        *out = v * s;
    }
}

/// The starter recipe `z3d terrain new` writes: rolling hills with a mountain, a road and a
/// river, textured by height and slope (z3d's built-in textures: 0 rock, 1 grass, 2 dirt, 3 snow).
pub fn starter(size: f32) -> String {
    let q = size * 0.25;
    format!(
        r#"# How `z3d terrain generate` makes this terrain: layers of land in order, then texturing
# rules. The same recipe and seed always give the same terrain; change `seed` for another.
# Every layer and setting: `z3d docs terrain` and the z3d-terrain skill.
seed = 1
size = {size}          # metres across, centred on `center`
center = [0.0, 0.0]
base_height = 0.0

[[layers]]
type = "noise"        # rolling hills
kind = "fbm"
scale = {hills}
height = 30.0
octaves = 5
warp = 20.0

[[layers]]
type = "mountain"
at = [{q}, {nq}]
radius = {mr}
height = 60.0
roughness = 0.5

[[layers]]
type = "river"        # from its source to its mouth
points = [[{nh}, {nq}], [0.0, 0.0], [{q}, {h}]]
width = 8.0
depth = 3.0
banks = 10.0
texture = 2

[[layers]]
type = "path"
points = [[{nh}, {q}], [{nq}, {e}], [{q}, {e}]]
width = 5.0
texture = 2

[[layers]]
type = "erosion"
kind = "hydraulic"
strength = 0.4

[[textures]]          # grass on gentle ground
texture = 1
slope = [0.0, 30.0]

[[textures]]          # rock on steep ground
texture = 0
slope = [30.0, 90.0]

[[textures]]          # snow up high
texture = 3
height = [70.0, 1000.0]
softness = 8.0
"#,
        hills = size * 0.4,
        nq = -q,
        mr = size * 0.2,
        nh = -size * 0.45,
        h = size * 0.45,
        e = q * 0.4,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        Grid::new((-64, -64), (128, 128), 1.0)
    }

    fn make(text: &str) -> (Grid, Made) {
        let recipe = parse(text).unwrap();
        let mut g = grid();
        let made = build(&recipe, &mut g).unwrap();
        (g, made)
    }

    fn at(g: &Grid, x: f32, z: f32) -> f32 {
        let (px, pz) = g.pixel(x, z);
        g.height[g.index(px, pz)]
    }

    /// Every layer kind gives the same land for the same seed, and different land for another.
    #[test]
    fn every_layer_repeats_by_seed() {
        let layers = [
            "type = \"noise\"\nkind = \"fbm\"\nscale = 40.0\nwarp = 10.0",
            "type = \"noise\"\nkind = \"ridged\"\nscale = 40.0",
            "type = \"noise\"\nkind = \"billow\"\nscale = 40.0",
            "type = \"noise\"\nkind = \"value\"\nscale = 40.0",
            "type = \"island\"\nradius = 40.0",
            "type = \"mountain\"\nat = [0.0, 0.0]\nradius = 40.0",
            "type = \"erosion\"\namount = 2000",
        ];
        for layer in layers {
            // Under each, some noise for it to work on.
            let text = |seed: u64| format!("seed = {seed}\n[[layers]]\ntype = \"noise\"\nscale = 50.0\n[[layers]]\n{layer}\n");
            let (a, _) = make(&text(3));
            let (b, _) = make(&text(3));
            let (c, _) = make(&text(4));
            assert_eq!(a.height, b.height, "{layer}");
            assert_ne!(a.height, c.height, "{layer}");
        }
        // The seed-free layers repeat too.
        for layer in [
            "type = \"plateau\"\nheight = 20.0",
            "type = \"terraces\"\nstep = 5.0",
            "type = \"flatten\"\nat = [0.0, 0.0]\nradius = 10.0",
            "type = \"crater\"\nat = [0.0, 0.0]",
            "type = \"path\"\npoints = [[-50.0, 0.0], [0.0, 20.0], [50.0, 0.0]]",
            "type = \"river\"\npoints = [[-50.0, 0.0], [50.0, 0.0]]",
            "type = \"erosion\"\nkind = \"thermal\"\namount = 5",
        ] {
            let text = format!("seed = 3\n[[layers]]\ntype = \"noise\"\nscale = 50.0\nheight = 40.0\n[[layers]]\n{layer}\n");
            assert_eq!(make(&text).0.height, make(&text).0.height, "{layer}");
        }
    }

    #[test]
    fn noise_spans_its_height() {
        let (g, _) = make("[[layers]]\ntype = \"noise\"\nscale = 30.0\nheight = 50.0\nlow = 10.0");
        let lo = g.height.iter().cloned().fold(f32::MAX, f32::min);
        let hi = g.height.iter().cloned().fold(f32::MIN, f32::max);
        assert!(lo >= 10.0 && hi <= 50.0 && hi - lo > 20.0, "{lo}..{hi}");
        let (g, _) = make("base_height = 5.0\n[[layers]]\ntype = \"noise\"\nheight = 10.0\nblend = \"max\"");
        assert!(g.height.iter().all(|h| *h >= 5.0));
    }

    #[test]
    fn island_falls_to_its_floor() {
        let (g, _) = make("base_height = 20.0\n[[layers]]\ntype = \"island\"\nradius = 40.0\nfalloff = 10.0\nfloor = -5.0\ncoast_noise = 0.0");
        assert_eq!(at(&g, 0.0, 0.0), 20.0);
        assert_eq!(at(&g, 60.0, 0.0), -5.0);
        let shore = at(&g, 35.0, 0.0);
        assert!(shore < 20.0 && shore > -5.0, "{shore}");
    }

    #[test]
    fn plateau_terraces_and_flatten() {
        let (g, _) = make("[[layers]]\ntype = \"mountain\"\nat = [0.0, 0.0]\nradius = 60.0\nheight = 50.0\nroughness = 0.0\n[[layers]]\ntype = \"plateau\"\nheight = 30.0\nsmoothness = 1.0");
        assert!((at(&g, 0.0, 0.0) - 30.0).abs() < 0.01, "the top is pressed flat: {}", at(&g, 0.0, 0.0));
        let (g, _) = make("[[layers]]\ntype = \"mountain\"\nat = [0.0, 0.0]\nradius = 60.0\nheight = 50.0\nroughness = 0.0\n[[layers]]\ntype = \"terraces\"\nstep = 10.0\nsharpness = 1.0");
        let stepped = g.height.iter().filter(|h| (*h / 10.0 - (*h / 10.0).round()).abs() < 0.03).count();
        assert!(stepped * 100 >= g.height.len() * 95, "hard steps every 10 m: {stepped} of {}", g.height.len());
        let (g, _) = make("[[layers]]\ntype = \"noise\"\nscale = 20.0\nheight = 30.0\n[[layers]]\ntype = \"flatten\"\nat = [10.0, 10.0]\nradius = 8.0\nheight = 12.0");
        assert_eq!(at(&g, 10.0, 10.0), 12.0);
        assert_eq!(at(&g, 15.0, 12.0), 12.0);
    }

    #[test]
    fn mountain_and_crater_shapes() {
        let (g, _) = make("[[layers]]\ntype = \"mountain\"\nat = [0.0, 0.0]\nradius = 50.0\nheight = 40.0\nroughness = 0.0");
        assert!((at(&g, 0.0, 0.0) - 40.0).abs() < 0.5);
        assert!(at(&g, 25.0, 0.0) > 5.0 && at(&g, 25.0, 0.0) < 35.0);
        assert_eq!(at(&g, 55.0, 0.0), 0.0);
        let (g, _) = make("[[layers]]\ntype = \"crater\"\nat = [0.0, 0.0]\nradius = 20.0\ndepth = 10.0\nrim = 3.0\nrim_width = 4.0");
        assert!((at(&g, 0.0, 0.0) + 10.0).abs() < 0.1);
        assert!((at(&g, 20.0, 0.0) - 3.0).abs() < 0.2, "the rim: {}", at(&g, 20.0, 0.0));
        assert!(at(&g, 50.0, 0.0).abs() < 0.01);
    }

    #[test]
    fn paths_level_cut_and_paint() {
        let (g, made) = make("[[layers]]\ntype = \"noise\"\nscale = 15.0\nheight = 20.0\n[[layers]]\ntype = \"path\"\npoints = [[-60.0, 0.0], [60.0, 0.0]]\nwidth = 6.0\nsmooth = 200.0\ndepth = 0.0\ntexture = 2");
        // Across the road it's level (the smoothed height doesn't change across it).
        let row: Vec<f32> = (-2..=2).map(|z| at(&g, 0.0, z as f32)).collect();
        assert!(row.iter().all(|h| (h - row[2]).abs() < 0.01), "{row:?}");
        // Along it, a gentle grade: with a 200 m smoothing window over 120 m it hardly changes.
        assert!((at(&g, -30.0, 0.0) - at(&g, 30.0, 0.0)).abs() < 3.0);
        let (px, pz) = g.pixel(0.0, 0.0);
        let c = g.control[g.index(px, pz)];
        assert_eq!(c >> 27 & 0x1F, 2, "painted with texture 2");
        assert_eq!(c & 1, 0, "the autoshader is off on the road");
        assert!(made.coverage.iter().any(|(t, n)| *t == 2 && *n > 0));
    }

    #[test]
    fn rivers_only_cut_and_run_downhill() {
        let text = "[[layers]]\ntype = \"noise\"\nscale = 30.0\nheight = 20.0\n[[layers]]\ntype = \"river\"\npoints = [[-60.0, 0.0], [60.0, 0.0]]\nwidth = 8.0\ndepth = 3.0\ncurve = false";
        let before = make("[[layers]]\ntype = \"noise\"\nscale = 30.0\nheight = 20.0").0;
        let (after, _) = make(text);
        assert!(after.height.iter().zip(&before.height).all(|(a, b)| a <= b), "a river never fills");
        let bed: Vec<f32> = (-55..=55).step_by(5).map(|x| at(&after, x as f32, 0.0)).collect();
        for pair in bed.windows(2) {
            assert!(pair[1] <= pair[0] + 0.8, "downhill (within its rounded bed): {bed:?}");
        }
    }

    #[test]
    fn erosion_moves_soil_downhill() {
        let base = "[[layers]]\ntype = \"mountain\"\nat = [0.0, 0.0]\nradius = 50.0\nheight = 40.0\nroughness = 0.6";
        let (before, _) = make(base);
        let (after, _) = make(&format!("{base}\n[[layers]]\ntype = \"erosion\"\namount = 5000\nstrength = 1.0"));
        assert_ne!(before.height, after.height);
        // Thermal erosion lowers the steepest slopes.
        let (cliff, _) = make("[[layers]]\ntype = \"crater\"\nat = [0.0, 0.0]\nradius = 10.0\ndepth = 30.0\nrim = 0.0");
        let (worn, _) = make("[[layers]]\ntype = \"crater\"\nat = [0.0, 0.0]\nradius = 10.0\ndepth = 30.0\nrim = 0.0\n[[layers]]\ntype = \"erosion\"\nkind = \"thermal\"\namount = 50\ntalus = 30.0\nstrength = 1.0");
        let steepest = |g: &Grid| (0..g.depth).flat_map(|z| (0..g.width).map(move |x| (x, z))).map(|(x, z)| g.slope(x, z)).fold(0.0f32, f32::max);
        assert!(steepest(&worn) < steepest(&cliff), "{} < {}", steepest(&worn), steepest(&cliff));
    }

    #[test]
    fn texture_rules_by_height_slope_and_noise() {
        let (g, made) = make(
            "[[layers]]\ntype = \"mountain\"\nat = [0.0, 0.0]\nradius = 60.0\nheight = 60.0\nroughness = 0.0\n\
             [[textures]]\ntexture = 1\nslope = [0.0, 20.0]\n\
             [[textures]]\ntexture = 0\nslope = [30.0, 90.0]\n\
             [[textures]]\ntexture = 3\nheight = [50.0, 1000.0]\nsoftness = 1.0",
        );
        let base = |x: f32, z: f32| {
            let (px, pz) = g.pixel(x, z);
            let c = g.control[g.index(px, pz)];
            (c >> 27 & 0x1F, c & 1)
        };
        assert_eq!(base(0.0, 0.0), (3, 0), "snow on the summit");
        assert_eq!(base(63.0, 63.0), (1, 0), "grass on the flat");
        assert_eq!(base(30.0, 0.0), (0, 0), "rock on the steep flank");
        assert!(made.coverage.len() >= 3);
        // A noise mask paints patches: some pixels and not others.
        let (g, made) = make("[[textures]]\ntexture = 2\nnoise = { scale = 10.0, threshold = 0.5 }");
        let painted = g.control.iter().filter(|c| *c & 1 == 0).count();
        assert!(painted > 1000 && painted < g.control.len() - 1000, "{painted}");
        assert_eq!(made.auto_pixels, g.control.len() - painted);
        // Nothing painted keeps the autoshader.
        let (g, _) = make("[[textures]]\ntexture = 2\nheight = [100.0, 200.0]");
        assert!(g.control.iter().all(|c| *c == CONTROL_DEFAULT));
    }

    /// A hole layer sets the hole flag within its radius, and texturing keeps it.
    #[test]
    fn holes_survive_texturing() {
        let (g, _) = make("[[layers]]\ntype = \"hole\"\nat = [10.0, -5.0]\nradius = 4.0\n[[textures]]\ntexture = 1");
        let hole = |x: f32, z: f32| {
            let (px, pz) = g.pixel(x, z);
            g.control[g.index(px, pz)] >> 2 & 1 == 1
        };
        assert!(hole(10.0, -5.0) && hole(13.0, -5.0) && !hole(15.0, -5.0) && !hole(0.0, 0.0));
        let holes = g.control.iter().filter(|c| *c >> 2 & 1 == 1).count();
        assert!((40..=60).contains(&holes), "about π·4² pixels: {holes}");
        assert!(g.control.iter().all(|c| c >> 27 & 0x1F == 1), "painted under the hole too");
    }

    #[test]
    fn recipes_say_whats_wrong() {
        assert!(parse("[[layers]]\ntype = \"volcano\"").unwrap_err().contains("volcano"));
        assert!(parse("[[layers]]\ntype = \"noise\"\nscael = 3.0").unwrap_err().contains("scael"));
        assert!(parse("[[layers]]\ntype = \"path\"\npoints = [[0.0, 0.0]]").unwrap_err().contains("two"));
        assert!(parse("[[textures]]\nslope = [0.0, 10.0]").unwrap_err().contains("texture"));
        assert!(parse("[[scatter]]\ndensity = 1.0").unwrap_err().contains("mesh"));
        assert!(parse("sizee = 3").is_err());
        // The starter recipe is valid, and makes land.
        let recipe = parse(&starter(256.0)).unwrap();
        let mut g = grid();
        build(&recipe, &mut g).unwrap();
        assert!(g.height.iter().any(|h| *h > 10.0));
    }
}
