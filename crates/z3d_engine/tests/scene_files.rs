//! Scene files loaded by a real (headless) Bevy app: what spawns, and what errors say.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::asset::LoadState;
use bevy::prelude::*;
use bevy::scene::{ScenePatch, ScenePatchInstance};

#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
struct Score(u32);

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
    None,
    Red,
    Blue { captain: bool },
}

fn assets(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("scene-files-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn app(assets: &Path) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: assets.to_string_lossy().into_owned(), ..default() },
        TransformPlugin,
        bevy::scene::ScenePlugin,
        z3d_engine::scene::SceneFilesPlugin,
    ));
    app
}

/// Spawns `file` and updates until it's spawned or failed. Returns the root entity.
fn spawn(app: &mut App, file: &str) -> Result<Entity, String> {
    let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load(file.to_string());
    let root = app.world_mut().spawn(ScenePatchInstance(handle.clone())).id();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        app.update();
        if let LoadState::Failed(error) = app.world().resource::<AssetServer>().load_state(&handle) {
            return Err(error.to_string());
        }
        if app.world().get::<Name>(root).is_some() {
            return Ok(root);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err("timed out".into())
}

fn child_named(app: &App, parent: Entity, name: &str) -> Entity {
    let children = app.world().get::<Children>(parent).expect("has children");
    *children.iter().collect::<Vec<_>>().iter().find(|c| app.world().get::<Name>(**c).is_some_and(|n| n.as_str() == name)).unwrap_or_else(|| panic!("no child {name}"))
}

#[test]
fn spawns_entities_children_and_prefabs() {
    let dir = assets(
        "spawn",
        &[
            (
                "prefabs/fighter.bsn",
                "#Fighter\nHealth { current: 50.0, max: 100.0 }\nTeam::Red\nChildren [ #Sword Score(1) ]\n",
            ),
            (
                "main.bsn",
                r#"
                // A small level.
                #Level
                Transform::from_xyz(1.0, 2.0, 3.0)
                Children [
                    #Player
                    :"prefabs/fighter.bsn"
                    Health { current: 75.0 }            // only `current` changes
                    Team::Blue { captain: true }
                    Visibility::Hidden
                    Transform { translation: Vec3 { y: 5.0 }, scale: Vec3::splat(2.0) }
                    --
                    #Enemy
                    Score(3)
                    Transform::from_xyz(0.0, 1.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y)
                ]
                "#,
            ),
        ],
    );
    let mut app = app(&dir);
    let level = spawn(&mut app, "main.bsn").expect("spawns");
    let world = app.world();
    assert_eq!(world.get::<Name>(level).unwrap().as_str(), "Level");
    assert_eq!(world.get::<Transform>(level).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));

    let player = child_named(&app, level, "Player");
    assert_eq!(world.get::<Health>(player), Some(&Health { current: 75.0, max: 100.0 }), "the prefab's max stays");
    assert_eq!(world.get::<Team>(player), Some(&Team::Blue { captain: true }));
    assert_eq!(world.get::<Visibility>(player), Some(&Visibility::Hidden));
    let transform = world.get::<Transform>(player).unwrap();
    assert_eq!(transform.translation, Vec3::new(0.0, 5.0, 0.0));
    assert_eq!(transform.scale, Vec3::splat(2.0));
    let sword = child_named(&app, player, "Sword");
    assert_eq!(world.get::<Score>(sword), Some(&Score(1)), "the prefab's children come along");

    let enemy = child_named(&app, level, "Enemy");
    assert_eq!(world.get::<Score>(enemy), Some(&Score(3)));
    let looking = world.get::<Transform>(enemy).unwrap();
    assert!((looking.forward().as_vec3() - Vec3::new(0.0, -1.0, -5.0).normalize()).length() < 1e-4);
}

#[test]
fn errors_name_the_file_line_and_a_fix() {
    let dir = assets(
        "errors",
        &[
            ("typo.bsn", "#Thing\nHelth { current: 1.0 }\n"),
            ("field.bsn", "Health { curent: 1.0 }\n"),
            ("variant.bsn", "Team::Green\n"),
            ("number.bsn", "Score(-1)\n"),
            ("loop.bsn", ":\"loop2.bsn\"\n"),
            ("loop2.bsn", ":\"loop.bsn\"\n"),
            ("missing.bsn", ":\"nowhere.bsn\"\n"),
            ("syntax.bsn", "Score(1\n"),
        ],
    );
    let mut app = app(&dir);
    let cases = [
        ("typo.bsn", "typo.bsn:2:1", "did you mean `Health`"),
        ("field.bsn", "field.bsn:1:10", "did you mean `current`"),
        ("variant.bsn", "variant.bsn:1:1", "has no variant `Green`"),
        ("number.bsn", "number.bsn:1:7", "doesn't fit in a `u32`"),
        ("loop.bsn", ":1:1", "includes itself"),
        ("missing.bsn", "missing.bsn:1:1", "couldn't read `nowhere.bsn`"),
        ("syntax.bsn", "syntax.bsn:1:6", "never closed"),
    ];
    for (file, place, message) in cases {
        let error = spawn(&mut app, file).expect_err(file);
        assert!(error.contains(place) && error.contains(message), "{file}: {error}");
    }
}

#[test]
fn reloads_changed_files_into_the_same_entity() {
    let dir = assets(
        "reload",
        &[
            ("prefabs/sword.bsn", "Score(1)\n"),
            ("main.bsn", "#Level\nHealth { current: 10.0 }\nChildren [ #Sword :\"prefabs/sword.bsn\" -- #Shield ]\n"),
        ],
    );
    let mut app = app(&dir);
    let level = spawn(&mut app, "main.bsn").unwrap();
    // Something the game itself added survives a reload.
    app.world_mut().entity_mut(level).insert(Score(99));
    let first_sword = child_named(&app, level, "Sword");

    let reload = |app: &mut App, path: &str| {
        app.world().resource::<AssetServer>().reload(path.to_string());
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            app.update();
            std::thread::sleep(Duration::from_millis(5));
            if app.world().get::<Children>(level).is_some_and(|c| !c.contains(&first_sword)) {
                return;
            }
        }
        panic!("didn't reload {path}");
    };

    // The scene itself changes: the root keeps its identity and the game's component.
    fs::write(dir.join("main.bsn"), "#Arena\nHealth { current: 20.0 }\nChildren [ #Sword :\"prefabs/sword.bsn\" ]\n").unwrap();
    reload(&mut app, "main.bsn");
    let world = app.world();
    assert_eq!(world.get::<Name>(level).unwrap().as_str(), "Arena");
    assert_eq!(world.get::<Health>(level).unwrap().current, 20.0);
    assert_eq!(world.get::<Score>(level), Some(&Score(99)), "the game's own component stays");
    assert_eq!(world.get::<Children>(level).unwrap().len(), 1, "the shield is gone");
    let sword = child_named(&app, level, "Sword");
    assert!(world.get_entity(first_sword).is_err(), "the old sword was despawned");

    // An included file changes: the scenes using it are rebuilt.
    fs::write(dir.join("prefabs/sword.bsn"), "Score(7)\n").unwrap();
    let first_sword = sword;
    app.world().resource::<AssetServer>().reload("prefabs/sword.bsn".to_string());
    let start = Instant::now();
    loop {
        app.update();
        std::thread::sleep(Duration::from_millis(5));
        let sword = child_named(&app, level, "Sword");
        if app.world().get::<Score>(sword) == Some(&Score(7)) {
            assert_ne!(sword, first_sword);
            break;
        }
        // A changed include reloads the scene through the asset system's file watching;
        // without a watcher, the scene is reloaded by hand here.
        if start.elapsed() > Duration::from_millis(200) {
            app.world().resource::<AssetServer>().reload("main.bsn".to_string());
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the include's change didn't arrive");
    }
}

#[test]
fn entities_know_their_address_source_prefab_and_tags() {
    use z3d_engine::{SceneEntity, Tags};
    let dir = assets(
        "addresses",
        &[
            ("prefabs/fighter.bsn", "#Fighter\nTags([\"enemy\"])\nChildren [ #Sword Score(1) -- Score(2) ]\n"),
            (
                "main.bsn",
                "#Level\nChildren [\n    #Player\n    :\"prefabs/fighter.bsn\"\n    Tags([\"boss\", \"enemy\"])\n    --\n    Score(3)\n]\n",
            ),
        ],
    );
    let mut app = app(&dir);
    let level = spawn(&mut app, "main.bsn").unwrap();
    let world = app.world();
    let source = |entity: Entity| world.get::<SceneEntity>(entity).cloned().expect("has a SceneEntity");

    let root = source(level);
    assert_eq!((root.address(), root.file.as_str(), root.line), ("main.bsn".to_string(), "main.bsn", 1));

    let player = child_named(&app, level, "Player");
    let player_source = source(player);
    assert_eq!(player_source.address(), "main.bsn#Player");
    assert_eq!((player_source.file.as_str(), player_source.file_path.as_str(), player_source.line), ("main.bsn", "Player", 3));
    assert_eq!(player_source.prefab.as_deref(), Some("prefabs/fighter.bsn"));
    assert_eq!(world.get::<Tags>(player), Some(&Tags::new(["enemy", "boss"])), "the prefab's tags and its own add up");

    // The prefab's own parts are written in the prefab, and an unnamed one is named by position.
    let children: Vec<Entity> = world.get::<Children>(player).unwrap().iter().collect();
    let sword = source(children[0]);
    assert_eq!((sword.address().as_str(), sword.file.as_str(), sword.file_path.as_str()), ("main.bsn#Player/Sword", "prefabs/fighter.bsn", "Sword"));
    let second = source(children[1]);
    assert_eq!((second.address().as_str(), second.file_path.as_str()), ("main.bsn#Player/1", "1"));

    let unnamed: Vec<Entity> = world.get::<Children>(level).unwrap().iter().collect();
    assert_eq!(source(unnamed[1]).address(), "main.bsn#1");
}

#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
struct Follow {
    target: Option<Entity>,
    speed: f32,
}

#[derive(Component, Reflect, Debug, PartialEq)]
#[reflect(Component, Default)]
struct Link(Entity);

impl Default for Link {
    fn default() -> Self {
        Link(Entity::PLACEHOLDER)
    }
}

#[test]
fn values_refer_to_other_entities_by_name_or_path() {
    let level = "#Level\nChildren [\n    #Camera\n    Follow { target: Some(#Boss), speed: 2.0 }\n    --\n    #Boss\n    Link(#Level)\n    --\n    #Left\n    Children [ #Door ]\n    --\n    #Right\n    Children [\n        #Door\n        Link(#Level/Left/Door)\n    ]\n]\n";
    let dir = assets(
        "references",
        &[
            ("level.bsn", level),
            ("unknown.bsn", "#Level\nChildren [\n    #Camera\n    Follow { target: Some(#Bos) }\n]\n"),
            ("several.bsn", "#Level\nChildren [\n    #A\n    Children [ #Door ]\n    --\n    #B\n    Children [ #Door ]\n    --\n    Link(#Door)\n]\n"),
            ("wrong_type.bsn", "#Level\nScore(#Level)\n"),
        ],
    );
    let mut app = app(&dir);
    app.register_type::<Follow>().register_type::<Link>();
    let first = spawn(&mut app, "level.bsn").unwrap();
    let second = spawn(&mut app, "level.bsn").unwrap();
    for root in [first, second] {
        let (camera, boss) = (child_named(&app, root, "Camera"), child_named(&app, root, "Boss"));
        assert_eq!(app.world().get::<Follow>(camera), Some(&Follow { target: Some(boss), speed: 2.0 }), "each copy of the scene refers to its own entities");
        assert_eq!(app.world().get::<Link>(boss), Some(&Link(root)), "a child refers to the root");
        let left_door = child_named(&app, child_named(&app, root, "Left"), "Door");
        let right_door = child_named(&app, child_named(&app, root, "Right"), "Door");
        assert_eq!(app.world().get::<Link>(right_door), Some(&Link(left_door)), "a path picks one of two entities with the same name");
    }

    let unknown = spawn(&mut app, "unknown.bsn").unwrap_err();
    assert!(unknown.contains("there's no entity `Bos`") && unknown.contains("unknown.bsn:4"), "{unknown}");
    let several = spawn(&mut app, "several.bsn").unwrap_err();
    assert!(several.contains("2 entities are named `Door`") && several.contains("#A/Door"), "{several}");
    let wrong = spawn(&mut app, "wrong_type.bsn").unwrap_err();
    assert!(wrong.contains("wrong_type.bsn:2:7: expected a number"), "{wrong}");
}

/// A game's own component named like one of Bevy's (bevy_ui_widgets has a `MenuButton`).
mod game {
    use bevy::prelude::*;

    #[derive(Component, Reflect, Default, Debug, PartialEq)]
    #[reflect(Component, Default)]
    pub struct MenuButton {
        pub action: u32,
    }
}

#[test]
fn the_games_own_type_wins_a_shared_name() {
    let dir = assets("own-type", &[("main.bsn", "#Thing\nMenuButton { action: 3 }\n")]);
    let mut app = app(&dir);
    app.register_type::<game::MenuButton>();
    assert!(app.world().resource::<AppTypeRegistry>().read().is_ambiguous("MenuButton"), "Bevy's MenuButton is there too");
    let root = spawn(&mut app, "main.bsn").unwrap();
    assert_eq!(app.world().get::<game::MenuButton>(root), Some(&game::MenuButton { action: 3 }));
}
