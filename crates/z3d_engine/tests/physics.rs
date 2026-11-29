//! Physics through z3d's interface, on the 3D engine the test is built with: bodies from a
//! scene file falling, landing and bouncing, collision messages, ray casts, pushes and
//! determinism. The same tests run on every engine:
//!
//! `cargo test -p z3d_engine --features avian3d --test physics` (or rapier3d, jolt, physx). With the
//! `agent` feature too, also `z3d physics`'s methods.
#![cfg(any(feature = "avian3d", feature = "rapier3d", feature = "jolt", feature = "physx"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::scene::{ScenePatch, ScenePatchInstance};
use bevy::time::TimeUpdateStrategy;
use z3d_engine::physics::{PhysicsPlugin, PhysicsSettings};
use z3d_engine::prelude::*;

const SCENE: &str = r#"
#World
Children [
    #Floor
    Collider::Cuboid { half_size: Vec3 { x: 5.0, y: 0.5, z: 5.0 } }
    Transform::from_xyz(0.0, -0.5, 0.0)
    --
    #Ball
    RigidBody::Dynamic
    Collider::Sphere { radius: 0.5 }
    Transform::from_xyz(0.0, 3.0, 0.0)
    --
    #Bouncy
    RigidBody::Dynamic
    Collider::Sphere { radius: 0.5 }
    Restitution(0.9)
    Transform::from_xyz(-3.0, 3.0, 0.0)
    --
    #Box
    RigidBody::Dynamic
    Collider::Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.5 } }
    Transform::from_xyz(3.0, 0.5, 0.0)
    --
    #Zone
    Sensor
    Collider::Sphere { radius: 1.0 }
    Transform::from_xyz(0.0, 1.5, 0.0)
]
"#;

#[derive(Resource, Default)]
struct Seen {
    started: Vec<(Entity, Entity)>,
    ended: Vec<(Entity, Entity)>,
}

fn record(mut seen: ResMut<Seen>, mut started: MessageReader<CollisionStarted>, mut ended: MessageReader<CollisionEnded>) {
    seen.started.extend(started.read().map(|c| (c.a, c.b)));
    seen.ended.extend(ended.read().map(|c| (c.a, c.b)));
}

fn assets(test: &str, scene: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("physics-{test}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("scene.bsn"), scene).unwrap();
    dir
}

/// A headless app with physics, its clock moving 1/60 s each update, with the scene
/// spawned. Returns the app and the scene's entities by name.
fn app(test: &str) -> (App, impl Fn(&str) -> Entity) {
    app_with(test, SCENE)
}

/// [`app`] with another scene.
fn app_with(test: &str, scene: &str) -> (App, impl Fn(&str) -> Entity) {
    let dir = assets(test, scene);
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
        TransformPlugin,
        bevy::scene::ScenePlugin,
        z3d_engine::scene::SceneFilesPlugin,
        PhysicsPlugin { settings: PhysicsSettings::compiled() },
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)))
    .init_resource::<Seen>()
    .add_systems(Update, record);
    // The agent's physics commands (collision log, collider outlines), when built with them.
    #[cfg(feature = "agent")]
    app.init_asset::<bevy::gizmos::GizmoAsset>().add_plugins(z3d_engine::agent::PhysicsAgentPlugin);
    // As `App::run` does: some plugins finish setting up here.
    app.finish();
    app.cleanup();
    let handle: Handle<ScenePatch> = app.world().resource::<AssetServer>().load("scene.bsn");
    // Placed, as the game's start scene is (its children's places are relative to it).
    let root = app.world_mut().spawn((ScenePatchInstance(handle), Transform::default())).id();
    let start = Instant::now();
    while app.world().get::<Children>(root).is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "the scene didn't spawn");
        // Wait without moving physics on.
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        app.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    let names: Vec<(Entity, String)> =
        app.world_mut().query::<(Entity, &Name)>().iter(app.world()).map(|(e, n)| (e, n.to_string())).collect();
    let find = move |name: &str| names.iter().find(|(_, n)| n == name).unwrap_or_else(|| panic!("no entity {name}")).0;
    (app, find)
}

fn steps(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

fn position(app: &App, entity: Entity) -> Vec3 {
    app.world().get::<Transform>(entity).unwrap().translation
}

fn velocity(app: &App, entity: Entity) -> Vec3 {
    app.world().get::<LinearVelocity>(entity).unwrap().0
}

#[test]
fn bodies_fall_land_and_bounce() {
    let (mut app, find) = app("fall");
    let (ball, bouncy, floor, zone) = (find("Ball"), find("Bouncy"), find("Floor"), find("Zone"));
    steps(&mut app, 2);
    assert!(velocity(&app, ball).y < 0.0, "the ball's velocity says it's falling: {}", velocity(&app, ball));

    // Highest point of the bouncy ball after its first bounce.
    let mut landed_at = None;
    let mut highest_after_bounce: f32 = 0.0;
    for step in 0..240 {
        app.update();
        let y = position(&app, bouncy).y;
        if landed_at.is_none() && velocity(&app, bouncy).y > 0.0 {
            landed_at = Some(step);
        }
        if landed_at.is_some() {
            highest_after_bounce = highest_after_bounce.max(y);
        }
    }
    let ball_y = position(&app, ball).y;
    assert!((ball_y - 0.5).abs() < 0.05, "the ball rests on the floor: y = {ball_y}");
    assert!(velocity(&app, ball).length() < 0.05, "and has stopped: {}", velocity(&app, ball));
    assert!(landed_at.is_some(), "the bouncy ball bounced");
    assert!(highest_after_bounce > 1.5, "and bounced high: {highest_after_bounce}");
    assert_eq!(position(&app, floor), Vec3::new(0.0, -0.5, 0.0), "a collider without a body stays put");

    let seen = app.world().resource::<Seen>();
    let met = |a: Entity, b: Entity| seen.started.iter().any(|&(x, y)| (x, y) == (a, b) || (x, y) == (b, a));
    assert!(met(ball, floor), "collision messages say the ball hit the floor");
    assert!(met(ball, zone), "and passed into the sensor");
    let left = |a: Entity, b: Entity| seen.ended.iter().any(|&(x, y)| (x, y) == (a, b) || (x, y) == (b, a));
    assert!(!left(ball, floor), "the ball still lies on the floor");

    let touching = app.world_mut().run_system_once(move |physics: Physics| physics.touching(ball)).unwrap();
    assert!(touching.contains(&floor), "the ball touches the floor: {touching:?}");
}

#[test]
fn rays_and_shapes_find_colliders() {
    let (mut app, find) = app("rays");
    let (ball, floor, zone) = (find("Ball"), find("Floor"), find("Zone"));
    // Physics has placed everything (no time passes, so nothing moves).
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    steps(&mut app, 1);
    let ball_y = position(&app, ball).y;

    let (first, past_ball, with_sensors, missed) = app
        .world_mut()
        .run_system_once(move |physics: Physics| {
            let down = Dir3::NEG_Y;
            let from = Vec3::new(0.0, 10.0, 0.0);
            (
                physics.cast_ray(from, down, 100.0, &default()),
                physics.cast_ray(from, down, 100.0, &PhysicsFilter::excluding([ball])),
                physics.cast_ray(from, down, 100.0, &PhysicsFilter { include_sensors: true, ..PhysicsFilter::excluding([ball]) }),
                physics.cast_ray(from, Dir3::Y, 100.0, &default()),
            )
        })
        .unwrap();
    let first = first.expect("the ray hits the ball");
    assert_eq!(first.entity, ball);
    assert!((first.distance - (10.0 - ball_y - 0.5)).abs() < 1e-3, "{first:?}");
    assert!((first.normal - Vec3::Y).length() < 1e-3, "{first:?}");
    let past_ball = past_ball.expect("past the ball the ray hits the floor");
    assert_eq!(past_ball.entity, floor);
    assert!((past_ball.distance - 10.0).abs() < 1e-3, "{past_ball:?}");
    assert_eq!(with_sensors.map(|h| h.entity), Some(zone), "sensors count when asked");
    assert_eq!(missed, None, "nothing above");

    let all = app.world_mut().run_system_once(|physics: Physics| physics.cast_ray_all(Vec3::new(0.0, 10.0, 0.0), Dir3::NEG_Y, 100.0, &default())).unwrap();
    assert_eq!(all.iter().map(|h| h.entity).collect::<Vec<_>>(), vec![ball, floor], "every hit, nearest first");

    let (shape_hit, overlapping) = app
        .world_mut()
        .run_system_once(|physics: Physics| {
            let probe = Collider::Sphere { radius: 0.25 };
            (
                physics.cast_shape(&probe, Vec3::new(0.0, 10.0, 0.0), Quat::IDENTITY, Dir3::NEG_Y, 100.0, &default()),
                physics.overlaps(&probe, Vec3::new(3.0, 0.5, 0.0), Quat::IDENTITY, &default()),
            )
        })
        .unwrap();
    let shape_hit = shape_hit.expect("a falling sphere meets the ball");
    assert_eq!(shape_hit.entity, ball);
    assert!((shape_hit.distance - (10.0 - ball_y - 0.75)).abs() < 1e-2, "{shape_hit:?}");
    assert_eq!(overlapping, vec![find("Box")]);
}

#[test]
fn pushes_and_velocities_move_bodies() {
    let (mut app, find) = app("push");
    let boxed = find("Box");
    steps(&mut app, 30);
    let before = position(&app, boxed);
    app.world_mut().commands().entity(boxed).apply_impulse(Vec3::new(0.0, 5.0, 0.0));
    steps(&mut app, 1);
    assert!(velocity(&app, boxed).y > 1.0, "the push sends the box up: {}", velocity(&app, boxed));

    steps(&mut app, 120);
    app.world_mut().get_mut::<LinearVelocity>(boxed).unwrap().0 = Vec3::new(2.0, 0.0, 0.0);
    steps(&mut app, 10);
    assert!(position(&app, boxed).x > before.x + 0.2, "setting the velocity moves it: {}", position(&app, boxed));

    app.world_mut().resource_mut::<Gravity>().0 = Vec3::new(0.0, 9.81, 0.0);
    steps(&mut app, 60);
    assert!(position(&app, boxed).y > 2.0, "gravity changed to up: {}", position(&app, boxed));
}

#[test]
fn the_same_steps_give_the_same_result() {
    let run = |test: &str| {
        let (mut app, find) = app(test);
        let (ball, bouncy, boxed) = (find("Ball"), find("Bouncy"), find("Box"));
        app.world_mut().commands().entity(boxed).apply_impulse(Vec3::new(-1.0, 3.0, 0.5));
        steps(&mut app, 200);
        [position(&app, ball), position(&app, bouncy), position(&app, boxed)]
    };
    assert_eq!(run("same-a"), run("same-b"));
}

/// A heightfield written in a scene file, as small ones can be (terrain builds its own in
/// code): 3 by 3 samples 2 apart, flat at 0.25, its centre 1 below the world's.
const HEIGHTFIELD_SCENE: &str = r#"
#World
Children [
    #Ground
    Collider::Heightfield { heights: [0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25], columns: 3, rows: 3, scale: Vec3 { x: 2.0, y: 1.0, z: 2.0 }, holes: [] }
    Transform::from_xyz(0.0, -1.0, 0.0)
    --
    #Ball
    RigidBody::Dynamic
    Collider::Sphere { radius: 0.25 }
    Transform::from_xyz(-1.5, 2.0, 1.5)
]
"#;

#[test]
fn a_heightfield_from_a_scene_file_holds_a_ball() {
    let (mut app, find) = app_with("heightfield", HEIGHTFIELD_SCENE);
    let (ground, ball) = (find("Ground"), find("Ball"));
    assert!(matches!(app.world().get::<Collider>(ground), Some(Collider::Heightfield { columns: 3, rows: 3, .. })));
    steps(&mut app, 180);
    let y = position(&app, ball).y;
    assert!((y + 0.5).abs() < 0.05, "the ball rests on the heightfield: y = {y}");
    let hit = app.world_mut().run_system_once(|physics: Physics| physics.cast_ray(Vec3::new(1.1, 5.0, -0.7), Dir3::NEG_Y, 10.0, &default())).unwrap();
    assert_eq!(hit.map(|h| (h.entity, (h.point.y * 1000.0).round() / 1000.0)), Some((ground, -0.75)), "a ray meets it where it's written");
}

/// `z3d physics`'s methods, as agents call them, on the same scene.
#[cfg(feature = "agent")]
#[test]
fn agent_commands_look_into_physics_and_push_it() {
    use serde_json::{Value, json};
    use z3d_engine::agent::methods;

    fn call<M>(app: &mut App, method: impl IntoSystem<In<Option<Value>>, bevy::remote::BrpResult, M> + 'static, params: Value) -> Result<Value, String> {
        app.world_mut().run_system_cached_with(method, Some(params)).unwrap().map_err(|e| e.message)
    }
    let ends = |address: &Value, name: &str| address.as_str().is_some_and(|a| a.ends_with(name));

    let (mut app, find) = app("agent");
    steps(&mut app, 120);

    let info = call(&mut app, methods::physics, json!({})).unwrap();
    assert_eq!(info["bodies"], json!({ "dynamic": 3, "kinematic": 0, "static": 0 }), "{info}");
    assert_eq!((info["colliders"].as_u64(), info["sensors"].as_u64()), (Some(5), Some(1)), "{info}");
    assert_eq!(info["gravity"], json!([0.0, -9.81, 0.0]));
    assert!(info["touching_pairs"].as_u64().unwrap() >= 3, "three bodies lie on the floor: {info}");

    // A ray from above hits the ball; from the ball (which is left out), the floor.
    let ray = call(&mut app, methods::physics_ray, json!({ "from": [0.0, 10.0, 0.0], "direction": [0.0, -1.0, 0.0] })).unwrap();
    assert!(ends(&ray["hits"][0]["collider"], "Ball"), "{ray}");
    assert_eq!(ray["hits"][0]["normal"], json!([0.0, 1.0, 0.0]));
    let below = call(&mut app, methods::physics_ray, json!({ "from": "Ball", "direction": [0.0, -1.0, 0.0] })).unwrap();
    assert!(ends(&below["hits"][0]["collider"], "Floor"), "{below}");
    assert!((below["hits"][0]["distance"].as_f64().unwrap() - 0.5).abs() < 0.05, "the ball's centre is 0.5 above the floor: {below}");
    let all = call(&mut app, methods::physics_ray, json!({ "from": [0.0, 10.0, 0.0], "direction": [0.0, -1.0, 0.0], "all": true, "sensors": true })).unwrap();
    assert_eq!(all["hits"].as_array().unwrap().len(), 3, "the zone, the ball and the floor: {all}");
    let excluded = call(&mut app, methods::physics_ray, json!({ "from": [0.0, 10.0, 0.0], "direction": [0.0, -1.0, 0.0], "exclude": ["Ball"] })).unwrap();
    assert!(ends(&excluded["hits"][0]["collider"], "Floor"), "{excluded}");

    let cast = call(&mut app, methods::physics_cast, json!({ "shape": "Sphere { radius: 0.25 }", "from": [3.0, 10.0, 0.0], "direction": [0.0, -1.0, 0.0] })).unwrap();
    assert!(ends(&cast["hit"]["collider"], "Box"), "{cast}");
    let overlaps = call(&mut app, methods::physics_overlaps, json!({ "shape": "Collider::Sphere { radius: 0.25 }", "at": "Box" })).unwrap();
    assert!(overlaps["colliders"].as_array().unwrap().iter().any(|c| ends(c, "Box")), "{overlaps}");
    let wrong = call(&mut app, methods::physics_overlaps, json!({ "shape": "Sphere { radius: \"big\" }", "at": [0.0, 0.0, 0.0] })).unwrap_err();
    assert!(wrong.contains("shape"), "{wrong}");

    let touching = call(&mut app, methods::physics_touching, json!({ "address": "Ball", "with": "Floor" })).unwrap();
    assert_eq!(touching["touches"], json!(true), "{touching}");
    let apart = call(&mut app, methods::physics_touching, json!({ "address": "Ball", "with": "Box" })).unwrap();
    assert_eq!(apart["touches"], json!(false), "{apart}");
    let pairs = call(&mut app, methods::physics_touching, json!({})).unwrap();
    assert!(pairs["pairs"].as_array().unwrap().iter().any(|p| ends(&p[0], "Ball") && ends(&p[1], "Floor")), "{pairs}");

    // Collisions so far, then none new.
    let events = call(&mut app, methods::physics_events, json!({})).unwrap();
    let landed = events["events"].as_array().unwrap().iter().any(|e| e["kind"] == "started" && ends(&e["a"], "Ball") != ends(&e["b"], "Ball"));
    assert!(landed, "{events}");
    assert_eq!(call(&mut app, methods::physics_events, json!({})).unwrap()["events"], json!([]));
    assert!(!call(&mut app, methods::physics_events, json!({ "all": true })).unwrap()["events"].as_array().unwrap().is_empty());

    // Pushes move dynamic bodies only.
    let boxed = find("Box");
    call(&mut app, methods::physics_push, json!({ "address": "Box", "impulse": [0.0, 5.0, 0.0] })).unwrap();
    steps(&mut app, 1);
    assert!(velocity(&app, boxed).y > 1.0, "the push sends the box up: {}", velocity(&app, boxed));
    let refused = call(&mut app, methods::physics_push, json!({ "address": "Floor", "impulse": [0.0, 5.0, 0.0] })).unwrap_err();
    assert!(refused.contains("no RigidBody"), "{refused}");

    let gravity = call(&mut app, methods::physics_gravity, json!({ "gravity": [0.0, -3.0, 0.0] })).unwrap();
    assert_eq!(gravity["gravity"], json!([0.0, -3.0, 0.0]));
    assert_eq!(app.world().resource::<Gravity>().0, Vec3::new(0.0, -3.0, 0.0));

    assert_eq!(call(&mut app, methods::physics_outlines, json!({ "show": true })).unwrap()["shown"], json!(true));
    steps(&mut app, 1);
}

const JOINTS: &str = r#"
#World
Children [
    #Post
    RigidBody::Static
    Collider::Cuboid { half_size: Vec3 { x: 0.1, y: 2.0, z: 0.1 } }
    Transform::from_xyz(0.0, 2.0, 0.0)
    --
    #Pendulum
    RigidBody::Dynamic
    Collider::Sphere { radius: 0.3 }
    Transform::from_xyz(5.0, 4.0, 0.0)
    Joint { kind: JointKind::Distance, to_anchor: Vec3 { x: 3.0, y: 4.0, z: 0.0 } }
    --
    #Door
    RigidBody::Dynamic
    GravityScale(0.0)
    Collider::Cuboid { half_size: Vec3 { x: 0.5, y: 1.0, z: 0.05 } }
    Transform::from_xyz(0.6, 2.0, 0.0)
    Joint { kind: JointKind::Hinge, to: Some(#Post), anchor: Vec3 { x: -0.5, y: 0.0, z: 0.0 }, motor: Some(JointMotor { speed: 90.0, max_force: 1000.0 }) }
    --
    #Drawer
    RigidBody::Dynamic
    GravityScale(0.0)
    Collider::Cuboid { half_size: Vec3 { x: 0.3, y: 0.1, z: 0.3 } }
    Transform::from_xyz(-4.0, 1.0, 0.0)
    Joint { kind: JointKind::Slider, axis: Vec3 { x: 1.0, y: 0.0, z: 0.0 }, limits: Some(Vec2 { x: 0.0, y: 1.0 }), motor: Some(JointMotor { speed: 2.0, max_force: 1000.0 }) }
    --
    #Glued
    RigidBody::Dynamic
    Collider::Cuboid { half_size: Vec3 { x: 0.2, y: 0.2, z: 0.2 } }
    Transform::from_xyz(-4.0, 6.0, 0.0)
    Joint
    --
    #Arm
    RigidBody::Dynamic
    GravityScale(0.0)
    Collider::Cuboid { half_size: Vec3 { x: 0.5, y: 0.05, z: 0.05 } }
    Transform::from_xyz(4.5, 8.0, 0.0)
    Joint { kind: JointKind::Hinge, anchor: Vec3 { x: -0.5, y: 0.0, z: 0.0 }, axis: Vec3 { x: 0.0, y: 0.0, z: 1.0 }, motor: Some(JointMotor { target: Some(45.0), max_force: 1000.0 }) }
    --
    #Gate
    RigidBody::Dynamic
    GravityScale(0.0)
    Collider::Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.05 } }
    Transform::from_xyz(-7.5, 1.0, 0.0)
    Joint { kind: JointKind::Hinge, anchor: Vec3 { x: -0.5, y: 0.0, z: 0.0 }, limits: Some(Vec2 { x: 0.0, y: 45.0 }), motor: Some(JointMotor { speed: 90.0, max_force: 1000.0 }) }
]
"#;

fn state(app: &App, entity: Entity) -> JointState {
    *app.world().get::<JointState>(entity).unwrap()
}

#[test]
fn joints_hold_bodies_together_and_motors_drive_them() {
    let (mut app, find) = app_with("joints", JOINTS);
    let (pendulum, door, drawer, glued, arm) = (find("Pendulum"), find("Door"), find("Drawer"), find("Glued"), find("Arm"));
    steps(&mut app, 60);
    let door_angle = state(&app, door).angle;
    assert!((70.0..100.0).contains(&door_angle), "the door's motor turned it about 90° in a second: {door_angle}");
    let gate_angle = state(&app, find("Gate")).angle;
    assert!((gate_angle - 45.0).abs() < 3.0, "the gate's motor turned it as far as its limit: {gate_angle}");
    steps(&mut app, 120);

    let swing = position(&app, pendulum).distance(Vec3::new(3.0, 4.0, 0.0));
    assert!((swing - 2.0).abs() < 0.05, "the pendulum stays 2 from its pivot: {swing}");
    assert!(position(&app, pendulum).y < 3.5, "and has swung down: {}", position(&app, pendulum));
    assert!((state(&app, pendulum).position - 2.0).abs() < 0.05, "its state says how long it is: {:?}", state(&app, pendulum));
    let drawer_at = state(&app, drawer).position;
    assert!((drawer_at - 1.0).abs() < 0.05, "the drawer slid out to its limit: {drawer_at}");
    assert!((position(&app, drawer).x + 3.0).abs() < 0.05 && (position(&app, drawer).y - 1.0).abs() < 0.01, "along its axis only: {}", position(&app, drawer));
    assert!((position(&app, glued).y - 6.0).abs() < 0.01, "a fixed joint holds the box up: {}", position(&app, glued));
    let arm_angle = state(&app, arm).angle;
    assert!((arm_angle - 45.0).abs() < 3.0, "the arm's motor holds it at 45°: {arm_angle}");
    let tip = app.world().get::<Transform>(arm).unwrap().rotation * Vec3::X;
    assert!(tip.y > 0.6 && tip.x > 0.6, "turned 45° up around Z: {tip}");

    // Changing a motor keeps the joint where it is.
    app.world_mut().get_mut::<Joint>(arm).unwrap().motor = Some(JointMotor { target: Some(-30.0), max_force: 1000.0, ..default() });
    steps(&mut app, 180);
    let arm_angle = state(&app, arm).angle;
    assert!((arm_angle + 30.0).abs() < 3.0, "a new target turns the arm the other way: {arm_angle}");
    let pivot = position(&app, arm) + app.world().get::<Transform>(arm).unwrap().rotation * Vec3::new(-0.5, 0.0, 0.0);
    assert!(pivot.distance(Vec3::new(4.0, 8.0, 0.0)) < 0.02, "around the same pivot: {pivot}");

    // Removing a joint lets the body go.
    app.world_mut().entity_mut(glued).remove::<Joint>();
    steps(&mut app, 30);
    assert!(position(&app, glued).y < 5.5, "without its joint the box falls: {}", position(&app, glued));
}

const CHARACTER: &str = r#"
#World
Children [
    #Ground
    Collider::Cuboid { half_size: Vec3 { x: 20.0, y: 0.5, z: 20.0 } }
    Transform::from_xyz(0.0, -0.5, 0.0)
    --
    #Step
    Collider::Cuboid { half_size: Vec3 { x: 1.0, y: 0.1, z: 3.0 } }
    Transform::from_xyz(3.0, 0.1, 0.0)
    --
    #Wall
    Collider::Cuboid { half_size: Vec3 { x: 0.5, y: 2.0, z: 6.0 } }
    Transform::from_xyz(8.0, 2.0, 0.0)
    --
    #Box
    RigidBody::Dynamic
    Collider::Cuboid { half_size: Vec3 { x: 0.3, y: 0.3, z: 0.3 } }
    Transform::from_xyz(6.9, 0.3, 2.0)
    --
    #Player
    CharacterController
    Collider::Capsule { radius: 0.3, half_length: 0.5 }
    Transform::from_xyz(0.0, 1.5, 0.0)
]
"#;

#[test]
fn characters_walk_climb_steps_stop_at_walls_jump_and_push() {
    let (mut app, find) = app_with("character", CHARACTER);
    let (player, boxed) = (find("Player"), find("Box"));
    let character = |app: &App| *app.world().get::<CharacterState>(player).unwrap();
    // As a game does each frame: the walking velocity in, the rest left to the character.
    let walk = |app: &mut App, x: f32, z: f32| {
        let mut velocity = app.world_mut().get_mut::<LinearVelocity>(player).unwrap();
        velocity.x = x;
        velocity.z = z;
        app.update();
    };

    steps(&mut app, 60);
    assert!(character(&app).grounded, "the character fell and landed: {:?} at {}", character(&app), position(&app, player));
    assert!((position(&app, player).y - 0.8).abs() < 0.05, "standing on the ground: {}", position(&app, player));
    assert!(velocity(&app, player).y.abs() < 1e-3, "not falling while it stands: {}", velocity(&app, player));
    assert_eq!(character(&app).ground, Some(find("Ground")), "on the ground collider");
    assert!(character(&app).ground_normal.y > 0.99, "which faces up: {:?}", character(&app));

    // Walking right: up the step, down again, then the wall.
    let mut on_step: f32 = 0.0;
    for _ in 0..180 {
        walk(&mut app, 3.0, 0.0);
        let at = position(&app, player);
        if (2.6..3.4).contains(&at.x) {
            on_step = on_step.max(at.y);
        }
    }
    assert!((on_step - 1.0).abs() < 0.06, "it walked up onto the step: highest {on_step}");
    let at = position(&app, player);
    assert!((at.x - 7.2).abs() < 0.08, "the wall stopped it: {at}");
    assert!((at.y - 0.8).abs() < 0.05 && character(&app).grounded, "on the ground again after the step: {at} {:?}", character(&app));
    assert!(velocity(&app, player).x.abs() < 0.2, "and its velocity says it's stopped: {}", velocity(&app, player));

    // A jump.
    app.world_mut().get_mut::<LinearVelocity>(player).unwrap().y = 5.0;
    let mut highest: f32 = 0.0;
    for _ in 0..90 {
        walk(&mut app, 0.0, 0.0);
        highest = highest.max(position(&app, player).y);
    }
    assert!(highest > 1.8, "it jumped about 1.27 high: {highest}");
    assert!(character(&app).grounded && (position(&app, player).y - 0.8).abs() < 0.05, "and landed: {}", position(&app, player));

    // Walking into the box pushes it.
    let box_before = position(&app, boxed).z;
    for _ in 0..60 {
        walk(&mut app, 0.0, 3.0);
    }
    assert!(position(&app, boxed).z > box_before + 1.0, "the box was pushed: {} to {}", box_before, position(&app, boxed).z);
}

const PLATFORMS: &str = r#"
#World
Children [
    #Ground
    Collider::Cuboid { half_size: Vec3 { x: 40.0, y: 0.1, z: 40.0 } }
    Transform::from_xyz(0.0, -0.1, 0.0)
    --
    #Slider
    RigidBody::Kinematic
    Collider::Cuboid { half_size: Vec3 { x: 1.5, y: 0.1, z: 1.5 } }
    Transform::from_xyz(-10.0, 1.0, 0.0)
    --
    #SliderRider
    CharacterController
    Collider::Capsule { radius: 0.3, half_length: 0.5 }
    Transform::from_xyz(-10.0, 2.0, 0.0)
    --
    #Lift
    RigidBody::Kinematic
    Collider::Cuboid { half_size: Vec3 { x: 1.5, y: 0.1, z: 1.5 } }
    Transform::from_xyz(0.0, 1.0, 0.0)
    --
    #LiftRider
    CharacterController
    Collider::Capsule { radius: 0.3, half_length: 0.5 }
    Transform::from_xyz(0.0, 2.0, 0.0)
    --
    #Turntable
    RigidBody::Kinematic
    Collider::Cuboid { half_size: Vec3 { x: 2.0, y: 0.1, z: 2.0 } }
    Transform::from_xyz(10.0, 1.0, 0.0)
    --
    #TurntableRider
    CharacterController
    Collider::Capsule { radius: 0.3, half_length: 0.5 }
    Transform::from_xyz(11.2, 2.0, 0.0)
]
"#;

#[test]
fn characters_ride_moving_platforms_lifts_and_turntables() {
    let (mut app, find) = app_with("platforms", PLATFORMS);
    let (slider, lift, turntable) = (find("Slider"), find("Lift"), find("Turntable"));
    let riders = [find("SliderRider"), find("LiftRider"), find("TurntableRider")];
    let grounded = |app: &App, e: Entity| app.world().get::<CharacterState>(e).unwrap().grounded;
    steps(&mut app, 60);
    for rider in riders {
        assert!(grounded(&app, rider), "landed on its platform: {}", position(&app, rider));
    }
    let starts: Vec<Vec3> = riders.iter().map(|r| position(&app, *r)).collect();

    // One second of the slider going +x at 1.5, the lift going up at 1, the turntable turning.
    app.world_mut().get_mut::<LinearVelocity>(slider).unwrap().0 = Vec3::new(1.5, 0.0, 0.0);
    app.world_mut().get_mut::<LinearVelocity>(lift).unwrap().0 = Vec3::new(0.0, 1.0, 0.0);
    app.world_mut().entity_mut(turntable).insert(AngularVelocity(Vec3::new(0.0, 1.0, 0.0)));
    let mut airborne = [0; 3];
    for _ in 0..60 {
        app.update();
        for (i, rider) in riders.iter().enumerate() {
            airborne[i] += usize::from(!grounded(&app, *rider));
        }
    }
    let moved: Vec<Vec3> = riders.iter().zip(&starts).map(|(r, s)| position(&app, *r) - *s).collect();
    assert!((moved[0].x - 1.5).abs() < 0.1 && moved[0].y.abs() < 0.05, "carried along by the slider: {}", moved[0]);
    assert!((moved[1].y - 1.0).abs() < 0.1, "lifted with the lift: {}", moved[1]);
    // A quarter turn would take π/2 s; in 1 s the rider at 1.2 m from the centre goes round
    // 1 radian: from +x towards -z.
    let turned = position(&app, riders[2]) - Vec3::new(10.0, 0.0, 0.0);
    let angle = f32::atan2(-turned.z, turned.x);
    assert!((angle - 1.0).abs() < 0.12 && (turned.xz().length() - 1.2).abs() < 0.1, "round with the turntable: {turned} ({angle} rad)");
    assert!(airborne.iter().all(|n| *n <= 2), "they stayed on their platforms (steps in the air: {airborne:?})");
    for rider in riders {
        assert!(velocity(&app, rider).length() < 0.05, "their own velocity stays theirs: {}", velocity(&app, rider));
    }

    // The lift going down: the rider stays on it rather than falling behind.
    app.world_mut().get_mut::<LinearVelocity>(lift).unwrap().0 = Vec3::new(0.0, -1.0, 0.0);
    let mut down_airborne = 0;
    let top = position(&app, riders[1]).y;
    for _ in 0..45 {
        app.update();
        down_airborne += usize::from(!grounded(&app, riders[1]));
    }
    assert!((top - position(&app, riders[1]).y - 0.75).abs() < 0.1, "down with the lift: {} to {}", top, position(&app, riders[1]).y);
    assert!(down_airborne <= 2, "on the lift going down (steps in the air: {down_airborne})");
}
