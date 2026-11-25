//! The runtime adjustment: the game picks a quality level for the device it's on (no higher
//! than its platform's budget), then keeps to its frame rate (`target_fps`: the screen's, or
//! a cap) by moving the render scale within its range, then the level, down when frames are
//! slow and back up when there's room. A level z3d.toml pins stays; with `target_fps = "max"`
//! nothing moves.
//!
//! Settings the game fixed itself are left alone. The adjustment holds still while z3d
//! controls the game's clock (playtests, `z3d step`), so they give the same pictures every
//! time, and while a level is forced (`z3d render level`).

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use wgpu_types::{AdapterInfo, Backend, DeviceType};
use z3d_presets::{Level, Platform};

use super::pace::{self, DisplayRate};
use super::{RenderPresets, RenderScale};

/// Holds the adjustment still while present (z3d's clock control inserts it).
#[derive(Resource, Default)]
pub struct HoldQuality;

/// What the adjustment is doing.
#[derive(Resource, Debug)]
pub struct Adjustment {
    /// Off when there's no window to adjust for.
    pub enabled: bool,
    /// A level was forced (by an agent or game code): the level stays as it is.
    pub level_forced: bool,
    /// The level picked for this device at start.
    pub device_level: Option<Level>,
    /// The average frame time over the last second, in milliseconds.
    pub frame_ms: Option<f32>,
    /// What made frames slow, the last time they were: "gpu" (the render scale goes down,
    /// then the level), "render" (preparing the drawing on the CPU: the level goes down) or
    /// "update" (the game's own work: quality stays, since it wouldn't help).
    pub slow_because: Option<&'static str>,
    frames: Vec<f32>,
    /// The CPU's work over the same frames, in seconds: the game's update and the render
    /// thread's.
    update: f32,
    render: f32,
    elapsed: f32,
    slow_seconds: u32,
    good_seconds: f32,
    cooldown: f32,
    /// How long frames must be good before trying a higher quality (doubles after each
    /// try that turned out too slow).
    patience: f32,
    since_raised: Option<f32>,
}

impl Default for Adjustment {
    fn default() -> Self {
        Adjustment {
            enabled: true,
            level_forced: false,
            device_level: None,
            frame_ms: None,
            slow_because: None,
            frames: Vec::new(),
            update: 0.0,
            render: 0.0,
            elapsed: 0.0,
            slow_seconds: 0,
            good_seconds: 0.0,
            cooldown: 0.0,
            patience: 10.0,
            since_raised: None,
        }
    }
}

/// How much the render scale moves in one adjustment.
const SCALE_STEP: f32 = 0.1;

pub struct AdjustPlugin {
    pub enabled: bool,
}

impl Plugin for AdjustPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Adjustment { enabled: self.enabled, ..default() })
            .add_systems(PostStartup, pick_level_for_device)
            .add_systems(Update, (keep_scale_in_range, adjust).chain());
    }
}

/// The level that suits a GPU, before measuring anything (the budget caps it).
pub fn level_for(info: &AdapterInfo, platform: Platform) -> Level {
    if matches!(platform, Platform::Ios | Platform::Android) {
        return Level::Mobile;
    }
    match info.device_type {
        DeviceType::Cpu | DeviceType::VirtualGpu => Level::Mobile,
        // Apple's chips report as integrated but are far stronger than other integrated GPUs.
        DeviceType::IntegratedGpu if info.backend == Backend::Metal => Level::High,
        DeviceType::IntegratedGpu => Level::Handheld,
        DeviceType::DiscreteGpu | DeviceType::Other => Level::High,
    }
}

fn pick_level_for_device(adapter: Option<Res<RenderAdapterInfo>>, mut presets: ResMut<RenderPresets>, mut adjustment: ResMut<Adjustment>, mut scale: ResMut<RenderScale>) {
    if let Some(adapter) = adapter {
        let level = level_for(&adapter, Platform::current());
        adjustment.device_level = Some(level);
        if presets.pinned_level().is_none() {
            presets.set_level(level);
        }
    }
    // A level z3d.toml pins stays (the render scale still adapts, within its range).
    adjustment.level_forced = presets.pinned_level().is_some();
    scale.0 = presets.settings().render_scale.max;
}

/// Keeps the scale within the render_scale range, as settings and levels change it.
fn keep_scale_in_range(presets: Res<RenderPresets>, mut scale: ResMut<RenderScale>) {
    if !presets.is_changed() {
        return;
    }
    let range = presets.settings().render_scale;
    let clamped = scale.0.clamp(range.min, range.max);
    if scale.0 != clamped {
        scale.0 = clamped;
    }
}

fn adjust(
    time: Res<Time<Real>>,
    hold: Option<Res<HoldQuality>>,
    display: Res<DisplayRate>,
    (windows, winit): (Query<&Window, With<bevy::window::PrimaryWindow>>, Option<Res<bevy::winit::WinitSettings>>),
    mut adjustment: ResMut<Adjustment>,
    mut presets: ResMut<RenderPresets>,
    mut scale: ResMut<RenderScale>,
    cpu: Res<super::FrameCpu>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    let a = &mut *adjustment;
    a.frames.push(dt);
    a.update += cpu.update_ms / 1000.0;
    a.render += cpu.render_ms / 1000.0;
    a.elapsed += dt;
    a.cooldown = (a.cooldown - dt).max(0.0);
    if let Some(since) = &mut a.since_raised {
        *since += dt;
    }
    if a.elapsed < 1.0 {
        return;
    }
    let average = a.frames.iter().sum::<f32>() / a.frames.len() as f32;
    let (update, render) = (a.update / a.frames.len() as f32, a.render / a.frames.len() as f32);
    a.update = 0.0;
    a.render = 0.0;
    a.frames.clear();
    a.elapsed = 0.0;
    a.frame_ms = Some(average * 1000.0);
    // An unlimited frame rate ("max") has nothing to keep to: quality stays as set, the
    // render scale at the top of its range.
    let goal = pace::goal(presets.settings(), *display);
    if goal.is_none() && a.enabled {
        let top = presets.settings().render_scale.max;
        if scale.0 != top {
            scale.0 = top;
        }
    }
    // While the window isn't focused, Bevy may slow the game down on purpose (to 60 updates a
    // second, for a game in the background): those frames say nothing about the device.
    let throttled = windows.single().is_ok_and(|w| !w.focused)
        && winit.is_some_and(|w| !matches!(w.unfocused_mode, bevy::winit::UpdateMode::Continuous));
    let Some(goal) = goal.filter(|_| a.enabled && hold.is_none() && !throttled) else {
        a.slow_seconds = 0;
        a.good_seconds = 0.0;
        return;
    };
    let target = 1.0 / goal;
    let range = presets.settings().render_scale;
    if average > target * 1.15 {
        a.slow_seconds += 1;
        a.good_seconds = 0.0;
        // Raised quality recently and it's slow now: that was too much; wait longer before
        // trying again.
        if a.since_raised.is_some_and(|s| s < 4.0) {
            a.patience = (a.patience * 2.0).min(240.0);
            a.since_raised = None;
        }
        if a.slow_seconds >= 2 && a.cooldown == 0.0 {
            // What's slow: frames that take clearly longer than the CPU's work wait for the
            // GPU, which a smaller picture helps. When the CPU is the slow part, drawing
            // fewer pixels wouldn't help: a lower level (fewer shadows, effects) helps the
            // render thread's work, and nothing here helps the game's own.
            let cause = if average > update.max(render) * 1.15 {
                "gpu"
            } else if render >= update {
                "render"
            } else {
                "update"
            };
            a.slow_because = Some(cause);
            let lower_level = |presets: &mut RenderPresets| {
                if let Some(lower) = presets.level().lower().filter(|_| !a.level_forced) {
                    presets.set_level(lower);
                }
            };
            match cause {
                "gpu" if scale.0 > range.min + 1e-3 => scale.0 = (scale.0 - SCALE_STEP).max(range.min),
                "gpu" | "render" => lower_level(&mut presets),
                _ => {}
            }
            a.slow_seconds = 0;
            a.cooldown = 2.0;
        }
    } else {
        a.slow_seconds = 0;
        if average <= target * 1.05 {
            a.good_seconds += 1.0;
        }
        if a.good_seconds >= a.patience && a.cooldown == 0.0 {
            if scale.0 < range.max - 1e-3 {
                scale.0 = (scale.0 + SCALE_STEP).min(range.max);
                a.since_raised = Some(0.0);
            } else if let Some(higher) = presets.level().higher().filter(|l| *l <= presets.budget() && !a.level_forced) {
                presets.set_level(higher);
                a.since_raised = Some(0.0);
            }
            a.good_seconds = 0.0;
            a.cooldown = 2.0;
        }
    }
}
