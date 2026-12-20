//! The physics engines z3d binds itself, Jolt and PhysX (3D), behind z3d's physics
//! components. Both are reached through the same C interface (z3d's own, in
//! `z3d_jolt_sys` and `z3d_physx_sys`), so this one backend serves either; below, "Jolt"
//! stands for whichever is built in.
//!
//! Jolt keeps its own world, so z3d makes a Jolt body for each z3d body: one shape from its
//! collider, or a compound shape when it has several (colliders on its children). A collider
//! with no body above it gets a static body of its own. When a body's or one of its
//! colliders' components change, its Jolt body is made again (keeping its velocity);
//! velocities, pushes, forces and moves of its `Transform` go to Jolt directly. After each
//! step, bodies' `Transform`s and velocities come back from Jolt.
//!
//! Jolt's own C++ API isn't reachable from Rust; [`z3d_jolt_sys`] is z3d's interface to it.

use bevy::ecs::system::SystemParam;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
#[cfg(feature = "jolt")]
use z3d_jolt_sys as zj;
#[cfg(feature = "physx")]
use z3d_physx_sys as zj;

/// Cloth, on Jolt's soft bodies.
#[cfg(feature = "jolt")]
pub mod cloth;

/// The engine's name, for messages.
const ENGINE: &str = if cfg!(feature = "physx") { "PhysX" } else { "Jolt" };

use crate::{
    Collider, CollisionEnded, CollisionStarted, PendingImpulses, PhysicsFilter, PhysicsSettings, RayHit, ShapeHit,
};

pub(crate) struct NativeBackend {
    pub settings: PhysicsSettings,
}

impl Plugin for NativeBackend {
    fn build(&self, app: &mut App) {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, 16) as u32;
        #[cfg(feature = "jolt")]
        let world = zj::World::new(65536, threads);
        // PhysX simulates on an NVIDIA graphics card when the game asks and the computer has
        // one that can (z3d.toml's [physics] gpu); otherwise on the CPU.
        #[cfg(feature = "physx")]
        let world = {
            use crate::PhysicsGpu;
            let wanted = self.settings.gpu.resolved();
            let world = zj::World::new_on(65536, threads, wanted != PhysicsGpu::Off);
            let device = crate::PhysicsDevice { gpu: if world.on_gpu() { zj::gpu_name() } else { None } };
            match (&device.gpu, wanted) {
                (Some(card), _) => info!("PhysX runs on the graphics card ({card})."),
                (None, PhysicsGpu::On) if !zj::GPU_SUPPORT => {
                    warn!("[physics] gpu = \"on\", but PhysX runs on graphics cards on Windows PCs only; it runs on the CPU here.");
                }
                (None, PhysicsGpu::On) => warn!(
                    "[physics] gpu = \"on\", but PhysX can't use a graphics card here, so it runs on the CPU. It needs an NVIDIA \
                     card (GeForce GTX 16 series, RTX, or newer) with a current driver, and PhysXGpu_64.dll next to the game."
                ),
                (None, _) => {}
            }
            app.insert_resource(device);
            world
        };
        app.insert_resource(Native {
            world,
            bodies: HashMap::default(),
            by_id: HashMap::default(),
            owner_of: HashMap::default(),
            #[cfg(feature = "jolt")]
            cloth_ignores: Vec::new(),
            touching: HashMap::default(),
            gravity: None,
            dt: 1.0 / self.settings.steps_per_second as f32,
            reported: HashSet::default(),
            joints: HashMap::default(),
            joints_waiting: Vec::new(),
            characters: HashMap::default(),
        })
        .init_resource::<Pending>();
        dirty_on_remove::<crate::RigidBody>(app);
        dirty_on_remove::<Collider>(app);
        dirty_on_remove::<crate::Friction>(app);
        dirty_on_remove::<crate::Restitution>(app);
        dirty_on_remove::<crate::Sensor>(app);
        dirty_on_remove::<crate::CollisionLayers>(app);
        dirty_on_remove::<crate::Density>(app);
        dirty_on_remove::<crate::Mass>(app);
        dirty_on_remove::<crate::GravityScale>(app);
        dirty_on_remove::<crate::LinearDamping>(app);
        dirty_on_remove::<crate::AngularDamping>(app);
        dirty_on_remove::<crate::LockedAxes>(app);
        dirty_on_remove::<crate::Ccd>(app);
        dirty_on_remove::<crate::CharacterController>(app);
        app.add_systems(FixedPostUpdate, (note_changes, step).chain().in_set(NativeSystems).after(crate::joints::joint_frames))
            .add_observer(|remove: On<Remove<crate::Joint>>, mut pending: ResMut<Pending>| pending.joints_gone.push(remove.entity));
    }
}

/// z3d's Jolt systems: note what the game changed, then step Jolt.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativeSystems;

/// The Jolt world and which entity each of its bodies is.
#[derive(Resource)]
pub(crate) struct Native {
    world: zj::World,
    /// Each entity with a Jolt body (a z3d body, or a collider without one).
    bodies: HashMap<Entity, Body>,
    by_id: HashMap<u32, Entity>,
    /// Each collider's body entity.
    owner_of: HashMap<Entity, Entity>,
    /// Cloths and the entity whose body each passes through (its wearer).
    #[cfg(feature = "jolt")]
    cloth_ignores: Vec<(u32, Entity)>,
    /// Colliders touching now, each pair once (smaller entity first), with how many of
    /// Jolt's contacts make it up.
    touching: HashMap<(Entity, Entity), u32>,
    gravity: Option<Vec3>,
    dt: f32,
    /// Problems said once.
    reported: HashSet<(Entity, String)>,
    /// Each z3d joint's Jolt joint.
    joints: HashMap<Entity, MadeJoint>,
    /// Joints whose bodies aren't made yet.
    joints_waiting: Vec<Entity>,
    /// Characters, made as Jolt's virtual characters instead of bodies. Each is in `bodies`
    /// too, as its inner body (which queries and other bodies see).
    characters: HashMap<Entity, zj::Character>,
}

struct MadeJoint {
    joint: zj::Joint,
    /// Its bodies: the other one (`None` for the world) and its own.
    bodies: (Option<Entity>, Entity),
}

struct Body {
    id: u32,
    /// Its colliders; a contact's or hit's `sub` is the index.
    colliders: Vec<Entity>,
    motion: zj::Motion,
    /// The `Transform` z3d last wrote (translation, rotation): a different one means the game
    /// moved the body.
    written: Option<(Vec3, Quat)>,
}

/// What the game changed since the last step.
#[derive(Resource, Default)]
struct Pending {
    /// Entities whose body (or own body) must be made again.
    dirty: Vec<Entity>,
    moved: Vec<Entity>,
    velocity: Vec<Entity>,
    /// Joints added or changed, and joints removed.
    joints: Vec<Entity>,
    joints_gone: Vec<Entity>,
}

/// When `Z` goes, the body it belonged to is made again. The body is worked out now, while
/// the entity is still in its place.
fn dirty_on_remove<Z: Component>(app: &mut App) {
    app.add_observer(
        |remove: On<Remove<Z>>, mut pending: ResMut<Pending>, parents: Query<&ChildOf>, bodies: Query<(), With<crate::RigidBody>>| {
            let entity = remove.entity;
            pending.dirty.push(entity);
            if let Some(body) = parents.iter_ancestors(entity).find(|&e| bodies.contains(e)) {
                pending.dirty.push(body);
            }
        },
    );
}

type Configured = Or<(
    Changed<crate::RigidBody>,
    Changed<Collider>,
    Changed<crate::Friction>,
    Changed<crate::Restitution>,
    Changed<crate::Sensor>,
    Changed<crate::CollisionLayers>,
    Changed<crate::Density>,
    Changed<crate::Mass>,
    Changed<crate::GravityScale>,
    Changed<crate::LinearDamping>,
    Changed<crate::AngularDamping>,
    Changed<crate::LockedAxes>,
    Changed<crate::Ccd>,
    Changed<crate::CharacterController>,
)>;

type HasPhysics = Or<(With<crate::RigidBody>, With<Collider>)>;

type ChangedVelocity = Or<(Changed<crate::LinearVelocity>, Changed<crate::AngularVelocity>)>;

fn note_changes(
    mut pending: ResMut<Pending>,
    joints: Query<Entity, (With<crate::Joint>, crate::joints::JointChanged)>,
    configured: Query<Entity, Configured>,
    moved: Query<Entity, (Changed<Transform>, HasPhysics)>,
    velocity: Query<Entity, ChangedVelocity>,
) {
    pending.dirty.extend(configured.iter());
    pending.joints.extend(joints.iter());
    pending.moved.extend(moved.iter());
    pending.velocity.extend(velocity.iter());
}

/// Where an entity is in the world, from the `Transform`s up its hierarchy (`GlobalTransform`
/// is only worked out later in the frame).
fn global(world: &World, entity: Entity) -> GlobalTransform {
    let mut result = world.get::<Transform>(entity).map_or(GlobalTransform::IDENTITY, |t| GlobalTransform::from(*t));
    let mut current = entity;
    while let Some(parent) = world.get::<ChildOf>(current).map(ChildOf::parent) {
        if let Some(transform) = world.get::<Transform>(parent) {
            result = GlobalTransform::from(*transform) * result;
        }
        current = parent;
    }
    result
}

fn has_body(world: &World, entity: Entity) -> bool {
    world.get::<crate::RigidBody>(entity).is_some()
}

/// The entity whose Jolt body a collider (or body) belongs to: the nearest body at or above
/// it, else a collider itself.
fn owner(world: &World, entity: Entity) -> Option<Entity> {
    world.get_entity(entity).ok()?;
    let mut current = entity;
    loop {
        if has_body(world, current) {
            return Some(current);
        }
        match world.get::<ChildOf>(current) {
            Some(child_of) => current = child_of.parent(),
            None => break,
        }
    }
    world.get::<Collider>(entity).is_some().then_some(entity)
}

/// A body's colliders: on it, and below it up to the next body.
fn colliders_of(world: &World, owner: Entity) -> Vec<Entity> {
    if !has_body(world, owner) {
        return if world.get::<Collider>(owner).is_some() { vec![owner] } else { Vec::new() };
    }
    let mut found = Vec::new();
    let mut stack = vec![owner];
    while let Some(entity) = stack.pop() {
        if world.get::<Collider>(entity).is_some() {
            found.push(entity);
        }
        if let Some(children) = world.get::<Children>(entity) {
            let mut below: Vec<Entity> = children.iter().filter(|&child| !has_body(world, child)).collect();
            below.reverse();
            stack.extend(below);
        }
    }
    found
}

fn array(v: Vec3) -> [f32; 3] {
    v.to_array()
}

fn quat(q: Quat) -> [f32; 4] {
    q.to_array()
}

/// Jolt's shape for a z3d collider (for `...FromMesh`, the shape of the entity's mesh), or why
/// there's none. `Ok(None)`: its mesh isn't loaded yet.
fn shape(world: &World, collider: &Collider, entity: Option<Entity>, density: f32) -> Result<Option<zj::Shape>, String> {
    if !collider.from_mesh() {
        return plain_shape(collider, density).map(Some);
    }
    let Some(handle) = entity.and_then(|e| world.get::<Mesh3d>(e)) else {
        return Err(format!("`Collider::{}` needs a Mesh3d on the same entity", collider.kind()));
    };
    let Some(mesh) = world.get_resource::<Assets<Mesh>>().and_then(|meshes| meshes.get(&handle.0)) else {
        return Ok(None);
    };
    let resolved = crate::collider_from_mesh(collider, mesh).ok_or("its mesh has no triangles with 3D positions")?;
    plain_shape(&resolved, density).map(Some)
}

/// Jolt's shape for a collider that doesn't come from a mesh.
fn plain_shape(collider: &Collider, density: f32) -> Result<zj::Shape, String> {
    match collider {
        Collider::Sphere { radius } => zj::Shape::sphere(*radius, density),
        Collider::Cuboid { half_size } => zj::Shape::cuboid(array(*half_size), density),
        Collider::Capsule { radius, half_length } => zj::Shape::capsule(*half_length, *radius, density),
        Collider::Cylinder { radius, half_height } => zj::Shape::cylinder(*half_height, *radius, density),
        Collider::Cone { radius, height } => {
            // Jolt has no cone: the convex shape around its base circle and point.
            let mut points: Vec<[f32; 3]> = (0..32)
                .map(|i| {
                    let angle = i as f32 / 32.0 * std::f32::consts::TAU;
                    [radius * angle.cos(), -height / 2.0, radius * angle.sin()]
                })
                .collect();
            points.push([0.0, height / 2.0, 0.0]);
            zj::Shape::convex_hull(&points, density)
        }
        Collider::ConvexHull { points } => {
            let points: Vec<[f32; 3]> = points.iter().map(|p| p.to_array()).collect();
            zj::Shape::convex_hull(&points, density).map_err(|e| format!("the points of a ConvexHull collider don't make a shape ({e})"))
        }
        Collider::TriMesh { vertices, indices } => {
            if let Some(bad) = indices.iter().flatten().find(|&&i| i as usize >= vertices.len()) {
                return Err(format!("a TriMesh collider's index {bad} is past its {} vertices", vertices.len()));
            }
            let vertices: Vec<[f32; 3]> = vertices.iter().map(|v| v.to_array()).collect();
            zj::Shape::mesh(&vertices, indices)
        }
        Collider::Heightfield { heights, columns, rows, scale, holes } => {
            crate::heightfield::check(heights, *columns, *rows, *scale, holes)?;
            zj::Shape::heightfield(heights, holes, *columns, *rows, array(*scale)).map_err(|e| format!("a Heightfield collider: {e}"))
        }
        Collider::ConvexHullFromMesh | Collider::TriMeshFromMesh => {
            Err(format!("`Collider::{}` needs an entity's mesh; use ConvexHull or TriMesh here", collider.kind()))
        }
        _ => Err(format!("`Collider::{}` is a 2D shape, and {ENGINE} is 3D only", collider.kind())),
    }
}

impl Native {
    fn report(&mut self, entity: Entity, name: Option<&Name>, problem: String) {
        if self.reported.insert((entity, problem.clone())) {
            match name {
                Some(name) => error!("{name} ({entity}): {problem}."),
                None => error!("Entity {entity}: {problem}."),
            }
        }
    }

    /// Removes an entity's Jolt body, ending its contacts.
    /// Makes the Jolt joint of a z3d joint. `false` when its bodies aren't made yet.
    fn make_joint(&mut self, world: &World, entity: Entity) -> bool {
        let (Some(joint), Some(frames)) = (world.get::<crate::Joint>(entity), world.get::<crate::JointFrames>(entity)) else {
            return true;
        };
        let Some(id2) = self.bodies.get(&frames.body2).map(|b| b.id) else { return false };
        let id1 = match frames.body1 {
            Some(body1) => match self.bodies.get(&body1) {
                Some(body) => body.id,
                None => return false,
            },
            None => zj::NO_BODY,
        };
        // The joint's frames in the world, from where its bodies are now.
        let world_frame = |id: u32, frame: Isometry3d| -> (Vec3, Quat) {
            if id == zj::NO_BODY {
                return (Vec3::from(frame.translation), frame.rotation);
            }
            let (position, rotation, ..) = self.world.state(id);
            let (position, rotation) = (Vec3::from_array(position), Quat::from_array(rotation));
            (position + rotation * Vec3::from(frame.translation), rotation * frame.rotation)
        };
        let ((p1, r1), (p2, r2)) = (world_frame(id1, frames.frame1), world_frame(id2, frames.frame2));
        let angular = joint.kind == crate::JointKind::Hinge;
        let unit = |x: f32| if angular { x.to_radians() } else { x };
        let (limit_min, limit_max, has_limits) = match (joint.kind, joint.limits) {
            (crate::JointKind::Distance, None) => (frames.rest_length, frames.rest_length, true),
            (_, Some(l)) => (unit(l.x.min(l.y)), unit(l.x.max(l.y)), true),
            (_, None) => (0.0, 0.0, false),
        };
        let (motor, motor_target, max_force) = match joint.motor.filter(|_| matches!(joint.kind, crate::JointKind::Hinge | crate::JointKind::Slider)) {
            Some(crate::JointMotor { target: Some(target), max_force, .. }) => (zj::MotorMode::Position, unit(target), max_force),
            Some(motor) => (zj::MotorMode::Speed, unit(motor.speed), motor.max_force),
            None => (zj::MotorMode::Off, 0.0, f32::MAX),
        };
        let settings = zj::JointSettings {
            point1: array(p1),
            point2: array(p2),
            axis1: array(r1 * Vec3::Y),
            normal1: array(r1 * Vec3::X),
            axis2: array(r2 * Vec3::Y),
            normal2: array(r2 * Vec3::X),
            limit_min,
            limit_max,
            motor_target,
            max_force,
            kind: match joint.kind {
                crate::JointKind::Fixed => zj::JointKind::Fixed,
                crate::JointKind::Hinge => zj::JointKind::Hinge,
                crate::JointKind::Slider => zj::JointKind::Slider,
                crate::JointKind::Ball => zj::JointKind::Ball,
                crate::JointKind::Distance => zj::JointKind::Distance,
            },
            has_limits,
            motor,
            collide: joint.collide,
        };
        match self.world.add_joint(id1, id2, &settings) {
            Some(made) => {
                self.joints.insert(entity, MadeJoint { joint: made, bodies: (frames.body1, frames.body2) });
                true
            }
            None => false,
        }
    }

    fn remove(&mut self, owner: Entity, ended: &mut Vec<CollisionEnded>) {
        let Some(body) = self.bodies.remove(&owner) else { return };
        match self.characters.remove(&owner) {
            Some(character) => self.world.remove_character(character),
            None => self.world.remove_body(body.id),
        }
        self.by_id.remove(&body.id);
        for collider in &body.colliders {
            if self.owner_of.get(collider) == Some(&owner) {
                self.owner_of.remove(collider);
            }
        }
        let gone: Vec<(Entity, Entity)> =
            self.touching.keys().filter(|(a, b)| body.colliders.contains(a) || body.colliders.contains(b)).copied().collect();
        for (a, b) in gone {
            self.touching.remove(&(a, b));
            ended.push(CollisionEnded { a, b, body_a: self.body_entity(a), body_b: self.body_entity(b) });
        }
    }

    fn body_entity(&self, collider: Entity) -> Entity {
        self.owner_of.get(&collider).copied().unwrap_or(collider)
    }

    /// The collider a contact or hit is on.
    fn collider(&self, id: u32, sub: u32) -> Option<Entity> {
        let body = self.bodies.get(self.by_id.get(&id)?)?;
        body.colliders.get(sub as usize).or(body.colliders.first()).copied()
    }

    /// Makes an entity's Jolt body (again). Returns false when it must wait (a mesh loading).
    fn build(&mut self, world: &World, owner: Entity) -> bool {
        let colliders = colliders_of(world, owner);
        if colliders.is_empty() {
            return true;
        }
        let name = world.get::<Name>(owner);
        let place = global(world, owner);
        let (_, owner_rotation, owner_position) = place.to_scale_rotation_translation();
        let mut parts = Vec::new();
        for &collider in &colliders {
            let density = world.get::<crate::Density>(collider).map_or(1.0, |d| d.0);
            let made = match shape(world, world.get::<Collider>(collider).expect("a collider"), Some(collider), density) {
                Ok(Some(made)) => made,
                Ok(None) => return false,
                Err(problem) => {
                    self.report(collider, world.get::<Name>(collider), problem);
                    return true;
                }
            };
            let (scale, rotation, position) = global(world, collider).to_scale_rotation_translation();
            let made = if (scale - Vec3::ONE).abs().max_element() > 1e-6 { made.scaled(array(scale)) } else { made };
            let local_position = owner_rotation.inverse() * (position - owner_position);
            let local_rotation = owner_rotation.inverse() * rotation;
            parts.push((made, local_position, local_rotation));
        }
        let only_one_in_place = parts.len() == 1 && parts[0].1.length() < 1e-6 && parts[0].2.angle_between(Quat::IDENTITY) < 1e-6;
        let body_shape = if only_one_in_place {
            parts.pop().expect("one part").0
        } else {
            let placed: Vec<(&zj::Shape, [f32; 3], [f32; 4])> = parts.iter().map(|(s, p, r)| (s, array(*p), quat(*r))).collect();
            match zj::Shape::compound(&placed) {
                Ok(compound) => compound,
                Err(problem) => {
                    self.report(owner, name, format!("its colliders don't make a shape together ({problem})"));
                    return true;
                }
            }
        };

        let first = colliders[0];
        let motion = match world.get::<crate::RigidBody>(owner) {
            Some(crate::RigidBody::Dynamic) => zj::Motion::Dynamic,
            Some(crate::RigidBody::Kinematic) => zj::Motion::Kinematic,
            Some(crate::RigidBody::Static) | None => zj::Motion::Static,
        };
        let has_mesh = colliders.iter().any(|&c| matches!(world.get::<Collider>(c), Some(Collider::TriMesh { .. } | Collider::TriMeshFromMesh)));
        if motion == zj::Motion::Dynamic && has_mesh {
            self.report(owner, name, format!("a dynamic body can't be made of triangles (TriMesh) in {ENGINE}; use ConvexHull, or make it Static or Kinematic"));
            return true;
        }
        let has_heightfield = colliders.iter().any(|&c| matches!(world.get::<Collider>(c), Some(Collider::Heightfield { .. })));
        if motion == zj::Motion::Dynamic && has_heightfield {
            self.report(owner, name, format!("a dynamic body can't be made of a Heightfield in {ENGINE}; make it Static or Kinematic"));
            return true;
        }
        let locked = world.get::<crate::LockedAxes>(owner).copied().unwrap_or_default();
        let allowed_dofs = [locked.translate_x, locked.translate_y, locked.translate_z, locked.rotate_x, locked.rotate_y, locked.rotate_z]
            .iter()
            .enumerate()
            .fold(0u8, |bits, (i, &locked)| if locked { bits } else { bits | (1 << i) });
        // Jolt can't move a body locked every way; that's a kinematic body standing still.
        let motion = if allowed_dofs == 0 && motion == zj::Motion::Dynamic { zj::Motion::Kinematic } else { motion };
        let layers = world.get::<crate::CollisionLayers>(first).copied().unwrap_or_default();
        let settings = zj::BodySettings {
            position: array(owner_position),
            rotation: quat(owner_rotation),
            linear_velocity: array(world.get::<crate::LinearVelocity>(owner).map_or(Vec3::ZERO, |v| v.0)),
            angular_velocity: array(world.get::<crate::AngularVelocity>(owner).map_or(Vec3::ZERO, |v| v.0)),
            member: layers.member_of,
            collides: layers.collides_with,
            friction: world.get::<crate::Friction>(first).copied().unwrap_or_default().0,
            restitution: world.get::<crate::Restitution>(first).copied().unwrap_or_default().0,
            gravity_scale: world.get::<crate::GravityScale>(owner).copied().unwrap_or_default().0,
            linear_damping: world.get::<crate::LinearDamping>(owner).copied().unwrap_or_default().0,
            angular_damping: world.get::<crate::AngularDamping>(owner).copied().unwrap_or_default().0,
            mass: world.get::<crate::Mass>(owner).map_or(0.0, |m| m.0),
            motion,
            sensor: world.get::<crate::Sensor>(first).is_some(),
            ccd: world.get::<crate::Ccd>(owner).is_some(),
            allowed_dofs: if allowed_dofs == 0 { 0b11_1111 } else { allowed_dofs },
        };
        let id = match world.get::<crate::CharacterController>(owner) {
            Some(controller) if motion == zj::Motion::Kinematic => {
                let character = zj::CharacterSettings {
                    position: settings.position,
                    rotation: settings.rotation,
                    up: array(crate::characters::up_of(controller)),
                    max_slope: controller.max_slope.to_radians(),
                    step_height: controller.step_height,
                    snap_down: controller.snap_to_ground,
                    max_strength: if controller.push_bodies { 100.0 } else { 0.0 },
                    mass: 70.0,
                    member: layers.member_of,
                    collides: layers.collides_with,
                };
                let (made, inner) = self.world.add_character(&body_shape, &character);
                self.characters.insert(owner, made);
                inner
            }
            Some(_) => {
                self.report(owner, name, "a CharacterController needs RigidBody::Kinematic; it's made as a plain body".into());
                self.world.add_body(&body_shape, &settings)
            }
            None => self.world.add_body(&body_shape, &settings),
        };
        if id == zj::NO_BODY {
            self.report(owner, name, format!("{ENGINE}'s world is full (65536 bodies)"));
            return true;
        }
        self.by_id.insert(id, owner);
        for &collider in &colliders {
            self.owner_of.insert(collider, owner);
        }
        // Cloths that pass through this entity's body (they're worn by it) pass through the
        // new one from its first step.
        #[cfg(feature = "jolt")]
        for &(cloth, entity) in &self.cloth_ignores {
            if entity == owner || colliders.contains(&entity) {
                self.world.ignore_pair(cloth, id, true);
            }
        }
        self.bodies.insert(owner, Body { id, colliders, motion, written: None });
        true
    }
}

/// One physics step: the game's changes to Jolt, Jolt's step, and its results back.
fn step(world: &mut World) {
    let pending = std::mem::take(&mut *world.resource_mut::<Pending>());
    let impulses = std::mem::take(&mut world.resource_mut::<PendingImpulses>().0);
    let gravity = world.resource::<crate::Gravity>().0;
    let mut native = world.remove_resource::<Native>().expect("the physics world");
    let mut started = Vec::new();
    let mut ended = Vec::new();

    // Bodies to make again: those whose components changed, in a fixed order (the same
    // steps must make the same bodies in the same order).
    let mut owners: Vec<Entity> = Vec::new();
    for entity in pending.dirty {
        owners.extend(owner(world, entity));
        owners.extend(native.owner_of.get(&entity).copied());
        if native.bodies.contains_key(&entity) {
            owners.push(entity);
        }
    }
    owners.sort();
    owners.dedup();

    // Joints come off before their bodies (Jolt needs that), and go back on once the bodies
    // are made again.
    let mut rejoin: Vec<Entity> = native
        .joints
        .iter()
        .filter(|(_, made)| made.bodies.0.is_some_and(|b| owners.contains(&b)) || owners.contains(&made.bodies.1))
        .map(|(entity, _)| *entity)
        .collect();
    for entity in rejoin.iter().chain(&pending.joints_gone).chain(&pending.joints) {
        if let Some(made) = native.joints.remove(entity) {
            native.world.remove_joint(made.joint);
        }
    }
    rejoin.extend(pending.joints);
    rejoin.append(&mut native.joints_waiting);

    let mut waiting = Vec::new();
    let mut added = 0;
    for owner in owners {
        native.remove(owner, &mut ended);
        if world.get_entity(owner).is_err() {
            continue;
        }
        if native.build(world, owner) {
            added += usize::from(native.bodies.contains_key(&owner));
        } else {
            waiting.push(owner);
        }
    }
    if added >= 16 {
        native.world.optimize();
    }
    rejoin.sort();
    rejoin.dedup();
    for entity in rejoin {
        if !native.make_joint(world, entity) {
            native.joints_waiting.push(entity);
        }
    }

    // Bodies the game moved, and velocities it set.
    let mut moved = pending.moved;
    moved.sort();
    moved.dedup();
    for entity in moved {
        let Some(body) = native.bodies.get(&entity) else { continue };
        let Some(transform) = world.get::<Transform>(entity) else { continue };
        if body.written == Some((transform.translation, transform.rotation)) {
            continue;
        }
        let (_, rotation, position) = global(world, entity).to_scale_rotation_translation();
        let id = body.id;
        match native.characters.get(&entity) {
            Some(character) => native.world.set_character_position(character, array(position)),
            None => native.world.set_transform(id, array(position), quat(rotation)),
        }
    }
    let mut velocity = pending.velocity;
    velocity.sort();
    velocity.dedup();
    for entity in velocity {
        let Some(body) = native.bodies.get(&entity).filter(|_| !native.characters.contains_key(&entity)) else { continue };
        let linear = world.get::<crate::LinearVelocity>(entity).map_or(Vec3::ZERO, |v| v.0);
        let angular = world.get::<crate::AngularVelocity>(entity).map_or(Vec3::ZERO, |v| v.0);
        let id = body.id;
        native.world.set_velocity(id, array(linear), array(angular));
    }

    // Forces for this step, and pushes.
    let mut forced: Vec<(Entity, Vec3, Vec3)> = world
        .query::<(Entity, Option<&crate::ConstantForce>, Option<&crate::ConstantTorque>)>()
        .iter(world)
        .filter(|(_, f, t)| f.is_some() || t.is_some())
        .map(|(e, f, t)| (e, f.map_or(Vec3::ZERO, |f| f.0), t.map_or(Vec3::ZERO, |t| t.0)))
        .collect();
    forced.sort_by_key(|(e, ..)| *e);
    for (entity, force, torque) in forced {
        if let Some(body) = native.bodies.get(&entity).filter(|b| b.motion == zj::Motion::Dynamic) {
            let id = body.id;
            native.world.add_force(id, array(force), array(torque));
        }
    }
    for impulse in impulses {
        match native.bodies.get(&impulse.body).filter(|b| b.motion == zj::Motion::Dynamic) {
            Some(body) => {
                let id = body.id;
                native.world.add_impulse(id, array(impulse.linear), impulse.at.map(array), array(impulse.angular));
            }
            None => warn!("Entity {} isn't a dynamic body, so it can't be pushed.", impulse.body),
        }
    }
    if native.gravity != Some(gravity) {
        native.world.set_gravity(array(gravity));
        native.gravity = Some(gravity);
    }

    let dt = native.dt;

    // Characters move first, one at a time.
    let mut characters: Vec<Entity> = native.characters.keys().copied().collect();
    characters.sort();
    let mut moved_characters = Vec::new();
    for entity in characters {
        let (Some(controller), Some(state)) = (world.get::<crate::CharacterController>(entity), world.get::<crate::CharacterState>(entity)) else { continue };
        let up = crate::characters::up_of(controller);
        let pull = gravity * world.get::<crate::GravityScale>(entity).map_or(1.0, |g| g.0);
        let velocity = world.get::<crate::LinearVelocity>(entity).map_or(Vec3::ZERO, |v| v.0);
        let wanted = crate::characters::velocity_to_move(velocity, state, up, pull, dt);
        let before = global(world, entity).translation();
        let character = &native.characters[&entity];
        let after = native.world.update_character(character, dt, array(wanted), array(pull));
        moved_characters.push((entity, up, wanted, before, after));
    }

    let problems = native.world.step(dt);
    if problems != 0 {
        warn_once!("{ENGINE} reported problems stepping (flags {problems:#x}): too many bodies or contacts for its buffers.");
    }

    // Results back: places and velocities of moving bodies.
    let mut moving: Vec<(Entity, u32)> = native
        .bodies
        .iter()
        .filter(|(e, b)| b.motion != zj::Motion::Static && !native.characters.contains_key(*e))
        .map(|(e, b)| (*e, b.id))
        .collect();
    moving.sort();
    for (entity, id) in moving {
        let (position, rotation, linear, angular) = native.world.state(id);
        let (position, rotation) = (Vec3::from_array(position), Quat::from_array(rotation));
        let parent = world.get::<ChildOf>(entity).map(|c| global(world, c.parent()));
        let (local_position, local_rotation) = match parent {
            Some(parent) => {
                let (_, parent_rotation, _) = parent.to_scale_rotation_translation();
                (parent.affine().inverse().transform_point3(position), parent_rotation.inverse() * rotation)
            }
            None => (position, rotation),
        };
        if let Some(mut transform) = world.get_mut::<Transform>(entity)
            && (transform.translation != local_position || transform.rotation != local_rotation)
        {
            transform.translation = local_position;
            transform.rotation = local_rotation;
        }
        if let Some(body) = native.bodies.get_mut(&entity) {
            body.written = Some((local_position, local_rotation));
        }
        if let Some(mut velocity) = world.get_mut::<crate::LinearVelocity>(entity)
            && velocity.0 != Vec3::from_array(linear)
        {
            velocity.bypass_change_detection().0 = Vec3::from_array(linear);
        }
        if let Some(mut velocity) = world.get_mut::<crate::AngularVelocity>(entity)
            && velocity.0 != Vec3::from_array(angular)
        {
            velocity.bypass_change_detection().0 = Vec3::from_array(angular);
        }
    }

    // Characters: where they went, how fast, and what they stand on.
    for (entity, up, wanted, before, after) in moved_characters {
        let moved_to = Vec3::from_array(after.position);
        let grounded = after.ground == zj::Ground::On;
        let state = crate::CharacterState {
            grounded,
            ground_normal: if grounded { Vec3::from_array(after.ground_normal) } else { Vec3::ZERO },
            ground: if grounded { native.collider(after.ground_body, 0) } else { None },
        };
        // Riding what it stands on: carried as far as that moved this step.
        let carry = if grounded {
            let body = |e: Entity| {
                let kind = *world.get::<crate::RigidBody>(e)?;
                let linear = world.get::<crate::LinearVelocity>(e).map_or(Vec3::ZERO, |v| v.0);
                let angular = world.get::<crate::AngularVelocity>(e).map_or(Vec3::ZERO, |v| v.0);
                Some((kind, linear, angular, global(world, e).translation()))
            };
            crate::characters::ground_velocity(state.ground, moved_to, body, |e| world.get::<ChildOf>(e).map(ChildOf::parent)) * dt
        } else {
            Vec3::ZERO
        };
        let position = moved_to + carry;
        if carry != Vec3::ZERO
            && let Some(character) = native.characters.get(&entity)
        {
            native.world.set_character_position(character, array(position));
        }
        let local = match world.get::<ChildOf>(entity).map(|c| global(world, c.parent())) {
            Some(parent) => parent.affine().inverse().transform_point3(position),
            None => position,
        };
        if let Some(mut transform) = world.get_mut::<Transform>(entity) {
            if transform.translation != local {
                transform.translation = local;
            }
            let rotation = transform.rotation;
            if let Some(body) = native.bodies.get_mut(&entity) {
                body.written = Some((local, rotation));
            }
        }
        if let Some(mut velocity) = world.get_mut::<crate::LinearVelocity>(entity) {
            velocity.0 = crate::characters::velocity_after(moved_to - before, wanted, grounded, up, dt);
        }
        if let Some(mut current) = world.get_mut::<crate::CharacterState>(entity)
            && *current != state
        {
            *current = state;
        }
    }

    // Contacts, as collider pairs.
    for event in native.world.contact_events() {
        let (Some(a), Some(b)) = (native.collider(event.body1, event.sub1), native.collider(event.body2, event.sub2)) else { continue };
        let key = if a < b { (a, b) } else { (b, a) };
        if event.added == 1 {
            let count = native.touching.entry(key).or_insert(0);
            *count += 1;
            if *count == 1 {
                started.push(CollisionStarted { a: key.0, b: key.1, body_a: native.body_entity(key.0), body_b: native.body_entity(key.1) });
            }
        } else if let Some(count) = native.touching.get_mut(&key) {
            *count -= 1;
            if *count == 0 {
                native.touching.remove(&key);
                ended.push(CollisionEnded { a: key.0, b: key.1, body_a: native.body_entity(key.0), body_b: native.body_entity(key.1) });
            }
        }
    }

    world.resource_mut::<Pending>().dirty.extend(waiting);
    world.insert_resource(native);
    world.write_message_batch(ended);
    world.write_message_batch(started);
}

/// Questions to the physics engine: see [`crate::Physics`]'s documentation in the crate
/// root.
#[derive(SystemParam)]
pub struct Physics<'w, 's> {
    native: Res<'w, Native>,
    gravity: Res<'w, crate::Gravity>,
    _state: Local<'s, ()>,
}

impl Physics<'_, '_> {
    fn filter(&self, filter: &PhysicsFilter) -> zj::Filter {
        let mut exclude: Vec<u32> = filter
            .exclude
            .iter()
            .filter_map(|e| self.native.bodies.get(e).or_else(|| self.native.owner_of.get(e).and_then(|o| self.native.bodies.get(o))))
            .map(|b| b.id)
            .collect();
        exclude.sort();
        exclude.dedup();
        zj::Filter { layers: filter.layers, include_sensors: filter.include_sensors, exclude }
    }

    fn ray_hit(&self, hit: zj::Hit) -> Option<RayHit> {
        let entity = self.native.collider(hit.body, hit.sub)?;
        Some(RayHit {
            entity,
            body: self.native.body_entity(entity),
            distance: hit.distance,
            point: Vec3::from_array(hit.point),
            normal: Vec3::from_array(hit.normal),
        })
    }

    /// The first collider a ray hits.
    pub fn cast_ray(&self, origin: Vec3, direction: Dir3, max_distance: f32, filter: &PhysicsFilter) -> Option<RayHit> {
        let hit = self.native.world.cast_ray(array(origin), array(direction.as_vec3() * max_distance), &self.filter(filter))?;
        self.ray_hit(hit)
    }

    /// Every collider a ray hits, nearest first.
    pub fn cast_ray_all(&self, origin: Vec3, direction: Dir3, max_distance: f32, filter: &PhysicsFilter) -> Vec<RayHit> {
        let hits = self.native.world.cast_ray_all(array(origin), array(direction.as_vec3() * max_distance), &self.filter(filter));
        let mut found: Vec<RayHit> = hits.into_iter().filter_map(|h| self.ray_hit(h)).collect();
        found.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        found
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
        let made = match self.query_shape(shape) {
            Ok(made) => made,
            Err(problem) => {
                error!("cast_shape: {problem}.");
                return None;
            }
        };
        let hit = self.native.world.cast_shape(&made, array(origin), quat(rotation), array(direction.as_vec3() * max_distance), &self.filter(filter))?;
        let entity = self.native.collider(hit.body, hit.sub)?;
        Some(ShapeHit {
            entity,
            body: self.native.body_entity(entity),
            distance: hit.distance,
            point: Vec3::from_array(hit.point),
            normal: Vec3::from_array(hit.normal),
        })
    }

    /// The colliders overlapping a shape placed at `position`.
    pub fn overlaps(&self, shape: &Collider, position: Vec3, rotation: Quat, filter: &PhysicsFilter) -> Vec<Entity> {
        let made = match self.query_shape(shape) {
            Ok(made) => made,
            Err(problem) => {
                error!("overlaps: {problem}.");
                return Vec::new();
            }
        };
        let mut found: Vec<Entity> = self
            .native
            .world
            .overlaps(&made, array(position), quat(rotation), &self.filter(filter))
            .into_iter()
            .filter_map(|hit| self.native.collider(hit.body, hit.sub))
            .collect();
        found.sort();
        found.dedup();
        found
    }

    /// The colliders touching this collider, or any collider of this body, now.
    pub fn touching(&self, entity: Entity) -> Vec<Entity> {
        let own: Vec<Entity> = match self.native.bodies.get(&entity) {
            Some(body) => body.colliders.clone(),
            None => vec![entity],
        };
        let mut found: Vec<Entity> = self
            .native
            .touching
            .keys()
            .filter_map(|&(a, b)| {
                if own.contains(&a) && !own.contains(&b) {
                    Some(b)
                } else if own.contains(&b) && !own.contains(&a) {
                    Some(a)
                } else {
                    None
                }
            })
            .collect();
        found.sort();
        found.dedup();
        found
    }

    /// Gravity now.
    pub fn gravity(&self) -> Vec3 {
        self.gravity.0
    }

    fn query_shape(&self, collider: &Collider) -> Result<zj::Shape, String> {
        plain_shape(collider, 1.0)
    }
}
