//! `z3d physics ...`: the running game's physics, the same whichever physics engine it uses.
//!
//! Places are written `x,y,z` (or `x,y` in 2D), or as an entity's address, meaning where that
//! entity is. Shapes are written as in scene files: `"Sphere { radius: 0.5 }"`.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

/// What `z3d physics` was asked to do.
pub enum Action {
    Info,
    Ray { from: String, direction: String, max: Option<f64>, all: bool },
    Cast { shape: String, from: String, direction: String, rotation: Option<String>, max: Option<f64> },
    Overlaps { shape: String, at: String, rotation: Option<String> },
    Touching { address: Option<String>, with: Option<String> },
    Push { address: String, impulse: Option<String>, angular: Option<String>, at: Option<String> },
    Gravity { gravity: Option<String> },
    Events { all: bool },
    Outlines { show: Option<bool> },
}

/// Which colliders rays, casts and overlap tests find.
#[derive(Default)]
pub struct Filter {
    pub layers: Option<u32>,
    pub exclude: Vec<String>,
    pub sensors: bool,
}

/// `x,y,z` (or `x y z`, or `x,y`) as numbers; `None` when it isn't numbers.
pub fn numbers(text: &str) -> Option<Vec<f64>> {
    let parts: Vec<&str> = text.split([',', ' ']).map(str::trim).filter(|p| !p.is_empty()).collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    parts.iter().map(|p| p.parse::<f64>().ok().filter(|n| n.is_finite())).collect()
}

/// A vector, which must be numbers.
fn vector(text: &str, what: &str) -> Result<Value> {
    numbers(text).map(|n| json!(n)).ok_or_else(|| format!("{what} `{text}` isn't a vector: write it as x,y,z (or x,y in 2D), such as 0,-1,0"))
}

/// A place: numbers, or else an entity's address.
fn place(text: &str) -> Value {
    numbers(text).map_or_else(|| json!(text), |n| json!(n))
}

fn shown(v: &Value) -> String {
    match v.as_array() {
        Some(items) => items.iter().map(|n| n.as_f64().map_or("?".to_string(), |n| format!("{n}"))).collect::<Vec<_>>().join(", "),
        None => v.as_str().unwrap_or("?").to_string(),
    }
}

/// The request for an action: its method and params.
pub fn request(action: &Action, filter: &Filter) -> Result<(&'static str, Value)> {
    let filtered = |mut params: Value| {
        params["layers"] = json!(filter.layers);
        params["exclude"] = json!(filter.exclude);
        params["sensors"] = json!(filter.sensors);
        params
    };
    Ok(match action {
        Action::Info => ("z3d.physics", json!({})),
        Action::Ray { from, direction, max, all } => {
            ("z3d.physics_ray", filtered(json!({ "from": place(from), "direction": vector(direction, "The direction")?, "max": max, "all": all })))
        }
        Action::Cast { shape, from, direction, rotation, max } => (
            "z3d.physics_cast",
            filtered(json!({
                "shape": shape, "from": place(from), "direction": vector(direction, "The direction")?, "max": max,
                "rotation": rotation.as_deref().map(|r| vector(r, "The rotation")).transpose()?,
            })),
        ),
        Action::Overlaps { shape, at, rotation } => (
            "z3d.physics_overlaps",
            filtered(json!({ "shape": shape, "at": place(at), "rotation": rotation.as_deref().map(|r| vector(r, "The rotation")).transpose()? })),
        ),
        Action::Touching { address, with } => ("z3d.physics_touching", json!({ "address": address, "with": with })),
        Action::Push { address, impulse, angular, at } => {
            if impulse.is_none() && angular.is_none() {
                return Err("Give the push: an impulse such as 0,5,0 (kg·m/s), or --angular for a spin.".into());
            }
            (
                "z3d.physics_push",
                json!({
                    "address": address,
                    "impulse": impulse.as_deref().map(|i| vector(i, "The impulse")).transpose()?,
                    "angular": angular.as_deref().map(|a| vector(a, "The angular impulse")).transpose()?,
                    "at": at.as_deref().map(|a| vector(a, "The point")).transpose()?,
                }),
            )
        }
        Action::Gravity { gravity } => ("z3d.physics_gravity", json!({ "gravity": gravity.as_deref().map(|g| vector(g, "Gravity")).transpose()? })),
        Action::Events { all } => ("z3d.physics_events", json!({ "all": all })),
        Action::Outlines { show } => ("z3d.physics_outlines", json!({ "show": show })),
    })
}

/// `z3d physics ...`. Exits with 1 when `touching A --with B` finds they don't touch.
pub fn physics(action: Action, filter: Filter, json: bool) -> Result<u8> {
    let (method, params) = request(&action, &filter)?;
    let (_, session) = running_game()?;
    let result = session.call(method, Some(params))?;
    let code = if result["touches"] == json!(false) { 1 } else { 0 };
    if json {
        let mut event = result;
        event["event"] = json!(method.trim_start_matches("z3d."));
        emit(event);
        return Ok(code);
    }
    match action {
        Action::Info => {
            let Some(engine) = result["engine"].as_str() else {
                println!("{}", result["message"].as_str().unwrap_or("This game has no physics engine."));
                return Ok(0);
            };
            let bodies = &result["bodies"];
            let count = |n: &Value, one: &str, many: &str| {
                let n = n.as_u64().unwrap_or(0);
                format!("{n} {}", if n == 1 { one } else { many })
            };
            println!(
                "{engine} ({}D), {} steps a second, gravity {}",
                result["dimensions"],
                result["steps_per_second"],
                shown(&result["gravity"])
            );
            // PhysX says what it runs on; the other engines are always on the CPU.
            if engine == "PhysX" {
                match result["gpu"].as_str() {
                    Some(card) => println!("Runs on the graphics card ({card})."),
                    None => println!("Runs on the CPU."),
                }
            }
            println!(
                "Bodies: {} dynamic, {} kinematic, {} static. {} ({} sensor{}). {} touching.",
                bodies["dynamic"],
                bodies["kinematic"],
                bodies["static"],
                count(&result["colliders"], "collider", "colliders"),
                result["sensors"],
                if result["sensors"] == json!(1) { "" } else { "s" },
                count(&result["touching_pairs"], "pair", "pairs"),
            );
            let (joints, characters) = (result["joints"].as_u64().unwrap_or(0), result["characters"].as_u64().unwrap_or(0));
            if joints + characters > 0 {
                println!("{}, {}.", count(&result["joints"], "joint", "joints"), count(&result["characters"], "character", "characters"));
            }
        }
        Action::Ray { max, .. } => {
            let hits = result["hits"].as_array().cloned().unwrap_or_default();
            if hits.is_empty() {
                println!("The ray hits nothing within {}.", max.unwrap_or(1000.0));
            }
            for hit in &hits {
                print_hit(hit);
            }
        }
        Action::Cast { max, .. } => match result["hit"].is_null() {
            true => println!("The {} hits nothing within {}.", result["shape"].as_str().unwrap_or("shape"), max.unwrap_or(1000.0)),
            false => print_hit(&result["hit"]),
        },
        Action::Overlaps { .. } => {
            let colliders = list(&result["colliders"]);
            if colliders.is_empty() {
                println!("Nothing overlaps the {} at {}.", result["shape"].as_str().unwrap_or("shape"), shown(&result["at"]));
            }
            for collider in colliders {
                println!("{collider}");
            }
        }
        Action::Touching { address: Some(_), .. } => {
            let address = result["address"].as_str().unwrap_or("?");
            let touching = list(&result["touching"]);
            if let Some(touches) = result["touches"].as_bool() {
                let with = result["with"].as_str().unwrap_or("?");
                println!("{address} {} {with}.", if touches { "touches" } else { "doesn't touch" });
            } else if touching.is_empty() {
                println!("Nothing touches {address}.");
            } else {
                for collider in touching {
                    println!("{collider}");
                }
            }
        }
        Action::Touching { address: None, .. } => {
            let pairs = result["pairs"].as_array().cloned().unwrap_or_default();
            if pairs.is_empty() {
                println!("Nothing touches anything.");
            }
            for pair in &pairs {
                println!("{}  ↔  {}", pair[0].as_str().unwrap_or("?"), pair[1].as_str().unwrap_or("?"));
            }
        }
        Action::Push { .. } => {
            println!("Pushed {}; the push applies at the next physics step.", result["body"].as_str().unwrap_or("?"));
            if session.call("z3d.clock", Some(json!({}))).is_ok_and(|c| c["paused"] == json!(true)) {
                eprintln!("The game is paused: `z3d step` lets it move.");
            }
        }
        Action::Gravity { .. } => println!("Gravity: {}", shown(&result["gravity"])),
        Action::Events { all } => {
            let events = result["events"].as_array().cloned().unwrap_or_default();
            if let Some(missed) = result["missed"].as_u64().filter(|&n| n > 0) {
                println!("({missed} older collision{} no longer kept)", if missed == 1 { "" } else { "s" });
            }
            if events.is_empty() {
                println!("No collisions{}.", if all { " yet" } else { " since the last time you asked" });
            }
            for event in &events {
                println!(
                    "{:>9.3} s  {:<7}  {}  ↔  {}",
                    event["game_time"].as_f64().unwrap_or(0.0),
                    event["kind"].as_str().unwrap_or("?"),
                    event["a"].as_str().unwrap_or("?"),
                    event["b"].as_str().unwrap_or("?")
                );
            }
        }
        Action::Outlines { .. } => {
            println!("Collider outlines are {}.", if result["shown"] == json!(true) { "drawn" } else { "off" });
        }
    }
    Ok(code)
}

fn list(value: &Value) -> Vec<&str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn print_hit(hit: &Value) {
    let collider = hit["collider"].as_str().unwrap_or("?");
    let body = hit["body"].as_str().unwrap_or("?");
    let body = if body == collider { String::new() } else { format!(" (body {body})") };
    println!(
        "{collider}{body}  distance {}  point {}  normal {}",
        hit["distance"],
        shown(&hit["point"]),
        shown(&hit["normal"])
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vectors_and_places() {
        assert_eq!(numbers("0,-1,0"), Some(vec![0.0, -1.0, 0.0]));
        assert_eq!(numbers("1.5 2"), Some(vec![1.5, 2.0]));
        assert_eq!(numbers("Ball"), None);
        assert_eq!(numbers("1,2,3,4"), None);
        assert_eq!(place("Enemies/Boss"), json!("Enemies/Boss"));
        assert_eq!(place("0, 3, 0"), json!([0.0, 3.0, 0.0]));
        assert!(vector("up", "The direction").unwrap_err().contains("x,y,z"));
        let (method, params) = request(
            &Action::Ray { from: "Ball".into(), direction: "0,-1,0".into(), max: None, all: true },
            &Filter { exclude: vec!["Floor".into()], ..Filter::default() },
        )
        .unwrap();
        assert_eq!(method, "z3d.physics_ray");
        assert_eq!(params["from"], json!("Ball"));
        assert_eq!(params["exclude"], json!(["Floor"]));
        assert!(request(&Action::Push { address: "Ball".into(), impulse: None, angular: None, at: None }, &Filter::default()).is_err());
    }
}
