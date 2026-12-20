//! Cloth drawn as the simulation sees it (`z3d cloth draw`): its edges, the vertices that are
//! held, and the shapes it collides with.

use bevy::prelude::*;

use super::ClothRun;
use super::colliders::Shape;

/// Whether cloth is drawn over the game.
#[derive(Resource, Default)]
pub struct ClothDebug {
    pub show: bool,
}

pub fn draw(mut gizmos: Gizmos, debug: Res<ClothDebug>, runs: Query<&ClothRun>) {
    if !debug.show {
        return;
    }
    let edge = Color::srgba(0.4, 0.9, 1.0, 0.7);
    let held = Color::srgb(1.0, 0.25, 0.2);
    let listed = Color::srgb(1.0, 0.85, 0.2);
    let fitted = Color::srgb(0.5, 1.0, 0.4);
    for run in &runs {
        let Some(live) = &run.live else { continue };
        let place = |i: u32| Vec3::from_array(live.positions[i as usize]);
        for pair in &live.model.edges {
            gizmos.line(place(pair[0]), place(pair[1]), edge);
        }
        let mark = live.model.mean_edge * 0.25;
        for (i, weight) in live.model.inv_mass.iter().enumerate() {
            if *weight == 0.0 {
                gizmos.sphere(Isometry3d::from_translation(place(i as u32)), mark, held);
            }
        }
        for collider in &live.colliders {
            let at = Isometry3d::new(collider.at.0, collider.at.1);
            let color = if collider.fitted { fitted } else { listed };
            match collider.shape {
                Shape::Sphere { radius } => {
                    gizmos.sphere(at, radius, color);
                }
                Shape::Capsule { radius, half_length } => {
                    gizmos.primitive_3d(&Capsule3d::new(radius, half_length * 2.0), at, color);
                }
                Shape::Box { half } => {
                    gizmos.primitive_3d(&Cuboid { half_size: half }, at, color);
                }
            }
        }
    }
}
