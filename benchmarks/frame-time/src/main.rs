//! Frame-time benchmark: a fixed scene with 20,000 lit, shadowed cubes, animated by a
//! CPU-heavy system spread over all cores. It skips a warm-up, measures a fixed number of
//! frames, prints one JSON line with the results and exits.
//!
//! It renders off-screen into an image, with no window. A window would tie frames to the
//! display's refresh rate (60 or 120 per second on a Mac), which hides differences between
//! builds and lets the processor idle and change speed between frames. Off-screen, every
//! frame runs as fast as the CPU and GPU allow.
//!
//! Two numbers matter when comparing builds:
//! - frame time: the whole frame (CPU work, rendering, GPU), what players feel;
//! - CPU work time: only the animation system, which shows differences in how well the
//!   compiler optimised the code, without GPU noise.
//!
//! The work per frame is identical in every build: animation follows the frame number,
//! not the clock.

use std::time::{Duration, Instant};

use z3d_engine::bevy::app::ScheduleRunnerPlugin;
use z3d_engine::bevy::camera::RenderTarget;
use z3d_engine::bevy::render::render_resource::TextureFormat;
use z3d_engine::bevy::window::ExitCondition;
use z3d_engine::bevy::winit::WinitPlugin;
use z3d_engine::prelude::*;

const GRID: i32 = 141; // 141 × 141 ≈ 20,000 cubes
const WARMUP_FRAMES: usize = 180;
const MEASURED_FRAMES: usize = 1200;
const WORK_PER_CUBE: u32 = 48;

#[derive(Component)]
struct Wave {
    base: Vec3,
    phase: f32,
}

#[derive(Resource, Default)]
struct Samples {
    frame: usize,
    last_frame_start: Option<Instant>,
    frame_times: Vec<Duration>,
    cpu_times: Vec<Duration>,
}

fn main() {
    App::new()
        .add_plugins(
            Z3dPlugins::new("")
                .build()
                .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
                .disable::<WinitPlugin>(),
        )
        // Without a window, this runs the frames back to back, as fast as they complete.
        .add_plugins(ScheduleRunnerPlugin::run_loop(Duration::ZERO))
        .init_resource::<Samples>()
        .add_systems(Startup, setup)
        .add_systems(Update, animate)
        .add_systems(Last, record_frame)
        .run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let target = images.add(Image::new_target_texture(1280, 720, TextureFormat::Rgba8UnormSrgb, None));
    let cube = meshes.add(Cuboid::new(0.6, 0.6, 0.6));
    let material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.8, 0.82, 0.86),
        metallic: 0.6,
        perceptual_roughness: 0.35,
        ..default()
    });
    let half = GRID / 2;
    for x in -half..=half {
        for z in -half..=half {
            let base = Vec3::new(x as f32, 0.0, z as f32);
            commands.spawn((
                Mesh3d(cube.clone()),
                MeshMaterial3d(material.clone()),
                Transform::from_translation(base),
                Wave { base, phase: (x * 7 + z * 13) as f32 * 0.05 },
            ));
        }
    }
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(200.0, 200.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.2, 0.21, 0.24))),
        Transform::from_xyz(0.0, -1.0, 0.0),
    ));
    commands.spawn((
        DirectionalLight { shadow_maps_enabled: true, illuminance: 8_000.0, ..default() },
        Transform::from_xyz(30.0, 60.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Camera3d::default(),
        RenderTarget::Image(target.into()),
        Transform::from_xyz(-60.0, 45.0, 60.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// The CPU-heavy part: a wave computed from many terms per cube, on all cores.
fn animate(mut cubes: Query<(&Wave, &mut Transform)>, mut samples: ResMut<Samples>) {
    let start = Instant::now();
    let t = samples.frame as f32 / 60.0;
    cubes.par_iter_mut().for_each(|(wave, mut transform)| {
        let mut height = 0.0f32;
        for k in 0..WORK_PER_CUBE {
            let k = k as f32;
            height += (wave.phase + t * (1.0 + k * 0.03)).sin() * (k * 0.37 + wave.phase).cos();
        }
        transform.translation = wave.base + Vec3::Y * (height * 0.05);
        transform.rotation = Quat::from_rotation_y(t + wave.phase);
    });
    if samples.frame >= WARMUP_FRAMES {
        samples.cpu_times.push(start.elapsed());
    }
}

fn record_frame(mut samples: ResMut<Samples>) {
    let now = Instant::now();
    if let Some(previous) = samples.last_frame_start
        && samples.frame > WARMUP_FRAMES
    {
        samples.frame_times.push(now - previous);
    }
    samples.last_frame_start = Some(now);
    samples.frame += 1;

    if samples.frame_times.len() >= MEASURED_FRAMES {
        let frame = stats(&mut samples.frame_times);
        let cpu = stats(&mut samples.cpu_times);
        println!(
            "{{\"frames\":{MEASURED_FRAMES},\"frame_ms\":{{\"mean\":{:.3},\"median\":{:.3},\"p99\":{:.3}}},\
             \"cpu_work_ms\":{{\"mean\":{:.3},\"median\":{:.3},\"p99\":{:.3}}}}}",
            frame.0, frame.1, frame.2, cpu.0, cpu.1, cpu.2
        );
        std::process::exit(0);
    }
}

/// Mean, median and 99th percentile, in milliseconds.
fn stats(samples: &mut [Duration]) -> (f64, f64, f64) {
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mean = samples.iter().map(|d| ms(*d)).sum::<f64>() / samples.len() as f64;
    let median = ms(samples[samples.len() / 2]);
    let p99 = ms(samples[(samples.len() * 99 / 100).min(samples.len() - 1)]);
    (mean, median, p99)
}
