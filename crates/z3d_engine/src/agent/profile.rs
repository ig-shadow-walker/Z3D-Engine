//! `z3d profile`: how long the game's frames take.
//!
//! Every frame, the game's update (the systems from `First` to `Last`, on the CPU), its
//! physics steps and the render thread's work are timed (see `render::FrameCpu`), along with
//! the time from one frame to the next; from them, what limits the frame rate. Bevy's render
//! diagnostics add the time of each render pass where the GPU reports it (Vulkan, DirectX 12).
//! Not on Apple's GPUs: Metal gives no per-pass GPU times, and the timestamp buffers the
//! diagnostics ask for sometimes fail there, which ends the game.

use std::collections::VecDeque;
use std::time::Instant;

use bevy::diagnostic::DiagnosticsStore;
use bevy::prelude::*;
use bevy::remote::BrpResult;
use serde_json::{Value, json};

/// How many frames are kept: a minute at 60 frames a second.
const KEPT: usize = 3600;

#[derive(Resource, Default)]
struct FrameTimes {
    update_started: Option<Instant>,
    last_frame: Option<Instant>,
    /// (update, time since the frame before, physics, render thread, its wait for the
    /// window), in ms
    samples: VecDeque<(f64, f64, f64, f64, f64)>,
}

pub struct ProfilePlugin;

impl Plugin for ProfilePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FrameTimes>();
        #[cfg(not(target_vendor = "apple"))]
        app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
        app.add_systems(First, frame_started.before(bevy::time::TimeSystems))
            .add_systems(Last, frame_finished);
    }
}

fn frame_started(mut times: ResMut<FrameTimes>) {
    times.update_started = Some(Instant::now());
}

fn frame_finished(mut times: ResMut<FrameTimes>, cpu: Option<Res<crate::render::FrameCpu>>) {
    let cpu = cpu.map(|c| *c).unwrap_or_default();
    let now = Instant::now();
    let update = times.update_started.map_or(0.0, |start| (now - start).as_secs_f64() * 1000.0);
    let interval = times.last_frame.map_or(0.0, |last| (now - last).as_secs_f64() * 1000.0);
    times.last_frame = Some(now);
    if interval > 0.0 {
        if times.samples.len() == KEPT {
            times.samples.pop_front();
        }
        times.samples.push_back((update, interval, f64::from(cpu.physics_ms), f64::from(cpu.render_ms), f64::from(cpu.wait_ms)));
    }
}

/// Average, percentiles and worst of some times, in ms.
fn summary(mut values: Vec<f64>) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_by(f64::total_cmp);
    let at = |p: f64| values[((values.len() - 1) as f64 * p).round() as usize];
    let average = values.iter().sum::<f64>() / values.len() as f64;
    json!({ "average": average, "p50": at(0.5), "p95": at(0.95), "p99": at(0.99), "worst": values[values.len() - 1] })
}

/// `z3d.profile`: `{ "reset": true }` forgets the frames so far (to measure from now);
/// otherwise returns the statistics of the frames since.
pub fn profile(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    if params.as_ref().is_some_and(|p| p["reset"] == json!(true)) {
        world.resource_mut::<FrameTimes>().samples.clear();
        // Render times from before (a picture taken without a window, say) aren't this run's.
        if let Some(mut store) = world.get_resource_mut::<DiagnosticsStore>() {
            store.iter_mut().filter(|d| d.path().as_str().starts_with("render/")).for_each(|d| d.clear_history());
        }
        return Ok(json!({ "reset": true }));
    }
    let times = world.resource::<FrameTimes>();
    let updates: Vec<f64> = times.samples.iter().map(|s| s.0).collect();
    let intervals: Vec<f64> = times.samples.iter().map(|s| s.1).collect();
    let physics: Vec<f64> = times.samples.iter().map(|s| s.2).collect();
    let render: Vec<f64> = times.samples.iter().map(|s| s.3).collect();
    let wait: Vec<f64> = times.samples.iter().map(|s| s.4).collect();
    let frames = intervals.len();
    let average_interval = if frames > 0 { intervals.iter().sum::<f64>() / frames as f64 } else { 0.0 };
    let mean = |v: &[f64]| if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
    let (update_avg, render_avg) = (mean(&updates), mean(&render));
    // What sets the frame rate: frames on the goal (the screen's rate, or a cap) wait for it;
    // frames clearly longer than the CPU's work wait for the GPU; otherwise the slower CPU
    // side.
    let goal = world
        .get_resource::<crate::render::RenderPresets>()
        .zip(world.get_resource::<crate::render::DisplayRate>())
        .and_then(|(presets, display)| crate::render::pace_goal(presets.settings(), *display));
    let limited_by = if frames == 0 || super::headless() {
        None
    } else if goal.is_some_and(|fps| average_interval <= 1000.0 / f64::from(fps) * 1.05) {
        Some("frame_rate_goal")
    } else if average_interval > update_avg.max(render_avg) * 1.15 {
        Some("gpu")
    } else if render_avg >= update_avg {
        Some("render_thread")
    } else {
        Some("update")
    };

    // Each render pass's time, averaged over the diagnostics' recent history.
    let mut passes: Vec<(String, Option<f64>, Option<f64>)> = Vec::new();
    if let Some(store) = world.get_resource::<DiagnosticsStore>() {
        for diagnostic in store.iter() {
            let path = diagnostic.path().as_str();
            let Some(rest) = path.strip_prefix("render/") else { continue };
            let (pass, kind) = match rest.rsplit_once('/') {
                Some((pass, kind)) if kind == "elapsed_cpu" || kind == "elapsed_gpu" => (pass.to_string(), kind),
                _ => continue,
            };
            let Some(average) = diagnostic.average() else { continue };
            if average <= 0.0 {
                continue;
            }
            let entry = match passes.iter_mut().find(|(p, ..)| *p == pass) {
                Some(entry) => entry,
                None => {
                    passes.push((pass, None, None));
                    passes.last_mut().expect("just pushed")
                }
            };
            if kind == "elapsed_cpu" { entry.1 = Some(average) } else { entry.2 = Some(average) }
        }
    }
    passes.sort_by(|a, b| b.1.unwrap_or(0.0).total_cmp(&a.1.unwrap_or(0.0)));

    let scene_entities = world.query::<&crate::SceneEntity>().iter(world).count();
    Ok(json!({
        "frames": frames,
        "frames_per_second": if average_interval > 0.0 { 1000.0 / average_interval } else { 0.0 },
        "update_ms": summary(updates),
        "physics_ms": summary(physics),
        "render_ms": summary(render),
        "wait_ms": summary(wait),
        "frame_ms": summary(intervals),
        "goal_fps": goal,
        "limited_by": limited_by,
        "entities": world.entities().count_spawned(),
        "scene_entities": scene_entities,
        "render_passes": passes.into_iter().map(|(pass, cpu, gpu)| json!({ "pass": pass, "cpu_ms": cpu, "gpu_ms": gpu })).collect::<Vec<_>>(),
        "headless": super::headless(),
    }))
}
