//! `z3d audio`: the running game's mixer (buses, volumes, ducking) and sounds, and playing,
//! stopping and mixing them while it runs.

use serde_json::{Value, json};

use super::running_game;
use crate::engine::Result;
use crate::run::emit;

pub enum Action {
    Show,
    Play { file: String, bus: Option<String>, at: Option<String>, looping: bool },
    Music { file: String, crossfade: f32 },
    Stop { what: String, fade: f32 },
    Volume { bus: String, volume: f32 },
    Mute { bus: String, muted: bool },
}

pub fn audio(action: Action, json: bool) -> Result<u8> {
    let (_, session) = running_game()?;
    let (method, params) = match &action {
        Action::Show => ("z3d.audio", json!({})),
        Action::Play { file, bus, at, looping } => {
            let mut params = json!({ "play": file, "looping": looping });
            if let Some(bus) = bus {
                params["bus"] = json!(bus);
            }
            if let Some(at) = at {
                let xyz: Vec<f64> = at.split(',').map(|p| p.trim().parse::<f64>().map_err(|_| format!("`{at}` isn't a position; write it as x,y,z"))).collect::<std::result::Result<_, _>>()?;
                params["at"] = json!(xyz);
            }
            ("z3d.audio_set", params)
        }
        Action::Music { file, crossfade } => ("z3d.audio_set", json!({ "music": file, "crossfade": crossfade })),
        Action::Stop { what, fade } => ("z3d.audio_set", json!({ "stop": what, "fade": fade })),
        Action::Volume { bus, volume } => ("z3d.audio_set", json!({ "bus": bus, "volume": volume })),
        Action::Mute { bus, muted } => ("z3d.audio_set", json!({ "bus": bus, "muted": muted })),
    };
    let result = session.call(method, Some(params))?;
    if json {
        let mut event = result;
        event["event"] = json!("audio");
        emit(event);
        return Ok(0);
    }
    print(&result);
    Ok(0)
}

fn text(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_default()
}

fn percent(value: &Value) -> String {
    value.as_f64().map(|v| format!("{:.0}%", v * 100.0)).unwrap_or_else(|| "-".into())
}

fn print(result: &Value) {
    if result["device"] == json!(true) {
        println!("Sound device: yes.");
    } else {
        println!("No sound device: sounds play silently (on game time).");
    }
    let master = &result["master"];
    println!(
        "master   level {}  (player's volume {}){}",
        percent(&master["level"]),
        percent(&master["player_volume"]),
        if master["muted"] == json!(true) { ", muted" } else { "" }
    );
    for bus in result["buses"].as_array().into_iter().flatten() {
        let mut notes = Vec::new();
        if bus["muted"] == json!(true) {
            notes.push("muted".to_string());
        }
        if let Some(by) = bus["ducked_by"].as_str() {
            notes.push(if bus["ducked"] == json!(true) { format!("ducked now (by {by})") } else { format!("ducked by {by}") });
        }
        if bus["reverb"].as_f64().is_some_and(|r| r > 0.0) {
            notes.push(format!("reverb {}", percent(&bus["reverb"])));
        }
        if let Some(hz) = bus["lowpass"].as_f64() {
            notes.push(format!("lowpass {hz:.0} Hz"));
        }
        if let Some(hz) = bus["highpass"].as_f64() {
            notes.push(format!("highpass {hz:.0} Hz"));
        }
        println!(
            "  {:8} level {:>4}  (game {}, player {}){}",
            text(&bus["name"]),
            percent(&bus["level"]),
            percent(&bus["volume"]),
            percent(&bus["player_volume"]),
            if notes.is_empty() { String::new() } else { format!("  {}", notes.join(", ")) }
        );
    }
    let sounds = result["sounds"].as_array().cloned().unwrap_or_default();
    if sounds.is_empty() {
        println!("No sounds.");
    } else {
        println!("Sounds:");
        for sound in &sounds {
            let mut notes = vec![text(&sound["bus"])];
            if sound["looping"] == json!(true) {
                notes.push("looping".into());
            }
            if sound["spatial"] == json!(true) {
                notes.push("3D".into());
            }
            if sound["music"] == json!(true) {
                notes.push("the game's music".into());
            }
            if let Some(error) = sound["error"].as_str() {
                notes.push(format!("error: {error}"));
            }
            println!(
                "  {}  {}  {}  {:.1}/{:.1} s  ({})",
                text(&sound["address"]),
                text(&sound["file"]),
                text(&sound["state"]),
                sound["position"].as_f64().unwrap_or(0.0),
                sound["duration"].as_f64().unwrap_or(0.0),
                notes.join(", ")
            );
        }
    }
}
