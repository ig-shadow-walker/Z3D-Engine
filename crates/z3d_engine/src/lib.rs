//! The Z3D engine: Bevy plus the Z3D plugins.
//!
//! Every Z3D game depends on this crate, and it is compiled into every exported game.
//! Games add [`Z3dPlugins`] in place of Bevy's `DefaultPlugins` and import
//! [`prelude`] for everyday types.

use bevy::app::PluginGroupBuilder;
use bevy::asset::AssetPlugin;
use bevy::prelude::*;

/// Bevy, re-exported so games use exactly the version the engine was built with.
pub use bevy;

/// Physics: bodies, colliders, collision events and questions, over the physics engine the
/// game picks in z3d.toml (see [`physics`]'s documentation). That engine's own crate is
/// re-exported in it too, such as `physics::z3d_jolt_sys`.
pub use z3d_physics as physics;
pub use z3d_presets as presets;

/// Marks the function that starts the game: `#[z3d_engine::main] pub fn main()`. Phones
/// load a game as a library rather than running it as a program, and this is how they
/// find where it starts. On computers it changes nothing.
pub use bevy::prelude::bevy_main as main;

#[cfg(target_os = "android")]
mod android;
#[cfg(feature = "agent")]
pub mod agent;
pub mod animation;
mod safe_area;
pub mod scene;
pub mod settings;
mod random;
pub mod audio;
pub mod data;
pub mod input;
pub mod light2d;
pub mod particles;
#[cfg(feature = "navigation")]
pub mod navigation;
#[cfg(feature = "terrain")]
pub mod terrain;
#[cfg(feature = "cloth")]
pub mod cloth;
#[cfg(feature = "3d")]
pub mod outfit;
#[cfg(feature = "vfx")]
pub mod vfx;
pub mod render;
pub mod feel;
pub mod saves;
pub mod text;
mod tags;
pub use safe_area::SafeArea;
pub use settings::Settings;
pub use tags::Tags;
pub use random::{Random, RandomRange};
pub use scene::SceneEntity;

/// Everyday types for game code: Bevy's prelude plus the Z3D plugins.
pub mod prelude {
    pub use crate::animation::{
        Animator, AnimatorEvent, AnimatorStatus, LookAt, Reach, RootMotion, Tween, TweenDone, TweenEnd, TweenRepeat, TweenValue, Tweens,
    };
    pub use crate::light2d::{Glow2d, Light2d, Lighting2d, NoShadow2d, NormalMap2d, Occluder2d};
    pub use crate::particles::{BurstParticles, ParticleStatus, Particles, RestartParticles};
    #[cfg(feature = "cloth")]
    pub use crate::cloth::{Cloth, ClothStatus, ResetCloth, Wind};
    #[cfg(feature = "3d")]
    pub use crate::outfit::{Outfit, OutfitStatus, SkinContact};
    pub use crate::audio::{Audio, AudioListener, AudioMixer, PauseSound, PlaySound, Sound, SoundState, SoundStatus, StopSound};
    pub use crate::input::{Actions, GamepadDetails, Gestures, TouchButton, TouchStick, TouchStickKnob};
    pub use crate::physics::prelude::*;
    pub use crate::saves::{SaveAppExt, SaveCommands, SaveEvent, Saved, Saves};
    pub use crate::feel::{FeelClock, Hitstop, Shake};
    pub use crate::render::{EffectValue, EffectValues};
    pub use crate::{Random, SafeArea, SceneEntity, Tags, Z3dPlugins};
    pub use bevy::prelude::*;
}

/// Everything a Z3D game needs. Add it in place of Bevy's `DefaultPlugins`, with the game's
/// settings: `Z3dPlugins::new(include_str!("../z3d.toml"))` (see [`Settings`]).
///
/// This is Bevy's default set plus the Z3D plugins: scene files (`.bsn`, see [`scene`]),
/// physics (see [`physics`]), and more as they're built.
/// Individual plugins can be configured with `.set(...)`, as with `DefaultPlugins`.
///
/// In an exported game, assets are loaded from where the export put them: inside a Mac
/// app that's `Contents/Resources/assets`, inside an iPhone or iPad app it's `assets/`
/// in the app folder. Setting your own `AssetPlugin` with `.set(...)` replaces this.
///
/// On iPhone and iPad the game fills the screen. Every window gets a [`SafeArea`] saying
/// which edges are covered by the notch, rounded corners or home indicator.
#[derive(Default)]
pub struct Z3dPlugins {
    pub settings: Settings,
    /// The game's version (its Cargo.toml's), recorded in save games.
    pub version: Option<String>,
}

impl Z3dPlugins {
    /// The plugins, with the settings in `z3d.toml`'s text.
    ///
    /// # Panics
    ///
    /// When the settings aren't valid, saying what's wrong. `z3d` checks `z3d.toml` before
    /// building, so this only happens when a game is built some other way.
    pub fn new(z3d_toml: &str) -> Self {
        match Settings::parse(z3d_toml) {
            Ok(settings) => Z3dPlugins { settings, version: None },
            Err(error) => panic!("{error}"),
        }
    }

    /// The game's version, recorded in save games: `.version(env!("CARGO_PKG_VERSION"))`.
    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }
}

impl PluginGroup for Z3dPlugins {
    fn build(self) -> PluginGroupBuilder {
        let mut plugins = DefaultPlugins
            .build()
            .add(safe_area::SafeAreaPlugin)
            .add(scene::SceneFilesPlugin)
            .add(z3d_physics::PhysicsPlugin { settings: self.settings.physics.clone() })
            .add(StartScene(self.settings.start_scene.clone()))
            .add(SeedRandom(self.settings.seed))
            // z3d reads game controllers itself (input/) and plays sounds itself (audio/):
            // Bevy's own controller and audio plugins aren't built in.
            .add(input::InputPlugin { config: self.settings.input().unwrap_or_default(), save_to: data::data_dir(&self.settings).map(|d| d.join("input.toml")) });
        // The look and quality presets (a look's own file is read once the game runs).
        let render = self.settings.render().unwrap_or_default();
        #[cfg(feature = "agent")]
        let adjust = !agent::headless();
        #[cfg(not(feature = "agent"))]
        let adjust = true;
        plugins = plugins.add(render::RenderPresetsPlugin { config: render, adjust });
        // Textures blend between their mipmaps and stay sharp at glancing angles (16x
        // anisotropic filtering); a look with `textures = "sharp"` sets its own sampling.
        plugins = plugins.set(bevy::image::ImagePlugin {
            default_sampler: bevy::image::ImageSamplerDescriptor { anisotropy_clamp: 16, ..bevy::image::ImageSamplerDescriptor::linear() },
        });
        plugins = plugins.add(text::TextPlugin { settings: self.settings.text.clone() });
        plugins = plugins.add(animation::AnimationPlugin);
        plugins = plugins.add(feel::FeelPlugin);
        plugins = plugins.add(particles::ParticlesPlugin);
        plugins = plugins.add(light2d::Lighting2dPlugin);
        #[cfg(feature = "vfx")]
        {
            plugins = plugins.add(vfx::VfxPlugin);
        }
        #[cfg(feature = "navigation")]
        if let Some(table) = &self.settings.navigation {
            let physics_2d = self.settings.physics.as_ref().is_some_and(|p| p.dimensions == 2);
            match navigation::NavConfig::from_table(table, physics_2d) {
                Ok(config) => plugins = plugins.add(navigation::NavigationPlugin { config }),
                Err(e) => error!("z3d.toml: {e}"),
            }
        }
        #[cfg(feature = "terrain")]
        {
            let table = self.settings.terrain.clone().unwrap_or_default();
            match terrain::TerrainConfig::from_table(&table) {
                Ok(config) => plugins = plugins.add(terrain::TerrainPlugin { config }),
                Err(e) => error!("z3d.toml: {e}"),
            }
        }
        #[cfg(feature = "cloth")]
        {
            let wind = match self.settings.wind.as_ref().map(cloth::Wind::from_table) {
                Some(Ok(wind)) => wind,
                Some(Err(e)) => {
                    error!("z3d.toml: {e}");
                    cloth::Wind::default()
                }
                None => cloth::Wind::default(),
            };
            // Runs without a window compute cloth on the CPU, so a playtest gives the same
            // result every time.
            #[cfg(feature = "agent")]
            let gpu = !agent::headless();
            #[cfg(not(feature = "agent"))]
            let gpu = true;
            plugins = plugins.add(cloth::ClothPlugin { wind, physics: self.settings.physics.is_some(), gpu });
        }
        // Characters dressed on Zetta 3D: their garments' cloth, by Zetta's own solver, and the
        // freedom painted on them read from their GLBs (`_CLOTH_FREEDOM` in the file: the glTF
        // reader names an attribute that starts with `_` without it).
        #[cfg(feature = "3d")]
        {
            plugins = plugins
                .set(bevy::gltf::GltfPlugin::default().add_custom_vertex_attribute("CLOTH_FREEDOM", outfit::ATTRIBUTE_CLOTH_FREEDOM))
                .add(outfit::OutfitPlugin);
        }
        plugins = plugins.add(saves::SavesPlugin {
            settings: self.settings.saves.clone(),
            dir: data::data_dir(&self.settings).map(|d| d.join("saves")),
            game_version: self.version.clone().unwrap_or_else(|| "unknown".into()),
            start_scene: self.settings.start_scene.clone(),
        });
        // Without a window (agents' headless runs) there's no one to hear: sounds play silently.
        plugins = plugins.add(audio::AudioPlugin {
            config: self.settings.audio().unwrap_or_default(),
            save_to: data::data_dir(&self.settings).map(|d| d.join("audio.toml")),
            silent: !adjust,
        });
        #[cfg(feature = "agent")]
        {
            plugins = plugins.add(agent::AgentPlugin);
            if agent::headless() {
                return agent::make_headless(plugins);
            }
        }
        #[cfg(target_os = "android")]
        {
            // Some phone graphics drivers (Imagination PowerVR, as in the Pixel 10) abort when
            // a shader carries wgpu's debug information, which marks it as written in WGSL.
            // Leaving that out only affects shader debugging tools.
            let mut wgpu_settings = bevy::render::settings::WgpuSettings::default();
            wgpu_settings.instance_flags.remove(bevy::render::settings::InstanceFlags::DEBUG);
            plugins = plugins
                .set(bevy::render::RenderPlugin { render_creation: wgpu_settings.into(), ..default() })
                .set(bevy::log::LogPlugin { fmt_layer: android::plain_log_layer, ..default() });
            android::route_output_to_log();
            if android::run_by_z3d() {
                plugins = plugins.add(android::ExitWhenRunByZ3d);
            }
        }
        #[cfg(target_os = "ios")]
        if std::env::var_os(RUN_BY_Z3D_VAR).is_some() {
            plugins = plugins
                .add(ExitWhenRunByZ3d)
                .set(bevy::log::LogPlugin { custom_layer: log_to_stderr, ..default() });
        }
        if let Some(window) = platform_window().or_else(|| desktop_window(&self.settings)) {
            plugins = plugins.set(WindowPlugin { primary_window: Some(window), ..default() });
        }
        // In a web browser, assets come from the server beside the page, and asking it for a
        // `.meta` file beside each one would cost a request (and a 404) per asset.
        #[cfg(target_arch = "wasm32")]
        return plugins.set(AssetPlugin { meta_check: bevy::asset::AssetMetaCheck::Never, ..default() });
        #[cfg(not(target_arch = "wasm32"))]
        match exported_assets_dir() {
            Some(dir) => plugins.set(AssetPlugin {
                file_path: dir.to_string_lossy().into_owned(),
                ..default()
            }),
            None => plugins,
        }
    }
}

/// Environment variable `z3d run` sets when it starts a game.
pub const RUN_BY_Z3D_VAR: &str = "Z3D_RUN";

/// Printed on its own line when a game started by `z3d run` on iPhone or iPad ends, with
/// the exit code after it. The Simulator doesn't pass exit codes on, so `z3d run` reads
/// this line instead (and doesn't show it).
pub const EXIT_CODE_MARKER: &str = "z3d:exit-code:";

/// Ends the game when it sends [`AppExit`], with its exit code, on iPhone and iPad.
///
/// iOS apps aren't allowed to quit themselves, so Bevy ignores `AppExit` there, and a
/// shipped game keeps doing so. When `z3d run` starts the game, ending it lets
/// development tools and tests see that the game finished and how.
#[cfg(target_os = "ios")]
struct ExitWhenRunByZ3d;

#[cfg(target_os = "ios")]
impl Plugin for ExitWhenRunByZ3d {
    fn build(&self, app: &mut App) {
        app.add_systems(Last, exit_on_app_exit);
    }
}

#[cfg(target_os = "ios")]
fn exit_on_app_exit(mut exits: MessageReader<AppExit>) {
    if let Some(exit) = exits.read().last() {
        let code = match exit {
            AppExit::Success => 0,
            AppExit::Error(code) => i32::from(code.get()),
        };
        use std::io::Write;
        let _ = std::io::stderr().flush();
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{EXIT_CODE_MARKER}{code}");
        let _ = out.flush();
        std::process::exit(code);
    }
}

/// On iPhone and iPad, Bevy sends its log only to the system log. When `z3d run` starts
/// the game, the log also goes to the game's output, where `z3d run` shows it, as on a
/// computer.
#[cfg(target_os = "ios")]
fn log_to_stderr(_app: &mut App) -> Option<bevy::log::BoxedLayer> {
    use bevy::log::tracing_subscriber::{Layer, filter::LevelFilter, filter::Targets, fmt};
    // winit's iOS backend reports the order of its own events every frame, and window
    // settings that don't apply to phones; that's noise in a game's output.
    let quiet = Targets::new()
        .with_default(LevelFilter::TRACE)
        .with_target("winit::platform_impl::ios", LevelFilter::ERROR);
    Some(fmt::layer().with_writer(std::io::stderr).with_ansi(false).with_filter(quiet).boxed())
}

/// The main window's settings where they differ from Bevy's desktop default.
///
/// On iPhone and iPad a game fills the screen: Bevy's default of a 1280×720 window
/// would leave part of the screen black and cut off the rest. The status bar and home
/// indicator are hidden, and a swipe up from the bottom edge needs a second swipe to
/// leave the game, so swipes during play don't close it by accident.
#[cfg(target_os = "ios")]
fn platform_window() -> Option<Window> {
    use bevy::window::{ScreenEdge, WindowMode};
    Some(Window {
        mode: WindowMode::BorderlessFullscreen(MonitorSelection::Primary),
        resizable: false,
        prefers_status_bar_hidden: true,
        prefers_home_indicator_hidden: true,
        preferred_screen_edges_deferring_system_gestures: ScreenEdge::Bottom,
        ..default()
    })
}

/// In a web browser the game draws into the page's `<canvas id="z3d">` (z3d's web export
/// writes it), filling the canvas's parent.
#[cfg(target_arch = "wasm32")]
fn platform_window() -> Option<Window> {
    Some(Window { canvas: Some("#z3d".into()), fit_canvas_to_parent: true, ..default() })
}

#[cfg(not(any(target_os = "ios", target_arch = "wasm32")))]
fn platform_window() -> Option<Window> {
    None
}

/// The main window on computers, from the `[window]` settings (Bevy's default when there
/// are none).
fn desktop_window(settings: &Settings) -> Option<Window> {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return None;
    }
    let title = settings.window_title();
    let size = settings.window.width.zip(settings.window.height);
    if title.is_none() && size.is_none() {
        return None;
    }
    let mut window = Window::default();
    if let Some(title) = title {
        window.title = title.to_string();
    }
    if let Some((width, height)) = size {
        window.resolution = bevy::window::WindowResolution::new(width, height);
    }
    Some(window)
}

/// The game's [`Random`]: seeded from `Z3D_SEED` (set by z3d's tools), else `seed` in the
/// settings, else the clock.
struct SeedRandom(Option<u64>);

impl Plugin for SeedRandom {
    fn build(&self, app: &mut App) {
        let seed = std::env::var("Z3D_SEED").ok().and_then(|s| s.parse().ok()).or(self.0);
        app.insert_resource(seed.map_or_else(Random::from_time, Random::new));
    }
}

/// Spawns the `start_scene` from the settings when the game starts. Its root entity has a
/// place and visibility (which the scene can change), as Bevy needs for its children to be
/// placed and shown.
struct StartScene(Option<String>);

/// The game's start scene, as z3d.toml names it.
#[derive(Resource, Clone, Debug, Default)]
pub struct StartScenePath(pub Option<String>);

/// The root of the scene the game opened: the start scene, or the one `z3d open` (or a
/// playtest's `scene`) opened in its place.
#[derive(Component, Clone, Debug)]
pub struct OpenScene(pub String);

/// Spawns a scene as the opened scene's root.
pub fn open_scene_root(commands: &mut Commands, assets: &AssetServer, path: &str) -> Entity {
    commands.spawn((OpenScene(path.to_string()), bevy::scene::ScenePatchInstance(assets.load(path.to_string())), Transform::default(), Visibility::default())).id()
}

impl Plugin for StartScene {
    fn build(&self, app: &mut App) {
        app.insert_resource(StartScenePath(self.0.clone()));
        if let Some(path) = self.0.clone() {
            app.add_systems(Startup, move |mut commands: Commands, assets: Res<AssetServer>| {
                open_scene_root(&mut commands, &assets, &path);
            });
        }
    }
}

/// Where an exported game's assets are, when that differs from Bevy's default of
/// `assets/` next to the program. `None` during development, where `z3d run` points
/// Bevy at the project folder.
fn exported_assets_dir() -> Option<std::path::PathBuf> {
    if std::env::var_os("BEVY_ASSET_ROOT").is_some() {
        return None;
    }
    mac_app_resources().or_else(ios_app_resources).map(|resources| resources.join("assets"))
}

/// The `<App>.app` folder when running from inside an iPhone or iPad app, where the
/// program sits directly in the app folder.
#[cfg(target_os = "ios")]
fn ios_app_resources() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.parent()?;
    (app.extension()? == "app" && app.join("Info.plist").is_file()).then(|| app.to_path_buf())
}

#[cfg(not(target_os = "ios"))]
fn ios_app_resources() -> Option<std::path::PathBuf> {
    None
}

/// `<App>.app/Contents/Resources` when running from inside a Mac app bundle, where the
/// program sits at `<App>.app/Contents/MacOS/<program>`.
#[cfg(target_os = "macos")]
fn mac_app_resources() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let macos_dir = exe.parent()?;
    let contents = macos_dir.parent()?;
    let is_bundle = macos_dir.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && contents.join("Info.plist").is_file();
    is_bundle.then(|| contents.join("Resources"))
}

#[cfg(not(target_os = "macos"))]
fn mac_app_resources() -> Option<std::path::PathBuf> {
    None
}
