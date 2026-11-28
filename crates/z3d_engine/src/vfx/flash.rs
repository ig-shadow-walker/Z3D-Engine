//! The camera's response to big moments: the exposure flashing bright (a lightning stroke, an
//! explosion) or dimming (a storm gathering), and a quick field-of-view punch. Both settle back by
//! themselves; players who ask for less motion get gentler ones (`ScreenFlash::strength`).

use bevy::camera::Exposure;
use bevy::prelude::*;

/// The exposure's flash and gloom, as a brightness factor on the game's camera.
#[derive(Resource, Reflect, Debug, Clone)]
#[reflect(Resource)]
pub struct ScreenFlash {
    /// A flash that decays by itself (`add`): 1 doubles the brightness for a moment.
    pub kick: f32,
    /// Set each frame by whatever holds it; back to 0 after the frame. Negative amounts (a
    /// storm's gloom) only cancel flashes: the frame never goes darker than it is.
    pub level: f32,
    /// How fast the kick settles, per second.
    pub decay: f32,
    /// Players' "less motion and flashing" setting: 0 to 1.
    pub strength: f32,
    /// A storm's shadow over the scene, 0 to 1: set each frame by whatever holds it (the
    /// largest wins); back to 0 after the frame. Under it the sun goes out and the ambient
    /// light turns grey and dim (both restored exactly once it lifts), and the exposure comes up
    /// part of the way, as an eye (or the original's auto exposure) adapts.
    pub shade: f32,
    /// The sun's colour times its strength and the ambient light as they are without any shade
    /// (in the units effect shaders get them), for effects lit by the open sky.
    pub open_sun: Vec4,
    pub open_ambient: Vec4,
}

impl Default for ScreenFlash {
    fn default() -> Self {
        ScreenFlash { kick: 0.0, level: 0.0, decay: 7.0, strength: 1.0, shade: 0.0, open_sun: Vec4::new(0.8, 0.8, 0.8, 1.0), open_ambient: Vec4::new(0.25, 0.27, 0.32, 1.0) }
    }
}

/// A sun under a storm's shade: its own illuminance, and what the shade last set.
#[derive(Component, Clone, Copy)]
pub struct Shaded {
    base: f32,
    last: f32,
}

/// The ambient light under a storm's shade: its own, and what the shade last set.
#[derive(Default)]
pub struct ShadedAmbient {
    base: Option<(Color, f32)>,
    last: (Color, f32),
}

/// Dims the suns and the ambient light by `flash.shade`, restoring them exactly once it lifts
/// (a game that changes them meanwhile keeps its change), and notes the unshaded light.
pub fn apply_shade(
    mut commands: Commands,
    mut flash: ResMut<ScreenFlash>,
    mut suns: Query<(Entity, &mut DirectionalLight, Option<&mut Shaded>)>,
    ambient: Option<ResMut<GlobalAmbientLight>>,
    mut held: Local<ShadedAmbient>,
) {
    let dm = flash.shade.clamp(0.0, 1.0);
    let on = dm > 0.003;
    let mut open_sun = None;
    for (entity, mut light, shaded) in &mut suns {
        let base = match shaded.as_deref() {
            Some(s) if light.illuminance == s.last => s.base,
            _ => light.illuminance,
        };
        if open_sun.is_none() {
            let c = light.color.to_linear();
            open_sun = Some(Vec4::new(c.red, c.green, c.blue, 1.0) * (base / 10_000.0).clamp(0.05, 4.0));
        }
        if on {
            let set = base * (1.0 - 0.985 * dm);
            light.illuminance = set;
            match shaded {
                Some(mut s) => *s = Shaded { base, last: set },
                None => {
                    commands.entity(entity).insert(Shaded { base, last: set });
                }
            }
        } else if shaded.is_some() {
            light.illuminance = base;
            commands.entity(entity).remove::<Shaded>();
        }
    }
    if let Some(sun) = open_sun {
        flash.open_sun = sun;
    }
    if let Some(mut a) = ambient {
        let base = match held.base {
            Some(b) if a.color == held.last.0 && a.brightness == held.last.1 => b,
            _ => (a.color, a.brightness),
        };
        let c = base.0.to_linear();
        let k = (base.1 / 500.0).clamp(0.05, 2.0);
        flash.open_ambient = Vec4::new(c.red * k, c.green * k, c.blue * k, 1.0);
        if on {
            // No direct sun under the deck, and what sky gets through is cold and grey.
            let lum = 0.3 * c.red + 0.6 * c.green + 0.1 * c.blue;
            let grey = LinearRgba::rgb(lum * 0.86, lum * 0.95, lum * 1.12);
            let tint = LinearRgba::rgb(grey.red + (c.red - grey.red) * (1.0 - dm), grey.green + (c.green - grey.green) * (1.0 - dm), grey.blue + (c.blue - grey.blue) * (1.0 - dm));
            a.color = Color::LinearRgba(tint);
            a.brightness = base.1 * (1.0 - 0.62 * dm);
            held.base = Some(base);
            held.last = (a.color, a.brightness);
        } else if held.base.is_some() {
            a.color = base.0;
            a.brightness = base.1;
            held.base = None;
        }
    }
}

impl ScreenFlash {
    /// A flash: `amount` 1 doubles the brightness for an instant, settling in about a third of a second.
    pub fn add(&mut self, amount: f32) {
        self.kick += amount;
    }

    /// The brightness factor this frame.
    pub fn factor(&self) -> f32 {
        1.0 + ((self.kick + self.level) * self.strength).clamp(0.0, 2.0)
    }
}

/// A field-of-view punch in degrees, settling by itself.
#[derive(Resource, Reflect, Debug, Clone, Default)]
#[reflect(Resource)]
pub struct FovPunch {
    pub degrees: f32,
    /// Seconds it takes to settle back.
    pub settle: f32,
}

impl FovPunch {
    pub fn add(&mut self, degrees: f32, settle: f32) {
        self.degrees += degrees;
        self.settle = settle.max(0.01);
    }
}

/// The exposure and field of view each camera had before effects changed them.
#[derive(Component, Clone, Copy)]
pub struct BaseView {
    ev100: f32,
    fov: Option<f32>,
}

pub fn apply_flash(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut flash: ResMut<ScreenFlash>,
    mut punch: ResMut<FovPunch>,
    mut cameras: Query<(Entity, Option<&mut Exposure>, &mut Projection, Option<&BaseView>), With<Camera3d>>,
) {
    let dt = time.delta_secs();
    for (entity, exposure, mut projection, base) in &mut cameras {
        let base = match base {
            Some(base) => *base,
            None => {
                let ev100 = exposure.as_ref().map_or(Exposure::default().ev100, |e| e.ev100);
                let fov = match projection.as_ref() {
                    Projection::Perspective(p) => Some(p.fov),
                    _ => None,
                };
                let base = BaseView { ev100, fov };
                commands.entity(entity).insert(base);
                base
            }
        };
        // Brighter by `factor`: fewer stops of exposure; a storm's shade lifts it part of the way.
        let ev100 = base.ev100 - flash.factor().log2() - (1.0 + 1.1 * flash.shade.clamp(0.0, 1.0)).log2();
        match exposure {
            Some(mut e) => e.ev100 = ev100,
            None => {
                commands.entity(entity).insert(Exposure { ev100 });
            }
        }
        if let (Some(fov), Projection::Perspective(p)) = (base.fov, projection.as_mut()) {
            p.fov = fov + (punch.degrees * flash.strength).to_radians();
        }
    }
    flash.kick *= (-dt * flash.decay).exp();
    flash.level = 0.0;
    flash.shade = 0.0;
    if punch.degrees != 0.0 {
        punch.degrees *= (-dt / punch.settle.max(0.01) * 3.0).exp();
        if punch.degrees.abs() < 0.01 {
            punch.degrees = 0.0;
        }
    }
}
