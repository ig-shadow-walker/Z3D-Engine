//! Big-scene benchmark: how z3d copes with large 3D scenes.
//!
//! `BENCH_SCENE` picks the scene (see [`Scene`]); `BENCH_LOOK` and `BENCH_LEVEL` the look and
//! quality level (default realistic, high; the Mac's budget is raised to high so every
//! level can be measured). The game runs with z3d's plugins and settings,
//! as a real game does, but draws off-screen into a 1920×1080 image without a window, so
//! frames aren't held to the display's refresh rate.
//!
//! Each frame advances the game clock by exactly 1/60 s, so every run does the same work.
//! The run waits until the scene is loaded and every shader compiled, measures
//! `BENCH_FRAMES` frames (default 600), prints one JSON line and exits:
//! - `load_s`: from start until the scene is loaded and drawn with every shader ready;
//! - `frame_ms`: whole frames, what players feel (mean, median, 99th percentile);
//! - `main_ms`: the game's own frame on the CPU (game logic, physics, animation,
//!   transforms, visibility); `render_ms`: preparing and recording the drawing on the CPU,
//!   which runs alongside the next frame's game logic;
//! - `gpu_wait_ms`: how long the CPU waited for the GPU each frame. Like a game showing its
//!   frames in a window, the benchmark lets the GPU fall at most two frames behind;
//! - `bound`: what limits the frame rate: `gpu` when the CPU spends a fifth of the frame or
//!   more waiting for it, otherwise `main` or `render`, the CPU side that takes longest.
//!
//! The physics scene reads `BENCH_BODIES` (default 4000) and reports `physics_ms` (the fixed
//! steps' time each frame) and `fell_through` (boxes below the floor at the end: a check that
//! the engine kept the pile together) and `mean_speed` (the boxes' average speed at the end,
//! in m/s: near 0 once the pile rests; a pile that jitters stays higher). With Avian,
//! `BENCH_SUBSTEPS` sets its substeps per step (Avian's default is 6). The physics engine is the build's (cargo feature
//! `avian`, `rapier`, `jolt` or `physx`).
//!
//! The lights scene also reads `BENCH_POINT_LIGHTS` (default 64), `BENCH_SPOT_LIGHTS` (8) and
//! `BENCH_LIGHT_SHADOWS` (1, or 0 for none); `BENCH_SHADOW_LIGHTS` sets z3d's
//! `shadows.max_lights` for any scene.
//!
//! (Bevy's per-pass GPU timings can't be used here: on Apple GPUs, Metal sometimes refuses
//! the timestamp buffers they need, which wgpu reports as a lost device.)

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use z3d_engine::animation::AnimatorStatus;
use z3d_engine::bevy::app::ScheduleRunnerPlugin;
use z3d_engine::bevy::camera::{RenderTarget, ShadowLodOrigin};
use z3d_engine::bevy::render::render_resource::{PipelineCache, PollType, TextureFormat};
use z3d_engine::bevy::render::renderer::{RenderDevice, RenderQueue};
use z3d_engine::bevy::render::{Render, RenderApp, RenderSystems};
use z3d_engine::bevy::time::TimeUpdateStrategy;
use z3d_engine::bevy::window::ExitCondition;
use z3d_engine::bevy::winit::WinitPlugin;
use z3d_engine::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scene {
    /// 100,000 copies of one mesh and material, about half of them in view.
    Instances,
    /// 20,000 objects from 20 meshes and 50 materials.
    Objects,
    /// 20,000 objects moving every frame, 2,000 of them in groups of five (parent and
    /// children).
    Moving,
    /// 3,000 objects lit by 64 point lights and 8 spot lights, all casting shadows.
    Lights,
    /// Boxes (4,000 unless `BENCH_BODIES` says) tumbling onto a pile, with the build's
    /// physics engine.
    Physics,
    /// 400 animated foxes (skinned meshes, z3d's Animator).
    Characters,
    /// A scene file of 10,000 buildings, each written with its own shape and colour, as an
    /// agent writes scenes.
    City,
}

impl Scene {
    fn from_env() -> Scene {
        match std::env::var("BENCH_SCENE").as_deref().unwrap_or("instances") {
            "instances" => Scene::Instances,
            "objects" => Scene::Objects,
            "moving" => Scene::Moving,
            "lights" => Scene::Lights,
            "physics" => Scene::Physics,
            "characters" => Scene::Characters,
            "city" => Scene::City,
            other => panic!("unknown BENCH_SCENE `{other}`"),
        }
    }

    /// At least this many meshes are drawn once the scene is loaded.
    fn meshes(self) -> usize {
        match self {
            Scene::Instances => 100_000,
            Scene::Objects | Scene::Moving => 20_000,
            Scene::Lights => 3_000,
            Scene::Physics => bodies(),
            Scene::Characters => 400,
            Scene::City => CITY_BUILDINGS,
        }
    }
}

const CITY_BUILDINGS: usize = 10_000;

/// The physics engine this build has (its cargo feature).
const PHYSICS: &str = if cfg!(feature = "jolt") {
    "jolt"
} else if cfg!(feature = "physx") {
    "physx"
} else if cfg!(feature = "rapier") {
    "rapier"
} else {
    "avian"
};

fn bodies() -> usize {
    std::env::var("BENCH_BODIES").ok().and_then(|n| n.parse().ok()).unwrap_or(4_000)
}
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
/// Frames in a row with nothing left to load or compile before measuring starts.
const SETTLE_FRAMES: usize = 60;

#[derive(Resource)]
struct Bench {
    scene: Scene,
    started: Instant,
    measure: usize,
    frame: usize,
    settled: usize,
    last_meshes: usize,
    load: Option<Duration>,
    frame_start: Option<Instant>,
    last_frame_end: Option<Instant>,
    frame_times: Vec<Duration>,
    main_times: Vec<Duration>,
    physics_start: Option<Instant>,
    physics_times: Vec<Duration>,
    render_times: Arc<Mutex<Vec<Duration>>>,
    gpu_waits: Arc<Mutex<Vec<Duration>>>,
    compiling: Arc<AtomicUsize>,
}

#[derive(Component)]
struct Wave {
    base: Vec3,
    phase: f32,
}

#[derive(Component)]
struct Turn(f32);

fn main() {
    let started = Instant::now();
    // The benchmark's own assets/, also when run from target/ rather than by Cargo.
    if std::env::var_os("BEVY_ASSET_ROOT").is_none() {
        // SAFETY: nothing else runs yet.
        unsafe { std::env::set_var("BEVY_ASSET_ROOT", env!("CARGO_MANIFEST_DIR")) };
    }
    let scene = Scene::from_env();
    let look = std::env::var("BENCH_LOOK").unwrap_or_else(|_| "realistic".into());
    let level = std::env::var("BENCH_LEVEL").unwrap_or_else(|_| "high".into());
    let measure = std::env::var("BENCH_FRAMES").ok().and_then(|f| f.parse().ok()).unwrap_or(600);
    // BENCH_SHADOW_LIGHTS: how many point and spot lights may cast shadows at once.
    let shadow_budget = std::env::var("BENCH_SHADOW_LIGHTS").map_or(String::new(), |n| format!("shadows = {{ max_lights = {n} }}\n"));
    let mut settings = String::new();
    if scene == Scene::City {
        write_city();
        settings.push_str("start_scene = \"scenes/city.bsn\"\n");
    }
    settings.push_str(&format!(
        "seed = 1\n[render]\nlook = \"{look}\"\nlevel = \"{level}\"\nbudgets = {{ macos = \"high\" }}\ntarget_fps = \"max\"\nvsync = false\n{shadow_budget}[physics]\nengine = \"{PHYSICS}\"\n"
    ));

    let render_times = Arc::new(Mutex::new(Vec::new()));
    let gpu_waits = Arc::new(Mutex::new(Vec::new()));
    let compiling = Arc::new(AtomicUsize::new(usize::MAX));
    let mut app = App::new();
    app.add_plugins(
        Z3dPlugins::new(&settings)
            .build()
            .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
            .disable::<WinitPlugin>(),
    )
    // Without a window, this runs the frames back to back, as fast as they complete.
    .add_plugins(ScheduleRunnerPlugin::run_loop(Duration::ZERO))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)))
    .insert_resource(Bench {
        scene,
        started,
        measure,
        frame: 0,
        settled: 0,
        last_meshes: 0,
        load: None,
        frame_start: None,
        last_frame_end: None,
        frame_times: Vec::new(),
        main_times: Vec::new(),
        physics_start: None,
        physics_times: Vec::new(),
        render_times: render_times.clone(),
        gpu_waits: gpu_waits.clone(),
        compiling: compiling.clone(),
    })
    .add_systems(Startup, setup)
    .add_systems(First, frame_started)
    .add_systems(
        RunFixedMainLoop,
        (
            (|mut b: ResMut<Bench>| b.physics_start = Some(Instant::now())).in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop),
            (|mut b: ResMut<Bench>| {
                if let Some(start) = b.physics_start.take()
                    && b.load.is_some()
                {
                    b.physics_times.push(start.elapsed());
                }
            })
            .in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
        ),
    )
    .add_systems(Update, (wave, turn))
    .add_systems(Last, frame_finished);

    // BENCH_SUBSTEPS: Avian's substeps per physics step (Avian's default is 6).
    #[cfg(feature = "avian")]
    if let Some(n) = std::env::var("BENCH_SUBSTEPS").ok().and_then(|n| n.parse().ok()) {
        app.insert_resource(z3d_engine::physics::avian3d::prelude::SubstepCount(n));
    }
    let render_started = Arc::new(Mutex::new(None::<Instant>));
    let start = render_started.clone();
    app.sub_app_mut(RenderApp)
        .add_systems(Render, (move || *start.lock().unwrap() = Some(Instant::now())).in_set(RenderSystems::ExtractCommands))
        .add_systems(
            Render,
            (move |cache: Res<PipelineCache>,
                   device: Res<RenderDevice>,
                   queue: Res<RenderQueue>,
                   mut in_flight: Local<std::collections::VecDeque<wgpu::SubmissionIndex>>| {
                compiling.store(cache.waiting_pipelines().count(), Ordering::Relaxed);
                if let Some(start) = render_started.lock().unwrap().take() {
                    render_times.lock().unwrap().push(start.elapsed());
                }
                // At most two frames ahead of the GPU, as when a window shows the frames.
                in_flight.push_back(queue.submit(std::iter::empty()));
                if in_flight.len() > 2 {
                    let oldest = in_flight.pop_front().unwrap();
                    let wait = Instant::now();
                    let _ = device.wgpu_device().poll(PollType::Wait { submission_index: Some(oldest), timeout: None });
                    gpu_waits.lock().unwrap().push(wait.elapsed());
                }
            })
            .in_set(RenderSystems::Cleanup),
        );
    app.run();
}

/// The city scene file: buildings on a grid, each with its own inline shape and colour.
fn write_city() {
    let mut text = String::from("// Generated by the big-scenes benchmark.\n#City\nChildren [\n");
    let side = (CITY_BUILDINGS as f32).sqrt().ceil() as usize;
    for i in 0..CITY_BUILDINGS {
        let (x, z) = ((i % side) as f32 * 3.0 - side as f32 * 1.5, (i / side) as f32 * 3.0 - side as f32 * 1.5);
        let height = 1.0 + (i * 7 % 9) as f32;
        let shade = 0.35 + (i * 13 % 11) as f32 * 0.05;
        if i > 0 {
            text.push_str("    --\n");
        }
        text.push_str(&format!(
            "    Mesh3d(Cuboid {{ half_size: Vec3 {{ x: 1.0, y: {:.1}, z: 1.0 }} }})\n    MeshMaterial3d(Color::srgb({shade:.2}, {shade:.2}, {:.2}))\n    Transform::from_xyz({x:.1}, {:.1}, {z:.1})\n",
            height / 2.0,
            shade + 0.05,
            height / 2.0,
        ));
    }
    text.push_str("]\n");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/scenes");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(format!("{dir}/city.bsn"), text).unwrap();
}

fn setup(
    mut commands: Commands,
    bench: Res<Bench>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let target = images.add(Image::new_target_texture(WIDTH, HEIGHT, TextureFormat::Rgba8UnormSrgb, None));
    let mut camera = Transform::from_xyz(-60.0, 45.0, 60.0).looking_at(Vec3::ZERO, Vec3::Y);
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(600.0, 600.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.2, 0.21, 0.24))),
        Transform::from_xyz(0.0, -0.5, 0.0),
        Collider::Cuboid { half_size: Vec3::new(300.0, 0.5, 300.0) },
    ));
    commands.spawn((
        DirectionalLight { shadow_maps_enabled: true, illuminance: 8_000.0, ..default() },
        Transform::from_xyz(30.0, 60.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let cube = meshes.add(Cuboid::new(0.6, 0.6, 0.6));
    let grey = materials.add(StandardMaterial {
        base_color: Color::srgb(0.8, 0.82, 0.86),
        metallic: 0.6,
        perceptual_roughness: 0.35,
        ..default()
    });

    match bench.scene {
        Scene::Instances => {
            for (x, z) in grid(100_000, 1.5) {
                commands.spawn((Mesh3d(cube.clone()), MeshMaterial3d(grey.clone()), Transform::from_xyz(x, 0.0, z)));
            }
        }
        Scene::Objects => {
            let shapes: Vec<Handle<Mesh>> = (0..20)
                .map(|i| match i % 4 {
                    0 => meshes.add(Cuboid::new(0.6, 0.3 + i as f32 * 0.05, 0.6)),
                    1 => meshes.add(Sphere::new(0.3 + i as f32 * 0.01).mesh().ico(3).unwrap()),
                    2 => meshes.add(Cylinder::new(0.3, 0.5 + i as f32 * 0.03)),
                    _ => meshes.add(Torus::new(0.15, 0.35)),
                })
                .collect();
            let colours: Vec<Handle<StandardMaterial>> = (0..50)
                .map(|i| {
                    materials.add(StandardMaterial {
                        base_color: Color::hsl(i as f32 * 7.2, 0.6, 0.55),
                        perceptual_roughness: 0.3 + (i % 5) as f32 * 0.1,
                        ..default()
                    })
                })
                .collect();
            for (i, (x, z)) in grid(20_000, 1.2).enumerate() {
                commands.spawn((
                    Mesh3d(shapes[i % shapes.len()].clone()),
                    MeshMaterial3d(colours[(i * 7) % colours.len()].clone()),
                    Transform::from_xyz(x, 0.0, z),
                ));
            }
        }
        Scene::Moving => {
            for (i, (x, z)) in grid(18_000, 1.2).enumerate() {
                let base = Vec3::new(x, 0.0, z);
                commands.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(grey.clone()),
                    Transform::from_translation(base),
                    Wave { base, phase: i as f32 * 0.37 },
                ));
            }
            // Groups: a turning parent with four children around it.
            for (i, (x, z)) in grid(400, 4.0).enumerate() {
                commands
                    .spawn((
                        Mesh3d(cube.clone()),
                        MeshMaterial3d(grey.clone()),
                        Transform::from_xyz(x, 4.0, z),
                        Turn(0.5 + (i % 7) as f32 * 0.2),
                    ))
                    .with_children(|group| {
                        for k in 0..4 {
                            let angle = k as f32 * std::f32::consts::FRAC_PI_2;
                            group.spawn((
                                Mesh3d(cube.clone()),
                                MeshMaterial3d(grey.clone()),
                                Transform::from_xyz(angle.cos() * 1.2, 0.0, angle.sin() * 1.2),
                                Turn(1.5),
                            ));
                        }
                    });
            }
        }
        Scene::Lights => {
            for (x, z) in grid(3_000, 2.0) {
                commands.spawn((Mesh3d(cube.clone()), MeshMaterial3d(grey.clone()), Transform::from_xyz(x, 0.0, z)));
            }
            let env = |name: &str, default: usize| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
            let shadows = env("BENCH_LIGHT_SHADOWS", 1) == 1;
            for (i, (x, z)) in grid(env("BENCH_POINT_LIGHTS", 64), 13.0).enumerate() {
                commands.spawn((
                    PointLight {
                        shadow_maps_enabled: shadows,
                        intensity: 400_000.0,
                        range: 14.0,
                        color: Color::hsl(i as f32 * 37.0, 0.7, 0.6),
                        ..default()
                    },
                    Transform::from_xyz(x, 3.0, z),
                ));
            }
            for (x, z) in grid(env("BENCH_SPOT_LIGHTS", 8), 30.0) {
                commands.spawn((
                    SpotLight { shadow_maps_enabled: shadows, intensity: 2_000_000.0, range: 40.0, ..default() },
                    Transform::from_xyz(x, 12.0, z).looking_at(Vec3::new(x + 4.0, 0.0, z), Vec3::Y),
                ));
            }
            camera = Transform::from_xyz(-35.0, 28.0, 35.0).looking_at(Vec3::ZERO, Vec3::Y);
        }
        Scene::Physics => {
            // Layers of 20 × 20 boxes, 1 m apart, each layer turned and shifted a little, so the
            // boxes tumble onto each other while the frames are measured.
            for i in 0..bodies() {
                let (layer, place) = (i / 400, i % 400);
                let shift = (layer % 2) as f32 * 0.5;
                let (x, z) = ((place % 20) as f32 - 9.5 + shift, (place / 20) as f32 - 9.5 + shift);
                commands.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(grey.clone()),
                    Transform::from_xyz(x, 1.0 + layer as f32 * 1.0, z)
                        .with_rotation(Quat::from_euler(EulerRot::XYZ, i as f32 * 0.7, i as f32 * 1.3, i as f32 * 0.4)),
                    RigidBody::Dynamic,
                    Collider::Cuboid { half_size: Vec3::splat(0.3) },
                ));
            }
            camera = Transform::from_xyz(-25.0, 20.0, 25.0).looking_at(Vec3::ZERO, Vec3::Y);
        }
        Scene::Characters => {
            for (x, z) in grid(400, 2.5) {
                commands.spawn((
                    Animator { model: "models/Fox.glb".into(), play: "Run".into(), ..default() },
                    Transform::from_xyz(x, 0.0, z).with_scale(Vec3::splat(0.02)),
                ));
            }
            camera = Transform::from_xyz(-30.0, 22.0, 30.0).looking_at(Vec3::ZERO, Vec3::Y);
        }
        Scene::City => {
            camera = Transform::from_xyz(-120.0, 80.0, 120.0).looking_at(Vec3::ZERO, Vec3::Y);
        }
    }
    // ShadowLodOrigin: shadow detail by distance from this camera (Bevy looks for a camera
    // drawing to a window, and there's none here).
    commands.spawn((Camera3d::default(), RenderTarget::Image(target.into()), camera, ShadowLodOrigin));
}

/// `count` positions on a square grid `spacing` apart, centred on the origin.
fn grid(count: usize, spacing: f32) -> impl Iterator<Item = (f32, f32)> {
    let side = (count as f32).sqrt().ceil() as usize;
    let offset = (side as f32 - 1.0) * spacing / 2.0;
    (0..count).map(move |i| ((i % side) as f32 * spacing - offset, (i / side) as f32 * spacing - offset))
}

fn wave(time: Res<Time>, mut waves: Query<(&Wave, &mut Transform)>) {
    let t = time.elapsed_secs();
    waves.par_iter_mut().for_each(|(wave, mut transform)| {
        transform.translation = wave.base + Vec3::Y * (t * 2.0 + wave.phase).sin() * 0.5;
        transform.rotation = Quat::from_rotation_y(t + wave.phase);
    });
}

fn turn(time: Res<Time>, mut turning: Query<(&Turn, &mut Transform)>) {
    for (turn, mut transform) in &mut turning {
        transform.rotate_y(turn.0 * time.delta_secs());
    }
}

fn frame_started(mut bench: ResMut<Bench>) {
    bench.frame_start = Some(Instant::now());
}

fn frame_finished(
    mut bench: ResMut<Bench>,
    meshes: Query<&ViewVisibility, With<Mesh3d>>,
    animators: Query<&AnimatorStatus>,
    lights: Query<(Option<&PointLight>, Option<&SpotLight>)>,
    bodies: Query<(&GlobalTransform, &LinearVelocity), With<RigidBody>>,
    #[cfg(feature = "avian")] sleeping: Query<Has<z3d_engine::physics::avian3d::prelude::Sleeping>, With<RigidBody>>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = Instant::now();
    bench.frame += 1;
    let bench = &mut *bench;
    match bench.load {
        None => {
            // Loaded: every mesh there and drawn, every animator playing, no shader left to
            // compile, for SETTLE_FRAMES frames in a row.
            let count = meshes.iter().count();
            let ready = count >= bench.scene.meshes()
                && count == bench.last_meshes
                && animators.iter().all(|a| a.ready)
                && bench.compiling.load(Ordering::Relaxed) == 0;
            bench.last_meshes = count;
            bench.settled = if ready { bench.settled + 1 } else { 0 };
            if bench.settled >= SETTLE_FRAMES {
                bench.load = Some(bench.started.elapsed());
                bench.render_times.lock().unwrap().clear();
                bench.gpu_waits.lock().unwrap().clear();
            }
            if bench.started.elapsed() > Duration::from_secs(300) {
                panic!("not loaded after 5 minutes: {count} meshes, {} shaders compiling", bench.compiling.load(Ordering::Relaxed));
            }
        }
        Some(load) => {
            if let Some(last) = bench.last_frame_end {
                bench.frame_times.push(now - last);
            }
            if let Some(start) = bench.frame_start {
                bench.main_times.push(now - start);
            }
            if bench.frame_times.len() >= bench.measure {
                let visible = meshes.iter().filter(|v| v.get()).count();
                #[cfg(feature = "avian")]
                if std::env::var_os("BENCH_SLEEPING").is_some() {
                    let asleep = sleeping.iter().filter(|s| *s).count();
                    eprintln!("avian: {asleep} of {} bodies asleep", sleeping.iter().count());
                }
                // Point and spot lights casting shadows (after z3d's shadow budget).
                let (mut points, mut spots) = (0, 0);
                for (point, spot) in &lights {
                    points += point.is_some_and(|l| l.shadow_maps_enabled) as usize;
                    spots += spot.is_some_and(|l| l.shadow_maps_enabled) as usize;
                }
                let mean = |samples: &[Duration]| samples.iter().map(Duration::as_secs_f64).sum::<f64>() / samples.len().max(1) as f64;
                let mut render_times = bench.render_times.lock().unwrap().clone();
                let (frame, main, render) = (mean(&bench.frame_times), mean(&bench.main_times), mean(&render_times));
                let mut gpu_waits = bench.gpu_waits.lock().unwrap().clone();
                let bound = if mean(&gpu_waits) > 0.2 * frame {
                    "gpu"
                } else if main >= render {
                    "main"
                } else {
                    "render"
                };
                println!(
                    "{{\"scene\":\"{:?}\",\"meshes\":{},\"visible\":{visible},\"shadowed_lights\":[{points},{spots}],\"load_s\":{:.2},\"frame_ms\":{},\"main_ms\":{},\"render_ms\":{},\"gpu_wait_ms\":{},\"bound\":\"{bound}\",\"physics\":\"{PHYSICS}\",\"physics_ms\":{},\"fell_through\":{},\"mean_speed\":{:.4}}}",
                    bench.scene,
                    meshes.iter().count(),
                    load.as_secs_f64(),
                    stats(&mut bench.frame_times),
                    stats(&mut bench.main_times),
                    stats(&mut render_times),
                    stats(&mut gpu_waits),
                    stats(&mut bench.physics_times),
                    bodies.iter().filter(|(t, _)| t.translation().y < -1.0).count(),
                    bodies.iter().map(|(_, v)| v.0.length()).sum::<f32>() / bodies.iter().count().max(1) as f32,
                );
                exit.write(AppExit::Success);
            }
        }
    }
    bench.last_frame_end = Some(now);
}

/// Mean, median and 99th percentile in milliseconds, as JSON.
fn stats(samples: &mut [Duration]) -> String {
    if samples.is_empty() {
        return "null".into();
    }
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mean = samples.iter().map(|d| ms(*d)).sum::<f64>() / samples.len() as f64;
    let median = ms(samples[samples.len() / 2]);
    let p99 = ms(samples[(samples.len() * 99 / 100).min(samples.len() - 1)]);
    format!("{{\"mean\":{mean:.3},\"median\":{median:.3},\"p99\":{p99:.3}}}")
}
