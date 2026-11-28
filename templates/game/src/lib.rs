//! A new Z3D game: {{summary}}.
//!
//! What's in the world is described in scene files (`assets/scenes/main.bsn`); this code
//! adds behaviour. Components used in scene files derive `Reflect` and say
//! `#[reflect(Component, Default)]`. On computers `src/main.rs` starts the game; phones
//! start it through `#[z3d_engine::main]`.

mod packs;

use z3d_engine::prelude::*;

/// Starts the game, with the settings in z3d.toml (which spawn the start scene).
#[z3d_engine::main]
pub fn main() -> AppExit {
    App::new()
        .add_plugins(Z3dPlugins::new(include_str!("../z3d.toml")).version(env!("CARGO_PKG_VERSION")))
        // The game's packs (z3d.toml's [packs]; z3d writes src/packs.rs).
        .add_plugins(packs::Packs)
        .add_systems(Update, spin)
        .run()
}

/// Turns an entity {{spin_doc}}.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Spin {
    /// Radians per second.
    speed: f32,
}

fn spin(time: Res<Time>, mut spinning: Query<(&mut Transform, &Spin)>) {
    for (mut transform, spin) in &mut spinning {
        transform.rotate_{{spin_axis}}(time.delta_secs() * spin.speed);
    }
}
