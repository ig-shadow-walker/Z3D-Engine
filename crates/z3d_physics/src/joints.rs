//! Joints: two bodies connected, or a body connected to the world, the same on every engine.
//!
//! A [`Joint`] goes on a body, or on an entity under one (several joints on one body each go
//! on their own child entity, as several colliders do). It connects that body to the body of
//! the entity in `to` — or to the world, when `to` is `None` or `to` has no body:
//!
//! ```text
//! #Door
//! RigidBody::Dynamic
//! Collider::Cuboid { half_size: Vec3 { x: 0.5, y: 1.0, z: 0.05 } }
//! Joint { kind: JointKind::Hinge, to: Some(#Frame), anchor: Vec3 { x: -0.5, y: 0.0, z: 0.0 }, limits: Some(Vec2 { x: 0.0, y: 110.0 }) }
//! ```
//!
//! The joint's point (`anchor`) and axis are in the entity's own space; on the other body
//! they're wherever they are when the joint is made, so the bodies keep the places they
//! have then. Angles are in degrees and measured from that starting pose; [`JointState`]
//! says where the joint is now.

use bevy::prelude::*;
use bevy::transform::helper::TransformHelper;

/// What a [`Joint`] lets move.
#[derive(Reflect, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[reflect(Default, Debug, PartialEq)]
pub enum JointKind {
    /// Nothing: the two bodies move as one.
    #[default]
    Fixed,
    /// Turning around `axis` only, as a door on its hinges. `limits` are angles in degrees.
    Hinge,
    /// Sliding along `axis` only, without turning, as a drawer. `limits` are distances.
    Slider,
    /// Turning any way around the point, as a shoulder. (In 2D, the same as `Hinge`.)
    Ball,
    /// Keeping the two points (`anchor` on this body, `to_anchor` on the other) apart by a
    /// distance between the `limits`, or by the distance they start at: a rope or a rod.
    Distance,
}

/// A motor turning a [`Hinge`](JointKind::Hinge) or moving a [`Slider`](JointKind::Slider).
#[derive(Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Default, Debug, PartialEq)]
pub struct JointMotor {
    /// How fast to turn (degrees a second) or slide (length units a second), when there's no
    /// `target`.
    pub speed: f32,
    /// Where to turn (degrees) or slide to, and hold. `None` keeps turning at `speed`.
    pub target: Option<f32>,
    /// The most force (sliders, newtons) or torque (hinges, newton-metres) it uses.
    pub max_force: f32,
}

impl Default for JointMotor {
    fn default() -> Self {
        JointMotor { speed: 0.0, target: None, max_force: f32::MAX }
    }
}

/// Connects this entity's body (the entity's own, or the nearest above it) to another body,
/// or to the world. See the [module docs](self).
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
#[require(JointState)]
pub struct Joint {
    pub kind: JointKind,
    /// The entity whose body this one is connected to; `None` for the world.
    pub to: Option<Entity>,
    /// The joint's point, in this entity's own space.
    pub anchor: Vec3,
    /// For `Distance`: the point on the other end, in `to`'s own space (or in the world).
    pub to_anchor: Vec3,
    /// The axis a hinge turns around or a slider slides along, in this entity's own space.
    /// Ignored for 2D hinges, which turn around Z.
    pub axis: Vec3,
    /// The range it can move in: degrees for `Hinge`, distances for `Slider` (from where it
    /// started) and `Distance` (between the points). `None`: no limits (`Distance`: the
    /// starting distance, as a rod).
    pub limits: Option<Vec2>,
    pub motor: Option<JointMotor>,
    /// Whether the two bodies still collide with each other. Default: no.
    pub collide: bool,
}

impl Default for Joint {
    fn default() -> Self {
        Joint {
            kind: JointKind::Fixed,
            to: None,
            anchor: Vec3::ZERO,
            to_anchor: Vec3::ZERO,
            axis: Vec3::Y,
            limits: None,
            motor: None,
            collide: false,
        }
    }
}

/// Where a [`Joint`] is now, kept up to date by z3d: a hinge's angle (degrees, from where it
/// started), a slider's position (from where it started), or a distance joint's length.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct JointState {
    pub angle: f32,
    pub position: f32,
}

/// The joint's frames on its two bodies, worked out once from where things are when the joint
/// is made (and again when its kind, bodies, points or axis change), so changing a motor or
/// limits keeps the joint where it is. Each frame's Y axis is the joint's axis.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct JointFrames {
    /// The other body; `None` for the world.
    pub body1: Option<Entity>,
    /// This joint's body.
    pub body2: Entity,
    /// In `body1`'s space (or the world's).
    pub frame1: Isometry3d,
    /// In `body2`'s space.
    pub frame2: Isometry3d,
    /// The distance between the two points when the joint was made.
    pub rest_length: f32,
    /// What it was made from: when these change, the frames are worked out again.
    made_from: (JointKind, Option<Entity>, Vec3, Vec3, Vec3),
}

/// A joint whose settings or frames changed.
pub(crate) type JointChanged = Or<(Changed<Joint>, Changed<JointFrames>)>;

/// The body an entity belongs to: itself, or the nearest entity above it with a `RigidBody`.
pub(crate) fn body_of(entity: Entity, bodies: &Query<(), With<crate::RigidBody>>, parents: &Query<&ChildOf>) -> Option<Entity> {
    std::iter::once(entity).chain(parents.iter_ancestors(entity)).find(|&e| bodies.contains(e))
}

/// The world pose of an entity, worked out from its `Transform`s (its `GlobalTransform` can
/// be a frame behind for a new entity).
fn pose(helper: &TransformHelper, entity: Entity) -> Option<(Vec3, Quat)> {
    let global = helper.compute_global_transform(entity).ok()?;
    let (_, rotation, translation) = global.to_scale_rotation_translation();
    Some((translation, rotation))
}

/// Works out each new or changed joint's frames. Runs before the engine makes its joints.
pub(crate) fn joint_frames(
    mut commands: Commands,
    joints: Query<(Entity, &Joint, Option<&JointFrames>), Changed<Joint>>,
    bodies: Query<(), With<crate::RigidBody>>,
    parents: Query<&ChildOf>,
    helper: TransformHelper,
    settings: Res<crate::PhysicsSettings>,
    mut warned: Local<bevy::platform::collections::HashSet<Entity>>,
) {
    for (entity, joint, frames) in &joints {
        let made_from = (joint.kind, joint.to, joint.anchor, joint.to_anchor, joint.axis);
        if frames.is_some_and(|f| f.made_from == made_from) {
            continue;
        }
        let Some(body2) = body_of(entity, &bodies, &parents) else {
            if warned.insert(entity) {
                warn!("A Joint on {entity} does nothing: it needs a RigidBody on its entity or above it.");
            }
            continue;
        };
        let body1 = joint.to.and_then(|to| body_of(to, &bodies, &parents));
        if body1 == Some(body2) {
            if warned.insert(entity) {
                warn!("A Joint on {entity} connects its body to itself, which does nothing.");
            }
            continue;
        }
        let (Some(here), Some(body2_pose)) = (pose(&helper, entity), pose(&helper, body2)) else { continue };
        let body1_pose = match body1 {
            Some(body1) => match pose(&helper, body1) {
                Some(p) => p,
                None => continue,
            },
            None => (Vec3::ZERO, Quat::IDENTITY),
        };
        let point = here.0 + here.1 * joint.anchor;
        // The joint's frame in the world: its Y axis along the joint's axis. In 2D, frames
        // only turn around Z: a slider's Y axis is its axis in the plane, and hinges turn
        // around Z itself.
        let axis = here.1 * joint.axis.try_normalize().unwrap_or(Vec3::Y);
        let rotation = match (settings.dimensions, joint.kind) {
            (2, JointKind::Slider) => Quat::from_rotation_arc(Vec3::Y, axis.with_z(0.0).try_normalize().unwrap_or(Vec3::Y)),
            (2, _) => Quat::IDENTITY,
            _ => Quat::from_rotation_arc(Vec3::Y, axis),
        };
        // The other end of a distance joint is its own point; for other kinds, the same point.
        let other_point = match (joint.kind, joint.to) {
            (JointKind::Distance, Some(to)) => pose(&helper, to).map_or(point, |(p, r)| p + r * joint.to_anchor),
            (JointKind::Distance, None) => joint.to_anchor,
            _ => point,
        };
        let local = |(position, turn): (Vec3, Quat), at: Vec3| Isometry3d::new(turn.inverse() * (at - position), turn.inverse() * rotation);
        commands.entity(entity).insert(JointFrames {
            body1,
            body2,
            frame1: local(body1_pose, other_point),
            frame2: local(body2_pose, point),
            rest_length: other_point.distance(point),
            made_from,
        });
    }
}

/// Keeps each joint's [`JointState`] up to date, from where its bodies are.
pub(crate) fn joint_states(mut joints: Query<(&Joint, &JointFrames, &mut JointState)>, poses: Query<&GlobalTransform>, settings: Res<crate::PhysicsSettings>) {
    for (joint, frames, mut state) in &mut joints {
        let world = |body: Option<Entity>, frame: Isometry3d| -> Option<(Vec3, Quat)> {
            let (position, rotation) = match body {
                Some(body) => {
                    let (_, r, t) = poses.get(body).ok()?.to_scale_rotation_translation();
                    (t, r)
                }
                None => (Vec3::ZERO, Quat::IDENTITY),
            };
            Some((position + rotation * Vec3::from(frame.translation), rotation * frame.rotation))
        };
        let (Some((p1, r1)), Some((p2, r2))) = (world(frames.body1, frames.frame1), world(Some(frames.body2), frames.frame2)) else { continue };
        let new = match joint.kind {
            JointKind::Hinge => {
                let axis = if settings.dimensions == 2 { Vec3::Z } else { r1 * Vec3::Y };
                let (x1, x2) = (r1 * Vec3::X, r2 * Vec3::X);
                let angle = x1.cross(x2).dot(axis).atan2(x1.dot(x2));
                JointState { angle: angle.to_degrees(), position: 0.0 }
            }
            JointKind::Slider => JointState { angle: 0.0, position: (p2 - p1).dot(r1 * Vec3::Y) },
            JointKind::Distance => JointState { angle: 0.0, position: p1.distance(p2) },
            JointKind::Fixed | JointKind::Ball => JointState::default(),
        };
        // Rounded a little, so a resting joint doesn't count as changing every frame.
        let rounded = |x: f32| (x * 1e4).round() / 1e4;
        let new = JointState { angle: rounded(new.angle), position: rounded(new.position) };
        if *state != new {
            *state = new;
        }
    }
}

/// The joint parts every engine shares: its frames before the engine makes its joints (which
/// run `.after(joint_frames)`), its state after transforms are worked out.
pub(crate) fn add_shared_joint_systems(app: &mut App) {
    app.add_systems(FixedPostUpdate, joint_frames).add_systems(PostUpdate, joint_states.after(TransformSystems::Propagate));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hinge_angle_is_measured_around_its_axis() {
        let r1 = Quat::IDENTITY;
        let r2 = Quat::from_rotation_y(30f32.to_radians());
        let axis = r1 * Vec3::Y;
        let (x1, x2) = (r1 * Vec3::X, r2 * Vec3::X);
        let angle = x1.cross(x2).dot(axis).atan2(x1.dot(x2)).to_degrees();
        assert!((angle - 30.0).abs() < 1e-3, "{angle}");
    }
}
