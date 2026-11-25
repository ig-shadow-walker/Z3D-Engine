//! Characters: players and other walkers, moved the way games want them to, the same on every
//! engine.
//!
//! A [`CharacterController`] goes on a kinematic body with a collider on the same entity (a
//! capsule, usually). The game sets the character's [`LinearVelocity`](crate::LinearVelocity)
//! (to walk, and to jump: an upward velocity while on the ground); each physics step z3d adds
//! gravity, moves the character, sliding along walls, walking up slopes and steps, and
//! keeping it on the ground going down them, then sets `LinearVelocity` to how it really
//! moved and [`CharacterState`] to whether it stands on the ground. Standing on a body that
//! moves by its velocity (a kinematic platform, a lift, a turntable), it rides along:
//!
//! ```ignore
//! fn walk(input: Res<ButtonInput<KeyCode>>, mut player: Single<(&mut LinearVelocity, &CharacterState)>) {
//!     let (velocity, state) = &mut *player;
//!     velocity.x = if input.pressed(KeyCode::ArrowRight) { 4.0 } else { 0.0 };
//!     if state.grounded && input.just_pressed(KeyCode::Space) {
//!         velocity.y = 5.0;
//!     }
//! }
//! ```

use bevy::prelude::*;

/// Moves this kinematic body as a character: see the module docs (`characters`).
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
#[require(CharacterState, crate::LinearVelocity, crate::RigidBody = crate::RigidBody::Kinematic)]
pub struct CharacterController {
    /// The steepest slope it walks up, in degrees; steeper ones are walls.
    pub max_slope: f32,
    /// The highest step it walks up, in length units. 0 for none.
    pub step_height: f32,
    /// How far down it keeps to the ground when walking down slopes and steps, in length
    /// units. 0 for not at all.
    pub snap_to_ground: f32,
    /// Which way is up for it.
    pub up: Vec3,
    /// Whether it pushes the dynamic bodies it walks into.
    pub push_bodies: bool,
}

impl Default for CharacterController {
    fn default() -> Self {
        CharacterController { max_slope: 45.0, step_height: 0.3, snap_to_ground: 0.2, up: Vec3::Y, push_bodies: true }
    }
}

/// Where a [`CharacterController`]'s character is, kept up to date by z3d.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct CharacterState {
    /// Standing on ground it can walk on (not too steep).
    pub grounded: bool,
    /// The ground's direction, pointing out of it, while grounded.
    pub ground_normal: Vec3,
    /// What it stands on (a collider), while grounded.
    pub ground: Option<Entity>,
}

/// The velocity to move a character with this step: the game's, plus gravity while it's in
/// the air. Standing on the ground, it doesn't fall (keeping to the ground going down slopes
/// is the snapping's job), so walking into a low edge doesn't also press into the floor.
pub(crate) fn velocity_to_move(velocity: Vec3, state: &CharacterState, up: Vec3, gravity: Vec3, dt: f32) -> Vec3 {
    let rising = velocity.dot(up);
    if state.grounded && rising <= 0.0 {
        return velocity - up * rising;
    }
    velocity + gravity * dt
}

/// The character's velocity after moving `moved` in `dt`, having asked to move at `wanted`:
/// how it really moved, without any falling speed while it stands on the ground, and never
/// rising faster than it asked to (so climbing a step doesn't launch it).
pub(crate) fn velocity_after(moved: Vec3, wanted: Vec3, grounded: bool, up: Vec3, dt: f32) -> Vec3 {
    let velocity = moved / dt;
    let rising = velocity.dot(up);
    let kept = if grounded { 0.0 } else { rising.min(wanted.dot(up).max(0.0)) };
    velocity + up * (kept - rising)
}

/// How far a character's collider reaches below its centre, for "up" along +Y (or 0 for a
/// shape z3d can't tell).
#[cfg_attr(not(any(feature = "avian3d", feature = "avian2d")), allow(dead_code))]
pub(crate) fn bottom_of(collider: &crate::Collider) -> f32 {
    use crate::Collider as C;
    match collider {
        C::Sphere { radius } | C::Circle { radius } => *radius,
        C::Capsule { radius, half_length } | C::Capsule2d { radius, half_length } => radius + half_length,
        C::Cylinder { half_height, .. } => *half_height,
        C::Cone { height, .. } => height / 2.0,
        C::Cuboid { half_size } => half_size.y,
        C::Rectangle { half_size } => half_size.y,
        _ => 0.0,
    }
}

/// The push a character walking at `wanted` gives a dynamic body it touches (`normal` points
/// out of the body), so the body moves along at least as fast as the character walks into it.
#[cfg_attr(any(feature = "jolt", feature = "physx"), allow(dead_code))]
pub(crate) fn push(wanted: Vec3, normal: Vec3, body_velocity: Vec3, mass: f32, up: Vec3) -> Option<Vec3> {
    let into = -(normal - up * normal.dot(up)).normalize_or_zero();
    let short = wanted.dot(into) - body_velocity.dot(into);
    (short > 0.0 && into != Vec3::ZERO).then(|| into * short * mass)
}

/// The velocity of what a character stands on, at `point`: its body's velocity, plus its
/// turning (a turntable). Nothing for static ground. Characters move along with it each step,
/// so they ride moving platforms, lifts and turntables moved by their velocity.
pub(crate) fn ground_velocity(
    ground: Option<Entity>,
    point: Vec3,
    body: impl Fn(Entity) -> Option<(crate::RigidBody, Vec3, Vec3, Vec3)>,
    parent: impl Fn(Entity) -> Option<Entity>,
) -> Vec3 {
    // The collider, or the body above it that it belongs to.
    let mut entity = ground;
    for _ in 0..8 {
        let Some(e) = entity else { return Vec3::ZERO };
        if let Some((kind, linear, angular, centre)) = body(e) {
            return if kind == crate::RigidBody::Static { Vec3::ZERO } else { linear + angular.cross(point - centre) };
        }
        entity = parent(e);
    }
    Vec3::ZERO
}

/// [`ground_velocity`] as a system parameter.
#[derive(bevy::ecs::system::SystemParam)]
#[cfg_attr(any(feature = "jolt", feature = "physx"), allow(dead_code))]
pub(crate) struct Ground<'w, 's> {
    bodies: Query<'w, 's, (&'static crate::RigidBody, Option<&'static crate::LinearVelocity>, Option<&'static crate::AngularVelocity>, &'static GlobalTransform), Without<CharacterController>>,
    parents: Query<'w, 's, &'static ChildOf>,
}

#[cfg_attr(any(feature = "jolt", feature = "physx"), allow(dead_code))]
impl Ground<'_, '_> {
    /// How far a character standing on `ground` at `point` is carried this step.
    pub(crate) fn carry(&self, state: &CharacterState, point: Vec3, dt: f32) -> Vec3 {
        if !state.grounded {
            return Vec3::ZERO;
        }
        let body = |e| {
            self.bodies.get(e).ok().map(|(kind, linear, angular, global)| (*kind, linear.map_or(Vec3::ZERO, |v| v.0), angular.map_or(Vec3::ZERO, |v| v.0), global.translation()))
        };
        ground_velocity(state.ground, point, body, |e| self.parents.get(e).ok().map(ChildOf::parent)) * dt
    }
}

/// The direction "up" for a character, never zero.
pub(crate) fn up_of(controller: &CharacterController) -> Vec3 {
    controller.up.try_normalize().unwrap_or(Vec3::Y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standing_characters_dont_fall_and_jumping_ones_rise() {
        let standing = CharacterState { grounded: true, ..default() };
        let gravity = Vec3::new(0.0, -10.0, 0.0);
        let walking = velocity_to_move(Vec3::new(2.0, -3.0, 0.0), &standing, Vec3::Y, gravity, 0.1);
        assert_eq!(walking, Vec3::new(2.0, 0.0, 0.0), "standing, it doesn't fall");
        let jumping = velocity_to_move(Vec3::new(0.0, 5.0, 0.0), &standing, Vec3::Y, gravity, 0.1);
        assert_eq!(jumping, Vec3::new(0.0, 4.0, 0.0), "jumping, gravity slows it");
        let walking = Vec3::new(2.0, 0.0, 0.0);
        assert_eq!(velocity_after(Vec3::new(0.2, -0.05, 0.0), walking, true, Vec3::Y, 0.1), Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(velocity_after(Vec3::new(0.2, -0.05, 0.0), walking, false, Vec3::Y, 0.1), Vec3::new(2.0, -0.5, 0.0));
        let climbed = velocity_after(Vec3::new(0.2, 0.1, 0.0), walking, false, Vec3::Y, 0.1);
        assert_eq!(climbed, Vec3::new(2.0, 0.0, 0.0), "a step up isn't a jump");
        let jumped = velocity_after(Vec3::new(0.0, 0.4, 0.0), Vec3::new(0.0, 4.0, 0.0), false, Vec3::Y, 0.1);
        assert_eq!(jumped, Vec3::new(0.0, 4.0, 0.0));
    }
}
