//! The Avian physics engine (2D or 3D) behind z3d's physics components.
//!
//! z3d's components are the ones games and scene files use; each has an Avian counterpart
//! that this module keeps in step: when z3d's is added or changed, Avian's is set from it
//! before the next step, and when z3d's is removed, Avian's goes too. Velocities also flow
//! back: after each step z3d's [`LinearVelocity`](crate::LinearVelocity) and
//! [`AngularVelocity`](crate::AngularVelocity) say what Avian computed (without counting as
//! a change, so a game's own changes still reach Avian).

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

#[cfg(feature = "avian2d")]
use avian2d as avian;
#[cfg(feature = "avian3d")]
use avian3d as avian;

use avian::prelude as av;
use avian::prelude::WriteRigidBodyForces;

#[cfg(feature = "avian3d")]
type Vector = Vec3;
#[cfg(feature = "avian2d")]
type Vector = Vec2;
#[cfg(feature = "avian3d")]
type AvDir = Dir3;
#[cfg(feature = "avian2d")]
type AvDir = Dir2;

use crate::{
    Collider, CollisionEnded, CollisionStarted, PendingImpulses, PhysicsFilter, PhysicsSettings, RayHit, ShapeHit,
};

pub(crate) struct AvianBackend {
    pub settings: PhysicsSettings,
}

impl Plugin for AvianBackend {
    fn build(&self, app: &mut App) {
        app.add_plugins(
            av::PhysicsPlugins::new(FixedPostUpdate)
                .with_length_unit(self.settings.length_unit)
                .set(av::PhysicsInterpolationPlugin::interpolate_all()),
        );
        mirror::<crate::RigidBody, av::RigidBody>(app, |b| match b {
            crate::RigidBody::Dynamic => av::RigidBody::Dynamic,
            crate::RigidBody::Static => av::RigidBody::Static,
            crate::RigidBody::Kinematic => av::RigidBody::Kinematic,
        });
        mirror::<crate::Mass, av::Mass>(app, |m| av::Mass(m.0));
        mirror::<crate::Density, av::ColliderDensity>(app, |d| av::ColliderDensity(d.0));
        mirror::<crate::GravityScale, av::GravityScale>(app, |g| av::GravityScale(g.0));
        mirror::<crate::LinearDamping, av::LinearDamping>(app, |d| av::LinearDamping(d.0));
        mirror::<crate::AngularDamping, av::AngularDamping>(app, |d| av::AngularDamping(d.0));
        mirror::<crate::LockedAxes, av::LockedAxes>(app, locked_axes);
        mirror::<crate::Ccd, av::SweptCcd>(app, |_| av::SweptCcd::default());
        mirror::<crate::ConstantForce, av::ConstantForce>(app, |f| av::ConstantForce(vector(f.0)));
        mirror::<crate::ConstantTorque, av::ConstantTorque>(app, |t| av::ConstantTorque(angular(t.0)));
        mirror::<crate::Friction, av::Friction>(app, |f| av::Friction::new(f.0));
        mirror::<crate::Restitution, av::Restitution>(app, |r| av::Restitution::new(r.0).with_combine_rule(av::CoefficientCombine::Max));
        mirror::<crate::Sensor, av::Sensor>(app, |_| av::Sensor);
        mirror::<crate::CollisionLayers, av::CollisionLayers>(app, |l| {
            av::CollisionLayers::new(av::LayerMask(l.member_of), av::LayerMask(l.collides_with))
        });
        app.add_observer(|remove: On<Remove<Collider>>, mut commands: Commands, bodies: Query<(), With<crate::RigidBody>>| {
            let mut entity = commands.entity(remove.entity);
            entity.try_remove::<(av::Collider, av::CollisionEventsEnabled)>();
            if !bodies.contains(remove.entity) {
                entity.try_remove::<av::RigidBody>();
            }
        })
        .add_systems(
            FixedPostUpdate,
            (
                (colliders, colliders_from_meshes, gravity),
                push_velocities,
                characters,
                apply_impulses,
            )
                .chain()
                .in_set(MirrorSystems)
                .before(av::PhysicsSystems::First),
        )
        .add_systems(FixedPostUpdate, (pull_velocities, collision_messages).after(av::PhysicsSystems::Writeback))
        .add_systems(FixedPostUpdate, joints.after(crate::joints::joint_frames).after(MirrorSystems).before(av::PhysicsSystems::First))
        .add_observer(|remove: On<Remove<crate::Joint>>, mut commands: Commands, native: Query<&NativeJoint>| {
            if let Ok(native) = native.get(remove.entity) {
                commands.entity(native.0).try_despawn();
                commands.entity(remove.entity).try_remove::<NativeJoint>();
            }
        });
    }
}

// ---------------------------------------------------------------------------------------
// Joints

/// The Avian joint z3d made for a z3d [`Joint`](crate::Joint): an entity of its own, as Avian's
/// joints are.
#[derive(Component)]
struct NativeJoint(Entity);

/// A motor driving at a speed: Avian's spring-damper model (stable at any strength), with
/// almost no spring, so only the damping part works, pulling the joint's speed towards the
/// motor's at 200 per second for each unit of difference.
fn speed_drive() -> av::MotorModel {
    const SPRING: f32 = 1e-4;
    const DRIVE: f32 = 200.0;
    let omega = std::f32::consts::TAU * SPRING;
    av::MotorModel::SpringDamper { frequency: SPRING, damping_ratio: DRIVE / (2.0 * omega) }
}

/// Makes (or makes again) the Avian joint of each new or changed z3d joint.
fn joints(
    mut commands: Commands,
    joints: Query<(Entity, &crate::Joint, &crate::JointFrames, Option<&NativeJoint>), crate::joints::JointChanged>,
    mut world_anchor: Local<Option<Entity>>,
) {
    for (entity, joint, frames, native) in &joints {
        if let Some(native) = native {
            commands.entity(native.0).try_despawn();
        }
        // Avian connects bodies only: the world is a static body at the origin.
        let world = *world_anchor.get_or_insert_with(|| {
            commands.spawn((Name::new("z3d physics: the world, for joints"), av::RigidBody::Static, Transform::default())).id()
        });
        let (body1, body2) = (frames.body1.unwrap_or(world), frames.body2);
        let (frame1, frame2) = (isometry(frames.frame1), isometry(frames.frame2));
        let limits = joint.limits.map(|l| (l.x.min(l.y), l.x.max(l.y)));
        let degrees = |(a, b): (f32, f32)| (a.to_radians(), b.to_radians());
        let mut spawned = match joint.kind {
            crate::JointKind::Fixed => commands.spawn(av::FixedJoint::new(body1, body2).with_local_frame1(frame1).with_local_frame2(frame2)),
            crate::JointKind::Hinge => {
                let mut native = av::RevoluteJoint::new(body1, body2).with_local_frame1(frame1).with_local_frame2(frame2);
                #[cfg(feature = "avian3d")]
                {
                    native = native.with_hinge_axis(Vec3::Y);
                }
                if let Some((min, max)) = limits.map(degrees) {
                    native = native.with_angle_limits(min, max);
                }
                if let Some(motor) = joint.motor {
                    native = native.with_motor(angular_motor(motor));
                }
                commands.spawn(native)
            }
            crate::JointKind::Slider => {
                let mut native = av::PrismaticJoint::new(body1, body2).with_local_frame1(frame1).with_local_frame2(frame2).with_slider_axis(vector(Vec3::Y));
                if let Some((min, max)) = limits {
                    native = native.with_limits(min, max);
                }
                if let Some(motor) = joint.motor {
                    native = native.with_motor(linear_motor(motor));
                }
                commands.spawn(native)
            }
            #[cfg(feature = "avian3d")]
            crate::JointKind::Ball => commands.spawn(av::SphericalJoint::new(body1, body2).with_local_frame1(frame1).with_local_frame2(frame2)),
            #[cfg(feature = "avian2d")]
            crate::JointKind::Ball => commands.spawn(av::RevoluteJoint::new(body1, body2).with_local_frame1(frame1).with_local_frame2(frame2)),
            crate::JointKind::Distance => {
                let (min, max) = limits.unwrap_or((frames.rest_length, frames.rest_length));
                commands.spawn(
                    av::DistanceJoint::new(body1, body2)
                        .with_local_anchor1(vector(Vec3::from(frames.frame1.translation)))
                        .with_local_anchor2(vector(Vec3::from(frames.frame2.translation)))
                        .with_limits(min, max),
                )
            }
        };
        spawned.insert(Name::new("z3d physics: joint"));
        if !joint.collide {
            spawned.insert(av::JointCollisionDisabled);
        }
        let native = spawned.id();
        commands.entity(entity).insert(NativeJoint(native));
    }
}

#[cfg(feature = "avian3d")]
fn isometry(frame: Isometry3d) -> Isometry3d {
    frame
}

#[cfg(feature = "avian2d")]
fn isometry(frame: Isometry3d) -> Isometry2d {
    let angle = frame.rotation.to_euler(EulerRot::ZYX).0;
    Isometry2d::new(Vec3::from(frame.translation).truncate(), Rot2::radians(angle))
}

fn angular_motor(motor: crate::JointMotor) -> av::AngularMotor {
    let native = match motor.target {
        Some(target) => av::AngularMotor::new(av::MotorModel::SpringDamper { frequency: 5.0, damping_ratio: 1.0 }).with_target_position(target.to_radians()),
        None => av::AngularMotor::new(speed_drive()).with_target_velocity(motor.speed.to_radians()),
    };
    native.with_max_torque(motor.max_force)
}

fn linear_motor(motor: crate::JointMotor) -> av::LinearMotor {
    let native = match motor.target {
        Some(target) => av::LinearMotor::new(av::MotorModel::SpringDamper { frequency: 5.0, damping_ratio: 1.0 }).with_target_position(target),
        None => av::LinearMotor::new(speed_drive()).with_target_velocity(motor.speed),
    };
    native.with_max_force(motor.max_force)
}

/// z3d's components copied to Avian's, before Avian's systems.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
struct MirrorSystems;

/// Keeps Avian's `N` in step with z3d's `Z`.
fn mirror<Z: Component, N: Component>(app: &mut App, convert: fn(&Z) -> N) {
    app.add_systems(
        FixedPostUpdate,
        (move |mut commands: Commands, changed: Query<(Entity, &Z), Changed<Z>>| {
            for (entity, value) in &changed {
                commands.entity(entity).insert(convert(value));
            }
        })
        .in_set(MirrorSystems)
        .before(push_velocities),
    );
    app.add_observer(|remove: On<Remove<Z>>, mut commands: Commands| {
        commands.entity(remove.entity).try_remove::<N>();
    });
}

fn locked_axes(l: &crate::LockedAxes) -> av::LockedAxes {
    let mut locked = av::LockedAxes::new();
    if l.translate_x {
        locked = locked.lock_translation_x();
    }
    if l.translate_y {
        locked = locked.lock_translation_y();
    }
    #[cfg(feature = "avian3d")]
    {
        if l.translate_z {
            locked = locked.lock_translation_z();
        }
        if l.rotate_x {
            locked = locked.lock_rotation_x();
        }
        if l.rotate_y {
            locked = locked.lock_rotation_y();
        }
        if l.rotate_z {
            locked = locked.lock_rotation_z();
        }
    }
    #[cfg(feature = "avian2d")]
    if l.rotate_z {
        locked = locked.lock_rotation();
    }
    locked
}

#[cfg(feature = "avian3d")]
fn vector(v: Vec3) -> Vector {
    v
}

#[cfg(feature = "avian2d")]
fn vector(v: Vec3) -> Vector {
    v.truncate()
}

#[cfg(feature = "avian3d")]
fn angular(v: Vec3) -> Vec3 {
    v
}

#[cfg(feature = "avian2d")]
fn angular(v: Vec3) -> f32 {
    v.z
}

#[cfg(feature = "avian3d")]
fn from_vector(v: Vector) -> Vec3 {
    v
}

#[cfg(feature = "avian2d")]
fn from_vector(v: Vector) -> Vec3 {
    v.extend(0.0)
}

#[cfg(feature = "avian3d")]
fn from_angular(v: Vec3) -> Vec3 {
    v
}

#[cfg(feature = "avian2d")]
fn from_angular(v: f32) -> Vec3 {
    Vec3::new(0.0, 0.0, v)
}

#[cfg(feature = "avian3d")]
fn direction(d: Dir3) -> Option<AvDir> {
    Some(d)
}

#[cfg(feature = "avian2d")]
fn direction(d: Dir3) -> Option<AvDir> {
    Dir2::new(d.truncate()).ok()
}

/// Avian's shape for a z3d collider, or why there's none.
pub(crate) fn native_collider(collider: &Collider) -> Result<av::Collider, String> {
    #[cfg(feature = "avian3d")]
    let shape = match collider {
        Collider::Sphere { radius } => Some(av::Collider::sphere(*radius)),
        Collider::Cuboid { half_size } => Some(av::Collider::cuboid(half_size.x * 2.0, half_size.y * 2.0, half_size.z * 2.0)),
        Collider::Capsule { radius, half_length } => Some(av::Collider::capsule(*radius, half_length * 2.0)),
        Collider::Cylinder { radius, half_height } => Some(av::Collider::cylinder(*radius, half_height * 2.0)),
        Collider::Cone { radius, height } => Some(av::Collider::cone(*radius, *height)),
        Collider::ConvexHull { points } => {
            Some(av::Collider::convex_hull(points).ok_or("the points of a ConvexHull collider have no volume (fewer than 4, or all flat)")?)
        }
        Collider::TriMesh { vertices, indices } => {
            if let Some(bad) = indices.iter().flatten().find(|&&i| i as usize >= vertices.len()) {
                return Err(format!("a TriMesh collider's index {bad} is past its {} vertices", vertices.len()));
            }
            Some(av::Collider::trimesh(vertices.clone(), indices.clone()))
        }
        Collider::Heightfield { heights, columns, rows, scale, holes } => {
            Some(av::Collider::from(crate::heightfield::parry_shape(heights, *columns, *rows, *scale, holes)?))
        }
        _ => None,
    };
    #[cfg(feature = "avian2d")]
    let shape = match collider {
        Collider::Circle { radius } => Some(av::Collider::circle(*radius)),
        Collider::Rectangle { half_size } => Some(av::Collider::rectangle(half_size.x * 2.0, half_size.y * 2.0)),
        Collider::Capsule2d { radius, half_length } => Some(av::Collider::capsule(*radius, half_length * 2.0)),
        Collider::ConvexPolygon { points } => {
            Some(av::Collider::convex_hull(points).ok_or("the points of a ConvexPolygon collider have no area (fewer than 3, or all in a line)")?)
        }
        Collider::Polyline { points } => {
            if points.len() < 2 {
                return Err("a Polyline collider needs at least 2 points".into());
            }
            Some(av::Collider::polyline(points.clone(), None))
        }
        _ => None,
    };
    shape.ok_or_else(|| {
        let (this, other) = if collider.is_2d() { ("2D", "3D") } else { ("3D", "2D") };
        format!("`Collider::{}` is a {this} shape, and this game's physics is {other}", collider.kind())
    })
}

/// What colliders need to know about the hierarchy: whether a body is above them.
#[derive(SystemParam)]
struct Hierarchy<'w, 's> {
    parents: Query<'w, 's, &'static ChildOf>,
    bodies: Query<'w, 's, (), With<crate::RigidBody>>,
}

impl Hierarchy<'_, '_> {
    /// Whether the entity or one above it is a body.
    fn has_body(&self, entity: Entity) -> bool {
        std::iter::once(entity).chain(self.parents.iter_ancestors(entity)).any(|e| self.bodies.contains(e))
    }

    /// Avian's collider, and for a collider without a body, a static body (Avian's colliders
    /// only collide as part of a body).
    fn insert(&self, commands: &mut Commands, entity: Entity, native: av::Collider) {
        let mut entity_commands = commands.entity(entity);
        entity_commands.insert((native, av::CollisionEventsEnabled));
        if !self.has_body(entity) {
            entity_commands.insert(av::RigidBody::Static);
        }
    }
}

/// Avian colliders for changed z3d colliders (except those made from meshes, which wait for
/// their mesh).
fn colliders(mut commands: Commands, changed: Query<(Entity, &Collider, Option<&Name>), Changed<Collider>>, hierarchy: Hierarchy) {
    for (entity, collider, name) in &changed {
        if collider.from_mesh() {
            commands.entity(entity).try_remove::<av::Collider>();
            continue;
        }
        match native_collider(collider) {
            Ok(native) => hierarchy.insert(&mut commands, entity, native),
            Err(problem) => {
                commands.entity(entity).try_remove::<av::Collider>();
                error!("{}: {problem}.", describe(entity, name));
            }
        }
    }
}

type WaitingCollider = (Entity, &'static Collider, Option<&'static Mesh3d>, Option<&'static Name>);

/// Colliders made from an entity's mesh, once the mesh has loaded.
fn colliders_from_meshes(
    mut commands: Commands,
    waiting: Query<WaitingCollider, Without<av::Collider>>,
    meshes: Option<Res<Assets<Mesh>>>,
    mut reported: Local<bevy::platform::collections::HashSet<Entity>>,
    hierarchy: Hierarchy,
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
            Ok(native) => hierarchy.insert(&mut commands, entity, native),
            Err(problem) => {
                if reported.insert(entity) {
                    error!("{}: `Collider::{}`: {problem}.", describe(entity, name), collider.kind());
                }
            }
        }
    }
}

fn describe(entity: Entity, name: Option<&Name>) -> String {
    match name {
        Some(name) => format!("{name} ({entity})"),
        None => format!("Entity {entity}"),
    }
}

fn gravity(gravity: Res<crate::Gravity>, mut native: ResMut<av::Gravity>) {
    if gravity.is_changed() {
        native.0 = vector(gravity.0);
    }
}

/// Velocities the game set, to Avian.
fn push_velocities(
    mut linear: Query<(&crate::LinearVelocity, &mut av::LinearVelocity), ChangedNotCharacter>,
    mut turning: Query<(&crate::AngularVelocity, &mut av::AngularVelocity), Changed<crate::AngularVelocity>>,
) {
    for (velocity, mut native) in &mut linear {
        native.0 = vector(velocity.0);
    }
    for (velocity, mut native) in &mut turning {
        native.0 = angular(velocity.0);
    }
}

/// Velocities after the step, from Avian.
fn pull_velocities(
    mut linear: Query<(&mut crate::LinearVelocity, &av::LinearVelocity), Without<crate::CharacterController>>,
    mut angular: Query<(&mut crate::AngularVelocity, &av::AngularVelocity)>,
) {
    for (mut velocity, native) in &mut linear {
        let new = from_vector(native.0);
        if velocity.0 != new {
            velocity.bypass_change_detection().0 = new;
        }
    }
    for (mut velocity, native) in &mut angular {
        let new = from_angular(native.0);
        if velocity.0 != new {
            velocity.bypass_change_detection().0 = new;
        }
    }
}

fn apply_impulses(mut pending: ResMut<PendingImpulses>, mut bodies: Query<av::Forces>) {
    for impulse in pending.0.drain(..) {
        let Ok(mut forces) = bodies.get_mut(impulse.body) else {
            warn!("Entity {} isn't a dynamic body, so it can't be pushed.", impulse.body);
            continue;
        };
        match impulse.at {
            Some(point) => forces.apply_linear_impulse_at_point(vector(impulse.linear), vector(point)),
            None => forces.apply_linear_impulse(vector(impulse.linear)),
        }
        if impulse.angular != Vec3::ZERO {
            forces.apply_angular_impulse(angular(impulse.angular));
        }
    }
}

fn collision_messages(
    mut started: MessageReader<av::CollisionStart>,
    mut ended: MessageReader<av::CollisionEnd>,
    mut out_started: MessageWriter<CollisionStarted>,
    mut out_ended: MessageWriter<CollisionEnded>,
) {
    for event in started.read() {
        out_started.write(CollisionStarted {
            a: event.collider1,
            b: event.collider2,
            body_a: event.body1.unwrap_or(event.collider1),
            body_b: event.body2.unwrap_or(event.collider2),
        });
    }
    for event in ended.read() {
        out_ended.write(CollisionEnded {
            a: event.collider1,
            b: event.collider2,
            body_a: event.body1.unwrap_or(event.collider1),
            body_b: event.body2.unwrap_or(event.collider2),
        });
    }
}

/// Questions to the physics engine: see [`crate::Physics`]'s documentation in the crate
/// root.
#[derive(SystemParam)]
pub struct Physics<'w, 's> {
    spatial: av::SpatialQuery<'w, 's>,
    collisions: av::Collisions<'w>,
    colliders: Query<'w, 's, (Option<&'static av::ColliderOf>, Has<av::Sensor>)>,
    bodies: Query<'w, 's, &'static av::RigidBodyColliders>,
    gravity: Res<'w, crate::Gravity>,
}

impl Physics<'_, '_> {
    /// The first collider a ray hits.
    pub fn cast_ray(&self, origin: Vec3, direction: Dir3, max_distance: f32, filter: &PhysicsFilter) -> Option<RayHit> {
        let dir = self::direction(direction)?;
        let native = self.filter(filter);
        let hit = self.spatial.cast_ray_predicate(vector(origin), dir, max_distance, true, &native, &|e| self.keep(e, filter))?;
        Some(RayHit {
            entity: hit.entity,
            body: self.body(hit.entity),
            distance: hit.distance,
            point: origin + direction.as_vec3() * hit.distance,
            normal: from_vector(hit.normal),
        })
    }

    /// Every collider a ray hits, nearest first.
    pub fn cast_ray_all(&self, origin: Vec3, direction: Dir3, max_distance: f32, filter: &PhysicsFilter) -> Vec<RayHit> {
        let Some(dir) = self::direction(direction) else { return Vec::new() };
        let native = self.filter(filter);
        let mut hits = Vec::new();
        self.spatial.ray_hits_callback(vector(origin), dir, max_distance, true, &native, |hit| {
            if self.keep(hit.entity, filter) {
                hits.push(RayHit {
                    entity: hit.entity,
                    body: self.body(hit.entity),
                    distance: hit.distance,
                    point: origin + direction.as_vec3() * hit.distance,
                    normal: from_vector(hit.normal),
                });
            }
            true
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
        let native = self.filter(filter);
        let config = av::ShapeCastConfig::from_max_distance(max_distance);
        let hit = self.spatial.cast_shape_predicate(&shape, vector(origin), av::Rotation::from(rotation), dir, &config, &native, &|e| {
            self.keep(e, filter)
        })?;
        Some(ShapeHit {
            entity: hit.entity,
            body: self.body(hit.entity),
            distance: hit.distance,
            point: from_vector(hit.point1),
            normal: from_vector(hit.normal1),
        })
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
        let native = self.filter(filter);
        let mut found = Vec::new();
        self.spatial.shape_intersections_callback(&shape, vector(position), av::Rotation::from(rotation), &native, |entity| {
            if self.keep(entity, filter) {
                found.push(entity);
            }
            true
        });
        found.sort();
        found
    }

    /// The colliders touching this collider, or any collider of this body, now.
    pub fn touching(&self, entity: Entity) -> Vec<Entity> {
        let own: Vec<Entity> = match self.bodies.get(entity) {
            Ok(colliders) => colliders.iter().collect(),
            Err(_) => vec![entity],
        };
        let mut found: Vec<Entity> =
            own.iter().flat_map(|&collider| self.collisions.entities_colliding_with(collider)).filter(|e| !own.contains(e)).collect();
        found.sort();
        found.dedup();
        found
    }

    /// Gravity now.
    pub fn gravity(&self) -> Vec3 {
        self.gravity.0
    }

    fn filter(&self, filter: &PhysicsFilter) -> av::SpatialQueryFilter {
        let mut excluded: Vec<Entity> = Vec::new();
        for &entity in &filter.exclude {
            excluded.push(entity);
            if let Ok(colliders) = self.bodies.get(entity) {
                excluded.extend(colliders.iter());
            }
        }
        av::SpatialQueryFilter::from_mask(av::LayerMask(filter.layers)).with_excluded_entities(excluded)
    }

    fn keep(&self, entity: Entity, filter: &PhysicsFilter) -> bool {
        filter.include_sensors || !self.colliders.get(entity).is_ok_and(|(_, sensor)| sensor)
    }

    fn body(&self, collider: Entity) -> Entity {
        self.colliders.get(collider).ok().and_then(|(of, _)| of.map(|of| of.body)).unwrap_or(collider)
    }
}

// ---------------------------------------------------------------------------------------
// Characters

#[cfg(feature = "avian3d")]
fn rotation(rotation: Quat) -> Quat {
    rotation
}

#[cfg(feature = "avian2d")]
fn rotation(rotation: Quat) -> Rot2 {
    Rot2::radians(rotation.to_euler(EulerRot::ZYX).0)
}

/// A character, as Avian moves it.
type Character<'a> = (
    Entity,
    &'a crate::CharacterController,
    &'a mut crate::CharacterState,
    &'a mut crate::LinearVelocity,
    &'a mut Transform,
    &'a av::Collider,
    &'a crate::Collider,
    Option<&'a crate::GravityScale>,
    Option<&'a crate::CollisionLayers>,
);

/// A velocity the game changed, of a body that isn't a character (characters move their own way).
type ChangedNotCharacter = (Changed<crate::LinearVelocity>, Without<crate::CharacterController>);

/// The characters this step: Avian's move-and-slide, with slopes, steps and keeping to the
/// ground added by z3d.
#[allow(clippy::too_many_arguments)]
fn characters(
    move_and_slide: av::MoveAndSlide,
    mut characters: Query<Character>,
    bodies: Query<(&av::RigidBody, &av::ComputedMass, &av::LinearVelocity)>,
    collider_of: Query<&av::ColliderOf>,
    gravity: Res<crate::Gravity>,
    unit: Res<av::PhysicsLengthUnit>,
    time: Res<Time>,
    mut pushes: ResMut<PendingImpulses>,
    ground_bodies: crate::characters::Ground,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    let skin = 0.01 * unit.0;
    for (entity, controller, mut state, mut velocity, mut transform, shape, collider, gravity_scale, layers) in &mut characters {
        let up = crate::characters::up_of(controller);
        let scale = gravity_scale.map_or(1.0, |g| g.0);
        let wanted = crate::characters::velocity_to_move(velocity.0, &state, up, gravity.0 * scale, dt);
        let start = transform.translation;
        let turn = rotation(transform.rotation);
        let mut filter = av::SpatialQueryFilter::from_excluded_entities([entity]);
        if let Some(layers) = layers {
            filter = filter.with_mask(av::LayerMask(layers.collides_with));
        }
        let config = av::MoveAndSlideConfig::default();
        let min_up = controller.max_slope.to_radians().cos() - 1e-4;
        let walkable = |normal: Vec3| normal.dot(up) >= min_up;
        let flat = |v: Vec3| v - up * v.dot(up);
        let duration = std::time::Duration::from_secs_f32(dt);

        // Move and slide, with slopes too steep to walk up as walls, except for edges low
        // enough to step over: the character's rounded bottom rides up those.
        let bottom = crate::characters::bottom_of(collider);
        let mut hits: Vec<(Entity, Vec3)> = Vec::new();
        let slide = |from: Vec3, by: Vec3, hits: &mut Vec<(Entity, Vec3)>| {
            let out = move_and_slide.move_and_slide(shape, vector(from), turn, vector(by), duration, &config, &filter, |hit| {
                let normal = from_vector(**hit.normal);
                hits.push((hit.entity, normal));
                let above_feet = (from_vector(hit.point) - from_vector(*hit.position)).dot(up) + bottom;
                if !walkable(normal) && normal.dot(up) > 0.0 && above_feet > controller.step_height
                    && let Some(wall) = direction(Dir3::new(flat(normal)).unwrap_or(Dir3::Y))
                {
                    *hit.normal = wall;
                }
                av::MoveAndSlideHitResponse::Accept
            });
            from_vector(out.position)
        };
        let mut end = slide(start, wanted, &mut hits);

        // A step in the way: up, across, and down onto it.
        let across = flat(wanted * dt);
        let went = flat(end - start);
        if state.grounded && controller.step_height > 0.0 && across.length() > 1e-5 && went.length() < across.length() * 0.9 {
            let raise = move_and_slide
                .cast_move(shape, vector(start), turn, vector(up * controller.step_height), skin, &filter)
                .map_or(controller.step_height, |hit| hit.distance);
            let mut step_hits = Vec::new();
            let over = slide(start + up * raise, across / dt, &mut step_hits);
            let down = move_and_slide.cast_move(shape, vector(over), turn, vector(-up * (raise + controller.snap_to_ground)), skin, &filter);
            if let Some(ground) = down.filter(|hit| walkable(from_vector(hit.normal1)))
                && flat(over - start).length() > went.length() + 1e-4
            {
                end = over - up * ground.distance;
                hits.extend(step_hits);
            }
        }

        // Keeping to the ground going down slopes and steps.
        if state.grounded && wanted.dot(up) <= 0.0 && controller.snap_to_ground > 0.0
            && let Some(ground) = move_and_slide.cast_move(shape, vector(end), turn, vector(-up * controller.snap_to_ground), skin, &filter)
            && walkable(from_vector(ground.normal1))
        {
            end -= up * ground.distance;
        }

        // Standing on something?
        let ground = move_and_slide
            .cast_move(shape, vector(end), turn, vector(-up * skin * 2.0), skin, &filter)
            .filter(|hit| walkable(from_vector(hit.normal1)));
        let new_state = match ground {
            Some(hit) => crate::CharacterState { grounded: true, ground_normal: from_vector(hit.normal1), ground: Some(hit.entity) },
            None => crate::CharacterState::default(),
        };

        // Pushing what it walks into: each dynamic body moves at least as fast as the
        // character walks into it.
        if controller.push_bodies {
            let mut pushed = Vec::new();
            for (collider, normal) in hits {
                let Ok(body) = collider_of.get(collider).map(|c| c.body) else { continue };
                let Ok((av::RigidBody::Dynamic, mass, body_velocity)) = bodies.get(body) else { continue };
                if pushed.contains(&body) {
                    continue;
                }
                if let Some(linear) = crate::characters::push(wanted, normal, from_vector(body_velocity.0), mass.value(), up) {
                    pushes.0.push(crate::Impulse { body, linear, angular: Vec3::ZERO, at: None });
                    pushed.push(body);
                }
            }
        }

        // Riding what it stands on: carried as far as that moves this step (after its own move,
        // so standing on it and keeping to it are judged where it is now).
        transform.translation = end + ground_bodies.carry(&new_state, end, dt);
        velocity.0 = crate::characters::velocity_after(end - start, wanted, new_state.grounded, up, dt);
        if *state != new_state {
            *state = new_state;
        }
    }
}
