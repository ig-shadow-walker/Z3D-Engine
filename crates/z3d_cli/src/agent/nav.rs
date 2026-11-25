//! `z3d nav`: the running game's navigation: its meshes, its agents and their paths; sending
//! agents places; paths between places; drawing the mesh over the game.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub enum Action {
    Show { entity: Option<String> },
    Draw { show: bool },
    Go { entity: String, to: Option<String> },
    Path { from: String, to: String, kind: Option<String> },
}

/// A place given on the command line: an entity's address, or x,y,z.
fn place(text: &str) -> Value {
    let numbers: Vec<f64> = text.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    if (numbers.len() == 2 || numbers.len() == 3) && numbers.len() == text.split(',').count() {
        json!(numbers)
    } else {
        json!(text)
    }
}

pub fn nav(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::Show { entity } => ("z3d.nav", entity.as_ref().map_or(json!({}), |e| json!({ "entity": e }))),
        Action::Draw { show } => ("z3d.nav_set", json!({ "show": show })),
        Action::Go { entity, to } => ("z3d.nav_set", json!({ "entity": entity, "to": to.as_deref().map(place) })),
        Action::Path { from, to, kind } => ("z3d.nav_set", json!({ "path": { "from": place(from), "to": place(to), "kind": kind } })),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("nav");
        emit(event);
        return Ok(0);
    }
    if let Action::Path { from, to, .. } = &action {
        if result["found"] != true {
            println!("No path from {from} to {to}: one or both aren't on the mesh.");
        } else {
            let points: Vec<String> = result["points"].as_array().into_iter().flatten().map(|p| p.to_string()).collect();
            println!(
                "{} from {from} to {to}: {} long, {} points: {}",
                if result["complete"] == true { "A path" } else { "Only part of the way" },
                result["length"],
                points.len(),
                points.join(" → ")
            );
        }
        return Ok(0);
    }
    print(&result);
    Ok(0)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}

fn print(r: &Value) {
    let state = if r["built"] == true { "built".to_string() } else { format!("building ({} tiles to go)", r["building"]) };
    println!("Navigation ({}D, cell {}, tiles of {} cells): {state}{}", r["dimensions"], r["cell"], r["tile"], if r["shown"] == true { ", drawn over the game" } else { "" });
    for k in r["kinds"].as_array().into_iter().flatten() {
        println!("  {}: radius {}, height {}, climb {}, slope {}°: {} tiles, {} polygons", s(&k["name"]), k["radius"], k["height"], k["climb"], k["slope"], k["tiles"], k["polygons"]);
    }
    let areas: Vec<String> = r["areas"].as_array().into_iter().flatten().map(|a| format!("{} (cost {})", s(&a["name"]), a["cost"])).collect();
    if !areas.is_empty() {
        println!("  areas: {}", areas.join(", "));
    }
    for p in r["problems"].as_array().into_iter().flatten() {
        println!("  problem: {}", s(p));
    }
    for a in r["agents"].as_array().into_iter().flatten() {
        let target = if a["target"].is_null() { "nowhere".into() } else { a["target"].to_string() };
        println!("{}  ({}) {} at {} → {}, {} left, speed {}{}", s(&a["address"]), s(&a["kind"]), s(&a["state"]), a["at"], target, a["distance"], a["speed"], if a["partial"] == true { ", only part of the way" } else { "" });
    }
}
