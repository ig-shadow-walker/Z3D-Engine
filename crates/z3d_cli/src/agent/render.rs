//! `z3d render`: the running game's look, budget, level and render settings, and changing
//! them while it runs.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

/// What `z3d render` was asked to do.
pub enum Action {
    Show,
    Set { path: String, value: String },
    Reset { path: String },
    Level { level: String },
}

pub fn render(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::Show => ("z3d.render", json!({})),
        Action::Set { path, value } => ("z3d.render_set", json!({ "path": path, "value": value })),
        Action::Reset { path } => ("z3d.render_set", json!({ "reset": path })),
        Action::Level { level } => ("z3d.render_set", json!({ "level": level })),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("render");
        emit(event);
        return Ok(0);
    }
    let text = |v: &Value| v.as_str().unwrap_or("?").to_string();
    // A change: just what it is now (`z3d render` shows every setting).
    let changed = match &action {
        Action::Set { path, .. } | Action::Reset { path } => Some(path.as_str()),
        _ => None,
    };
    if let Some(path) = changed {
        let settings = result["settings"].as_array().cloned().unwrap_or_default();
        let setting = settings.iter().find(|s| s["path"].as_str() == Some(path));
        // An effect's value: from the effects' list.
        let effect_value = path.strip_prefix("effect.").and_then(|rest| rest.split_once('.')).and_then(|(name, value)| {
            let effects = result["effects"].as_array()?;
            let effect = effects.iter().find(|e| e["name"].as_str() == Some(name))?;
            effect["values"][value]["value"].as_str().map(str::to_string)
        });
        match (setting, effect_value) {
            (Some(setting), _) => println!("{path} = {} ({})", text(&setting["value"]), setting["source"].as_str().unwrap_or("")),
            (None, Some(value)) => println!("{path} = {value} (changed while running)"),
            (None, None) => println!("{path} changed (no effect in the look's effects list uses it now)"),
        }
        return Ok(0);
    }
    if let Action::Level { .. } = action {
        println!("Level {} (this platform's budget: {})", text(&result["level"]), text(&result["budget"]));
        return Ok(0);
    }
    println!("Look {}, level {} (this platform's budget: {})", text(&result["look"]), text(&result["level"]), text(&result["budget"]));
    println!(
        "Render scale {}%, adjustment {}{}",
        (result["render_scale"].as_f64().unwrap_or(1.0) * 100.0).round(),
        text(&result["adjusting"]),
        result["frame_ms"].as_f64().map(|f| format!(", {f:.1} ms a frame")).unwrap_or_default()
    );
    println!("Frame rate: {}", text(&result["frame_rate"]["pacing"]));
    match result["slow_because"].as_str() {
        Some("gpu") => println!("Frames were last slow because of the GPU: the adjustment lowered the render scale (then the level)."),
        Some("render") => println!("Frames were last slow because of the render thread: the adjustment lowered the level (the render scale wouldn't help)."),
        Some("update") => println!("Frames were last slow because of the game's own update: the adjustment left quality alone (it wouldn't help)."),
        _ => {}
    }
    let settings = result["settings"].as_array().cloned().unwrap_or_default();
    let width = settings.iter().map(|s| text(&s["path"]).len()).max().unwrap_or(0);
    let value_width = settings.iter().map(|s| text(&s["value"]).len()).max().unwrap_or(0).min(40);
    for setting in &settings {
        let mark = if setting["fixed"] == json!(true) { "*" } else { " " };
        println!(
            "{mark} {:width$}  {:value_width$}  {}",
            text(&setting["path"]),
            text(&setting["value"]),
            setting["source"].as_str().unwrap_or("")
        );
    }
    eprintln!("* the game fixed it (the runtime adjustment leaves it alone). Change one: z3d render set <setting> <value>; drop a change: z3d render reset <setting>.");
    Ok(0)
}
