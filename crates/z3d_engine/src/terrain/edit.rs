//! Editing a terrain: sculpting heights, painting textures, colour, wetness, holes, navigation
//! and the autoshader with a brush, adding and removing regions, and undoing it all. It's
//! Terrain3D's editor as plain functions on [`TerrainData`], with no editor around it: `z3d
//! terrain` calls them in the running game, and game code can too (craters, dug tunnels).
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `Terrain3DEditor` (`_operate_map`, `_operate_region`,
//! `_average`, `backup_region`, the undo snapshots) and the brush settings `set_brush_data` checks.
//!
//! An edit is a [`Tool`] with an [`Op`], as in Terrain3D's editor:
//!
//! | tool         | Add                   | Subtract         | Replace    | Average      | Gradient |
//! |--------------|-----------------------|------------------|------------|--------------|----------|
//! | `Sculpt`     | raise                 | lower            |            | smooth       | slope between two points |
//! | `Height`     | towards a height (flatten) | (the same)  |            |              |          |
//! | `Texture`    | spray (blend in)      | blend out        | base paint | smooth blend |          |
//! | `Color`      | towards the colour    | towards white    |            | smooth       |          |
//! | `Roughness`  | towards the roughness | back to none     |            | smooth       |          |
//! | `Autoshader`, `Holes`, `Navigation` | on | off          |            |              |          |
//!
//! A stroke is one or more dabs of the brush (one per point); every region it touches is copied
//! first, and the copies make one undo [`Step`]. Changing the data in `Assets<TerrainData>`
//! redraws the terrain (the GPU maps follow the asset).

use std::collections::VecDeque;

use bevy::math::{IVec2, Vec2, Vec3};

use super::brush::Brush;
use super::control::Control;
use super::data::{Region, TerrainData, lerp};
use super::instancer::Area;
use super::settings::WorldBackground;

/// What an edit changes (Terrain3D's tools).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Sculpt,
    Height,
    Texture,
    Color,
    Roughness,
    Autoshader,
    Holes,
    Navigation,
}

/// How it changes it (Terrain3D's operations; see the table in the module's docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Subtract,
    Replace,
    Average,
    Gradient,
}

/// One edit's settings: the brush and what it does (Terrain3D's brush data).
#[derive(Clone, Debug)]
pub struct Edit {
    pub tool: Tool,
    pub op: Op,
    pub brush: Brush,
    /// The brush's width in metres.
    pub size: f32,
    /// How much each dab does. Sculpt raise and lower: metres at full brush strength. Height,
    /// gradient, colour, roughness: how far towards the target (0-1). Smoothing: likewise,
    /// doubled as Terrain3D does. Texture spray: how much of the blend changes (0-1).
    pub strength: f32,
    /// How much of the brush's radius fades out (see [`Brush::alpha`]).
    pub falloff: f32,
    /// The brush's strength is raised to this power (0.1-2): below 1 fattens it, above thins it.
    pub gamma: f32,
    /// The brush's turn, in degrees.
    pub angle: f32,
    /// A random turn for each dab, 0-1 of half a turn (Terrain3D's brush spin).
    pub spin: f32,
    /// A random move for each dab, 0-1 of the brush's radius.
    pub jitter: f32,
    /// Only change ground whose slope is in this range of degrees (0 flat, 90 a wall).
    pub slope: Vec2,
    /// The height `Height` moves towards, in metres.
    pub height: f32,
    /// `Gradient`'s two ends: the slope goes from the first point's height to the second's.
    pub gradient: Option<(Vec3, Vec3)>,
    /// The texture `Texture` paints, by id; with `on_texture`, colour and roughness paint only
    /// where it shows.
    pub texture: u32,
    /// The texture's turn (degrees, 22.5° steps) and scale change (percent, -60 to 80) set where
    /// `Texture` paints it; `None` leaves them.
    pub uv_angle: Option<f32>,
    pub uv_scale: Option<f32>,
    /// `Color`'s colour, sRGB 0-1.
    pub color: [f32; 3],
    /// `Roughness`'s change, -1 (wet, shiny) to 1 (rough); 0 is none.
    pub roughness: f32,
    /// Colour and roughness paint only where this texture shows (Terrain3D's texture filter),
    /// with `margin` (-100 to 100) moving where the blend counts as showing it.
    pub on_texture: Option<u32>,
    pub margin: i32,
    /// Sculpting and height add blank regions where the brush goes past the terrain's edge.
    pub auto_regions: bool,
    /// The seed for spin and jitter: the same seed, the same stroke.
    pub seed: u64,
}

impl Edit {
    /// An edit with Terrain3D's defaults (a soft circle 10 m across) and the strength that
    /// suits the tool.
    pub fn new(tool: Tool, op: Op) -> Self {
        let strength = match (tool, op) {
            (Tool::Sculpt, Op::Add | Op::Subtract) => 1.0,
            (Tool::Sculpt, Op::Average) | (Tool::Texture, Op::Average) | (Tool::Color, Op::Average) | (Tool::Roughness, Op::Average) => 0.5,
            (Tool::Texture, Op::Add | Op::Subtract) => 0.25,
            _ => 1.0,
        };
        Edit {
            tool,
            op,
            brush: Brush::Circle,
            size: 10.0,
            strength,
            falloff: 0.5,
            gamma: 1.0,
            angle: 0.0,
            spin: 0.0,
            jitter: 0.0,
            slope: Vec2::new(0.0, 90.0),
            height: 0.0,
            gradient: None,
            texture: 0,
            uv_angle: None,
            uv_scale: None,
            color: [1.0, 1.0, 1.0],
            roughness: 0.0,
            on_texture: None,
            margin: 0,
            auto_regions: true,
            seed: 0,
        }
    }

    /// Keeps every setting in its range (Terrain3D's `set_brush_data`).
    pub fn sanitize(&mut self) {
        self.size = if self.size.is_finite() { self.size.clamp(0.1, 4096.0) } else { 10.0 };
        self.strength = if self.strength.is_finite() { self.strength.clamp(0.0, 1000.0) } else { 1.0 };
        self.falloff = self.falloff.clamp(0.0, 1.0);
        self.gamma = self.gamma.clamp(0.1, 2.0);
        self.spin = self.spin.clamp(0.0, 1.0);
        self.jitter = self.jitter.clamp(0.0, 1.0);
        let (a, b) = (self.slope.x.clamp(0.0, 90.0), self.slope.y.clamp(0.0, 90.0));
        self.slope = Vec2::new(a.min(b), a.max(b));
        self.height = self.height.clamp(-65536.0, 65536.0);
        self.color = self.color.map(|c| c.clamp(0.0, 1.0));
        self.roughness = self.roughness.clamp(-1.0, 1.0);
        self.margin = self.margin.clamp(-100, 100);
        self.texture = self.texture.min(31);
        self.angle = self.angle.rem_euclid(360.0);
    }

    fn is_sculpting(&self) -> bool {
        matches!(self.tool, Tool::Sculpt | Tool::Height)
    }
}

/// One undoable change: the regions it touched as they were before and after (`None`: no
/// region there).
#[derive(Clone, Debug, Default)]
pub struct Step {
    pub before: Vec<(IVec2, Option<Region>)>,
    pub after: Vec<(IVec2, Option<Region>)>,
}

impl Step {
    /// The regions it touched.
    pub fn locations(&self) -> impl Iterator<Item = IVec2> + '_ {
        self.before.iter().map(|(l, _)| *l)
    }
    /// The regions it added (absent before, there after).
    pub fn added(&self) -> Vec<IVec2> {
        self.before.iter().zip(&self.after).filter(|((_, b), (_, a))| b.is_none() && a.is_some()).map(|((l, _), _)| *l).collect()
    }
    pub fn is_empty(&self) -> bool {
        self.before.is_empty()
    }
}

/// Copies each region once, before a stroke first changes it (Terrain3D's `backup_region`).
struct Backup {
    before: Vec<(IVec2, Option<Region>)>,
}

impl Backup {
    fn keep(&mut self, data: &TerrainData, location: IVec2) {
        if !self.before.iter().any(|(l, _)| *l == location) {
            self.before.push((location, data.region(location).cloned()));
        }
    }
    fn finish(self, data: &TerrainData) -> Step {
        let after = self.before.iter().map(|(l, _)| (*l, data.region(*l).cloned())).collect();
        Step { before: self.before, after }
    }
}

/// The dab positions along a path: its points, and more between them every `spacing` metres
/// (a quarter of the brush's size suits most strokes).
pub fn dabs(path: &[Vec3], spacing: f32) -> Vec<Vec3> {
    let spacing = spacing.max(0.01);
    let mut out: Vec<Vec3> = path.first().copied().into_iter().collect();
    for pair in path.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = Vec2::new(b.x - a.x, b.z - a.z).length();
        let steps = (length / spacing).ceil().max(1.0) as usize;
        for i in 1..=steps {
            out.push(a.lerp(b, i as f32 / steps as f32));
        }
    }
    out
}

/// A small random number generator for spin and jitter (SplitMix64), so a stroke is the same
/// each time for the same seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Applies an edit as one stroke: a dab of the brush at each point (see [`dabs`] to fill a path
/// in). Returns the undo step (empty if nothing changed). To flatten as Terrain3D's height tool
/// does, set `height` to the ground's height under the first point.
pub fn stroke(data: &mut TerrainData, edit: &Edit, points: &[Vec3]) -> Step {
    let mut edit = edit.clone();
    edit.sanitize();
    let mut backup = Backup { before: Vec::new() };
    let mut random = Random(edit.seed);
    for (i, &point) in points.iter().enumerate() {
        // Which way the brush is moving: slopes ramp only along it (Terrain3D's
        // `_operation_movement`), and the texture's angle can follow it.
        let movement = if i > 0 {
            point - points[i - 1]
        } else if points.len() > 1 {
            points[1] - point
        } else {
            Vec3::ZERO
        };
        let rotation = edit.angle.to_radians() + random.next() * std::f32::consts::PI * edit.spin;
        let mut at = point;
        if edit.jitter > 0.0 {
            let turn = random.next() * std::f32::consts::TAU;
            let distance = random.next().sqrt() * edit.jitter * edit.size * 0.5;
            at += Vec3::new(turn.cos(), 0.0, turn.sin()) * distance;
        }
        dab(data, &edit, at, movement, rotation, &mut backup);
    }
    data.calc_height_range(false);
    if matches!(edit.tool, Tool::Sculpt | Tool::Height | Tool::Holes) && !backup.before.is_empty() && !points.is_empty() {
        // Instances stand on the ground again where it moved, and go from new holes (as
        // Terrain3D's editor updates its instancer after these tools).
        let reach = edit.size * (0.5 + edit.jitter * 0.5) + data.vertex_spacing();
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for p in points {
            lo = lo.min(Vec2::new(p.x, p.z));
            hi = hi.max(Vec2::new(p.x, p.z));
        }
        data.update_transforms(Area::rect(lo - Vec2::splat(reach), hi + Vec2::splat(reach)));
    }
    backup.finish(data)
}

/// One dab of the brush at a world position (Terrain3D's `_operate_map`).
fn dab(data: &mut TerrainData, edit: &Edit, at: Vec3, movement: Vec3, rotation: f32, backup: &mut Backup) {
    // At least 2 m, as Terrain3D's editor clamps it.
    let size = edit.size.clamp(2.0, 4096.0);
    let spacing = data.vertex_spacing();
    let region_size = data.region_size();
    if !data.has_region_at(at) && !(edit.auto_regions && edit.is_sculpting()) && !brush_meets_terrain(data, at, size) {
        return;
    }
    let full_slope = edit.slope.y - edit.slope.x > 89.99;
    let steps = (size / spacing).ceil() as i32;
    for ix in 0..steps {
        for iz in 0..steps {
            let offset = Vec2::new(ix as f32, iz as f32) * spacing;
            let brush_offset = offset - Vec2::splat(size * 0.5);
            // The middle of the pixel this brush pixel covers.
            let position = Vec3::new(at.x + brush_offset.x + spacing * 0.5, at.y, at.z + brush_offset.y + spacing * 0.5);
            let location = data.region_location(position);
            if !data.has_region(location) {
                if !(edit.auto_regions && edit.is_sculpting()) || TerrainData::region_map_index(location).is_none() {
                    continue;
                }
                backup.keep(data, location);
                if data.add_region_blank(location).is_err() {
                    continue;
                }
            }
            let pixel = data.world_to_pixel(position);
            if pixel.x >= region_size || pixel.y >= region_size {
                continue;
            }
            // Sampled at the pixel's middle (Terrain3D samples its corner, which leans the brush
            // half a pixel up and left).
            let uv = (offset + Vec2::splat(spacing * 0.5)) / size;
            let mut alpha = edit.brush.alpha(uv, rotation, edit.falloff).powf(edit.gamma);
            if alpha.is_nan() {
                alpha = 0.0;
            }
            if alpha <= 0.0 {
                continue;
            }
            if !full_slope && !data.is_in_slope(position, edit.slope, None) {
                continue;
            }
            let strength = edit.strength;
            let region = data.region(location).expect("checked above");
            match edit.tool {
                Tool::Sculpt | Tool::Height => {
                    let mut src = region.height_at(pixel);
                    if src.is_nan() {
                        src = 0.0;
                    }
                    let dest = match (edit.tool, edit.op) {
                        (Tool::Height, _) => lerp(src, edit.height, (alpha * strength).clamp(0.0, 1.0)),
                        (_, Op::Add) => src + alpha * strength,
                        (_, Op::Subtract) => src - alpha * strength,
                        (_, Op::Average) => {
                            let fallback = if data.settings.material.world_background == WorldBackground::None { src } else { 0.0 };
                            let avg = average(data, position, src, fallback, |d, p| d.height(p));
                            lerp(src, avg, (alpha * strength * 2.0).clamp(0.02, 1.0))
                        }
                        (_, Op::Gradient) => {
                            let Some((p1, p2)) = edit.gradient else { continue };
                            let (a, b) = (Vec2::new(p1.x, p1.z), Vec2::new(p2.x, p2.z));
                            let dir = b - a;
                            if dir.length_squared() < 0.01 {
                                return;
                            }
                            let mut brush_xz = Vec2::new(position.x, position.z);
                            let moving = Vec2::new(movement.x, movement.z);
                            if moving.length_squared() > 0.0 {
                                // Ramp only along the stroke, so a winding path doesn't come
                                // out with one edge higher than the other.
                                let m = moving.normalize();
                                let along = m * brush_offset.dot(m);
                                brush_xz = Vec2::new(at.x, at.z) + along;
                            }
                            let weight = (dir.normalize().dot(brush_xz - a) / dir.length()).clamp(0.0, 1.0);
                            lerp(src, lerp(p1.y, p2.y, weight), (alpha * strength).clamp(0.0, 1.0))
                        }
                        _ => src,
                    };
                    backup.keep(data, location);
                    let region = data.region_mut(location).expect("checked above");
                    region.set_height_at(pixel, dest);
                }
                Tool::Texture | Tool::Autoshader | Tool::Holes | Tool::Navigation => {
                    let src = region.control_at(pixel);
                    let dest = match edit.tool {
                        Tool::Texture => {
                            let blend_avg = (edit.op == Op::Average).then(|| average(data, position, src.blend() * 255.0, 0.0, |d, p| d.control(p).map_or(f32::NAN, |c| c.blend() * 255.0)) / 255.0);
                            paint_texture(src, edit, alpha, blend_avg)
                        }
                        Tool::Autoshader if alpha > 0.5 => {
                            let c = src.with_auto(edit.op == Op::Add);
                            Control(c.0 & !(0xF << 10) & !(0x7 << 7))
                        }
                        Tool::Holes if alpha > 0.5 => src.with_hole(edit.op == Op::Add),
                        Tool::Navigation if alpha > 0.5 => src.with_navigation(edit.op == Op::Add),
                        _ => src,
                    };
                    if dest != src {
                        backup.keep(data, location);
                        data.region_mut(location).expect("checked above").set_control_at(pixel, dest);
                    }
                }
                Tool::Color | Tool::Roughness => {
                    if let Some(texture) = edit.on_texture {
                        // Paint only where the texture shows (Terrain3D's texture filter).
                        let c = region.control_at(pixel);
                        let shown = if (c.blend() * 255.0) as i32 > 110 - edit.margin { c.overlay() } else { c.base() };
                        if shown != texture {
                            continue;
                        }
                    }
                    let src = region.color_at(pixel);
                    let t = (alpha * strength).clamp(0.0, 1.0);
                    let dest = if edit.tool == Tool::Color {
                        let target = match edit.op {
                            Op::Add => edit.color,
                            Op::Subtract => [1.0; 3],
                            Op::Average => average_color(data, position, src),
                            _ => continue,
                        };
                        let t = if edit.op == Op::Average { (alpha * strength * 2.0).clamp(0.02, 1.0) } else { t };
                        let rgb = [0, 1, 2].map(|i| (lerp(src[i] as f32 / 255.0, target[i], t) * 255.0).round().clamp(0.0, 255.0) as u8);
                        [rgb[0], rgb[1], rgb[2], src[3]]
                    } else {
                        let a = src[3] as f32 / 255.0;
                        let a = match edit.op {
                            Op::Add => lerp(a, 0.5 + 0.5 * edit.roughness, t),
                            Op::Subtract => lerp(a, 0.5, t),
                            Op::Average => {
                                let avg = average(data, position, a, 0.5, |d, p| d.color(p).map_or(f32::NAN, |c| c[3] as f32 / 255.0));
                                lerp(a, avg, (alpha * strength * 2.0).clamp(0.0, 1.0))
                            }
                            _ => continue,
                        };
                        // Rounded, so painting "none" gives exactly 128 back (Terrain3D truncates
                        // and drifts to 127).
                        [src[0], src[1], src[2], (a * 255.0).round().clamp(0.0, 255.0) as u8]
                    };
                    if dest != src {
                        backup.keep(data, location);
                        data.region_mut(location).expect("checked above").set_color_at(pixel, dest);
                    }
                }
            }
        }
    }
}

/// Whether any of a brush's square at `at` lies on a region (so a dab whose middle is off the
/// edge still paints the part that's on).
fn brush_meets_terrain(data: &TerrainData, at: Vec3, size: f32) -> bool {
    let half = size * 0.5;
    [Vec3::new(-half, 0.0, -half), Vec3::new(half, 0.0, -half), Vec3::new(-half, 0.0, half), Vec3::new(half, 0.0, half)]
        .iter()
        .any(|o| data.has_region_at(at + *o))
}

/// One pixel of texture painting (the `TEXTURE` case of Terrain3D's `_operate_map`).
fn paint_texture(src: Control, edit: &Edit, alpha: f32, blend_avg: Option<f32>) -> Control {
    let id = edit.texture;
    let (mut base, mut overlay, mut blend, mut auto) = (src.base(), src.overlay(), src.blend(), src.auto());
    let mut angle_scale = src;
    let set_angle_scale = |c: Control| -> Control {
        let mut c = c;
        if let Some(degrees) = edit.uv_angle {
            c = c.with_angle(degrees);
        }
        if let Some(percent) = edit.uv_scale {
            c = c.with_uv_scale(percent);
        }
        c
    };
    match edit.op {
        // Base paint: the texture alone where the brush is over half strength.
        Op::Replace => {
            if alpha > 0.5 {
                base = id;
                overlay = id;
                blend = 0.0;
                auto = false;
                angle_scale = set_angle_scale(angle_scale);
            }
        }
        // Spray: blend the texture in, taking over the base or overlay that shows least.
        Op::Add => {
            let value = (alpha * edit.strength).clamp(0.0, 1.0);
            if alpha * edit.strength * 11.0 > 0.1 {
                if id != base && id != overlay {
                    if blend >= 0.5 {
                        blend = (blend + value).clamp(0.0, 1.0);
                    } else {
                        blend = (blend - value).clamp(0.0, 1.0);
                    }
                    if blend <= 1.0 / 254.0 {
                        overlay = id;
                    } else if blend >= 1.0 - 1.0 / 254.0 {
                        base = id;
                    }
                }
                if base == id {
                    blend = (blend - value).clamp(0.0, 1.0);
                    if alpha > 0.5 && blend < 0.5 {
                        auto = false;
                    }
                }
                if overlay == id {
                    blend = (blend + value).clamp(0.0, 1.0);
                    if alpha > 0.5 && blend >= 0.5 {
                        auto = false;
                    }
                }
            }
            if ((base == id && blend < 0.5) || (overlay == id && blend >= 0.5)) && !auto && alpha > 0.5 {
                angle_scale = set_angle_scale(angle_scale);
            }
        }
        // Blend the texture out.
        Op::Subtract => {
            let value = (alpha * edit.strength).clamp(0.0, 1.0);
            if base == id {
                blend = (blend + value).clamp(0.0, 1.0);
            }
            if overlay == id {
                blend = (blend - value).clamp(0.0, 1.0);
            }
        }
        // Smooth the blend with the pixels around.
        Op::Average => {
            if let Some(avg) = blend_avg {
                blend = lerp(blend, avg, (alpha * edit.strength * 2.0).clamp(0.02, 1.0));
            }
        }
        Op::Gradient => {}
    }
    Control(angle_scale.0).with_base(base).with_overlay(overlay).with_blend(blend).with_auto(auto)
}

/// The mean of a value at a position and the four pixels around it, `fallback` where there's
/// no data (Terrain3D's `_average`).
fn average(data: &TerrainData, position: Vec3, base: f32, fallback: f32, get: impl Fn(&TerrainData, Vec3) -> f32) -> f32 {
    let s = data.vertex_spacing();
    let around = [Vec3::new(-s, 0.0, 0.0), Vec3::new(s, 0.0, 0.0), Vec3::new(0.0, 0.0, s), Vec3::new(0.0, 0.0, -s)];
    let sum: f32 = around
        .iter()
        .map(|o| {
            let v = get(data, position + *o);
            if v.is_nan() { fallback } else { v }
        })
        .sum();
    (base + sum) * 0.2
}

/// The mean colour around a position, worked out in linear light (white where there's no data).
fn average_color(data: &TerrainData, position: Vec3, base: [u8; 4]) -> [f32; 3] {
    let to_linear = |c: u8| -> f32 {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let to_srgb = |c: f32| -> f32 { if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 } };
    let s = data.vertex_spacing();
    let mut sum = [0.0f32; 3];
    let mut add = |c: Option<[u8; 4]>| {
        let c = c.unwrap_or([255, 255, 255, 128]);
        for i in 0..3 {
            sum[i] += to_linear(c[i]);
        }
    };
    add(Some(base));
    for o in [Vec3::new(-s, 0.0, 0.0), Vec3::new(s, 0.0, 0.0), Vec3::new(0.0, 0.0, s), Vec3::new(0.0, 0.0, -s)] {
        add(data.color(position + o));
    }
    sum.map(|v| to_srgb(v * 0.2))
}

/// Runs a change as an undo step, copying the regions at `locations` (those it may change)
/// first: for changes made with other `TerrainData` methods, such as adding or removing
/// instances.
pub fn record(data: &mut TerrainData, locations: &[IVec2], change: impl FnOnce(&mut TerrainData)) -> Step {
    let mut backup = Backup { before: Vec::new() };
    for l in locations {
        if data.has_region(*l) {
            backup.keep(data, *l);
        }
    }
    change(data);
    backup.finish(data)
}

/// Adds a blank region at a location, as an undo step (Terrain3D's region tool, add).
pub fn add_region(data: &mut TerrainData, location: IVec2) -> Result<Step, String> {
    if data.has_region(location) {
        return Err(format!("there's a region at ({}, {}) already", location.x, location.y));
    }
    let mut backup = Backup { before: Vec::new() };
    backup.keep(data, location);
    data.add_region_blank(location)?;
    Ok(backup.finish(data))
}

/// Removes a region, as an undo step (its files go when the terrain is saved).
pub fn remove_region(data: &mut TerrainData, location: IVec2) -> Result<Step, String> {
    if !data.has_region(location) {
        return Err(format!("there's no region at ({}, {})", location.x, location.y));
    }
    let mut backup = Backup { before: Vec::new() };
    backup.keep(data, location);
    data.remove_region(location);
    Ok(backup.finish(data))
}

/// Puts regions back as a step recorded them (Terrain3D's `_apply_undo`). Restored regions are
/// marked modified, so saving writes them.
pub fn restore(data: &mut TerrainData, regions: &[(IVec2, Option<Region>)]) {
    for (location, region) in regions {
        match region {
            Some(region) => {
                let mut region = region.clone();
                region.modified = true;
                let _ = data.add_region(region);
            }
            None => {
                data.remove_region(*location);
            }
        }
    }
    data.calc_height_range(false);
}

/// The last few edits, to undo and redo.
#[derive(Clone, Debug)]
pub struct History {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// How many steps are kept.
    pub limit: usize,
}

impl Default for History {
    fn default() -> Self {
        History { undo: VecDeque::new(), redo: Vec::new(), limit: 10 }
    }
}

impl History {
    /// Records a step (an empty one is dropped) and forgets what could be redone.
    pub fn push(&mut self, step: Step) {
        if step.is_empty() {
            return;
        }
        self.undo.push_back(step);
        while self.undo.len() > self.limit.max(1) {
            self.undo.pop_front();
        }
        self.redo.clear();
    }
    /// Undoes the last step; false when there's none.
    pub fn undo(&mut self, data: &mut TerrainData) -> bool {
        let Some(step) = self.undo.pop_back() else { return false };
        restore(data, &step.before);
        self.redo.push(step);
        true
    }
    /// Redoes the last undone step; false when there's none.
    pub fn redo(&mut self, data: &mut TerrainData) -> bool {
        let Some(step) = self.redo.pop() else { return false };
        restore(data, &step.after);
        self.undo.push_back(step);
        true
    }
    /// How many steps can be undone and redone.
    pub fn depth(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::settings::TerrainSettings;

    /// A 64×64 terrain of one region at (0, 0), 1 m spacing, no background blending.
    fn terrain() -> TerrainData {
        let mut s = TerrainSettings { region_size: 64, ..Default::default() };
        s.material.world_background = WorldBackground::None;
        let mut t = TerrainData::new(s);
        t.add_region_blank(IVec2::ZERO).unwrap();
        t.clear_modified();
        t
    }

    fn at(x: f32, z: f32) -> Vec3 {
        Vec3::new(x, 0.0, z)
    }

    fn hard(tool: Tool, op: Op) -> Edit {
        let mut e = Edit::new(tool, op);
        e.falloff = 0.0;
        e
    }

    #[test]
    fn raise_and_lower() {
        let mut t = terrain();
        let mut edit = hard(Tool::Sculpt, Op::Add);
        edit.strength = 2.0;
        let step = stroke(&mut t, &edit, &[at(32.0, 32.0)]);
        assert_eq!(step.before.len(), 1);
        assert_eq!(t.height(at(32.0, 32.0)), 2.0);
        assert_eq!(t.height(at(36.0, 32.0)), 2.0, "inside the 10 m hard brush");
        assert_eq!(t.height(at(40.0, 32.0)), 0.0, "outside it");
        assert!(t.region(IVec2::ZERO).unwrap().modified);
        assert_eq!(t.height_range(), Vec2::new(0.0, 2.0));
        edit.op = Op::Subtract;
        edit.strength = 5.0;
        stroke(&mut t, &edit, &[at(32.0, 32.0)]);
        assert_eq!(t.height(at(32.0, 32.0)), -3.0);
        // With falloff, less at the edge than in the middle.
        let mut t = terrain();
        let mut soft = Edit::new(Tool::Sculpt, Op::Add);
        soft.falloff = 1.0;
        stroke(&mut t, &soft, &[at(32.0, 32.0)]);
        let (middle, edge) = (t.height(at(32.0, 32.0)), t.height(at(35.5, 32.0)));
        assert!(middle > 0.9 && edge > 0.0 && edge < middle * 0.5, "{middle} {edge}");
    }

    #[test]
    fn gamma_reshapes_the_brush() {
        let sample = |gamma: f32| {
            let mut t = terrain();
            let mut e = Edit::new(Tool::Sculpt, Op::Add);
            e.falloff = 1.0;
            e.gamma = gamma;
            stroke(&mut t, &e, &[at(32.0, 32.0)]);
            t.height(at(34.5, 32.0))
        };
        assert!(sample(0.5) > sample(1.0) && sample(1.0) > sample(2.0));
    }

    #[test]
    fn smooth_evens_out_a_spike() {
        let mut t = terrain();
        t.set_height(at(32.0, 32.0), 10.0);
        let mut e = hard(Tool::Sculpt, Op::Average);
        e.strength = 0.5;
        stroke(&mut t, &e, &[at(32.0, 32.0)]);
        let peak = t.height(at(32.0, 32.0));
        assert!(peak < 10.0 && peak > 0.0, "{peak}");
        assert!(t.height(at(33.0, 32.0)) > 0.0, "spread to its neighbours");
    }

    #[test]
    fn flatten_moves_to_a_height() {
        let mut t = terrain();
        let mut raise = hard(Tool::Sculpt, Op::Add);
        raise.strength = 4.0;
        raise.size = 30.0;
        stroke(&mut t, &raise, &[at(32.0, 32.0)]);
        let mut flat = hard(Tool::Height, Op::Add);
        flat.height = 1.5;
        stroke(&mut t, &flat, &[at(32.0, 32.0)]);
        assert_eq!(t.height(at(32.0, 32.0)), 1.5);
        assert_eq!(t.height(at(44.0, 32.0)), 4.0, "outside the flattening brush");
        // Half strength goes half way.
        flat.height = 0.5;
        flat.strength = 0.5;
        stroke(&mut t, &flat, &[at(32.0, 32.0)]);
        assert_eq!(t.height(at(32.0, 32.0)), 1.0);
    }

    #[test]
    fn slope_ramps_between_two_points() {
        let mut t = terrain();
        let mut e = hard(Tool::Sculpt, Op::Gradient);
        e.size = 6.0;
        e.gradient = Some((Vec3::new(10.0, 0.0, 32.0), Vec3::new(50.0, 8.0, 32.0)));
        let points = dabs(&[at(10.0, 32.0), at(50.0, 32.0)], 1.5);
        stroke(&mut t, &e, &points);
        let h = |x: f32| t.height(at(x, 32.0));
        assert!(h(12.0) < 1.0, "{}", h(12.0));
        assert!((h(30.0) - 4.0).abs() < 0.5, "{}", h(30.0));
        assert!(h(48.0) > 7.0, "{}", h(48.0));
        assert!(h(20.0) < h(30.0) && h(30.0) < h(40.0));
        assert_eq!(t.height(at(30.0, 45.0)), 0.0, "off to the side");
    }

    #[test]
    fn auto_regions_grow_the_terrain_when_sculpting_only() {
        let mut t = terrain();
        let mut e = hard(Tool::Sculpt, Op::Add);
        let step = stroke(&mut t, &e, &[at(-20.0, 10.0)]);
        assert!(t.has_region(IVec2::new(-1, 0)));
        assert_eq!(step.added(), vec![IVec2::new(-1, 0)]);
        e.auto_regions = false;
        stroke(&mut t, &e, &[at(-100.0, 10.0)]);
        assert!(!t.has_region(IVec2::new(-2, 0)));
        let paint = hard(Tool::Holes, Op::Add);
        stroke(&mut t, &paint, &[at(-100.0, 10.0)]);
        assert!(!t.has_region(IVec2::new(-2, 0)), "painting never adds regions");
    }

    #[test]
    fn texture_base_paint_and_spray() {
        let mut t = terrain();
        let mut e = hard(Tool::Texture, Op::Replace);
        e.texture = 3;
        e.uv_angle = Some(45.0);
        e.uv_scale = Some(20.0);
        stroke(&mut t, &e, &[at(32.0, 32.0)]);
        let c = t.control(at(32.0, 32.0)).unwrap();
        assert_eq!((c.base(), c.overlay(), c.blend(), c.auto()), (3, 3, 0.0, false));
        assert_eq!((c.angle(), c.uv_scale()), (45.0, 20.0));
        assert!(t.control(at(40.0, 32.0)).unwrap().auto(), "untouched outside the brush");
        // Spraying texture 5 over it blends 5 in as the overlay, a bit each dab.
        let mut spray = hard(Tool::Texture, Op::Add);
        spray.texture = 5;
        spray.strength = 0.3;
        stroke(&mut t, &spray, &[at(32.0, 32.0)]);
        let c = t.control(at(32.0, 32.0)).unwrap();
        assert_eq!((c.base(), c.overlay()), (3, 5));
        assert!((c.blend() - 0.3).abs() < 0.01, "{}", c.blend());
        stroke(&mut t, &spray, &[at(32.0, 32.0), at(32.0, 32.0)]);
        assert!(t.control(at(32.0, 32.0)).unwrap().blend() > 0.85);
        // Subtract blends it back out.
        spray.op = Op::Subtract;
        stroke(&mut t, &spray, &[at(32.0, 32.0)]);
        assert!(t.control(at(32.0, 32.0)).unwrap().blend() < 0.65);
        // Smoothing pulls a hard blend edge towards its neighbours'.
        let mut t2 = terrain();
        t2.set_control(at(32.0, 32.0), Control::new(0, 1, 1.0, 0.0, 0.0, false, false, false));
        let mut smooth = hard(Tool::Texture, Op::Average);
        smooth.size = 2.0;
        stroke(&mut t2, &smooth, &[at(32.5, 32.5)]);
        let b = t2.control(at(32.0, 32.0)).unwrap().blend();
        assert!(b < 1.0 && b > 0.0, "{b}");
    }

    #[test]
    fn colour_wetness_holes_navigation_autoshader() {
        let mut t = terrain();
        let mut colour = hard(Tool::Color, Op::Add);
        colour.color = [1.0, 0.0, 0.0];
        stroke(&mut t, &colour, &[at(32.0, 32.0)]);
        assert_eq!(t.color(at(32.0, 32.0)), Some([255, 0, 0, 128]), "the roughness modifier stays");
        colour.op = Op::Subtract;
        colour.strength = 0.5;
        stroke(&mut t, &colour, &[at(32.0, 32.0)]);
        assert_eq!(t.color(at(32.0, 32.0)), Some([255, 128, 128, 128]), "half way back to white");

        let mut wet = hard(Tool::Roughness, Op::Add);
        wet.roughness = -1.0;
        stroke(&mut t, &wet, &[at(32.0, 32.0)]);
        assert_eq!(t.color(at(32.0, 32.0)).unwrap()[3], 0, "fully wet");
        wet.op = Op::Subtract;
        stroke(&mut t, &wet, &[at(32.0, 32.0)]);
        assert_eq!(t.color(at(32.0, 32.0)).unwrap()[3], 128, "back to no change, exactly");

        let mut hole = hard(Tool::Holes, Op::Add);
        hole.size = 4.0;
        stroke(&mut t, &hole, &[at(32.0, 32.0)]);
        assert!(t.hole(at(32.0, 32.0)) && !t.hole(at(40.0, 32.0)));
        hole.op = Op::Subtract;
        stroke(&mut t, &hole, &[at(32.0, 32.0)]);
        assert!(!t.hole(at(32.0, 32.0)));

        let nav = hard(Tool::Navigation, Op::Add);
        stroke(&mut t, &nav, &[at(32.0, 32.0)]);
        assert!(t.navigation(at(32.0, 32.0)));

        let mut auto = hard(Tool::Autoshader, Op::Subtract);
        stroke(&mut t, &auto, &[at(32.0, 32.0)]);
        assert!(!t.control(at(32.0, 32.0)).unwrap().auto());
        auto.op = Op::Add;
        stroke(&mut t, &auto, &[at(32.0, 32.0)]);
        assert!(t.control(at(32.0, 32.0)).unwrap().auto());
    }

    #[test]
    fn colour_paints_only_on_its_texture() {
        let mut t = terrain();
        t.set_control(at(30.0, 32.0), Control::new(2, 2, 0.0, 0.0, 0.0, false, false, false));
        let mut colour = hard(Tool::Color, Op::Add);
        colour.color = [0.0, 0.0, 0.0];
        colour.on_texture = Some(2);
        stroke(&mut t, &colour, &[at(32.0, 32.0)]);
        assert_eq!(t.color(at(30.0, 32.0)).unwrap()[0], 0);
        assert_eq!(t.color(at(33.0, 32.0)).unwrap()[0], 255, "texture 0 shows there");
    }

    #[test]
    fn slope_filter_keeps_to_its_range() {
        let mut t = terrain();
        // A steep wall along x = 32: everything east is 20 m higher.
        for z in 0..64 {
            for x in 33..64 {
                t.set_height(at(x as f32, z as f32), 20.0);
            }
        }
        let mut paint = hard(Tool::Texture, Op::Replace);
        paint.texture = 4;
        paint.size = 20.0;
        paint.slope = Vec2::new(0.0, 30.0);
        stroke(&mut t, &paint, &[at(32.0, 32.0)]);
        assert_eq!(t.control(at(26.0, 32.0)).unwrap().base(), 4, "flat ground is painted");
        assert_ne!(t.control(at(32.0, 32.0)).unwrap().base(), 4, "the wall isn't");
        // The other way round: only the wall.
        let mut t2 = t.clone();
        paint.slope = Vec2::new(60.0, 90.0);
        paint.texture = 7;
        stroke(&mut t2, &paint, &[at(32.0, 32.0)]);
        assert_eq!(t2.control(at(32.0, 32.0)).unwrap().base(), 7);
        assert_eq!(t2.control(at(26.0, 32.0)).unwrap().base(), 4);
    }

    #[test]
    fn spin_and_jitter_repeat_for_a_seed() {
        let run = |seed: u64| {
            let mut t = terrain();
            let mut e = Edit::new(Tool::Sculpt, Op::Add);
            e.brush = Brush::Square;
            e.spin = 1.0;
            e.jitter = 1.0;
            e.seed = seed;
            stroke(&mut t, &e, &[at(32.0, 32.0), at(32.0, 32.0)]);
            t.export_heights(None).unwrap().1.data
        };
        assert_eq!(run(1), run(1));
        assert_ne!(run(1), run(2));
    }

    #[test]
    fn undo_and_redo() {
        let mut t = terrain();
        let mut history = History { limit: 2, ..Default::default() };
        let edit = hard(Tool::Sculpt, Op::Add);
        for _ in 0..3 {
            let step = stroke(&mut t, &edit, &[at(32.0, 32.0)]);
            history.push(step);
        }
        assert_eq!(t.height(at(32.0, 32.0)), 3.0);
        assert_eq!(history.depth(), (2, 0), "only the limit is kept");
        assert!(history.undo(&mut t));
        assert_eq!(t.height(at(32.0, 32.0)), 2.0);
        assert!(history.undo(&mut t));
        assert_eq!(t.height(at(32.0, 32.0)), 1.0);
        assert!(!history.undo(&mut t), "the oldest step was dropped");
        assert!(history.redo(&mut t));
        assert_eq!(t.height(at(32.0, 32.0)), 2.0);
        // A new edit forgets the redo.
        history.push(stroke(&mut t, &edit, &[at(10.0, 10.0)]));
        assert_eq!(history.depth(), (2, 0));
        assert!(!history.redo(&mut t));

        // Regions added by a stroke go again on undo, and come back on redo.
        let mut history = History::default();
        history.push(stroke(&mut t, &edit, &[at(-10.0, 10.0)]));
        assert!(t.has_region(IVec2::new(-1, 0)));
        history.undo(&mut t);
        assert!(!t.has_region(IVec2::new(-1, 0)));
        history.redo(&mut t);
        assert!(t.has_region(IVec2::new(-1, 0)));
        // Region adding and removing undo too.
        history.push(remove_region(&mut t, IVec2::new(-1, 0)).unwrap());
        assert!(!t.has_region(IVec2::new(-1, 0)));
        history.undo(&mut t);
        assert_eq!(t.height(at(-10.0, 10.0)), 1.0, "it came back with its heights");
        history.push(add_region(&mut t, IVec2::new(3, 3)).unwrap());
        assert!(t.has_region(IVec2::new(3, 3)));
        history.undo(&mut t);
        assert!(!t.has_region(IVec2::new(3, 3)));
        assert!(add_region(&mut t, IVec2::ZERO).is_err());
    }

    #[test]
    fn dabs_fill_a_path() {
        let d = dabs(&[at(0.0, 0.0), at(10.0, 0.0)], 2.5);
        assert_eq!(d.len(), 5);
        assert_eq!(d[4], at(10.0, 0.0));
        assert_eq!(dabs(&[at(1.0, 2.0)], 1.0), vec![at(1.0, 2.0)]);
    }
}
