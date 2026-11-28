//! Metaballs: raymarched liquid blobs (an acid orb, a water whip) drawn over the scene with
//! refraction, after Ultra Elements' Metaballs.js. Each handle is up to 10 smooth-unioned spheres
//! (the effect moves them every frame), sphere-traced inside one bounding shape: smooth union plus
//! a travelling wobble and acid blisters, an analytic normal, then Fresnel sky and sun over the
//! refracted, Beer-Lambert-tinted scene (`FxBlend::Refract`), plus the acid's inner glow.
//!
//! ```ignore
//! let orb = fx.metaballs.acquire(MetaballPreset::Acid)?;
//! let h = fx.metaballs.get_mut(orb);
//! h.set(0, pos, 0.3);
//! h.count = 1;
//! // ...
//! fx.metaballs.release(orb);
//! ```

use bevy::asset::embedded_asset;
use bevy::prelude::*;

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

pub const SHADER: &str = "embedded://z3d_engine/vfx/metaballs.wesl";

/// Spheres a handle can have.
pub const MAX_SPHERES: usize = 10;
/// Handles at a time.
pub const MAX_BALLS: usize = 4;
const BUBBLE_H: f32 = 0.12 * 0.33 * 0.35;

/// The original's presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaballPreset {
    Water,
    Acid,
}

/// One blob.
#[derive(Clone, Debug)]
pub struct Metaball {
    pub active: bool,
    /// Centre xyz, radius w (m).
    pub spheres: [Vec4; MAX_SPHERES],
    /// How many of `spheres` are on.
    pub count: usize,
    /// 1/m per channel.
    pub absorption: Vec3,
    /// 1/m, grey extinction (scattered out, comes back as in-scatter).
    pub turbidity: f32,
    /// In-scatter albedo of the body.
    pub scatter_color: Vec3,
    /// Its own glow (the original's units).
    pub emission: Vec3,
    /// Smooth-union reach (m).
    pub k: f32,
    /// Surface wobble (m).
    pub wobble: f32,
    /// Acid blisters 0..1.
    pub bubbles: f32,
    /// A dark corroded skin at the silhouette 0..1.
    pub corrosion: f32,
    pub ior: f32,
    pub roughness: f32,
    /// How far the refraction looks through it (times its thickness).
    pub refraction: f32,
    pub rim: f32,
}

impl Default for Metaball {
    fn default() -> Self {
        let mut m = Metaball {
            active: false,
            spheres: [Vec4::ZERO; MAX_SPHERES],
            count: 0,
            absorption: Vec3::ZERO,
            turbidity: 0.0,
            scatter_color: Vec3::ZERO,
            emission: Vec3::ZERO,
            k: 0.25,
            wobble: 0.02,
            bubbles: 0.0,
            corrosion: 0.0,
            ior: 1.33,
            roughness: 0.03,
            refraction: 1.6,
            rim: 0.5,
        };
        m.apply(MetaballPreset::Water);
        m
    }
}

impl Metaball {
    /// Sphere `i`: centre and radius.
    pub fn set(&mut self, i: usize, pos: Vec3, radius: f32) {
        if i < MAX_SPHERES {
            self.spheres[i] = pos.extend(radius);
        }
    }

    /// The original's preset values.
    pub fn apply(&mut self, preset: MetaballPreset) {
        match preset {
            MetaballPreset::Water => {
                let c = 0.12;
                self.absorption = Vec3::new(0.36, 0.045, 0.06) / c;
                self.turbidity = 0.02 / c;
                self.scatter_color = Vec3::new(0.0, 0.085, 0.085);
                self.emission = Vec3::ZERO;
                (self.k, self.wobble, self.bubbles, self.corrosion, self.ior, self.roughness, self.refraction, self.rim) = (0.25, 0.02, 0.0, 0.0, 1.33, 0.03, 1.6, 0.5);
            }
            MetaballPreset::Acid => {
                let c = 0.04;
                self.absorption = Vec3::new(0.45, 0.1, 1.1) / c;
                self.turbidity = 0.08 / c;
                self.scatter_color = Vec3::new(0.05, 0.1, 0.004);
                self.emission = Vec3::new(0.14, 1.0, 0.05);
                (self.k, self.wobble, self.bubbles, self.corrosion, self.ior, self.roughness, self.refraction, self.rim) = (0.3, 0.025, 1.0, 1.0, 1.36, 0.07, 1.2, 0.4);
            }
        }
    }
}

/// Every blob.
#[derive(Resource, Default)]
pub struct Metaballs {
    balls: Vec<Metaball>,
    shapes: Vec<ShapeId>,
}

impl Metaballs {
    /// A blob with a preset's look, or None when all are in use.
    pub fn acquire(&mut self, preset: MetaballPreset) -> Option<usize> {
        if self.balls.len() < MAX_BALLS {
            self.balls.resize_with(MAX_BALLS, Metaball::default);
        }
        let i = self.balls.iter().position(|b| !b.active)?;
        let b = &mut self.balls[i];
        *b = Metaball::default();
        b.apply(preset);
        b.active = true;
        Some(i)
    }

    pub fn get(&self, i: usize) -> Option<&Metaball> {
        self.balls.get(i).filter(|b| b.active)
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut Metaball> {
        self.balls.get_mut(i).filter(|b| b.active)
    }

    pub fn release(&mut self, i: usize) {
        if let Some(b) = self.balls.get_mut(i) {
            b.active = false;
            b.count = 0;
        }
    }

    /// The shape's transform and numbers for blob `i` (None when nothing shows).
    pub fn packed(b: &Metaball) -> Option<(Transform, [Vec4; 16])> {
        let n = b.count.min(MAX_SPHERES);
        if !b.active || n == 0 {
            return None;
        }
        let centre = b.spheres[..n].iter().map(|s| s.truncate()).sum::<Vec3>() / n as f32;
        let pad = b.wobble + b.bubbles * BUBBLE_H;
        let r = b.spheres[..n].iter().map(|s| s.truncate().distance(centre) + s.w).fold(0.0, f32::max) + b.k + pad + 0.02;
        let mut p = [Vec4::ZERO; 16];
        p[..n].copy_from_slice(&b.spheres[..n]);
        p[10] = Vec4::new(b.k, b.wobble, b.bubbles, b.corrosion);
        p[11] = Vec4::new(b.ior, b.roughness, b.refraction, b.rim);
        p[12] = b.absorption.extend(b.turbidity);
        p[13] = b.scatter_color.extend(n as f32);
        p[14] = b.emission.extend(r);
        p[15] = centre.extend(0.0);
        Some((Transform::from_translation(centre).with_scale(Vec3::splat(r)), p))
    }
}

fn draw(mut balls: ResMut<Metaballs>, mut shapes: ResMut<FxShapes>) {
    let balls = &mut *balls;
    if balls.balls.is_empty() {
        return;
    }
    while balls.shapes.len() < MAX_BALLS {
        let mut desc = ShapeDesc::new(format!("Metaball {}", balls.shapes.len()), Sphere::new(1.0).mesh().ico(3).unwrap(), SHADER, FxBlend::Refract);
        desc.double_sided = false;
        balls.shapes.push(shapes.add(desc));
    }
    for (i, b) in balls.balls.iter().enumerate() {
        let shape = shapes.get_mut(balls.shapes[i]);
        match Metaballs::packed(b) {
            Some((t, p)) => {
                shape.visible = true;
                shape.transform = t;
                shape.params = p;
            }
            None => shape.visible = false,
        }
    }
}

pub(super) fn plugin(app: &mut App) {
    embedded_asset!(app, "metaballs.wesl");
    app.init_resource::<Metaballs>().add_systems(Update, draw.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_come_and_go_and_the_bound_holds_every_sphere() {
        let mut m = Metaballs::default();
        let ids: Vec<_> = (0..MAX_BALLS).filter_map(|_| m.acquire(MetaballPreset::Acid)).collect();
        assert_eq!(ids.len(), MAX_BALLS);
        assert!(m.acquire(MetaballPreset::Water).is_none());
        m.release(ids[1]);
        assert_eq!(m.acquire(MetaballPreset::Water), Some(ids[1]));
        let b = m.get_mut(ids[0]).unwrap();
        b.set(0, Vec3::ZERO, 0.3);
        b.set(1, Vec3::new(1.0, 0.0, 0.0), 0.2);
        b.count = 2;
        let (t, p) = Metaballs::packed(b).unwrap();
        assert!(t.scale.x >= 0.5 + 0.2 + b.k);
        assert_eq!(p[13].w, 2.0);
    }
}
