//! A new Z3D game: a lit cube turning on a floor.
//!
//! The game lives here. On computers `src/main.rs` starts it; phones start it through
//! `#[z3d_engine::main]`.

use z3d_engine::prelude::*;

/// Starts the game.
#[z3d_engine::main]
pub fn main() -> AppExit {
    App::new()
        .add_plugins(Z3dPlugins)
        .add_systems(Startup, setup)
        .add_systems(Update, spin)
        .run()
}

#[derive(Component)]
struct Spin;

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(6.0, 6.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.22, 0.23, 0.26))),
    ));
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::default())),
        MeshMaterial3d(materials.add(Color::srgb(0.80, 0.82, 0.86))),
        Transform::from_xyz(0.0, 0.75, 0.0),
        Spin,
    ));
    commands.spawn((
        PointLight {
            intensity: 2_000_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0),
    ));
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(-2.5, 2.8, 5.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y),
    ));
}

fn spin(time: Res<Time>, mut cubes: Query<&mut Transform, With<Spin>>) {
    for mut transform in &mut cubes {
        transform.rotate_y(time.delta_secs() * 0.8);
    }
}
