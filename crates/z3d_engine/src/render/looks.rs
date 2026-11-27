//! A game's own looks and their shaders, read from `assets/`: look files
//! (`assets/looks/<name>.look.toml`, see [`z3d_presets::looks`]) and the WGSL files their image
//! effects and surface lighting name. They're assets, so exported games take them along and
//! `z3d run` reloads them when they change: the look in use follows at once.
//!
//! The look a game starts with is z3d.toml's `[render] look`; [`RenderPresets::switch_look`]
//! changes it while the game runs. Until a look's file is read, the game keeps the look it had
//! (at the start, the base settings every look builds on).

use std::collections::{HashMap, HashSet};

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoadFailedEvent, AssetLoader, LoadContext};
use bevy::prelude::*;
use z3d_presets::Looks;

use super::RenderPresets;

/// The text of a look file or a look's shader file.
#[derive(Asset, TypePath, Debug, Clone)]
pub struct LookText(pub String);

/// Reads look files (`.look.toml`), and shader files when asked for a [`LookText`].
#[derive(Default, TypePath)]
pub struct LookTextLoader;

impl AssetLoader for LookTextLoader {
    type Asset = LookText;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), _: &mut LoadContext<'_>) -> Result<LookText, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        String::from_utf8(bytes).map(LookText).map_err(|e| std::io::Error::other(e.to_string()))
    }

    fn extensions(&self) -> &[&str] {
        &["look.toml"]
    }
}

/// The looks the game has: the built-in ones and its own files, as they're read.
#[derive(Resource, Default)]
pub struct LookFiles {
    /// Every look read so far.
    pub library: Looks,
    /// The game's look files being read or read, by look name.
    handles: HashMap<String, Handle<LookText>>,
    /// Look files that couldn't be read or have a mistake, with what's wrong.
    pub errors: HashMap<String, String>,
    /// How many times a look file has been read: goes up with every change.
    pub reads: u64,
}

impl LookFiles {
    /// Whether a look and the looks it builds on are all read (or failed).
    fn settled(&self, key: &str) -> bool {
        let mut next = Some(key.to_string());
        let mut seen = HashSet::new();
        while let Some(key) = next {
            if !seen.insert(key.clone()) || self.errors.contains_key(&key) {
                return true;
            }
            match self.library.get(&key) {
                Some(look) => next = look.base.clone(),
                None => return false,
            }
        }
        true
    }

    /// Starts reading the look files `key` needs that aren't read yet.
    fn request(&mut self, key: &str, assets: &AssetServer) {
        let mut next = Some(key.to_string());
        let mut seen = HashSet::new();
        while let Some(key) = next {
            if !seen.insert(key.clone()) {
                return;
            }
            match self.library.get(&key) {
                Some(look) => next = look.base.clone(),
                None => {
                    if !self.handles.contains_key(&key) && !self.errors.contains_key(&key) {
                        self.handles.insert(key.clone(), assets.load::<LookText>(z3d_presets::looks::look_path(&key)));
                    }
                    return;
                }
            }
        }
    }

    fn key_of(&self, id: AssetId<LookText>) -> Option<String> {
        self.handles.iter().find(|(_, h)| h.id() == id).map(|(k, _)| k.clone())
    }
}

/// The shader files the look's effects and surface lighting name, by path in `assets/`.
#[derive(Resource, Default)]
pub struct ShaderFiles {
    handles: HashMap<String, Handle<LookText>>,
    /// Goes up whenever a file is read again, so users of the text know to redo their work.
    versions: HashMap<String, u64>,
    /// Files that couldn't be read.
    pub missing: HashMap<String, String>,
}

impl ShaderFiles {
    /// The file's text once read (it's asked for the first time it's wanted).
    pub fn text<'a>(&mut self, path: &str, assets: &AssetServer, texts: &'a Assets<LookText>) -> Option<&'a str> {
        let handle = self.handles.entry(path.to_string()).or_insert_with(|| assets.load::<LookText>(path.to_string()));
        texts.get(handle.id()).map(|t| t.0.as_str())
    }

    /// How many times the file has been read: a change means its text changed.
    pub fn version(&self, path: &str) -> u64 {
        self.versions.get(path).copied().unwrap_or(0)
    }

    fn path_of(&self, id: AssetId<LookText>) -> Option<String> {
        self.handles.iter().find(|(_, h)| h.id() == id).map(|(k, _)| k.clone())
    }
}

pub struct LookFilesPlugin;

impl Plugin for LookFilesPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<LookText>()
            .register_asset_loader(LookTextLoader)
            .init_resource::<LookFiles>()
            .init_resource::<ShaderFiles>()
            .add_systems(PreUpdate, read_look_files);
    }
}

/// Reads the look files the game's look (or the one it's switching to) needs, puts them in
/// the library, and gives them to the render settings: once at the start, again whenever a
/// file changes.
#[allow(clippy::too_many_arguments)]
fn read_look_files(
    mut files: ResMut<LookFiles>,
    mut shaders: ResMut<ShaderFiles>,
    mut presets: ResMut<RenderPresets>,
    assets: Res<AssetServer>,
    texts: Res<Assets<LookText>>,
    mut events: MessageReader<AssetEvent<LookText>>,
    mut failed: MessageReader<AssetLoadFailedEvent<LookText>>,
    mut last_error: Local<Option<String>>,
) {
    let mut changed = false;
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id }) = *event else { continue };
        if let Some(key) = files.key_of(id) {
            let Some(text) = texts.get(id) else { continue };
            let path = format!("looks/{key}.look.toml");
            files.reads += 1;
            match files.library.add_file(&key, &text.0) {
                Ok(()) => {
                    files.errors.remove(&key);
                    crate::scene::report_file_loaded(&path);
                }
                Err(error) => {
                    error!("assets/{path}: {error}");
                    let line = error.strip_prefix("line ").and_then(|rest| rest.split(':').next()).and_then(|n| n.parse().ok());
                    crate::scene::report_file_error(&path, line, None, &error);
                    files.errors.insert(key, error);
                }
            }
            changed = true;
        } else if let Some(path) = shaders.path_of(id) {
            *shaders.versions.entry(path.clone()).or_default() += 1;
            shaders.missing.remove(&path);
        }
    }
    for event in failed.read() {
        let id = event.id;
        if let Some(key) = files.key_of(id) {
            let message = format!("there's no look `{key}`: no file assets/looks/{key}.look.toml ({})", event.error);
            error!("{message}");
            crate::scene::report_file_error(&format!("looks/{key}.look.toml"), None, None, &message);
            files.errors.insert(key, message);
            changed = true;
        } else if let Some(path) = shaders.path_of(id) {
            let message = format!("assets/{path} couldn't be read: {}", event.error);
            error!("{message}");
            crate::scene::report_file_error(&path, None, None, &message);
            shaders.missing.insert(path, message);
        }
    }

    // The look in use, and the one asked for.
    let current = presets.look_name().to_string();
    files.request(&current, &assets);
    if let Some(wanted) = presets.pending_look().map(str::to_string) {
        files.request(&wanted, &assets);
        if files.settled(&wanted)
            && let Err(error) = presets.finish_switch(&files.library)
        {
            error!("Switching to the {wanted} look: {error}");
        }
        return;
    }
    // The look in use: read for the first time, or one of the files changed.
    if (changed || !presets.has_look()) && files.settled(&current) {
        match presets.use_looks(&files.library) {
            Ok(()) => *last_error = None,
            Err(error) if last_error.as_deref() != Some(error.as_str()) => {
                error!("The {current} look: {error}");
                if files.library.contains(&current) {
                    crate::scene::report_file_error(&format!("looks/{current}.look.toml"), None, None, &error);
                }
                *last_error = Some(error);
            }
            Err(_) => {}
        }
    }
}
