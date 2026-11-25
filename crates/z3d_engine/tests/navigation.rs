//! Navigation in a running app: navmeshes baked from colliders (with obstacles and areas),
//! paths and reachability, agents walking to targets, and 2D.
#![cfg(feature = "navigation")]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use z3d_engine::navigation::{NavAgent, NavAgentStatus, NavArea, NavArrived, NavConfig, NavObstacle, NavPath, NavState, NavWorld, Navigation, NavigationPlugin};
use z3d_physics::Collider;

fn app(settings: &str, two_d: bool) -> App {
    let config = NavConfig::from_table(&settings.parse().unwrap(), two_d).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, NavigationPlugin { config }))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)));
    app
}

/// Runs frames until the navmesh is built.
fn bake(app: &mut App) {
    let start = Instant::now();
    loop {
        app.update();
        let w = app.world().resource::<NavWorld>();
        if w.built && w.bounds.is_some() {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "the navmesh never got built: {:?}", w.errors);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn path(app: &mut App, from: Vec3, to: Vec3) -> Option<NavPath> {
    app.world_mut().run_system_once(move |nav: Navigation| nav.path(from, to, "")).unwrap()
}

fn cuboid(app: &mut App, center: Vec3, half: Vec3) -> Entity {
    app.world_mut().spawn((Collider::Cuboid { half_size: half }, Transform::from_translation(center))).id()
}

/// A floor, and a wall across it with a gap at one end.
fn level(app: &mut App) {
    cuboid(app, Vec3::new(0.0, -0.1, 0.0), Vec3::new(10.0, 0.1, 10.0));
    cuboid(app, Vec3::new(-1.5, 1.0, 0.0), Vec3::new(8.5, 1.0, 0.2));
}

#[test]
fn paths_go_round_walls_and_obstacles_close_gaps() {
    let mut app = app("[areas]\nwater = 10\n[agents.default]\nradius = 0.4", false);
    level(&mut app);
    bake(&mut app);
    let (from, to) = (Vec3::new(-5.0, 0.0, -4.0), Vec3::new(-5.0, 0.0, 4.0));
    let p = path(&mut app, from, to).expect("a path");
    assert!(p.complete);
    assert!(p.length() > 20.0, "round the wall, through the gap at x 8: {}", p.length());
    assert!(p.points.iter().any(|q| q.x > 7.0), "{:?}", p.points);

    // A crate in the gap: no way through.
    let block = cuboid(&mut app, Vec3::new(8.5, 0.5, 0.0), Vec3::new(1.6, 0.5, 0.6));
    app.world_mut().entity_mut(block).insert(NavObstacle);
    bake(&mut app);
    let reachable = app.world_mut().run_system_once(move |nav: Navigation| nav.reachable(from, to, "")).unwrap();
    assert!(!reachable, "the gap is closed");
    // It moves away: the way opens again.
    app.world_mut().get_mut::<Transform>(block).unwrap().translation = Vec3::new(0.0, 0.5, 6.0);
    bake(&mut app);
    assert!(path(&mut app, from, to).unwrap().complete);
}

#[test]
fn costly_areas_are_gone_round() {
    let mut app = app("[areas]\nwater = 50", false);
    cuboid(&mut app, Vec3::new(0.0, -0.1, 0.0), Vec3::new(10.0, 0.1, 10.0));
    // Water across the middle, but for a dry strip at the far end.
    let water = cuboid(&mut app, Vec3::new(-1.5, 0.0, 0.0), Vec3::new(8.5, 0.5, 1.0));
    app.world_mut().entity_mut(water).insert(NavArea { area: "water".into() });
    bake(&mut app);
    let p = path(&mut app, Vec3::new(-5.0, 0.0, -4.0), Vec3::new(-5.0, 0.0, 4.0)).unwrap();
    assert!(p.complete && p.points.iter().any(|q| q.x > 6.5), "round by the dry strip (from x 7, to the cell): {:?}", p.points);
}

#[test]
fn an_agent_walks_to_its_target() {
    let mut app = app("", false);
    level(&mut app);
    let arrived = Arc::new(Mutex::new(0));
    let seen = arrived.clone();
    app.add_observer(move |_: On<NavArrived>| *seen.lock().unwrap() += 1);
    bake(&mut app);
    let agent = app
        .world_mut()
        .spawn((NavAgent { target: z3d_engine::navigation::NavTarget::Point(Vec3::new(-5.0, 0.0, 4.0)), speed: 5.0, ..default() }, Transform::from_xyz(-5.0, 0.0, -4.0)))
        .id();
    for _ in 0..60 * 20 {
        app.update();
        if app.world().get::<NavAgentStatus>(agent).unwrap().state == NavState::Arrived {
            break;
        }
    }
    let status = app.world().get::<NavAgentStatus>(agent).unwrap().clone();
    assert_eq!(status.state, NavState::Arrived, "{status:?}");
    let at = app.world().get::<Transform>(agent).unwrap().translation;
    assert!(at.distance(Vec3::new(-5.0, 0.0, 4.0)) < 0.5, "{at}");
    assert_eq!(*arrived.lock().unwrap(), 1);

    // The game puts it back at the start (a restart): it stays there, across the wall, and
    // walks back to its target from there.
    app.world_mut().get_mut::<Transform>(agent).unwrap().translation = Vec3::new(-5.0, 0.0, -4.0);
    app.world_mut().get_mut::<NavAgent>(agent).unwrap().target = z3d_engine::navigation::NavTarget::None;
    for _ in 0..10 {
        app.update();
    }
    let at = app.world().get::<Transform>(agent).unwrap().translation;
    assert!(at.distance(Vec3::new(-5.0, 0.0, -4.0)) < 0.3, "back at the start, not pulled to where it was: {at}");
}

#[test]
fn two_d_walls() {
    let mut app = app("bounds = [[-200, -200], [200, 200]]\n[agents.default]\nradius = 8", true);
    // A wall across the middle (the game's XY), with a gap at the right.
    app.world_mut().spawn((Collider::Rectangle { half_size: Vec2::new(150.0, 10.0) }, Transform::from_xyz(-50.0, 0.0, 0.0)));
    bake(&mut app);
    let p = path(&mut app, Vec3::new(-100.0, -100.0, 0.0), Vec3::new(-100.0, 100.0, 0.0)).expect("a path");
    assert!(p.complete);
    assert!(p.points.iter().any(|q| q.x > 100.0), "round the wall's end: {:?}", p.points);
    assert!(p.points.iter().all(|q| q.z == 0.0), "in the XY plane");
}

#[test]
fn links_join_separate_floors() {
    let mut app = app("", false);
    // Two floors with a gap between them.
    cuboid(&mut app, Vec3::new(-5.0, -0.1, 0.0), Vec3::new(4.0, 0.1, 4.0));
    cuboid(&mut app, Vec3::new(5.0, -0.1, 0.0), Vec3::new(4.0, 0.1, 4.0));
    bake(&mut app);
    let (from, to) = (Vec3::new(-6.0, 0.0, 0.0), Vec3::new(6.0, 0.0, 0.0));
    let reach = |app: &mut App| app.world_mut().run_system_once(move |nav: Navigation| nav.reachable(from, to, "")).unwrap();
    assert!(!reach(&mut app));
    app.world_mut().spawn((Name::new("Landing"), Transform::from_xyz(1.5, 0.0, 0.0)));
    app.world_mut().spawn((z3d_engine::navigation::NavLink { to: "Landing".into(), ..default() }, Transform::from_xyz(-1.5, 0.0, 0.0)));
    bake(&mut app);
    assert!(reach(&mut app), "over the jump");
}

#[test]
fn a_crowd_gets_through_a_gap() {
    let mut app = app("", false);
    level(&mut app);
    bake(&mut app);
    let agents: Vec<Entity> = (0..6)
        .map(|i| {
            let start = Vec3::new(-2.0 + i as f32 * 1.2, 0.0, -5.0);
            let goal = Vec3::new(-2.0 + i as f32 * 1.2, 0.0, 5.0);
            app.world_mut().spawn((NavAgent { target: z3d_engine::navigation::NavTarget::Point(goal), speed: 4.0, ..default() }, Transform::from_translation(start))).id()
        })
        .collect();
    for _ in 0..60 * 40 {
        app.update();
        if agents.iter().all(|a| app.world().get::<NavAgentStatus>(*a).unwrap().state == NavState::Arrived) {
            break;
        }
    }
    let states: Vec<NavState> = agents.iter().map(|a| app.world().get::<NavAgentStatus>(*a).unwrap().state).collect();
    let detail: Vec<String> = agents.iter().map(|a| format!("{:?} at {}", app.world().get::<NavAgentStatus>(*a).unwrap(), app.world().get::<Transform>(*a).unwrap().translation)).collect();
    assert!(states.iter().all(|s| *s == NavState::Arrived), "{detail:#?}");
    // They kept apart on the way.
    let positions: Vec<Vec3> = agents.iter().map(|a| app.world().get::<Transform>(*a).unwrap().translation).collect();
    for (i, a) in positions.iter().enumerate() {
        for b in &positions[i + 1..] {
            assert!(a.distance(*b) > 0.5, "{a} and {b} overlap");
        }
    }
}
