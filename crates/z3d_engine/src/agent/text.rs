//! `z3d text`: the game's fonts, and how each text in it was laid out.
//!
//! `z3d.text` (`{ "entity": "<address>" }` for one) → the fonts `[text]` names and whether
//! they loaded, whether the device's fonts fill in and word lists are built in, then every
//! text: its words, the fonts that drew them (the game's files, Bevy's built-in font or the
//! device's), the characters no font had (they show as boxes or nothing), and whether its
//! lines break between any two characters for want of word lists.

use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use bevy::text::{ComputedTextBlock, Font, TextSpan};
use parley::PositionedLayoutItem;
use serde_json::{Value, json};
use skrifa::{FontRef, MetadataProvider, string::StringId};

use crate::text::GameFonts;

fn err(message: impl ToString) -> BrpError {
    BrpError::internal(message)
}

/// `z3d.text`.
pub fn text(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let only = match params.as_ref().and_then(|p| p.get("entity")).and_then(Value::as_str) {
        Some(address) => Some(crate::scene::text::find_entity(world, address).map_err(err)?),
        None => None,
    };
    let fonts = fonts(world);
    let names = FontNames::new(world);

    let mut blocks = world.query::<(Entity, &ComputedTextBlock)>();
    let mut found = Vec::new();
    for (entity, block) in blocks.iter(world) {
        if only.is_some_and(|o| o != entity) {
            continue;
        }
        // The text as laid out: its parts, one after another.
        let text: String = block.entities().iter().filter_map(|part| words_of(world, part.entity)).collect();
        let mut used: Vec<String> = Vec::new();
        let mut missing: Vec<char> = Vec::new();
        for line in block.buffer().lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else { continue };
                let run = glyphs.run();
                let name = names.name(&run.font().data, run.font().index);
                if !used.contains(&name) {
                    used.push(name);
                }
                for cluster in run.clusters() {
                    if cluster.glyphs().any(|g| g.id == 0) {
                        let chars = text.get(cluster.text_range()).unwrap_or_default().chars();
                        for c in chars.filter(|c| !c.is_whitespace() && !c.is_control()) {
                            if !missing.contains(&c) {
                                missing.push(c);
                            }
                        }
                    }
                }
            }
        }
        let unspaced = text.chars().any(written_without_spaces);
        found.push((entity, text, used, missing, unspaced));
    }
    if let Some(entity) = only
        && found.is_empty()
    {
        return Err(err(format!("{} isn't text (it has no laid-out text: Text, Text2d)", super::address_of(world, entity))));
    }
    let complex_scripts = cfg!(feature = "complex_scripts");
    let mut found: Vec<_> = found.into_iter().map(|(entity, text, used, missing, unspaced)| (super::address_of(world, entity), text, used, missing, unspaced)).collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let texts: Vec<Value> = found
        .into_iter()
        .map(|(address, text, used, missing, unspaced)| {
            json!({
                "address": address,
                "text": text,
                "fonts": used,
                "missing": missing.iter().map(|c| format!("{c} (U+{:04X})", *c as u32)).collect::<Vec<_>>(),
                "breaks_between_characters": unspaced && !complex_scripts,
            })
        })
        .collect();
    Ok(json!({ "fonts": fonts, "complex_scripts": complex_scripts, "texts": texts }))
}

/// A text part's own words.
fn words_of(world: &World, entity: Entity) -> Option<String> {
    if let Some(text) = world.get::<Text>(entity) {
        return Some(text.0.clone());
    }
    if let Some(text) = world.get::<Text2d>(entity) {
        return Some(text.0.clone());
    }
    world.get::<TextSpan>(entity).map(|t| t.0.clone())
}

/// Scripts written without spaces between words: lines in them break only where word lists
/// say (with complex_scripts), else between any two characters.
fn written_without_spaces(c: char) -> bool {
    matches!(c as u32,
        0x0E00..=0x0EFF   // Thai, Lao
        | 0x1000..=0x109F // Myanmar
        | 0x1780..=0x17FF // Khmer
        | 0x3040..=0x30FF // Hiragana, Katakana
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF) // Han
}

/// `[text]`'s fonts and how they did.
fn fonts(world: &World) -> Value {
    let Some(game) = world.get_resource::<GameFonts>() else { return json!(null) };
    let assets = world.resource::<Assets<Font>>();
    let failed = |file: &str| game.failed.iter().find(|(f, _)| f == file).map(|(_, e)| e.clone());
    let file = |(file, handle): &(String, Handle<Font>)| {
        json!({ "file": file, "loaded": assets.contains(handle), "error": failed(file) })
    };
    json!({
        "main": if game.main.is_empty() { json!("Bevy's built-in font (Fira Mono)") } else { json!(game.main.iter().map(file).collect::<Vec<_>>()) },
        "fallbacks": game.fallbacks.iter().map(|(name, _, files)| json!({ "for": name, "files": files.iter().map(file).collect::<Vec<_>>() })).collect::<Vec<_>>(),
        "system_fonts": game.system_fonts,
    })
}

/// Names fonts by what they are: the game's file, Bevy's built-in font, or the device's font
/// family.
struct FontNames {
    files: Vec<(u64, String)>,
    builtin: Option<u64>,
}

impl FontNames {
    fn new(world: &World) -> Self {
        let assets = world.resource::<Assets<Font>>();
        let mut files = Vec::new();
        if let Some(game) = world.get_resource::<GameFonts>() {
            for (file, handle) in game.main.iter().chain(game.fallbacks.iter().flat_map(|(_, _, files)| files)) {
                if let Some(font) = assets.get(handle) {
                    files.push((font.data.id(), file.clone()));
                }
            }
        }
        // Bevy's built-in font sits at the default handle (unless the game's main font took its place).
        let builtin = assets.get(AssetId::<Font>::default()).map(|f| f.data.id());
        FontNames { files, builtin }
    }

    fn name(&self, data: &fontique::Blob<u8>, index: u32) -> String {
        if let Some((_, file)) = self.files.iter().find(|(id, _)| *id == data.id()) {
            return file.clone();
        }
        if self.builtin == Some(data.id()) {
            return "Bevy's built-in font (Fira Mono)".into();
        }
        let family = FontRef::from_index(data.data(), index).ok().and_then(|font| {
            let name = |id| font.localized_strings(id).english_or_first().map(|s| s.to_string());
            name(StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| name(StringId::FAMILY_NAME))
        });
        format!("{} (the device's)", family.unwrap_or_else(|| "a font".into()))
    }
}
