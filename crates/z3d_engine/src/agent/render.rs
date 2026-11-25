//! `z3d render`: the running game's look, budget, level and every render setting, with where
//! each value came from; and changing them while it runs.
//!
//! - `z3d.render` → the look, budget, level, frame rate and settings.
//! - `z3d.render_set`: `{ "path": "shadows.map_size", "value": "4096" }` changes a setting,
//!   `{ "reset": "shadows.map_size" }` drops a change, `{ "level": "mobile" }` forces a level
//!   (`"auto"` gives it back to the runtime adjustment).

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};
use z3d_presets::Level;

use crate::render::{Adjustment, DisplayRate, HoldQuality, RenderPresets, RenderScale};

/// What `z3d render` shows besides the presets.
type Running<'a> = (Res<'a, Adjustment>, Res<'a, RenderScale>, Option<Res<'a, HoldQuality>>, Res<'a, DisplayRate>);

/// `z3d.render` → the look, budget, level, frame rate, and each setting with its source.
pub fn render(In(_): In<Option<Value>>, presets: Res<RenderPresets>, running: Running, diagnostics: Option<Res<DiagnosticsStore>>) -> BrpResult {
    Ok(describe(&presets, &running, diagnostics.as_deref()))
}

fn describe(presets: &RenderPresets, (adjustment, scale, hold, display): &Running, diagnostics: Option<&DiagnosticsStore>) -> Value {
    let resolved = presets.resolved();
    let settings: Vec<Value> = z3d_presets::SETTINGS
        .iter()
        .map(|(path, about)| {
            let value = resolved.value(path).map(|v| v.to_string()).unwrap_or_default();
            // A table (render_scale) has its parts' sources; the setting's is the most specific.
            let source = resolved.source(path).or_else(|| {
                resolved.sources.iter().filter(|(p, _)| p.starts_with(&format!("{path}."))).map(|(_, s)| *s).max_by_key(|s| *s as u8)
            });
            json!({ "path": path, "value": value, "source": source.map(|s| s.to_string()), "fixed": resolved.is_fixed(path), "about": about })
        })
        .collect();
    let fps = diagnostics.and_then(|d| d.get(&FrameTimeDiagnosticsPlugin::FPS)).and_then(|d| d.smoothed());
    let s = presets.settings();
    let unlimited = s.target_fps == z3d_presets::FrameRate::Max;
    let goal = crate::render::pace_goal(s, **display);
    let adjusting = if !adjustment.enabled {
        "off (no window)"
    } else if unlimited {
        "off (target_fps = \"max\": as fast as the device can, quality as set)"
    } else if hold.is_some() {
        "holding (z3d controls the clock)"
    } else if adjustment.level_forced && presets.pinned_level() == Some(presets.level()) {
        "render scale only (z3d.toml pins the level)"
    } else if adjustment.level_forced {
        "render scale only (the level is forced)"
    } else {
        "on"
    };
    // How frames are paced, in words.
    let screen = display.0.map(|hz| format!("{}", hz.round())).unwrap_or_else(|| "unknown".into());
    let pacing = match s.target_fps {
        z3d_presets::FrameRate::Max => format!("unlimited (no waiting for the {screen} Hz screen)"),
        z3d_presets::FrameRate::Display => format!("the screen's, {screen} Hz"),
        z3d_presets::FrameRate::Fps(fps) if goal.is_some_and(|g| g < fps as f32) => {
            format!("{} a second (asked {fps}, but vsync holds it to the {screen} Hz screen)", goal.unwrap_or(0.0).round())
        }
        z3d_presets::FrameRate::Fps(fps) => format!("at most {fps} a second"),
    };
    json!({
        "look": presets.look().key(),
        "budget": presets.budget().key(),
        "level": presets.level().key(),
        "device_level": adjustment.device_level.map(|l| l.key()),
        "render_scale": round(scale.0 as f64, 100.0),
        "frame_ms": adjustment.frame_ms.map(|f| round(f as f64, 10.0)),
        "fps": fps.map(|f| round(f, 10.0)),
        "adjusting": adjusting,
        // What made frames slow the last time they were: gpu, render (the render thread) or
        // update (the game's own work, which quality doesn't help).
        "slow_because": adjustment.slow_because,
        "frame_rate": { "target": s.target_fps.key(), "goal_fps": goal.map(|g| round(g as f64, 10.0)), "screen_hz": display.0.map(|hz| round(hz as f64, 10.0)), "pacing": pacing },
        "level_pinned": presets.pinned_level().map(|l| l.key()),
        "settings": settings,
    })
}

/// Rounded to 1/`per` (in f64, so the JSON shows 0.7, not 0.699999988).
fn round(value: f64, per: f64) -> f64 {
    (value * per).round() / per
}

/// `z3d.render_set`: changes a setting, drops a change, or sets the level. Returns what
/// `z3d.render` does afterwards.
pub fn render_set(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let params = params.unwrap_or(Value::Null);
    if let Some(level) = params["level"].as_str() {
        if level == "auto" {
            world.resource_mut::<Adjustment>().level_forced = false;
        } else {
            let wanted = Level::parse(level).ok_or_else(|| BrpError::internal(format!("`{level}` isn't a level: mobile, handheld, desktop, high or auto")))?;
            let mut presets = world.resource_mut::<RenderPresets>();
            let now = presets.set_level(wanted);
            if now != wanted {
                return Err(BrpError::internal(format!("this platform's budget is {}, so the level can't be higher", presets.budget().key())));
            }
            world.resource_mut::<Adjustment>().level_forced = true;
        }
    } else if let Some(path) = params["reset"].as_str() {
        world.resource_mut::<RenderPresets>().reset(path);
    } else {
        let path = params["path"].as_str().ok_or_else(|| BrpError::internal("give a setting's `path` and `value`, a `reset`, or a `level`"))?;
        let value = match &params["value"] {
            Value::String(text) => text.clone(),
            Value::Null => return Err(BrpError::internal(format!("give `{path}` a `value`"))),
            other => other.to_string(),
        };
        world.resource_mut::<RenderPresets>().set(path, &value).map_err(BrpError::internal)?;
    }
    let mut state = bevy::ecs::system::SystemState::<(Res<RenderPresets>, Running, Option<Res<DiagnosticsStore>>)>::new(world);
    let (presets, running, diagnostics) = state.get(world).map_err(|e| BrpError::internal(e.to_string()))?;
    Ok(describe(&presets, &running, diagnostics.as_deref()))
}
