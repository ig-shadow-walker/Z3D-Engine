//! Spikes: rock and ice spikes that erupt from the ground (Upheaval's rock line, Frost Nova's
//! ring, Ice Wall), after Ultra Elements' Spikes.js. 48 at a time.
//!
//! - Rock: 4 variants of stacked strata with ledges, faceted sides and a fractured top, drawn as
//!   lit PBR (the sun, effect lights and shadows reach them) with the original's strata, fractures,
//!   dust, bump and heat: blackbody glow deep in the fractures and on the broken face towards what
//!   threw them up.
//! - Ice: 4 variants of hexagonal crystal clusters, refracting the scene behind them through an
//!   exact convex exit (each crystal's planes), with Beer-Lambert absorption, frost on edges and at
//!   the base, interior veils, glints, and a glowing growth front.
//!
//! A spike rises (ease-out-back) over `rise` seconds after `delay`, stands until `life`, then
//! crumbles over `crumble`: sinks, shrinks, tilts and fades.
//!
//! ```ignore
//! let id = spikes.spawn(Spike { pos, dir: Vec3::Y, height: 2.0, radius: 0.4, material: SpikeMaterial::Ice, ..default() });
//! if let Some(s) = id.and_then(|id| spikes.get_mut(id)) { s.heat = 0.8; }
//! ```

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::{ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::PrimitiveTopology;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Extent3d, ShaderType, TextureDimension, TextureFormat};
use bevy::shader::ShaderRef;

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

/// The most spikes at once.
pub const MAX_SPIKES: usize = 48;

const ROCK_SHADER: &str = "embedded://z3d_engine/vfx/spike_rock.wesl";
const ICE_SHADER: &str = "embedded://z3d_engine/vfx/spike_ice.wesl";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SpikeMaterial {
    #[default]
    Rock,
    Ice,
}

/// A spike to spawn (the original's options and defaults).
#[derive(Clone, Copy, Debug)]
pub struct Spike {
    /// Its base on the ground.
    pub pos: Vec3,
    /// Which way it grows (normalised for you).
    pub dir: Vec3,
    pub height: f32,
    pub radius: f32,
    pub material: SpikeMaterial,
    /// Seconds before it rises.
    pub delay: f32,
    /// Seconds to rise.
    pub rise: f32,
    /// Seconds from rising until it crumbles.
    pub life: f32,
    /// Seconds to crumble away.
    pub crumble: f32,
    /// 0..1: rock glowing hot in its fractures and broken face.
    pub heat: f32,
    /// Its shape and look (variant, spin, fractures); `None`: a fresh one.
    pub seed: Option<u32>,
}

impl Default for Spike {
    fn default() -> Self {
        Spike { pos: Vec3::ZERO, dir: Vec3::Y, height: 2.0, radius: 0.4, material: SpikeMaterial::Rock, delay: 0.0, rise: 0.15, life: 4.0, crumble: 0.6, heat: 0.0, seed: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SpikeStage {
    #[default]
    Waiting,
    Rising,
    Standing,
    Crumbling,
}

/// A live spike, as effects read (and nudge) it.
#[derive(Clone, Debug, Default)]
pub struct SpikeState {
    pub active: bool,
    pub spike: Spike,
    /// The seed it was spawned with (to tell a recycled slot from your own).
    pub seed: u32,
    /// Its heat now (effects may change it as it cools).
    pub heat: f32,
    pub age: f32,
    pub stage: SpikeStage,
    /// How far it has risen (ease-out-back, overshoots 1).
    pub emerge: f32,
    /// 1 until it crumbles, then down to 0.
    pub fade: f32,
    /// The unit spike to the world, as it stands now.
    pub matrix: Mat4,
    /// Its body as a capsule (both ends and radius), for things that collide with it.
    pub capsule: (Vec3, Vec3, f32),
}

impl SpikeState {
    /// Its tip, in the world, now.
    pub fn top(&self) -> Vec3 {
        self.matrix.transform_point3(Vec3::new(0.0, 1.02, 0.0))
    }
}

/// A spike's slot in [`Spikes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpikeId(pub usize);

/// How every spike looks (the original's `fx.spikes.uniforms`; spells set these).
#[derive(Clone, Copy, Debug)]
pub struct SpikeLook {
    /// Strata contrast, vein width, heat glow scale, bump.
    pub rock_look: Vec4,
    /// Dust settled on ledges and caked on the foot.
    pub rock_dust: Vec3,
    /// Beer-Lambert absorption per metre (red highest: cyan ice).
    pub ice_absorb: Vec3,
    /// Index of refraction, frost, interior, glints.
    pub ice_look: Vec4,
    /// The growth front's glow (the original's units).
    pub ice_glow: Vec3,
}

impl Default for SpikeLook {
    fn default() -> Self {
        SpikeLook { rock_look: Vec4::new(1.0, 0.022, 1.0, 1.0), rock_dust: Vec3::new(0.15, 0.13, 0.11), ice_absorb: Vec3::new(2.6, 0.75, 0.3), ice_look: Vec4::new(1.31, 1.0, 1.0, 1.0), ice_glow: Vec3::new(0.6, 1.6, 2.6) }
    }
}

/// Every spike.
#[derive(Resource)]
pub struct Spikes {
    pub look: SpikeLook,
    slots: Vec<SpikeState>,
    next_seed: u32,
}

impl Default for Spikes {
    fn default() -> Self {
        Spikes { look: SpikeLook::default(), slots: vec![SpikeState::default(); MAX_SPIKES], next_seed: 0x2545_f491 }
    }
}

fn ease_out_back(x: f32) -> f32 {
    let (c1, c3, y) = (1.70158, 2.70158, x - 1.0);
    1.0 + c3 * y * y * y + c1 * y * y
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Spikes {
    /// Spawns a spike; `None` when all 48 are live.
    pub fn spawn(&mut self, spike: Spike) -> Option<SpikeId> {
        let i = self.slots.iter().position(|s| !s.active)?;
        let seed = spike.seed.unwrap_or_else(|| {
            self.next_seed = super::noise::pcg(self.next_seed);
            self.next_seed >> 8
        });
        let mut spike = spike;
        spike.dir = spike.dir.normalize_or(Vec3::Y);
        spike.seed = Some(seed);
        let s = &mut self.slots[i];
        *s = SpikeState { active: true, spike, seed, heat: spike.heat, age: 0.0, stage: SpikeStage::Waiting, emerge: 0.0, fade: 1.0, matrix: Mat4::IDENTITY, capsule: (Vec3::ZERO, Vec3::ZERO, 0.0) };
        pose(s, -spike.height, 0.75, 1.0, 0.0);
        Some(SpikeId(i))
    }

    pub fn get(&self, id: SpikeId) -> Option<&SpikeState> {
        self.slots.get(id.0).filter(|s| s.active)
    }

    pub fn get_mut(&mut self, id: SpikeId) -> Option<&mut SpikeState> {
        self.slots.get_mut(id.0).filter(|s| s.active)
    }

    /// Takes it away at once.
    pub fn release(&mut self, id: SpikeId) {
        if let Some(s) = self.slots.get_mut(id.0) {
            s.active = false;
        }
    }

    /// Spikes standing (or rising, or crumbling) now.
    pub fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.active && s.stage != SpikeStage::Waiting).count()
    }

    pub fn iter(&self) -> impl Iterator<Item = (SpikeId, &SpikeState)> {
        self.slots.iter().enumerate().filter(|(_, s)| s.active).map(|(i, s)| (SpikeId(i), s))
    }

    /// Moves every spike on by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        for h in &mut self.slots {
            if !h.active {
                continue;
            }
            h.age += dt;
            let p = h.spike;
            let t = h.age - p.delay;
            if t < 0.0 {
                h.stage = SpikeStage::Waiting;
                continue;
            }
            if t >= p.life + p.crumble {
                h.active = false;
                continue;
            }
            let ice = p.material == SpikeMaterial::Ice;
            let (offset, radial, axial, tilt);
            if t < p.life {
                let u = (t / p.rise.max(1e-3)).min(1.0);
                h.stage = if u < 1.0 { SpikeStage::Rising } else { SpikeStage::Standing };
                h.emerge = ease_out_back(u);
                offset = (h.emerge - 1.0) * p.height;
                radial = 0.75 + 0.25 * h.emerge.min(1.0);
                axial = 1.0;
                tilt = 0.0;
                h.fade = 1.0;
            } else {
                h.stage = SpikeStage::Crumbling;
                let v = (t - p.life) / p.crumble.max(1e-3);
                offset = -v * v * p.height * if ice { 0.25 } else { 0.55 };
                radial = 1.0 - if ice { 0.45 } else { 0.3 } * v;
                axial = 1.0 - if ice { 0.35 } else { 0.2 } * v;
                tilt = if ice { 0.05 } else { 0.22 } * v * v;
                h.fade = 1.0 - smooth(if ice { 0.1 } else { 0.25 }, 1.0, v);
            }
            pose(h, offset, radial, axial, tilt);
        }
    }
}

fn pose(h: &mut SpikeState, offset: f32, radial: f32, axial: f32, tilt: f32) {
    let p = h.spike;
    let seed = h.seed as f64;
    let yaw = ((seed * 0.618_033_988_7) % 1.0) as f32 * std::f32::consts::TAU;
    let mut q = Quat::from_rotation_arc(Vec3::Y, p.dir);
    if tilt != 0.0 {
        let ax = Vec3::new(seed.cos() as f32, 0.0, seed.sin() as f32);
        q *= Quat::from_axis_angle(ax, tilt);
    }
    q *= Quat::from_rotation_y(yaw);
    let pos = p.pos + p.dir * offset;
    let scale = Vec3::new(p.radius * radial, p.height * axial, p.radius * radial);
    h.matrix = Mat4::from_scale_rotation_translation(scale, q, pos);
    h.capsule = (h.matrix.transform_point3(Vec3::new(0.0, 0.1, 0.0)), h.matrix.transform_point3(Vec3::new(0.0, 0.78, 0.0)), p.radius * radial * 0.5);
}

// --- geometry ---------------------------------------------------------------------------

struct Lcg(u32);

impl Lcg {
    fn new(seed: u32) -> Self {
        Lcg(if seed == 0 { 1 } else { seed })
    }
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 as f64 / 4_294_967_296.0) as f32
    }
}

/// A rock variant in unit space (base ring at y = 0, buried to -0.25, tip near 1): triangle
/// positions and, per vertex, (layer random, seam).
pub fn rock_variant(seed: u32) -> (Vec<[f32; 3]>, Vec<[f32; 2]>) {
    let mut rand = Lcg::new(seed.wrapping_mul(7919).wrapping_add(13));
    let mut r = || rand.next();
    let sides = 7 + (r() * 3.0) as usize;
    let layers = 7 + (r() * 2.0) as usize;
    let tip_y = 0.84 + r() * 0.08;
    let ang: Vec<f32> = (0..sides).map(|i| ((i as f32 + (r() - 0.5) * 0.55) / sides as f32) * std::f32::consts::TAU).collect();
    let bulge: Vec<f32> = (0..sides).map(|_| 0.86 + r() * 0.26).collect();
    let prof = |y: f32| 0.1 + 0.9 * (1.0 - y.max(0.0) / 1.02).max(0.0).powf(0.9);
    let mut bounds = vec![-0.25f32];
    for l in 1..layers {
        bounds.push(tip_y * (l as f32 / layers as f32).powf(0.85) + (r() - 0.5) * 0.03);
    }
    bounds.push(tip_y);
    struct Ring {
        pts: Vec<Vec3>,
        layer: f32,
        seam: bool,
    }
    let mut rings: Vec<Ring> = Vec::new();
    for l in 0..layers {
        let (ox, oz, k, tw) = ((r() - 0.5) * 0.12, (r() - 0.5) * 0.12, 0.9 + r() * 0.2, (r() - 0.5) * 0.12);
        let lr = r();
        let y0 = bounds[l] + if l > 0 { 0.006 } else { 0.0 };
        let y1 = bounds[l + 1];
        for (f, jit) in [(0.0f32, 0.04f32), (0.5, 0.1), (1.0, 0.04)] {
            let y = y0 + (y1 - y0) * f;
            let rr0 = prof(y) * k;
            let pts = ang
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let rr = rr0 * bulge[i] * (1.0 + (r() - 0.5) * jit * 2.0);
                    Vec3::new((a + tw).cos() * rr + ox * rr0, y, (a + tw).sin() * rr + oz * rr0)
                })
                .collect();
            rings.push(Ring { pts, layer: lr, seam: f == 0.0 && l > 0 });
        }
    }
    let top0 = rings.last().unwrap().pts[0];
    let apex = Vec3::new(top0.x * 0.2 + (r() - 0.5) * 0.08, tip_y + 0.08 + r() * 0.1, top0.z * 0.2 + (r() - 0.5) * 0.08);
    let cn = Vec3::new((r() - 0.5) * 1.2, 1.0, (r() - 0.5) * 1.2).normalize();
    let cut = tip_y + 0.02 + r() * 0.04;
    let flatten = |p: Vec3| {
        let d = p.x * cn.x + (p.y - cut) * cn.y + p.z * cn.z;
        if d > 0.0 { p - cn * d } else { p }
    };
    let mut pos = Vec::new();
    let mut rock = Vec::new();
    let mut tri = |a: Vec3, b: Vec3, c: Vec3, layer: f32, seam: f32| {
        for p in [a, b, c] {
            pos.push(flatten(p).to_array());
            rock.push([layer, seam]);
        }
    };
    for ri in 0..rings.len() - 1 {
        let (a, b) = (&rings[ri], &rings[ri + 1]);
        let seam = if b.seam { 1.0 } else { 0.0 };
        let layer = if b.seam { a.layer } else { b.layer };
        for i in 0..sides {
            let j = (i + 1) % sides;
            tri(a.pts[i], b.pts[j], a.pts[j], layer, seam);
            tri(a.pts[i], b.pts[i], b.pts[j], layer, seam);
        }
    }
    let top = rings.last().unwrap();
    for i in 0..sides {
        tri(top.pts[i], apex, top.pts[(i + 1) % sides], top.layer, 0.0);
    }
    (pos, rock)
}

/// One ice crystal: base point, axis, apothem, prism length, tip length, side reference.
#[derive(Clone, Copy, Debug)]
pub struct Crystal {
    pub b: Vec3,
    pub a: Vec3,
    pub w: f32,
    pub l: f32,
    pub t: f32,
    pub s: Vec3,
}

/// An ice variant in unit space: triangle positions, each vertex's crystal, and the crystals.
pub fn ice_variant(seed: u32) -> (Vec<[f32; 3]>, Vec<u32>, Vec<Crystal>) {
    let mut rand = Lcg::new(seed.wrapping_mul(104_729).wrapping_add(7));
    let mut r = || rand.next();
    let mut crystals = Vec::new();
    let tilt_main = Vec3::new((r() - 0.5) * 0.18, 1.0, (r() - 0.5) * 0.18).normalize();
    let w0 = 0.3 + r() * 0.06;
    let l0 = 0.98 - r() * 0.06;
    let t0 = 0.24 + r() * 0.1;
    crystals.push(Crystal { b: Vec3::new(0.0, -0.25, 0.0), a: tilt_main, w: w0, l: l0, t: t0, s: Vec3::X });
    let n = 4 + (r() * 3.0) as usize;
    for i in 0..n {
        let az = ((i as f32 + r() * 0.6) / n as f32) * std::f32::consts::TAU;
        let tilt = 0.35 + r() * 0.45;
        let a = Vec3::new(az.cos() * tilt.sin(), tilt.cos(), az.sin() * tilt.sin());
        let r0 = 0.25 + r() * 0.25;
        let w = 0.1 + r() * 0.12;
        let l = 0.25 + r() * 0.4 + w;
        let t = w * (0.9 + r() * 0.9);
        crystals.push(Crystal { b: Vec3::new(az.cos() * r0, -0.25, az.sin() * r0), a, w, l, t, s: Vec3::X });
    }
    let mut pos = Vec::new();
    let mut which = Vec::new();
    for (ci, c) in crystals.iter_mut().enumerate() {
        let s = Vec3::new(r() - 0.5, r() - 0.5, r() - 0.5).cross(c.a).normalize();
        let u = c.a.cross(s);
        c.s = s;
        let big_r = c.w / (std::f32::consts::PI / 6.0).cos();
        let ring = |h: f32| -> Vec<Vec3> {
            (0..6)
                .map(|k| {
                    let t = (k as f32 - 0.5) * std::f32::consts::PI / 3.0;
                    c.b + c.a * h + s * (t.cos() * big_r) + u * (t.sin() * big_r)
                })
                .collect()
        };
        let lo = ring(0.0);
        let hi = ring(c.l);
        let apex = c.b + c.a * (c.l + c.t);
        let mut tri = |p: Vec3, q: Vec3, rr: Vec3| {
            for v in [p, q, rr] {
                pos.push(v.to_array());
                which.push(ci as u32);
            }
        };
        for k in 0..6 {
            let j = (k + 1) % 6;
            tri(lo[k], lo[j], hi[j]);
            tri(lo[k], hi[j], hi[k]);
            tri(hi[k], hi[j], apex);
        }
    }
    (pos, which, crystals)
}

fn flat_mesh(pos: Vec<[f32; 3]>, uv: Vec<[f32; 2]>) -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.compute_flat_normals();
    mesh
}

fn rock_mesh(variant: u32) -> Mesh {
    let (pos, rock) = rock_variant(variant);
    flat_mesh(pos, rock)
}

/// An f32 as half-float bits (round to nearest; the crystal planes are small, normal numbers).
fn f16_bits(f: f32) -> u16 {
    let b = f.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let man = b & 0x7f_ffff;
    if f == 0.0 || exp <= 0 {
        return sign;
    }
    if exp >= 31 {
        return sign | 0x7c00;
    }
    let mut h = sign as u32 | ((exp as u32) << 10) | (man >> 13);
    if man & 0x1000 != 0 {
        h += 1;
    }
    h as u16
}

/// The crystals of an ice variant as a 3 x 8 texture: per crystal (b, w), (a, L), (s, T).
fn crystal_image(crystals: &[Crystal]) -> Image {
    let mut data = vec![0u8; 3 * 8 * 8];
    for (y, c) in crystals.iter().enumerate().take(8) {
        for (x, v) in [c.b.extend(c.w), c.a.extend(c.l), c.s.extend(c.t)].into_iter().enumerate() {
            for (k, f) in v.to_array().into_iter().enumerate() {
                let o = ((y * 3 + x) * 4 + k) * 2;
                data[o..o + 2].copy_from_slice(&f16_bits(f).to_le_bytes());
            }
        }
    }
    let mut image = Image::new(Extent3d { width: 3, height: 8, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba16Float, RenderAssetUsages::RENDER_WORLD);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor::nearest());
    image
}

// --- drawing ------------------------------------------------------------------------------

#[derive(ShaderType, Reflect, Clone, Copy, Debug, Default)]
pub struct RockUniform {
    /// World to the unit spike: three rows (w: translation).
    pub inv0: Vec4,
    pub inv1: Vec4,
    pub inv2: Vec4,
    /// Variant, heat, fade, seed (0..1).
    pub spike: Vec4,
    /// Radius, height, -, -.
    pub size: Vec4,
    /// Strata contrast, vein width, heat glow, bump.
    pub look: Vec4,
    /// rgb: dust.
    pub dust: Vec4,
    /// xyz: the spike's axis in the world; w: glow brightness (nits per unit).
    pub lean: Vec4,
}

/// Rock spikes: the standard PBR material with the original's rock on top.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct RockExtension {
    #[uniform(100)]
    pub u: RockUniform,
    #[texture(101, dimension = "3d")]
    #[sampler(102)]
    pub noise: Option<Handle<Image>>,
    #[texture(103)]
    #[sampler(104)]
    pub blackbody: Option<Handle<Image>>,
}

impl MaterialExtension for RockExtension {
    fn fragment_shader() -> ShaderRef {
        ROCK_SHADER.into()
    }
}

type RockMaterial = ExtendedMaterial<StandardMaterial, RockExtension>;

/// A rock spike's entity (its slot in [`Spikes`]).
#[derive(Component)]
pub struct RockSlot(pub usize);

/// What drawing the spikes made: rock entities and ice shapes per slot, meshes per variant.
#[derive(Resource, Default)]
struct SpikeDrawing {
    rock_meshes: Vec<Handle<Mesh>>,
    ice_meshes: Vec<Mesh>,
    ice_textures: Vec<Handle<Image>>,
    rocks: Vec<(Entity, Handle<RockMaterial>)>,
    ices: Vec<ShapeId>,
    ice_variant: Vec<u32>,
}

fn step_spikes(time: Res<Time>, mut spikes: ResMut<Spikes>) {
    spikes.step(time.delta_secs());
}

fn inverse_rows(m: Mat4) -> (Vec4, Vec4, Vec4) {
    let inv = m.inverse();
    let r = inv.transpose();
    (r.x_axis, r.y_axis, r.z_axis)
}

#[allow(clippy::too_many_arguments)]
fn draw_spikes(
    mut commands: Commands,
    spikes: Res<Spikes>,
    mut drawing: ResMut<SpikeDrawing>,
    mut shapes: ResMut<FxShapes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<RockMaterial>>,
    textures: Res<super::FxTextures>,
    settings: Res<super::VfxSettings>,
    mut rocks: Query<(&mut Transform, &mut Visibility, &mut Mesh3d), With<RockSlot>>,
) {
    let d = &mut *drawing;
    if d.rocks.is_empty() {
        d.rock_meshes = (0..4).map(|v| meshes.add(rock_mesh(v))).collect();
        for v in 0..4 {
            let (pos, which, crystals) = ice_variant(v);
            let uv = which.iter().map(|&c| [c as f32, 0.0]).collect();
            d.ice_meshes.push(flat_mesh(pos, uv));
            d.ice_textures.push(images.add(crystal_image(&crystals)));
        }
        for i in 0..MAX_SPIKES {
            let material = materials.add(RockMaterial {
                base: StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.85, metallic: 0.0, ..default() },
                extension: RockExtension { u: RockUniform::default(), noise: textures.noise.clone(), blackbody: textures.blackbody.clone() },
            });
            let entity = commands
                .spawn((Name::new("Spike (rock)"), Mesh3d(d.rock_meshes[0].clone()), MeshMaterial3d(material.clone()), Transform::IDENTITY, Visibility::Hidden, NoFrustumCulling, RockSlot(i)))
                .id();
            d.rocks.push((entity, material));
            let mut desc = ShapeDesc::new("Spike (ice)", d.ice_meshes[0].clone(), ICE_SHADER, FxBlend::Refract);
            desc.double_sided = false;
            desc.texture = Some(d.ice_textures[0].clone());
            d.ices.push(shapes.add(desc));
            d.ice_variant.push(0);
        }
        return;
    }
    let look = spikes.look;
    let gain = settings.brightness * super::VfxSettings::NITS_PER_UNIT;
    for (i, s) in spikes.slots.iter().enumerate() {
        let shown = s.active && s.stage != SpikeStage::Waiting;
        let ice = s.spike.material == SpikeMaterial::Ice;
        let variant = s.seed & 3;
        let (rock_entity, rock_material) = d.rocks[i].clone();
        if let Ok((mut transform, mut visibility, mut mesh)) = rocks.get_mut(rock_entity) {
            let want = if shown && !ice { Visibility::Visible } else { Visibility::Hidden };
            if *visibility != want {
                *visibility = want;
            }
            if shown && !ice {
                let m = Transform::from_matrix(s.matrix);
                if *transform != m {
                    *transform = m;
                }
                if mesh.0 != d.rock_meshes[variant as usize] {
                    mesh.0 = d.rock_meshes[variant as usize].clone();
                }
                if let Some(mut mat) = materials.get_mut(&rock_material) {
                    let (inv0, inv1, inv2) = inverse_rows(s.matrix);
                    let axis = s.matrix.transform_vector3(Vec3::Y);
                    mat.extension.u = RockUniform {
                        inv0,
                        inv1,
                        inv2,
                        spike: Vec4::new(variant as f32, s.heat, s.fade, (s.seed % 997) as f32 / 997.0),
                        size: Vec4::new(s.spike.radius, s.spike.height, 0.0, 0.0),
                        look: look.rock_look,
                        dust: look.rock_dust.extend(0.0),
                        lean: axis.extend(gain),
                    };
                    if mat.extension.noise != textures.noise {
                        mat.extension.noise = textures.noise.clone();
                        mat.extension.blackbody = textures.blackbody.clone();
                    }
                    let blend = s.fade < 1.0;
                    let mode = if blend { AlphaMode::Blend } else { AlphaMode::Opaque };
                    if mat.base.alpha_mode != mode {
                        mat.base.alpha_mode = mode;
                    }
                    mat.base.base_color = Color::linear_rgba(1.0, 1.0, 1.0, s.fade);
                }
            }
        }
        let id = d.ices[i];
        let shape = shapes.get_mut(id);
        shape.visible = shown && ice;
        if !(shown && ice) {
            continue;
        }
        if d.ice_variant[i] != variant {
            d.ice_variant[i] = variant;
            shape.set_mesh(d.ice_meshes[variant as usize].clone());
            shape.texture = Some(d.ice_textures[variant as usize].clone());
        }
        shape.transform = Transform::from_matrix(s.matrix);
        let t = s.age - s.spike.delay;
        let fu = (t / (s.spike.rise * 4.0).max(0.3)).min(1.0);
        let (inv0, inv1, inv2) = inverse_rows(s.matrix);
        shape.params[0] = inv0;
        shape.params[1] = inv1;
        shape.params[2] = inv2;
        shape.params[3] = Vec4::new(variant as f32, s.heat, s.fade, (s.seed % 997) as f32 / 997.0);
        shape.params[4] = Vec4::new(s.spike.radius, s.spike.height, fu * 1.3 - 0.05, 1.0 - smooth(0.75, 1.0, fu));
        shape.params[5] = look.ice_absorb.extend(0.0);
        shape.params[6] = look.ice_look;
        shape.params[7] = look.ice_glow.extend(0.0);
    }
}

pub(super) fn plugin(app: &mut App) {
    bevy::asset::embedded_asset!(app, "spike_rock.wesl");
    bevy::asset::embedded_asset!(app, "spike_ice.wesl");
    app.add_plugins(MaterialPlugin::<RockMaterial>::default())
        .init_resource::<Spikes>()
        .init_resource::<SpikeDrawing>()
        .add_systems(Update, step_spikes.in_set(super::VfxSystems::Simulate))
        .add_systems(Update, draw_spikes.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn spikes_rise_stand_and_crumble_away() {
        let mut spikes = Spikes::default();
        let id = spikes.spawn(Spike { pos: Vec3::new(1.0, 0.0, 2.0), height: 2.0, delay: 0.1, rise: 0.2, life: 1.0, crumble: 0.5, seed: Some(5), ..default() }).unwrap();
        spikes.step(0.05);
        assert_eq!(spikes.get(id).unwrap().stage, SpikeStage::Waiting);
        spikes.step(0.15);
        let s = spikes.get(id).unwrap();
        assert_eq!(s.stage, SpikeStage::Rising);
        spikes.step(0.5);
        let s = spikes.get(id).unwrap();
        assert_eq!(s.stage, SpikeStage::Standing);
        assert!((s.top().y - 2.04).abs() < 0.05, "tip at {:?}", s.top());
        spikes.step(0.6);
        assert_eq!(spikes.get(id).unwrap().stage, SpikeStage::Crumbling);
        assert!(spikes.get(id).unwrap().fade < 1.0);
        spikes.step(0.5);
        assert!(spikes.get(id).is_none());
    }

    #[test]
    fn half_floats_round_trip() {
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(-0.25), 0xb400);
        assert_eq!(f16_bits(0.0), 0);
    }

    #[test]
    fn only_48_at_once() {
        let mut spikes = Spikes::default();
        for _ in 0..MAX_SPIKES {
            assert!(spikes.spawn(Spike::default()).is_some());
        }
        assert!(spikes.spawn(Spike::default()).is_none());
    }

    #[test]
    fn variants_are_closed_shapes() {
        for v in 0..4 {
            let (pos, rock) = rock_variant(v);
            assert_eq!(pos.len(), rock.len());
            assert_eq!(pos.len() % 3, 0);
            assert!(pos.iter().all(|p| p[1] >= -0.26 && p[1] < 1.1));
            let (ipos, which, crystals) = ice_variant(v);
            assert_eq!(ipos.len(), which.len());
            assert!((5..=7).contains(&crystals.len()));
            assert_eq!(ipos.len(), crystals.len() * 18 * 3);
        }
    }

    #[test]
    fn rock_faces_point_outward() {
        let mesh = rock_mesh(0);
        let Some(VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        let Some(VertexAttributeValues::Float32x3(n)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
        let out = p.iter().zip(n).filter(|(p, n)| p[1] > 0.0 && p[1] < 0.7 && Vec3::new(p[0], 0.0, p[2]).dot(Vec3::from(**n)) > 0.0).count();
        let side = p.iter().zip(n).filter(|(p, n)| p[1] > 0.0 && p[1] < 0.7 && Vec3::from(**n).y.abs() < 0.7).count();
        assert!(out as f32 > side as f32 * 0.9, "{out} of {side} side faces point out");
    }
}
