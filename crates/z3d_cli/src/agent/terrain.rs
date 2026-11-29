//! `z3d terrain`'s live commands: the running game's terrain, looked at, sculpted and painted
//! with brushes, undone and saved (the engine's `z3d.terrain` and `z3d.terrain_set`). The
//! commands on the terrain's files alone are in `crate::terrain`.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub enum Action {
    Show,
    At { place: String },
    /// A brush stroke: the tool, its points and the settings (as `z3d.terrain_set` takes them).
    Edit { tool: String, points: Vec<String>, settings: serde_json::Map<String, Value> },
    /// Instances added (or removed) with a round brush: the points and settings.
    Instances { points: Vec<String>, settings: serde_json::Map<String, Value> },
    Undo,
    Redo,
    Save,
    Region { add: bool, place: String },
}

/// A place given on the command line: x,z or x,y,z, or an entity's address.
pub fn place(text: &str) -> Value {
    let numbers: Vec<f64> = text.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    if (numbers.len() == 2 || numbers.len() == 3) && numbers.len() == text.split(',').count() {
        json!(numbers)
    } else {
        json!(text)
    }
}

/// `source` picks the terrain by its folder in assets/ (`terrain/hills`); default: the first.
pub fn terrain(action: Action, source: Option<String>, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let mut params = match &action {
        Action::Show => json!({}),
        Action::At { place: p } => json!({ "at": place(p) }),
        Action::Edit { tool, points, settings } => {
            let mut edit = Value::Object(settings.clone());
            edit["tool"] = json!(tool);
            edit["points"] = json!(points.iter().map(|p| place(p)).collect::<Vec<_>>());
            json!({ "edit": edit })
        }
        Action::Instances { points, settings } => {
            let mut request = Value::Object(settings.clone());
            request["points"] = json!(points.iter().map(|p| place(p)).collect::<Vec<_>>());
            json!({ "instances": request })
        }
        Action::Undo => json!({ "undo": true }),
        Action::Redo => json!({ "redo": true }),
        Action::Save => json!({ "save": true }),
        Action::Region { add, place: p } => json!({ "region": { if *add { "add" } else { "remove" }: place(p) } }),
    };
    if let Some(source) = &source {
        params["source"] = json!(source);
    }
    let method = if matches!(action, Action::Show | Action::At { .. }) { "z3d.terrain" } else { "z3d.terrain_set" };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("terrain");
        emit(event);
        return Ok(0);
    }
    match &action {
        Action::Show | Action::Region { .. } => print_summary(&result),
        Action::At { .. } => print_point(&result),
        Action::Edit { .. } => {
            let regions = result["regions"].as_array().map_or(0, Vec::len);
            if result["changed"] != true {
                println!("Nothing changed: the brush didn't reach the terrain, or the slope or texture filter left nothing to change.");
            } else {
                let added: Vec<String> = result["added"].as_array().into_iter().flatten().map(s).collect();
                println!(
                    "{}: {} dab{} over {regions} region{}{}{}.",
                    s(&result["tool"]),
                    result["dabs"],
                    if result["dabs"] == 1 { "" } else { "s" },
                    if regions == 1 { "" } else { "s" },
                    if added.is_empty() { String::new() } else { format!(" (added {})", added.join(", ")) },
                    match (&result["height"], &result["gradient"]) {
                        (Value::Number(h), _) => format!(", to {h} m"),
                        (_, Value::Array(g)) => format!(", from {} to {}", g[0], g[1]),
                        _ => String::new(),
                    }
                );
            }
            print_point(&result["point"]);
            println!("Heights now {} to {} m. Undo: {} step{}. Unsaved until `z3d terrain save`.", result["height_range"][0], result["height_range"][1], result["undo"], if result["undo"] == 1 { "" } else { "s" });
        }
        Action::Instances { .. } => {
            let mesh = result["mesh"].as_str().map_or("every mesh".to_string(), str::to_string);
            if result["erase"] == true {
                println!("Removed {} instances ({mesh}, {} dabs); {} instances in all. Undo: {}. Unsaved until `z3d terrain save`.", result["removed"], result["dabs"], result["total"], result["undo"]);
            } else {
                println!("Added {} instances ({mesh}, {} dabs); {} instances in all. Undo: {}. Unsaved until `z3d terrain save`.", result["added"], result["dabs"], result["total"], result["undo"]);
            }
        }
        Action::Undo | Action::Redo => println!("Done ({}). Undo: {}, redo: {}. Heights {} to {} m.", s(&result["done"]), result["undo"], result["redo"], result["height_range"][0], result["height_range"][1]),
        Action::Save => {
            let saved: Vec<String> = result["saved"].as_array().into_iter().flatten().map(s).collect();
            if saved.is_empty() {
                println!("Nothing to save: no region changed since the last save. (Wrote {}/terrain.toml.)", s(&result["folder"]));
            } else {
                println!("Saved {} region{} to {}: {}.", saved.len(), if saved.len() == 1 { "" } else { "s" }, s(&result["folder"]), saved.join(" "));
            }
        }
    }
    Ok(0)
}

fn s(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
}

fn print_point(p: &Value) {
    if p["on_terrain"] != true {
        println!("({}, {}) isn't on the terrain (no region there).", p["at"][0], p["at"][1]);
        return;
    }
    let shows = &p["shows"];
    let texture = if p["hole"] == true {
        "a hole".to_string()
    } else if shows.is_object() {
        format!("texture {} blended {} into {}{}", shows["base"], shows["blend"], shows["overlay"], if p["auto"] == true { " (the autoshader's pick)" } else { "" })
    } else {
        "nothing".into()
    };
    println!(
        "({}, {}) in region {}: height {} m, slope {}°, shows {texture}{}; colour {}, roughness {}",
        p["at"][0],
        p["at"][1],
        s(&p["region"]),
        p["height"],
        p["slope"],
        if p["navigation"] == true { ", walkable for navigation" } else { "" },
        p["color"],
        p["roughness"]
    );
}

fn print_summary(r: &Value) {
    if r["loaded"] != true {
        println!("{} ({}): not loaded: {}", s(&r["address"]), s(&r["source"]), s(&r["problem"]));
        return;
    }
    let regions = r["regions"].as_array().cloned().unwrap_or_default();
    println!(
        "{} ({}): {} region{} of {} pixels, {} m apart ({} m a region)",
        s(&r["address"]),
        s(&r["folder"]),
        regions.len(),
        if regions.len() == 1 { "" } else { "s" },
        r["region_size"],
        r["vertex_spacing"],
        r["region_metres"]
    );
    if let Some(b) = r["bounds"].as_object() {
        println!("  covers x {} to {}, z {} to {}", b["min"][0], b["max"][0], b["min"][1], b["max"][1]);
    }
    println!("  heights {} to {} m", r["height_range"][0], r["height_range"][1]);
    let textures: Vec<String> = r["textures"].as_array().into_iter().flatten().enumerate().map(|(i, t)| format!("{i} {}", s(t))).collect();
    println!("  textures: {}", textures.join(", "));
    let st = &r["stats"];
    if st["autoshader"].is_number() {
        let painted: Vec<String> = st["painted"].as_array().into_iter().flatten().map(|p| format!("{}: {}", p["texture"], p["pixels"])).collect();
        println!(
            "  {} pixels: autoshader {}, holes {}, navigation {}{}",
            st["pixels"],
            st["autoshader"],
            st["holes"],
            st["navigation"],
            if painted.is_empty() { String::new() } else { format!(", painted by texture {}", painted.join(", ")) }
        );
    }
    let unsaved: Vec<String> = r["unsaved"].as_array().into_iter().flatten().map(s).collect();
    if unsaved.is_empty() {
        println!("  saved");
    } else {
        println!("  unsaved changes in {} (`z3d terrain save`)", unsaved.join(" "));
    }
    println!("  undo {}, redo {}", r["undo"], r["redo"]);
    let meshes: Vec<String> = r["meshes"].as_array().into_iter().flatten().map(|m| format!("{} {}: {}", m["id"], s(&m["name"]), m["instances"])).collect();
    if !meshes.is_empty() {
        println!("  instances: {}", meshes.join(", "));
    }
    let brushes: Vec<String> = r["brushes"].as_array().into_iter().flatten().map(s).collect();
    println!("  brushes: {}", brushes.join(" "));
}
