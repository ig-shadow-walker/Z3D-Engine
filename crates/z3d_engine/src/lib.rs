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

/// Marks the function that starts the game: `#[z3d_engine::main] pub fn main()`. Phones
/// load a game as a library rather than running it as a program, and this is how they
/// find where it starts. On computers it changes nothing.
pub use bevy::prelude::bevy_main as main;

#[cfg(target_os = "android")]
mod android;
mod safe_area;
pub use safe_area::SafeArea;

/// Everyday types for game code: Bevy's prelude plus the Z3D plugins.
pub mod prelude {
    pub use crate::{SafeArea, Z3dPlugins};
    pub use bevy::prelude::*;
}

/// Everything a Z3D game needs. Add it in place of Bevy's `DefaultPlugins`.
///
/// For now this is Bevy's default set. The Z3D plugins (the agent layer, presets,
/// physics backends and so on) are added here as they are built. Individual
/// plugins can be configured with `.set(...)`, as with `DefaultPlugins`.
///
/// In an exported game, assets are loaded from where the export put them: inside a Mac
/// app that's `Contents/Resources/assets`, inside an iPhone or iPad app it's `assets/`
/// in the app folder. Setting your own `AssetPlugin` with `.set(...)` replaces this.
///
/// On iPhone and iPad the game fills the screen. Every window gets a [`SafeArea`] saying
/// which edges are covered by the notch, rounded corners or home indicator.
pub struct Z3dPlugins;

impl PluginGroup for Z3dPlugins {
    fn build(self) -> PluginGroupBuilder {
        let mut plugins = DefaultPlugins.build().add(safe_area::SafeAreaPlugin);
        // Bevy's gamepad library has no iOS or Android support, and says so as an error at
        // startup. Game controllers on phones need each platform's own controller support.
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            plugins = plugins.disable::<bevy::gilrs::GilrsPlugin>();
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
        if let Some(window) = platform_window() {
            plugins = plugins.set(WindowPlugin { primary_window: Some(window), ..default() });
        }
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

#[cfg(not(target_os = "ios"))]
fn platform_window() -> Option<Window> {
    None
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
