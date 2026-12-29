//! The render presets on a game's cameras and lights, without a GPU: the look and level put
//! the right Bevy components on, changes made while running follow, the pixel look's canvas
//! takes the game's camera over, image effects reach the cameras, and a game's own look files
//! are read and switched to.

use bevy::anti_alias::fxaa::Fxaa;
use bevy::anti_alias::smaa::Smaa;
use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::camera::RenderTarget;
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
use bevy::light::{DirectionalLightShadowMap, PointLightShadowMap};
use bevy::pbr::ScreenSpaceAmbientOcclusion;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::view::Tonemapping;
use z3d_engine::presets::{Level, Look, Looks, RenderConfig};
use z3d_engine::render::{LookEffects, RenderPresets, RenderPresetsPlugin};

fn game(config: RenderConfig) -> App {
    game_in(config, AssetPlugin::default())
}

fn game_in(config: RenderConfig, assets: AssetPlugin) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, assets, TransformPlugin));
    app.init_asset::<Image>()
        .init_asset::<Mesh>()
        .init_asset::<bevy::shader::Shader>()
        .init_asset::<StandardMaterial>()
        .init_resource::<GlobalAmbientLight>()
        .init_resource::<DirectionalLightShadowMap>()
        .init_resource::<PointLightShadowMap>()
        .add_plugins(RenderPresetsPlugin { config, adjust: false });
    app
}

fn config(toml: &str) -> RenderConfig {
    RenderConfig::from_table(&toml.parse().unwrap(), &Looks::presets()).unwrap()
}

fn update(app: &mut App) {
    for _ in 0..3 {
        app.update();
    }
}

#[test]
fn the_realistic_look_at_desktop() {
    let mut app = game(RenderConfig::new(Look::Realistic));
    app.world_mut().resource_mut::<RenderPresets>().set_level(Level::Desktop);
    let camera = app.world_mut().spawn(Camera3d::default()).id();
    update(&mut app);
    let camera = app.world().entity(camera);
    assert!(camera.contains::<Smaa>() && !camera.contains::<TemporalAntiAliasing>(), "SMAA");
    assert!(camera.contains::<ScreenSpaceAmbientOcclusion>(), "ambient occlusion");
    assert!(camera.contains::<Bloom>() && camera.contains::<bevy::camera::Hdr>(), "bloom, in HDR");
    assert_eq!(camera.get::<Tonemapping>(), Some(&Tonemapping::AcesFitted));
    assert!(!camera.contains::<LookEffects>(), "no image effects");
}

#[test]
fn changes_while_running_reach_the_camera() {
    let mut app = game(RenderConfig::new(Look::Realistic));
    app.world_mut().resource_mut::<RenderPresets>().set_level(Level::Desktop);
    let camera = app.world_mut().spawn(Camera3d::default()).id();
    update(&mut app);

    let mut presets = app.world_mut().resource_mut::<RenderPresets>();
    presets.set("anti_aliasing", "fxaa").unwrap();
    presets.set("ambient_occlusion", "off").unwrap();
    presets.set("effects", "[\"outline\", \"vignette\"]").unwrap();
    presets.set("effect.outline.width", "3").unwrap();
    assert!(presets.set("effect.vignette.strenght", "1").is_err(), "a built-in effect's values are checked");
    assert!(presets.set("look", "toon").is_err(), "the look switches with switch_look");
    assert!(presets.set("shadows.colour", "1").is_err(), "no such setting");
    update(&mut app);
    let entity = app.world().entity(camera);
    assert!(entity.contains::<Fxaa>() && !entity.contains::<Smaa>(), "FXAA instead of SMAA");
    assert!(!entity.contains::<ScreenSpaceAmbientOcclusion>());
    let names: Vec<&str> = entity.get::<LookEffects>().map(|e| e.passes.iter().map(|p| p.name.as_str()).collect()).unwrap_or_default();
    assert_eq!(names, ["outline", "vignette"], "the effects, in order");
    let outline = &entity.get::<LookEffects>().unwrap().passes[0];
    assert!(outline.prepass && outline.values[0].x == 3.0, "the outline reads depth, 3 pixels wide");
    assert!(entity.contains::<DepthPrepass>() && entity.contains::<NormalPrepass>(), "with the prepasses it reads");

    // Dropping the changes brings the look's own values back.
    let mut presets = app.world_mut().resource_mut::<RenderPresets>();
    for setting in ["anti_aliasing", "ambient_occlusion", "effects", "effect"] {
        assert!(presets.reset(setting), "{setting}");
    }
    update(&mut app);
    let entity = app.world().entity(camera);
    assert!(entity.contains::<Smaa>() && !entity.contains::<Fxaa>(), "the look's SMAA again");
    assert!(entity.contains::<ScreenSpaceAmbientOcclusion>() && !entity.contains::<LookEffects>());

    // Temporal anti-aliasing goes on and comes off whole.
    app.world_mut().resource_mut::<RenderPresets>().set("anti_aliasing", "taa").unwrap();
    update(&mut app);
    let entity = app.world().entity(camera);
    assert!(entity.contains::<TemporalAntiAliasing>() && !entity.contains::<Smaa>(), "TAA instead of SMAA");
    app.world_mut().resource_mut::<RenderPresets>().reset("anti_aliasing");
    update(&mut app);
    let entity = app.world().entity(camera);
    assert!(entity.contains::<Smaa>() && !entity.contains::<TemporalAntiAliasing>());
}

#[test]
fn levels_are_capped_by_the_budget_and_scale_the_lights() {
    let mut app = game(config("look = \"realistic\"\nbudgets = { macos = \"handheld\", windows = \"handheld\", linux = \"handheld\" }"));
    let sun = app.world_mut().spawn(DirectionalLight { shadow_maps_enabled: true, ..default() }).id();
    let lamp = app.world_mut().spawn(PointLight { shadow_maps_enabled: false, ..default() }).id();
    let mut presets = app.world_mut().resource_mut::<RenderPresets>();
    assert_eq!(presets.set_level(Level::High), presets.budget(), "no higher than the budget");
    presets.set_level(Level::Mobile);
    update(&mut app);
    assert_eq!(app.world().resource::<DirectionalLightShadowMap>().size, 1024, "the mobile level's shadow maps");

    // Shadows off turns them off; on again gives each light its own choice back.
    app.world_mut().resource_mut::<RenderPresets>().set("shadows.enabled", "false").unwrap();
    update(&mut app);
    assert!(!app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
    app.world_mut().resource_mut::<RenderPresets>().reset("shadows.enabled");
    update(&mut app);
    assert!(app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled, "the sun casts shadows again");
    assert!(!app.world().get::<PointLight>(lamp).unwrap().shadow_maps_enabled, "the lamp never did");
}

#[test]
fn the_pixel_look_draws_into_a_small_canvas() {
    let mut app = game(config("look = \"pixel\"\npixel = { width = 160, height = 90 }"));
    let camera = app.world_mut().spawn(Camera3d::default()).id();
    update(&mut app);
    let Some(RenderTarget::Image(target)) = app.world().get::<RenderTarget>(camera) else {
        panic!("the game's camera draws into the canvas");
    };
    let image = app.world().resource::<Assets<Image>>().get(&target.handle).expect("the canvas");
    assert_eq!(image.size(), UVec2::new(160, 90));
    assert_eq!(app.world().get::<Tonemapping>(camera), Some(&Tonemapping::None), "flat colours");
}

#[test]
fn a_pinned_level_stays_and_max_stops_waiting_for_the_screen() {
    let mut app = game(config("level = \"handheld\"\ntarget_fps = \"max\""));
    let window = app.world_mut().spawn((Window::default(), bevy::window::PrimaryWindow)).id();
    update(&mut app);
    assert_eq!(app.world().resource::<RenderPresets>().level(), Level::Handheld, "the pinned level");
    assert!(app.world().resource::<z3d_engine::render::Adjustment>().level_forced, "the adjustment leaves the level alone");
    assert_eq!(app.world().get::<Window>(window).unwrap().present_mode, bevy::window::PresentMode::Mailbox, "no waiting for the screen");

    app.world_mut().resource_mut::<RenderPresets>().set("target_fps", "display").unwrap();
    update(&mut app);
    assert_eq!(app.world().get::<Window>(window).unwrap().present_mode, bevy::window::PresentMode::AutoVsync);
}

#[test]
fn a_capped_frame_rate_waits_out_each_frame() {
    let mut app = game(config("target_fps = 50\nvsync = false"));
    app.update();
    let start = std::time::Instant::now();
    for _ in 0..10 {
        app.update();
    }
    let took = start.elapsed().as_secs_f32();
    // 10 frames at 50 a second: 0.2 s (the first frame's wait is counted from the one before).
    assert!((0.17..0.3).contains(&took), "10 frames took {took} s");
}

#[test]
fn only_the_nearest_lights_cast_shadows() {
    let mut app = game(RenderConfig::new(Look::Realistic));
    app.world_mut().resource_mut::<RenderPresets>().set_level(Level::Desktop); // 4 at once
    let camera = app.world_mut().spawn((Camera3d::default(), Transform::default())).id();
    let lights: Vec<Entity> = (1..=6)
        .map(|i| {
            let light = PointLight { shadow_maps_enabled: true, range: 5.0, ..default() };
            app.world_mut().spawn((light, Transform::from_xyz(i as f32 * 10.0, 0.0, 0.0))).id()
        })
        .collect();
    // Nearest of all, but it doesn't want shadows: it never gets them.
    let unshadowed = app.world_mut().spawn((PointLight { range: 5.0, ..default() }, Transform::from_xyz(1.0, 0.0, 0.0))).id();
    let shadowed = |app: &App| -> Vec<bool> { lights.iter().map(|l| app.world().get::<PointLight>(*l).unwrap().shadow_maps_enabled).collect() };
    update(&mut app);
    assert_eq!(shadowed(&app), [true, true, true, true, false, false]);
    assert!(!app.world().get::<PointLight>(unshadowed).unwrap().shadow_maps_enabled);

    // The camera moves to the other end: the shadows follow it.
    app.world_mut().get_mut::<Transform>(camera).unwrap().translation.x = 70.0;
    update(&mut app);
    assert_eq!(shadowed(&app), [false, false, true, true, true, true]);

    // The number is a setting like any other.
    app.world_mut().resource_mut::<RenderPresets>().set("shadows.max_lights", "1").unwrap();
    update(&mut app);
    assert_eq!(shadowed(&app), [false, false, false, false, false, true]);
    app.world_mut().resource_mut::<RenderPresets>().set("shadows.max_lights", "10").unwrap();
    update(&mut app);
    assert_eq!(shadowed(&app), [true; 6]);
    assert!(!app.world().get::<PointLight>(unshadowed).unwrap().shadow_maps_enabled);
}

#[test]
fn the_toon_look_outlines_3d_cameras_only() {
    let mut app = game(RenderConfig::new(Look::Toon));
    app.world_mut().resource_mut::<RenderPresets>().set_level(Level::Desktop);
    let three = app.world_mut().spawn(Camera3d::default()).id();
    let two = app.world_mut().spawn(Camera2d).id();
    update(&mut app);
    let passes = |e| app.world().get::<LookEffects>(e).map(|l| l.passes.iter().map(|p| (p.name.clone(), p.prepass)).collect::<Vec<_>>());
    assert_eq!(passes(three), Some(vec![("outline".to_string(), true)]));
    assert_eq!(passes(two), Some(vec![("outline".to_string(), false)]), "2D cameras have no depth: it finds no edges");
}

/// A game folder with look files, for the asset server.
fn folder_with(files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("z3d-looks-{}-{}", std::process::id(), files.len()));
    for (path, text) in files {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    dir
}

fn until(app: &mut App, done: impl Fn(&App) -> bool) {
    for _ in 0..500 {
        app.update();
        if done(app) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("never happened");
}

#[test]
fn a_game_look_file_is_read_and_can_be_switched_to() {
    let dir = folder_with(&[
        ("looks/noir.look.toml", "name = \"Noir\"\nbase = \"toon\"\neffects = [\"outline\", \"grade\"]\n[effect.grade]\nkind = \"color_grade\"\nsaturation = 0.0\n"),
        ("looks/flat.look.toml", "base = \"realistic\"\nshading = \"unlit\"\neffects = [\"film_grain\"]\n"),
    ]);
    let assets = AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() };
    let mut app = game_in(RenderConfig::read(&"look = \"noir\"".parse().unwrap()).unwrap(), assets);
    app.world_mut().resource_mut::<RenderPresets>().set_level(Level::Desktop);
    let camera = app.world_mut().spawn(Camera3d::default()).id();
    until(&mut app, |app| app.world().resource::<RenderPresets>().has_look());
    update(&mut app);
    let presets = app.world().resource::<RenderPresets>();
    assert_eq!((presets.look_name(), presets.look_title()), ("noir", "Noir"));
    assert_eq!(presets.settings().shading, "toon", "from its base");
    let names = |app: &App| -> Vec<String> { app.world().get::<LookEffects>(camera).map(|e| e.passes.iter().map(|p| p.name.clone()).collect()).unwrap_or_default() };
    assert_eq!(names(&app), ["outline", "grade"]);

    // Switching keeps going until the file is read.
    app.world_mut().resource_mut::<RenderPresets>().switch_look("flat");
    until(&mut app, |app| app.world().resource::<RenderPresets>().look_name() == "flat");
    update(&mut app);
    assert_eq!(app.world().resource::<RenderPresets>().settings().shading, "unlit");
    assert_eq!(names(&app), ["film_grain"]);

    // A look that isn't there: the look stays.
    app.world_mut().resource_mut::<RenderPresets>().switch_look("missing");
    until(&mut app, |app| app.world().resource::<RenderPresets>().pending_look().is_none());
    assert_eq!(app.world().resource::<RenderPresets>().look_name(), "flat");
    let _ = std::fs::remove_dir_all(dir);
}
