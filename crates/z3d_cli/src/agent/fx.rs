//! `z3d fx`: the running game's particle effects (particles alive, CPU or GPU, the budget),
//! playing, stopping, bursting and restarting them; and copying a starter effect into the game
//! as a file to change.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::{Project, Result};
use crate::run::emit;

pub enum Action {
    Show { entity: Option<String> },
    Play { entity: String, play: bool },
    Burst { entity: String, count: u32 },
    Restart { entity: String },
    Speed { entity: String, speed: f32 },
    Copy { preset: String, to: Option<String> },
}

pub fn fx(action: Action, json: bool) -> Result<u8> {
    if let Action::Copy { preset, to } = &action {
        return copy(preset, to.as_deref(), json);
    }
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::Show { entity } => ("z3d.fx", entity.as_ref().map_or(json!({}), |e| json!({ "entity": e }))),
        Action::Play { entity, play } => ("z3d.fx_set", json!({ "entity": entity, "play": play })),
        Action::Burst { entity, count } => ("z3d.fx_set", json!({ "entity": entity, "burst": count })),
        Action::Restart { entity } => ("z3d.fx_set", json!({ "entity": entity, "restart": true })),
        Action::Speed { entity, speed } => ("z3d.fx_set", json!({ "entity": entity, "speed": speed })),
        Action::Copy { .. } => unreachable!(),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("fx");
        emit(event);
        return Ok(0);
    }
    print(&result);
    Ok(0)
}

/// Writes a starter effect's whole file into the game, to change.
fn copy(preset: &str, to: Option<&str>, json: bool) -> Result<u8> {
    let Some((_, text)) = z3d_presets::PARTICLE_PRESETS.iter().find(|(n, _)| *n == preset) else {
        let names: Vec<&str> = z3d_presets::PARTICLE_PRESETS.iter().map(|(n, _)| *n).collect();
        return Err(format!("There's no starter effect `{preset}`; they're {}.", names.join(", ")));
    };
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    let project = Project::find(&cwd)?;
    let path = to.map(String::from).unwrap_or_else(|| format!("fx/{preset}.fx.toml"));
    let file = project.dir.join("assets").join(&path);
    if file.exists() {
        return Err(format!("assets/{path} is there already."));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    }
    let body = format!("# The `{preset}` starter effect, to change as you like (see z3d_engine::particles::def).\n{}", text.trim_start());
    std::fs::write(&file, body).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    if json {
        emit(json!({ "event": "fx_copied", "file": format!("assets/{path}") }));
    } else {
        println!("Wrote assets/{path}. Use it with Particles {{ file: \"{path}\" }}.");
    }
    Ok(0)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}

fn print(result: &Value) {
    let effects = result["effects"].as_array().cloned().unwrap_or_default();
    if effects.is_empty() {
        println!("No particle effects (Particles {{ file: \"preset:fire\" }} adds one; starter effects: {}).", result["presets"].as_array().into_iter().flatten().map(s).collect::<Vec<_>>().join(", "));
    }
    for e in &effects {
        let kind = format!("{} {}", if e["gpu"] == true { "GPU" } else { "CPU" }, if e["two_d"] == true { "2D" } else { "3D" });
        print!("{}  ({}", s(&e["address"]), s(&e["file"]));
        if let Some(error) = e["error"].as_str() {
            println!(")\n  can't play: {error}");
            continue;
        }
        if e["ready"] != true {
            println!(")\n  loading");
            continue;
        }
        println!(", {kind})");
        let state = if e["playing"] == false {
            "stopped"
        } else if e["emitting"] == true {
            "emitting"
        } else {
            "not emitting"
        };
        println!(
            "  {} alive of {}{}, {state}, {:.2} s{}",
            e["alive"],
            e["capacity"],
            if e["gpu"] == true { " (about)" } else { "" },
            e["time"].as_f64().unwrap_or(0.0),
            if e["limited"] == true { ", held back by the budget" } else { "" }
        );
        if e["collisions"].as_u64().unwrap_or(0) > 0 {
            println!("  {} collisions", e["collisions"]);
        }
    }
    if let Some(budget) = result["budget"].as_object() {
        println!("Budget: CPU {} of {}, GPU {} of {}.", result["alive"]["cpu"], s(&budget["cpu"]), result["alive"]["gpu"], s(&budget["gpu"]));
    }
}
