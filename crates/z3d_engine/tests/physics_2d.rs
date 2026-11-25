//! 2D physics through z3d's interface, in pixels (`length_unit = 100`), on the 2D engine
//! the test is built with: `--features avian2d` or `--features rapier2d`.
#![cfg(any(feature = "avian2d", feature = "rapier2d"))]

use std::time::Duration;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_engine::physics::{PhysicsPlugin, PhysicsSettings};
use z3d_engine::prelude::*;

#[test]
fn a_ball_falls_onto_the_ground_in_pixels() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        TransformPlugin,
        PhysicsPlugin { settings: Some(PhysicsSettings { length_unit: 100.0, ..PhysicsSettings::compiled().unwrap() }) },
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    app.finish();
    app.cleanup();
    let ground = app
        .world_mut()
        .spawn((Collider::Polyline { points: vec![Vec2::new(-500.0, 0.0), Vec2::new(500.0, 0.0)] }, Transform::default()))
        .id();
    let ball = app
        .world_mut()
        .spawn((RigidBody::Dynamic, Collider::Circle { radius: 20.0 }, Transform::from_xyz(0.0, 300.0, 0.0)))
        .id();
    app.world_mut().spawn((RigidBody::Dynamic, Collider::Sphere { radius: 1.0 }, Transform::from_xyz(200.0, 300.0, 0.0)));
    for _ in 0..240 {
        app.update();
    }
    let y = app.world().get::<Transform>(ball).unwrap().translation.y;
    assert!((y - 20.0).abs() < 1.0, "the ball rests on the ground: y = {y}");
    let hit = app
        .world_mut()
        .run_system_once(|physics: Physics| physics.cast_ray(Vec3::new(0.0, 500.0, 0.0), Dir3::NEG_Y, 1000.0, &default()))
        .unwrap()
        .expect("a ray down hits the ball");
    assert_eq!(hit.entity, ball);
    assert!((hit.distance - 460.0).abs() < 1.0, "{hit:?}");
    let touching = app.world_mut().run_system_once(move |physics: Physics| physics.touching(ball)).unwrap();
    assert_eq!(touching, vec![ground]);
    let below_wrong = app
        .world_mut()
        .run_system_once(|physics: Physics| physics.cast_ray(Vec3::new(200.0, 500.0, 0.0), Dir3::NEG_Y, 1000.0, &default()))
        .unwrap();
    assert_eq!(below_wrong.map(|h| h.entity), Some(ground), "a 3D shape isn't used in 2D, so the ray passes it");
}

#[test]
fn joints_work_in_2d() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        TransformPlugin,
        PhysicsPlugin { settings: Some(PhysicsSettings { length_unit: 100.0, ..PhysicsSettings::compiled().unwrap() }) },
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    app.finish();
    app.cleanup();
    // A wheel turned by its motor, a slider along X, and a rope 200 long.
    let wheel = app
        .world_mut()
        .spawn((
            RigidBody::Dynamic,
            GravityScale(0.0),
            Collider::Rectangle { half_size: Vec2::new(50.0, 5.0) },
            Transform::from_xyz(0.0, 500.0, 0.0),
            Joint { kind: JointKind::Hinge, motor: Some(JointMotor { speed: 90.0, max_force: 1.0e9, ..default() }), ..default() },
        ))
        .id();
    let slider = app
        .world_mut()
        .spawn((
            RigidBody::Dynamic,
            Collider::Rectangle { half_size: Vec2::new(20.0, 20.0) },
            Transform::from_xyz(300.0, 500.0, 0.0),
            Joint { kind: JointKind::Slider, axis: Vec3::X, limits: Some(Vec2::new(-50.0, 50.0)), ..default() },
        ))
        .id();
    let swing = app
        .world_mut()
        .spawn((
            RigidBody::Dynamic,
            Collider::Circle { radius: 10.0 },
            Transform::from_xyz(-400.0, 500.0, 0.0),
            Joint { kind: JointKind::Distance, to_anchor: Vec3::new(-600.0, 500.0, 0.0), ..default() },
        ))
        .id();
    for _ in 0..60 {
        app.update();
    }
    let angle = app.world().get::<JointState>(wheel).unwrap().angle;
    assert!((70.0..100.0).contains(&angle), "the wheel turned about 90° in a second: {angle}");
    let wheel_at = app.world().get::<Transform>(wheel).unwrap().translation;
    assert!(wheel_at.truncate().distance(Vec2::new(0.0, 500.0)) < 1.0, "around its own centre: {wheel_at}");
    let slid = app.world().get::<Transform>(slider).unwrap().translation;
    assert!((slid.y - 500.0).abs() < 1.0, "the slider doesn't fall, only slides along X: {slid}");
    let rope = app.world().get::<Transform>(swing).unwrap().translation.truncate().distance(Vec2::new(-600.0, 500.0));
    assert!((rope - 200.0).abs() < 2.0, "the rope keeps the ball 200 from its end: {rope}");
    assert!(app.world().get::<Transform>(swing).unwrap().translation.y < 450.0, "while it swings down");
}

#[test]
fn characters_walk_and_jump_in_2d() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        TransformPlugin,
        PhysicsPlugin { settings: Some(PhysicsSettings { length_unit: 100.0, ..PhysicsSettings::compiled().unwrap() }) },
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    app.finish();
    app.cleanup();
    let ground = app
        .world_mut()
        .spawn((Collider::Rectangle { half_size: Vec2::new(1000.0, 50.0) }, Transform::from_xyz(0.0, -50.0, 0.0)))
        .id();
    app.world_mut().spawn((Collider::Rectangle { half_size: Vec2::new(20.0, 200.0) }, Transform::from_xyz(400.0, 200.0, 0.0)));
    let player = app
        .world_mut()
        .spawn((
            CharacterController { step_height: 10.0, snap_to_ground: 10.0, ..default() },
            Collider::Capsule2d { radius: 20.0, half_length: 20.0 },
            Transform::from_xyz(0.0, 200.0, 0.0),
        ))
        .id();
    for _ in 0..90 {
        app.update();
    }
    let state = *app.world().get::<CharacterState>(player).unwrap();
    let at = app.world().get::<Transform>(player).unwrap().translation;
    assert!(state.grounded && state.ground == Some(ground), "landed: {state:?} at {at}");
    assert!((at.y - 40.0).abs() < 2.0, "standing on the ground: {at}");
    for _ in 0..180 {
        app.world_mut().get_mut::<LinearVelocity>(player).unwrap().x = 300.0;
        app.update();
    }
    let at = app.world().get::<Transform>(player).unwrap().translation;
    assert!((at.x - 360.0).abs() < 3.0, "walked right to the wall: {at}");
    app.world_mut().get_mut::<LinearVelocity>(player).unwrap().y = 500.0;
    let mut highest: f32 = 0.0;
    for _ in 0..30 {
        app.update();
        highest = highest.max(app.world().get::<Transform>(player).unwrap().translation.y);
    }
    assert!(highest > 120.0, "jumped: {highest}");
}
