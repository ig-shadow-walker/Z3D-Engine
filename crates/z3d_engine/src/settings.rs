//! The game's settings, from `z3d.toml` in the game's folder:
//!
//! ```toml
//! start_scene = "scenes/main.bsn"   # spawned when the game starts
//! seed = 7                          # the same random numbers each run (default: new ones)
//!
//! [app]
//! display_name = "My Game"          # the name people see
//! bundle_id = "com.yourstudio.my-game"
//!
//! [window]                          # computers only; phones fill the screen
//! title = "My Game"                 # default: display_name
//! width = 1280
//! height = 720
//!
//! [mobile]
//! orientation = "any"               # "landscape", "portrait" or "any"
//!
//! [physics]                         # no physics engine without it
//! engine = "jolt"                   # 3D: "jolt" (the default) or "physx"; 2D: "rapier"
//! dimensions = 3                    # 2 or 3
//! gravity = [0.0, -9.81, 0.0]       # default: 9.81 m/s² down
//! steps_per_second = 60
//! length_unit = 1.0                 # game units in a metre (2D games in pixels: about 100)
//!
//! [render]                          # the look, budgets and quality (see z3d_presets)
//! look = "realistic"                # "pixel", "hd2d", "toon", "realistic", or the game's own
//!                                   # (assets/looks/<name>.look.toml)
//! raytracing = true                 # raytraced lighting where the GPU can (3D looks with
//!                                   # standard lighting, such as realistic)
//! budgets = { windows = "high" }    # default: phones "mobile", computers "desktop"
//! bloom = 0                         # any setting, for every level
//!
//! [render.mobile]                   # settings for one level only
//! shadows.map_size = 2048
//!
//! [input.actions]                   # the game's actions (see crate::input)
//! jump = ["Space", "gamepad:South"]
//! move = ["WASD", "gamepad:LeftStick"]
//!
//! [text]                            # the game's fonts (see crate::text)
//! font = "fonts/Inter.ttf"          # default: Bevy's built-in font
//! fallbacks = { Arabic = "fonts/NotoSansArabic.ttf" }
//! system_fonts = true               # the device's fonts for what the game's don't have
//! ```
//!
//! The game compiles the file in (`Z3dPlugins::new(include_str!("../z3d.toml"))`), so it
//! needs no file at run time on any platform. `z3d` reads the same file when exporting, and
//! checks it before every build.

use serde::Deserialize;

#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// The scene file spawned when the game starts, in `assets/`.
    pub start_scene: Option<String>,
    /// The seed for the game's random numbers ([`crate::Random`]); a new one each run when
    /// not set.
    pub seed: Option<u64>,
    pub app: AppSettings,
    pub window: WindowSettings,
    pub mobile: MobileSettings,
    /// The physics engine and its settings (see [`z3d_physics::PhysicsSettings`]).
    pub physics: Option<z3d_physics::PhysicsSettings>,
    /// The look, budgets and render settings (see [`z3d_presets`]); read by [`Settings::render`].
    render: Option<toml::Table>,
    /// The game's actions and players (see [`crate::input`]); read by [`Settings::input`].
    input: Option<toml::Table>,
    /// Volumes and mixer groups (see [`crate::audio`]); read by [`Settings::audio`].
    audio: Option<toml::Table>,
    /// Save games (see [`crate::saves`]).
    pub saves: crate::saves::SavesSettings,
    /// The game's fonts (see [`crate::text`]).
    pub text: crate::text::TextSettings,
    /// Navigation meshes and agents (see `crate::navigation`; z3d builds it in when this is there).
    pub navigation: Option<toml::Table>,
    /// Terrain (see `crate::terrain`; z3d builds it in when this is there).
    pub terrain: Option<toml::Table>,
    /// Cloth (see `crate::cloth`; z3d builds it in when this is there). The table is empty
    /// for now: each cloth's own file says how it behaves.
    pub cloth: Option<toml::Table>,
    /// The wind (see `crate::cloth::Wind`).
    pub wind: Option<toml::Table>,
    /// How z3d builds exported games (z3d reads it; the game doesn't need it).
    pub export: Option<toml::Table>,
    /// The packs the game uses (z3d reads it; each pack's plugin is in the game's src/packs.rs).
    pub packs: Option<toml::Table>,
}

#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AppSettings {
    pub display_name: Option<String>,
    pub bundle_id: Option<String>,
}

#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindowSettings {
    pub title: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MobileSettings {
    pub orientation: Option<String>,
}

impl Settings {
    /// Reads `z3d.toml`'s text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: Settings = toml::from_str(text).map_err(|e| format!("z3d.toml: {e}"))?;
        if let Some(physics) = &settings.physics {
            physics.check().map_err(|e| format!("z3d.toml: {e}"))?;
        }
        settings.render().map_err(|e| format!("z3d.toml: {e}"))?;
        settings.input().map_err(|e| format!("z3d.toml: {e}"))?;
        settings.audio().map_err(|e| format!("z3d.toml: {e}"))?;
        settings.text.check().map_err(|e| format!("z3d.toml: {e}"))?;
        #[cfg(feature = "navigation")]
        if let Some(table) = &settings.navigation {
            let physics_2d = settings.physics.as_ref().is_some_and(|p| p.dimensions == 2);
            crate::navigation::NavConfig::from_table(table, physics_2d).map_err(|e| format!("z3d.toml: {e}"))?;
        }
        #[cfg(feature = "terrain")]
        if let Some(table) = &settings.terrain {
            crate::terrain::TerrainConfig::from_table(table).map_err(|e| format!("z3d.toml: {e}"))?;
        }
        #[cfg(feature = "cloth")]
        {
            if let Some(key) = settings.cloth.as_ref().and_then(|t| t.keys().next()) {
                return Err(format!("z3d.toml: [cloth] has no setting named `{key}` (each cloth's own .cloth.toml says how it behaves)"));
            }
            if let Some(table) = &settings.wind {
                crate::cloth::Wind::from_table(table).map_err(|e| format!("z3d.toml: {e}"))?;
            }
        }
        Ok(settings)
    }

    /// The game's volumes and mixer groups (the defaults when `z3d.toml` has no `[audio]`).
    pub fn audio(&self) -> Result<crate::audio::AudioConfig, String> {
        match &self.audio {
            Some(table) => crate::audio::AudioConfig::from_table(table),
            None => Ok(crate::audio::AudioConfig::default()),
        }
    }

    /// The game's actions and players (none when `z3d.toml` has no `[input]`).
    pub fn input(&self) -> Result<crate::input::InputConfig, String> {
        match &self.input {
            Some(table) => crate::input::InputConfig::from_table(table),
            None => Ok(crate::input::InputConfig { players: 1, ..Default::default() }),
        }
    }

    /// The game's render settings: its look, budgets and own values (the default look,
    /// realistic, when `z3d.toml` has no `[render]`). A look of the game's own is checked
    /// once its file is read, when the game runs (`z3d check` checks it before).
    pub fn render(&self) -> Result<z3d_presets::RenderConfig, String> {
        match &self.render {
            Some(table) => z3d_presets::RenderConfig::read(table),
            None => Ok(z3d_presets::RenderConfig::default()),
        }
    }

    /// The main window's title: the window's own, otherwise the game's name.
    pub fn window_title(&self) -> Option<&str> {
        self.window.title.as_deref().or(self.app.display_name.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_setting_and_refuses_misspelled_ones() {
        let settings = Settings::parse(
            "start_scene = \"scenes/main.bsn\"\n[app]\ndisplay_name = \"Cube\"\n[window]\nwidth = 800\nheight = 600\n[mobile]\norientation = \"portrait\"\n",
        )
        .unwrap();
        assert_eq!(settings.start_scene.as_deref(), Some("scenes/main.bsn"));
        assert_eq!(settings.window_title(), Some("Cube"));
        assert_eq!((settings.window.width, settings.window.height), (Some(800), Some(600)));
        assert_eq!(Settings::parse("").unwrap(), Settings::default());
        let error = Settings::parse("start_scen = \"x\"").unwrap_err();
        assert!(error.contains("start_scen") && error.contains("start_scene"), "{error}");
    }
}
