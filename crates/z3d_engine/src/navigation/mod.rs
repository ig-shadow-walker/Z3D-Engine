//! Navigation: navmeshes baked from the scene, agents that find their way and steer around each
//! other, and questions about paths from game code. Built on Recast and Detour.
//!
//! - The mesh is baked from static colliders (no `RigidBody`, or `RigidBody::Static`), from
//!   meshes marked [`NavSurface`] and from [`NavGeometry`] (a terrain's ground), for each kind of agent `[navigation]` lists (see [`config`]).
//!   It's built in tiles on worker threads; tiles rebuild when what's in them changes.
//! - [`NavObstacle`]: a moving thing (a crate, a door) cuts a hole where it is now.
//! - [`NavArea`]: the mesh inside this entity's collider is an area that costs more to cross
//!   (or that some kinds of agent never enter).
//! - [`NavLink`]: a jump, a ladder or a drop between this entity and another place.
//! - [`NavAgent`]: goes to its `target` (a point, or an entity by name), steering around other
//!   agents. It moves its entity, or gives its velocity to a character controller (`mode`).
//!   [`NavAgentStatus`] says how it's doing; [`NavArrived`] fires when it gets there.
//! - [`Navigation`]: paths, nearest points, reachability, line of sight and random points.
//! - 2D games (`dimensions = 2`) walk the XY plane, their colliders standing as walls.

pub mod config;
pub mod detour;
mod draw;
pub mod geometry;
pub mod world;

use std::collections::HashMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::transform::TransformSystems;

pub use config::NavConfig;
pub use world::NavWorld;

/// Left out of the navmesh (props, debris).
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct NavIgnore;

/// Walked on though it isn't a static collider: its collider, or its `Mesh3d`.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct NavSurface;

/// Cuts a hole in the navmesh where its collider is, following it as it moves.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct NavObstacle;

/// Walked on: triangles already in the world, such as a terrain's ground (z3d gives terrains
/// these, made from their data). Change `version` whenever the triangles change: the tiles over
/// them rebuild.
#[derive(Component, Debug, Clone, Default)]
pub struct NavGeometry {
    pub triangles: std::sync::Arc<geometry::Triangles>,
    pub version: u64,
}

/// The navmesh inside this entity's collider is an area of `[navigation.areas]`.
#[derive(Component, Reflect, Default, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct NavArea {
    pub area: String,
}

/// A link from this entity to another place the mesh doesn't join: a jump, a ladder, a drop.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct NavLink {
    /// The other end: an entity's name (or scene address). Empty: `point`.
    pub to: String,
    pub point: Vec3,
    /// Both ways (a ladder), or only from here (a drop).
    pub both_ways: bool,
    /// Its area (for its cost), from `[navigation.areas]`; empty: plain ground.
    pub area: String,
    /// How near its ends an agent takes it (0: the agents' radius).
    pub radius: f32,
}

impl Default for NavLink {
    fn default() -> Self {
        NavLink { to: String::new(), point: Vec3::ZERO, both_ways: true, area: String::new(), radius: 0.0 }
    }
}

/// Where an agent goes.
#[derive(Reflect, Debug, Clone, PartialEq, Default)]
pub enum NavTarget {
    #[default]
    None,
    Point(Vec3),
    /// An entity's name (or scene address): followed as it moves.
    Entity(String),
}

/// How an agent's steering moves it.
#[derive(Reflect, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavMove {
    /// Sets its Transform.
    #[default]
    Transform,
    /// Sets its `LinearVelocity` (a character controller or body moves it).
    Velocity,
    /// Only reports in `NavAgentStatus` (the game moves it).
    Report,
}

/// Finds its way to `target` on the navmesh.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
#[require(NavAgentStatus)]
pub struct NavAgent {
    /// Its kind, from `[navigation.agents]` (empty: the first).
    pub kind: String,
    pub target: NavTarget,
    pub speed: f32,
    pub acceleration: f32,
    /// How near the target counts as there.
    pub stop_distance: f32,
    /// Steers around other agents.
    pub avoid: bool,
    pub mode: NavMove,
    /// From the mesh up to the entity's origin (a capsule's: half its height).
    pub offset: f32,
    /// Turns to face where it's going (3D).
    pub turn: bool,
}

impl Default for NavAgent {
    fn default() -> Self {
        NavAgent { kind: String::new(), target: NavTarget::None, speed: 3.5, acceleration: 10.0, stop_distance: 0.2, avoid: true, mode: NavMove::Transform, offset: 0.0, turn: true }
    }
}

impl NavAgent {
    pub fn go_to(&mut self, point: Vec3) {
        self.target = NavTarget::Point(point);
    }
    pub fn follow(&mut self, name: impl Into<String>) {
        self.target = NavTarget::Entity(name.into());
    }
    pub fn stop(&mut self) {
        self.target = NavTarget::None;
    }
}

#[derive(Reflect, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavState {
    /// Waiting for the navmesh.
    #[default]
    Waiting,
    /// Nowhere to go.
    Idle,
    Moving,
    Arrived,
    /// It can't get there (or only part of the way, and has gone as far as it can).
    Unreachable,
    /// It's trying to move but has got nowhere for a second: something the navmesh doesn't
    /// know about is in the way (a body it can't step onto, a dynamic object).
    Stuck,
}

/// How an agent is doing (z3d sets this).
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct NavAgentStatus {
    pub state: NavState,
    pub velocity: Vec3,
    /// Where it's going (on the mesh).
    pub target: Option<Vec3>,
    /// Straight-line distance left.
    pub distance: f32,
    /// The next corners of its path.
    pub path: Vec<Vec3>,
    /// Its path doesn't reach the target.
    pub partial: bool,
}

/// An agent got to its target.
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq)]
pub struct NavArrived {
    pub entity: Entity,
}

/// Draws the navmesh, agents' paths and links over the game (for pictures; `z3d nav draw`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct NavDebug {
    pub show: bool,
}

/// An agent in its kind's crowd.
#[derive(Component)]
pub(crate) struct AgentRun {
    kind: usize,
    index: i32,
    epoch: u64,
    params: NavAgent,
    asked: Option<Vec3>,
    arrived: bool,
    /// Where it was when it last got somewhere, and for how long it hasn't since.
    progress: (Vec3, f32),
    /// Where navigation last put it (`NavMove::Transform`): a Transform somewhere else was
    /// moved by the game, and the agent goes there.
    written: Option<Vec3>,
}

pub struct NavigationPlugin {
    pub config: NavConfig,
}

impl Plugin for NavigationPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<(NavIgnore, NavSurface, NavObstacle, NavArea, NavLink, NavAgent, NavAgentStatus)>()
            .insert_resource(NavWorld::new(self.config.clone()))
            .init_resource::<NavDebug>()
            .add_systems(PostUpdate, (world::gather, world::build).chain().after(TransformSystems::Propagate))
            .add_systems(FixedUpdate, steer)
            .add_observer(on_agent_removed);
        // Drawing needs gizmos (games have them; tests may not).
        if app.is_plugin_added::<bevy::gizmos::GizmoPlugin>() {
            app.add_systems(Update, draw::draw);
        }
    }
}

fn on_agent_removed(event: On<Remove<NavAgent>>, mut commands: Commands, runs: Query<&AgentRun>, mut world: ResMut<NavWorld>) {
    if let Ok(run) = runs.get(event.entity) {
        if run.epoch == world.epoch
            && let Some(crowd) = world.kinds.get_mut(run.kind).and_then(|k| k.crowd.as_mut())
        {
            crowd.remove(run.index);
        }
        // (The entity may be on its way out: then there's nothing to remove.)
        commands.entity(event.entity).try_remove::<AgentRun>();
    }
}

fn params(agent: &NavAgent, config: &NavConfig, kind: usize) -> detour::AgentParams {
    let k = &config.kinds[kind];
    detour::AgentParams { radius: k.radius, height: k.height, max_speed: agent.speed, max_accel: agent.acceleration, separation: 1.0, avoid: agent.avoid as u8 }
}

/// Moves agents: their targets in, the crowds step, their movement out. On the fixed step, so
/// it's the same every run.
#[allow(clippy::type_complexity)]
fn steer(
    mut commands: Commands,
    time: Res<Time>,
    mut world: ResMut<NavWorld>,
    mut agents: Query<(Entity, &NavAgent, &mut NavAgentStatus, Option<&mut AgentRun>, &mut Transform, Option<&mut z3d_physics::LinearVelocity>)>,
    globals: Query<&GlobalTransform>,
    names: Query<(Entity, &Name)>,
) {
    let world = &mut *world;
    let dt = time.delta_secs();
    let two_d = world.config.two_d;
    // Agents join their kind's crowd once there's a mesh to stand on.
    for (entity, agent, mut status, run, transform, _) in &mut agents {
        let Some(kind) = world.config.kind(&agent.kind) else {
            status.state = NavState::Waiting;
            continue;
        };
        if run.as_ref().is_some_and(|r| r.epoch == world.epoch) {
            continue;
        }
        let at = world.config.to_recast(transform.translation - if two_d { Vec3::ZERO } else { Vec3::Y * agent.offset });
        let extents = world.extents(kind) * 2.0;
        let state = &mut world.kinds[kind];
        let (Some(mesh), Some(crowd)) = (state.mesh.as_ref(), state.crowd.as_mut()) else { continue };
        let Some(on_mesh) = mesh.nearest(&state.filter, at, extents) else {
            status.state = NavState::Waiting;
            continue;
        };
        let Some(index) = crowd.add(on_mesh, &params(agent, &world.config, kind)) else { continue };
        commands.entity(entity).insert(AgentRun { kind, index, epoch: world.epoch, params: agent.clone(), asked: None, arrived: false, progress: (on_mesh, 0.0), written: None });
        status.state = NavState::Idle;
    }

    // Targets and settings in.
    for (_, agent, mut status, run, transform, _) in &mut agents {
        let Some(mut run) = run else { continue };
        if run.epoch != world.epoch {
            continue;
        }
        let kind = run.kind;
        let target = match &agent.target {
            NavTarget::None => None,
            NavTarget::Point(p) => Some(*p),
            NavTarget::Entity(name) => {
                let short = name.rsplit(['/', '#']).next().unwrap_or(name);
                names.iter().find(|(_, n)| n.as_str() == short).and_then(|(e, _)| globals.get(e).ok()).map(|g| g.translation())
            }
        };
        let radius = world.config.kinds[kind].radius;
        let extents = world.extents(kind);
        let filter = world.kinds[kind].filter;
        let mesh_target = target.and_then(|t| world.kinds[kind].mesh.as_ref().and_then(|m| m.nearest(&filter, world.config.to_recast(t), extents * 4.0)));
        let Some(crowd) = world.kinds[kind].crowd.as_mut() else { continue };
        if run.params != *agent {
            crowd.set_params(run.index, &params(agent, &world.config, kind));
            run.params = agent.clone();
        }
        let moved_by_game = agent.mode == NavMove::Transform && run.written.is_some_and(|w| w.distance(transform.translation) > 1e-3);
        if agent.mode == NavMove::Velocity || moved_by_game {
            let at = world.config.to_recast(transform.translation - if two_d { Vec3::ZERO } else { Vec3::Y * agent.offset });
            if moved_by_game {
                crowd.teleport(run.index, at);
                run.progress = (at, 0.0);
                run.written = None;
            } else {
                crowd.place(run.index, at);
            }
        }
        match (target, mesh_target) {
            (None, _) => {
                if run.asked.is_some() {
                    crowd.stop(run.index);
                    run.asked = None;
                }
                status.state = NavState::Idle;
                status.target = None;
            }
            (Some(_), None) => {
                if run.asked.is_some() {
                    crowd.stop(run.index);
                    run.asked = None;
                }
                status.state = NavState::Unreachable;
                status.target = None;
            }
            (Some(_), Some(goal)) => {
                let far = run.asked.is_none_or(|a| a.distance(goal) > radius * 0.5);
                if far {
                    run.arrived = false;
                    if crowd.target(run.index, goal) {
                        run.asked = Some(goal);
                        status.state = NavState::Moving;
                    } else {
                        status.state = NavState::Unreachable;
                    }
                }
                status.target = Some(world.config.from_recast(goal, transform.translation.z));
            }
        }
    }

    // The crowds step.
    for state in &mut world.kinds {
        if let Some(crowd) = state.crowd.as_mut()
            && dt > 0.0
        {
            crowd.update(dt);
        }
    }

    // Movement out.
    for (entity, agent, mut status, run, mut transform, velocity) in &mut agents {
        let Some(mut run) = run else { continue };
        if run.epoch != world.epoch {
            continue;
        }
        let Some(crowd) = world.kinds[run.kind].crowd.as_mut() else { continue };
        let Some(info) = crowd.info(run.index) else { continue };
        let pos = Vec3::from(info.pos);
        let vel = Vec3::from(info.vel);
        let z = transform.translation.z;
        status.velocity = world.config.from_recast(vel, 0.0);
        status.path = (0..info.corners.min(4) as usize).map(|i| world.config.from_recast(Vec3::new(info.corner[i * 3], info.corner[i * 3 + 1], info.corner[i * 3 + 2]), z)).collect();
        status.partial = info.partial == 1;
        if let Some(goal) = run.asked {
            let flat = Vec2::new(pos.x - goal.x, pos.z - goal.z).length();
            status.distance = flat;
            // There, or as near as it gets with others about: stopped within its own size.
            let radius = world.config.kinds[run.kind].radius;
            let there = flat <= agent.stop_distance.max(0.01) || (flat <= agent.stop_distance + radius && vel.length() < 0.05);
            if there && !run.arrived {
                crowd.stop(run.index);
                run.arrived = true;
                status.state = NavState::Arrived;
                commands.trigger(NavArrived { entity });
            } else if info.target_state == detour::TARGET_FAILED {
                status.state = NavState::Unreachable;
            } else if status.partial && info.corners <= 1 && vel.length() < 0.05 && !run.arrived {
                status.state = NavState::Unreachable;
            } else if run.arrived {
                status.state = NavState::Arrived;
            } else {
                // Getting nowhere while trying to move.
                if pos.distance(run.progress.0) > radius * 0.25 || vel.length() < 0.1 {
                    run.progress = (pos, 0.0);
                    if status.state == NavState::Stuck {
                        status.state = NavState::Moving;
                    }
                } else {
                    run.progress.1 += dt;
                    if run.progress.1 > 1.0 {
                        status.state = NavState::Stuck;
                    }
                }
            }
        } else {
            status.distance = 0.0;
        }
        match agent.mode {
            NavMove::Transform => {
                let p = world.config.from_recast(pos, z);
                transform.translation = if two_d { p } else { p + Vec3::Y * agent.offset };
                run.written = Some(transform.translation);
                if agent.turn && !two_d && vel.xz().length() > 0.05 {
                    let facing = Quat::from_rotation_y(f32::atan2(-vel.x, -vel.z));
                    transform.rotation = transform.rotation.slerp(facing, (dt * 10.0).min(1.0));
                }
            }
            NavMove::Velocity => {
                if let Some(mut v) = velocity {
                    let wanted = world.config.from_recast(vel, 0.0);
                    if two_d {
                        v.0 = Vec3::new(wanted.x, wanted.y, v.0.z);
                    } else {
                        v.0 = Vec3::new(wanted.x, v.0.y, wanted.z);
                    }
                }
            }
            NavMove::Report => {}
        }
    }
}

/// A path on the navmesh.
#[derive(Debug, Clone, PartialEq)]
pub struct NavPath {
    pub points: Vec<Vec3>,
    /// It reaches the end (else it goes as near as it can).
    pub complete: bool,
}

impl NavPath {
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|w| w[0].distance(w[1])).sum()
    }
}

/// Questions about the navmesh, from game code. `kind` is an agent kind's name ("" for the
/// first).
#[derive(SystemParam)]
pub struct Navigation<'w> {
    world: Res<'w, NavWorld>,
}

impl Navigation<'_> {
    fn kind(&self, kind: &str) -> Option<(usize, &detour::NavMesh)> {
        let k = self.world.config.kind(kind)?;
        Some((k, self.world.kinds[k].mesh.as_ref()?))
    }

    /// Whether the mesh is built (every tile done).
    pub fn ready(&self) -> bool {
        self.world.built
    }

    pub fn path(&self, from: Vec3, to: Vec3, kind: &str) -> Option<NavPath> {
        let (k, mesh) = self.kind(kind)?;
        let c = &self.world.config;
        let (points, complete) = mesh.path(&self.world.kinds[k].filter, c.to_recast(from), c.to_recast(to), self.world.extents(k))?;
        Some(NavPath { points: points.into_iter().map(|p| c.from_recast(p, from.z)).collect(), complete })
    }

    pub fn reachable(&self, from: Vec3, to: Vec3, kind: &str) -> bool {
        self.path(from, to, kind).is_some_and(|p| p.complete)
    }

    /// The nearest point on the mesh (within reach of the agent kind's size).
    pub fn nearest(&self, point: Vec3, kind: &str) -> Option<Vec3> {
        let (k, mesh) = self.kind(kind)?;
        let c = &self.world.config;
        mesh.nearest(&self.world.kinds[k].filter, c.to_recast(point), self.world.extents(k) * 2.0).map(|p| c.from_recast(p, point.z))
    }

    /// Whether an agent could walk straight from `from` to `to`; else where it would be stopped.
    pub fn line_of_sight(&self, from: Vec3, to: Vec3, kind: &str) -> Result<(), Vec3> {
        let Some((k, mesh)) = self.kind(kind) else { return Err(from) };
        let c = &self.world.config;
        let t = mesh.raycast(&self.world.kinds[k].filter, c.to_recast(from), c.to_recast(to), self.world.extents(k)).unwrap_or(0.0);
        if t >= 1.0 { Ok(()) } else { Err(from + (to - from) * t) }
    }

    /// A random point on the mesh within `radius` of `near` (the same for the same seed).
    pub fn random_point(&self, near: Vec3, radius: f32, seed: u32, kind: &str) -> Option<Vec3> {
        let (k, mesh) = self.kind(kind)?;
        let c = &self.world.config;
        mesh.random_around(&self.world.kinds[k].filter, c.to_recast(near), radius, self.world.extents(k), seed).map(|p| c.from_recast(p, near.z))
    }
}

/// The meshes' sizes, for `z3d nav`.
pub fn stats(world: &NavWorld) -> Vec<(String, i32, i32)> {
    world.config.kinds.iter().zip(&world.kinds).map(|(k, s)| {
        let (tiles, polys) = s.mesh.as_ref().map_or((0, 0), |m| m.stats());
        (k.name.clone(), tiles, polys)
    }).collect()
}

/// Agent counts per kind (unused kinds included), for reports.
pub fn agent_counts(world: &World) -> HashMap<usize, usize> {
    let mut counts = HashMap::new();
    if let Some(mut runs) = world.try_query::<&AgentRun>() {
        for run in runs.iter(world) {
            *counts.entry(run.kind).or_default() += 1;
        }
    }
    counts
}
