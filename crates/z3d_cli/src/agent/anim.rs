//! `z3d anim`: the running game's animators (state machines, clips, params, events), tweens
//! and IK, and driving animators: setting params, triggering, going to a state.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub enum Action {
    Show { entity: Option<String> },
    Set { entity: String, param: String, value: String },
    Trigger { entity: String, param: String },
    Go { entity: String, state: String, layer: String, fade: f32 },
    Speed { entity: String, speed: f32 },
}

pub fn anim(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::Show { entity } => ("z3d.anim", entity.as_ref().map_or(json!({}), |e| json!({ "entity": e }))),
        Action::Set { entity, param, value } => {
            let v: f64 = match value.as_str() {
                "true" => 1.0,
                "false" => 0.0,
                v => v.parse().map_err(|_| format!("{value} isn't a number or true/false"))?,
            };
            ("z3d.anim_set", json!({ "entity": entity, "set": { param.clone(): v } }))
        }
        Action::Trigger { entity, param } => ("z3d.anim_set", json!({ "entity": entity, "trigger": param })),
        Action::Go { entity, state, layer, fade } => ("z3d.anim_set", json!({ "entity": entity, "state": state, "layer": layer, "fade": fade })),
        Action::Speed { entity, speed } => ("z3d.anim_set", json!({ "entity": entity, "speed": speed })),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("anim");
        emit(event);
        return Ok(0);
    }
    print(&result);
    Ok(0)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}

fn print(result: &Value) {
    let animators = result["animators"].as_array().cloned().unwrap_or_default();
    let tweens = result["tweens"].as_array().cloned().unwrap_or_default();
    let ik = result["ik"].as_array().cloned().unwrap_or_default();
    if animators.is_empty() && tweens.is_empty() && ik.is_empty() {
        println!("Nothing is animated (no Animator, Tween or IK).");
        return;
    }
    for a in &animators {
        let source = if a["file"].as_str().is_some_and(|f| !f.is_empty()) { s(&a["file"]) } else { format!("{} playing {}", s(&a["model"]), s(&a["play"])) };
        println!("{}  ({source}{})", s(&a["address"]), if a["speed"].as_f64() == Some(1.0) { String::new() } else { format!(", speed {}", a["speed"]) });
        if let Some(error) = a["error"].as_str() {
            println!("  can't play: {error}");
            continue;
        }
        if a["ready"] != true {
            println!("  loading");
            continue;
        }
        let params: Vec<String> = a["params"].as_object().into_iter().flatten().map(|(k, v)| format!("{k} = {v}")).collect();
        if !params.is_empty() {
            println!("  params: {}", params.join(", "));
        }
        for layer in a["layers"].as_array().into_iter().flatten() {
            let fading: Vec<String> = layer["fading"].as_array().into_iter().flatten().map(s).collect();
            let clips: Vec<String> = layer["clips"].as_array().into_iter().flatten().map(|c| format!("{} {:.0}%", s(&c["clip"]), c["weight"].as_f64().unwrap_or(0.0) * 100.0)).collect();
            println!(
                "  {}: {} ({:.2} through){}{}{}",
                s(&layer["name"]),
                s(&layer["state"]),
                layer["time"].as_f64().unwrap_or(0.0),
                if fading.is_empty() { String::new() } else { format!(", from {}", fading.join(", ")) },
                if layer["name"] == "base" { String::new() } else { format!(", weight {}", layer["weight"]) },
                if clips.is_empty() { String::new() } else { format!(": {}", clips.join(", ")) },
            );
        }
        for w in a["warnings"].as_array().into_iter().flatten() {
            println!("  warning: {}", s(w));
        }
        let events: Vec<String> = a["events"].as_array().into_iter().flatten().map(s).collect();
        if !events.is_empty() {
            println!("  latest events: {}", events.join(", "));
        }
        let clips: Vec<String> = a["clips"].as_array().into_iter().flatten().map(s).collect();
        println!("  clips: {}", clips.join(", "));
    }
    for t in &tweens {
        let state = match (t["error"].as_str(), t["done"] == true) {
            (Some(e), _) => format!("can't run: {e}"),
            (None, true) => "done".into(),
            (None, false) => {
                // A repeating tween counts its passes: where it is in this one, and which.
                let progress = t["progress"].as_f64().unwrap_or(0.0);
                if progress > 1.0 {
                    format!("{:.0}% of pass {} ({})", progress.fract() * 100.0, progress.floor() as u64 + 1, s(&t["repeat"]))
                } else {
                    format!("{:.0}% ({})", progress * 100.0, s(&t["repeat"]))
                }
            }
        };
        println!("{}  tween {} → {}: {state}", s(&t["address"]), s(&t["field"]), s(&t["to"]));
    }
    for i in &ik {
        let target = if i["target"].as_str().is_some_and(|t| !t.is_empty()) { s(&i["target"]) } else { i["point"].to_string() };
        println!("{}  {} {} → {} (weight {})", s(&i["address"]), s(&i["kind"]), s(&i["bone"]), target, i["weight"]);
    }
}
