//! The agent layer's `z3d.*` methods, run directly on a headless app with scene files.
//! Needs the `agent` feature: `cargo test -p z3d_engine --features agent --test agent`.

#![cfg(feature = "agent")]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::scene::{ScenePatch, ScenePatchInstance};
use serde_json::{Value, json};
use z3d_engine::agent::methods;

#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
struct Health {
    current: f32,
    max: f32,
}

#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
enum Team {
    #[default]
    Red,
    Blue,
    Guard { post: u32 },
}

fn game(test: &str) -> (App, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("agent-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("prefabs")).unwrap();
    fs::write(dir.join("prefabs/goblin.bsn"), "Health { current: 10.0, max: 10.0 }\nTeam::Red\nTags([\"enemy\"])\n").unwrap();
    fs::write(
        dir.join("main.bsn"),
        "#Level\nChildren [\n    #Boss\n    :\"prefabs/goblin.bsn\"\n    Health { current: 50.0, max: 50.0 }\n    Tags([\"boss\"])\n    --\n    :\"prefabs/goblin.bsn\"\n    --\n    #Ally\n    Team::Blue\n    Health { current: 3.0 }\n]\n",
    )
    .unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        TransformPlugin,
        bevy::scene::ScenePlugin,
        z3d_engine::scene::SceneFilesPlugin,
    ));
    app.init_resource::<Assets<Mesh>>();
    let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("main.bsn");
    let root = app.world_mut().spawn(ScenePatchInstance(handle)).id();
    let start = Instant::now();
    while app.world().get::<Children>(root).is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "the scene didn't spawn");
        app.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    (app, dir)
}

fn call<M>(app: &mut App, method: impl IntoSystem<In<Option<Value>>, bevy::remote::BrpResult, M> + 'static, params: Value) -> Result<Value, String> {
    app.world_mut().run_system_cached_with(method, Some(params)).unwrap().map_err(|e| e.message)
}

fn addresses(result: &Value) -> Vec<String> {
    result["entities"].as_array().unwrap().iter().map(|e| e["address"].as_str().unwrap().to_string()).collect()
}

#[test]
fn describes_entities_with_their_source() {
    let (mut app, _) = game("describe");
    let boss = call(&mut app, methods::describe, json!({ "address": "Boss" })).unwrap();
    assert_eq!(boss["address"], "main.bsn#Boss");
    assert_eq!(boss["written_in"], json!({ "file": "assets/main.bsn", "path": "Boss", "line": 3 }));
    assert_eq!(boss["prefab"], "prefabs/goblin.bsn");
    assert_eq!(boss["tags"], json!(["enemy", "boss"]));
    assert_eq!(boss["parent"], "main.bsn");
    let components: Vec<&str> = boss["components"].as_array().unwrap().iter().map(|c| c["bsn"].as_str().unwrap()).collect();
    assert!(components.contains(&"Health { current: 50.0, max: 50.0 }"), "{components:?}");
    assert!(components.contains(&"Team::Red"), "{components:?}");

    // The unnamed goblin is addressed by position; the other address forms work too.
    assert_eq!(call(&mut app, methods::describe, json!({ "address": "main.bsn#1" })).unwrap()["written_in"]["file"], "assets/main.bsn");
    assert_eq!(call(&mut app, methods::describe, json!({ "address": "name:Ally" })).unwrap()["address"], "main.bsn#Ally");
    let error = call(&mut app, methods::describe, json!({ "address": "Bos" })).unwrap_err();
    assert!(error.contains("did you mean `main.bsn#Boss`"), "{error}");
}

#[test]
fn queries_find_by_value_tag_prefab_and_variant() {
    let (mut app, _) = game("query");
    let mut query = |q: &str| call(&mut app, methods::query, json!({ "query": q, "show": ["Health.current"] }));
    assert_eq!(addresses(&query("Health.current < 20").unwrap()), ["main.bsn#1", "main.bsn#Ally"]);
    assert_eq!(addresses(&query("tag:enemy && !tag:boss").unwrap()), ["main.bsn#1"]);
    assert_eq!(addresses(&query("prefab:goblin").unwrap()), ["main.bsn#1", "main.bsn#Boss"]);
    assert_eq!(addresses(&query("Team::Blue || Health.max >= 50").unwrap()), ["main.bsn#Ally", "main.bsn#Boss"]);
    assert_eq!(addresses(&query("in:main.bsn && Team != Team::Red").unwrap()), ["main.bsn#Ally"]);
    let shown = query("name:Boss").unwrap();
    assert_eq!(shown["entities"][0]["values"]["Health.current"], "50.0");
    let error = query("Helth.current < 5").unwrap_err();
    assert!(error.contains("query:1:1") && error.contains("did you mean `Health`"), "{error}");
    let error = query("Health.current < \"low\"").unwrap_err();
    assert!(error.contains("is a number"), "{error}");
}

#[test]
fn live_changes_use_scene_rules_and_reload_drops_them() {
    let (mut app, _) = game("live");
    let changed = call(&mut app, methods::set_live, json!({ "address": "Boss", "component": "Health", "field": "current", "value": "7.5" })).unwrap();
    assert_eq!(changed["component"], "Health { current: 7.5, max: 50.0 }");
    let changed = call(&mut app, methods::set_live, json!({ "address": "Ally", "component": "Health", "field": "", "value": "Health { max: 99.0 }" })).unwrap();
    assert_eq!(changed["component"], "Health { current: 3.0, max: 99.0 }", "only the listed field changes");
    let changed = call(&mut app, methods::set_live, json!({ "address": "Ally", "component": "Team", "field": "", "value": "Team::Red" })).unwrap();
    assert_eq!(changed["component"], "Team::Red");
    // A variant with fields replaces the value.
    let changed = call(&mut app, methods::set_live, json!({ "address": "Ally", "component": "Team", "field": "", "value": "Team::Guard { post: 3 }" })).unwrap();
    assert_eq!(changed["component"], "Team::Guard { post: 3 }");
    let error = call(&mut app, methods::set_live, json!({ "address": "Boss", "component": "Health", "field": "current", "value": "\"lots\"" })).unwrap_err();
    assert!(error.contains("value:1:1") && error.contains("expected a number"), "{error}");

    // Reloading the scene puts the file's values back.
    call(&mut app, methods::reload, json!({ "scene": "main.bsn" })).unwrap();
    let start = Instant::now();
    loop {
        app.update();
        std::thread::sleep(Duration::from_millis(5));
        let boss = call(&mut app, methods::describe, json!({ "address": "Boss" })).unwrap();
        let health = boss["components"].as_array().unwrap().iter().find(|c| c["type"] == "Health").unwrap()["bsn"].clone();
        if health == "Health { current: 50.0, max: 50.0 }" {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the reload didn't put the file's values back: {health}");
    }
}

#[test]
fn reports_scene_status_and_field_types() {
    let (mut app, _) = game("status");
    let status = call(&mut app, methods::scene_status, json!({ "file": "main.bsn" })).unwrap();
    assert!(status["version"].as_u64().unwrap() >= 1 && status["error"].is_null(), "{status}");
    let types = call(&mut app, methods::field_types, json!({ "component": "Transform", "field": "translation.y" })).unwrap();
    assert_eq!(types, json!({ "component": "Transform", "fields": [
        { "name": "translation", "type": "Vec3", "has_fields": true },
        { "name": "y", "type": "f32", "has_fields": false },
    ] }));
    let listed = call(&mut app, methods::types, json!({ "filter": "agent::Health" })).unwrap();
    assert_eq!(listed["types"][0]["fields"], json!([{ "name": "current", "type": "f32" }, { "name": "max", "type": "f32" }]));
}
