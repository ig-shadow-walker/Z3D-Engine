//! Where a game keeps what players make: their own bindings now, and save games. One folder
//! per game, in each platform's place for it:
//!
//! - macOS: `~/Library/Application Support/<bundle id>`
//! - Windows: `%APPDATA%\<bundle id>`
//! - Linux: `$XDG_DATA_HOME/<bundle id>` (`~/.local/share/<bundle id>`)
//! - iPhone and iPad: the app's own `Library/Application Support`
//! - Android: the app's own internal storage
//!
//! Games z3d runs while being made (`z3d run`) keep it in the project's `.z3d/data`
//! (`Z3D_DATA_DIR`), so testing never touches a player's files.

use std::path::PathBuf;

/// Set by `z3d run`: the folder to use instead.
pub const DATA_DIR_VAR: &str = "Z3D_DATA_DIR";

/// The game's data folder (not created until something is written).
pub fn data_dir(settings: &crate::Settings) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DATA_DIR_VAR) {
        return Some(PathBuf::from(dir));
    }
    let name = settings.app.bundle_id.clone().or_else(|| settings.app.display_name.clone()).unwrap_or_else(|| "z3d-game".into());
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    #[cfg(target_os = "android")]
    {
        let _ = (name, home);
        bevy::android::ANDROID_APP.get().and_then(|app| app.internal_data_path())
    }
    #[cfg(target_os = "ios")]
    {
        let _ = name;
        home().map(|h| h.join("Library").join("Application Support"))
    }
    #[cfg(target_os = "macos")]
    {
        home().map(|h| h.join("Library").join("Application Support").join(name))
    }
    // Web browsers have no folders for the game (saves and settings stay for this session).
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (name, home);
        None
    }
    #[cfg(windows)]
    {
        let _ = home;
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(name))
    }
    #[cfg(all(unix, not(any(target_os = "android", target_os = "ios", target_os = "macos"))))]
    {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join(".local").join("share"))).map(|d| d.join(name))
    }
}
