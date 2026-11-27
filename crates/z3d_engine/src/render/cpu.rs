//! How long each frame's CPU work takes: the game's update (from `First` to `Last`), the
//! physics steps in it, and preparing the drawing on the render thread (which runs alongside
//! the next frame's update). The runtime adjustment uses them to tell whether slow frames
//! come from the GPU (which a lower render scale helps), from preparing the drawing (which a
//! lower quality level helps) or from the game's own work (which neither does); `z3d profile`
//! reports them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use bevy::platform::time::Instant;

use bevy::app::{RunFixedMainLoop, RunFixedMainLoopSystems};
use bevy::prelude::*;
use bevy::render::view::window::prepare_windows;
use bevy::render::{Render, RenderApp, RenderSystems};

/// The last frame's CPU times, in milliseconds.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct FrameCpu {
    /// The game's update: every system from `First` to `Last`, physics included.
    pub update_ms: f32,
    /// The physics steps (`FixedMain`), part of the update.
    pub physics_ms: f32,
    /// Preparing and recording the drawing on the render thread (0 without one), without the
    /// wait below.
    pub render_ms: f32,
    /// The render thread waiting for the window's next picture to draw into: the GPU (or the
    /// screen, when frames keep to its rate) setting the pace.
    pub wait_ms: f32,
}

#[derive(Resource, Default)]
struct Started {
    update: Option<Instant>,
    physics: Option<Instant>,
}

/// The render thread's last time and its wait for the window, in nanoseconds, shared with
/// the main world.
#[derive(Resource, Clone, Default)]
struct RenderNanos(Arc<AtomicU64>, Arc<AtomicU64>);

#[derive(Resource, Default)]
struct RenderStarted(Option<Instant>, Option<Instant>, u64);

pub struct CpuTimesPlugin;

impl Plugin for CpuTimesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FrameCpu>()
            .init_resource::<Started>()
            .init_resource::<RenderNanos>()
            .add_systems(First, |mut started: ResMut<Started>| started.update = Some(Instant::now()))
            .add_systems(
                RunFixedMainLoop,
                (
                    (|mut started: ResMut<Started>| started.physics = Some(Instant::now())).in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop),
                    (|mut started: ResMut<Started>, mut cpu: ResMut<FrameCpu>| {
                        if let Some(at) = started.physics.take() {
                            cpu.physics_ms = at.elapsed().as_secs_f32() * 1000.0;
                        }
                    })
                    .in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
                ),
            )
            .add_systems(Last, |mut started: ResMut<Started>, mut cpu: ResMut<FrameCpu>, render: Res<RenderNanos>| {
                if let Some(at) = started.update.take() {
                    cpu.update_ms = at.elapsed().as_secs_f32() * 1000.0;
                }
                cpu.wait_ms = render.1.load(Ordering::Relaxed) as f32 / 1_000_000.0;
                cpu.render_ms = (render.0.load(Ordering::Relaxed) as f32 / 1_000_000.0 - cpu.wait_ms).max(0.0);
            });
    }

    fn finish(&self, app: &mut App) {
        let shared = app.world().resource::<RenderNanos>().clone();
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .insert_resource(shared)
            .init_resource::<RenderStarted>()
            .add_systems(Render, (|mut started: ResMut<RenderStarted>| started.0 = Some(Instant::now())).in_set(RenderSystems::ExtractCommands))
            // Getting the window's next picture waits while the GPU (or the screen) is behind.
            .add_systems(
                Render,
                (
                    (|mut started: ResMut<RenderStarted>| started.1 = Some(Instant::now())).before(prepare_windows),
                    (|mut started: ResMut<RenderStarted>| {
                        if let Some(at) = started.1.take() {
                            started.2 = at.elapsed().as_nanos() as u64;
                        }
                    })
                    .after(prepare_windows),
                )
                    .in_set(RenderSystems::PrepareViews),
            )
            .add_systems(
                Render,
                (|mut started: ResMut<RenderStarted>, shared: Res<RenderNanos>| {
                    if let Some(at) = started.0.take() {
                        shared.0.store(at.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        shared.1.store(std::mem::take(&mut started.2), Ordering::Relaxed);
                    }
                })
                .in_set(RenderSystems::Cleanup),
            );
    }
}
