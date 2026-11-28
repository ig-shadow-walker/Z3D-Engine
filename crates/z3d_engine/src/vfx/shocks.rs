//! Shockwaves: expanding shock shells and ground rings that bend the scene behind them (a radial
//! screen-space distortion through the view's transmission texture, proportional to how much
//! shell the view ray crosses, so the rim reads as a lens) and may glow at their front, after
//! Ultra Elements' Shockwaves.js. Fire and forget: [`Shockwaves::spawn`]; a pool of 16 ages
//! them out, and a new one replaces the most advanced when it's full.
//!
//! - sphere: a camera-facing quad sized to the shell's silhouette cone; the profile is the
//!   exact chord through the shell, normalised to 1 at its peak;
//! - ground: a flat quad hugging `pos.y`; a ring with a sharp leading edge and a soft wake.
//!
//! The radius follows a blast wave, `r0 + (r1 - r0) x^0.4` (Sedov-Taylor); emission decays as
//! `(1 - x)^3`, distortion as `(1 - x)^1.5` after a 5% attack. `distortion` is metres of
//! apparent displacement at the shell's depth.

use bevy::asset::embedded_asset;
use bevy::prelude::*;

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

pub const SHADER: &str = "embedded://z3d_engine/vfx/shock.wesl";
/// How many shockwaves live at once.
pub const MAX: usize = 16;

/// One shockwave to spawn (the original's options and defaults).
#[derive(Clone, Copy, Debug)]
pub struct Shock {
    pub pos: Vec3,
    /// Its radius as it starts and ends (metres).
    pub radius0: f32,
    pub radius1: f32,
    /// Seconds.
    pub duration: f32,
    /// The shell's thickness (metres; it thickens to this from half).
    pub thickness: f32,
    /// Metres of apparent displacement at the shell's depth.
    pub distortion: f32,
    /// The glow's colour (linear), times `intensity`.
    pub color: LinearRgba,
    /// 0: no glow, only the bend.
    pub intensity: f32,
    /// A ring on the floor instead of a sphere.
    pub ground: bool,
}

impl Default for Shock {
    fn default() -> Self {
        Shock { pos: Vec3::ZERO, radius0: 0.2, radius1: 6.0, duration: 0.6, thickness: 0.6, distortion: 0.12, color: LinearRgba::WHITE, intensity: 0.0, ground: false }
    }
}

/// A live shockwave's state (one slot of the pool).
#[derive(Clone, Copy, Debug, Default)]
pub struct ShockSlot {
    pub shock: Shock,
    pub active: bool,
    pub age: f32,
}

impl ShockSlot {
    /// 0..1 through its life.
    pub fn progress(&self) -> f32 {
        (self.age / self.shock.duration.max(1e-4)).clamp(0.0, 1.0)
    }

    /// Its radius now.
    pub fn radius(&self) -> f32 {
        let s = &self.shock;
        s.radius0 + (s.radius1 - s.radius0) * self.progress().powf(0.4)
    }

    /// Its thickness now.
    pub fn thickness(&self) -> f32 {
        self.shock.thickness * (0.5 + 0.5 * self.progress())
    }

    /// Its glow's strength now (the colour's multiplier).
    pub fn emission(&self) -> f32 {
        let k = 1.0 - self.progress();
        self.shock.intensity * k * k * k
    }

    /// Its displacement now (metres).
    pub fn distortion(&self) -> f32 {
        let x = self.progress();
        self.shock.distortion * (1.0 - x).powf(1.5) * (x / 0.05).min(1.0)
    }
}

/// The shockwave pool.
#[derive(Resource)]
pub struct Shockwaves {
    pub slots: [ShockSlot; MAX],
    shapes: Vec<ShapeId>,
}

impl Default for Shockwaves {
    fn default() -> Self {
        Shockwaves { slots: [ShockSlot::default(); MAX], shapes: Vec::new() }
    }
}

impl Shockwaves {
    /// Starts a shockwave; returns its slot. A full pool replaces the most advanced one.
    pub fn spawn(&mut self, shock: Shock) -> usize {
        let mut best = 0;
        for (i, s) in self.slots.iter().enumerate() {
            if !s.active {
                best = i;
                break;
            }
            let b = &self.slots[best];
            if s.age / s.shock.duration > b.age / b.shock.duration {
                best = i;
            }
        }
        self.slots[best] = ShockSlot { shock, active: true, age: 0.0 };
        best
    }

    /// How many are alive.
    pub fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.active).count()
    }

    /// Ages them by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        for s in &mut self.slots {
            if s.active {
                s.age += dt;
                if s.age >= s.shock.duration {
                    s.active = false;
                }
            }
        }
    }

    pub fn clear(&mut self) {
        for s in &mut self.slots {
            s.active = false;
        }
    }
}

fn quad() -> Mesh {
    Rectangle::new(2.0, 2.0).into()
}

/// Ages the waves and places their shapes: spheres face the camera, sized to the shell's
/// silhouette; rings lie flat.
pub(super) fn update_shocks(time: Res<Time>, mut shocks: ResMut<Shockwaves>, mut shapes: ResMut<FxShapes>, cameras: Query<&GlobalTransform, With<Camera3d>>) {
    let shocks = &mut *shocks;
    shocks.step(time.delta_secs());
    if shocks.shapes.is_empty() {
        if shocks.live() == 0 {
            return;
        }
        for i in 0..MAX {
            let mut desc = ShapeDesc::new(format!("Shockwave {i}"), quad(), SHADER, FxBlend::Refract);
            desc.depth_bias = 0.0;
            shocks.shapes.push(shapes.add(desc));
        }
    }
    let camera = cameras.iter().next().map_or(Vec3::new(0.0, 5.0, 10.0), |t| t.translation());
    for (slot, &id) in shocks.slots.iter().zip(&shocks.shapes) {
        let shape = shapes.get_mut(id);
        if !slot.active {
            shape.visible = false;
            continue;
        }
        let c = slot.shock.pos;
        let r = slot.radius();
        let th = slot.thickness();
        let outer = r + 0.75 * th;
        let to_c = c - camera;
        let d = to_c.length();
        // A camera inside a sphere shell just loses it (ground rings still draw).
        if !slot.shock.ground && d < outer * 1.05 {
            shape.visible = false;
            continue;
        }
        shape.visible = true;
        shape.transform = if slot.shock.ground {
            Transform::from_translation(c + Vec3::Y * 0.03).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)).with_scale(Vec3::new(outer, outer, 1.0))
        } else {
            let f = to_c / d;
            let size = outer / (1.0 - (outer / d) * (outer / d)).sqrt();
            Transform::from_translation(c).looking_to(f, if f.y.abs() < 0.99 { Vec3::Y } else { Vec3::X }).with_scale(Vec3::new(size, size, 1.0))
        };
        let e = slot.emission();
        let col = slot.shock.color;
        shape.params[0] = c.extend(if slot.shock.ground { 1.0 } else { 0.0 });
        shape.params[1] = Vec4::new(r, th, slot.progress(), 0.0);
        shape.params[2] = Vec4::new(col.red * e, col.green * e, col.blue * e, slot.distortion());
    }
}

pub(super) fn plugin(app: &mut App) {
    embedded_asset!(app, "shock.wesl");
    bevy::shader::load_shader_library!(app, "scene.wesl");
    app.init_resource::<Shockwaves>().add_systems(Update, update_shocks.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shock_grows_as_a_blast_wave_and_fades() {
        let mut s = Shockwaves::default();
        let i = s.spawn(Shock { radius0: 0.2, radius1: 6.0, duration: 1.0, intensity: 2.0, distortion: 0.1, ..default() });
        assert_eq!(s.slots[i].distortion(), 0.0, "it attacks from nothing");
        s.step(0.5);
        let w = s.slots[i];
        assert!((w.radius() - (0.2 + 5.8 * 0.5f32.powf(0.4))).abs() < 1e-5);
        assert!((w.emission() - 2.0 * 0.125).abs() < 1e-5);
        assert!((w.distortion() - 0.1 * 0.5f32.powf(1.5)).abs() < 1e-5);
        s.step(0.6);
        assert_eq!(s.live(), 0);
    }

    #[test]
    fn a_full_pool_replaces_the_most_advanced_wave() {
        let mut s = Shockwaves::default();
        for k in 0..MAX {
            s.spawn(Shock { duration: 1.0 + k as f32, ..default() });
        }
        s.step(0.5);
        let i = s.spawn(Shock { duration: 9.0, ..default() });
        assert_eq!(i, 0, "the shortest-lived, furthest through its life, goes");
        assert_eq!(s.live(), MAX);
    }
}
