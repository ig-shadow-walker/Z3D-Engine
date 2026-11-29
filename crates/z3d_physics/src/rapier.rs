//! The Rapier physics engine (2D or 3D) behind z3d's physics components.
//!
//! As with Avian: z3d's components are the ones games and scene files use, and Rapier's
//! counterparts follow them (set before each step when z3d's are added or changed, removed
//! with them). Velocities flow back after each step without counting as a change.
//!
//! Some z3d components map onto one Rapier component together: [`LinearVelocity`] and
//! [`AngularVelocity`] onto `Velocity`, the dampings onto `Damping`, [`ConstantForce`] and
//! [`ConstantTorque`] onto `ExternalForce`. [`Mass`] and [`Density`] become each collider's
//! `ColliderMassProperties` (a body's mass shared between its colliders).
//!
//! [`LinearVelocity`]: crate::LinearVelocity
//! [`AngularVelocity`]: crate::AngularVelocity
//! [`ConstantForce`]: crate::ConstantForce
//! [`ConstantTorque`]: crate::ConstantTorque
//! [`Mass`]: crate::Mass
//! [`Density`]: crate::Density

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

#[cfg(feature = "rapier2d")]
use bevy_rapier2d as rapier;
#[cfg(feature = "rapier3d")]
use bevy_rapier3d as rapier;

use rapier::prelude as rp;

use crate::{
    Collider, CollisionEnded, CollisionStarted, PendingImpulses, PhysicsFilter, PhysicsSettings, RayHit, ShapeHit,
};

#[cfg(feature = "rapier3d")]
type Vector = Vec3;
#[cfg(feature = "rapier2d")]
type Vector = Vec2;
#[cfg(feature = "rapier3d")]
type Rotation = Quat;
#[cfg(feature = "rapier2d")]
type Rotation = f32;

pub(crate) struct RapierBackend {
    pub settings: PhysicsSettings,
}

impl Plugin for RapierBackend {
    fn build(&self, app: &mut App) {
        app.add_plugins(
            rp::RapierPhysicsPlugin::<rp::NoUserData>::default()
                .with_length_unit(self.settings.length_unit)
                .in_schedule(FixedPostUpdate),
        )
        .insert_resource(rp::TimestepMode::Fixed { dt: 1.0 / self.settings.steps_per_second as f32, substeps: 1 });
        mirror::<crate::RigidBody, rp::RigidBody>(app, |b| match b {
            crate::RigidBody::Dynamic => rp::RigidBody::Dynamic,
            crate::RigidBody::Static => rp::RigidBody::Fixed,
            crate::RigidBody::Kinematic => rp::RigidBody::KinematicVelocityBased,
        });
        mirror::<crate::GravityScale, rp::GravityScale>(app, |g| rp::GravityScale(g.0));
        mirror::<crate::LockedAxes, rp::LockedAxes>(app, locked_axes);
        mirror::<crate::Ccd, rp::Ccd>(app, |_| rp::Ccd::enabled());
        mirror::<crate::Friction, rp::Friction>(app, |f| rp::Friction { coefficient: f.0, combine_rule: rp::CoefficientCombineRule::Average });
        mirror::<crate::Restitution, rp::Restitution>(app, |r| rp::Restitution { coefficient: r.0, combine_rule: rp::CoefficientCombineRule::Max });
        mirror::<crate::Sensor, rp::Sensor>(app, |_| rp::Sensor);
        mirror::<crate::CollisionLayers, rp::CollisionGroups>(app, |l| {
            rp::CollisionGroups::new(rp::Group::from_bits_retain(l.member_of), rp::Group::from_bits_retain(l.collides_with))
        });
        app.add_observer(|remove: On<Remove<Collider>>, mut commands: Commands| {
            commands.entity(remove.entity).try_remove::<(rp::Collider, rp::ActiveEvents, rp::ColliderMassProperties)>();
        })
        ;
        // Rapier keeps both dampings in one component, and the constant force and torque in
        // another: removing one of z3d's sets Rapier's from the one left.
        refresh_on_remove::<crate::LinearDamping>(app, damping_of);
        refresh_on_remove::<crate::AngularDamping>(app, damping_of);
        refresh_on_remove::<crate::ConstantForce>(app, force_of);
        refresh_on_remove::<crate::ConstantTorque>(app, force_of);
        app
        .add_systems(
            FixedPostUpdate,
            (
                (colliders, colliders_from_meshes, gravity, damping, forces),
                mass_properties,
                push_velocities,
                apply_impulses,
            )
                .chain()
                .in_set(MirrorSystems)
                .before(rp::PhysicsSet::SyncBackend),
        )
        .add_systems(FixedPostUpdate, (character_controllers, move_characters).chain().after(MirrorSystems).before(rp::PhysicsSet::SyncBackend))
        .add_systems(FixedPostUpdate, character_states.after(rp::PhysicsSet::Writeback))
        .add_observer(|remove: On<Remove<crate::CharacterController>>, mut commands: Commands| {
            commands.entity(remove.entity).try_remove::<(rp::KinematicCharacterController, rp::KinematicCharacterControllerOutput)>();
        })
        .add_systems(FixedPostUpdate, (pull_velocities, collision_messages).after(rp::PhysicsSet::Writeback))
        .add_systems(FixedPostUpdate, joints.after(crate::joints::joint_frames).in_set(MirrorSystems))
        .add_observer(|remove: On<Remove<crate::Joint>>, mut commands: Commands| {
            commands.entity(remove.entity).try_remove::<rp::ImpulseJoint>();
        });
    }
}

// ---------------------------------------------------------------------------------------
// Joints

/// How hard a joint motor drives towards its speed (Rapier's velocity "factor").
const MOTOR_DRIVE: f32 = 100.0;
/// A joint motor holding a target: a spring of 5 Hz, critically damped.
const MOTOR_STIFFNESS: f32 = (std::f32::consts::TAU * 5.0) * (std::f32::consts::TAU * 5.0);
const MOTOR_DAMPING: f32 = 2.0 * std::f32::consts::TAU * 5.0;

/// Makes (or makes again) the Rapier joint of each new or changed z3d joint: an
/// `ImpulseJoint` on the joint's own entity, as Rapier finds the joint's body from there.
fn joints(
    mut commands: Commands,
    joints: Query<(Entity, &crate::Joint, &crate::JointFrames), crate::joints::JointChanged>,
    mut world_anchor: Local<Option<Entity>>,
) {
    use rapier::rapier::dynamics::{JointAxesMask, JointAxis};
    for (entity, joint, frames) in &joints {
        // Rapier connects bodies only: the world is a fixed body at the origin.
        let world = *world_anchor.get_or_insert_with(|| {
            commands.spawn((Name::new("z3d physics: the world, for joints"), rp::RigidBody::Fixed, Transform::default())).id()
        });
        let parent = frames.body1.unwrap_or(world);
        // Rapier's joints move along (or around) their frames' X axis; z3d's frames have the
        // joint's axis as Y.
        let turned = |frame: Isometry3d| Isometry3d::new(frame.translation, frame.rotation * Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let (frame1, frame2) = (pose(turned(frames.frame1)), pose(turned(frames.frame2)));
        let limits = joint.limits.map(|l| [l.x.min(l.y), l.x.max(l.y)]);
        let native: rp::TypedJoint = match joint.kind {
            crate::JointKind::Distance => {
                let (min, max) = limits.map_or((frames.rest_length, frames.rest_length), |[a, b]| (a, b));
                let mut rope = rp::RopeJointBuilder::new(max)
                    .local_anchor1(vector(Vec3::from(frames.frame1.translation)))
                    .local_anchor2(vector(Vec3::from(frames.frame2.translation)))
                    .contacts_enabled(joint.collide)
                    .build();
                rope.data.set_limits(JointAxis::LinX, [min, max]);
                rope.into()
            }
            kind => {
                #[cfg(feature = "rapier3d")]
                let (mask, axis) = match kind {
                    crate::JointKind::Hinge => (JointAxesMask::LOCKED_REVOLUTE_AXES, Some(JointAxis::AngX)),
                    crate::JointKind::Slider => (JointAxesMask::LOCKED_PRISMATIC_AXES, Some(JointAxis::LinX)),
                    crate::JointKind::Ball => (JointAxesMask::LOCKED_SPHERICAL_AXES, None),
                    _ => (JointAxesMask::LOCKED_FIXED_AXES, None),
                };
                #[cfg(feature = "rapier2d")]
                let (mask, axis) = match kind {
                    crate::JointKind::Hinge | crate::JointKind::Ball => (JointAxesMask::LOCKED_REVOLUTE_AXES, Some(JointAxis::AngX)),
                    crate::JointKind::Slider => (JointAxesMask::LOCKED_PRISMATIC_AXES, Some(JointAxis::LinX)),
                    _ => (JointAxesMask::LOCKED_FIXED_AXES, None),
                };
                let angular = axis == Some(JointAxis::AngX);
                let unit = |x: f32| if angular { x.to_radians() } else { x };
                let mut native = rp::GenericJointBuilder::new(mask).local_frame1(frame1).local_frame2(frame2).contacts_enabled(joint.collide);
                if let Some(axis) = axis {
                    if let Some([min, max]) = limits.filter(|_| kind != crate::JointKind::Ball) {
                        native = native.limits(axis, [unit(min), unit(max)]);
                    }
                    if let Some(motor) = joint.motor.filter(|_| kind != crate::JointKind::Ball) {
                        native = match motor.target {
                            Some(target) => native.motor_position(axis, unit(target), MOTOR_STIFFNESS, MOTOR_DAMPING),
                            None => native.motor_velocity(axis, unit(motor.speed), MOTOR_DRIVE),
                        }
                        .motor_max_force(axis, motor.max_force);
                    }
                }
                native.build().into()
            }
        };
        commands.entity(entity).insert(rp::ImpulseJoint::new(parent, native));
    }
}

#[cfg(feature = "rapier3d")]
fn pose(frame: Isometry3d) -> rapier::rapier::math::Pose {
    rapier::rapier::math::Pose::from_parts(Vec3::from(frame.translation), frame.rotation)
}

#[cfg(feature = "rapier2d")]
fn pose(frame: Isometry3d) -> rapier::rapier::math::Pose {
    rapier::rapier::math::Pose::new(Vec3::from(frame.translation).truncate(), frame.rotation.to_euler(EulerRot::ZYX).0)
}

/// When z3d's `Z` is removed, sets Rapier's component from what the entity has left.
fn refresh_on_remove<Z: Component>(app: &mut App, refresh: fn(&mut EntityWorldMut)) {
    app.add_observer(move |remove: On<Remove<Z>>, mut commands: Commands| {
        commands.entity(remove.entity).queue_silenced(move |mut entity: EntityWorldMut| refresh(&mut entity));
    });
}

fn damping_of(entity: &mut EntityWorldMut) {
    let linear = entity.get::<crate::LinearDamping>().map_or(0.0, |d| d.0);
    let angular = entity.get::<crate::AngularDamping>().map_or(0.0, |d| d.0);
    entity.insert(rp::Damping { linear_damping: linear, angular_damping: angular });
}

fn force_of(entity: &mut EntityWorldMut) {
    let force = external_force(entity.get::<crate::ConstantForce>(), entity.get::<crate::ConstantTorque>());
    entity.insert(force);
}

/// z3d's components copied to Rapier's, before Rapier's systems.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
struct MirrorSystems;

/// Keeps Rapier's `N` in step with z3d's `Z`.
fn mirror<Z: Component, N: Component>(app: &mut App, convert: fn(&Z) -> N) {
    app.add_systems(
        FixedPostUpdate,
        (move |mut commands: Commands, changed: Query<(Entity, &Z), Changed<Z>>| {
            for (entity, value) in &changed {
                commands.entity(entity).insert(convert(value));
            }
        })
        .in_set(MirrorSystems)
        .before(mass_properties),
    );
    app.add_observer(|remove: On<Remove<Z>>, mut commands: Commands| {
        commands.entity(remove.entity).try_remove::<N>();
    });
}

fn locked_axes(l: &crate::LockedAxes) -> rp::LockedAxes {
    let mut locked = rp::LockedAxes::empty();
    locked.set(rp::LockedAxes::TRANSLATION_LOCKED_X, l.translate_x);
    locked.set(rp::LockedAxes::TRANSLATION_LOCKED_Y, l.translate_y);
    #[cfg(feature = "rapier3d")]
    {
        locked.set(rp::LockedAxes::TRANSLATION_LOCKED_Z, l.translate_z);
        locked.set(rp::LockedAxes::ROTATION_LOCKED_X, l.rotate_x);
        locked.set(rp::LockedAxes::ROTATION_LOCKED_Y, l.rotate_y);
        locked.set(rp::LockedAxes::ROTATION_LOCKED_Z, l.rotate_z);
    }
    #[cfg(feature = "rapier2d")]
    locked.set(rp::LockedAxes::ROTATION_LOCKED, l.rotate_z);
    locked
}

#[cfg(feature = "rapier3d")]
fn vector(v: Vec3) -> Vector {
    v
}

#[cfg(feature = "rapier2d")]
fn vector(v: Vec3) -> Vector {
    v.truncate()
}

#[cfg(feature = "rapier3d")]
fn angular(v: Vec3) -> Vec3 {
    v
}

#[cfg(feature = "rapier2d")]
fn angular(v: Vec3) -> f32 {
    v.z
}

#[cfg(feature = "rapier3d")]
fn from_vector(v: Vector) -> Vec3 {
    v
}

#[cfg(feature = "rapier2d")]
fn from_vector(v: Vector) -> Vec3 {
    v.extend(0.0)
}

#[cfg(feature = "rapier3d")]
fn from_angular(v: Vec3) -> Vec3 {
    v
}

#[cfg(feature = "rapier2d")]
fn from_angular(v: f32) -> Vec3 {
    Vec3::new(0.0, 0.0, v)
}

#[cfg(feature = "rapier3d")]
fn rotation(q: Quat) -> Rotation {
    q
}

#[cfg(feature = "rapier2d")]
fn rotation(q: Quat) -> Rotation {
    q.to_euler(EulerRot::ZYX).0
}

/// The direction as Rapier takes it, or `None` when it has no part in the game's plane (2D).
#[cfg(feature = "rapier3d")]
fn direction(d: Dir3) -> Option<Vector> {
    Some(d.as_vec3())
}

#[cfg(feature = "rapier2d")]
fn direction(d: Dir3) -> Option<Vector> {
    Dir2::new(d.truncate()).ok().map(|d| d.as_vec2())
}

/// Rapier's shape for a z3d collider, or why there's none.
pub(crate) fn native_collider(collider: &Collider) -> Result<rp::Collider, String> {
    #[cfg(feature = "rapier3d")]
    let shape = match collider {
        Collider::Sphere { radius } => Some(rp::Collider::ball(*radius)),
        Collider::Cuboid { half_size } => Some(rp::Collider::cuboid(half_size.x, half_size.y, half_size.z)),
        Collider::Capsule { radius, half_length } => Some(rp::Collider::capsule_y(*half_length, *radius)),
        Collider::Cylinder { radius, half_height } => Some(rp::Collider::cylinder(*half_height, *radius)),
        Collider::Cone { radius, height } => Some(rp::Collider::cone(height / 2.0, *radius)),
        Collider::ConvexHull { points } => {
            Some(rp::Collider::convex_hull(points).ok_or("the points of a ConvexHull collider have no volume (fewer than 4, or all flat)")?)
        }
        Collider::TriMesh { vertices, indices } => {
            if let Some(bad) = indices.iter().flatten().find(|&&i| i as usize >= vertices.len()) {
                return Err(format!("a TriMesh collider's index {bad} is past its {} vertices", vertices.len()));
            }
            Some(rp::Collider::trimesh(vertices.clone(), indices.clone()).map_err(|e| format!("a TriMesh collider: {e}"))?)
        }
        Collider::Heightfield { heights, columns, rows, scale, holes } => {
            Some(rp::Collider::from(crate::heightfield::parry_shape(heights, *columns, *rows, *scale, holes)?))
        }
        _ => None,
    };
    #[cfg(feature = "rapier2d")]
    let shape = match collider {
        Collider::Circle { radius } => Some(rp::Collider::ball(*radius)),
        Collider::Rectangle { half_size } => Some(rp::Collider::cuboid(half_size.x, half_size.y)),
        Collider::Capsule2d { radius, half_length } => Some(rp::Collider::capsule_y(*half_length, *radius)),
        Collider::ConvexPolygon { points } => {
            Some(rp::Collider::convex_hull(points).ok_or("the points of a ConvexPolygon collider have no area (fewer than 3, or all in a line)")?)
        }
        Collider::Polyline { points } => {
            if points.len() < 2 {
                return Err("a Polyline collider needs at least 2 points".into());
            }
            Some(rp::Collider::polyline(points.clone(), None))
        }
        _ => None,
    };
    shape.ok_or_else(|| {
        let (this, other) = if collider.is_2d() { ("2D", "3D") } else { ("3D", "2D") };
        format!("`Collider::{}` is a {this} shape, and this game's physics is {other}", collider.kind())
    })
}

fn describe(entity: Entity, name: Option<&Name>) -> String {
    match name {
        Some(name) => format!("{name} ({entity})"),
        None => format!("Entity {entity}"),
    }
}

/// Rapier colliders for changed z3d colliders (except those made from meshes, which wait for
/// their mesh). A collider without a body is a fixed collider in Rapier, as z3d says.
fn colliders(mut commands: Commands, changed: Query<(Entity, &Collider, Option<&Name>), Changed<Collider>>) {
    for (entity, collider, name) in &changed {
        if collider.from_mesh() {
            commands.entity(entity).try_remove::<rp::Collider>();
            continue;
        }
        match native_collider(collider) {
            Ok(native) => {
                commands.entity(entity).insert((native, rp::ActiveEvents::COLLISION_EVENTS));
            }
            Err(problem) => {
                commands.entity(entity).try_remove::<rp::Collider>();
                error!("{}: {problem}.", describe(entity, name));
            }
        }
    }
}

type WaitingCollider = (Entity, &'static Collider, Option<&'static Mesh3d>, Option<&'static Name>);

/// Colliders made from an entity's mesh, once the mesh has loaded.
fn colliders_from_meshes(
    mut commands: Commands,
    waiting: Query<WaitingCollider, Without<rp::Collider>>,
    meshes: Option<Res<Assets<Mesh>>>,
    mut reported: Local<bevy::platform::collections::HashSet<Entity>>,
) {
    for (entity, collider, mesh, name) in &waiting {
        if !collider.from_mesh() {
            continue;
        }
        let Some(handle) = mesh else {
            if reported.insert(entity) {
                error!("{}: `Collider::{}` needs a Mesh3d on the same entity.", describe(entity, name), collider.kind());
            }
            continue;
        };
        let Some(mesh) = meshes.as_ref().and_then(|meshes| meshes.get(&handle.0)) else { continue };
        let shape = crate::collider_from_mesh(collider, mesh)
            .ok_or_else(|| "its mesh has no triangles with 3D positions".to_string())
            .and_then(|shape| native_collider(&shape));
        match shape {
            Ok(native) => {
                commands.entity(entity).insert((native, rp::ActiveEvents::COLLISION_EVENTS));
            }
            Err(problem) => {
                if reported.insert(entity) {
                    error!("{}: `Collider::{}`: {problem}.", describe(entity, name), collider.kind());
                }
            }
        }
    }
}

fn gravity(gravity: Res<crate::Gravity>, mut configs: Query<&mut rp::RapierConfiguration>, mut set: Local<bool>) {
    if gravity.is_changed() || !*set {
        for mut config in &mut configs {
            config.gravity = vector(gravity.0);
            *set = true;
        }
    }
}

type ChangedDamping = Or<(Changed<crate::LinearDamping>, Changed<crate::AngularDamping>)>;

fn damping(mut commands: Commands, changed: Query<(Entity, Option<&crate::LinearDamping>, Option<&crate::AngularDamping>), ChangedDamping>) {
    for (entity, linear, angular) in &changed {
        commands.entity(entity).insert(rp::Damping {
            linear_damping: linear.map_or(0.0, |d| d.0),
            angular_damping: angular.map_or(0.0, |d| d.0),
        });
    }
}

fn external_force(force: Option<&crate::ConstantForce>, torque: Option<&crate::ConstantTorque>) -> rp::ExternalForce {
    rp::ExternalForce { force: vector(force.map_or(Vec3::ZERO, |f| f.0)), torque: angular(torque.map_or(Vec3::ZERO, |t| t.0)) }
}

type ChangedForces = Or<(Changed<crate::ConstantForce>, Changed<crate::ConstantTorque>)>;

fn forces(mut commands: Commands, changed: Query<(Entity, Option<&crate::ConstantForce>, Option<&crate::ConstantTorque>), ChangedForces>) {
    for (entity, force, torque) in &changed {
        commands.entity(entity).insert(external_force(force, torque));
    }
}

type ChangedShape = Or<(Changed<Collider>, Changed<crate::Density>)>;

/// Each collider's mass: its share of its body's [`crate::Mass`], else from its
/// [`crate::Density`] (1 when it has none).
fn mass_properties(
    mut commands: Commands,
    changed_colliders: Query<Entity, (With<Collider>, ChangedShape)>,
    changed_bodies: Query<Entity, (With<crate::RigidBody>, Changed<crate::Mass>)>,
    hierarchy: Hierarchy,
    colliders: Query<(Entity, Option<&crate::Density>), With<Collider>>,
    masses: Query<&crate::Mass>,
) {
    let mut bodies: Vec<Entity> = changed_bodies.iter().collect();
    for collider in &changed_colliders {
        match hierarchy.body(collider) {
            Some(body) if masses.contains(body) => bodies.push(body),
            _ => {
                let density = colliders.get(collider).ok().and_then(|(_, d)| d).map_or(1.0, |d| d.0);
                commands.entity(collider).insert(rp::ColliderMassProperties::Density(density));
            }
        }
    }
    bodies.sort();
    bodies.dedup();
    for body in bodies {
        let own = hierarchy.colliders_of(body, &colliders);
        match masses.get(body) {
            Ok(mass) if !own.is_empty() => {
                let share = mass.0 / own.len() as f32;
                for collider in own {
                    commands.entity(collider).insert(rp::ColliderMassProperties::Mass(share));
                }
            }
            _ => {
                for collider in own {
                    let density = colliders.get(collider).ok().and_then(|(_, d)| d).map_or(1.0, |d| d.0);
                    commands.entity(collider).insert(rp::ColliderMassProperties::Density(density));
                }
            }
        }
    }
}

/// Which body a collider belongs to, and a body's colliders.
#[derive(SystemParam)]
struct Hierarchy<'w, 's> {
    parents: Query<'w, 's, &'static ChildOf>,
    children: Query<'w, 's, &'static Children>,
    bodies: Query<'w, 's, (), With<crate::RigidBody>>,
}

impl Hierarchy<'_, '_> {
    /// The body a collider belongs to: the nearest body at or above it.
    fn body(&self, collider: Entity) -> Option<Entity> {
        std::iter::once(collider).chain(self.parents.iter_ancestors(collider)).find(|&e| self.bodies.contains(e))
    }

    /// A body's colliders: on it, and on entities below it up to the next body.
    fn colliders_of<D: bevy::ecs::query::QueryData>(&self, body: Entity, colliders: &Query<D, With<Collider>>) -> Vec<Entity> {
        let mut found = Vec::new();
        let mut stack = vec![body];
        while let Some(entity) = stack.pop() {
            if colliders.contains(entity) {
                found.push(entity);
            }
            if let Ok(children) = self.children.get(entity) {
                stack.extend(children.iter().filter(|&child| !self.bodies.contains(child)));
            }
        }
        found
    }
}

type ChangedVelocity = Or<(Changed<crate::LinearVelocity>, Changed<crate::AngularVelocity>)>;

/// Velocities the game set, to Rapier.
fn push_velocities(
    mut commands: Commands,
    mut changed: Query<(Entity, &crate::LinearVelocity, &crate::AngularVelocity, Option<&mut rp::Velocity>), ChangedNotCharacter>,
) {
    for (entity, linear, angular_velocity, native) in &mut changed {
        let velocity = rp::Velocity { linear: vector(linear.0), angular: angular(angular_velocity.0) };
        match native {
            Some(mut native) => *native = velocity,
            None => {
                commands.entity(entity).insert(velocity);
            }
        }
    }
}

/// Velocities after the step, from Rapier.
fn pull_velocities(mut bodies: Query<(&mut crate::LinearVelocity, &mut crate::AngularVelocity, &rp::Velocity), Without<crate::CharacterController>>) {
    for (mut linear, mut angular, native) in &mut bodies {
        let (new_linear, new_angular) = (from_vector(native.linear), from_angular(native.angular));
        if linear.0 != new_linear {
            linear.bypass_change_detection().0 = new_linear;
        }
        if angular.0 != new_angular {
            angular.bypass_change_detection().0 = new_angular;
        }
    }
}

fn apply_impulses(
    mut commands: Commands,
    mut pending: ResMut<PendingImpulses>,
    bodies: Query<(Option<&rp::ReadMassProperties>, &GlobalTransform), With<rp::RigidBody>>,
) {
    let mut totals: Vec<(Entity, rp::ExternalImpulse)> = Vec::new();
    for impulse in pending.0.drain(..) {
        let Ok((mass, transform)) = bodies.get(impulse.body) else {
            warn!("Entity {} isn't a dynamic body, so it can't be pushed.", impulse.body);
            continue;
        };
        let mut native = match impulse.at {
            Some(point) => {
                let center = transform.transform_point(mass.map_or(Vec3::ZERO, |m| from_vector(m.get().local_center_of_mass)));
                rp::ExternalImpulse::at_point(vector(impulse.linear), vector(point), vector(center))
            }
            None => rp::ExternalImpulse { impulse: vector(impulse.linear), ..default() },
        };
        native.torque_impulse += angular(impulse.angular);
        match totals.iter_mut().find(|(body, _)| *body == impulse.body) {
            Some((_, total)) => {
                total.impulse += native.impulse;
                total.torque_impulse += native.torque_impulse;
            }
            None => totals.push((impulse.body, native)),
        }
    }
    for (body, impulse) in totals {
        commands.entity(body).insert(impulse);
    }
}

fn collision_messages(
    mut events: MessageReader<rp::CollisionEvent>,
    mut started: MessageWriter<CollisionStarted>,
    mut ended: MessageWriter<CollisionEnded>,
    hierarchy: Hierarchy,
) {
    for event in events.read() {
        match *event {
            rp::CollisionEvent::Started(a, b, _) => {
                started.write(CollisionStarted { a, b, body_a: hierarchy.body(a).unwrap_or(a), body_b: hierarchy.body(b).unwrap_or(b) });
            }
            rp::CollisionEvent::Stopped(a, b, _) => {
                ended.write(CollisionEnded { a, b, body_a: hierarchy.body(a).unwrap_or(a), body_b: hierarchy.body(b).unwrap_or(b) });
            }
        }
    }
}

/// Questions to the physics engine: see [`crate::Physics`]'s documentation in the crate
/// root.
#[derive(SystemParam)]
pub struct Physics<'w, 's> {
    context: rp::ReadRapierContext<'w, 's>,
    hierarchy: Hierarchy<'w, 's>,
    colliders: Query<'w, 's, Has<rp::Sensor>, With<rp::Collider>>,
    gravity: Res<'w, crate::Gravity>,
}

impl Physics<'_, '_> {
    /// The first collider a ray hits.
    pub fn cast_ray(&self, origin: Vec3, direction: Dir3, max_distance: f32, filter: &PhysicsFilter) -> Option<RayHit> {
        let dir = self::direction(direction)?;
        let context = self.context.single().ok()?;
        let keep = |entity: Entity, _: &rapier::rapier::geometry::Collider| self.keep(entity, filter);
        let (entity, hit) = context.with_query_pipeline(self.filter(filter, &keep), |pipeline| {
            pipeline.cast_ray_and_get_normal(vector(origin), dir, max_distance, true)
        })?;
        Some(RayHit {
            entity,
            body: self.hierarchy.body(entity).unwrap_or(entity),
            distance: hit.time_of_impact,
            point: origin + direction.as_vec3() * hit.time_of_impact,
            normal: from_vector(hit.normal),
        })
    }

    /// Every collider a ray hits, nearest first.
    pub fn cast_ray_all(&self, origin: Vec3, direction: Dir3, max_distance: f32, filter: &PhysicsFilter) -> Vec<RayHit> {
        let Some(dir) = self::direction(direction) else { return Vec::new() };
        let Ok(context) = self.context.single() else { return Vec::new() };
        let keep = |entity: Entity, _: &rapier::rapier::geometry::Collider| self.keep(entity, filter);
        let mut hits: Vec<RayHit> = context.with_query_pipeline(self.filter(filter, &keep), |pipeline| {
            pipeline
                .intersect_ray(vector(origin), dir, max_distance, true)
                .map(|(entity, _, hit)| RayHit {
                    entity,
                    body: self.hierarchy.body(entity).unwrap_or(entity),
                    distance: hit.time_of_impact,
                    point: origin + direction.as_vec3() * hit.time_of_impact,
                    normal: from_vector(hit.normal),
                })
                .collect()
        });
        hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        hits
    }

    /// The first collider a shape moving from `origin` along `direction` touches.
    pub fn cast_shape(
        &self,
        shape: &Collider,
        origin: Vec3,
        rotation: Quat,
        direction: Dir3,
        max_distance: f32,
        filter: &PhysicsFilter,
    ) -> Option<ShapeHit> {
        let dir = self::direction(direction)?;
        let shape = match native_collider(shape) {
            Ok(shape) => shape,
            Err(problem) => {
                error!("cast_shape: {problem}.");
                return None;
            }
        };
        let context = self.context.single().ok()?;
        let keep = |entity: Entity, _: &rapier::rapier::geometry::Collider| self.keep(entity, filter);
        let options = rp::ShapeCastOptions {
            max_time_of_impact: max_distance,
            target_distance: 0.0,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let (entity, hit) = context.with_query_pipeline(self.filter(filter, &keep), |pipeline| {
            pipeline.cast_shape(vector(origin), self::rotation(rotation), dir, &shape, options)
        })?;
        let (point, normal) = hit.details.map_or((origin + direction.as_vec3() * hit.time_of_impact, Vec3::ZERO), |d| {
            (from_vector(d.witness1), from_vector(d.normal1))
        });
        Some(ShapeHit { entity, body: self.hierarchy.body(entity).unwrap_or(entity), distance: hit.time_of_impact, point, normal })
    }

    /// The colliders overlapping a shape placed at `position`.
    pub fn overlaps(&self, shape: &Collider, position: Vec3, rotation: Quat, filter: &PhysicsFilter) -> Vec<Entity> {
        let shape = match native_collider(shape) {
            Ok(shape) => shape,
            Err(problem) => {
                error!("overlaps: {problem}.");
                return Vec::new();
            }
        };
        let Ok(context) = self.context.single() else { return Vec::new() };
        let keep = |entity: Entity, _: &rapier::rapier::geometry::Collider| self.keep(entity, filter);
        let mut found: Vec<Entity> = context.with_query_pipeline(self.filter(filter, &keep), |pipeline| {
            pipeline.intersect_shape(vector(position), self::rotation(rotation), &shape).map(|(entity, _)| entity).collect()
        });
        found.sort();
        found
    }

    /// The colliders touching this collider, or any collider of this body, now.
    pub fn touching(&self, entity: Entity) -> Vec<Entity> {
        let Ok(context) = self.context.single() else { return Vec::new() };
        let own: Vec<Entity> = if self.hierarchy.bodies.contains(entity) {
            let mut own = Vec::new();
            let mut stack = vec![entity];
            while let Some(e) = stack.pop() {
                if self.colliders.contains(e) {
                    own.push(e);
                }
                if let Ok(children) = self.hierarchy.children.get(e) {
                    stack.extend(children.iter().filter(|&child| !self.hierarchy.bodies.contains(child)));
                }
            }
            own
        } else {
            vec![entity]
        };
        let mut found = Vec::new();
        for &collider in &own {
            for pair in context.contact_pairs_with(collider) {
                if pair.has_any_active_contact()
                    && let (Some(a), Some(b)) = (pair.collider1(), pair.collider2())
                {
                    found.push(if a == collider { b } else { a });
                }
            }
            for (a, b, intersecting) in context.intersection_pairs_with(collider) {
                if intersecting {
                    found.push(if a == collider { b } else { a });
                }
            }
        }
        found.retain(|e| !own.contains(e));
        found.sort();
        found.dedup();
        found
    }

    /// Gravity now.
    pub fn gravity(&self) -> Vec3 {
        self.gravity.0
    }

    fn filter<'a>(&self, filter: &PhysicsFilter, keep: &'a dyn Fn(Entity, &rapier::rapier::geometry::Collider) -> bool) -> rp::QueryFilter<'a> {
        let mut native = rp::QueryFilter::default()
            .groups(rp::CollisionGroups::new(rp::Group::ALL, rp::Group::from_bits_retain(filter.layers)));
        native.predicate = Some(keep);
        if !filter.include_sensors {
            native = native.exclude_sensors();
        }
        native
    }

    fn keep(&self, entity: Entity, filter: &PhysicsFilter) -> bool {
        if filter.exclude.is_empty() {
            return true;
        }
        !filter.exclude.contains(&entity) && !self.hierarchy.body(entity).is_some_and(|body| filter.exclude.contains(&body))
    }
}

// ---------------------------------------------------------------------------------------
// Characters

/// A velocity the game changed, of a body that isn't a character (characters move their own way).
type ChangedNotCharacter = (ChangedVelocity, Without<crate::CharacterController>);

/// A character whose settings or body changed.
type CharacterChanged = Or<(Changed<crate::CharacterController>, Changed<crate::RigidBody>)>;

/// A character after Rapier moved it.
type MovedCharacter<'a> = (Entity, &'a crate::CharacterController, &'a mut crate::CharacterState, &'a mut crate::LinearVelocity, &'a rp::KinematicCharacterControllerOutput, &'a Transform, &'a crate::Collider);

/// Each new or changed character: a position-based kinematic body (what Rapier's character
/// controller moves) and Rapier's controller, set from z3d's.
fn character_controllers(
    mut commands: Commands,
    changed: Query<(Entity, &crate::CharacterController, &crate::RigidBody), CharacterChanged>,
) {
    use rapier::rapier::control::{CharacterAutostep, CharacterLength};
    for (entity, controller, body) in &changed {
        if *body != crate::RigidBody::Kinematic {
            warn!("A CharacterController on {entity} needs RigidBody::Kinematic (it has {body:?}); it isn't moved as a character.");
            continue;
        }
        let max_slope = controller.max_slope.to_radians();
        let native = rp::KinematicCharacterController {
            up: vector(crate::characters::up_of(controller)),
            max_slope_climb_angle: max_slope,
            min_slope_slide_angle: max_slope,
            autostep: (controller.step_height > 0.0).then(|| CharacterAutostep {
                max_height: CharacterLength::Absolute(controller.step_height),
                include_dynamic_bodies: false,
                ..default()
            }),
            snap_to_ground: (controller.snap_to_ground > 0.0).then_some(CharacterLength::Absolute(controller.snap_to_ground)),
            // z3d pushes bodies itself, the same way on every engine.
            apply_impulse_to_dynamic_bodies: false,
            ..default()
        };
        commands.entity(entity).insert((rp::RigidBody::KinematicPositionBased, native));
    }
}

/// This step's move for each character.
fn move_characters(
    mut characters: Query<(Entity, &crate::CharacterController, &crate::CharacterState, &crate::LinearVelocity, Option<&crate::GravityScale>, &mut Transform, &mut rp::KinematicCharacterController)>,
    gravity: Res<crate::Gravity>,
    time: Res<Time>,
    ground_bodies: crate::characters::Ground,
) {
    let dt = time.delta_secs();
    for (_, controller, state, velocity, gravity_scale, mut transform, mut native) in &mut characters {
        let up = crate::characters::up_of(controller);
        let wanted = crate::characters::velocity_to_move(velocity.0, state, up, gravity.0 * gravity_scale.map_or(1.0, |g| g.0), dt);
        // Riding what it stands on: carried as far as that moves this step.
        // (Moved there before Rapier takes the character's place; its controller then makes
        // the character's own move from there.)
        let carry = ground_bodies.carry(state, transform.translation, dt);
        if carry != Vec3::ZERO {
            transform.translation += carry;
        }
        native.translation = Some(vector(wanted * dt));
    }
}

/// How each character moved, from Rapier's controller.
fn character_states(
    mut characters: Query<MovedCharacter>,
    bodies: Query<(&crate::RigidBody, &rp::ReadMassProperties, &rp::Velocity)>,
    is_body: Query<(), With<crate::RigidBody>>,
    parents: Query<&ChildOf>,
    mut pushes: ResMut<PendingImpulses>,
    time: Res<Time>,
    physics: Physics,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, controller, mut state, mut velocity, output, transform, shape) in &mut characters {
        let up = crate::characters::up_of(controller);
        let min_up = controller.max_slope.to_radians().cos() - 1e-4;
        let ground = output
            .collisions
            .iter()
            // Rapier's `normal1` here points out of what the character hit.
            .filter_map(|c| c.hit.details.map(|d| (c.entity, from_vector(d.normal1))))
            .filter(|(_, normal)| normal.dot(up) >= min_up)
            .max_by(|a, b| a.1.dot(up).total_cmp(&b.1.dot(up)));
        // Standing still, Rapier reports no contacts: what's just under it.
        let under = || {
            let filter = crate::PhysicsFilter { exclude: vec![entity], ..default() };
            let reach = crate::characters::bottom_of(shape) + controller.snap_to_ground.max(0.05);
            physics.cast_ray(transform.translation, Dir3::new(-up).unwrap_or(Dir3::NEG_Y), reach, &filter).map(|hit| (hit.entity, hit.normal))
        };
        let new_state = if output.grounded {
            match ground.or_else(under) {
                Some((entity, normal)) => crate::CharacterState { grounded: true, ground_normal: normal, ground: Some(entity) },
                None if state.grounded => *state,
                None => crate::CharacterState { grounded: true, ground_normal: up, ground: None },
            }
        } else {
            crate::CharacterState::default()
        };
        // Its own move: without what carried it.
        velocity.0 = crate::characters::velocity_after(from_vector(output.effective_translation), from_vector(output.desired_translation) / dt, new_state.grounded, up, dt);
        if controller.push_bodies {
            let wanted = from_vector(output.desired_translation) / dt;
            let mut pushed = Vec::new();
            for collision in &output.collisions {
                let Some(details) = collision.hit.details else { continue };
                let Some(body) = crate::joints::body_of(collision.entity, &is_body, &parents) else { continue };
                let Ok((crate::RigidBody::Dynamic, mass, body_velocity)) = bodies.get(body) else { continue };
                if pushed.contains(&body) {
                    continue;
                }
                if let Some(linear) = crate::characters::push(wanted, from_vector(details.normal1), from_vector(body_velocity.linear), mass.mass, up) {
                    pushes.0.push(crate::Impulse { body, linear, angular: Vec3::ZERO, at: None });
                    pushed.push(body);
                }
            }
        }
        if *state != new_state {
            *state = new_state;
        }
    }
}
