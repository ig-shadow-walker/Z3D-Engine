//! [`GroundSnap`]: keeps an entity on the terrain's surface without physics, from the terrain's
//! data (so it works anywhere on the terrain, also where `dynamic` collision isn't built).
//! Terrain3D's advice for characters and enemies far from the collision (`collision.md`, "Enemy
//! Collision"): after gravity, `y = max(y, get_height(position))`.

use bevy::prelude::*;
use bevy::transform::TransformSystems;

use super::TerrainHeight;

/// Keeps this entity on the terrain: each frame its height is set to the ground's under it plus
/// `offset`, before transforms are worked out. For entities moved by their `Transform` (props,
/// NPCs, characters with their own gravity), not physics bodies, and only top-level ones (a
/// child moves with its parent). Outside regions and over holes it's left alone.
///
/// ```text
/// #Villager
/// GroundSnap { offset: 0.9 }               // a capsule's half height
/// --
/// #Hero
/// GroundSnap { only_up: true }             // falls and jumps freely, never sinks in
/// --
/// #Cart
/// GroundSnap { align: true }               // tilts with the slope
/// ```
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct GroundSnap {
    /// Metres from the ground up to the entity's origin.
    pub offset: f32,
    /// Only lifts it when it's below the ground; above, it's free (jumping, falling).
    pub only_up: bool,
    /// Turns it to stand square on the slope, keeping the way it faces; else only its height
    /// changes.
    pub align: bool,
}

pub(super) fn plugin(app: &mut App) {
    app.register_type::<GroundSnap>().add_systems(PostUpdate, snap_to_ground.before(TransformSystems::Propagate));
}

fn snap_to_ground(ground: TerrainHeight, mut snapped: Query<(&GroundSnap, &mut Transform), Without<ChildOf>>) {
    for (snap, mut transform) in &mut snapped {
        let p = transform.translation;
        let Some(height) = ground.height(p) else { continue };
        let y = height + snap.offset;
        if snap.only_up && p.y >= y {
            continue;
        }
        // Written only when it moves, so unmoved entities don't look changed.
        if p.y != y {
            transform.translation.y = y;
        }
        if snap.align
            && let Some(normal) = ground.normal(p)
        {
            let forward = transform.forward().as_vec3();
            let along = forward - normal * forward.dot(normal);
            if along.length_squared() > 1e-6 {
                let rotation = Transform::IDENTITY.looking_to(along, normal).rotation;
                if transform.rotation.angle_between(rotation) > 1e-4 {
                    transform.rotation = rotation;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::TerrainHandle;
    use crate::terrain::collision::tests::hills;
    use crate::terrain::data::TerrainData;
    use crate::terrain::settings::WorldBackground;

    #[test]
    fn ground_snap_keeps_things_on_the_ground() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin)).init_asset::<TerrainData>();
        plugin(&mut app);
        let data = hills(64, 1.0, &[IVec2::ZERO], WorldBackground::None);
        let expect = |x: f32, z: f32| data.surface_height(Vec3::new(x, 0.0, z));
        let (h1, h2) = (expect(10.5, 20.25), expect(30.0, 30.0));
        let handle = app.world_mut().resource_mut::<Assets<TerrainData>>().add(data.clone());
        app.world_mut().spawn(TerrainHandle(handle));
        let stuck = app.world_mut().spawn((GroundSnap { offset: 1.0, ..default() }, Transform::from_xyz(10.5, 50.0, 20.25))).id();
        let free = app.world_mut().spawn((GroundSnap { only_up: true, ..default() }, Transform::from_xyz(30.0, 50.0, 30.0))).id();
        let tilted = app.world_mut().spawn((GroundSnap { align: true, ..default() }, Transform::from_xyz(30.0, -9.0, 30.0))).id();
        let away = app.world_mut().spawn((GroundSnap::default(), Transform::from_xyz(-10.0, 7.0, 5.0))).id();
        app.update();
        let at = |app: &App, e: Entity| *app.world().get::<Transform>(e).unwrap();
        assert!((at(&app, stuck).translation.y - (h1 + 1.0)).abs() < 1e-5);
        assert_eq!(at(&app, free).translation.y, 50.0, "above the ground it's free");
        app.world_mut().get_mut::<Transform>(free).unwrap().translation.y = -3.0;
        app.update();
        assert!((at(&app, free).translation.y - h2).abs() < 1e-5, "below, it's lifted");
        let t = at(&app, tilted);
        assert!((t.translation.y - h2).abs() < 1e-5);
        let normal = data.normal(Vec3::new(30.0, 0.0, 30.0));
        assert!((t.up().as_vec3() - normal).length() < 1e-4, "it stands square on the slope");
        assert_eq!(at(&app, away).translation.y, 7.0, "outside regions it's left alone");
    }
}
