//! The heightfield collider on the 3D engine the test is built with: rays land at the right
//! height on samples and between them, a ball comes to rest on it, holes let rays and balls
//! through, changing it rebuilds it, and how long big heightfields take to build. The same
//! tests run on every engine:
//!
//! `cargo test -p z3d_physics --features rapier3d --test heightfield` (or avian3d, jolt, physx).
//! With `-- --nocapture`, the build times are printed.
#![cfg(any(feature = "avian3d", feature = "rapier3d", feature = "jolt", feature = "physx"))]

use std::time::{Duration, Instant};

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_physics::prelude::*;
use z3d_physics::{PhysicsPlugin, PhysicsSettings};

/// Where the heightfield's entity is: its grid is centred here, heights measured from here.
const PLACE: Vec3 = Vec3::new(10.0, -1.0, 5.0);
/// Not square, so Jolt pads it.
const COLUMNS: u32 = 9;
const ROWS: u32 = 7;
/// Samples 1 apart, heights doubled.
const SCALE: Vec3 = Vec3::new(1.0, 2.0, 1.0);
const HOLE: (u32, u32) = (6, 2);

/// The heights, before `SCALE.y`: flat at 0.5 for columns 0 to 3, then a slope rising 0.25 a
/// column, and a bump of 1.5 at sample (1, 5).
fn height(column: u32, row: u32) -> f32 {
    if (column, row) == (1, 5) {
        1.5
    } else if column <= 3 {
        0.5
    } else {
        0.5 + 0.25 * (column - 3) as f32
    }
}

fn ground(holes: bool) -> Collider {
    let heights = (0..ROWS).flat_map(|r| (0..COLUMNS).map(move |c| height(c, r))).collect();
    let holes = if holes { (0..ROWS).flat_map(|r| (0..COLUMNS).map(move |c| (c, r) == HOLE)).collect() } else { Vec::new() };
    Collider::Heightfield { heights, columns: COLUMNS, rows: ROWS, scale: SCALE, holes }
}

/// The world's place over grid place (`column`, `row`) (fractions between samples), and the
/// world height of a raw height there.
fn over(column: f32, row: f32) -> Vec3 {
    PLACE + Vec3::new((column - (COLUMNS - 1) as f32 / 2.0) * SCALE.x, 0.0, (row - (ROWS - 1) as f32 / 2.0) * SCALE.z)
}

fn world_y(raw: f32) -> f32 {
    PLACE.y + raw * SCALE.y
}

/// A headless app with physics, its clock moving 1/60 s each update.
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, PhysicsPlugin { settings: PhysicsSettings::compiled() }))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    app.finish();
    app.cleanup();
    steps(&mut app, 3);
    app
}

fn steps(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

/// A ray straight down over grid place (`column`, `row`).
fn ray_down(app: &mut App, column: f32, row: f32) -> Option<RayHit> {
    let from = over(column, row) + Vec3::Y * 20.0;
    app.world_mut().run_system_once(move |physics: Physics| physics.cast_ray(from, Dir3::NEG_Y, 100.0, &default())).unwrap()
}

#[track_caller]
fn assert_ground_at(app: &mut App, column: f32, row: f32, raw: f32, why: &str) {
    let hit = ray_down(app, column, row).unwrap_or_else(|| panic!("{why}: the ray at ({column}, {row}) hits the ground"));
    let expected = over(column, row).with_y(world_y(raw));
    assert!((hit.point - expected).length() < 2e-3, "{why}: at ({column}, {row}) the ground is at {expected}, the ray hit {}", hit.point);
}

fn ball(app: &mut App, at: Vec3, radius: f32) -> Entity {
    app.world_mut().spawn((RigidBody::Dynamic, Collider::Sphere { radius }, Transform::from_translation(at))).id()
}

#[test]
fn rays_meet_the_ground_on_and_between_samples() {
    let mut app = app();
    let field = app.world_mut().spawn((ground(true), Transform::from_translation(PLACE))).id();
    steps(&mut app, 1);
    // At samples (a hair off them: parry, under Avian and Rapier, can miss a ray that's
    // exactly upright exactly on a line of the grid).
    assert_ground_at(&mut app, 1.001, 1.002, 0.5, "at a sample of the flat part");
    assert_ground_at(&mut app, 7.002, 5.001, 1.5005, "at a sample of the slope");
    assert_ground_at(&mut app, 4.5, 1.25, 0.875, "halfway between samples on the slope");
    // Near the bump, the height between samples depends on which diagonal each square is
    // split along; every engine splits it from (column, row) to (column + 1, row + 1). On the
    // +Z side of that diagonal in square (1, 4) the bump at (1, 5) is a corner: 0.5 + 1.0 *
    // 0.5 - 1.0 * 0.25. On its +X side it isn't: flat. (Split the other way, these would be 1.0
    // and 0.8.)
    assert_ground_at(&mut app, 1.25, 4.5, 0.75, "beside the bump, on the diagonal's +Z side");
    assert_ground_at(&mut app, 1.6, 4.3, 0.5, "beside the bump, on the diagonal's +X side");

    let slope = ray_down(&mut app, 4.5, 1.25).unwrap();
    assert_eq!(slope.entity, field);
    // The slope rises 0.5 a metre (0.25 a column, doubled).
    let normal = Vec3::new(-0.5, 1.0, 0.0).normalize();
    assert!((slope.normal - normal).length() < 1e-3, "the slope's normal is {normal}: {slope:?}");

    // The hole at (6, 2) takes away the six triangles it's a corner of.
    assert_eq!(ray_down(&mut app, 6.0, 2.0), None, "the ray falls through the hole's sample");
    assert_eq!(ray_down(&mut app, 6.5, 2.5), None, "and through the square it starts");
    assert_eq!(ray_down(&mut app, 5.8, 2.2), None, "and through a triangle it's a corner of in the square before");
    // The other triangle of that square doesn't touch the hole: 1.0 + 0.25 * 0.2.
    assert_ground_at(&mut app, 5.2, 2.8, 1.05, "beside the hole, in a triangle without it");
}

#[test]
fn a_ball_rests_on_the_ground_and_falls_through_a_hole() {
    let mut app = app();
    app.world_mut().spawn((ground(true), Transform::from_translation(PLACE)));
    let radius = 0.25;
    let resting = ball(&mut app, over(1.5, 1.5) + Vec3::Y * 2.0, radius);
    let falling = ball(&mut app, over(HOLE.0 as f32, HOLE.1 as f32) + Vec3::Y * 4.0, radius);
    steps(&mut app, 240);

    let rest = app.world().get::<Transform>(resting).unwrap().translation;
    let expected = world_y(0.5) + radius;
    assert!((rest.y - expected).abs() < 0.03, "the ball rests on the ground: y = {}, the surface plus its radius is {expected}", rest.y);
    assert!((rest.xz() - over(1.5, 1.5).xz()).length() < 0.05, "where it landed: {rest}");
    let velocity = app.world().get::<LinearVelocity>(resting).unwrap().0;
    assert!(velocity.length() < 0.05, "and has stopped: {velocity}");

    let fell = app.world().get::<Transform>(falling).unwrap().translation;
    assert!(fell.y < PLACE.y - 5.0, "the ball over the hole fell through it: y = {}", fell.y);
}

#[test]
fn without_holes_the_ground_is_whole() {
    let mut app = app();
    app.world_mut().spawn((ground(false), Transform::from_translation(PLACE)));
    steps(&mut app, 1);
    assert_ground_at(&mut app, 6.001, 2.002, 1.25025, "at the sample that was a hole");
    assert_ground_at(&mut app, 5.8, 2.2, 1.2, "between samples there");
}

#[test]
fn changing_the_heights_rebuilds_the_ground() {
    let mut app = app();
    let field = app.world_mut().spawn((ground(true), Transform::from_translation(PLACE))).id();
    steps(&mut app, 1);
    assert_ground_at(&mut app, 1.5, 1.5, 0.5, "before");
    if let Some(mut collider) = app.world_mut().get_mut::<Collider>(field)
        && let Collider::Heightfield { heights, holes, .. } = collider.as_mut()
    {
        heights.iter_mut().for_each(|h| *h += 1.0);
        holes.clear();
    }
    steps(&mut app, 1);
    assert_ground_at(&mut app, 1.5, 1.5, 1.5, "raised by 1");
    assert_ground_at(&mut app, 6.2, 2.1, 2.3, "the hole filled in");
}

/// Terrain-like heights for a `size` by `size` heightfield, 1 m apart.
fn terrain(size: u32) -> Collider {
    let heights = (0..size)
        .flat_map(|r| (0..size).map(move |c| 20.0 * (c as f32 * 0.05).sin() * (r as f32 * 0.03).cos() + 3.0 * (c as f32 * 0.31 + r as f32 * 0.17).sin()))
        .collect();
    Collider::Heightfield { heights, columns: size, rows: size, scale: Vec3::ONE, holes: Vec::new() }
}

/// How long a physics step takes that builds a heightfield (a Terrain3D region is 64 to 2048
/// samples a side), and one that rebuilds it after an edit. Printed with `--nocapture`.
#[test]
fn big_heightfields_build_quickly() {
    for size in [256, 1024] {
        let mut app = app();
        let collider = terrain(size);
        let start = Instant::now();
        steps(&mut app, 1);
        let plain_step = start.elapsed();
        let field = app.world_mut().spawn((collider, Transform::default())).id();
        let start = Instant::now();
        steps(&mut app, 1);
        let built = start.elapsed();
        let hits = |app: &mut App| {
            app.world_mut().run_system_once(|physics: Physics| physics.cast_ray(Vec3::new(0.3, 100.0, 0.6), Dir3::NEG_Y, 200.0, &default())).unwrap()
        };
        assert!(hits(&mut app).is_some(), "the {size}x{size} heightfield is built");

        // An edit: a brush raising one sample.
        if let Some(mut collider) = app.world_mut().get_mut::<Collider>(field)
            && let Collider::Heightfield { heights, .. } = collider.as_mut()
        {
            heights[(size * size / 2) as usize] += 5.0;
        }
        let start = Instant::now();
        steps(&mut app, 1);
        let rebuilt = start.elapsed();
        assert!(hits(&mut app).is_some(), "and rebuilt");
        println!(
            "{}: {size}x{size} heightfield: step that builds it {:.1} ms, step that rebuilds it after an edit {:.1} ms (a plain step {:.2} ms)",
            z3d_physics::COMPILED.unwrap_or("?"),
            built.as_secs_f64() * 1e3,
            rebuilt.as_secs_f64() * 1e3,
            plain_step.as_secs_f64() * 1e3
        );
        // Generous: a stall would be seconds.
        assert!(built < Duration::from_secs(2) && rebuilt < Duration::from_secs(2), "{size}x{size}: {built:?}, {rebuilt:?}");
    }
}
