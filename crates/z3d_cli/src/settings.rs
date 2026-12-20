//! The game's settings file, `z3d.toml`, as z3d reads it: for exports, and to check it
//! before every build. The engine reads the same file (`z3d_engine::Settings`); the two
//! must accept the same settings.

use std::fs;

use serde::Deserialize;

use crate::engine::{Project, Result};

pub const FILE: &str = "z3d.toml";

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub start_scene: Option<String>,
    pub seed: Option<u64>,
    pub app: AppSettings,
    pub window: WindowSettings,
    pub mobile: MobileSettings,
    pub physics: Option<crate::physics::PhysicsSettings>,
    /// The look, budgets and render settings, checked with the engine's own rules.
    pub render: Option<toml::Table>,
    /// The game's actions and players: the game checks them when it starts (the key names
    /// come from its engine).
    pub input: Option<toml::Table>,
    /// Volumes and mixer groups: the game checks them when it starts.
    pub audio: Option<toml::Table>,
    /// Save games: the game checks them when it starts.
    pub saves: Option<toml::Table>,
    /// The game's fonts: the game checks them when it starts; `z3d check`, that the files are there.
    pub text: Option<toml::Table>,
    /// Navigation meshes and agents: the game checks it when it starts; z3d builds Recast in.
    pub navigation: Option<toml::Table>,
    /// Terrain: the game checks it when it starts; z3d builds the terrain feature in.
    pub terrain: Option<toml::Table>,
    /// Cloth: z3d builds the cloth feature in when the table is there.
    pub cloth: Option<toml::Table>,
    /// The wind (cloth feels it): the game checks it when it starts.
    pub wind: Option<toml::Table>,
    /// How exported games are built.
    pub export: ExportSettings,
    /// The packs the game uses (see packs.rs).
    pub packs: Option<toml::Table>,
    /// The looks the game can use: the built-in ones and its files in assets/looks/ (not
    /// in z3d.toml; read with it).
    #[serde(skip)]
    pub looks: z3d_presets::Looks,
}

/// `[export]`: how exported games are built.
#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct ExportSettings {
    /// Which of Bevy's types exported games keep registered for reflection (see
    /// `reflection.rs`): "used" (the default: a game about a fifth smaller) or "all".
    pub reflection: Reflection,
    /// More of Bevy's types to keep (type names), for code that finds types by name in ways
    /// z3d can't see.
    pub keep_types: Vec<String>,
}

#[derive(Deserialize, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Reflection {
    #[default]
    Used,
    All,
}

impl Settings {
    /// The font files `[text]` names (in assets/).
    pub fn font_files(&self) -> Vec<String> {
        let Some(text) = &self.text else { return Vec::new() };
        let files = |value: &toml::Value| -> Vec<String> {
            match value {
                toml::Value::String(file) => vec![file.clone()],
                toml::Value::Array(list) => list.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                _ => Vec::new(),
            }
        };
        let mut found: Vec<String> = text.get("font").map(files).unwrap_or_default();
        if let Some(fallbacks) = text.get("fallbacks").and_then(toml::Value::as_table) {
            found.extend(fallbacks.values().flat_map(files));
        }
        found
    }
}

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct AppSettings {
    pub display_name: Option<String>,
    pub bundle_id: Option<String>,
}

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct WindowSettings {
    pub title: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct MobileSettings {
    pub orientation: Option<String>,
}

impl Settings {
    /// Reads the game's `z3d.toml` (no file means default settings), and checks it: every
    /// setting is one z3d knows, and the start scene exists.
    pub fn read(project: &Project) -> Result<Self> {
        let path = project.dir.join(FILE);
        let Ok(text) = fs::read_to_string(&path) else {
            return Ok(Settings::default());
        };
        let mut settings: Settings = toml::from_str(&text).map_err(|e| {
            // toml's message starts with the line and column.
            format!("{}: {}", path.display(), e.to_string().trim_end())
        })?;
        if let Some(scene) = &settings.start_scene {
            let file = project.dir.join("assets").join(scene);
            if !file.is_file() {
                return Err(format!(
                    "{}: start_scene is \"{scene}\", but there's no {} . Scene files go in the game's assets/ folder.",
                    path.display(),
                    file.display()
                ));
            }
        }
        if let Some(physics) = &settings.physics {
            physics.check().map_err(|e| format!("{}: {e}", path.display()))?;
        }
        settings.looks = crate::looks::read_looks(&project.dir)?;
        settings.render_config().map_err(|e| format!("{}: {e}", path.display()))?;
        // Checked here so mistakes show in `z3d check`, not only when exporting. The same id
        // is used on every platform, so it must suit Android's stricter rules too.
        if let Some(id) = &settings.app.bundle_id {
            crate::export::check_bundle_id(id).map_err(|e| format!("{}: {e}", path.display()))?;
            crate::android::package::android_package(id).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if let Some(orientation) = &settings.mobile.orientation {
            crate::export::Orientation::parse(orientation).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if let (Some(w), Some(h)) = (settings.window.width, settings.window.height)
            && (w == 0 || h == 0)
        {
            return Err(format!("{}: the window's width and height must be more than 0.", path.display()));
        }
        Ok(settings)
    }

    /// The game's render settings (the default look when there's no `[render]`), with its
    /// look found among the built-in ones and its own files.
    pub fn render_config(&self) -> std::result::Result<z3d_presets::RenderConfig, String> {
        match &self.render {
            Some(table) => z3d_presets::RenderConfig::from_table(table, &self.looks),
            None => Ok(z3d_presets::RenderConfig::default()),
        }
    }
}
