//! Cloth on the graphics card: the compute shader against the Rust solver it is a copy of,
//! and a cloth simulated there through the engine. These need a graphics card; on a
//! machine without one they say so and pass (set `Z3D_REQUIRE_GPU=1` to have them fail
//! instead, where there should be one).
//!
//! `Z3D_REQUIRE_GPU=1 cargo test -p z3d_engine --features cloth,3d --test cloth_gpu`
#![cfg(feature = "cloth")]

use std::fs;
use std::path::Path;
use std::time::Duration;

use bevy::app::PluginsState;
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::time::TimeUpdateStrategy;
use z3d_engine::cloth::colliders::Shape;
use z3d_engine::cloth::def::ClothDef;
use z3d_engine::cloth::gpu::Gpu;
use z3d_engine::cloth::model::{ClothModel, sheet};
use z3d_engine::cloth::solver::{Air, Bend, Constraints, Driver, Pose, Setup, Solver, Tie};
use z3d_engine::cloth::{Cloth, ClothPlugin, ClothStatus, Wind};

/// An app with a renderer and no window (its assets read from `assets`), or none where
/// there's no graphics card.
fn render_app(assets: Option<String>, more: impl FnOnce(&mut App) + std::panic::UnwindSafe) -> Option<App> {
    let made = std::panic::catch_unwind(|| {
        let mut app = App::new();
        let asset_plugin = match assets {
            Some(file_path) => AssetPlugin { file_path, ..default() },
            None => AssetPlugin::default(),
        };
        // What the renderer needs around it, without a window.
        app.add_plugins((
            MinimalPlugins,
            asset_plugin,
            TransformPlugin,
            WindowPlugin { primary_window: None, exit_condition: bevy::window::ExitCondition::DontExit, ..default() },
            RenderPlugin::default(),
            ImagePlugin::default(),
            bevy::mesh::MeshPlugin,
            bevy::camera::CameraPlugin,
        ));
        more(&mut app);
        while app.plugins_state() == PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        app
    });
    match made {
        Ok(app) if app.world().get_resource::<RenderDevice>().is_some_and(Gpu::supported) => Some(app),
        _ => {
            assert!(std::env::var_os("Z3D_REQUIRE_GPU").is_none(), "no graphics card that can run the cloth solver");
            eprintln!("no graphics card that can run the cloth solver here: nothing tested");
            None
        }
    }
}

fn furthest(a: &[Vec3], b: &[Vec3]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(p, q)| p.distance(*q)).fold(0.0, f32::max)
}

/// The same steps on the shader and on the Rust solver.
fn against_the_cpu(text: &str, bend: Bend, tether: Tie, steps: usize, change: impl FnMut(usize, &mut z3d_engine::cloth::solver::Job)) -> Option<Vec<(usize, f32)>> {
    both(text, bend, tether, steps, false, change).map(|(apart, _, _)| apart)
}

/// The nearest two particles get that are further apart than `apart` at rest.
fn nearest_pair(model: &ClothModel, positions: &[Vec3], apart: f32) -> f32 {
    let mut nearest = f32::MAX;
    for i in 0..positions.len() {
        for j in 0..i {
            if model.rest[i].distance(model.rest[j]) > apart {
                nearest = nearest.min(positions[i].distance(positions[j]));
            }
        }
    }
    nearest
}

/// The same steps on both: how far apart they are after some of them, the sheet, and where
/// the shader has it at the end. `folded` starts it with its lower half up against its upper
/// half, a millimetre behind it.
fn both(text: &str, bend: Bend, tether: Tie, steps: usize, folded: bool, mut change: impl FnMut(usize, &mut z3d_engine::cloth::solver::Job)) -> Option<(Vec<(usize, f32)>, ClothModel, Vec<Vec3>)> {
    let app = render_app(None, |_| {})?;
    let gpu = Gpu::new(app.world().resource::<RenderDevice>().clone(), app.world().resource::<RenderQueue>().clone());
    let def = ClothDef::parse(text).unwrap();
    let model = ClothModel::build(&[sheet(24, 30, 0.05)], Vec3::ONE, &def, &[]).unwrap();
    let unit = 1.0 / (def.weight * 9.81);
    let constraints = Constraints::build(&Setup {
        rest: &model.rest,
        inv_mass: &model.inv_mass,
        faces: &model.faces,
        compliance: def.stretch * unit,
        shear_compliance: def.stretch * unit,
        bend_compliance: 0.3 * unit,
        bend,
        tether,
        tether_stretch: 1.0 + def.stretch,
    });
    let origin = Vec3::new(40.0, 3.0, -20.0);
    let middle = (model.min.y + model.max.y) / 2.0;
    let places: Vec<Vec3> = model.rest.iter().map(|p| if folded && p.y < middle - 1.0e-4 { Vec3::new(p.x, 2.0 * middle - p.y, p.z - 0.001) } else { *p }).collect();
    let mut driver = Driver::new(&model, origin);
    let mut solver = Solver::new(constraints.clone(), &model, &places, origin);
    let mut cloth = gpu.add(&constraints, &model, &places);
    let mut back = Vec::new();
    let mut apart = Vec::new();
    for step in 0..steps {
        let mut job = driver.begin(origin);
        driver.skin(&mut job, &model, &constraints, &[Mat4::from_translation(origin)], false, step == 0 && !folded, false);
        change(step, &mut job);
        let compared = step == 0 || step == 9 || step + 1 == steps;
        if compared {
            // What is still on its way back comes first: a step is only read when one of
            // the few buffers for that is free, and on a busy machine they all may be out.
            gpu.collect(&mut cloth, &mut back, true);
        }
        solver.run(&job);
        gpu.run(&mut cloth, &job);
        if compared {
            assert_eq!(gpu.collect(&mut cloth, &mut back, true), Some(step as u64 + 1));
            apart.push((step + 1, furthest(&back, &solver.positions)));
        } else {
            // The others come back unread.
            gpu.collect(&mut cloth, &mut back, false);
        }
    }
    // It did something worth comparing.
    let moved = solver.positions.iter().zip(&model.rest).map(|(p, q)| p.distance(*q)).fold(0.0, f32::max);
    assert!(moved > 0.1, "the sheet didn't move: {moved}");
    Some((apart, model, back))
}

const TOP: &str = "weight = 0.25\nstretch = 0.01\n[pin]\nedge = \"top\"\namount = 0.01\n";

#[test]
fn the_shader_and_the_rust_solver_take_the_same_steps() {
    // Hanging, wind, a ball and a box in the way, bend edges and tethers along the cloth.
    let ball = Pose { shape: Shape::Sphere { radius: 0.3 }, place: Vec3::new(0.2, -0.7, -0.35), turn: Quat::IDENTITY };
    let block = Pose { shape: Shape::Box { half: Vec3::new(0.2, 0.15, 0.1) }, place: Vec3::new(-0.4, -1.2, -0.2), turn: Quat::from_rotation_y(0.5) };
    let rod = Pose { shape: Shape::Capsule { radius: 0.06, half_length: 0.5 }, place: Vec3::new(0.0, -0.4, -0.12), turn: Quat::from_rotation_z(1.2) };
    let wind = Wind { direction: Vec3::new(0.2, 0.0, -1.0), speed: 5.0, gusts: 0.5, turbulence: 0.3, ..Default::default() };
    let Some(apart) = against_the_cpu(TOP, Bend::Distance, Tie::Along, 240, |step, job| {
        job.damping = 0.4;
        job.thickness = 0.01;
        job.settle = 2.0;
        job.colliders.extend([ball, block, rod]);
        job.air = Some(Air { wind: wind.clone(), time: step as f32 / 60.0, drag: 1.0, lift: 0.3 });
    }) else {
        return;
    };
    eprintln!("bend edges, wind and shapes: {apart:?}");
    // One step: the same to a tenth of a millimetre. Then rounding in a different order
    // grows as the cloth flaps: after four seconds they are still within a few centimetres.
    assert!(apart[0].1 < 1.0e-4, "{apart:?}");
    assert!(apart[1].1 < 2.0e-3, "{apart:?}");
    assert!(apart[2].1 < 0.05, "{apart:?}");
}

#[test]
fn the_shader_keeps_folds_and_follows_joints_as_the_rust_solver_does() {
    // Folds (angles between triangles), straight tethers, a reach on every vertex, and
    // being carried, stopped and moved along.
    let text = "weight = 0.25\nstretch = 0.01\n[pin]\nedge = \"top\"\namount = 0.01\nreach = 0.6\nfalloff = 0.5\n[collide]\nbackstop = 0.05\n";
    let Some(apart) = against_the_cpu(text, Bend::Dihedral, Tie::Straight, 120, |step, job| {
        job.damping = 0.4;
        job.gravity = Vec3::new(0.0, -9.81, -3.0);
        if step == 40 {
            job.carry = Vec3::new(0.0, 0.0, 0.05);
        }
        if step == 80 {
            job.all = bevy::math::Affine3A::from_rotation_y(0.3);
            job.stop = true;
        }
    }) else {
        return;
    };
    eprintln!("folds, limits and moves: {apart:?}");
    assert!(apart[0].1 < 1.0e-4, "{apart:?}");
    assert!(apart[1].1 < 1.0e-3, "{apart:?}");
    assert!(apart[2].1 < 0.02, "{apart:?}");
}

#[test]
fn the_shader_keeps_a_cloth_off_itself_as_the_rust_solver_does() {
    // Folded in half, so its halves meet from the first step; the lower one swings down and
    // a floor comes up under it until it lies in a heap.
    let mut far = 0.0;
    let Some((apart, model, places)) = both(TOP, Bend::Distance, Tie::Along, 300, true, |step, job| {
        job.damping = 0.5;
        job.thickness = 0.01;
        job.settle = 2.0;
        job.self_distance = 0.057;
        let up = ((step as f32 - 60.0) / 60.0 * 0.4).clamp(0.0, 0.8);
        job.colliders.push(Pose { shape: Shape::Box { half: Vec3::new(5.0, 0.5, 5.0) }, place: Vec3::new(0.0, -2.1 + up, 0.0), turn: Quat::IDENTITY });
        far = up;
    }) else {
        return;
    };
    let nearest = nearest_pair(&model, &places, 0.057);
    eprintln!("keeping off itself: {apart:?}; in the heap (the floor {far} up) the nearest two are {nearest} apart, of 0.057");
    assert!(apart[0].1 < 1.0e-4, "{apart:?}");
    assert!(apart[1].1 < 2.0e-3, "{apart:?}");
    assert!(nearest > 0.057 * 0.9, "{nearest}");
}

fn sheet_mesh(columns: u32, rows: u32, spacing: f32) -> Mesh {
    let part = sheet(columns, rows, spacing);
    let positions: Vec<[f32; 3]> = part.positions.iter().map(|p| p.to_array()).collect();
    let normals: Vec<[f32; 3]> = part.normals.unwrap().iter().map(|n| n.to_array()).collect();
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(part.indices))
}

fn drawn(app: &App, entity: Entity) -> Vec<Vec3> {
    let handle = &app.world().get::<Mesh3d>(entity).unwrap().0;
    let mesh = app.world().resource::<Assets<Mesh>>().get(handle).unwrap();
    let transform = app.world().get::<GlobalTransform>(entity).unwrap();
    let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("no positions") };
    positions.iter().map(|p| transform.transform_point(Vec3::from_array(*p)) - transform.translation()).collect()
}

#[test]
fn a_cloth_runs_on_the_graphics_card_through_the_engine() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cloth-gpu");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("cloth")).unwrap();
    let text = "weight = 0.25\ndamping = 0.8\n[pin]\nedge = \"top\"\n[[collider]]\nshape = \"sphere\"\nradius = 0.3\noffset = [0, -0.7, -0.4]\n";
    fs::write(dir.join("cloth/gpu.cloth.toml"), format!("solver = \"gpu\"\n{text}")).unwrap();
    fs::write(dir.join("cloth/cpu.cloth.toml"), format!("solver = \"cpu\"\n{text}")).unwrap();
    // A sheet of 1,271 vertices: `auto` keeps it on the CPU.
    fs::write(dir.join("cloth/auto.cloth.toml"), text).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let Some(mut app) = render_app(Some(path), move |app| {
        app.add_plugins((ClothPlugin { wind: Wind { direction: Vec3::NEG_Z, speed: 4.0, gusts: 0.0, turbulence: 0.0, drift: 0.0, ..default() }, physics: false, gpu: true },));
    }) else {
        return;
    };
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(sheet_mesh(30, 40, 0.04));
    let spawn = |app: &mut App, file: &str, x: f32| app.world_mut().spawn((Mesh3d(mesh.clone()), Transform::from_xyz(x, 5.0, 0.0), Cloth::new(format!("cloth/{file}.cloth.toml")))).id();
    let (on_gpu, on_cpu, auto) = (spawn(&mut app, "gpu", 0.0), spawn(&mut app, "cpu", 10.0), spawn(&mut app, "auto", 20.0));
    // Their files load on another thread.
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let start = std::time::Instant::now();
    while [on_gpu, on_cpu, auto].iter().any(|e| !app.world().get::<ClothStatus>(*e).unwrap().ready) {
        app.update();
        for entity in [on_gpu, on_cpu, auto] {
            let status = app.world().get::<ClothStatus>(entity).unwrap();
            assert!(status.error.is_none(), "{:?}", status.error);
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the cloths didn't start");
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = |app: &App, e: Entity| app.world().get::<ClothStatus>(e).unwrap().clone();
    assert_eq!((status(&app, on_gpu).solver.as_str(), status(&app, on_cpu).solver.as_str(), status(&app, auto).solver.as_str()), ("gpu", "z3d", "z3d"));

    // Ten seconds of wind pressing both on their ball. Nothing waits for the graphics card:
    // a frame's cloth is the step that has come back by then.
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 64.0)));
    for n in 0..640 {
        if n == 300 {
            // A jump of 200 m on the way: both go along.
            for entity in [on_gpu, on_cpu] {
                app.world_mut().get_mut::<Transform>(entity).unwrap().translation += Vec3::new(0.0, 30.0, 200.0);
            }
        }
        app.update();
        std::thread::sleep(Duration::from_millis(2));
    }
    let (gpu, cpu) = (status(&app, on_gpu), status(&app, on_cpu));
    assert!(gpu.steps > 600, "steps came back from the graphics card: {}", gpu.steps);
    let (a, b) = (drawn(&app, on_gpu), drawn(&app, on_cpu));
    let ball = Vec3::new(0.0, -0.7, -0.4);
    for (name, places) in [("gpu", &a), ("cpu", &b)] {
        let nearest = places.iter().map(|p| p.distance(ball)).fold(f32::MAX, f32::min);
        assert!(nearest > 0.3 && nearest < 0.36, "{name}: it lies on the ball, not in it: {nearest}");
        assert!(places.iter().all(|p| p.length() < 2.5), "{name}: it came along on the jump");
    }
    let mean = a.iter().zip(&b).map(|(p, q)| p.distance(*q)).sum::<f32>() / a.len() as f32;
    eprintln!("gpu {gpu:?}\ncpu {cpu:?}\napart {} at most, {mean} on average", furthest(&a, &b));
    assert_eq!((gpu.inside_body, cpu.inside_body), (0, 0));
    // They flap in the wind, each its own way by now, about the same place.
    assert!(mean < 0.08 && (gpu.mean_stretch - cpu.mean_stretch).abs() < 0.01, "{mean} apart on average; stretched {} and {} on average", gpu.mean_stretch, cpu.mean_stretch);
}

/// How long a step takes on the CPU and on the graphics card here, for sheets of several
/// sizes (what `solver = "auto"` goes by). Not a check:
/// `cargo test --release -p z3d_engine --features cloth,3d --test cloth_gpu how_long -- --ignored --nocapture`
#[test]
#[ignore]
fn how_long_a_step_takes() {
    let Some(app) = render_app(None, |_| {}) else { return };
    let gpu = Gpu::new(app.world().resource::<RenderDevice>().clone(), app.world().resource::<RenderQueue>().clone());
    let def = ClothDef::parse(TOP).unwrap();
    let wind = Wind { direction: Vec3::NEG_Z, speed: 3.0, ..Default::default() };
    // `Z3D_CLOTH_SELF=1`: with the cloth keeping off itself.
    let itself = std::env::var_os("Z3D_CLOTH_SELF").is_some();
    eprintln!("particles  edges  colours  cpu ms/step  gpu ms/step (of which the CPU's share){}", if itself { "  keeping off itself" } else { "" });
    for side in [16u32, 32, 54, 70, 100, 140, 200] {
        let model = ClothModel::build(&[sheet(side, side, 2.0 / side as f32)], Vec3::ONE, &def, &[]).unwrap();
        let unit = 1.0 / (def.weight * 9.81);
        let constraints = Constraints::build(&Setup {
            rest: &model.rest,
            inv_mass: &model.inv_mass,
            faces: &model.faces,
            compliance: def.stretch * unit,
            shear_compliance: def.stretch * unit,
            bend_compliance: 0.3 * unit,
            bend: Bend::Distance,
            tether: Tie::Along,
            tether_stretch: 1.0 + def.stretch,
        });
        let mut driver = Driver::new(&model, Vec3::ZERO);
        let mut solver = Solver::new(constraints.clone(), &model, &model.rest, Vec3::ZERO);
        let mut cloth = gpu.add(&constraints, &model, &model.rest);
        let ball = Pose { shape: Shape::Sphere { radius: 0.3 }, place: Vec3::new(0.0, -0.8, -0.4), turn: Quat::IDENTITY };
        let steps = 120;
        let jobs: Vec<_> = (0..steps)
            .map(|step| {
                let mut job = driver.begin(Vec3::ZERO);
                driver.skin(&mut job, &model, &constraints, &[Mat4::IDENTITY], false, step == 0, false);
                job.colliders.push(ball);
                job.air = Some(Air { wind: wind.clone(), time: step as f32 / 60.0, drag: 1.0, lift: 0.3 });
                if itself {
                    job.self_distance = model.mean_edge;
                }
                job
            })
            .collect();
        let start = std::time::Instant::now();
        for job in &jobs {
            solver.run(job);
        }
        let cpu = start.elapsed().as_secs_f64() * 1000.0 / steps as f64;
        let mut back = Vec::new();
        // Once through to warm it up, then timed.
        gpu.run(&mut cloth, &jobs[0]);
        gpu.collect(&mut cloth, &mut back, true);
        let start = std::time::Instant::now();
        let mut ours = std::time::Duration::ZERO;
        for job in &jobs {
            let before = std::time::Instant::now();
            gpu.run(&mut cloth, job);
            ours += before.elapsed();
            gpu.collect(&mut cloth, &mut back, false);
        }
        gpu.collect(&mut cloth, &mut back, true);
        let on_gpu = start.elapsed().as_secs_f64() * 1000.0 / steps as f64;
        eprintln!(
            "{:9}  {:5}  {:7}  {:11.3}  {:11.3} ({:.3})",
            model.rest.len(),
            constraints.edges.len(),
            constraints.edge_colors.len(),
            cpu,
            on_gpu,
            ours.as_secs_f64() * 1000.0 / steps as f64
        );
    }
}
