//! Effect lights: lights effects borrow for a moment (a bolt's channel lighting the floor, a
//! fireball's glow), from a small pool, so nothing is spawned while effects play.
//!
//! A light is a point, or a line between two points (a lightning channel, a beam), which is
//! drawn as three point lights along it.

use bevy::prelude::*;

/// How many lights effects can hold at once.
pub const MAX: usize = 12;
const PER_LIGHT: usize = 3;

/// One borrowed light. Change it every frame; [`EffectLights::release`] gives it back.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct EffectLight {
    pub pos: Vec3,
    /// A line light's other end (`None`: a point light).
    pub end: Option<Vec3>,
    pub color: LinearRgba,
    /// Brightness in the same units as the effect's own (about candela; z3d scales it).
    pub intensity: f32,
    /// How far it reaches, in metres.
    pub range: f32,
    pub shadows: bool,
}

impl Default for EffectLight {
    fn default() -> Self {
        EffectLight { pos: Vec3::ZERO, end: None, color: LinearRgba::WHITE, intensity: 0.0, range: 10.0, shadows: false }
    }
}

/// The pool of effect lights.
#[derive(Resource, Default)]
pub struct EffectLights {
    lights: Vec<Option<EffectLight>>,
    entities: Vec<Entity>,
}

/// Marks the point lights the pool draws with.
#[derive(Component)]
pub struct EffectLightPart {
    light: usize,
    part: usize,
}

impl EffectLights {
    /// Borrows a light (dark until set); `None` when all are in use.
    pub fn acquire(&mut self) -> Option<usize> {
        if self.lights.len() < MAX {
            self.lights.resize(MAX, None);
        }
        let i = self.lights.iter().position(Option::is_none)?;
        self.lights[i] = Some(EffectLight::default());
        Some(i)
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut EffectLight> {
        self.lights.get_mut(i).and_then(Option::as_mut)
    }

    pub fn release(&mut self, i: usize) {
        if let Some(l) = self.lights.get_mut(i) {
            *l = None;
        }
    }

    /// The lights in use.
    pub fn active(&self) -> impl Iterator<Item = &EffectLight> {
        self.lights.iter().flatten()
    }

    pub fn in_use(&self) -> usize {
        self.lights.iter().flatten().count()
    }
}

pub fn spawn_lights(mut commands: Commands, mut lights: ResMut<EffectLights>) {
    for light in 0..MAX {
        for part in 0..PER_LIGHT {
            let entity = commands
                .spawn((
                    Name::new(format!("Effect light {light}.{part}")),
                    PointLight { intensity: 0.0, range: 1.0, shadow_maps_enabled: false, ..default() },
                    Transform::IDENTITY,
                    Visibility::Hidden,
                    EffectLightPart { light, part },
                ))
                .id();
            lights.entities.push(entity);
        }
    }
}

/// Lumens per unit of an effect light's brightness. Its units are candela in a scene whose sun is
/// about 10 (Ultra Elements', whose spells these come from); that sun is about 6000 lux here, so
/// a unit is about 620 candela, and a point light of 1 candela gives 4π lumens.
pub(super) const LUMENS_PER_UNIT: f32 = 4.0 * std::f32::consts::PI * 620.0;

pub fn update_lights(lights: Res<EffectLights>, settings: Res<super::VfxSettings>, mut parts: Query<(&EffectLightPart, &mut PointLight, &mut Transform, &mut Visibility)>) {
    for (part, mut point, mut transform, mut visibility) in &mut parts {
        let light = lights.lights.get(part.light).copied().flatten().filter(|l| l.intensity > 0.0);
        let Some(light) = light else {
            if *visibility != Visibility::Hidden {
                *visibility = Visibility::Hidden;
                point.intensity = 0.0;
            }
            continue;
        };
        let (pos, share) = match light.end {
            Some(end) => (light.pos.lerp(end, (part.part as f32 + 0.5) / PER_LIGHT as f32), 1.0 / PER_LIGHT as f32),
            None if part.part == 0 => (light.pos, 1.0),
            None => {
                *visibility = Visibility::Hidden;
                continue;
            }
        };
        *visibility = Visibility::Visible;
        transform.translation = pos;
        point.color = Color::LinearRgba(light.color);
        point.intensity = light.intensity * share * LUMENS_PER_UNIT * settings.light;
        point.range = light.range;
        point.shadow_maps_enabled = light.shadows && part.part == PER_LIGHT / 2;
    }
}
