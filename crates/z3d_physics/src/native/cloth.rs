//! Cloth on Jolt (its soft bodies), for the engine's cloth module: a cloth is a body of its
//! own in the physics world, stepped with everything else. Its vertices follow joints the
//! caller places before each step, and it meets the game's bodies and shapes made only for
//! cloth (a capsule along an arm). Rays, shape casts, overlaps and characters never see
//! cloth or cloth-only shapes.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

pub use super::zj::{ClothBend, ClothSettings, ClothTether};
use super::{Native, array, plain_shape, quat};
use crate::Collider;

/// A cloth in the physics world.
#[derive(Debug)]
pub struct ClothBody {
    id: u32,
}

/// A shape only cloth collides with.
#[derive(Debug)]
pub struct ClothCollider(u32);

/// The physics world's cloth: adding, driving and reading it.
#[derive(SystemParam)]
pub struct ClothPhysics<'w> {
    native: ResMut<'w, Native>,
}

impl ClothPhysics<'_> {
    /// Seconds a physics step takes.
    pub fn step_seconds(&self) -> f32 {
        self.native.dt
    }

    /// The pull of gravity now.
    pub fn gravity(&self) -> Vec3 {
        self.native.gravity.unwrap_or(Vec3::new(0.0, -9.81, 0.0))
    }

    /// Adds a cloth, or says what's wrong with its settings.
    pub fn add(&mut self, settings: &ClothSettings) -> Result<ClothBody, String> {
        self.native.world.add_cloth(settings).map(|id| ClothBody { id })
    }

    /// Takes a cloth out of the world. Its handle is no use after.
    pub fn remove(&mut self, cloth: &ClothBody) {
        self.native.world.remove_body(cloth.id);
        self.native.cloth_ignores.retain(|(id, _)| *id != cloth.id);
    }

    /// Says where the cloth's joints are now, in the world: its vertices follow them through
    /// the next step. `hard` puts every vertex where its joints say and stops it.
    pub fn skin(&mut self, cloth: &ClothBody, joints: &[Mat4], hard: bool) {
        // A Mat4 is 16 numbers, column by column.
        let joints: Vec<[f32; 16]> = joints.iter().map(|m| m.to_cols_array()).collect();
        self.native.world.skin_cloth(cloth.id, &joints, hard);
    }

    /// Every vertex's place and velocity, in the world.
    pub fn read(&self, cloth: &ClothBody, positions: &mut Vec<[f32; 3]>, velocities: &mut Vec<[f32; 3]>) {
        self.native.world.read_cloth(cloth.id, positions, velocities);
    }

    /// Sets every vertex's velocity (held vertices keep theirs).
    pub fn set_velocities(&mut self, cloth: &ClothBody, velocities: &[[f32; 3]]) {
        self.native.world.set_cloth_velocities(cloth.id, velocities);
    }

    /// Puts every vertex at a place in the world, at rest.
    pub fn set_positions(&mut self, cloth: &ClothBody, positions: &[[f32; 3]]) {
        self.native.world.set_cloth_positions(cloth.id, positions);
    }

    /// Puts every vertex at a place in the world, keeping its velocity.
    pub fn carry(&mut self, cloth: &ClothBody, positions: &[[f32; 3]]) {
        self.native.world.carry_cloth(cloth.id, positions);
    }

    /// Changes a living cloth. `max_distance_scale` multiplies every vertex's max distance.
    pub fn set(&mut self, cloth: &ClothBody, iterations: u32, damping: f32, gravity_scale: f32, max_distance_scale: f32) {
        self.native.world.set_cloth(cloth.id, iterations, damping, gravity_scale, max_distance_scale);
    }

    /// Stops stepping a cloth (`true`), or starts again.
    pub fn sleep(&mut self, cloth: &ClothBody, asleep: bool) {
        self.native.world.sleep_cloth(cloth.id, asleep);
    }

    /// Moves a whole cloth along, each vertex keeping its place in it.
    pub fn shift(&mut self, cloth: &ClothBody, by: Vec3) {
        self.native.world.shift_cloth(cloth.id, array(by));
    }

    /// The cloth passes through an entity's body (the character wearing it) from now on:
    /// the body it has, and any made for it later, from that body's first step.
    pub fn ignore(&mut self, cloth: &ClothBody, entity: Entity) {
        let native = &mut *self.native;
        if native.cloth_ignores.contains(&(cloth.id, entity)) {
            return;
        }
        native.cloth_ignores.push((cloth.id, entity));
        if let Some(body) = native.bodies.get(&entity).or_else(|| native.owner_of.get(&entity).and_then(|owner| native.bodies.get(owner))) {
            native.world.ignore_pair(cloth.id, body.id, true);
        }
    }

    /// Adds a shape only cloth collides with (a sphere, box or capsule; a capsule's length
    /// runs along its own Y axis).
    pub fn add_collider(&mut self, shape: &Collider, position: Vec3, rotation: Quat, friction: f32) -> Result<ClothCollider, String> {
        let shape = plain_shape(shape, 1000.0)?;
        match self.native.world.add_cloth_collider(&shape, array(position), quat(rotation), friction) {
            u32::MAX => Err("the physics world is full".into()),
            id => Ok(ClothCollider(id)),
        }
    }

    /// Where a cloth collider is by the end of the next step, so cloth feels how fast it
    /// moves. `jump` puts it there at once.
    pub fn move_collider(&mut self, collider: &ClothCollider, position: Vec3, rotation: Quat, jump: bool) {
        let dt = if jump { 0.0 } else { self.native.dt };
        self.native.world.move_cloth_collider(collider.0, array(position), quat(rotation), dt);
    }

    /// Takes a cloth collider out of the world. Its handle is no use after.
    pub fn remove_collider(&mut self, collider: &ClothCollider) {
        self.native.world.remove_body(collider.0);
    }
}
