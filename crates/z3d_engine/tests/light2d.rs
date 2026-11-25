//! 2D lighting's sums, checked on the CPU (the light map does the same on the GPU): light
//! falling off with distance, cones, ambient, and shadows behind shapes.

use bevy::prelude::*;
use z3d_engine::light2d::{Glow2d, Light2d, Lighting2d, Lighting2dPlugin, NoShadow2d, Occluder2d, light_at};
use z3d_physics::Collider;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin, Lighting2dPlugin)).init_asset::<Image>();
    app.world_mut().spawn((Camera2d, Lighting2d { ambient: Color::srgb(0.0, 0.0, 0.0), ..default() }));
    app
}

/// (Lights in a game are visible as Bevy works it out each frame; a bare test app doesn't, so
/// they're spawned visible.)
fn level(app: &mut App, x: f32, y: f32) -> f32 {
    app.update();
    let c = light_at(app.world_mut(), Vec2::new(x, y));
    0.2126 * c.red + 0.7152 * c.green + 0.0722 * c.blue
}

#[test]
fn light_falls_off_and_walls_cast_shadows() {
    let mut app = app();
    app.world_mut().spawn((Light2d { radius: 100.0, ..default() }, Transform::from_xyz(0.0, 0.0, 0.0), InheritedVisibility::VISIBLE));
    let near = level(&mut app, 10.0, 0.0);
    let far = level(&mut app, 80.0, 0.0);
    assert!(near > far && far > 0.0, "{near} {far}");
    assert_eq!(level(&mut app, 120.0, 0.0), 0.0, "past its reach");

    // A wall between: dark behind it, lit in front.
    let wall = app.world_mut().spawn((Collider::Rectangle { half_size: Vec2::new(5.0, 30.0) }, Transform::from_xyz(40.0, 0.0, 0.0))).id();
    assert_eq!(level(&mut app, 60.0, 0.0), 0.0, "behind the wall");
    assert!(level(&mut app, 30.0, 0.0) > 0.0, "in front of it");
    assert!(level(&mut app, 60.0, 70.0) > 0.0, "beside it (its line to the light clears the wall's corner)");
    // A character behind the wall, with a collider of its own: the wall still shades it.
    let thief = app.world_mut().spawn((Collider::Circle { radius: 6.0 }, Transform::from_xyz(60.0, 0.0, 0.0))).id();
    assert_eq!(level(&mut app, 60.0, 0.0), 0.0, "inside its own shape, behind the wall");
    app.world_mut().entity_mut(thief).despawn();
    // A collider that casts no shadow.
    app.world_mut().entity_mut(wall).insert(NoShadow2d);
    assert!(level(&mut app, 60.0, 0.0) > 0.0);
    app.world_mut().entity_mut(wall).despawn();
    // A shape without a collider.
    app.world_mut().spawn((Occluder2d::Circle { radius: 8.0 }, Transform::from_xyz(-40.0, 0.0, 0.0)));
    assert_eq!(level(&mut app, -60.0, 0.0), 0.0, "behind the round shape");
}

#[test]
fn cones_and_ambient() {
    let mut app = app();
    // A 60° cone pointing up (+Y): the entity's X axis turned 90°.
    app.world_mut().spawn((Light2d { radius: 100.0, cone: 60.0, angle: 90.0, shadows: false, ..default() }, Transform::default(), InheritedVisibility::VISIBLE));
    assert!(level(&mut app, 0.0, 50.0) > 0.2, "in the cone");
    assert_eq!(level(&mut app, 0.0, -50.0), 0.0, "behind it");
    assert_eq!(level(&mut app, 50.0, 10.0), 0.0, "to the side");
    let mut cameras = app.world_mut().query::<&mut Lighting2d>();
    cameras.single_mut(app.world_mut()).unwrap().ambient = Color::srgb(0.5, 0.5, 0.5);
    assert!(level(&mut app, 0.0, -50.0) > 0.2, "the ambient light everywhere");
}

#[test]
fn sprites_in_front_hide_glow() {
    let mut app = app();
    let exit = app.world_mut().spawn((Sprite::from_color(Color::srgb(0.3, 1.0, 0.5), Vec2::splat(50.0)), Glow2d::default(), Transform::from_xyz(0.0, 0.0, -1.0))).id();
    let player = app.world_mut().spawn((Sprite::from_color(Color::srgb(0.3, 0.5, 1.0), Vec2::splat(20.0)), Transform::from_xyz(0.0, 0.0, 1.0))).id();
    let copies = |app: &mut App| {
        let mut q = app.world_mut().query::<(&Name, &ChildOf, &Sprite)>();
        q.iter(app.world()).filter(|(n, ..)| n.as_str() == "z3d: sprite copy").map(|(_, c, s)| (c.parent(), s.color.to_linear())).collect::<Vec<_>>()
    };
    app.update();
    let found = copies(&mut app);
    assert!(found.iter().any(|(p, c)| *p == exit && c.green > 0.5), "the glowing sprite's copy: {found:?}");
    assert!(found.iter().any(|(p, c)| *p == player && c.red == 0.0 && c.green == 0.0 && c.alpha == 1.0), "a black copy of the one in front: {found:?}");
    // Nothing glows any more: no copies.
    app.world_mut().entity_mut(exit).remove::<Glow2d>();
    app.update();
    app.update();
    assert!(copies(&mut app).is_empty(), "{:?}", copies(&mut app));
}
