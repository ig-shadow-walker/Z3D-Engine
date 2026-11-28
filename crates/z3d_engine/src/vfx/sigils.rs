//! Sigils: glowing magic circles drawn from signed distances, after Ultra Elements' Sigils.js.
//! Concentric rings, a rotating band of runes, a star polygon, ticks, sunbursts and spiral arms,
//! revealed by a pen sweeping round (`sigils.wesl` has the drawing). 8 at a time, in three
//! styles: holy, arcane and void.
//!
//! Each visible sigil also borrows an effect light, so its burning strokes light what's near
//! (in front of an upright one, just above a floor one).
//!
//! ```ignore
//! let id = fx.sigils.acquire(SigilStyle::Holy)?;
//! // every frame:
//! if let Some(s) = fx.sigils.get_mut(id) {
//!     s.pos = at;
//!     s.normal = Vec3::Y;
//!     s.radius = 1.5;
//!     s.reveal = k;          // 0..1: rings, then runes, then the star, then the core
//!     s.intensity = 4.0;
//!     s.rotation = age * 0.6;
//! }
//! fx.sigils.release(id);
//! ```

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::{EffectLights, FxBlend, FxShapes, ShapeDesc, ShapeId, VfxSystems};

/// How many sigils can be live at once.
pub const MAX_SIGILS: usize = 8;
const SHADER: &str = "embedded://z3d_engine/vfx/sigils.wesl";
/// A visible sigil's light: this times its intensity times its radius (bigger, brighter circles
/// throw more light), reaching about two radii.
pub const LIGHT_GAIN: f32 = 1.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Reflect)]
pub enum SigilStyle {
    /// Double ring, runes, ticks, a hexagram, a sunburst (gold).
    #[default]
    Holy,
    /// A dashed counter-ring, two rune bands, a heptagram (violet).
    Arcane,
    /// A broken ring, glitching runes, an octagram, inward spiral arms (deep purple).
    Void,
}

impl SigilStyle {
    /// Its colour when acquired.
    pub fn color(self) -> LinearRgba {
        match self {
            SigilStyle::Holy => LinearRgba::rgb(1.0, 0.72, 0.3),
            SigilStyle::Arcane => LinearRgba::rgb(0.55, 0.32, 1.0),
            SigilStyle::Void => LinearRgba::rgb(0.62, 0.12, 1.0),
        }
    }

    fn number(self) -> f32 {
        match self {
            SigilStyle::Holy => 0.0,
            SigilStyle::Arcane => 1.0,
            SigilStyle::Void => 2.0,
        }
    }
}

/// One sigil; change it every frame.
#[derive(Clone, Debug)]
pub struct Sigil {
    /// Its centre.
    pub pos: Vec3,
    /// The way its face points (up for one on the floor).
    pub normal: Vec3,
    /// Its outer ring's radius, in metres (1.5).
    pub radius: f32,
    pub color: LinearRgba,
    /// Brightness (4).
    pub intensity: f32,
    /// 0..1: how much of it the pen has drawn.
    pub reveal: f32,
    /// Radians: the rune bands and stars turn with it.
    pub rotation: f32,
    pub style: SigilStyle,
    /// Picks its runes (set when acquired; casts pass their own).
    pub seed: f32,
    active: bool,
    generation: u32,
    light: Option<usize>,
}

impl Default for Sigil {
    fn default() -> Self {
        Sigil {
            pos: Vec3::ZERO,
            normal: Vec3::Y,
            radius: 1.5,
            color: SigilStyle::Holy.color(),
            intensity: 4.0,
            reveal: 1.0,
            rotation: 0.0,
            style: SigilStyle::Holy,
            seed: 0.0,
            active: false,
            generation: 0,
            light: None,
        }
    }
}

/// A sigil's handle (stale once released and its slot reused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SigilId {
    slot: usize,
    generation: u32,
}

/// Every sigil.
#[derive(Resource)]
pub struct Sigils {
    sigils: Vec<Sigil>,
    seed_state: u32,
    shapes: Vec<ShapeId>,
}

impl Default for Sigils {
    fn default() -> Self {
        Sigils { sigils: vec![Sigil::default(); MAX_SIGILS], seed_state: 12345, shapes: Vec::new() }
    }
}

impl Sigils {
    /// A sigil in `style` with its colour and the defaults (radius 1.5, intensity 4, revealed);
    /// `None` when all 8 are live.
    pub fn acquire(&mut self, style: SigilStyle) -> Option<SigilId> {
        let slot = self.sigils.iter().position(|s| !s.active)?;
        self.seed_state = self.seed_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let old = &self.sigils[slot];
        let generation = old.generation.wrapping_add(1);
        let light = old.light;
        self.sigils[slot] = Sigil { active: true, generation, light, style, color: style.color(), seed: (self.seed_state % 1000) as f32, ..default() };
        Some(SigilId { slot, generation })
    }

    pub fn get_mut(&mut self, id: SigilId) -> Option<&mut Sigil> {
        self.sigils.get_mut(id.slot).filter(|s| s.active && s.generation == id.generation)
    }

    pub fn release(&mut self, id: SigilId) {
        if let Some(s) = self.get_mut(id) {
            s.active = false;
        }
    }

    pub fn live(&self) -> usize {
        self.sigils.iter().filter(|s| s.active).count()
    }
}

/// A quad from -1 to 1 whose uv is its position (the shader reads q = uv * 1.1).
fn quad() -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    let corners = [[-1.0f32, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, corners.iter().map(|c| [c[0], c[1], 0.0]).collect::<Vec<_>>());
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; 4]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, corners.to_vec());
    mesh.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]));
    mesh
}

/// The plane's transform: x along basis_from(n)[0], y along its [1] (as the original's), 1.1
/// radii across for the outer glow, lifted 1.5 cm off its surface.
fn placement(s: &Sigil) -> Transform {
    let n = s.normal.normalize_or(Vec3::Y);
    let t = if n.y.abs() < 0.99 { n.cross(Vec3::Y).normalize() } else { Vec3::X };
    let b = t.cross(n);
    // (t, b, n) is a reflection; turn it into a rotation with b flipped and undo that with scale.
    let rotation = Quat::from_mat3(&Mat3::from_cols(t, -b, n));
    let r = s.radius * 1.1;
    Transform { translation: s.pos + n * 0.015, rotation, scale: Vec3::new(r, -r, 1.0) }
}

/// Passes the sigils to their shapes and lights.
fn draw_sigils(time: Res<Time>, mut sigils: ResMut<Sigils>, mut shapes: ResMut<FxShapes>, mut lights: ResMut<EffectLights>) {
    if sigils.shapes.is_empty() {
        sigils.shapes = (0..MAX_SIGILS).map(|i| shapes.add(ShapeDesc::new(format!("Sigil {i}"), quad(), SHADER, FxBlend::Add))).collect();
    }
    let t = time.elapsed_secs_wrapped() % 3600.0;
    let ids = sigils.shapes.clone();
    for (s, id) in sigils.sigils.iter_mut().zip(ids) {
        let on = s.active && s.intensity > 0.0 && s.reveal > 0.0;
        let shape = shapes.get_mut(id);
        shape.visible = on;
        if !on {
            if let Some(l) = s.light.take() {
                lights.release(l);
            }
            continue;
        }
        shape.transform = placement(s);
        let c = s.color * s.intensity;
        shape.params[0] = Vec4::new(c.red, c.green, c.blue, s.reveal);
        shape.params[1] = Vec4::new(s.style.number(), s.seed, s.rotation, 0.0);
        if s.light.is_none() {
            s.light = lights.acquire();
        }
        if let Some(l) = s.light.and_then(|l| lights.get_mut(l)) {
            let floor = s.normal.y > 0.7;
            let n = s.normal.normalize_or(Vec3::Y);
            let flicker = 0.9 + 0.1 * (t * 23.0 + s.seed).sin() * (t * 7.3 + s.seed * 0.37).sin();
            l.pos = s.pos + n * if floor { 0.3 } else { 0.2 } * s.radius;
            l.end = None;
            l.range = 2.2 * s.radius + 1.5;
            l.color = s.color;
            l.intensity = LIGHT_GAIN * s.intensity * (s.reveal * 1.5).min(1.0) * s.radius * flicker;
        }
    }
}

pub(super) fn plugin(app: &mut App) {
    embedded_asset!(app, "sigils.wesl");
    app.init_resource::<Sigils>().add_systems(Update, draw_sigils.in_set(VfxSystems::Simulate));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigils_take_their_styles_colour_and_go_stale_when_released() {
        let mut sigils = Sigils::default();
        let a = sigils.acquire(SigilStyle::Void).unwrap();
        let s = sigils.get_mut(a).unwrap();
        assert_eq!(s.color, SigilStyle::Void.color());
        assert_eq!(s.radius, 1.5);
        for _ in 1..MAX_SIGILS {
            sigils.acquire(SigilStyle::Holy).unwrap();
        }
        assert!(sigils.acquire(SigilStyle::Holy).is_none());
        sigils.release(a);
        let b = sigils.acquire(SigilStyle::Arcane).unwrap();
        assert!(sigils.get_mut(a).is_none());
        assert_eq!(sigils.get_mut(b).unwrap().style, SigilStyle::Arcane);
    }

    #[test]
    fn a_floor_sigil_lies_flat_with_its_axes_as_the_originals() {
        let s = Sigil { pos: Vec3::new(1.0, 0.0, 2.0), normal: Vec3::Y, radius: 2.0, ..default() };
        let tr = placement(&s);
        // Local x goes along basis_from(up)[0] = +x, local y along its [1] = cross(x, up) = +z.
        let x = tr.transform_point(Vec3::X) - tr.translation;
        let y = tr.transform_point(Vec3::Y) - tr.translation;
        assert!((x - Vec3::X * 2.2).length() < 1e-4, "{x}");
        assert!((y - Vec3::Z * 2.2).length() < 1e-4, "{y}");
        assert!((tr.translation.y - 0.015).abs() < 1e-6);
    }
}
