//! `z3d text`: the running game's fonts, and how each text was laid out: the fonts that drew
//! it and the characters no font had.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub fn text(entity: Option<String>, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let params = match &entity {
        Some(address) => json!({ "entity": address }),
        None => json!({}),
    };
    let result = session.call("z3d.text", Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("text");
        emit(event);
        return Ok(0);
    }
    let fonts = &result["fonts"];
    let files = |list: &Value| -> String {
        list.as_array()
            .into_iter()
            .flatten()
            .map(|f| match (f["loaded"].as_bool(), f["error"].as_str()) {
                (_, Some(error)) => format!("{} (didn't load: {error})", s(&f["file"])),
                (Some(false), None) => format!("{} (loading)", s(&f["file"])),
                _ => s(&f["file"]),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let main = if fonts["main"].is_string() { s(&fonts["main"]) } else { files(&fonts["main"]) };
    println!("Main font: {main}");
    for fallback in fonts["fallbacks"].as_array().into_iter().flatten() {
        println!("  for {}: {}", s(&fallback["for"]), files(&fallback["files"]));
    }
    println!(
        "The device's fonts {}. Word lists for line breaks {}.",
        if fonts["system_fonts"].as_bool() == Some(false) { "are off" } else { "fill in what the game's fonts don't have" },
        if result["complex_scripts"].as_bool() == Some(true) { "are built in" } else { "aren't built in ([text] complex_scripts)" }
    );
    let texts = result["texts"].as_array().cloned().unwrap_or_default();
    if texts.is_empty() {
        println!("\nNo text on screen.");
    }
    for text in &texts {
        println!("\n{}  \"{}\"", s(&text["address"]), s(&text["text"]).replace('\n', "\\n"));
        let used: Vec<String> = text["fonts"].as_array().into_iter().flatten().map(s).collect();
        println!("  drawn with: {}", if used.is_empty() { "nothing yet".into() } else { used.join(", ") });
        let missing: Vec<String> = text["missing"].as_array().into_iter().flatten().map(s).collect();
        if !missing.is_empty() {
            println!("  no font has: {} (add a font for them in [text] fallbacks)", missing.join(", "));
        }
        if text["breaks_between_characters"].as_bool() == Some(true) {
            println!("  its lines break between any two characters: it's in a script written without spaces ([text] complex_scripts = true breaks them between words)");
        }
    }
    Ok(0)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}
