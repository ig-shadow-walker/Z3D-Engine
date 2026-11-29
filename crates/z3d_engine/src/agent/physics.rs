//! `z3d physics`: looking into the game's physics and pushing it, the same on every physics
//! engine.
//!
//! - `z3d.physics`: the engine, gravity, steps a second, and how many bodies, colliders and
//!   touching pairs there are.
//! - `z3d.physics_ray`, `z3d.physics_cast`, `z3d.physics_overlaps`: rays, moving shapes and
//!   overlap tests, answered by the engine as the game's own code would ask them.
//! - `z3d.physics_touching`: what touches an entity, or every touching pair.
//! - `z3d.physics_push`: a push (impulse) on a body, applied at the next physics step.
//! - `z3d.physics_gravity`: reads or changes gravity.
//! - `z3d.physics_events`: the collisions that started and ended, with when.
//! - `z3d.physics_outlines`: draws every collider's outline (in pictures too).
//!
//! Places are given as `[x, y, z]` (or `[x, y]` in 2D), or as an entity's address, meaning
//! where that entity is.

use std::collections::{BTreeSet, VecDeque};

use bevy::camera::primitives::Aabb;
use bevy::ecs::system::SystemState;
use bevy::prelude::*;
use bevy::reflect::FromReflect;
use bevy::remote::{BrpError, BrpResult};
use serde_json::{Value, json};
use z3d_physics::{
    Collider, CollisionEnded, CollisionStarted, Gravity, Impulse, PendingImpulses, Physics, PhysicsFilter, PhysicsSettings, RigidBody,
    Sensor,
};

use super::{address_of, find_entity};

/// How many collisions the log keeps.
const LOG_SIZE: usize = 1000;

/// The collider outlines `z3d physics outlines` draws.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct ColliderGizmos;

/// Collisions as they happened, named for z3d.
#[derive(Resource, Default)]
struct CollisionLog {
    /// Seen this frame, named at the end of it.
    pending: Vec<(bool, Entity, Entity, Entity, Entity)>,
    kept: VecDeque<Value>,
    /// How many collisions were logged in all; each one's number.
    count: u64,
    /// The last one `z3d physics events` showed.
    shown: u64,
}

pub struct PhysicsAgentPlugin;

impl Plugin for PhysicsAgentPlugin {
    fn build(&self, app: &mut App) {
        app.insert_gizmo_config(ColliderGizmos, GizmoConfig { enabled: false, depth_bias: -1.0, ..default() })
            .init_resource::<CollisionLog>()
            .add_systems(PostUpdate, (collect_collisions, name_collisions).chain())
            .add_systems(PostUpdate, (draw_outlines, draw_joints).after(TransformSystems::Propagate));
    }
}

fn collect_collisions(mut log: ResMut<CollisionLog>, mut started: MessageReader<CollisionStarted>, mut ended: MessageReader<CollisionEnded>) {
    for c in started.read() {
        log.pending.push((true, c.a, c.b, c.body_a, c.body_b));
    }
    for c in ended.read() {
        log.pending.push((false, c.a, c.b, c.body_a, c.body_b));
    }
}

/// Names the frame's collisions while their entities are still there.
fn name_collisions(world: &mut World) {
    let pending = std::mem::take(&mut world.resource_mut::<CollisionLog>().pending);
    if pending.is_empty() {
        return;
    }
    let time = world.resource::<Time<Virtual>>().elapsed_secs_f64();
    let frame = world.get_resource::<bevy::diagnostic::FrameCount>().map_or(0, |f| f.0);
    let mut named = Vec::new();
    for (started, a, b, body_a, body_b) in pending {
        let (a, b, body_a, body_b) = (address_of(world, a), address_of(world, b), address_of(world, body_a), address_of(world, body_b));
        named.push(json!({
            "kind": if started { "started" } else { "ended" },
            "a": a, "b": b, "body_a": body_a, "body_b": body_b,
            "game_time": time, "frame": frame,
        }));
    }
    let mut log = world.resource_mut::<CollisionLog>();
    for mut event in named {
        log.count += 1;
        event["n"] = json!(log.count);
        log.kept.push_back(event);
        if log.kept.len() > LOG_SIZE {
            log.kept.pop_front();
        }
    }
}

// ---------------------------------------------------------------------------------------
// Reading what's asked

/// Errors when the game runs no physics engine.
fn settings(world: &World) -> Result<PhysicsSettings, BrpError> {
    world.get_resource::<PhysicsSettings>().cloned().ok_or_else(|| {
        BrpError::internal(match z3d_physics::COMPILED {
            Some(_) => "physics is off in this game: z3d.toml has no [physics]",
            None => "this game has no physics engine: add [physics] to z3d.toml (engine = \"avian\", \"rapier\" or \"jolt\")",
        })
    })
}

/// A place: `[x, y, z]`, `[x, y]` (2D), or an entity's address (where it is, and the entity).
fn place(world: &mut World, value: &Value, what: &str) -> Result<(Vec3, Option<Entity>), BrpError> {
    if let Some(address) = value.as_str() {
        let entity = find_entity(world, address).map_err(BrpError::internal)?;
        let at = world.get::<GlobalTransform>(entity).map(GlobalTransform::translation).unwrap_or_default();
        return Ok((at, Some(entity)));
    }
    Ok((vector(value, what)?, None))
}

/// `[x, y, z]` or `[x, y]`.
fn vector(value: &Value, what: &str) -> Result<Vec3, BrpError> {
    let numbers: Option<Vec<f32>> = value.as_array().map(|items| items.iter().filter_map(|n| n.as_f64().map(|n| n as f32)).collect());
    match numbers.as_deref() {
        Some([x, y, z]) if value.as_array().is_some_and(|a| a.len() == 3) => Ok(Vec3::new(*x, *y, *z)),
        Some([x, y]) if value.as_array().is_some_and(|a| a.len() == 2) => Ok(Vec3::new(*x, *y, 0.0)),
        _ => Err(BrpError::internal(format!("give `{what}` as [x, y, z] (or [x, y] in 2D)"))),
    }
}

/// A rotation in degrees around X, Y and Z (in that order), or none.
fn rotation(value: &Value) -> Result<Quat, BrpError> {
    if value.is_null() {
        return Ok(Quat::IDENTITY);
    }
    let degrees = vector(value, "rotation")?;
    Ok(Quat::from_euler(EulerRot::XYZ, degrees.x.to_radians(), degrees.y.to_radians(), degrees.z.to_radians()))
}

/// A direction, which mustn't be zero.
fn direction(value: &Value) -> Result<Dir3, BrpError> {
    Dir3::new(vector(value, "direction")?).map_err(|_| BrpError::internal("the direction can't be zero"))
}

/// A collider's shape in BSN: `Sphere { radius: 0.5 }` or `Collider::Sphere { radius: 0.5 }`.
fn shape(world: &mut World, text: &str) -> Result<Collider, BrpError> {
    use crate::scene::build::{Assets, Builder, Files};
    let text = text.trim();
    let full = if text.starts_with("Collider::") { text.to_string() } else { format!("Collider::{text}") };
    let value = z3d_bsn::parse_component(&full).map_err(|e| BrpError::internal(format!("the shape `{text}`: {}", e.0)))?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let inline = world.resource::<crate::scene::InlineAssets>().clone();
    let files = Files { files: Vec::new() };
    let mut builder = Builder::new(&registry, Assets::Live(world), &inline, &files);
    // Errors point into the shape as written, without the `Collider::` z3d put in front.
    let shift = full.len() - text.len();
    let built = builder.build(std::any::TypeId::of::<Collider>(), &value).map_err(|mut e| {
        e.span = z3d_bsn::Span::new(e.span.start.saturating_sub(shift), e.span.end.saturating_sub(shift));
        BrpError::internal(e.display("shape", text))
    })?;
    let collider = Collider::from_reflect(built.as_ref()).ok_or_else(|| BrpError::internal(format!("`{text}` isn't a collider shape")))?;
    if collider.from_mesh() {
        return Err(BrpError::internal("a shape from a mesh can't be cast; give its size, such as Cuboid { half_size: Vec3 { x: 1.0, y: 1.0, z: 1.0 } }"));
    }
    Ok(collider)
}

/// The filter: `layers` (a bit mask), `exclude` (addresses), `sensors` (whether they count).
fn filter(world: &mut World, params: &Value) -> Result<PhysicsFilter, BrpError> {
    let mut filter = PhysicsFilter::default();
    if let Some(layers) = params["layers"].as_u64() {
        filter.layers = layers as u32;
    }
    filter.include_sensors = params["sensors"].as_bool().unwrap_or(false);
    for address in params["exclude"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        filter.exclude.push(find_entity(world, address).map_err(BrpError::internal)?);
    }
    Ok(filter)
}

/// Asks the physics engine, as the game's own systems do.
fn ask<R>(world: &mut World, question: impl FnOnce(&Physics) -> R) -> Result<R, BrpError> {
    let mut state = SystemState::<Physics>::new(world);
    let physics = state.get_mut(world).map_err(|e| BrpError::internal(format!("the physics engine isn't ready: {e}")))?;
    Ok(question(&physics))
}

fn round(v: Vec3) -> Value {
    json!([rounded(v.x), rounded(v.y), rounded(v.z)])
}

/// To 4 decimals, and never -0.
fn rounded(x: f32) -> f64 {
    (f64::from(x) * 10000.0).round() / 10000.0 + 0.0
}

/// The body an entity belongs to: itself or the nearest entity above it with a `RigidBody`.
fn body_of(world: &World, entity: Entity) -> Option<Entity> {
    let mut current = entity;
    loop {
        if world.get::<RigidBody>(current).is_some() {
            return Some(current);
        }
        current = world.get::<ChildOf>(current)?.parent();
    }
}

/// Whether `entity` is somewhere under `ancestor`.
fn is_under(world: &World, entity: Entity, ancestor: Entity) -> bool {
    let mut current = entity;
    while let Some(parent) = world.get::<ChildOf>(current).map(ChildOf::parent) {
        if parent == ancestor {
            return true;
        }
        current = parent;
    }
    false
}

// ---------------------------------------------------------------------------------------
// The methods

/// `z3d.physics` → the engine and settings, gravity, and counts.
pub fn info(In(_): In<Option<Value>>, world: &mut World) -> BrpResult {
    let Some(settings) = world.get_resource::<PhysicsSettings>().cloned() else {
        return Ok(json!({ "engine": null, "built_with": z3d_physics::COMPILED, "message": settings(world).err().map(|e| e.message) }));
    };
    let mut bodies = world.query::<&RigidBody>();
    let (mut dynamic, mut kinematic, mut fixed) = (0, 0, 0);
    for body in bodies.iter(world) {
        match body {
            RigidBody::Dynamic => dynamic += 1,
            RigidBody::Kinematic => kinematic += 1,
            RigidBody::Static => fixed += 1,
        }
    }
    let colliders = world.query_filtered::<Entity, With<Collider>>().iter(world).count();
    let sensors = world.query_filtered::<Entity, (With<Collider>, With<Sensor>)>().iter(world).count();
    let pairs = touching_pairs(world).len();
    let joints = world.query_filtered::<Entity, With<z3d_physics::Joint>>().iter(world).count();
    let characters = world.query_filtered::<Entity, With<z3d_physics::CharacterController>>().iter(world).count();
    let steps = world.get_resource::<Time<Fixed>>().map(|t| 1.0 / t.timestep().as_secs_f64());
    Ok(json!({
        "engine": settings.engine.name(),
        "dimensions": settings.dimensions,
        "gravity": round(world.resource::<Gravity>().0),
        "steps_per_second": steps.map(|s| s.round() as u64),
        "length_unit": settings.length_unit,
        // The graphics card simulating the bodies (PhysX on a PC with an NVIDIA card), or null: the CPU.
        "gpu": world.get_resource::<z3d_physics::PhysicsDevice>().and_then(|device| device.gpu.clone()),
        "bodies": { "dynamic": dynamic, "kinematic": kinematic, "static": fixed },
        "colliders": colliders,
        "sensors": sensors,
        "touching_pairs": pairs,
        "joints": joints,
        "characters": characters,
    }))
}

/// `z3d.physics_ray`: `{ "from": [x, y, z] | "<address>", "direction": [x, y, z], "max": 1000,
/// "all": false, "layers", "exclude": [addresses], "sensors": false }` → the hits, nearest
/// first. From an entity, the entity itself is left out.
pub fn ray(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let params = params.unwrap_or(Value::Null);
    let (origin, from) = place(world, &params["from"], "from")?;
    let direction = direction(&params["direction"])?;
    let max = params["max"].as_f64().unwrap_or(1000.0) as f32;
    let mut filter = filter(world, &params)?;
    filter.exclude.extend(from);
    let all = params["all"].as_bool().unwrap_or(false);
    let hits = ask(world, |physics| {
        if all { physics.cast_ray_all(origin, direction, max, &filter) } else { physics.cast_ray(origin, direction, max, &filter).into_iter().collect() }
    })?;
    let hits: Vec<Value> = hits
        .into_iter()
        .map(|hit| hit_json(world, hit.entity, hit.body, hit.distance, hit.point, hit.normal))
        .collect();
    Ok(json!({ "from": round(origin), "direction": round(*direction), "hits": hits }))
}

fn hit_json(world: &mut World, entity: Entity, body: Entity, distance: f32, point: Vec3, normal: Vec3) -> Value {
    let collider = address_of(world, entity);
    let body = address_of(world, body);
    json!({
        "collider": collider,
        "body": body,
        "distance": rounded(distance),
        "point": round(point),
        "normal": round(normal),
    })
}

/// `z3d.physics_cast`: `{ "shape": "Sphere { radius: 0.5 }", "from", "direction", "rotation":
/// [degrees], "max", ... }` → where the moving shape first touches something.
pub fn cast(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let params = params.unwrap_or(Value::Null);
    let shape = shape(world, params["shape"].as_str().ok_or_else(|| BrpError::internal("give a `shape`, such as Sphere { radius: 0.5 }"))?)?;
    let (origin, from) = place(world, &params["from"], "from")?;
    let direction = direction(&params["direction"])?;
    let rotation = rotation(&params["rotation"])?;
    let max = params["max"].as_f64().unwrap_or(1000.0) as f32;
    let mut filter = filter(world, &params)?;
    filter.exclude.extend(from);
    let hit = ask(world, |physics| physics.cast_shape(&shape, origin, rotation, direction, max, &filter))?;
    let hit = hit.map(|hit| hit_json(world, hit.entity, hit.body, hit.distance, hit.point, hit.normal));
    Ok(json!({ "shape": shape.kind(), "from": round(origin), "direction": round(*direction), "hit": hit }))
}

/// `z3d.physics_overlaps`: `{ "shape", "at": [x, y, z] | "<address>", "rotation", ... }` → the
/// colliders overlapping the shape there.
pub fn overlaps(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let params = params.unwrap_or(Value::Null);
    let shape = shape(world, params["shape"].as_str().ok_or_else(|| BrpError::internal("give a `shape`, such as Sphere { radius: 0.5 }"))?)?;
    let (at, _) = place(world, &params["at"], "at")?;
    let rotation = rotation(&params["rotation"])?;
    let filter = filter(world, &params)?;
    let found = ask(world, |physics| physics.overlaps(&shape, at, rotation, &filter))?;
    let mut colliders: Vec<String> = found.into_iter().map(|e| address_of(world, e)).collect();
    colliders.sort();
    Ok(json!({ "shape": shape.kind(), "at": round(at), "colliders": colliders }))
}

/// How far around a character's collider what's there counts as touching it.
const CHARACTER_SKIN: f32 = 0.02;

/// What each character's colliders touch: the colliders overlapping its shape grown by
/// [`CHARACTER_SKIN`]. A character controller moves without the physics engine's contacts
/// (it stops short of what it walks into), so the engine reports none for it; this is the
/// wall it's pressed against and the floor it stands on.
fn character_contacts(world: &mut World) -> Vec<(Entity, Vec<Entity>)> {
    let characters: Vec<Entity> = world.query_filtered::<Entity, With<z3d_physics::CharacterController>>().iter(world).collect();
    let mut shapes = Vec::new();
    for character in characters {
        // Its colliders: on it, or on children that aren't bodies of their own.
        let mut own = Vec::new();
        let mut stack = vec![character];
        while let Some(e) = stack.pop() {
            if world.get::<Collider>(e).is_some() {
                own.push(e);
            }
            if let Some(children) = world.get::<Children>(e) {
                stack.extend(children.iter().filter(|&child| world.get::<RigidBody>(child).is_none()));
            }
        }
        for &collider in &own {
            let (Some(shape), Some(global)) = (world.get::<Collider>(collider), world.get::<GlobalTransform>(collider)) else { continue };
            let Some(grown) = grown(shape, CHARACTER_SKIN) else { continue };
            let (_, rotation, at) = global.to_scale_rotation_translation();
            let mut exclude = own.clone();
            exclude.push(character);
            shapes.push((collider, grown, at, rotation, exclude));
        }
    }
    ask(world, |physics| {
        shapes
            .into_iter()
            .map(|(collider, shape, at, rotation, exclude)| {
                let filter = PhysicsFilter { exclude, ..default() };
                (collider, physics.overlaps(&shape, at, rotation, &filter))
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The shape grown by `skin` on every side (the simple shapes a character has).
fn grown(shape: &Collider, skin: f32) -> Option<Collider> {
    Some(match shape {
        Collider::Sphere { radius } => Collider::Sphere { radius: radius + skin },
        Collider::Capsule { radius, half_length } => Collider::Capsule { radius: radius + skin, half_length: *half_length },
        Collider::Cylinder { radius, half_height } => Collider::Cylinder { radius: radius + skin, half_height: half_height + skin },
        Collider::Cuboid { half_size } => Collider::Cuboid { half_size: half_size + Vec3::splat(skin) },
        Collider::Circle { radius } => Collider::Circle { radius: radius + skin },
        Collider::Capsule2d { radius, half_length } => Collider::Capsule2d { radius: radius + skin, half_length: *half_length },
        Collider::Rectangle { half_size } => Collider::Rectangle { half_size: half_size + Vec2::splat(skin) },
        _ => return None,
    })
}

/// Every pair of colliders touching now, each pair once, by entity (characters' contacts
/// included).
fn touching_pairs(world: &mut World) -> BTreeSet<(Entity, Entity)> {
    if world.get_resource::<PhysicsSettings>().is_none() {
        return BTreeSet::new();
    }
    let colliders: Vec<Entity> = world.query_filtered::<Entity, With<Collider>>().iter(world).collect();
    let mut pairs = ask(world, |physics| {
        let mut pairs = BTreeSet::new();
        for collider in colliders {
            for other in physics.touching(collider) {
                pairs.insert((collider.min(other), collider.max(other)));
            }
        }
        pairs
    })
    .unwrap_or_default();
    for (collider, touched) in character_contacts(world) {
        for other in touched {
            pairs.insert((collider.min(other), collider.max(other)));
        }
    }
    pairs
}

/// `z3d.physics_touching`: `{ "address" }` → what touches that collider or body now; with
/// `"with": "<address>"`, also whether that entity (or a collider under it) is one of them;
/// without an address, every touching pair.
pub fn touching(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let params = params.unwrap_or(Value::Null);
    if let Some(address) = params["address"].as_str() {
        let entity = find_entity(world, address).map_err(BrpError::internal)?;
        let mut found = ask(world, |physics| physics.touching(entity))?;
        // Characters' contacts, both ways: what a character touches, and the characters
        // touching this entity (or a collider under it).
        for (collider, touched) in character_contacts(world) {
            if collider == entity || is_under(world, collider, entity) {
                found.extend(touched);
            } else if touched.iter().any(|&t| t == entity || is_under(world, t, entity)) {
                found.push(collider);
            }
        }
        let with = match params["with"].as_str() {
            Some(other) => Some(find_entity(world, other).map_err(BrpError::internal)?),
            None => None,
        };
        let touches = with.map(|other| found.iter().any(|&collider| collider == other || is_under(world, collider, other)));
        let mut colliders: Vec<String> = found.into_iter().map(|e| address_of(world, e)).collect();
        colliders.sort();
        colliders.dedup();
        let with = with.map(|other| address_of(world, other));
        return Ok(json!({ "address": address_of(world, entity), "touching": colliders, "with": with, "touches": touches }));
    }
    let pairs = touching_pairs(world);
    let mut named: Vec<(String, String)> = pairs
        .into_iter()
        .map(|(a, b)| {
            let (a, b) = (address_of(world, a), address_of(world, b));
            if a <= b { (a, b) } else { (b, a) }
        })
        .collect();
    named.sort();
    Ok(json!({ "pairs": named.into_iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>() }))
}

/// `z3d.physics_push`: `{ "address", "impulse": [x, y, z], "angular": [x, y, z], "at": [x, y, z] }`
/// → pushes the entity's body at the next physics step (a change of momentum, in kg·m/s).
pub fn push(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let params = params.unwrap_or(Value::Null);
    let address = params["address"].as_str().ok_or_else(|| BrpError::internal("give the `address` of the body to push"))?;
    let entity = find_entity(world, address).map_err(BrpError::internal)?;
    let body = body_of(world, entity).ok_or_else(|| BrpError::internal(format!("`{address}` isn't a body or part of one (it has no RigidBody)")))?;
    match world.get::<RigidBody>(body).copied() {
        Some(RigidBody::Dynamic) => {}
        Some(kind) => {
            return Err(BrpError::internal(format!(
                "`{}` is a {kind:?} body, which pushes don't move; only Dynamic bodies are pushed",
                address_of(world, body)
            )));
        }
        None => unreachable!("body_of finds a RigidBody"),
    }
    let linear = if params["impulse"].is_null() { Vec3::ZERO } else { vector(&params["impulse"], "impulse")? };
    let angular = if params["angular"].is_null() { Vec3::ZERO } else { vector(&params["angular"], "angular")? };
    let at = if params["at"].is_null() { None } else { Some(vector(&params["at"], "at")?) };
    if linear == Vec3::ZERO && angular == Vec3::ZERO {
        return Err(BrpError::internal("give an `impulse` (or `angular` impulse) that isn't zero"));
    }
    world.resource_mut::<PendingImpulses>().0.push(Impulse { body, linear, angular, at });
    Ok(json!({ "body": address_of(world, body), "impulse": round(linear), "angular": round(angular), "at": at.map(round) }))
}

/// `z3d.physics_gravity`: `{ "gravity": [x, y, z] }` → sets gravity; `{ "reset": true }` puts
/// back z3d.toml's; without either, reads it.
pub fn gravity(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    let settings = settings(world)?;
    let params = params.unwrap_or(Value::Null);
    if params["reset"].as_bool() == Some(true) {
        world.resource_mut::<Gravity>().0 = settings.gravity();
    } else if !params["gravity"].is_null() {
        world.resource_mut::<Gravity>().0 = vector(&params["gravity"], "gravity")?;
    }
    Ok(json!({ "gravity": round(world.resource::<Gravity>().0) }))
}

/// `z3d.physics_events`: `{ "all": false }` → the collisions that started or ended since the
/// last time this was asked (or all the log keeps, the last 1000), oldest first.
pub fn events(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let all = params.as_ref().is_some_and(|p| p["all"].as_bool().unwrap_or(false));
    let mut log = world.resource_mut::<CollisionLog>();
    let since = if all { 0 } else { log.shown };
    let events: Vec<Value> = log.kept.iter().filter(|e| e["n"].as_u64().unwrap_or(0) > since).cloned().collect();
    let dropped = log.count.saturating_sub(log.kept.len() as u64).saturating_sub(since);
    log.shown = log.count;
    Ok(json!({ "events": events, "missed": dropped }))
}

/// `z3d.physics_outlines`: `{ "show": true | false }` → draws (or stops drawing) every
/// collider's outline; without `show`, says whether they're drawn.
pub fn outlines(In(params): In<Option<Value>>, world: &mut World) -> BrpResult {
    settings(world)?;
    let mut store = world.resource_mut::<GizmoConfigStore>();
    let (config, _) = store.config_mut::<ColliderGizmos>();
    if let Some(show) = params.as_ref().and_then(|p| p["show"].as_bool()) {
        config.enabled = show;
    }
    Ok(json!({ "shown": config.enabled }))
}

// ---------------------------------------------------------------------------------------
// Outlines

/// Colours: dynamic bodies green, kinematic yellow, static grey-blue, sensors magenta.
fn colour(sensor: bool, body: Option<RigidBody>) -> Color {
    if sensor {
        return Color::srgb(1.0, 0.2, 0.9);
    }
    match body {
        Some(RigidBody::Dynamic) => Color::srgb(0.2, 1.0, 0.3),
        Some(RigidBody::Kinematic) => Color::srgb(1.0, 0.85, 0.1),
        Some(RigidBody::Static) | None => Color::srgb(0.45, 0.65, 1.0),
    }
}

/// A collider to outline: its shape, where it is, whether it's a sensor, its mesh's bounds.
type Outlined<'a> = (Entity, &'a Collider, &'a GlobalTransform, Has<Sensor>, Option<&'a Aabb>);

fn draw_outlines(
    mut gizmos: Gizmos<ColliderGizmos>,
    store: Res<GizmoConfigStore>,
    colliders: Query<Outlined>,
    bodies: Query<&RigidBody>,
    parents: Query<&ChildOf>,
) {
    if !store.config::<ColliderGizmos>().0.enabled {
        return;
    }
    for (entity, collider, transform, sensor, aabb) in &colliders {
        let body = std::iter::once(entity).chain(parents.iter_ancestors(entity)).find_map(|e| bodies.get(e).ok().copied());
        let colour = colour(sensor, body);
        let mut line = |a: Vec3, b: Vec3| gizmos.line(transform.transform_point(a), transform.transform_point(b), colour);
        for (a, b) in outline(collider, aabb) {
            line(a, b);
        }
    }
}

/// Each joint: a cross at its point, with its axis (hinges, sliders) or a line to its other
/// end (distance joints), in orange.
fn draw_joints(
    mut gizmos: Gizmos<ColliderGizmos>,
    store: Res<GizmoConfigStore>,
    joints: Query<(&z3d_physics::Joint, &z3d_physics::JointFrames)>,
    poses: Query<&GlobalTransform>,
    settings: Option<Res<PhysicsSettings>>,
) {
    if !store.config::<ColliderGizmos>().0.enabled {
        return;
    }
    let colour = Color::srgb(1.0, 0.55, 0.1);
    let size = 0.15 * settings.map_or(1.0, |s| s.length_unit);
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
    for (joint, frames) in &joints {
        let (Some((p1, _)), Some((p2, r2))) = (world(frames.body1, frames.frame1), world(Some(frames.body2), frames.frame2)) else { continue };
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            gizmos.line(p2 - axis * size, p2 + axis * size, colour);
        }
        match joint.kind {
            z3d_physics::JointKind::Hinge | z3d_physics::JointKind::Slider => {
                let axis = r2 * Vec3::Y * size * 3.0;
                gizmos.line(p2 - axis, p2 + axis, colour);
            }
            z3d_physics::JointKind::Distance => gizmos.line(p1, p2, colour),
            _ => {}
        }
    }
}

/// Points around a circle of `radius` at `centre`, in the plane of `u` and `v`.
fn ring(centre: Vec3, u: Vec3, v: Vec3, radius: f32, from: f32, to: f32, segments: usize) -> Vec<Vec3> {
    (0..=segments)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / segments as f32;
            centre + (u * angle.cos() + v * angle.sin()) * radius
        })
        .collect()
}

fn strip(points: &[Vec3]) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
    points.windows(2).map(|w| (w[0], w[1]))
}

fn boxed(centre: Vec3, half: Vec3) -> Vec<(Vec3, Vec3)> {
    let corner = |x: f32, y: f32, z: f32| centre + half * Vec3::new(x, y, z);
    let mut edges = Vec::new();
    for (a, b) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)].iter().zip([(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]) {
        // Bottom, top, and the upright edges.
        edges.push((corner(a.0, -1.0, a.1), corner(b.0, -1.0, b.1)));
        edges.push((corner(a.0, 1.0, a.1), corner(b.0, 1.0, b.1)));
        edges.push((corner(a.0, -1.0, a.1), corner(a.0, 1.0, a.1)));
    }
    edges
}

/// A collider's outline as lines in its entity's own space.
fn outline(collider: &Collider, aabb: Option<&Aabb>) -> Vec<(Vec3, Vec3)> {
    use std::f32::consts::{PI, TAU};
    const N: usize = 32;
    let mut lines = Vec::new();
    let circle = |lines: &mut Vec<(Vec3, Vec3)>, centre: Vec3, u: Vec3, v: Vec3, radius: f32| {
        lines.extend(strip(&ring(centre, u, v, radius, 0.0, TAU, N)));
    };
    match collider {
        Collider::Sphere { radius } => {
            circle(&mut lines, Vec3::ZERO, Vec3::X, Vec3::Y, *radius);
            circle(&mut lines, Vec3::ZERO, Vec3::Y, Vec3::Z, *radius);
            circle(&mut lines, Vec3::ZERO, Vec3::X, Vec3::Z, *radius);
        }
        Collider::Cuboid { half_size } => lines = boxed(Vec3::ZERO, *half_size),
        Collider::Capsule { radius, half_length } => {
            let (top, bottom) = (Vec3::Y * *half_length, -Vec3::Y * *half_length);
            circle(&mut lines, top, Vec3::X, Vec3::Z, *radius);
            circle(&mut lines, bottom, Vec3::X, Vec3::Z, *radius);
            for side in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                lines.push((top + side * *radius, bottom + side * *radius));
            }
            for u in [Vec3::X, Vec3::Z] {
                lines.extend(strip(&ring(top, u, Vec3::Y, *radius, 0.0, PI, N / 2)));
                lines.extend(strip(&ring(bottom, u, -Vec3::Y, *radius, 0.0, PI, N / 2)));
            }
        }
        Collider::Cylinder { radius, half_height } => {
            let (top, bottom) = (Vec3::Y * *half_height, -Vec3::Y * *half_height);
            circle(&mut lines, top, Vec3::X, Vec3::Z, *radius);
            circle(&mut lines, bottom, Vec3::X, Vec3::Z, *radius);
            for side in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                lines.push((top + side * *radius, bottom + side * *radius));
            }
        }
        Collider::Cone { radius, height } => {
            let (tip, base) = (Vec3::Y * *height / 2.0, -Vec3::Y * *height / 2.0);
            circle(&mut lines, base, Vec3::X, Vec3::Z, *radius);
            for side in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                lines.push((base + side * *radius, tip));
            }
        }
        Collider::ConvexHull { points } => {
            // The box around the points: working out the hull's own faces isn't worth it here.
            if let Some(first) = points.first() {
                let (min, max) = points.iter().fold((*first, *first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
                lines = boxed((min + max) / 2.0, (max - min) / 2.0);
            }
        }
        Collider::TriMesh { vertices, indices } => {
            for triangle in indices.iter().take(20_000) {
                let [a, b, c] = triangle.map(|i| vertices.get(i as usize).copied().unwrap_or_default());
                lines.extend([(a, b), (b, c), (c, a)]);
            }
        }
        Collider::Heightfield { columns, rows, holes, .. } => {
            // Lines over the ground along rows and columns of samples: all of them on a small
            // heightfield, every few on a big one (about 60,000 lines in all, as many as a big
            // TriMesh draws). Lines touching a hole are left out, so holes show as gaps.
            let (columns, rows) = (*columns, *rows);
            let every = (2 * u64::from(columns) * u64::from(rows)).div_ceil(60_000).max(1) as usize;
            let picked = |count: u32| -> Vec<u32> {
                let mut picked: Vec<u32> = (0..count).step_by(every).collect();
                if count > 0 && picked.last() != Some(&(count - 1)) {
                    picked.push(count - 1);
                }
                picked
            };
            let solid = |c: u32, r: u32| holes.get(r as usize * columns as usize + c as usize) != Some(&true);
            let mut segment = |a: (u32, u32), b: (u32, u32)| {
                if let (Some(p), Some(q)) = (collider.heightfield_point(a.0, a.1), collider.heightfield_point(b.0, b.1))
                    && solid(a.0, a.1)
                    && solid(b.0, b.1)
                {
                    lines.push((p, q));
                }
            };
            for row in picked(rows) {
                for column in 1..columns {
                    segment((column - 1, row), (column, row));
                }
            }
            for column in picked(columns) {
                for row in 1..rows {
                    segment((column, row - 1), (column, row));
                }
            }
        }
        // The mesh's bounds; the shape itself is made inside the physics engine.
        Collider::ConvexHullFromMesh | Collider::TriMeshFromMesh => {
            if let Some(aabb) = aabb {
                lines = boxed(Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
            }
        }
        Collider::Circle { radius } => circle(&mut lines, Vec3::ZERO, Vec3::X, Vec3::Y, *radius),
        Collider::Rectangle { half_size } => {
            let (x, y) = (half_size.x, half_size.y);
            let corners = [Vec3::new(-x, -y, 0.0), Vec3::new(x, -y, 0.0), Vec3::new(x, y, 0.0), Vec3::new(-x, y, 0.0), Vec3::new(-x, -y, 0.0)];
            lines.extend(strip(&corners));
        }
        Collider::Capsule2d { radius, half_length } => {
            let (top, bottom) = (Vec3::Y * *half_length, -Vec3::Y * *half_length);
            lines.extend(strip(&ring(top, Vec3::X, Vec3::Y, *radius, 0.0, PI, N / 2)));
            lines.extend(strip(&ring(bottom, Vec3::X, -Vec3::Y, *radius, 0.0, PI, N / 2)));
            lines.push((top + Vec3::X * *radius, bottom + Vec3::X * *radius));
            lines.push((top - Vec3::X * *radius, bottom - Vec3::X * *radius));
        }
        Collider::ConvexPolygon { points } => {
            // Around the points in order of angle, which is the outline of a convex shape.
            if !points.is_empty() {
                let centre = points.iter().copied().sum::<Vec2>() / points.len() as f32;
                let mut sorted = points.clone();
                sorted.sort_by(|a, b| (*a - centre).to_angle().total_cmp(&(*b - centre).to_angle()));
                let mut loop_points: Vec<Vec3> = sorted.iter().map(|p| p.extend(0.0)).collect();
                loop_points.push(sorted[0].extend(0.0));
                lines.extend(strip(&loop_points));
            }
        }
        Collider::Polyline { points } => {
            let points: Vec<Vec3> = points.iter().map(|p| p.extend(0.0)).collect();
            lines.extend(strip(&points));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_have_the_shapes_sizes() {
        let reach = |collider: Collider| outline(&collider, None).iter().flat_map(|(a, b)| [*a, *b]).map(Vec3::abs).fold(Vec3::ZERO, Vec3::max);
        assert!((reach(Collider::Sphere { radius: 2.0 }) - Vec3::splat(2.0)).length() < 1e-4);
        assert_eq!(reach(Collider::Cuboid { half_size: Vec3::new(1.0, 2.0, 3.0) }), Vec3::new(1.0, 2.0, 3.0));
        assert!((reach(Collider::Capsule { radius: 0.5, half_length: 1.0 }) - Vec3::new(0.5, 1.5, 0.5)).length() < 1e-4);
        assert_eq!(reach(Collider::Rectangle { half_size: Vec2::new(4.0, 1.0) }), Vec3::new(4.0, 1.0, 0.0));
        assert_eq!(outline(&Collider::Cuboid { half_size: Vec3::ONE }, None).len(), 12);
        // A heightfield: 3 by 2 samples, 2 apart, centred, heights doubled; a hole drops the
        // lines to its sample.
        let ground = |holes: Vec<bool>| Collider::Heightfield { heights: vec![0.0, 1.0, 0.0, 0.0, 0.5, 0.0], columns: 3, rows: 2, scale: Vec3::new(2.0, 2.0, 2.0), holes };
        assert_eq!(reach(ground(Vec::new())), Vec3::new(2.0, 2.0, 1.0));
        assert_eq!(outline(&ground(Vec::new()), None).len(), 7);
        assert_eq!(outline(&ground(vec![false, true, false, false, false, false]), None).len(), 4);
        // A big one is drawn with fewer lines than it has squares.
        let big = Collider::Heightfield { heights: vec![0.0; 1025 * 1025], columns: 1025, rows: 1025, scale: Vec3::ONE, holes: Vec::new() };
        let lines = outline(&big, None).len();
        assert!((30_000..=70_000).contains(&lines), "{lines} lines");
    }
}
