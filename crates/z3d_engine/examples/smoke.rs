//! Engine smoke test: renders a lit 3D scene, saves frame 60 to `smoke.png`, then exits.
//! Proves the Bevy fork, the toolchain and the GPU path work.
//!
//! Run with `cargo run -p z3d_engine --example smoke`.

use z3d_engine::bevy::render::view::screenshot::{Screenshot, save_to_disk};
use z3d_engine::prelude::*;

const CAPTURE_FRAME: u32 = 60;
const EXIT_FRAME: u32 = 120;

fn main() -> AppExit {
    App::new()
        .add_plugins(Z3dPlugins::default().set(WindowPlugin {
            primary_window: Some(Window {
                title: "Z3D smoke test".into(),
                resolution: (960, 540).into(),
                ..default()
            }),
            ..default()
        }))
        .add_systems(Startup, setup)
        .add_systems(Update, (spin, capture_then_exit))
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
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.80, 0.82, 0.86),
            metallic: 0.9,
            perceptual_roughness: 0.25,
            ..default()
        })),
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

fn capture_then_exit(mut commands: Commands, mut frame: Local<u32>) {
    *frame += 1;
    if *frame == CAPTURE_FRAME {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk("smoke.png"));
    }
    if *frame == EXIT_FRAME {
        commands.write_message(AppExit::Success);
    }
}
