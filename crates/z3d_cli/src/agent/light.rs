//! `z3d light`: the running game's 2D lighting: lit cameras, lights, shadow shapes, the budget,
//! how lit a point is, and showing the light map alone.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub enum Action {
    Show,
    At { place: String },
    LightMap { show: bool },
    Ambient { color: String },
}

pub fn light(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let place = |text: &str| -> Value {
        let n: Vec<f64> = text.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if n.len() >= 2 && n.len() == text.split(',').count() { json!(n) } else { json!(text) }
    };
    let (method, params) = match &action {
        Action::Show => ("z3d.light", json!({})),
        Action::At { place: p } => ("z3d.light", json!({ "at": place(p) })),
        Action::LightMap { show } => ("z3d.light_set", json!({ "light_map": show })),
        Action::Ambient { color } => {
            let v: Vec<f64> = color.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if v.len() != 3 {
                return Err("The ambient light is r,g,b (0 to 1 each), such as 0.1,0.1,0.15.".into());
            }
            ("z3d.light_set", json!({ "ambient": v }))
        }
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("light");
        emit(event);
        return Ok(0);
    }
    if let Action::At { place } = &action {
        println!("At {place}: light level {} (colour {})", result["level"], result["color"]);
        return Ok(0);
    }
    let cameras = result["cameras"].as_array().cloned().unwrap_or_default();
    if cameras.is_empty() {
        println!("No camera is lit (add Lighting2d to a Camera2d).");
    }
    for c in &cameras {
        println!("{}  lit, ambient {}{}", s(&c["address"]), c["ambient"], if c["light_map"] == true { ", showing the light map alone" } else { "" });
    }
    for l in result["lights"].as_array().into_iter().flatten() {
        let cone = l["cone"].as_f64().unwrap_or(360.0);
        println!(
            "{}  light at {}: colour {} × {}, reach {}{}{}",
            s(&l["address"]),
            l["at"],
            l["color"],
            l["intensity"],
            l["radius"],
            if cone < 359.9 { format!(", a {cone}° cone") } else { String::new() },
            if l["shadows"] == false { ", no shadows" } else { "" }
        );
    }
    println!("{} shapes cast shadows.", result["shadow_shapes"]);
    if let Some(b) = result["budget"].as_object() {
        println!("Budget: light map at {} of the picture, up to {} lights.", b["resolution"], b["max_lights"]);
    }
    Ok(0)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}
