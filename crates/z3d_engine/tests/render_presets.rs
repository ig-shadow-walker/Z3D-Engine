//! The render presets on a game's cameras and lights, without a GPU: the look and level put
//! the right Bevy components on, changes made while running follow, and the pixel look's
//! canvas takes the game's camera over.

use bevy::anti_alias::fxaa::Fxaa;
use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::camera::RenderTarget;
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
use bevy::light::{DirectionalLightShadowMap, PointLightShadowMap};
use bevy::pbr::ScreenSpaceAmbientOcclusion;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::view::Tonemapping;
use z3d_engine::presets::{Level, Look, RenderConfig};
use z3d_engine::render::{Outline, RenderPresets, RenderPresetsPlugin};

fn game(config: RenderConfig) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin));
    app.init_asset::<Image>()
        .init_resource::<DirectionalLightShadowMap>()
        .init_resource::<PointLightShadowMap>()
        .add_plugins(RenderPresetsPlugin { config, adjust: false });
    app
}

fn config(toml: &str) -> RenderConfig {
    RenderConfig::from_table(&toml.parse().unwrap()).unwrap()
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
    assert!(camera.contains::<TemporalAntiAliasing>(), "TAA");
    assert!(camera.contains::<ScreenSpaceAmbientOcclusion>(), "ambient occlusion");
    assert!(camera.contains::<Bloom>() && camera.contains::<bevy::camera::Hdr>(), "bloom, in HDR");
    assert_eq!(camera.get::<Tonemapping>(), Some(&Tonemapping::AgX));
    assert!(!camera.contains::<Outline>(), "no outlines");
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
    presets.set("outline.width", "2").unwrap();
    assert!(presets.set("look", "toon").is_err(), "the look is z3d.toml's");
    assert!(presets.set("shadows.colour", "1").is_err(), "no such setting");
    update(&mut app);
    let entity = app.world().entity(camera);
    assert!(entity.contains::<Fxaa>() && !entity.contains::<TemporalAntiAliasing>(), "FXAA instead of TAA");
    assert!(!entity.contains::<ScreenSpaceAmbientOcclusion>());
    assert!(entity.contains::<Outline>() && entity.contains::<DepthPrepass>() && entity.contains::<NormalPrepass>(), "outlines, with the prepasses they read");

    // Dropping the changes brings the look's own values back.
    let mut presets = app.world_mut().resource_mut::<RenderPresets>();
    for setting in ["anti_aliasing", "ambient_occlusion", "outline.width"] {
        assert!(presets.reset(setting), "{setting}");
    }
    update(&mut app);
    let entity = app.world().entity(camera);
    assert!(entity.contains::<TemporalAntiAliasing>() && entity.contains::<ScreenSpaceAmbientOcclusion>() && !entity.contains::<Outline>());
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
