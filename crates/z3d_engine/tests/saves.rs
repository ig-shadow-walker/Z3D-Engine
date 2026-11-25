//! Save games: saving the player's progress (scene entities, ones spawned while playing,
//! removed ones, the game's own data) and loading it back, with backups and older saves.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::scene::{ScenePatch, ScenePatchInstance};
use z3d_engine::saves::{self, SaveAppExt, Saved, Saves, SavesPlugin, SavesSettings};
use z3d_engine::scene::text::find_entity;

#[derive(Component, Reflect, Default, Debug, PartialEq, Clone)]
#[reflect(Component, Default)]
struct Health {
    current: f32,
    max: f32,
}

#[derive(Resource, Reflect, Default, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct Progress {
    level: u32,
    gold: u32,
}

fn game(test: &str) -> (App, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("saves-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("main.bsn"),
        "#Level\nChildren [\n    #Player\n    Health { current: 10.0, max: 10.0 }\n    Transform::from_xyz(0.0, 0.0, 0.0)\n    Saved\n    --\n    #Coin\n    Transform::from_xyz(3.0, 0.0, 0.0)\n    Saved\n    --\n    #Wall\n    Health { current: 5.0, max: 5.0 }\n]\n",
    )
    .unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        TransformPlugin,
        bevy::scene::ScenePlugin,
        z3d_engine::scene::SceneFilesPlugin,
        SavesPlugin { settings: SavesSettings::default(), dir: Some(dir.join("saves")), game_version: "1.0.0".into(), start_scene: Some("main.bsn".into()) },
    ));
    app.register_type::<Health>().save_resource::<Progress>();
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

fn entity(app: &mut App, name: &str) -> Entity {
    find_entity(app.world_mut(), name).unwrap_or_else(|e| panic!("{e}"))
}

fn health(app: &mut App, name: &str) -> f32 {
    let e = entity(app, name);
    app.world().get::<Health>(e).unwrap().current
}

fn spawned_healths(app: &mut App) -> Vec<f32> {
    let mut q = app.world_mut().query_filtered::<&Health, (With<Saved>, Without<z3d_engine::SceneEntity>)>();
    let mut list: Vec<f32> = q.iter(app.world()).map(|h| h.current).collect();
    list.sort_by(f32::total_cmp);
    list
}

#[test]
fn a_save_brings_the_game_back_as_it_was() {
    let (mut app, dir) = game("roundtrip");
    // Play: the player is hurt and moves, picks up the coin, a monster appears, the level
    // goes up; the wall (not saved) is hit.
    let player = entity(&mut app, "Player");
    app.world_mut().get_mut::<Health>(player).unwrap().current = 3.0;
    app.world_mut().get_mut::<Transform>(player).unwrap().translation = Vec3::new(5.0, 1.0, 0.0);
    let coin = entity(&mut app, "Coin");
    app.world_mut().despawn(coin);
    app.world_mut().spawn((Health { current: 7.0, max: 7.0 }, Transform::default(), Saved::default(), Name::new("Monster")));
    *app.world_mut().resource_mut::<Progress>() = Progress { level: 4, gold: 120 };
    let wall = entity(&mut app, "Wall");
    app.world_mut().get_mut::<Health>(wall).unwrap().current = 1.0;
    app.update();

    let file = saves::save(app.world_mut(), "1").unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("main.bsn#Player") && text.contains("current: 3.0"), "{text}");
    assert!(text.contains("removed") && text.contains("Coin"), "the coin was picked up: {text}");
    assert!(text.contains("level: 4"), "the game's own data: {text}");

    // Play on, then load.
    app.world_mut().get_mut::<Health>(player).unwrap().current = 9.0;
    *app.world_mut().resource_mut::<Progress>() = Progress { level: 1, gold: 0 };
    app.world_mut().spawn((Health { current: 2.0, max: 2.0 }, Saved::default()));
    app.world_mut().get_mut::<Health>(wall).unwrap().current = 2.0;
    let warnings = saves::load(app.world_mut(), "1").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    app.update();

    assert_eq!(health(&mut app, "Player"), 3.0);
    assert_eq!(app.world().get::<Transform>(player).unwrap().translation, Vec3::new(5.0, 1.0, 0.0));
    assert_eq!(spawned_healths(&mut app), vec![7.0], "the spawned monster is back; the later one is gone");
    assert_eq!(*app.world().resource::<Progress>(), Progress { level: 4, gold: 120 });
    assert_eq!(health(&mut app, "Wall"), 2.0, "not saved: left as it is");

    // The slot, for a load menu.
    let slots = app.world().resource::<Saves>().slots();
    assert_eq!(slots.len(), 1);
    assert_eq!((slots[0].slot.as_str(), slots[0].game_version.as_str()), ("1", "1.0.0"));
    app.world().resource::<Saves>().delete("1").unwrap();
    assert!(app.world().resource::<Saves>().slots().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn old_and_broken_saves_still_load() {
    let (mut app, dir) = game("old");
    let player = entity(&mut app, "Player");
    app.world_mut().get_mut::<Health>(player).unwrap().current = 4.0;
    let file = saves::save(app.world_mut(), "1").unwrap();

    // A save from an older game: a component it no longer has, a field left out.
    let text = std::fs::read_to_string(&file).unwrap();
    let older = text.replace("current: 4.0, max: 10.0", "current: 6.0").replacen("[entities.components]", "[entities.components]\nMana = \"Mana { points: 3 }\"", 1);
    std::fs::write(&file, &older).unwrap();
    let warnings = saves::load(app.world_mut(), "1").unwrap();
    assert_eq!(health(&mut app, "Player"), 6.0);
    assert_eq!(app.world().get::<Health>(player).unwrap().max, 10.0, "a field the save leaves out keeps its value");
    assert!(warnings.iter().any(|w| w.contains("Mana")), "{warnings:?}");

    // A save cut short (a crash while writing) loads the one before it.
    saves::save(app.world_mut(), "1").unwrap();
    app.world_mut().get_mut::<Health>(player).unwrap().current = 8.0;
    saves::save(app.world_mut(), "1").unwrap();
    std::fs::write(&file, "[save]\nformat = 1\n[[entities").unwrap();
    let warnings = saves::load(app.world_mut(), "1").unwrap();
    assert!(warnings[0].contains("loaded the one before it"), "{warnings:?}");
    assert_eq!(health(&mut app, "Player"), 6.0);

    assert!(saves::load(app.world_mut(), "2").unwrap_err().contains("no save in slot"));
    assert!(saves::save(app.world_mut(), "../x").unwrap_err().contains("isn't a slot name"));
    let _ = std::fs::remove_dir_all(dir);
}
