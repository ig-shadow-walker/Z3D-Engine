//! The self-checking methods: the clock (pause and exact steps), pressing keys, seeding the
//! random numbers, and checking scene files. Run directly on a headless app.
//! Needs the `agent` feature: `cargo test -p z3d_engine --features agent --test self_check`.

#![cfg(feature = "agent")]

use std::time::Duration;

use bevy::input::InputPlugin;
use bevy::prelude::*;
use serde_json::{Value, json};
use z3d_engine::Random;
use z3d_engine::agent::{ClockPlugin, methods};

fn call<M>(app: &mut App, method: impl IntoSystem<In<Option<Value>>, bevy::remote::BrpResult, M> + 'static, params: Value) -> Result<Value, String> {
    app.world_mut().run_system_cached_with(method, Some(params)).unwrap().map_err(|e| e.message)
}

/// How many times the game saw Space go down.
#[derive(Resource, Default)]
struct Jumps(u32);

fn count_jumps(keys: Res<ButtonInput<KeyCode>>, mut jumps: ResMut<Jumps>) {
    if keys.just_pressed(KeyCode::Space) {
        jumps.0 += 1;
    }
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, InputPlugin, ClockPlugin)).init_resource::<Jumps>().add_systems(Update, count_jumps);
    app.update();
    app
}

fn game_time(app: &App) -> Duration {
    app.world().resource::<Time<Virtual>>().elapsed()
}

#[test]
fn paused_time_moves_only_in_exact_steps() {
    let mut app = app();
    call(&mut app, methods::clock, json!({ "action": "pause" })).unwrap();
    app.update();
    let paused_at = game_time(&app);
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(game_time(&app), paused_at, "time moved while paused");

    let status = call(&mut app, methods::clock, json!({ "action": "step", "steps": 3 })).unwrap();
    assert_eq!(status["steps_left"], 3);
    for _ in 0..10 {
        app.update();
    }
    // Exactly three steps of 1/60 s, however long the frames took.
    assert_eq!(game_time(&app) - paused_at, Duration::from_nanos(1_000_000_000 / 60) * 3);
    let status = call(&mut app, methods::clock, json!({})).unwrap();
    assert_eq!((status["stepped"].as_u64(), status["paused"].as_bool()), (Some(3), Some(true)));

    call(&mut app, methods::clock, json!({ "action": "resume" })).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    app.update();
    app.update();
    assert!(game_time(&app) > paused_at + Duration::from_nanos(1_000_000_000 / 60) * 3, "time didn't run again after resume");
    assert!(call(&mut app, methods::clock, json!({ "action": "rewind" })).is_err());
}

#[test]
fn a_held_key_is_one_press_then_released() {
    let mut app = app();
    call(&mut app, methods::clock, json!({ "action": "pause" })).unwrap();
    let pressed = call(&mut app, methods::input, json!({ "input": "space", "hold": 4 })).unwrap();
    assert_eq!(pressed["input"], "Space");
    call(&mut app, methods::clock, json!({ "action": "step", "steps": 2 })).unwrap();
    for _ in 0..3 {
        app.update();
    }
    assert!(app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::Space), "Space should still be held");
    call(&mut app, methods::clock, json!({ "action": "step", "steps": 4 })).unwrap();
    for _ in 0..6 {
        app.update();
    }
    assert!(!app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::Space), "Space should be released after 4 steps");
    assert_eq!(app.world().resource::<Jumps>().0, 1);

    // A press with a long hold, released by hand.
    call(&mut app, methods::input, json!({ "input": "mouse:left", "hold": 1000 })).unwrap();
    app.update();
    assert!(app.world().resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left));
    call(&mut app, methods::input, json!({ "input": "mouse:left", "action": "release" })).unwrap();
    app.update();
    assert!(!app.world().resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left));

    let unknown = call(&mut app, methods::input, json!({ "input": "Spce" })).unwrap_err();
    assert!(unknown.contains("isn't a key"), "{unknown}");
}

#[test]
fn seeding_restarts_the_random_numbers() {
    let mut app = app();
    app.insert_resource(Random::new(1));
    call(&mut app, methods::seed, json!({ "seed": 42 })).unwrap();
    let first: Vec<u64> = (0..3).map(|_| app.world_mut().resource_mut::<Random>().next_u64()).collect();
    call(&mut app, methods::seed, json!({ "seed": 42 })).unwrap();
    let again: Vec<u64> = (0..3).map(|_| app.world_mut().resource_mut::<Random>().next_u64()).collect();
    assert_eq!(first, again);
    let mut expected = Random::new(42);
    assert_eq!(first[0], expected.next_u64());
    assert!(call(&mut app, methods::seed, json!({})).is_err());
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Health {
    current: f32,
}

#[test]
fn checking_finds_each_files_problems_and_named_assets() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::scene::ScenePlugin, z3d_engine::scene::SceneFilesPlugin));
    app.register_type::<Health>();
    let files = json!([
        { "path": "prefabs/goblin.bsn", "source": "Health { current: 10.0 }\n" },
        { "path": "main.bsn", "source": "#Level\nChildren [\n    #Goblin\n    :\"prefabs/goblin.bsn\"\n    --\n    #Model\n    WorldAssetRoot(\"models/ship.glb#Scene0\")\n]\n" },
        { "path": "broken.bsn", "source": "#Broken\nChildren [\n    :\"prefabs/orc.bsn\"\n    --\n    Helth { current: 1.0 }\n    --\n    Health { curent: 2.0 }\n    Team\n]\n" },
        { "path": "syntax.bsn", "source": "Health { current: 1.0\n" },
    ]);
    let result = call(&mut app, methods::check, json!({ "files": files })).unwrap();
    let errors = |path: &str| -> Vec<String> {
        let file = result["files"].as_array().unwrap().iter().find(|f| f["path"] == path).unwrap();
        file["errors"].as_array().unwrap().iter().map(|e| format!("{}:{} {}", e["line"], e["column"], e["message"].as_str().unwrap())).collect()
    };
    assert!(errors("prefabs/goblin.bsn").is_empty());
    assert!(errors("main.bsn").is_empty(), "{:?}", errors("main.bsn"));
    // One problem doesn't stop the rest of the file being checked.
    let broken = errors("broken.bsn");
    assert_eq!(broken.len(), 4, "{broken:?}");
    assert_eq!(broken[0], "3:5 there's no scene file `prefabs/orc.bsn` in assets/");
    assert_eq!(broken[1], "5:5 there's no component or type called `Helth`");
    assert!(broken[2].starts_with("7:14 "), "{broken:?}");
    assert!(broken[3].starts_with("8:5 "), "{broken:?}");
    assert_eq!(errors("syntax.bsn").len(), 1);
    // The asset named, with where.
    assert_eq!(result["assets"], json!([{ "path": "models/ship.glb#Scene0", "file": "main.bsn", "line": 7, "column": 20 }]));
    // Nothing was spawned or loaded.
    assert_eq!(app.world_mut().query::<&Health>().iter(app.world()).count(), 0);
}
