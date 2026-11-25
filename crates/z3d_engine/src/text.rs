//! The game's fonts, from `z3d.toml`'s `[text]`:
//!
//! ```toml
//! [text]
//! # The font of all text that doesn't name its own (instead of the built-in one): a file in
//! # assets/, or a list of one family's files (regular, bold, italic, ...).
//! font = ["fonts/Inter-Regular.ttf", "fonts/Inter-Bold.ttf"]
//! # Fonts for scripts the main font doesn't have, tried before the device's own: by script
//! # (its name or ISO 15924 code), and "Emoji".
//! fallbacks = { Arabic = "fonts/NotoSansArabic.ttf", Jpan = "fonts/NotoSansJP.ttf" }
//! # Use the device's fonts for characters the game's fonts don't have (default true). Off,
//! # text looks the same on every device, and characters no game font has don't show.
//! system_fonts = true
//! # Break lines between words in Chinese, Japanese, Thai, Khmer, Lao and Burmese, which are
//! # written without spaces, using word lists built into the game (default false: lines in them
//! # break between any two characters, and the game is about 3 MB smaller).
//! complex_scripts = false
//! ```
//!
//! Text lays out with Parley (Bevy's text): shaping, right-to-left and mixed directions, and
//! colour emoji. A character the font asked for doesn't have comes from the fallbacks for its
//! script, then the device's fonts.

use std::collections::BTreeMap;

use bevy::prelude::*;
use bevy::text::{Font, FontCx, TextFont, detect_text_needs_rerender, load_font_assets_into_font_collection};
use fontique::{Collection, CollectionOptions, FallbackKey, FamilyId, FontInfoOverride, GenericFamily, Script, ScriptExt};
use serde::Deserialize;

/// `[text]` in z3d.toml.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TextSettings {
    /// The main font: one file, or the files of one family.
    pub font: Option<Files>,
    /// Fonts for scripts (by name or ISO 15924 code) and "Emoji".
    pub fallbacks: BTreeMap<String, Files>,
    /// Use the device's fonts for what the game's fonts don't have.
    pub system_fonts: bool,
    /// Word lists for line breaks in scripts written without spaces (a build feature: z3d
    /// turns on `complex_scripts` for it).
    pub complex_scripts: bool,
}

impl Default for TextSettings {
    fn default() -> Self {
        TextSettings { font: None, fallbacks: BTreeMap::new(), system_fonts: true, complex_scripts: false }
    }
}

/// One font file, or several.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum Files {
    One(String),
    Many(Vec<String>),
}

impl Files {
    pub fn list(&self) -> Vec<&str> {
        match self {
            Files::One(file) => vec![file.as_str()],
            Files::Many(files) => files.iter().map(String::as_str).collect(),
        }
    }
}

impl TextSettings {
    /// Checks the scripts are ones there are and files are named.
    pub fn check(&self) -> Result<(), String> {
        if self.font.as_ref().is_some_and(|f| f.list().is_empty()) {
            return Err("[text] font: name a font file (in assets/)".into());
        }
        for (name, files) in &self.fallbacks {
            fallback_key(name).map_err(|e| format!("[text] fallbacks: {e}"))?;
            if files.list().is_empty() {
                return Err(format!("[text] fallbacks: {name}: name a font file (in assets/)"));
            }
        }
        Ok(())
    }

    /// Every font file named, for checking they're there.
    pub fn files(&self) -> Vec<&str> {
        self.font.iter().chain(self.fallbacks.values()).flat_map(Files::list).collect()
    }
}

/// What a fallback is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FallbackFor {
    Script(Script),
    Emoji,
}

/// Common script names and their ISO 15924 codes.
const SCRIPT_NAMES: &[(&str, &str)] = &[
    ("Arabic", "Arab"),
    ("Armenian", "Armn"),
    ("Bengali", "Beng"),
    ("Chinese", "Hani"),
    ("Cyrillic", "Cyrl"),
    ("Devanagari", "Deva"),
    ("Ethiopic", "Ethi"),
    ("Georgian", "Geor"),
    ("Greek", "Grek"),
    ("Gujarati", "Gujr"),
    ("Gurmukhi", "Guru"),
    ("Han", "Hani"),
    ("Hangul", "Hang"),
    ("Hebrew", "Hebr"),
    ("Hiragana", "Hira"),
    ("Japanese", "Jpan"),
    ("Kannada", "Knda"),
    ("Katakana", "Kana"),
    ("Khmer", "Khmr"),
    ("Korean", "Kore"),
    ("Lao", "Laoo"),
    ("Latin", "Latn"),
    ("Malayalam", "Mlym"),
    ("Myanmar", "Mymr"),
    ("Sinhala", "Sinh"),
    ("Tamil", "Taml"),
    ("Telugu", "Telu"),
    ("Thai", "Thai"),
    ("Tibetan", "Tibt"),
];

/// The scripts a fallback is for: "Japanese" and "Korean" are more than one (their kana and
/// hangul, and the Chinese characters they use).
pub fn fallback_key(name: &str) -> Result<Vec<FallbackFor>, String> {
    if name.eq_ignore_ascii_case("emoji") {
        return Ok(vec![FallbackFor::Emoji]);
    }
    let code = SCRIPT_NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, c)| c.to_string()).unwrap_or_else(|| {
        let mut code = name.to_ascii_lowercase();
        if let Some(first) = code.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        code
    });
    let codes: &[&str] = match code.as_str() {
        "Jpan" => &["Hira", "Kana", "Hani"],
        "Kore" => &["Hang", "Hani"],
        code => &[code],
    };
    let known = |code: &str| Script::parse(code).ok().filter(|script| Script::all_samples().iter().any(|(s, _)| s == script));
    codes
        .iter()
        .map(|code| known(code).map(FallbackFor::Script))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| format!("`{name}` isn't a script: use its name (Arabic, Japanese, ...) or ISO 15924 code (Arab, Jpan, ...), or Emoji"))
}

/// The family name the main font is registered under.
const MAIN_FAMILY: &str = "z3d main font";

/// The game's font files, and where they're at.
#[derive(Resource, Default)]
pub struct GameFonts {
    pub main: Vec<(String, Handle<Font>)>,
    pub fallbacks: Vec<(String, Vec<FallbackFor>, Vec<(String, Handle<Font>)>)>,
    pub system_fonts: bool,
    /// Files that didn't load, with why.
    pub failed: Vec<(String, String)>,
}

pub struct TextPlugin {
    pub settings: TextSettings,
}

impl Plugin for TextPlugin {
    fn build(&self, app: &mut App) {
        let settings = self.settings.clone();
        app.insert_resource(GameFonts { system_fonts: settings.system_fonts, ..default() })
            .add_systems(PreStartup, move |assets: Res<AssetServer>, mut fonts: ResMut<GameFonts>| {
                let load = |file: &str| (file.to_string(), assets.load::<Font>(file.to_string()));
                fonts.main = settings.font.iter().flat_map(Files::list).map(load).collect();
                fonts.fallbacks = settings
                    .fallbacks
                    .iter()
                    .filter_map(|(name, files)| Some((name.clone(), fallback_key(name).ok()?, files.list().into_iter().map(load).collect())))
                    .collect();
            })
            .add_systems(PostUpdate, use_game_fonts.after(load_font_assets_into_font_collection).before(detect_text_needs_rerender));
    }

    fn finish(&self, app: &mut App) {
        // Without the device's fonts: a collection that never looks at them.
        if !self.settings.system_fonts
            && let Some(mut cx) = app.world_mut().get_resource_mut::<FontCx>()
        {
            cx.collection = Collection::new(CollectionOptions { shared: false, system_fonts: false });
        }
    }
}

/// Registers the game's fonts with the text layout once they've loaded (and again if Bevy
/// builds its collection again), points text with no font of its own at the main font, and
/// puts each script's fonts first in its fallbacks.
fn use_game_fonts(mut fonts: ResMut<Assets<Font>>, mut cx: ResMut<FontCx>, mut game: ResMut<GameFonts>, assets: Res<AssetServer>, mut texts: Query<&mut TextFont>) {
    let mut changed = false;
    let mut failed = Vec::new();
    let mut loaded = |files: &[(String, Handle<Font>)], fonts: &Assets<Font>| -> Option<Vec<fontique::Blob<u8>>> {
        let mut blobs = Vec::new();
        for (file, handle) in files {
            match fonts.get(handle) {
                Some(font) => blobs.push(font.data.clone()),
                None => {
                    if let Some(bevy::asset::LoadState::Failed(error)) = assets.get_load_state(handle) {
                        failed.push((file.clone(), error.to_string()));
                    }
                    return None;
                }
            }
        }
        Some(blobs)
    };

    // The main font, under one family name, so all its weights and styles are found.
    if !game.main.is_empty()
        && let Some(blobs) = loaded(&game.main, &fonts)
    {
        if cx.collection.family_id(MAIN_FAMILY).is_none() {
            for blob in blobs {
                cx.collection.register_fonts(blob, Some(FontInfoOverride { family_name: Some(MAIN_FAMILY), ..default() }));
            }
        }
        // Text with no font of its own uses Bevy's default font, which is found by its alias.
        if let Some(default) = fonts.get_mut_untracked(AssetId::<Font>::default())
            && default.alias != MAIN_FAMILY
        {
            default.alias = MAIN_FAMILY.to_string();
            changed = true;
        }
    }

    // Fallbacks: the game's first, then the device's.
    let fallbacks = std::mem::take(&mut game.fallbacks);
    for (name, keys, files) in &fallbacks {
        let Some(blobs) = loaded(files, &fonts) else { continue };
        let family = format!("z3d fallback {name}");
        let id = match cx.collection.family_id(&family) {
            Some(id) => id,
            None => {
                for blob in blobs {
                    cx.collection.register_fonts(blob, Some(FontInfoOverride { family_name: Some(&family), ..default() }));
                }
                let Some(id) = cx.collection.family_id(&family) else { continue };
                id
            }
        };
        for key in keys {
            changed |= put_first(&mut cx.collection, *key, id);
        }
    }
    game.fallbacks = fallbacks;

    for failure in failed {
        if !game.failed.contains(&failure) {
            error!("z3d.toml [text]: the font {} didn't load: {}", failure.0, failure.1);
            game.failed.push(failure);
        }
    }
    if changed {
        for mut text in &mut texts {
            text.set_changed();
        }
    }
}

/// Puts `family` first in the fallbacks for `key`, keeping the rest. Whether it changed.
fn put_first(collection: &mut Collection, key: FallbackFor, family: FamilyId) -> bool {
    match key {
        FallbackFor::Emoji => {
            let now: Vec<FamilyId> = collection.generic_families(GenericFamily::Emoji).collect();
            if now.first() == Some(&family) {
                return false;
            }
            let rest = now.into_iter().filter(|f| *f != family);
            collection.set_generic_families(GenericFamily::Emoji, std::iter::once(family).chain(rest).collect::<Vec<_>>().into_iter());
        }
        FallbackFor::Script(script) => {
            let key = FallbackKey::new(script, None);
            let now: Vec<FamilyId> = collection.fallback_families(key).collect();
            if now.first() == Some(&family) {
                return false;
            }
            let rest = now.into_iter().filter(|f| *f != family);
            collection.set_fallbacks(key, std::iter::once(family).chain(rest).collect::<Vec<_>>().into_iter());
        }
    }
    true
}
