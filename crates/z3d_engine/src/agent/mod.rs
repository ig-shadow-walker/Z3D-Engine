//! The agent layer: how `z3d` and agents see into a running game and change it.
//!
//! When `z3d` starts a game for development, it passes a port in `Z3D_AGENT_PORT`, and the
//! game answers requests there (on 127.0.0.1 only): Bevy's remote protocol (`world.query`,
//! `registry.schema`, ...) plus z3d's own methods, named `z3d.*`. With `Z3D_HEADLESS` set the
//! game runs without a window, for agents and tests. None of this is in exported games: it
//! needs the engine's `agent` feature, which `z3d run` turns on.

use std::time::Duration;

use bevy::app::{PluginGroupBuilder, ScheduleRunnerPlugin};
use bevy::prelude::*;
use bevy::remote::http::RemoteHttpPlugin;
use bevy::remote::{BrpResult, RemotePlugin};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use serde_json::{Value, json};

mod anim;
mod audio;
mod fx;
mod light;
#[cfg(feature = "navigation")]
mod nav;
#[cfg(feature = "terrain")]
mod terrain;
#[cfg(feature = "cloth")]
mod cloth;
mod clock;
mod describe;
mod edit;
mod input;
mod physics;
mod profile;
mod render;
mod saves;
mod query;
mod shot;
mod text;
pub use describe::{address_of, find_entity, to_bsn};
/// The `z3d.*` methods as systems, for running them directly (as tests and benchmarks do).
pub mod methods {
    pub use super::anim::{anim, anim_set};
    pub use super::audio::{audio, audio_set};
    pub use super::fx::{fx, fx_check, fx_set};
    pub use super::text::text;
    pub use super::clock::{clock, input};
    pub use super::input::{actions, actions_set};
    pub use super::describe::{describe, snapshot, types};
    pub use super::edit::{check, field_types, reload, scene_status, seed, set_live};
    pub use super::physics::{
        cast as physics_cast, events as physics_events, gravity as physics_gravity, info as physics, outlines as physics_outlines,
        overlaps as physics_overlaps, push as physics_push, ray as physics_ray, touching as physics_touching,
    };
    pub use super::query::query;
    pub use super::render::{render, render_set};
}
/// z3d's control of the game's clock and inputs (`z3d pause`, `step`, `press`), for tests.
pub use clock::ClockPlugin;
/// What the `z3d.physics_*` methods need besides physics itself, for tests.
pub use physics::PhysicsAgentPlugin;
/// `z3d.query`, for running queries directly.
pub use query::query as query_system;

/// The port to answer on, set by `z3d`.
pub const PORT_VAR: &str = "Z3D_AGENT_PORT";
/// Set by `z3d` to run without a window.
pub const HEADLESS_VAR: &str = "Z3D_HEADLESS";

/// Set by `z3d` for a game it started in the background: quit after this many seconds
/// without a request.
pub const IDLE_EXIT_VAR: &str = "Z3D_IDLE_EXIT";

/// When `z3d` last asked the game something.
#[derive(Resource)]
struct LastRequest(std::time::Instant);

/// Answers `z3d`'s requests, when `z3d` started the game and gave it a port.
pub struct AgentPlugin;

impl Plugin for AgentPlugin {
    fn build(&self, app: &mut App) {
        let Some(port) = std::env::var(PORT_VAR).ok().and_then(|p| p.parse::<u16>().ok()) else {
            return;
        };
        // A game z3d runs keeps its full speed while its window isn't focused (Bevy's default
        // for games holds it to 60 updates a second), so z3d's and an agent's measurements
        // are the game's own: they work from the terminal, not from the game's window.
        app.insert_resource(bevy::winit::WinitSettings {
            focused_mode: bevy::winit::UpdateMode::Continuous,
            unfocused_mode: bevy::winit::UpdateMode::Continuous,
        });
        app.insert_resource(LastRequest(std::time::Instant::now())).add_plugins((shot::ShotPlugin, clock::ClockPlugin, profile::ProfilePlugin, physics::PhysicsAgentPlugin));
        if let Some(seconds) = std::env::var(IDLE_EXIT_VAR).ok().and_then(|s| s.parse::<u64>().ok()) {
            app.add_systems(Last, move |last: Res<LastRequest>, mut exit: MessageWriter<AppExit>| {
                if last.0.elapsed() > Duration::from_secs(seconds) {
                    info!("No requests for {seconds} seconds; stopping the background game.");
                    exit.write(AppExit::Success);
                }
            });
        }
        app.add_plugins((
            RemotePlugin::default()
                .with_method_main("z3d.hello", hello)
                .with_method_main("z3d.quit", quit)
                .with_method_main("z3d.describe", describe::describe)
                .with_method_main("z3d.snapshot", describe::snapshot)
                .with_method_main("z3d.types", describe::types)
                .with_method_main("z3d.query", query::query)
                .with_method_main("z3d.scene_status", edit::scene_status)
                .with_method_main("z3d.field_types", edit::field_types)
                .with_method_main("z3d.set_live", edit::set_live)
                .with_method_main("z3d.reload", edit::reload)
                .with_method_main("z3d.open_scene", edit::open_scene)
                .with_method_main("z3d.shot", shot::shot)
                .with_method_main("z3d.shot_status", shot::shot_status)
                .with_method_main("z3d.clock", clock::clock)
                .with_method_main("z3d.seed", edit::seed)
                .with_method_main("z3d.profile", profile::profile)
                .with_method_main("z3d.check", edit::check)
                .with_method_main("z3d.input", clock::input)
                .with_method_main("z3d.click", clock::click)
                .with_method_main("z3d.physics", physics::info)
                .with_method_main("z3d.physics_ray", physics::ray)
                .with_method_main("z3d.physics_cast", physics::cast)
                .with_method_main("z3d.physics_overlaps", physics::overlaps)
                .with_method_main("z3d.physics_touching", physics::touching)
                .with_method_main("z3d.physics_push", physics::push)
                .with_method_main("z3d.physics_gravity", physics::gravity)
                .with_method_main("z3d.physics_events", physics::events)
                .with_method_main("z3d.physics_outlines", physics::outlines)
                .with_method_main("z3d.render", render::render)
                .with_method_main("z3d.render_set", render::render_set)
                .with_method_main("z3d.actions", input::actions)
                .with_method_main("z3d.actions_set", input::actions_set)
                .with_method_main("z3d.audio", audio::audio)
                .with_method_main("z3d.audio_set", audio::audio_set)
                .with_method_main("z3d.saves", saves::list)
                .with_method_main("z3d.save", saves::save)
                .with_method_main("z3d.load", saves::load)
                .with_method_main("z3d.saves_show", saves::show)
                .with_method_main("z3d.saves_delete", saves::delete)
                .with_method_main("z3d.text", text::text)
                .with_method_main("z3d.anim", anim::anim)
                .with_method_main("z3d.anim_set", anim::anim_set)
                .with_method_main("z3d.anim_check", anim::anim_check)
                .with_method_main("z3d.fx", fx::fx)
                .with_method_main("z3d.fx_set", fx::fx_set)
                .with_method_main("z3d.fx_check", fx::fx_check)
                .with_method_main("z3d.light", light::light)
                .with_method_main("z3d.light_set", light::light_set)
                .with_method_main("z3d.nav", nav_methods::nav)
                .with_method_main("z3d.nav_set", nav_methods::nav_set)
                .with_method_main("z3d.terrain", terrain_methods::terrain)
                .with_method_main("z3d.terrain_set", terrain_methods::terrain_set)
                .with_method_main("z3d.cloth", cloth_methods::cloth)
                .with_method_main("z3d.cloth_set", cloth_methods::cloth_set)
                .with_method_main("z3d.cloth_check", cloth_methods::cloth_check),
            // Bevy's render world answers on the next port.
            RemoteHttpPlugin::default().with_port(port).with_render_port(port.wrapping_add(1)),
        ));
    }
}

/// Whether the game was asked to run without a window.
pub fn headless() -> bool {
    std::env::var_os(HEADLESS_VAR).is_some()
}

/// The plugins changed to run without a window: no window or window system, and frames
/// run on a timer instead of the display's: 60 a second, or back to back while z3d has steps
/// of the clock waiting (see `clock::pace_headless`), so playtests aren't held to real time.
pub fn make_headless(plugins: PluginGroupBuilder) -> PluginGroupBuilder {
    plugins
        .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
        .disable::<WinitPlugin>()
        .add(ScheduleRunnerPlugin::run_loop(Duration::ZERO))
}

/// `z3d.hello`: which engine this is and whether it has a window, so `z3d` knows it's
/// talking to the game it started.
fn hello(In(_): In<Option<Value>>, mut last: ResMut<LastRequest>) -> BrpResult {
    last.0 = std::time::Instant::now();
    Ok(json!({
        "engine": env!("CARGO_PKG_VERSION"),
        "pid": std::process::id(),
        // The folder the game runs in (its project's): z3d checks it's talking to the
        // right game, not another one that took the same port.
        "dir": std::env::current_dir().ok().and_then(|d| d.canonicalize().ok()),
        "headless": headless(),
    }))
}

/// `z3d.quit`: ends the game, as closing its window would.
fn quit(In(_): In<Option<Value>>, mut exit: MessageWriter<AppExit>) -> BrpResult {
    exit.write(AppExit::Success);
    Ok(json!({ "quitting": true }))
}

/// `z3d.nav` and `z3d.nav_set`: the game's navigation, or a plain answer that it has none.
mod nav_methods {
    #[cfg(not(feature = "navigation"))]
    use bevy::prelude::*;
    #[cfg(not(feature = "navigation"))]
    use bevy::remote::{BrpError, BrpResult};
    #[cfg(not(feature = "navigation"))]
    use serde_json::Value;

    #[cfg(feature = "navigation")]
    pub use super::nav::{nav, nav_set};

    #[cfg(not(feature = "navigation"))]
    pub fn nav(In(_): In<Option<Value>>, _: &mut World) -> BrpResult {
        Err(BrpError::internal("the game has no navigation (add a [navigation] table to z3d.toml)"))
    }

    #[cfg(not(feature = "navigation"))]
    pub fn nav_set(In(_): In<Option<Value>>, _: &mut World) -> BrpResult {
        Err(BrpError::internal("the game has no navigation (add a [navigation] table to z3d.toml)"))
    }
}

/// `z3d.cloth`, `z3d.cloth_set` and `z3d.cloth_check`: the game's cloth, or a plain answer
/// that it has none.
mod cloth_methods {
    #[cfg(not(feature = "cloth"))]
    use bevy::prelude::*;
    #[cfg(not(feature = "cloth"))]
    use bevy::remote::{BrpError, BrpResult};
    #[cfg(not(feature = "cloth"))]
    use serde_json::{Value, json};

    #[cfg(feature = "cloth")]
    pub use super::cloth::{cloth, cloth_check, cloth_set};

    #[cfg(not(feature = "cloth"))]
    const NONE: &str = "the game has no cloth (add a [cloth] table to z3d.toml; `z3d cloth new <name>` does)";

    #[cfg(not(feature = "cloth"))]
    pub fn cloth(In(_): In<Option<Value>>, _: &mut World) -> BrpResult {
        Err(BrpError::internal(NONE))
    }

    #[cfg(not(feature = "cloth"))]
    pub fn cloth_set(In(_): In<Option<Value>>, _: &mut World) -> BrpResult {
        Err(BrpError::internal(NONE))
    }

    /// Cloth files in a game without cloth: each is a problem to say.
    #[cfg(not(feature = "cloth"))]
    pub fn cloth_check(In(params): In<Option<Value>>, _: &mut World) -> BrpResult {
        let files = params.as_ref().and_then(|p| p["files"].as_array()).cloned().unwrap_or_default();
        Ok(json!({ "files": files.iter().map(|f| json!({ "path": f["path"], "error": NONE, "files": [] })).collect::<Vec<_>>() }))
    }
}

/// `z3d.terrain` and `z3d.terrain_set`: the game's terrain, or a plain answer that it has none.
mod terrain_methods {
    #[cfg(not(feature = "terrain"))]
    use bevy::prelude::*;
    #[cfg(not(feature = "terrain"))]
    use bevy::remote::{BrpError, BrpResult};
    #[cfg(not(feature = "terrain"))]
    use serde_json::Value;

    #[cfg(feature = "terrain")]
    pub use super::terrain::{terrain, terrain_set};

    #[cfg(not(feature = "terrain"))]
    pub fn terrain(In(_): In<Option<Value>>, _: &mut World) -> BrpResult {
        Err(BrpError::internal("the game has no terrain (add a [terrain] table to z3d.toml; `z3d terrain new <name>` does)"))
    }

    #[cfg(not(feature = "terrain"))]
    pub fn terrain_set(In(_): In<Option<Value>>, _: &mut World) -> BrpResult {
        Err(BrpError::internal("the game has no terrain (add a [terrain] table to z3d.toml; `z3d terrain new <name>` does)"))
    }
}
