//! `z3d input`: the running game's controllers and actions (with their bindings and each
//! player's state), and driving them: holding an action at a value, rebinding, contexts, and
//! z3d's virtual gamepad (pressed with `z3d press gamepad:South`).

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

/// What `z3d input` was asked to do. Players are counted from 1 here, from 0 in the game.
pub enum Action {
    Show,
    Set { action: String, value: String, player: usize },
    Release { action: String, player: usize },
    Bind { action: String, bindings: Vec<String> },
    Reset { action: Option<String> },
    Context { name: String, on: bool },
    Gamepad { connect: bool },
    Stick { side: String, value: String },
    Trigger { side: String, value: f32 },
}

pub fn input(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let player = |p: usize| p.saturating_sub(1);
    let (method, params) = match &action {
        Action::Show => ("z3d.actions", json!({})),
        Action::Set { action, value, player: p } => ("z3d.actions_set", json!({ "action": action, "value": value, "player": player(*p) })),
        Action::Release { action, player: p } => ("z3d.actions_set", json!({ "release": action, "player": player(*p) })),
        Action::Bind { action, bindings } => ("z3d.actions_set", json!({ "bind": action, "bindings": bindings })),
        Action::Reset { action } => ("z3d.actions_set", json!({ "reset": action.as_deref().unwrap_or("*") })),
        Action::Context { name, on } => ("z3d.actions_set", json!({ "context": name, "on": on })),
        Action::Gamepad { connect } => ("z3d.actions_set", json!({ "gamepad": if *connect { "connect" } else { "disconnect" } })),
        Action::Stick { side, value } => ("z3d.actions_set", json!({ "stick": side, "value": value })),
        Action::Trigger { side, value } => ("z3d.actions_set", json!({ "trigger": side, "value": value })),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("input");
        emit(event);
        return Ok(0);
    }
    // Holding or letting go of an action, moving a stick or trigger: one line about it
    // (`z3d input` shows everything).
    match &action {
        Action::Set { action, value, player: p } => println!("{action} held at {value} (player {p}); `z3d input release {action}` lets go"),
        Action::Release { action, player: p } => println!("{action} let go (player {p})"),
        Action::Stick { side, value } => println!("{side} stick at {value}"),
        Action::Trigger { side, value } => println!("{side} trigger at {value}"),
        _ => print(&result),
    }
    Ok(0)
}

fn text(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_default()
}

fn print(result: &Value) {
    let players = result["players"].as_u64().unwrap_or(1);
    let gamepads = result["gamepads"].as_array().cloned().unwrap_or_default();
    println!("{players} player{}. {}", if players == 1 { "" } else { "s" }, match gamepads.len() {
        0 => "No gamepads connected.".to_string(),
        n => format!("{n} gamepad{}:", if n == 1 { "" } else { "s" }),
    });
    for pad in &gamepads {
        let mut about = vec![text(&pad["kind"])];
        if let Some(battery) = pad["battery"].as_u64() {
            about.push(format!("battery {battery}%{}", if pad["charging"] == json!(true) { ", charging" } else { "" }));
        } else if pad["wired"] == json!(true) {
            about.push("wired".into());
        }
        if pad["virtual"] == json!(true) {
            about.push("z3d's virtual gamepad".into());
        }
        let whose = pad["player"].as_u64().map(|p| format!(", player {}", p + 1)).unwrap_or_else(|| ", no player".into());
        println!("  {} ({}){whose}", text(&pad["name"]), about.into_iter().filter(|a| !a.is_empty()).collect::<Vec<_>>().join(", "));
    }
    let off: Vec<String> = result["contexts_off"].as_array().into_iter().flatten().map(text).collect();
    if !off.is_empty() {
        println!("Contexts off: {}", off.join(", "));
    }
    if let Some(listening) = result["listening"].as_object() {
        println!("Waiting for an input to bind to {} (slot {}).", text(&listening["action"]), listening["slot"]);
    }
    let actions = result["actions"].as_array().cloned().unwrap_or_default();
    if actions.is_empty() {
        println!("No actions: declare them in z3d.toml's [input.actions], such as jump = [\"Space\", \"gamepad:South\"].");
        return;
    }
    let name_width = actions.iter().map(|a| text(&a["name"]).len()).max().unwrap_or(0);
    let bindings_of = |a: &Value| a["bindings"].as_array().into_iter().flatten().map(text).collect::<Vec<_>>().join(", ");
    let bind_width = actions.iter().map(|a| bindings_of(a).len()).max().unwrap_or(0).min(48);
    println!("Actions:");
    for action in &actions {
        let mut notes = Vec::new();
        for (key, word) in [("hold", "hold"), ("tap", "tap"), ("double_tap", "double tap")] {
            if let Some(s) = action[key].as_f64() {
                notes.push(format!("{word} {s} s"));
            }
        }
        if let Some(chord) = action["chord"].as_str() {
            notes.push(format!("with {chord}"));
        }
        if let Some(context) = action["context"].as_str() {
            notes.push(format!("in {context}"));
        }
        let states: Vec<String> = action["players"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let value = &p["value"];
                let (x, y) = (value[0].as_f64().unwrap_or(0.0), value[1].as_f64().unwrap_or(0.0));
                let state = match text(&action["kind"]).as_str() {
                    "2d" => format!("({x:.2}, {y:.2})"),
                    "1d" => format!("{x:.2}"),
                    _ if p["pressed"] == json!(true) => "pressed".into(),
                    _ => "-".into(),
                };
                let prefix = if players > 1 { format!("P{}: ", p["player"].as_u64().unwrap_or(0) + 1) } else { String::new() };
                format!("{prefix}{state} [{}]", text(&p["prompt"]))
            })
            .collect();
        let mark = if action["rebound"] == json!(true) { "*" } else { " " };
        println!(
            "{mark} {:name_width$}  {:6}  {:bind_width$}  {}{}",
            text(&action["name"]),
            text(&action["kind"]),
            bindings_of(action),
            states.join("  "),
            if notes.is_empty() { String::new() } else { format!("  ({})", notes.join(", ")) }
        );
    }
    eprintln!(
        "[prompt]: what to show the player for it. * the player rebound it (z3d input reset <action>). Drive one: z3d press <action>, z3d input set <action> <value>."
    );
}
