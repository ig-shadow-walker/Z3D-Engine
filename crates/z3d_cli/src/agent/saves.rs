//! `z3d save`, `z3d load`, `z3d saves`: the running game's save games.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub enum Action {
    List,
    Save { slot: String },
    Load { slot: String },
    Show { slot: String },
    Delete { slot: String },
}

pub fn saves(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::List => ("z3d.saves", json!({})),
        Action::Save { slot } => ("z3d.save", json!({ "slot": slot })),
        Action::Load { slot } => ("z3d.load", json!({ "slot": slot })),
        Action::Show { slot } => ("z3d.saves_show", json!({ "slot": slot })),
        Action::Delete { slot } => ("z3d.saves_delete", json!({ "slot": slot })),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("saves");
        emit(event);
        return Ok(0);
    }
    if let Action::Show { .. } = action {
        print!("{}", result["text"].as_str().unwrap_or_default());
        return Ok(0);
    }
    if let Some(saved) = result["saved"].as_object() {
        println!("Saved in slot {} ({}).", text(&saved["slot"]), text(&saved["file"]));
    }
    if let Some(loaded) = result["loaded"].as_object() {
        println!("Loaded slot {}.", text(&loaded["slot"]));
        for warning in loaded["warnings"].as_array().into_iter().flatten() {
            println!("  skipped: {}", text(warning));
        }
    }
    if let Action::Delete { slot } = &action {
        println!("Deleted slot {slot}.");
    }
    list(&result);
    Ok(0)
}

fn text(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}

fn duration(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match (s / 3600, s % 3600 / 60, s % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

fn list(result: &Value) {
    let slots = result["slots"].as_array().cloned().unwrap_or_default();
    println!("Played {} so far. Saves in {}:", duration(result["playtime"].as_f64().unwrap_or(0.0)), text(&result["folder"]));
    if slots.is_empty() {
        println!("  none yet (z3d save <slot>).");
    }
    for slot in &slots {
        let label = slot["label"].as_str().filter(|l| !l.is_empty()).map(|l| format!("  \"{l}\"")).unwrap_or_default();
        println!(
            "  {:10} {} UTC, played {}, game {}{label}",
            text(&slot["slot"]),
            text(&slot["saved_at"]),
            duration(slot["playtime"].as_f64().unwrap_or(0.0)),
            text(&slot["game_version"])
        );
    }
}
