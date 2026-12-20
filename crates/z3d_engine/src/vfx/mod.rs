//! Effect systems for big visual effects (spells, explosions, weather), shared by every game
//! and pack that turns them on (the engine's `vfx` feature; a pack that needs them turns it on
//! for the games that take it):
//!
//! - [`pool`]: one particle pool, with behaviour in particle kinds, steered from code;
//! - [`lights`]: lights effects borrow for a moment, points or lines;
//! - [`flash`]: the camera's exposure flash and gloom, and a field-of-view punch;
//! - [`shapes`]: meshes drawn with an effect's own shader (beams, rings, sigils, refraction);
//! - [`noise`]: hashes and noise the same on every computer.
//!
//! Effects write in [`VfxSystems::Effects`]; the pool moves and everything is drawn after it.

pub mod bake;
pub mod debris;
pub mod flash;
pub mod lights;
pub mod noise;
pub mod pool;
mod render;
pub mod shapes;
pub mod shocks;
pub mod trails;
pub mod ground;
pub mod impacts;
pub mod sigils;
pub mod spikes;
pub mod volumes;
pub mod lens;
pub mod fluid;
pub mod water;
pub mod metaballs;
pub mod swarm;

use bevy::asset::embedded_asset;
use bevy::prelude::*;

pub use flash::{FovPunch, ScreenFlash};

/// How bright effects are against the scene. Effects follow the camera's exposure like lit
/// surfaces do (so flashes and exposure changes reach them); these scale them on top.
#[derive(Resource, Reflect, Debug, Clone)]
#[reflect(Resource)]
pub struct VfxSettings {
    /// Glowing effects (sparks, bolts, glowing air): 1 is as authored.
    pub brightness: f32,
    /// Effect lights on the scene: 1 is as authored.
    pub light: f32,
}

impl Default for VfxSettings {
    fn default() -> Self {
        VfxSettings { brightness: 1.0, light: 1.0 }
    }
}

impl VfxSettings {
    /// Nits per unit of an effect's brightness (the camera's exposure applies on top, in the
    /// shader). Calibrated against Ultra Elements, whose spells these units come from: there a
    /// sunlit floor shows at about 0.9 and the auto exposure sits near 0.6; here the same floor
    /// at Bevy's default exposure shows at about 0.55.
    pub const NITS_PER_UNIT: f32 = 370.0;
}
pub use lights::{EffectLight, EffectLights};
pub use pool::{Emitter, Force, Kind, ParticlePool, Shape, Style};
pub use shapes::{FxBlend, FxShape, FxShapes, FxTextures, ShapeDesc, ShapeId};
pub use ground::GroundField;
pub use impacts::Impacts;
pub use lens::Lens;
pub use shocks::Shockwaves;
pub use sigils::Sigils;
pub use spikes::Spikes;
pub use trails::Trails;
pub use volumes::Volumes;
pub use metaballs::{MetaballPreset, Metaballs};
pub use fluid::{FluidAcquire, FluidDomain, FluidId, FluidSource, FluidVolumes};
pub use water::{FluidHandle, ParticleFluid, WaterAcquire, WaterDomain};

/// When effects run in a frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum VfxSystems {
    /// Effects steer emitters, lights and flashes here.
    Effects,
    /// The pool moves on.
    Simulate,
    /// Particles, lights and the camera's response are drawn.
    Draw,
}

pub struct VfxPlugin;

impl Plugin for VfxPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "pool.wesl");
        embedded_asset!(app, "shape_fallback.wesl");
        bevy::shader::load_shader_library!(app, "fx.wesl");
        bevy::shader::load_shader_library!(app, "lit.wesl");
        app.add_plugins((MaterialPlugin::<render::PoolMaterial>::default(), MaterialPlugin::<shapes::ShapeMaterial>::default()))
            .init_resource::<FxShapes>()
            .init_resource::<FxTextures>()
            .init_resource::<ParticlePool>()
            .init_resource::<EffectLights>()
            .init_resource::<ScreenFlash>()
            .init_resource::<FovPunch>()
            .init_resource::<VfxSettings>()
            .register_type::<VfxSettings>()
            .init_resource::<render::PoolScratch>()
            .register_type::<ScreenFlash>()
            .register_type::<FovPunch>()
            .configure_sets(Update, (VfxSystems::Effects, VfxSystems::Simulate, VfxSystems::Draw).chain())
            .add_systems(Startup, (render::spawn_drawing, lights::spawn_lights, bake::start))
            .add_systems(Update, bake::finish.before(VfxSystems::Draw))
            .init_resource::<debris::DebrisDrawing>()
            .add_systems(Startup, debris::setup)
            .add_systems(Update, debris::draw.in_set(VfxSystems::Draw))
            .add_plugins((shocks::plugin, trails::plugin, ground::plugin, impacts::plugin, sigils::plugin, spikes::plugin, volumes::plugin, lens::plugin, fluid::plugin, metaballs::plugin, water::plugin))
            .add_systems(Update, simulate.in_set(VfxSystems::Simulate))
            .add_systems(Update, (render::update_drawing, shapes::draw_shapes, shapes::ensure_transmission, lights::update_lights, flash::apply_shade.before(flash::apply_flash), flash::apply_flash).in_set(VfxSystems::Draw));
    }
}

/// Moves the pool on by the game's time (so pausing, stepping and hitstop hold it too).
fn simulate(time: Res<Time>, mut pool: ResMut<ParticlePool>) {
    pool.step(time.delta_secs());
}
