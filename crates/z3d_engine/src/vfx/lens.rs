//! Gravitational lensing for black holes and the void, after Ultra Elements' Lens.js: a point-mass
//! (Schwarzschild, weak-field) thin lens as in James, von Tunzelmann, Franklin & Thorne 2015 — a
//! pixel at angle θ from the lens shows the source at `β = θ - θE² θ / |θ|²`, so the background is
//! pushed out, smeared into the Einstein ring at θE, and mirrored inside it round the shadow.
//! Optionally an accretion disk traced along Schwarzschild null geodesics (blackbody at
//! `T ~ r^-3/4`, Doppler and gravitational shifts), and one photographic-negative shell (the
//! void's collapse).
//!
//! Up to two lenses and the shell are drawn by one camera-facing plane that fills the view at the
//! nearest lens's depth and reads the scene behind it (the view's transmission texture), so things
//! in front stay sharp; with the depth prepass, things just behind the lens plane ease in as the
//! original's do. Steer it every frame: [`Lens::set`] (which clears the disk; write the disk after
//! it), [`Lens::shell`], and [`Lens::active`].

use bevy::asset::embedded_asset;
use bevy::camera::CameraProjection;
use bevy::prelude::*;

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

pub const SHADER: &str = "embedded://z3d_engine/vfx/lens.wesl";
/// How many lenses at once.
pub const MAX: usize = 2;

/// A traced accretion disk round a lens (the original's `lenses[i].disk`).
#[derive(Clone, Copy, Debug)]
pub struct LensDisk {
    pub on: bool,
    /// Its normal.
    pub axis: Vec3,
    /// The Schwarzschild radius (metres): the disk's unit.
    pub rs: f32,
    /// Inner and outer edges (in rs).
    pub inner: f32,
    pub outer: f32,
    /// At the inner edge (kelvin).
    pub temperature: f32,
    /// Orbital speed as a fraction of Kepler's (beaming).
    pub beaming: f32,
    pub intensity: f32,
    pub tint: LinearRgba,
    /// Rotation phase (seconds).
    pub phase: f32,
    /// Radians a second at the inner edge.
    pub spin: f32,
    /// Light bending 0..1 (0: the blast ring after the collapse, no lensing).
    pub bend: f32,
    /// The shadow 0..1.
    pub shadow: f32,
    /// The background's frame-dragging twist (radians at the Einstein ring).
    pub twist: f32,
}

impl Default for LensDisk {
    fn default() -> Self {
        LensDisk {
            on: false,
            axis: Vec3::Y,
            rs: 0.12,
            inner: 3.0,
            outer: 14.0,
            temperature: 4800.0,
            beaming: 0.6,
            intensity: 6.0,
            tint: LinearRgba::WHITE,
            phase: 0.0,
            spin: 2.2,
            bend: 1.0,
            shadow: 1.0,
            twist: 0.0,
        }
    }
}

/// One lens.
#[derive(Clone, Copy, Debug)]
pub struct LensSlot {
    pub pos: Vec3,
    /// The Einstein ring's radius for a source at infinity (metres).
    pub einstein: f32,
    /// The black shadow's radius (metres).
    pub horizon: f32,
    /// The deflection (the lens's "mass") and ring; 0 switches it off.
    pub strength: f32,
    pub disk: LensDisk,
}

impl Default for LensSlot {
    fn default() -> Self {
        LensSlot { pos: Vec3::ZERO, einstein: 1.0, horizon: 0.4, strength: 0.0, disk: LensDisk::default() }
    }
}

/// The photographic-negative spherical shell (amount 0: off).
#[derive(Clone, Copy, Debug)]
pub struct LensShell {
    pub pos: Vec3,
    pub radius: f32,
    pub thickness: f32,
    pub amount: f32,
}

impl Default for LensShell {
    fn default() -> Self {
        LensShell { pos: Vec3::ZERO, radius: 1.0, thickness: 0.3, amount: 0.0 }
    }
}

/// The lenses.
#[derive(Resource, Default)]
pub struct Lens {
    /// Off: nothing is drawn, whatever the lenses say.
    pub active: bool,
    pub lenses: [LensSlot; MAX],
    pub shell: LensShell,
    shape: Option<ShapeId>,
}

impl Lens {
    /// Sets lens `i` (0 or 1): radii in metres; `strength` 0 switches it off. Clears its disk.
    pub fn set(&mut self, i: usize, pos: Vec3, einstein: f32, horizon: f32, strength: f32) {
        let l = &mut self.lenses[i];
        l.pos = pos;
        l.einstein = einstein;
        l.horizon = horizon;
        l.strength = strength;
        l.disk.on = false;
    }

    /// Whether anything would show.
    pub fn showing(&self) -> bool {
        self.active && (self.lenses.iter().any(|l| l.strength > 0.0) || self.shell.amount > 0.0)
    }
}

/// The plane's parameters for one frame: lens slots packed 7 vec4 each (the original's uA..uG),
/// then the shell. Returns the plane's view depth, or None when nothing is in front of the camera.
pub fn pack(lens: &Lens, view_from_world: Mat4, clip_from_view: Mat4, near: f32, aspect: f32, height_px: f32, params: &mut [Vec4; 16]) -> Option<f32> {
    let k = clip_from_view.y_axis.y * 0.5;
    let px = 1.0 / height_px.max(1.0);
    let mut plane = f32::INFINITY;
    let mut twist = [0.0f32; MAX];
    let mut n = 0;
    for l in &lens.lenses {
        if l.strength <= 0.0 {
            continue;
        }
        let v = view_from_world.transform_point3(l.pos);
        let z = -v.z;
        let d = &l.disk;
        let dk = d.on && d.rs > 0.0;
        if z <= near && !dk {
            continue;
        }
        let c = clip_from_view * v.extend(1.0);
        let ndc = c.truncate() / c.w;
        let zz = z.max(near);
        let te = l.einstein * k / zz;
        let b = n * 7;
        params[b] = Vec4::new((ndc.x * 0.5 + 0.5) * aspect, ndc.y * 0.5 + 0.5, if z > near { te * te * l.strength } else { 0.0 }, l.horizon * k / zz);
        params[b + 1] = Vec4::new(z, l.horizon, if dk { 0.0 } else { 1.5 * l.strength.min(2.0) }, 1.0 / (2.0 * l.einstein).max(0.1));
        params[b + 2] = l.pos.extend(if dk { d.rs } else { 0.0 });
        twist[n] = if dk { d.twist } else { 0.0 };
        if dk {
            params[b + 3] = d.axis.normalize_or(Vec3::Y).extend(d.intensity);
            params[b + 4] = Vec4::new(d.inner, d.outer, d.temperature, d.beaming);
            params[b + 5] = Vec4::new(d.bend, d.shadow, d.phase, px * zz / (k * d.rs));
            params[b + 6] = Vec4::new(d.tint.red, d.tint.green, d.tint.blue, d.spin);
            plane = plane.min(z - (d.outer * 1.08 + 3.0) * d.rs);
        } else {
            plane = plane.min(z - l.horizon * 1.05);
        }
        n += 1;
    }
    for i in n..MAX {
        let b = i * 7;
        params[b] = Vec4::new(-100.0, -100.0, 0.0, 0.0);
        params[b + 1] = Vec4::new(1e9, 0.0, 0.0, 1.0);
        params[b + 2] = Vec4::ZERO;
    }
    let sh = &lens.shell;
    params[14] = sh.pos.extend(sh.radius);
    params[15] = Vec4::new(sh.thickness, sh.amount.max(0.0), twist[0], twist[1]);
    if sh.amount > 0.0 {
        let z = -view_from_world.transform_point3(sh.pos).z;
        plane = plane.min(z - sh.radius);
    }
    if !plane.is_finite() {
        return None;
    }
    Some(plane.max(near * 1.5))
}

/// Places the lens plane in front of the camera and passes the lenses to it.
pub(super) fn update_lens(mut lens: ResMut<Lens>, mut shapes: ResMut<FxShapes>, cameras: Query<(&GlobalTransform, &Projection, &Camera), With<Camera3d>>) {
    let showing = lens.showing();
    if lens.shape.is_none() {
        if !showing {
            return;
        }
        lens.shape = Some(shapes.add(ShapeDesc::new("Lens", Rectangle::new(2.0, 2.0).into(), SHADER, FxBlend::Refract)));
    }
    let shape = shapes.get_mut(lens.shape.unwrap());
    shape.visible = false;
    if !showing {
        return;
    }
    let Some((transform, Projection::Perspective(p), camera)) = cameras.iter().next() else { return };
    let height = camera.logical_viewport_size().map_or(720.0, |s| s.y);
    let world_from_view = transform.to_matrix();
    let Some(depth) = pack(&lens, world_from_view.inverse(), p.get_clip_from_view(), p.near, p.aspect_ratio, height, &mut shape.params) else { return };
    let half_h = depth * (p.fov * 0.5).tan() * 1.05;
    let (_, rotation, translation) = transform.to_scale_rotation_translation();
    shape.transform = Transform { translation: translation + rotation * Vec3::NEG_Z * depth, rotation, scale: Vec3::new(half_h * p.aspect_ratio, half_h, 1.0) };
    shape.visible = true;
}

pub(super) fn plugin(app: &mut App) {
    embedded_asset!(app, "lens.wesl");
    app.init_resource::<Lens>().add_systems(Update, update_lens.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lens_ahead_packs_its_ring_and_puts_the_plane_in_front_of_it() {
        let mut lens = Lens { active: true, ..default() };
        lens.set(0, Vec3::new(0.0, 0.0, -10.0), 1.0, 0.4, 1.0);
        assert!(lens.showing());
        let proj = PerspectiveProjection { fov: 1.0, aspect_ratio: 1.5, ..default() };
        let mut params = [Vec4::ZERO; 16];
        let depth = pack(&lens, Mat4::IDENTITY, proj.get_clip_from_view(), proj.near, 1.5, 720.0, &mut params).unwrap();
        assert!((depth - (10.0 - 0.42)).abs() < 1e-4);
        // Centred on the screen; thetaE^2 from the projection.
        assert!((params[0].x - 0.75).abs() < 1e-5 && (params[0].y - 0.5).abs() < 1e-5);
        let k = 0.5 / (0.5f32).tan();
        assert!((params[0].z - (k / 10.0).powi(2)).abs() < 1e-5);
        // The empty slot can't touch anything.
        assert_eq!(params[8].x, 1e9);
        lens.set(0, Vec3::new(0.0, 0.0, 5.0), 1.0, 0.4, 1.0);
        assert!(pack(&lens, Mat4::IDENTITY, proj.get_clip_from_view(), proj.near, 1.5, 720.0, &mut params).is_none(), "behind the camera");
    }
}
