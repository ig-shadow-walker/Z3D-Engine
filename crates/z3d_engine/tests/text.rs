//! Text: the game's fonts from `[text]` (its main font, each script's fallbacks, the device's
//! fonts on or off), and interface written in scene files getting a camera.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::app::{HierarchyPropagatePlugin, PropagateSet};
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::text::{DEFAULT_FONT_DATA, Font, FontCx};
use bevy::ui::{ComputedUiRenderTargetInfo, ComputedUiTargetCamera, UiScale};
use bevy::window::WindowRef;
use fontique::{FallbackKey, GenericFamily, Script};
use z3d_engine::text::{FallbackFor, TextPlugin, TextSettings, fallback_key};

fn settings(text: &str) -> TextSettings {
    toml::from_str(text).unwrap()
}

#[test]
fn reads_text_settings() {
    let text = settings("font = \"fonts/main.ttf\"\nfallbacks = { Arabic = \"fonts/a.ttf\", Jpan = [\"fonts/j.ttf\", \"fonts/j-bold.ttf\"], emoji = \"fonts/e.ttf\" }\nsystem_fonts = false");
    assert!(text.check().is_ok());
    assert_eq!(text.files(), vec!["fonts/main.ttf", "fonts/a.ttf", "fonts/j.ttf", "fonts/j-bold.ttf", "fonts/e.ttf"]);
    assert!(!text.system_fonts);
    assert!(TextSettings::default().system_fonts, "the device's fonts by default");

    let arab = Script::parse("Arab").unwrap();
    assert_eq!(fallback_key("Arabic").unwrap(), vec![FallbackFor::Script(arab)]);
    assert_eq!(fallback_key("arab").unwrap(), vec![FallbackFor::Script(arab)]);
    assert_eq!(fallback_key("Japanese").unwrap().len(), 3, "kana and Chinese characters");
    assert_eq!(fallback_key("Emoji").unwrap(), vec![FallbackFor::Emoji]);
    assert!(fallback_key("Klingon").unwrap_err().contains("isn't a script"));
    assert!(settings("fallbacks = { Elvish = \"x.ttf\" }").check().unwrap_err().contains("Elvish"));
    assert!(toml::from_str::<TextSettings>("fonts = \"x.ttf\"").is_err(), "a misspelled key");
}

fn game(test: &str, text: &str) -> (App, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("text-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("fonts")).unwrap();
    for file in ["main.ttf", "main-bold.ttf", "arabic.ttf"] {
        std::fs::write(dir.join("fonts").join(file), DEFAULT_FONT_DATA).unwrap();
    }
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        bevy::text::TextPlugin,
        TextPlugin { settings: settings(text) },
    ));
    app.finish();
    (app, dir)
}

fn until(app: &mut App, what: &str, done: impl Fn(&mut App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        assert!(start.elapsed() < Duration::from_secs(20), "{what} never happened");
        app.update();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_games_fonts_come_first() {
    let (mut app, dir) = game("fonts", "font = [\"fonts/main.ttf\", \"fonts/main-bold.ttf\"]\nfallbacks = { Arabic = \"fonts/arabic.ttf\", Emoji = \"fonts/arabic.ttf\" }");
    let default_alias = |app: &App| app.world().resource::<Assets<Font>>().get(AssetId::<Font>::default()).unwrap().alias.clone();
    until(&mut app, "the main font being used", |app| default_alias(app) == "z3d main font");

    let mut cx = app.world_mut().resource_mut::<FontCx>();
    let main = cx.collection.family_id("z3d main font").expect("the main font's family");
    assert_eq!(cx.collection.family(main).unwrap().fonts().len(), 2, "both files, one family");
    let arabic = cx.collection.family_id("z3d fallback Arabic").expect("the Arabic fallback's family");
    let key = FallbackKey::new(Script::parse("Arab").unwrap(), None);
    assert_eq!(cx.collection.fallback_families(key).next(), Some(arabic), "before the device's");
    let emoji = cx.collection.family_id("z3d fallback Emoji").unwrap();
    assert_eq!(cx.collection.generic_families(GenericFamily::Emoji).next(), Some(emoji));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn without_the_devices_fonts() {
    let (mut app, dir) = game("nosystem", "system_fonts = false");
    app.update();
    let mut cx = app.world_mut().resource_mut::<FontCx>();
    let families: Vec<String> = cx.collection.family_names().map(String::from).collect();
    assert!(families.iter().all(|f| f.starts_with("asset_id:") || f.starts_with("Fira")), "only the game's own: {families:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn interface_under_a_scene_root_gets_a_camera() {
    let mut app = App::new();
    app.init_resource::<UiScale>()
        .add_plugins((
            HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate),
            HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate),
        ))
        .configure_sets(PostUpdate, (PropagateSet::<ComputedUiTargetCamera>::default(), PropagateSet::<ComputedUiRenderTargetInfo>::default()))
        .add_systems(Update, bevy::ui::update::propagate_ui_target_cameras);
    let camera = app.world_mut().spawn((Camera::default(), RenderTarget::Window(WindowRef::Primary))).id();
    // A scene file's entities sit under its root, which isn't interface.
    let scene_root = app.world_mut().spawn(Transform::default()).id();
    let menu = app.world_mut().spawn((Node::default(), ChildOf(scene_root))).id();
    let button = app.world_mut().spawn((Node::default(), ChildOf(menu))).id();
    app.update();
    for node in [menu, button] {
        assert_eq!(app.world().get::<ComputedUiTargetCamera>(node).and_then(ComputedUiTargetCamera::get), Some(camera));
    }
}
