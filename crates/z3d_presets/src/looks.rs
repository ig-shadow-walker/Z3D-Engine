//! Looks as files: the four built in (see [`PRESET_LOOKS`]) and a game's own, in
//! `assets/looks/<name>.look.toml`.
//!
//! A look file has render settings (any of [`crate::SETTINGS`], image effects, surface
//! lighting), values for single levels in `[mobile]`, `[handheld]`, `[desktop]` and `[high]`,
//! and can build on another look with `base`:
//!
//! ```toml
//! # assets/looks/noir.look.toml
//! name = "Noir"                      # what people see (default: the file's name)
//! about = "Black and white, inked."
//! base = "toon"                      # starts from the toon look (a built-in one or your own)
//! dimensions = 3                     # 2 for a 2D game's look (default: the base's, else 3)
//!
//! bloom = 0
//! effects = ["outline", "grade", "film_grain"]
//!
//! [effect.outline]
//! width = 3.0
//!
//! [effect.grade]
//! kind = "color_grade"
//! saturation = 0.0
//! contrast = 1.4
//!
//! [mobile]                           # what weaker devices drop
//! effect.film_grain.enabled = false
//! ```
//!
//! Each look's values go over its base's, level by level: the base's values, the base's for
//! the level, then this look's, then this look's for the level.

use std::collections::BTreeMap;

use crate::Level;

/// Where a game's looks are, in its `assets/` folder.
pub const LOOK_FOLDER: &str = "looks";

/// The end of a look file's name.
pub const LOOK_EXTENSION: &str = "look.toml";

/// Where the look called `name` is, in `assets/`.
pub fn look_path(name: &str) -> String {
    format!("{LOOK_FOLDER}/{name}.{LOOK_EXTENSION}")
}

/// The keys of a look file that aren't render settings.
pub const LOOK_KEYS: [&str; 4] = ["name", "about", "base", "dimensions"];

/// One look: its own values over its base's.
#[derive(Debug, Clone, PartialEq)]
pub struct LookDef {
    /// What it's called in `look = "..."`: the file's name without `.look.toml`.
    pub key: String,
    /// What people see (`name` in the file).
    pub name: Option<String>,
    pub about: Option<String>,
    /// The look it builds on.
    pub base: Option<String>,
    /// 2 or 3, when it says.
    pub dimensions: Option<u8>,
    /// Its render settings.
    pub values: toml::Table,
    /// Its settings for single levels.
    pub per_level: BTreeMap<Level, toml::Table>,
    /// Built into z3d (not a game's file).
    pub preset: bool,
}

impl LookDef {
    /// Reads a look file's text. `key` is its name (the file's, without `.look.toml`).
    pub fn parse(key: &str, text: &str) -> Result<LookDef, String> {
        check_key(key)?;
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
            let line = e.span().map(|span| text[..span.start].matches('\n').count() + 1);
            match line {
                Some(line) => format!("line {line}: {}", e.message()),
                None => e.message().to_string(),
            }
        })?;
        let mut look = LookDef {
            key: key.to_string(),
            name: None,
            about: None,
            base: None,
            dimensions: None,
            values: toml::Table::new(),
            per_level: BTreeMap::new(),
            preset: false,
        };
        for (name, value) in table {
            let text = |what: &str| value.as_str().map(str::to_string).ok_or_else(|| format!("`{name}` is {what}"));
            match name.as_str() {
                "name" => look.name = Some(text("a name in quotes")?),
                "about" => look.about = Some(text("text in quotes")?),
                "base" => {
                    let base = text("a look's name, such as \"toon\"")?;
                    if base == key {
                        return Err(format!("base = \"{base}\" is this look itself"));
                    }
                    look.base = Some(base);
                }
                "dimensions" => {
                    look.dimensions = match value.as_integer() {
                        Some(2) => Some(2),
                        Some(3) => Some(3),
                        _ => return Err("dimensions is 2 (a 2D game's look) or 3".into()),
                    }
                }
                level if Level::parse(level).is_some() => {
                    let values = value.as_table().ok_or_else(|| format!("[{level}] is a table of settings for that level"))?;
                    look.per_level.insert(Level::parse(level).expect("checked"), values.clone());
                }
                _ => {
                    look.values.insert(name, value);
                }
            }
        }
        Ok(look)
    }

    /// What people see: its `name`, else its key.
    pub fn title(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.key)
    }
}

/// Whether `key` can name a look (and its file): lowercase letters, digits, `-` and `_`.
pub fn check_key(key: &str) -> Result<(), String> {
    let fine = !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if fine { Ok(()) } else { Err(format!("`{key}` can't name a look: use lowercase letters, digits, - and _")) }
}

/// The looks a game can use: the built-in ones, and its own as they're read.
#[derive(Debug, Clone, PartialEq)]
pub struct Looks {
    looks: BTreeMap<String, LookDef>,
}

impl Default for Looks {
    fn default() -> Self {
        Looks::presets()
    }
}

impl Looks {
    /// The four built-in looks.
    pub fn presets() -> Looks {
        let looks = PRESET_LOOKS
            .iter()
            .map(|(key, text)| {
                let mut look = LookDef::parse(key, text).expect("z3d's own looks are valid");
                look.preset = true;
                (key.to_string(), look)
            })
            .collect();
        Looks { looks }
    }

    /// Adds (or replaces) a game's own look. Its name can't be a built-in look's.
    pub fn add(&mut self, look: LookDef) -> Result<(), String> {
        if self.looks.get(&look.key).is_some_and(|l| l.preset) {
            return Err(format!(
                "`{}` is a built-in look, so a file can't replace it: name yours differently, with base = \"{}\" to build on it",
                look.key, look.key
            ));
        }
        self.looks.insert(look.key.clone(), look);
        Ok(())
    }

    /// Reads a game's look file and adds it.
    pub fn add_file(&mut self, key: &str, text: &str) -> Result<(), String> {
        self.add(LookDef::parse(key, text)?)
    }

    pub fn get(&self, key: &str) -> Option<&LookDef> {
        self.looks.get(key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.looks.contains_key(key)
    }

    /// Every look, by name.
    pub fn iter(&self) -> impl Iterator<Item = &LookDef> {
        self.looks.values()
    }

    /// The look and every look it builds on, the first base first.
    pub fn chain(&self, key: &str) -> Result<Vec<LookDef>, String> {
        let mut chain: Vec<LookDef> = Vec::new();
        let mut next = Some(key.to_string());
        while let Some(key) = next {
            if chain.iter().any(|l| l.key == key) {
                let names: Vec<&str> = chain.iter().map(|l| l.key.as_str()).collect();
                return Err(format!("looks build on each other in a circle: {} → {key}", names.join(" → ")));
            }
            let look = self.looks.get(&key).ok_or_else(|| match chain.last() {
                Some(from) => format!("the {} look builds on `{key}` (base = \"{key}\"), and there's no such look: {}", from.key, self.missing(&key)),
                None => self.missing(&key),
            })?;
            next = look.base.clone();
            chain.push(look.clone());
        }
        chain.reverse();
        Ok(chain)
    }

    /// What to say when there's no look `key`.
    fn missing(&self, key: &str) -> String {
        let names: Vec<&str> = self.looks.keys().map(String::as_str).collect();
        format!(
            "`{key}` isn't a look. The looks are {}; a look of your own is a file, assets/{} (`z3d look new {key}`)",
            names.join(", "),
            look_path(key)
        )
    }
}

/// The built-in looks, as look files.
pub const PRESET_LOOKS: [(&str, &str); 4] = [
    (
        "pixel",
        r#"name = "Pixel art"
about = "Drawn at pixel.width × pixel.height and scaled up by whole pixels, with sharp textures and flat colours."
dimensions = 2
canvas = "pixel"
textures = "sharp"
anti_aliasing = "none"
tonemapping = "none"
hdr = false
bloom = 0.0
ambient_occlusion = "off"
render_scale = 1.0
shadows = { enabled = false }
"#,
    ),
    (
        "hd2d",
        r#"name = "Smooth 2D"
about = "Crisp 2D at the screen's resolution: smooth textures and MSAA."
dimensions = 2
anti_aliasing = "msaa4"
tonemapping = "none"
hdr = false
bloom = 0.0
ambient_occlusion = "off"
render_scale = 1.0
shadows = { enabled = false }

[mobile]
anti_aliasing = "fxaa"
"#,
    ),
    (
        "toon",
        r#"name = "Toon"
about = "Cel-shaded 3D: light in flat bands (toon.bands), with outlines."
dimensions = 3
shading = "toon"
anti_aliasing = "fxaa"
tonemapping = "none"
hdr = false
bloom = 0.0
ambient_occlusion = "off"
effects = ["outline"]
shadows = { filtering = "hard" }

[effect.outline]
width = 2.0

[mobile]
render_scale = { min = 0.6, max = 1.0 }
shadows = { map_size = 1024, cascades = 1, distance = 50.0 }

[handheld]
render_scale = { min = 0.7, max = 1.0 }
shadows = { map_size = 1024, cascades = 2, distance = 80.0 }

[high]
anti_aliasing = "msaa4"
shadows = { map_size = 4096 }
"#,
    ),
    (
        "realistic",
        r#"name = "Realistic"
about = "Physically based 3D: shadows, ambient occlusion, sharp SMAA edges, ACES colour, a touch of bloom."
dimensions = 3
# ACES keeps contrast and saturation (AgX, the base, keeps hues truer in very bright light but
# looks flatter); SMAA keeps the picture sharp and works with ambient occlusion (taa is smoother
# in motion but softer, msaa4 is as sharp but turns ambient occlusion off).
tonemapping = "aces"
anti_aliasing = "smaa"
bloom = 0.05

[mobile]
anti_aliasing = "fxaa"
ambient_occlusion = "off"
render_scale = { min = 0.5, max = 1.0 }
shadows = { map_size = 1024, cascades = 1, distance = 50.0, filtering = "hard" }

[handheld]
anti_aliasing = "smaa"
ambient_occlusion = "low"
render_scale = { min = 0.6, max = 1.0 }
shadows = { map_size = 2048, cascades = 2, distance = 80.0 }

[high]
ambient_occlusion = "ultra"
render_scale = { min = 0.8, max = 1.0 }
shadows = { map_size = 4096, distance = 250.0, contact = true }
"#,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_and_mistakes() {
        let mut looks = Looks::presets();
        looks.add_file("noir", "base = \"toon\"\nbloom = 0.1").unwrap();
        looks.add_file("noir-hd", "base = \"noir\"").unwrap();
        let chain = looks.chain("noir-hd").unwrap();
        assert_eq!(chain.iter().map(|l| l.key.as_str()).collect::<Vec<_>>(), ["toon", "noir", "noir-hd"]);
        assert_eq!(looks.chain("realistic").unwrap().len(), 1);

        assert!(looks.add_file("toon", "bloom = 1").unwrap_err().contains("built-in"));
        assert!(looks.chain("nope").unwrap_err().contains("z3d look new nope"));
        looks.add_file("a", "base = \"b\"").unwrap();
        looks.add_file("b", "base = \"a\"").unwrap();
        assert!(looks.chain("a").unwrap_err().contains("circle"));
        looks.add_file("orphan", "base = \"gone\"").unwrap();
        assert!(looks.chain("orphan").unwrap_err().contains("builds on `gone`"));
        assert!(LookDef::parse("x", "dimensions = 4").unwrap_err().contains("2"));
        assert!(LookDef::parse("x", "bloom = \n").unwrap_err().starts_with("line 1"));
        assert!(LookDef::parse("Big", "").is_err(), "lowercase names");
    }
}
