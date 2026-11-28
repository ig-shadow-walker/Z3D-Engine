//! Impacts: what effects do to the surfaces round where they strike (soot and heat, hoarfrost, a wet
//! film, magma glowing through cracks, acid stains and foam, holy light, corruption's dead cracks,
//! electric crackle), after Ultra Elements' impact list.
//!
//! In the original every arena surface reads the impacts in its own material. Here surfaces are
//! the game's own, so each impact is a spherical volume decal: a sphere drawn over the scene that
//! finds the surface under each pixel (from the depth prepass, which the first impact turns on for
//! 3D cameras) and paints it, weighted `amount * smoothstep(1, 0.55, distance / radius)` and fading
//! as `(1 - age / life)^2`. 16 at a time; a new one replaces the furthest through its life.

use bevy::asset::embedded_asset;
use bevy::core_pipeline::prepass::DepthPrepass;
use bevy::prelude::*;

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

pub const SHADER: &str = "embedded://z3d_engine/vfx/impact.wesl";
/// How many impacts live at once.
pub const MAX: usize = 16;

/// What an impact leaves (the original's impact types, in its order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ImpactKind {
    /// Soot, and heat while fresh.
    #[default]
    Scorch,
    /// Hoarfrost.
    Frost,
    /// A dark wet film.
    Wet,
    /// Heat glowing out of cracks through a dark crust.
    Magma,
    /// Stains, a wet acid film and fizzing foam.
    Acid,
    /// Gold-white light (its colour) pouring off the surface.
    Holy,
    /// Blackened stone and dead cracks glowing violet near their source.
    Corruption,
    /// Thin wandering lines of light (its colour), reseeded 20 times a second.
    Electric,
}

impl ImpactKind {
    /// The original's names: scorch, frost, wet, magma, acid, holy, corruption, electric.
    pub fn from_name(name: &str) -> Option<ImpactKind> {
        Some(match name {
            "scorch" => ImpactKind::Scorch,
            "frost" => ImpactKind::Frost,
            "wet" => ImpactKind::Wet,
            "magma" => ImpactKind::Magma,
            "acid" => ImpactKind::Acid,
            "holy" => ImpactKind::Holy,
            "corruption" => ImpactKind::Corruption,
            "electric" => ImpactKind::Electric,
            _ => return None,
        })
    }

    fn number(self) -> f32 {
        self as u8 as f32
    }
}

/// One impact.
#[derive(Clone, Copy, Debug)]
pub struct Impact {
    pub kind: ImpactKind,
    pub pos: Vec3,
    pub radius: f32,
    pub amount: f32,
    /// Seconds it lasts.
    pub life: f32,
    pub age: f32,
    /// The glow types' colour (linear).
    pub color: LinearRgba,
}

impl Impact {
    /// Its strength now: amount × (1 - age / life)².
    pub fn strength(&self) -> f32 {
        if self.age >= self.life {
            return 0.0;
        }
        let fade = 1.0 - self.age / self.life;
        self.amount * fade * fade
    }

    pub fn alive(&self) -> bool {
        self.age < self.life
    }
}

impl Default for Impact {
    fn default() -> Self {
        Impact { kind: ImpactKind::Scorch, pos: Vec3::ZERO, radius: 1.0, amount: 0.0, life: 1.0, age: 1e9, color: DEFAULT_COLOR }
    }
}

/// The colour an impact gets when given none.
pub const DEFAULT_COLOR: LinearRgba = LinearRgba::rgb(1.0, 0.4, 0.1);

/// Every impact.
#[derive(Resource)]
pub struct Impacts {
    pub list: [Impact; MAX],
    shapes: Vec<ShapeId>,
    seeds: u32,
}

impl Default for Impacts {
    fn default() -> Self {
        Impacts { list: [Impact::default(); MAX], shapes: Vec::new(), seeds: 0 }
    }
}

impl Impacts {
    /// Leaves an impact (the original's `impacts.add(type, pos, radius, amount = 1, life = 6,
    /// color)`); returns its slot. When full, the one furthest through its life goes.
    pub fn add(&mut self, kind: ImpactKind, pos: Vec3, radius: f32, amount: f32, life: f32, color: Option<LinearRgba>) -> usize {
        let mut best = 0;
        for (i, x) in self.list.iter().enumerate() {
            let b = &self.list[best];
            if x.age / x.life > b.age / b.life {
                best = i;
            }
        }
        self.list[best] = Impact { kind, pos, radius, amount, life: life.max(1e-3), age: 0.0, color: color.unwrap_or(DEFAULT_COLOR) };
        self.seeds = self.seeds.wrapping_add(1);
        best
    }

    /// The same by the original's name for the type (`"scorch"`, `"frost"`, ...); unknown names
    /// leave nothing.
    pub fn add_named(&mut self, kind: &str, pos: Vec3, radius: f32, amount: f32, life: f32, color: Option<LinearRgba>) -> Option<usize> {
        ImpactKind::from_name(kind).map(|k| self.add(k, pos, radius, amount, life, color))
    }

    pub fn live(&self) -> usize {
        self.list.iter().filter(|x| x.alive()).count()
    }

    pub fn step(&mut self, dt: f32) {
        for x in &mut self.list {
            x.age += dt;
        }
    }

    pub fn clear(&mut self) {
        for x in &mut self.list {
            x.age = 1e9;
        }
    }
}

fn sphere() -> Mesh {
    Sphere::new(1.0).mesh().ico(3).unwrap()
}

/// Ages the impacts and places their decal spheres.
pub(super) fn update_impacts(mut commands: Commands, time: Res<Time>, mut impacts: ResMut<Impacts>, mut shapes: ResMut<FxShapes>, cameras: Query<Entity, (With<Camera3d>, Without<DepthPrepass>)>) {
    let impacts = &mut *impacts;
    impacts.step(time.delta_secs());
    let live = impacts.live();
    if live > 0 {
        // The decals find surfaces through the depth prepass.
        for camera in &cameras {
            commands.entity(camera).insert(DepthPrepass);
        }
    }
    if impacts.shapes.is_empty() {
        if live == 0 {
            return;
        }
        for i in 0..MAX {
            let mut desc = ShapeDesc::new(format!("Impact {i}"), sphere(), SHADER, FxBlend::Premultiplied);
            desc.double_sided = false;
            impacts.shapes.push(shapes.add(desc));
        }
    }
    for (i, (x, &id)) in impacts.list.iter().zip(&impacts.shapes).enumerate() {
        let shape = shapes.get_mut(id);
        let w = x.strength();
        shape.visible = w > 1e-3;
        if !shape.visible {
            continue;
        }
        shape.transform = Transform::from_translation(x.pos).with_scale(Vec3::splat(x.radius));
        shape.params[0] = x.pos.extend(x.radius);
        shape.params[1] = Vec4::new(x.kind.number(), x.age, w, i as f32 * 7.31 + (x.pos.x * 3.7 + x.pos.z * 1.3).fract());
        shape.params[2] = Vec4::new(x.color.red, x.color.green, x.color.blue, 0.0);
    }
}

pub(super) fn plugin(app: &mut App) {
    embedded_asset!(app, "impact.wesl");
    app.init_resource::<Impacts>().add_systems(Update, update_impacts.in_set(super::VfxSystems::Draw).before(super::shapes::draw_shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impacts_fade_and_the_furthest_through_its_life_is_replaced() {
        let mut m = Impacts::default();
        let a = m.add(ImpactKind::Scorch, Vec3::ZERO, 1.0, 1.0, 2.0, None);
        assert_eq!(m.list[a].strength(), 1.0);
        m.step(1.0);
        assert!((m.list[a].strength() - 0.25).abs() < 1e-6);
        for _ in 1..MAX {
            m.add(ImpactKind::Frost, Vec3::X, 1.0, 1.0, 10.0, None);
        }
        assert_eq!(m.live(), MAX);
        let b = m.add_named("electric", Vec3::Y, 1.0, 1.0, 10.0, None).unwrap();
        assert_eq!(b, a, "the scorch, half through its life, goes first");
        assert_eq!(m.list[b].kind, ImpactKind::Electric);
        assert!(m.add_named("nonsense", Vec3::Y, 1.0, 1.0, 1.0, None).is_none());
        m.step(20.0);
        assert_eq!(m.live(), 0);
    }
}
