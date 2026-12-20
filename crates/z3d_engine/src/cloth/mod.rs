//! Cloth: capes, cloaks, skirts, flags and curtains that hang, swing and blow about.
//!
//! Put [`Cloth`] on a model (or on a mesh) and name a cloth file (`.cloth.toml` in assets/,
//! see [`def`]). The cloth's mesh becomes particles joined by its triangles. The vertices the
//! file's `[pin]` holds stay where the animation (or the entity) puts them; the rest are
//! simulated: they fall, swing with their wearer, feel the [`Wind`], and collide with the
//! game's physics bodies and with shapes fitted to the wearer's body.
//!
//! ```text
//! // In a scene: a hero whose model has a mesh named "Cape".
//! #Hero
//! Animator { file: "animations/hero.anim.toml" }
//! Cloth { file: "cloth/cape.cloth.toml", mesh: "Cape" }
//! ```
//!
//! What simulates it is the file's `solver` (see [`def::Solver`]), one of three:
//! - "jolt": the physics engine's own cloth, one of its soft bodies. It meets the game's
//!   physics bodies. Only games on Jolt have it;
//! - "z3d": the engine's own solver ([`solver`], Jolt's cloth ported to Rust), on the CPU.
//!   It meets only the cloth's own shapes. It runs in every game, with or without physics;
//! - "gpu": the same solver as a compute shader ([`gpu`]), for big cloths.
//!
//! How it runs, at the physics step:
//! - before each step the cloth learns where its joints and its body shapes are now, air
//!   pushes it ([`wind::push`]) and its own friction slows what barely moves ([`wind::settle`]);
//! - after each step its particles are read back, with what [`ClothStatus`] reports (from
//!   the graphics card they come a frame or two later);
//! - every frame its meshes get the particles' places, with new normals and tangents. Near
//!   held vertices the frame's own animation pose shows, so a cape's collar never lags behind
//!   the shoulders between physics steps.
//!
//! A cloth mesh that is skinned to a skeleton follows its bones; one that isn't follows its
//! own entity (a flag on a pole).

pub mod colliders;
pub mod def;
pub mod draw;
pub mod gpu;
pub mod model;
pub mod solver;
pub mod wrap;
pub mod wind;

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::DynamicSkinnedMeshBounds;
use bevy::ecs::system::SystemState;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;

use colliders::Shape;
pub use def::{ClothDef, ClothFile, Solver};
use def::ClothFileLoader;
use model::{ClothModel, PartInput};
pub use wind::Wind;

/// Makes a mesh cloth.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
#[require(ClothStatus)]
pub struct Cloth {
    /// The cloth file (`.cloth.toml` in assets/): `cloth/cape.cloth.toml`.
    pub file: String,
    /// Which mesh is the cloth: the name of a mesh (or a node) of the model on this entity
    /// or on its parent. Empty: this entity's own mesh, or its model's only mesh.
    pub mesh: String,
    /// A coarser mesh of the same model to simulate in `mesh`'s place: `mesh` is then drawn
    /// riding it, and this one isn't drawn. A detailed mesh costs what its simulated one
    /// does (plus placing its vertices each frame), and the file's `[pin]` goes by this
    /// one's bones, sides and colours. Empty: `mesh` itself is simulated.
    pub sim: String,
    /// `false` holds the whole cloth on its animation (for a cutscene, or while it's packed
    /// away); `true` lets it go again.
    pub enabled: bool,
}

impl Default for Cloth {
    fn default() -> Self {
        Cloth { file: String::new(), mesh: String::new(), sim: String::new(), enabled: true }
    }
}

impl Cloth {
    pub fn new(file: impl Into<String>) -> Self {
        Cloth { file: file.into(), ..default() }
    }

    /// The mesh (or node) of the model that is the cloth.
    pub fn mesh(mut self, mesh: impl Into<String>) -> Self {
        self.mesh = mesh.into();
        self
    }

    /// A coarser mesh (or node) of the model to simulate in the cloth's place.
    pub fn sim(mut self, sim: impl Into<String>) -> Self {
        self.sim = sim.into();
        self
    }
}

/// What a cloth is doing (it sets this; changing it does nothing).
#[derive(Component, Reflect, Debug, Clone, PartialEq, Default)]
#[reflect(Component, Default)]
pub struct ClothStatus {
    pub ready: bool,
    pub error: Option<String>,
    /// What simulates it: "jolt" (the physics engine's own cloth), "z3d" (the engine's own
    /// solver, on the CPU) or "gpu" (the engine's own solver, on the graphics card).
    pub solver: String,
    /// Simulated vertices (the mesh's, welded where several share a place).
    pub vertices: u32,
    /// Vertices of the mesh that is drawn riding the simulated one (0: the simulated mesh
    /// is the one drawn).
    pub shown_vertices: u32,
    pub triangles: u32,
    /// Vertices held where the animation puts them.
    pub pinned: u32,
    /// Pieces of the mesh nothing held, held whole (`[pin] loose`).
    pub loose: u32,
    /// Shapes it collides with beside the game's physics bodies.
    pub colliders: u32,
    /// It meets the game's physics bodies (only the physics engine's own cloth does).
    pub world: bool,
    /// Metres its vertices keep from each other (0: it passes through itself).
    pub self_distance: f32,
    /// How much longer than at rest its most stretched edge is (0.05 = 5%).
    pub stretch: f32,
    /// The same, averaged over its edges.
    pub mean_stretch: f32,
    /// How fast its free vertices move against its wearer on average, in metres a second,
    /// measured over the last quarter of a second.
    pub speed: f32,
    /// It has hung still for half a second.
    pub settled: bool,
    /// It is further from every camera than its file's `sleep_distance`: it follows its
    /// animation and isn't simulated.
    pub asleep: bool,
    /// Vertices inside one of its body shapes now (deeper than its thickness).
    pub inside_body: u32,
    /// Physics steps it has run.
    pub steps: u32,
}

/// Puts a cloth back on its animation, at rest (after its wearer was moved somewhere else
/// by hand; jumps by teleport are caught by themselves).
#[derive(EntityEvent, Debug, Clone)]
pub struct ResetCloth {
    pub entity: Entity,
}

/// A cloth's working state.
#[derive(Component, Default)]
pub struct ClothRun {
    /// The file and meshes it was started for.
    key: (String, String, String),
    file: Option<Handle<ClothFile>>,
    failed: bool,
    pub(crate) live: Option<Box<Live>>,
}

/// One of a cloth's meshes while it's simulated.
pub(crate) struct LivePart {
    pub entity: Entity,
    /// The model's own mesh, put back when the cloth goes.
    original: Handle<Mesh>,
    /// The copy the simulation writes.
    mesh: Handle<Mesh>,
    skin: Option<SkinnedMesh>,
    dynamic_bounds: bool,
    aabb: Option<Aabb>,
    /// Texture coordinates and each tangent's side, when the mesh has tangents.
    tangents: Option<(Vec<[f32; 2]>, Vec<f32>)>,
    /// How it rides the simulated mesh, when it isn't that mesh itself.
    wrap: Option<wrap::Wrap>,
}

/// A shape a cloth collides with, on a bone.
pub(crate) struct LiveCollider {
    /// The entity it follows.
    pub joint: Entity,
    /// The joint's name, for `z3d cloth colliders`.
    #[cfg_attr(not(feature = "agent"), allow(dead_code))]
    pub bone: Option<String>,
    pub shape: Shape,
    /// Its place on the joint, in metres.
    pub offset: Vec3,
    pub rotation: Quat,
    /// Fitted to the body (not listed in the file).
    pub fitted: bool,
    /// Where it was put for the last step.
    pub at: (Vec3, Quat),
    /// Its body in the physics world, when Jolt simulates the cloth.
    #[cfg(feature = "jolt")]
    handle: Option<z3d_physics::cloth::ClothCollider>,
}

/// What simulates a cloth.
enum Backend {
    /// The physics engine's own cloth: a body in its world.
    #[cfg(feature = "jolt")]
    Jolt(z3d_physics::cloth::ClothBody),
    /// z3d's solver, on the CPU.
    Own(Box<Own>),
    /// z3d's solver, on the graphics card.
    Gpu(Box<OnGpu>),
}

/// A cloth on z3d's own solver.
struct Own {
    driver: solver::Driver,
    solver: solver::Solver,
}

/// A cloth on the graphics card.
struct OnGpu {
    driver: solver::Driver,
    constraints: solver::Constraints,
    cloth: gpu::GpuCloth,
    /// What each step still on its way back was run with.
    sent: std::collections::VecDeque<Sent>,
    /// Steps before this one are not shown when they come back (the cloth jumped since).
    from: u64,
    /// The last step that came back.
    seen: u64,
}

/// What a step on the graphics card was run with: its places come back a frame or two
/// later, and are drawn and measured against these.
struct Sent {
    step: u64,
    /// What its places are kept against.
    origin: Vec3,
    root: Vec3,
    /// Where the joints put each of `Live::near_held`.
    skin: Vec<Vec3>,
    colliders: Vec<(Vec3, Quat)>,
}

impl Backend {
    /// The name `ClothStatus::solver` gives it.
    fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "jolt")]
            Backend::Jolt(_) => "jolt",
            Backend::Own(_) => "z3d",
            Backend::Gpu(_) => "gpu",
        }
    }
}

/// A cloth being simulated.
pub(crate) struct Live {
    pub def: ClothDef,
    pub model: ClothModel,
    /// The entity its meshes and bones were found under.
    pub root: Entity,
    /// The meshes it is drawn in.
    pub parts: Vec<LivePart>,
    /// The simulated meshes that aren't drawn (`Cloth::sim`), and how visible each was.
    hidden: Vec<(Entity, Option<Visibility>)>,
    /// The joints its vertices follow, and what takes rest space into each one's.
    pub joints: Vec<Entity>,
    pub inv_binds: Vec<Mat4>,
    pub colliders: Vec<LiveCollider>,
    backend: Backend,
    /// Every particle in the world after the last step.
    pub positions: Vec<[f32; 3]>,
    pub velocities: Vec<[f32; 3]>,
    /// Where the joints put each particle for the last step (those near held ones).
    skin_at_step: Vec<Vec3>,
    root_at_step: Vec3,
    last_root: Option<(Vec3, Quat)>,
    /// Particles that show some of the animation (`free` under 1).
    near_held: Vec<u32>,
    /// The next step starts it on its joints, at rest.
    reset: bool,
    enabled: bool,
    /// Too far from every camera to be simulated (the file's `sleep_distance`).
    asleep: bool,
    /// Where each particle was against the root when the speed was last measured, the steps
    /// since, and that speed.
    window: Vec<Vec3>,
    window_steps: u32,
    speed: f32,
    calm_steps: u32,
    steps: u32,
}

impl Live {
    /// Metres its vertices keep from each other (0: it passes through itself).
    fn self_distance(&self) -> f32 {
        match self.backend {
            #[cfg(feature = "jolt")]
            Backend::Jolt(_) => 0.0,
            _ if self.def.collide.itself => self.def.collide.self_distance.unwrap_or(self.model.mean_edge),
            _ => 0.0,
        }
    }
}

/// Cloths taken off their entities, waiting to leave the physics world.
#[derive(Resource, Default)]
struct Retired(Vec<Box<Live>>);

/// What the game has for cloth to run on.
#[derive(Resource, Clone, Copy)]
struct ClothSupport {
    /// A physics world with cloth of its own (Jolt).
    #[cfg_attr(not(feature = "jolt"), allow(dead_code))]
    jolt: bool,
    /// Cloth may compute on the graphics card.
    gpu: bool,
}

pub struct ClothPlugin {
    pub wind: Wind,
    /// The game has a physics world (z3d.toml has `[physics]`).
    pub physics: bool,
    /// Cloth may compute on the graphics card. Off for runs without a window (agents'
    /// playtests and shots): there z3d's solver runs on the CPU, so every run of a playtest
    /// gives the same result on every machine.
    pub gpu: bool,
}

impl Plugin for ClothPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<(Cloth, ClothStatus, Wind)>()
            .insert_resource(self.wind.clone())
            .insert_resource(ClothSupport { jolt: cfg!(feature = "jolt") && self.physics, gpu: self.gpu })
            .init_resource::<Retired>()
            .init_asset::<ClothFile>()
            .register_asset_loader(ClothFileLoader)
            .add_systems(PostUpdate, (start_cloths, run::collect, draw_cloths).chain().after(TransformSystems::Propagate))
            .init_resource::<draw::ClothDebug>()
            .add_observer(on_remove)
            .add_observer(on_reset);
        // Drawing needs gizmos (games have them; tests may not).
        if app.is_plugin_added::<bevy::gizmos::GizmoPlugin>() {
            app.add_systems(PostUpdate, draw::draw.after(draw_cloths));
        }
        // Around the physics step where there is one: cloth on the physics engine is stepped
        // by it, cloth on z3d's own solver in `drive`.
        #[cfg(any(feature = "jolt", feature = "physx"))]
        app.add_systems(FixedPostUpdate, (run::drive.before(z3d_physics::PhysicsStep), run::read.after(z3d_physics::PhysicsStep)));
        #[cfg(not(any(feature = "jolt", feature = "physx")))]
        app.add_systems(FixedPostUpdate, (run::drive, run::read).chain());
    }
}

fn on_remove(event: On<Remove<Cloth>>, mut runs: Query<&mut ClothRun>, mut retired: ResMut<Retired>, mut commands: Commands) {
    if let Ok(mut run) = runs.get_mut(event.entity) {
        retired.0.extend(run.live.take());
        commands.entity(event.entity).try_remove::<ClothRun>();
    }
}

fn on_reset(event: On<ResetCloth>, mut runs: Query<&mut ClothRun>) {
    if let Ok(mut run) = runs.get_mut(event.entity)
        && let Some(live) = &mut run.live
    {
        live.reset = true;
    }
}

/// An entity and everything under it, parents before children.
fn below(world: &World, entity: Entity) -> Vec<Entity> {
    let mut out = vec![entity];
    let mut i = 0;
    while i < out.len() {
        if let Some(children) = world.get::<Children>(out[i]) {
            out.extend(children.iter());
        }
        i += 1;
    }
    out
}

fn name_of(world: &World, entity: Entity) -> String {
    world.get::<Name>(entity).map_or_else(|| format!("{entity}"), |n| n.to_string())
}

/// The meshes that are a cloth, and the entity they were found under. `Ok(None)`: the model
/// hasn't appeared yet.
fn find_parts(world: &World, entity: Entity, mesh: &str) -> Result<Option<(Entity, Vec<Entity>)>, String> {
    let mut roots = vec![entity];
    // An entity whose own model is still loading (a big GLB takes seconds) waits for it: its
    // parent's meshes (the level's floor, say) aren't the cloth it means.
    let loading = (world.get::<crate::animation::Animator>(entity).is_some() || world.get::<bevy::world_serialization::WorldAssetRoot>(entity).is_some())
        && !below(world, entity).iter().any(|e| world.get::<Mesh3d>(*e).is_some());
    if loading {
        return Ok(None);
    }
    roots.extend(world.get::<ChildOf>(entity).map(ChildOf::parent));
    let mut seen: Vec<String> = Vec::new();
    for root in roots {
        let all = below(world, root);
        let meshes: Vec<Entity> = all.iter().copied().filter(|e| world.get::<Mesh3d>(*e).is_some()).collect();
        if meshes.is_empty() {
            continue;
        }
        if mesh.is_empty() {
            if root != entity {
                continue;
            }
            if world.get::<Mesh3d>(entity).is_some() {
                return Ok(Some((root, vec![entity])));
            }
            // Its model's only mesh (one node's primitives).
            let parents: std::collections::HashSet<Option<Entity>> = meshes.iter().map(|e| world.get::<ChildOf>(*e).map(ChildOf::parent)).collect();
            if parents.len() == 1 {
                return Ok(Some((root, meshes)));
            }
            let mut names: Vec<String> = parents.into_iter().flatten().map(|e| name_of(world, e)).collect();
            names.sort();
            return Err(format!("its model has several meshes, so Cloth needs `mesh`: one of {}", names.join(", ")));
        }
        let named = |exact: bool| {
            all.iter().copied().find(|e| world.get::<Name>(*e).is_some_and(|n| if exact { n.as_str() == mesh } else { n.as_str().eq_ignore_ascii_case(mesh) }))
        };
        if let Some(node) = named(true).or_else(|| named(false)) {
            let mut parts: Vec<Entity> = Vec::new();
            if world.get::<Mesh3d>(node).is_some() {
                parts.push(node);
            }
            if let Some(children) = world.get::<Children>(node) {
                parts.extend(children.iter().filter(|c| world.get::<Mesh3d>(*c).is_some()));
            }
            if parts.is_empty() {
                return Err(format!("{mesh:?} in its model is not a mesh"));
            }
            return Ok(Some((root, parts)));
        }
        for e in &meshes {
            let parent = world.get::<ChildOf>(*e).map(ChildOf::parent).filter(|p| *p != root && world.get::<Mesh3d>(*p).is_none());
            seen.push(name_of(world, parent.unwrap_or(*e)));
        }
    }
    if seen.is_empty() {
        return Ok(None);
    }
    seen.sort();
    seen.dedup();
    Err(format!("its model has no mesh named {mesh:?}: it has {}", seen.join(", ")))
}

fn floats3(values: &VertexAttributeValues) -> Option<Vec<Vec3>> {
    match values {
        VertexAttributeValues::Float32x3(v) => Some(v.iter().map(|p| Vec3::from_array(*p)).collect()),
        _ => None,
    }
}

fn colors_of(values: &VertexAttributeValues) -> Option<Vec<[f32; 4]>> {
    match values {
        VertexAttributeValues::Float32x4(v) => Some(v.clone()),
        VertexAttributeValues::Float32x3(v) => Some(v.iter().map(|c| [c[0], c[1], c[2], 1.0]).collect()),
        VertexAttributeValues::Unorm8x4(v) => Some(v.iter().map(|c| c.map(|x| f32::from(x) / 255.0)).collect()),
        VertexAttributeValues::Unorm16x4(v) => Some(v.iter().map(|c| c.map(|x| f32::from(x) / 65535.0)).collect()),
        _ => None,
    }
}

fn weights_of(values: &VertexAttributeValues) -> Option<Vec<[f32; 4]>> {
    match values {
        VertexAttributeValues::Float32x4(v) => Some(v.clone()),
        VertexAttributeValues::Unorm8x4(v) => Some(v.iter().map(|c| c.map(|x| f32::from(x) / 255.0)).collect()),
        VertexAttributeValues::Unorm16x4(v) => Some(v.iter().map(|c| c.map(|x| f32::from(x) / 65535.0)).collect()),
        _ => None,
    }
}

fn joints_of(values: &VertexAttributeValues) -> Option<Vec<[u16; 4]>> {
    match values {
        VertexAttributeValues::Uint16x4(v) => Some(v.clone()),
        VertexAttributeValues::Uint8x4(v) => Some(v.iter().map(|c| c.map(u16::from)).collect()),
        _ => None,
    }
}

fn indices_of(mesh: &Mesh, vertices: usize) -> Vec<u32> {
    match mesh.indices() {
        Some(Indices::U16(indices)) => indices.iter().map(|&i| u32::from(i)).collect(),
        Some(Indices::U32(indices)) => indices.clone(),
        None => (0..vertices as u32).collect(),
    }
}

/// A mesh's vertices and who moves them, read for the cloth or for fitting body shapes.
struct MeshData {
    positions: Vec<Vec3>,
    normals: Option<Vec<Vec3>>,
    colors: Option<Vec<[f32; 4]>>,
    skin: Option<(Vec<[u16; 4]>, Vec<[f32; 4]>)>,
    indices: Vec<u32>,
}

fn read_mesh(mesh: &Mesh) -> Result<MeshData, String> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return Err("its mesh isn't made of triangles".into());
    }
    let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).and_then(floats3).ok_or("its mesh has no plain 3D positions (compressed meshes can't be cloth)")?;
    let skin = match (mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).and_then(joints_of), mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).and_then(weights_of)) {
        (Some(joints), Some(weights)) => Some((joints, weights)),
        _ => None,
    };
    Ok(MeshData {
        indices: indices_of(mesh, positions.len()),
        normals: mesh.attribute(Mesh::ATTRIBUTE_NORMAL).and_then(floats3),
        colors: mesh.attribute(Mesh::ATTRIBUTE_COLOR).and_then(colors_of),
        skin,
        positions,
    })
}

/// An entity's place and turn in the world, without its scale.
fn rigid(transform: &GlobalTransform) -> (Vec3, Quat) {
    let (_, rotation, translation) = transform.to_scale_rotation_translation();
    (translation, rotation)
}

/// Everything a cloth is built from, gathered from the world.
struct Gathered {
    root: Entity,
    /// The meshes it is drawn in, and how each rides the simulated mesh (none: it is that).
    parts: Vec<(Entity, Handle<Mesh>, Option<wrap::Wrap>)>,
    /// The simulated meshes that aren't drawn.
    hidden: Vec<Entity>,
    joints: Vec<Entity>,
    inv_binds: Vec<Mat4>,
    model: ClothModel,
    colliders: Vec<(Entity, Option<String>, Shape, Vec3, Quat, bool)>,
    /// The entity whose physics body wears the cloth.
    wearer: Option<Entity>,
    /// Every particle's place in the world now, on its joints.
    start: Vec<Vec3>,
}

/// `Ok(None)`: something it needs hasn't loaded yet.
fn gather(world: &World, entity: Entity, cloth: &Cloth, def: &ClothDef) -> Result<Option<Gathered>, String> {
    let Some((root, shown_entities)) = find_parts(world, entity, &cloth.mesh)? else { return Ok(None) };
    // With `sim`, that mesh is simulated and `mesh` rides it.
    let (root, part_entities, shown_entities) = if cloth.sim.is_empty() {
        (root, shown_entities, Vec::new())
    } else {
        let Some((sim_root, sim_entities)) = find_parts(world, entity, &cloth.sim).map_err(|e| format!("`sim`: {e}"))? else { return Ok(None) };
        if sim_entities.iter().any(|e| shown_entities.contains(e)) {
            return Err("its `sim` is its `mesh`: leave `sim` out to simulate the mesh itself".into());
        }
        (sim_root, sim_entities, shown_entities)
    };
    let meshes = world.resource::<Assets<Mesh>>();
    let binds = world.resource::<Assets<SkinnedMeshInverseBindposes>>();
    let global = |e: Entity| world.get::<GlobalTransform>(e).copied().unwrap_or_default();

    // The cloth's meshes, and the joints that move them (each joint once).
    let mut joints: Vec<Entity> = Vec::new();
    let mut raw_binds: Vec<Mat4> = Vec::new();
    let mut inputs: Vec<PartInput> = Vec::new();
    let mut parts = Vec::new();
    let anchor = part_entities[0];
    let skinned = world.get::<SkinnedMesh>(anchor).is_some();
    for &part in &part_entities {
        let handle = world.get::<Mesh3d>(part).map(|m| m.0.clone()).ok_or("its mesh is gone")?;
        let Some(mesh) = meshes.get(&handle) else { return Ok(None) };
        let data = read_mesh(mesh)?;
        let mut input = PartInput { positions: data.positions, normals: data.normals, colors: data.colors, indices: data.indices, ..default() };
        match (world.get::<SkinnedMesh>(part), data.skin) {
            (Some(skin), Some(vertex_skin)) if skinned => {
                let Some(inverse) = binds.get(&skin.inverse_bindposes) else { return Ok(None) };
                for (k, joint) in skin.joints.iter().enumerate() {
                    let at = joints.iter().position(|j| j == joint).unwrap_or_else(|| {
                        joints.push(*joint);
                        raw_binds.push(inverse.get(k).copied().unwrap_or(Mat4::IDENTITY));
                        joints.len() - 1
                    });
                    input.joint_map.push(at as u32);
                }
                input.skin = Some(vertex_skin);
            }
            (None, _) if !skinned => {
                // Follows the first mesh's entity: its vertices go into that one's space.
                if part != anchor {
                    let into = global(anchor).affine().inverse() * global(part).affine();
                    for p in &mut input.positions {
                        *p = into.transform_point3(*p);
                    }
                }
            }
            _ => return Err("some of its meshes follow a skeleton and some don't".into()),
        }
        inputs.push(input);
        parts.push((part, handle, None));
    }
    if !skinned {
        joints.push(anchor);
        raw_binds.push(Mat4::IDENTITY);
    }
    if joints.is_empty() {
        return Err("its mesh's skeleton has no joints".into());
    }

    // Rest space: the mesh's own, at the size it has in the world.
    let (scale, ..) = (global(joints[0]).to_matrix() * raw_binds[0]).to_scale_rotation_translation();
    if !scale.is_finite() || scale.min_element() <= 1.0e-6 {
        return Err("its model is scaled to nothing".into());
    }
    let inv_binds: Vec<Mat4> = raw_binds.iter().map(|m| *m * Mat4::from_scale(scale.recip())).collect();
    let joint_names: Vec<String> = joints.iter().map(|j| world.get::<Name>(*j).map_or_else(String::new, |n| n.to_string())).collect();
    let model = ClothModel::build(&inputs, scale, def, &joint_names)?;

    let matrices: Vec<Mat4> = joints.iter().zip(&inv_binds).map(|(j, inverse)| global(*j).to_matrix() * *inverse).collect();
    let start: Vec<Vec3> = (0..model.rest.len()).map(|i| skinned_place(&model, &matrices, i)).collect();

    // The mesh that rides the simulated one: each of its vertices tied to a triangle of it.
    let mut hidden = Vec::new();
    if !shown_entities.is_empty() {
        let mut rest_normals = Vec::new();
        wrap::particle_normals(&model.faces, &model.rest, &mut rest_normals);
        hidden = parts.drain(..).map(|(part, ..)| part).collect();
        for &part in &shown_entities {
            let handle = world.get::<Mesh3d>(part).map(|m| m.0.clone()).ok_or("its mesh is gone")?;
            let Some(mesh) = meshes.get(&handle) else { return Ok(None) };
            let data = read_mesh(mesh)?;
            // What takes its vertices into the simulated mesh's rest space.
            let own = match world.get::<SkinnedMesh>(part) {
                Some(skin) if skinned => {
                    let Some(inverse) = binds.get(&skin.inverse_bindposes) else { return Ok(None) };
                    // Both are bound to one skeleton in one pose, so any joint they share
                    // says how one's space lies in the other's.
                    let shared = skin.joints.iter().enumerate().find_map(|(k, joint)| joints.iter().position(|j| j == joint).map(|at| (k, at)));
                    let Some((k, at)) = shared else { return Err("its `mesh` and its `sim` are on different skeletons".into()) };
                    raw_binds[at].inverse() * inverse.get(k).copied().unwrap_or(Mat4::IDENTITY)
                }
                None if !skinned => Mat4::from(global(anchor).affine().inverse() * global(part).affine()),
                _ => return Err("one of its `mesh` and its `sim` follows a skeleton and the other doesn't".into()),
            };
            let tangents = match mesh.attribute(Mesh::ATTRIBUTE_TANGENT) {
                Some(VertexAttributeValues::Float32x4(tangents)) => Some(tangents.as_slice()),
                _ => None,
            };
            let wrapped = wrap::Wrap::bind(&model.faces, &model.rest, &rest_normals, &data.positions, data.normals.as_deref(), tangents, Mat4::from_scale(scale) * own);
            parts.push((part, handle, Some(wrapped)));
        }
    }

    // The body it's worn on: the other meshes on its skeleton (a mesh with no skeleton of its
    // own is worn by the skeleton its entity hangs on: a cape that is a child of a bone).
    let mut on: Vec<Entity> = joints.clone();
    if !skinned {
        let mut at = world.get::<ChildOf>(anchor).map(ChildOf::parent);
        while let Some(e) = at {
            on.push(e);
            at = world.get::<ChildOf>(e).map(ChildOf::parent);
        }
    }
    let mut body: Vec<Entity> = Vec::new();
    if let Some(mut skins) = world.try_query::<(Entity, &SkinnedMesh)>() {
        body = skins.iter(world).filter(|(e, skin)| !part_entities.contains(e) && !shown_entities.contains(e) && skin.joints.iter().any(|j| on.contains(j))).map(|(e, _)| e).collect();
        body.sort();
    }
    // Not the meshes of other cloths that haven't started yet (a skirt beside this cape).
    if let Some(mut cloths) = world.try_query::<(Entity, &Cloth)>() {
        for (other, other_cloth) in cloths.iter(world) {
            if other == entity {
                continue;
            }
            for mesh in [&other_cloth.mesh, &other_cloth.sim] {
                if (mesh.is_empty() && !std::ptr::eq(mesh, &other_cloth.mesh)) || !matches!(find_parts(world, other, mesh), Ok(Some(_))) {
                    continue;
                }
                if let Ok(Some((_, theirs))) = find_parts(world, other, mesh) {
                    body.retain(|e| !theirs.contains(e));
                }
            }
        }
    }

    // Its colliders: the file's own, then shapes fitted to the body.
    let mut colliders = Vec::new();
    let mut everything = below(world, root);
    for entity in &body {
        everything.extend(world.get::<SkinnedMesh>(*entity).into_iter().flat_map(|skin| skin.joints.iter().copied()));
    }
    for (i, collider) in def.colliders.iter().enumerate() {
        let joint = match &collider.bone {
            None => anchor,
            Some(bone) => {
                let named = |exact: bool| {
                    everything.iter().copied().find(|e| world.get::<Name>(*e).is_some_and(|n| if exact { n.as_str() == bone } else { n.as_str().eq_ignore_ascii_case(bone) }))
                };
                named(true).or_else(|| named(false)).ok_or_else(|| format!("[[collider]] {}: its model has no bone named {bone:?}", i + 1))?
            }
        };
        let (offset, rotation) = colliders::pose_of(collider);
        colliders.push((joint, collider.bone.clone(), Shape::of(collider), offset, rotation, false));
    }
    if def.collide.body && !body.is_empty() {
        let Some(fitted) = fit_body(world, &body)? else { return Ok(None) };
        // Those the cloth can reach: within its own size of where it hangs now.
        let low = start.iter().copied().fold(Vec3::splat(f32::MAX), Vec3::min);
        let high = start.iter().copied().fold(Vec3::splat(f32::MIN), Vec3::max);
        let reach = (high - low).length() * 0.5;
        for (joint, fit) in fitted {
            let nearest = fit.center.clamp(low, high);
            if nearest.distance(fit.center) > fit.shape.bound() + reach {
                continue;
            }
            let (place, turn) = rigid(&global(joint));
            let bone = world.get::<Name>(joint).map(|n| n.to_string());
            colliders.push((joint, bone, fit.shape, turn.inverse() * (fit.center - place), turn.inverse() * fit.rotation, true));
        }
    }

    // Who wears it: the nearest physics body at or above its model.
    let mut wearer = None;
    let mut at = Some(root);
    while let Some(e) = at {
        if world.get::<z3d_physics::RigidBody>(e).is_some() || world.get::<z3d_physics::CharacterController>(e).is_some() || world.get::<z3d_physics::Collider>(e).is_some() {
            wearer = Some(e);
            break;
        }
        at = world.get::<ChildOf>(e).map(ChildOf::parent);
    }
    Ok(Some(Gathered { root, parts, hidden, joints, inv_binds, model, colliders, wearer, start }))
}

/// Shapes fitted to the body a cloth is worn on: for each bone, the shape around the
/// vertices it moves most, in the world as it stands now. `Ok(None)`: a mesh is loading.
fn fit_body(world: &World, body: &[Entity]) -> Result<Option<Vec<(Entity, colliders::Fitted)>>, String> {
    let meshes = world.resource::<Assets<Mesh>>();
    let binds = world.resource::<Assets<SkinnedMeshInverseBindposes>>();
    let mut clouds: Vec<(Entity, Vec<Vec3>)> = Vec::new();
    let mut total = 0usize;
    let mut low = Vec3::splat(f32::MAX);
    let mut high = Vec3::splat(f32::MIN);
    for &entity in body {
        let (Some(mesh), Some(skin)) = (world.get::<Mesh3d>(entity), world.get::<SkinnedMesh>(entity)) else { continue };
        let (Some(mesh), Some(inverse)) = (meshes.get(&mesh.0), binds.get(&skin.inverse_bindposes)) else { return Ok(None) };
        let Ok(data) = read_mesh(mesh) else { continue };
        let Some((vertex_joints, vertex_weights)) = data.skin else { continue };
        let matrices: Vec<Mat4> = skin
            .joints
            .iter()
            .enumerate()
            .map(|(k, joint)| world.get::<GlobalTransform>(*joint).copied().unwrap_or_default().to_matrix() * inverse.get(k).copied().unwrap_or(Mat4::IDENTITY))
            .collect();
        for (v, position) in data.positions.iter().enumerate() {
            let most = (0..4).max_by(|a, b| vertex_weights[v][*a].total_cmp(&vertex_weights[v][*b])).unwrap_or(0);
            let k = vertex_joints[v][most] as usize;
            let (Some(joint), Some(matrix)) = (skin.joints.get(k), matrices.get(k)) else { continue };
            let place = matrix.transform_point3(*position);
            low = low.min(place);
            high = high.max(place);
            total += 1;
            match clouds.iter_mut().find(|(j, _)| j == joint) {
                Some((_, cloud)) => cloud.push(place),
                None => clouds.push((*joint, vec![place])),
            }
        }
    }
    if total == 0 {
        return Ok(Some(Vec::new()));
    }
    let few = (total / 500).max(8);
    let fitted: Vec<(Entity, colliders::Fitted)> =
        clouds.iter().filter(|(_, cloud)| cloud.len() >= few).filter_map(|(joint, cloud)| colliders::fit(cloud).map(|f| (*joint, f))).collect();
    // Thin shapes (fingers, toes) are left out: thinner than about a wrist.
    let thin = (high - low).max_element() * 0.012;
    let shapes: Vec<colliders::Fitted> = fitted.iter().map(|(_, f)| *f).collect();
    Ok(Some(colliders::choose(&shapes, thin, 24).into_iter().map(|i| fitted[i]).collect()))
}

/// Where a particle's joints put it.
fn skinned_place(model: &ClothModel, matrices: &[Mat4], particle: usize) -> Vec3 {
    let rest = model.rest[particle];
    let mut place = Vec3::ZERO;
    for k in 0..4 {
        let weight = model.skin_weights[particle][k];
        if weight <= 0.0 {
            break;
        }
        place += matrices[model.skin_joints[particle][k] as usize].transform_point3(rest) * weight;
    }
    place
}

/// Marks a mesh entity as a cloth's (so another cloth's body fitting leaves it out).
#[derive(Component)]
struct ClothPart;

type StartParams<'w, 's> = (
    Query<'w, 's, (Entity, Ref<'static, Cloth>, Option<&'static ClothRun>)>,
    MessageReader<'w, 's, AssetEvent<ClothFile>>,
    Res<'w, AssetServer>,
);

/// Starts each cloth (again, when its file changes), and lets go of those taken away.
fn start_cloths(world: &mut World, state: &mut SystemState<StartParams>) {
    let retired = std::mem::take(&mut world.resource_mut::<Retired>().0);
    for live in retired {
        retire(world, *live);
    }

    // Cloths whose model went from under them (its scene loaded again, the game swapped the
    // model or the mesh): they start again on what's there now.
    let mut stale: Vec<Entity> = Vec::new();
    if let Some(mut runs) = world.try_query::<(Entity, &ClothRun)>() {
        for (entity, run) in runs.iter(world) {
            let Some(live) = &run.live else { continue };
            let parts_gone = live.parts.iter().any(|part| world.get::<Mesh3d>(part.entity).is_none_or(|mesh| mesh.0 != part.mesh));
            if parts_gone || live.joints.iter().any(|joint| world.get_entity(*joint).is_err()) {
                stale.push(entity);
            }
        }
    }

    // Cloths to start: new ones, those whose component or file changed, those still waiting.
    let mut todo: Vec<(Entity, Cloth, bool)> = Vec::new();
    {
        let Ok((cloths, mut changed_files, _)) = state.get_mut(world) else { return };
        let changed: Vec<AssetId<ClothFile>> = changed_files.read().filter_map(|e| if let AssetEvent::Modified { id } = e { Some(*id) } else { None }).collect();
        for (entity, cloth, run) in &cloths {
            let file_changed = run.and_then(|r| r.file.as_ref()).is_some_and(|h| changed.contains(&h.id()));
            let restart = match run {
                None => true,
                Some(run) => file_changed || stale.contains(&entity) || run.key != (cloth.file.clone(), cloth.mesh.clone(), cloth.sim.clone()),
            };
            let waiting = run.is_some_and(|r| r.live.is_none() && !r.failed);
            if restart || waiting {
                todo.push((entity, Cloth::clone(&cloth), restart));
            }
        }
    }
    for (entity, cloth, restart) in todo {
        if restart {
            let old = world.get_mut::<ClothRun>(entity).and_then(|mut run| run.live.take());
            if let Some(live) = old {
                retire(world, *live);
            }
            let file = (!cloth.file.is_empty()).then(|| world.resource::<AssetServer>().load::<ClothFile>(cloth.file.clone()));
            world.entity_mut(entity).insert((ClothRun { key: (cloth.file.clone(), cloth.mesh.clone(), cloth.sim.clone()), file, failed: false, live: None }, ClothStatus::default()));
        }
        match start(world, entity, &cloth) {
            Ok(Some(live)) => {
                let status = ClothStatus {
                    ready: true,
                    solver: live.backend.name().into(),
                    world: live.backend.name() == "jolt" && live.def.collide.world,
                    self_distance: live.self_distance(),
                    shown_vertices: live.parts.iter().filter_map(|part| part.wrap.as_ref()).map(|wrap| wrap.face.len() as u32).sum(),
                    vertices: live.model.rest.len() as u32,
                    triangles: live.model.faces.len() as u32,
                    pinned: live.model.pinned as u32,
                    loose: live.model.loose as u32,
                    colliders: live.colliders.len() as u32,
                    ..default()
                };
                if live.model.pinned == 0 {
                    warn!("{}: its cloth file's [pin] holds nothing, so the whole cloth falls free.", name_of(world, entity));
                }
                let mut e = world.entity_mut(entity);
                e.insert(status);
                if let Some(mut run) = e.get_mut::<ClothRun>() {
                    run.live = Some(Box::new(live));
                }
            }
            Ok(None) => {}
            Err(problem) => {
                error!("{} ({entity}): Cloth {:?}: {problem}.", name_of(world, entity), cloth.file);
                let mut e = world.entity_mut(entity);
                e.insert(ClothStatus { error: Some(problem), ..default() });
                if let Some(mut run) = e.get_mut::<ClothRun>() {
                    run.failed = true;
                }
            }
        }
    }
}

/// Builds a cloth once everything it needs has loaded.
fn start(world: &mut World, entity: Entity, cloth: &Cloth) -> Result<Option<Live>, String> {
    if cloth.file.is_empty() {
        return Err("it names no cloth file".into());
    }
    let Some(handle) = world.get::<ClothRun>(entity).and_then(|r| r.file.clone()) else { return Ok(None) };
    let assets = world.resource::<AssetServer>();
    if let Some(bevy::asset::LoadState::Failed(error)) = assets.get_load_state(&handle) {
        return Err(format!("its file didn't load: {error}"));
    }
    let Some(def) = world.resource::<Assets<ClothFile>>().get(&handle).map(|f| f.def.clone()) else { return Ok(None) };
    let Some(gathered) = gather(world, entity, cloth, &def)? else { return Ok(None) };
    make(world, entity, def, gathered).map(Some)
}

fn make(world: &mut World, _entity: Entity, def: ClothDef, gathered: Gathered) -> Result<Live, String> {
    let support = *world.resource::<ClothSupport>();
    let Gathered { root, parts, hidden, joints, inv_binds, mut model, colliders, wearer, start } = gathered;
    // How deep each particle starts inside its shapes, which it may stay (`ClothModel::slack`).
    let poses: Vec<(Shape, Vec3, Quat)> = colliders
        .iter()
        .map(|(joint, _, shape, offset, rotation, _)| {
            let (place, turn) = rigid(&world.get::<GlobalTransform>(*joint).copied().unwrap_or_default());
            (*shape, place + turn * *offset, turn * *rotation)
        })
        .collect();
    if !poses.is_empty() {
        model.slack = start
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if model.inv_mass[i] <= 0.0 {
                    return 0.0;
                }
                let nearest = poses.iter().map(|(shape, place, turn)| shape.distance(turn.inverse() * (*p - *place))).fold(f32::MAX, f32::min);
                (def.thickness - nearest).max(0.0)
            })
            .collect();
    }
    let can_gpu = support.gpu && world.get_resource::<bevy::render::renderer::RenderDevice>().is_some_and(gpu::Gpu::supported);
    // Jolt's cloth has no drive back to the body, so a cloth with one runs on the engine's own.
    let jolt = support.jolt && model.drive.is_empty();
    let (backend, live_colliders) = match run::choose(def.solver, model.rest.len(), def.collide.world, def.collide.itself, jolt, can_gpu) {
        #[cfg(feature = "jolt")]
        run::Which::Jolt => {
            let (body, colliders) = run::add_jolt(world, &def, &model, &inv_binds, root, &colliders, wearer)?;
            (Backend::Jolt(body), colliders)
        }
        run::Which::Own => {
            let _ = wearer;
            run::add_own(world, &def, &model, root, &colliders, &start)
        }
        run::Which::Gpu => {
            if !world.contains_resource::<gpu::Gpu>() {
                let device = world.resource::<bevy::render::renderer::RenderDevice>().clone();
                let queue = world.resource::<bevy::render::renderer::RenderQueue>().clone();
                world.insert_resource(gpu::Gpu::new(device, queue));
            }
            if colliders.len() > gpu::MAX_COLLIDERS {
                warn!("A cloth on the graphics card collides with its first {} shapes; this one has {}.", gpu::MAX_COLLIDERS, colliders.len());
            }
            run::add_gpu(world, &def, &model, root, &colliders, &start)
        }
    };

    // Each mesh gets a copy the simulation writes: plain vertices, no skeleton.
    let mut live_parts = Vec::new();
    for (part, original, wrap) in parts {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let Some(mut copy) = meshes.get(&original).cloned() else { continue };
        copy.remove_attribute(Mesh::ATTRIBUTE_JOINT_INDEX);
        copy.remove_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT);
        // (A mesh that rides the simulated one keeps its own tangents, turned with it.)
        let tangents = match (copy.attribute(Mesh::ATTRIBUTE_TANGENT), copy.attribute(Mesh::ATTRIBUTE_UV_0)) {
            (Some(VertexAttributeValues::Float32x4(tangents)), Some(VertexAttributeValues::Float32x2(uvs))) if wrap.is_none() => Some((uvs.clone(), tangents.iter().map(|t| t[3]).collect())),
            _ => None,
        };
        if copy.attribute(Mesh::ATTRIBUTE_NORMAL).and_then(floats3).is_none() {
            let count = copy.count_vertices();
            copy.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; count]);
        }
        let mesh = meshes.add(copy);
        let mut e = world.entity_mut(part);
        let skin = e.take::<SkinnedMesh>();
        let dynamic_bounds = e.take::<DynamicSkinnedMeshBounds>().is_some();
        let aabb = e.get::<Aabb>().copied();
        e.insert((Mesh3d(mesh.clone()), ClothPart));
        live_parts.push(LivePart { entity: part, original, mesh, skin, dynamic_bounds, aabb, tangents, wrap });
    }
    // The simulated meshes that something else is drawn for aren't drawn themselves.
    let hidden: Vec<(Entity, Option<Visibility>)> = hidden
        .into_iter()
        .filter_map(|part| {
            let mut e = world.get_entity_mut(part).ok()?;
            let before = e.get::<Visibility>().copied();
            e.insert((Visibility::Hidden, ClothPart));
            Some((part, before))
        })
        .collect();
    let near_held: Vec<u32> = (0..model.rest.len() as u32).filter(|&i| model.free[i as usize] < 1.0).collect();
    let root_at = world.get::<GlobalTransform>(root).map_or(Vec3::ZERO, GlobalTransform::translation);
    Ok(Live {
        positions: start.iter().map(|p| p.to_array()).collect(),
        velocities: vec![[0.0; 3]; start.len()],
        skin_at_step: start,
        root_at_step: root_at,
        last_root: None,
        near_held,
        reset: true,
        enabled: true,
        asleep: false,
        window: Vec::new(),
        window_steps: 0,
        speed: 0.0,
        calm_steps: 0,
        steps: 0,
        def,
        model,
        root,
        parts: live_parts,
        hidden,
        joints,
        inv_binds,
        colliders: live_colliders,
        backend,
    })
}

/// Takes a cloth out of the physics world and gives its meshes back to the model.
fn retire(world: &mut World, live: Live) {
    #[cfg(feature = "jolt")]
    run::remove_jolt(world, &live);
    for (part, before) in live.hidden {
        let Ok(mut e) = world.get_entity_mut(part) else { continue };
        e.remove::<ClothPart>();
        match before {
            Some(visibility) => e.insert(visibility),
            None => e.remove::<Visibility>(),
        };
    }
    for part in live.parts {
        world.resource_mut::<Assets<Mesh>>().remove(&part.mesh);
        let Ok(mut e) = world.get_entity_mut(part.entity) else { continue };
        e.remove::<ClothPart>();
        // Something else gave the entity another mesh meanwhile: it stays as it is now.
        if e.get::<Mesh3d>().is_none_or(|mesh| mesh.0 != part.mesh) {
            continue;
        }
        e.insert(Mesh3d(part.original));
        if let Some(skin) = part.skin {
            e.insert(skin);
        }
        if part.dynamic_bounds {
            e.insert(DynamicSkinnedMeshBounds);
        }
        if let Some(aabb) = part.aabb {
            e.insert(aabb);
        }
    }
}

/// Puts each cloth's particles in its meshes, every frame.
fn draw_cloths(
    mut runs: Query<&mut ClothRun>,
    transforms: Query<&GlobalTransform>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut bounds: Query<&mut Aabb>,
    mut commands: Commands,
    mut scratch: Local<DrawScratch>,
) {
    for mut run in &mut runs {
        let Some(live) = run.live.as_deref_mut() else { continue };
        let scratch = &mut *scratch;
        let model = &live.model;

        // Where each particle shows: the simulation's place, carried along with its wearer
        // since the last physics step; near held vertices, the animation's place now.
        let moved = transforms.get(live.root).map_or(Vec3::ZERO, |t| t.translation() - live.root_at_step);
        scratch.places.clear();
        scratch.places.extend(live.positions.iter().map(|p| Vec3::from_array(*p) + moved));
        if !live.near_held.is_empty() {
            scratch.matrices.clear();
            scratch.matrices.extend(live.joints.iter().zip(&live.inv_binds).map(|(joint, inverse)| transforms.get(*joint).map_or(Mat4::IDENTITY, |t| t.to_matrix()) * *inverse));
            for &i in &live.near_held {
                let i = i as usize;
                let free = model.free[i];
                let animated = skinned_place(model, &scratch.matrices, i);
                let simulated = Vec3::from_array(live.positions[i]);
                scratch.places[i] = simulated + moved * free + (animated - live.skin_at_step[i]) * (1.0 - free);
            }
        }

        // Normals: each triangle's, weighted by its size, shared by the vertices of a slot.
        scratch.normals.clear();
        scratch.normals.resize(model.slots, Vec3::ZERO);
        for part in &model.parts {
            for triangle in &part.triangles {
                let [a, b, c] = triangle.map(|v| scratch.places[part.particle[v as usize] as usize]);
                let normal = (b - a).cross(c - a);
                for &v in triangle {
                    scratch.normals[part.slot[v as usize] as usize] += normal;
                }
            }
        }
        for normal in &mut scratch.normals {
            *normal = normal.normalize_or(Vec3::Y);
        }

        let wrapped = live.parts.iter().any(|part| part.wrap.is_some());
        if wrapped {
            wrap::particle_normals(&model.faces, &scratch.places, &mut scratch.particle_normals);
        }
        for (k, part) in live.parts.iter().enumerate() {
            let Ok(transform) = transforms.get(part.entity) else { continue };
            let Some(mut mesh) = meshes.get_mut(&part.mesh) else { continue };
            let to_local = transform.affine().inverse();
            let normal_to_local = Mat3::from(transform.affine().matrix3).transpose();
            let mut low = Vec3::splat(f32::MAX);
            let mut high = Vec3::splat(f32::MIN);
            if let Some(wrap) = &part.wrap {
                // A mesh riding the simulated one: each vertex goes where its triangle is.
                let count = wrap.face.len();
                scratch.wrapped.clear();
                scratch.wrapped.extend((0..count).map(|v| wrap.place(v, &model.faces, &scratch.places, &scratch.particle_normals)));
                if let Some(VertexAttributeValues::Float32x3(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
                    for (out, (place, ..)) in out.iter_mut().zip(&scratch.wrapped) {
                        let local = to_local.transform_point3(*place);
                        *out = local.to_array();
                        low = low.min(local);
                        high = high.max(local);
                    }
                }
                if let Some(VertexAttributeValues::Float32x3(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL) {
                    for (out, (_, normal, _)) in out.iter_mut().zip(&scratch.wrapped) {
                        *out = (normal_to_local * *normal).normalize_or(Vec3::Z).to_array();
                    }
                }
                if !wrap.tangent.is_empty()
                    && let Some(VertexAttributeValues::Float32x4(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_TANGENT)
                {
                    for (out, (.., tangent)) in out.iter_mut().zip(&scratch.wrapped) {
                        let local = (normal_to_local * *tangent).normalize_or(Vec3::X);
                        *out = [local.x, local.y, local.z, out[3]];
                    }
                }
                if low.x <= high.x {
                    let aabb = Aabb::from_min_max(low, high);
                    match bounds.get_mut(part.entity) {
                        Ok(mut current) => *current = aabb,
                        Err(_) => {
                            commands.entity(part.entity).try_insert(aabb);
                        }
                    }
                }
                continue;
            }
            let Some(map) = model.parts.get(k) else { continue };
            if let Some(VertexAttributeValues::Float32x3(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
                for (v, &particle) in map.particle.iter().enumerate() {
                    if particle == u32::MAX {
                        continue;
                    }
                    let local = to_local.transform_point3(scratch.places[particle as usize]);
                    out[v] = local.to_array();
                    low = low.min(local);
                    high = high.max(local);
                }
            }
            scratch.local_normals.clear();
            scratch.local_normals.resize(map.particle.len(), Vec3::Z);
            for (v, &slot) in map.slot.iter().enumerate() {
                if slot != u32::MAX {
                    scratch.local_normals[v] = (normal_to_local * scratch.normals[slot as usize]).normalize_or(Vec3::Z);
                }
            }
            if let Some(VertexAttributeValues::Float32x3(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL) {
                for (v, normal) in scratch.local_normals.iter().enumerate() {
                    if map.slot[v] != u32::MAX {
                        out[v] = normal.to_array();
                    }
                }
            }
            if let Some((uvs, sides)) = &part.tangents {
                tangents(map, uvs, sides, &mut mesh, &scratch.local_normals, &mut scratch.tangents);
            }
            if low.x <= high.x {
                let aabb = Aabb::from_min_max(low, high);
                match bounds.get_mut(part.entity) {
                    Ok(mut current) => *current = aabb,
                    Err(_) => {
                        commands.entity(part.entity).try_insert(aabb);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct DrawScratch {
    places: Vec<Vec3>,
    matrices: Vec<Mat4>,
    normals: Vec<Vec3>,
    local_normals: Vec<Vec3>,
    tangents: Vec<Vec3>,
    /// Each particle's own normal, and where a riding mesh's vertices are (with their
    /// normals and tangents).
    particle_normals: Vec<Vec3>,
    wrapped: Vec<(Vec3, Vec3, Vec3)>,
}

/// New tangents for a cloth mesh: along the texture's U direction over each triangle,
/// averaged at each vertex and squared up against its normal. Each keeps its side.
fn tangents(map: &model::PartMap, uvs: &[[f32; 2]], sides: &[f32], mesh: &mut Mesh, normals: &[Vec3], scratch: &mut Vec<Vec3>) {
    scratch.clear();
    scratch.resize(map.particle.len(), Vec3::ZERO);
    {
        let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { return };
        for triangle in &map.triangles {
            let [a, b, c] = triangle.map(|v| v as usize);
            let (edge1, edge2) = (Vec3::from_array(positions[b]) - Vec3::from_array(positions[a]), Vec3::from_array(positions[c]) - Vec3::from_array(positions[a]));
            let (u1, v1) = (uvs[b][0] - uvs[a][0], uvs[b][1] - uvs[a][1]);
            let (u2, v2) = (uvs[c][0] - uvs[a][0], uvs[c][1] - uvs[a][1]);
            let det = u1 * v2 - u2 * v1;
            if det.abs() < 1.0e-12 {
                continue;
            }
            let tangent = (edge1 * v2 - edge2 * v1) / det;
            for v in [a, b, c] {
                scratch[v] += tangent;
            }
        }
    }
    let Some(VertexAttributeValues::Float32x4(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_TANGENT) else { return };
    for (v, sum) in scratch.iter().enumerate() {
        if map.slot[v] == u32::MAX {
            continue;
        }
        let normal = normals[v];
        let squared = (*sum - normal * normal.dot(*sum)).normalize_or(normal.any_orthonormal_vector());
        out[v] = [squared.x, squared.y, squared.z, sides[v]];
    }
}


/// Running cloths: what simulates each, and the steps before and after every physics step.
mod run {
    #[cfg(feature = "jolt")]
    use bevy::ecs::system::SystemState;
    use bevy::math::Affine3A;
    use bevy::prelude::*;
    #[cfg(feature = "jolt")]
    use z3d_physics::Collider;
    #[cfg(feature = "jolt")]
    use z3d_physics::cloth::{ClothBend, ClothBody, ClothPhysics, ClothSettings, ClothTether};

    use super::colliders::Shape;
    use super::def::{ClothDef, ClothFile, Tether};
    use super::model::ClothModel;
    use super::gpu::Gpu;
    use super::solver::{Air, Bend, Constraints, Driver, Job, Pose, Setup, Solver, Tie};
    use super::{Backend, Cloth, ClothRun, ClothStatus, Live, LiveCollider, OnGpu, Own, Sent, Wind, rigid, skinned_place};

    /// A cloth has settled when its free vertices average under this many metres a second...
    const CALM_SPEED: f32 = 0.05;
    /// ...for this many steps.
    const CALM_STEPS: u32 = 30;
    /// The steps its speed is measured over.
    const SPEED_STEPS: u32 = 15;

    /// What simulates a cloth.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Which {
        #[cfg(feature = "jolt")]
        Jolt,
        /// z3d's solver on the CPU.
        Own,
        /// z3d's solver on the graphics card.
        Gpu,
    }

    /// From this many particles, `solver = "auto"` picks the graphics card where there is
    /// one. A step there costs much the same however big the cloth (0.2 ms on an M4 Pro, up
    /// to 10,000 particles); on the CPU it costs 0.05 ms for 300 particles, 0.2 ms for
    /// 1,000, 0.6 ms for 3,000 and 2 ms for 10,000 (tests/cloth_gpu.rs measures both).
    pub const AUTO_GPU_PARTICLES: usize = 3000;
    /// The same for a cloth that keeps off itself, which costs the CPU more: 0.1 ms for 300
    /// particles, 0.5 ms for 1,000 and 1.6 ms for 3,000, against 0.3 ms on the graphics card.
    pub const AUTO_GPU_SELF_PARTICLES: usize = 1000;

    /// What a cloth file's `solver` comes to in this game: `world` says the file wants the
    /// cloth to meet the game's physics bodies, `itself` that it keeps off itself, `jolt`
    /// that the game's physics engine has cloth of its own (which meets the game's bodies,
    /// and can't keep off itself), `gpu` that there's a graphics card to compute on.
    pub fn choose(asked: super::Solver, particles: usize, world: bool, itself: bool, jolt: bool, gpu: bool) -> Which {
        let jolt = jolt && !itself;
        let big = if itself { AUTO_GPU_SELF_PARTICLES } else { AUTO_GPU_PARTICLES };
        let on_cpu = || {
            #[cfg(feature = "jolt")]
            if jolt {
                return Which::Jolt;
            }
            let _ = jolt;
            Which::Own
        };
        match asked {
            super::Solver::Cpu => on_cpu(),
            super::Solver::Gpu if gpu => Which::Gpu,
            // Where the graphics card can't run it, the CPU runs the same solver the same way.
            super::Solver::Gpu => Which::Own,
            // By itself it never gives up meeting the game's bodies for speed.
            super::Solver::Auto if gpu && particles >= big && !(jolt && world) => Which::Gpu,
            super::Solver::Auto => on_cpu(),
        }
    }

    /// Jolt's compliances (along edges, across the weave, bending) for a cloth file.
    ///
    /// `stretch` and `shear` say how much longer a hanging metre gets under its own weight.
    /// Jolt wants a compliance (metres a newton): a metre of cloth weighing `weight` kg/m²
    /// pulls its top edge with weight × g newtons a metre of width, so the compliance that
    /// lengthens it by `stretch` is stretch / (weight × g).
    fn compliances(def: &ClothDef, gravity: f32) -> (f32, f32, f32) {
        let unit = 1.0 / (def.weight * gravity.max(1.0));
        let stretch = def.stretch * unit;
        let shear = def.shear.unwrap_or(def.stretch) * unit;
        // Bending: 0 is rigid; from there softer by powers of ten up to 1, which has no
        // bending resistance at all (negative: no bend constraints).
        let bend = if def.bend <= 0.0 {
            0.0
        } else if def.bend >= 0.999 {
            -1.0
        } else {
            unit * 10f32.powf(-2.5 + 4.0 * def.bend)
        };
        (stretch, shear, bend)
    }

    type Listed = (Entity, Option<String>, Shape, Vec3, Quat, bool);

    /// Where each listed collider is in the world now.
    fn places_of(world: &World, listed: &[Listed]) -> Vec<(Vec3, Quat)> {
        listed
            .iter()
            .map(|(joint, _, _, offset, rotation, _)| {
                let (place, turn) = world.get::<GlobalTransform>(*joint).map_or((Vec3::ZERO, Quat::IDENTITY), rigid);
                (place + turn * *offset, turn * *rotation)
            })
            .collect()
    }

    /// The pull of gravity in the game.
    fn gravity_of(world: &World) -> Vec3 {
        world.get_resource::<z3d_physics::Gravity>().map_or(Vec3::new(0.0, -9.81, 0.0), |g| g.0)
    }

    /// A cloth's constraints for z3d's solver, from its file.
    fn constraints_of(world: &World, def: &ClothDef, model: &ClothModel) -> Constraints {
        let (compliance, shear_compliance, bend_compliance) = compliances(def, gravity_of(world).length());
        Constraints::build(&Setup {
            rest: &model.rest,
            inv_mass: &model.inv_mass,
            faces: &model.faces,
            compliance,
            shear_compliance,
            bend_compliance,
            bend: if def.keep_folds { Bend::Dihedral } else { Bend::Distance },
            tether: match def.tether {
                Tether::Along => Tie::Along,
                Tether::Straight => Tie::Straight,
                Tether::None => Tie::None,
            },
            tether_stretch: 1.0 + def.stretch,
        })
    }

    /// A cloth's colliders, for a solver that needs no bodies in the physics world.
    fn plain_colliders(world: &World, listed: &[Listed]) -> Vec<LiveCollider> {
        listed
            .iter()
            .zip(places_of(world, listed))
            .map(|((joint, bone, shape, offset, rotation, fitted), at)| LiveCollider {
                joint: *joint,
                bone: bone.clone(),
                shape: *shape,
                offset: *offset,
                rotation: *rotation,
                fitted: *fitted,
                at,
                #[cfg(feature = "jolt")]
                handle: None,
            })
            .collect()
    }

    /// Starts a cloth on z3d's own solver.
    pub fn add_own(world: &World, def: &ClothDef, model: &ClothModel, root: Entity, listed: &[Listed], start: &[Vec3]) -> (Backend, Vec<LiveCollider>) {
        let origin = world.get::<GlobalTransform>(root).map_or(Vec3::ZERO, GlobalTransform::translation);
        let constraints = constraints_of(world, def, model);
        let places: Vec<Vec3> = start.iter().map(|p| *p - origin).collect();
        let own = Own { driver: Driver::new(model, origin), solver: Solver::new(constraints, model, &places, origin) };
        (Backend::Own(Box::new(own)), plain_colliders(world, listed))
    }

    /// Starts a cloth on the graphics card.
    pub fn add_gpu(world: &World, def: &ClothDef, model: &ClothModel, root: Entity, listed: &[Listed], start: &[Vec3]) -> (Backend, Vec<LiveCollider>) {
        let origin = world.get::<GlobalTransform>(root).map_or(Vec3::ZERO, GlobalTransform::translation);
        let constraints = constraints_of(world, def, model);
        let places: Vec<Vec3> = start.iter().map(|p| *p - origin).collect();
        let cloth = world.resource::<Gpu>().add(&constraints, model, &places);
        let on = OnGpu { driver: Driver::new(model, origin), constraints, cloth, sent: Default::default(), from: 0, seen: 0 };
        (Backend::Gpu(Box::new(on)), plain_colliders(world, listed))
    }

    #[cfg(feature = "jolt")]
    fn shape_of(shape: Shape) -> Collider {
        match shape {
            Shape::Sphere { radius } => Collider::Sphere { radius },
            Shape::Capsule { radius, half_length } => Collider::Capsule { radius, half_length },
            Shape::Box { half } => Collider::Cuboid { half_size: half },
        }
    }

    /// Adds a cloth and its colliders to the physics world.
    #[cfg(feature = "jolt")]
    pub fn add_jolt(
        world: &mut World,
        def: &ClothDef,
        model: &ClothModel,
        inv_binds: &[Mat4],
        root: Entity,
        listed: &[Listed],
        wearer: Option<Entity>,
    ) -> Result<(ClothBody, Vec<LiveCollider>), String> {
        let places = places_of(world, listed);
        let at = world.get::<GlobalTransform>(root).map_or(Vec3::ZERO, GlobalTransform::translation);
        let mut state = SystemState::<ClothPhysics>::new(world);
        let mut physics = state.get_mut(world).map_err(|e| format!("the physics engine isn't ready: {e}"))?;
        let (compliance, shear_compliance, bend_compliance) = compliances(def, physics.gravity().length());
        let positions: Vec<[f32; 3]> = model.rest.iter().map(|p| p.to_array()).collect();
        let binds: Vec<[f32; 16]> = inv_binds.iter().map(|m| m.to_cols_array()).collect();
        let settings = ClothSettings {
            positions: &positions,
            inv_masses: &model.inv_mass,
            faces: &model.faces,
            inv_binds: &binds,
            skin_joints: &model.skin_joints,
            skin_weights: &model.skin_weights,
            max_distances: &model.max_distance,
            back_stops: &model.back_stop,
            position: at.to_array(),
            collides: if def.collide.world { u32::MAX } else { 0 },
            iterations: def.iterations,
            compliance,
            shear_compliance,
            bend_compliance,
            bend: if def.keep_folds { ClothBend::Dihedral } else { ClothBend::Distance },
            tether: match def.tether {
                Tether::Along => ClothTether::Along,
                Tether::Straight => ClothTether::Straight,
                Tether::None => ClothTether::None,
            },
            tether_stretch: 1.0 + def.stretch,
            linear_damping: def.damping,
            friction: def.friction,
            gravity_scale: def.gravity,
            vertex_radius: def.thickness,
            ..default()
        };
        let body = physics.add(&settings)?;
        if let Some(wearer) = wearer {
            physics.ignore(&body, wearer);
        }
        let mut colliders = Vec::new();
        for ((joint, bone, shape, offset, rotation, fitted), at) in listed.iter().zip(places) {
            let handle = Some(physics.add_collider(&shape_of(*shape), at.0, at.1, def.friction)?);
            colliders.push(LiveCollider { joint: *joint, bone: bone.clone(), shape: *shape, offset: *offset, rotation: *rotation, fitted: *fitted, at, handle });
        }
        Ok((body, colliders))
    }

    /// Takes a cloth's body and colliders out of the physics world.
    #[cfg(feature = "jolt")]
    pub fn remove_jolt(world: &mut World, live: &Live) {
        let Backend::Jolt(body) = &live.backend else { return };
        let mut state = SystemState::<ClothPhysics>::new(world);
        let Ok(mut physics) = state.get_mut(world) else { return };
        physics.remove(body);
        for collider in &live.colliders {
            if let Some(handle) = &collider.handle {
                physics.remove_collider(handle);
            }
        }
    }

    /// An entity's place in the world from the `Transform`s up its hierarchy
    /// (`GlobalTransform` is only worked out later in the frame).
    fn fresh(entity: Entity, locals: &Query<(&Transform, Option<&ChildOf>)>) -> Affine3A {
        let mut result = Affine3A::IDENTITY;
        let mut at = Some(entity);
        while let Some(e) = at {
            let Ok((transform, parent)) = locals.get(e) else { break };
            result = transform.compute_affine() * result;
            at = parent.map(ChildOf::parent);
        }
        result
    }

    /// Before each physics step: tells every cloth where its joints and colliders are now,
    /// carries it along when its wearer jumped, and lets the air push it. Cloths on z3d's
    /// own solver take their step here.
    #[allow(clippy::too_many_arguments)]
    pub fn drive(
        #[cfg(feature = "jolt")] mut physics: Option<ClothPhysics>,
        gravity: Option<Res<z3d_physics::Gravity>>,
        gpu: Option<Res<Gpu>>,
        mut cloths: Query<(&Cloth, &mut ClothRun)>,
        transforms: Query<&GlobalTransform>,
        locals: Query<(&Transform, Option<&ChildOf>)>,
        files: Res<Assets<ClothFile>>,
        wind: Res<Wind>,
        time: Res<Time>,
        cameras: Query<&GlobalTransform, With<Camera>>,
        mut joints: Local<Vec<Mat4>>,
    ) {
        #[cfg(feature = "jolt")]
        let dt = physics.as_ref().map_or(time.delta_secs(), |p| p.step_seconds());
        #[cfg(not(feature = "jolt"))]
        let dt = time.delta_secs();
        if dt <= 0.0 {
            return;
        }
        let gravity = gravity.map_or(Vec3::new(0.0, -9.81, 0.0), |g| g.0);
        for (cloth, mut run) in &mut cloths {
            // Values that change without a new cloth: the file's damping, gravity, passes.
            let def_now = run.file.as_ref().and_then(|h| files.get(h)).map(|f| (f.def.iterations, f.def.damping, f.def.gravity));
            let Some(live) = run.live.as_deref_mut() else { continue };
            let Ok(shown) = transforms.get(live.root) else { continue };
            #[cfg(feature = "jolt")]
            if matches!(live.backend, Backend::Jolt(_)) && physics.is_none() {
                continue;
            }
            // A cloth on the graphics card is drawn from a step that came back, not this one.
            let late = matches!(live.backend, Backend::Gpu(_));

            // Its wearer may have moved since the frame's transforms were worked out (the
            // game's own fixed steps, the last physics step): joints move along with it.
            let now = fresh(live.root, &locals);
            let carried = now * shown.affine().inverse();
            joints.clear();
            joints.extend(live.joints.iter().map(|j| Mat4::from(carried * transforms.get(*j).map_or(Affine3A::IDENTITY, |t| t.affine()))));
            let (_, turn, place) = now.to_scale_rotation_translation();

            // Further from every camera than its file says: it isn't simulated, and is drawn
            // where its joints put it. It starts again, there and at rest, a little nearer.
            let reach = live.def.sleep_distance * if live.asleep { 0.9 } else { 1.0 };
            let far = reach > 0.0 && !cameras.is_empty() && cameras.iter().all(|camera| camera.translation().distance(place) > reach);
            if far != live.asleep {
                live.asleep = far;
                live.reset |= !far;
                #[cfg(feature = "jolt")]
                if let (Backend::Jolt(body), Some(physics)) = (&live.backend, &mut physics) {
                    physics.sleep(body, far);
                }
                if let Backend::Gpu(on) = &mut live.backend {
                    // Steps on their way back are from before: they aren't shown.
                    on.sent.clear();
                    on.from = on.cloth.steps + 1;
                }
            }
            if live.asleep {
                for (matrix, inverse) in joints.iter_mut().zip(&live.inv_binds) {
                    *matrix *= *inverse;
                }
                for i in 0..live.model.rest.len() {
                    live.positions[i] = skinned_place(&live.model, &joints, i).to_array();
                }
                for &i in &live.near_held {
                    live.skin_at_step[i as usize] = Vec3::from_array(live.positions[i as usize]);
                }
                live.velocities.fill([0.0; 3]);
                live.root_at_step = place;
                live.last_root = Some((place, turn));
                continue;
            }
            let mut job: Option<Job> = match &mut live.backend {
                Backend::Own(own) => Some(own.driver.begin(place)),
                Backend::Gpu(on) => Some(on.driver.begin(place)),
                #[cfg(feature = "jolt")]
                Backend::Jolt(_) => None,
            };

            // A jump (a teleport, a respawn): the cloth goes along as it hangs, at rest.
            let hard = live.reset;
            let mut jumped = hard;
            if let Some((last_place, last_turn)) = live.last_root
                && !hard
            {
                let step = place - last_place;
                if step.length() > (40.0 * dt).max(1.0) {
                    let turned = turn * last_turn.inverse();
                    for p in &mut live.positions {
                        *p = (place + turned * (Vec3::from_array(*p) - last_place)).to_array();
                    }
                    match &mut live.backend {
                        #[cfg(feature = "jolt")]
                        Backend::Jolt(body) => {
                            if let Some(physics) = &mut physics {
                                physics.set_positions(body, &live.positions);
                            }
                        }
                        Backend::Own(own) => {
                            if let Some(job) = &mut job {
                                own.driver.jump(job, (last_place, last_turn), (place, turn));
                            }
                        }
                        Backend::Gpu(on) => {
                            if let Some(job) = &mut job {
                                on.driver.jump(job, (last_place, last_turn), (place, turn));
                            }
                            // It is drawn as it was, moved along, until a step from after the
                            // jump comes back.
                            on.sent.clear();
                            on.from = on.cloth.steps + 1;
                            live.root_at_step = place;
                            for &i in &live.near_held {
                                live.skin_at_step[i as usize] = place + turned * (live.skin_at_step[i as usize] - last_place);
                            }
                        }
                    }
                    live.velocities.fill([0.0; 3]);
                    jumped = true;
                } else if live.def.inherit_motion > 0.0 && step.length_squared() > 0.0 {
                    let along = step * live.def.inherit_motion;
                    if !late {
                        for (p, weight) in live.positions.iter_mut().zip(&live.model.inv_mass) {
                            if *weight > 0.0 {
                                *p = (Vec3::from_array(*p) + along).to_array();
                            }
                        }
                    }
                    match &mut live.backend {
                        #[cfg(feature = "jolt")]
                        Backend::Jolt(body) => {
                            if let Some(physics) = &mut physics {
                                physics.carry(body, &live.positions);
                            }
                        }
                        Backend::Own(_) | Backend::Gpu(_) => {
                            if let Some(job) = &mut job {
                                job.carry = along;
                            }
                        }
                    }
                }
            }
            // How fast its wearer moves (nothing across a jump).
            let wearer_velocity = match live.last_root {
                Some((last_place, _)) if !jumped => (place - last_place) / dt,
                _ => Vec3::ZERO,
            };
            live.last_root = Some((place, turn));
            if !late {
                live.root_at_step = place;
            }

            #[cfg(feature = "jolt")]
            if let (Backend::Jolt(body), Some(physics)) = (&live.backend, &mut physics) {
                physics.skin(body, &joints, hard);
                if jumped && !hard {
                    // Jolt moves held vertices from where the joints were to where they are over
                    // a step: after a jump they were here already.
                    physics.skin(body, &joints, false);
                }
            }
            if hard {
                live.velocities.fill([0.0; 3]);
            }
            live.reset = false;

            // What the file and the game say now.
            let changed = cloth.enabled != live.enabled || def_now.is_some_and(|d| d != (live.def.iterations, live.def.damping, live.def.gravity));
            if changed {
                if let Some((iterations, damping, gravity)) = def_now {
                    (live.def.iterations, live.def.damping, live.def.gravity) = (iterations, damping, gravity);
                }
                live.enabled = cloth.enabled;
            }

            // Where the joints put the particles (the frame's drawing shows how the animation
            // moved on from here near held ones).
            for (matrix, inverse) in joints.iter_mut().zip(&live.inv_binds) {
                *matrix *= *inverse;
            }
            let mut sent = Sent { step: 0, origin: job.as_ref().map_or(Vec3::ZERO, |job| job.origin), root: place, skin: Vec::new(), colliders: Vec::new() };
            for &i in &live.near_held {
                let at = skinned_place(&live.model, &joints, i as usize);
                if late {
                    sent.skin.push(at);
                } else {
                    live.skin_at_step[i as usize] = at;
                }
            }
            match (&mut live.backend, &mut job) {
                (Backend::Own(own), Some(job)) => own.driver.skin(job, &live.model, &own.solver.constraints, &joints, !live.enabled, hard, jumped),
                (Backend::Gpu(on), Some(job)) => on.driver.skin(job, &live.model, &on.constraints, &joints, !live.enabled, hard, jumped),
                _ => {}
            }

            for collider in &mut live.colliders {
                let (joint_place, joint_turn) = transforms.get(collider.joint).map_or((place, turn), |t| {
                    let (_, r, p) = (carried * t.affine()).to_scale_rotation_translation();
                    (p, r)
                });
                collider.at = (joint_place + joint_turn * collider.offset, joint_turn * collider.rotation);
                #[cfg(feature = "jolt")]
                if let (Some(handle), Some(physics)) = (&collider.handle, &mut physics) {
                    physics.move_collider(handle, collider.at.0, collider.at.1, jumped);
                }
                if let Some(job) = &mut job {
                    job.colliders.push(Pose { shape: collider.shape, place: collider.at.0 - job.origin, turn: collider.at.1 });
                }
                if late {
                    sent.colliders.push(collider.at);
                }
            }

            #[cfg(feature = "jolt")]
            if changed && let (Backend::Jolt(body), Some(physics)) = (&live.backend, &mut physics) {
                physics.set(body, live.def.iterations, live.def.damping, live.def.gravity, if live.enabled { 1.0 } else { 0.0 });
            }

            let air = live.enabled && (live.def.wind.drag > 0.0 || live.def.wind.lift > 0.0);
            let settle = if live.enabled { live.def.settle } else { 0.0 };
            let self_distance = live.self_distance();
            if let Some(job) = &mut job {
                job.dt = dt;
                job.iterations = live.def.iterations;
                job.gravity = gravity * live.def.gravity;
                job.damping = live.def.damping;
                job.friction = live.def.friction;
                job.thickness = live.def.thickness;
                job.air = air.then(|| Air { wind: wind.clone(), time: time.elapsed_secs(), drag: live.def.wind.drag, lift: live.def.wind.lift });
                job.settle = settle;
                job.wearer_velocity = wearer_velocity;
                // Held on its animation, it lies where that puts it, in itself or not.
                job.self_distance = if live.enabled { self_distance } else { 0.0 };
            }
            match &mut live.backend {
                #[cfg(feature = "jolt")]
                Backend::Jolt(body) => {
                    if air {
                        super::wind::push(&wind, time.elapsed_secs(), dt, live.def.wind.drag, live.def.wind.lift, &live.model.faces, &live.model.inv_mass, &live.positions, &mut live.velocities);
                    }
                    if settle > 0.0 {
                        super::wind::settle(settle, dt, wearer_velocity, &live.model.inv_mass, &mut live.velocities);
                    }
                    if (air || settle > 0.0)
                        && let Some(physics) = &mut physics
                    {
                        physics.set_velocities(body, &live.velocities);
                    }
                }
                Backend::Own(own) => {
                    if let Some(job) = &job {
                        own.solver.run(job);
                    }
                }
                Backend::Gpu(on) => {
                    if let (Some(job), Some(gpu)) = (&job, &gpu) {
                        gpu.run(&mut on.cloth, job);
                        sent.step = on.cloth.steps;
                        on.sent.push_back(sent);
                        // Steps that never come back (the graphics card fell behind) are let go.
                        while on.sent.len() > 16 {
                            on.sent.pop_front();
                        }
                    }
                }
            }
        }
    }

    /// What a cloth reports after `steps` more steps: how stretched it is, how fast it
    /// moves, whether it has settled and how much of it is inside its body shapes (`poses`).
    fn report(live: &mut Live, status: &mut ClothStatus, places: &[Vec3], poses: Option<&[(Vec3, Quat)]>, steps: u32, dt: f32) {
        live.steps += steps;
        let (stretch, mean_stretch) = live.model.stretch(places);
        // How fast it moves against its wearer, measured over a quarter of a second. (From
        // one step to the next a hanging cloth trembles by a fraction of a millimetre as
        // the solver holds it up; over the window that comes to nothing.)
        let root = live.root_at_step;
        if live.window.len() != places.len() {
            live.window.clear();
            live.window.extend(places.iter().map(|p| *p - root));
            live.window_steps = 0;
            live.speed = 0.0;
            live.calm_steps = 0;
        }
        live.window_steps += steps;
        if live.window_steps >= SPEED_STEPS {
            let mut moved = 0.0;
            let mut free = 0u32;
            for ((place, start), weight) in places.iter().zip(&mut live.window).zip(&live.model.inv_mass) {
                let now = *place - root;
                if *weight > 0.0 {
                    moved += now.distance(*start);
                    free += 1;
                }
                *start = now;
            }
            live.speed = moved / free.max(1) as f32 / (live.window_steps as f32 * dt);
            live.calm_steps = if live.speed < CALM_SPEED { live.calm_steps + live.window_steps } else { 0 };
            live.window_steps = 0;
        }
        let speed = live.speed;
        // Deeper in a body shape than the cloth's own thickness (or half a centimetre).
        let deep = -live.def.thickness.max(0.005);
        let mut inside = 0;
        for (place, weight) in places.iter().zip(&live.model.inv_mass) {
            if *weight <= 0.0 {
                continue;
            }
            let within = |shape: Shape, at: &(Vec3, Quat)| shape.distance(at.1.inverse() * (*place - at.0)) < deep;
            let hit = match poses {
                Some(poses) => live.colliders.iter().zip(poses).any(|(c, at)| within(c.shape, at)),
                None => live.colliders.iter().any(|c| within(c.shape, &c.at)),
            };
            if hit {
                inside += 1;
            }
        }
        let new = ClothStatus { stretch, mean_stretch, speed, settled: live.calm_steps >= CALM_STEPS, asleep: false, inside_body: inside, steps: live.steps, ..status.clone() };
        if *status != new {
            *status = new;
        }
    }

    /// After each physics step: reads every cloth back and works out what it reports.
    /// (Cloths on the graphics card come back later: see `collect`.)
    pub fn read(#[cfg(feature = "jolt")] physics: Option<ClothPhysics>, time: Res<Time>, mut cloths: Query<(&mut ClothRun, &mut ClothStatus)>, mut places: Local<Vec<Vec3>>) {
        #[cfg(feature = "jolt")]
        let dt = physics.as_ref().map_or(time.delta_secs(), |p| p.step_seconds());
        #[cfg(not(feature = "jolt"))]
        let dt = time.delta_secs();
        if dt <= 0.0 {
            return;
        }
        for (mut run, mut status) in &mut cloths {
            let Some(live) = run.live.as_deref_mut() else { continue };
            if live.asleep {
                // On its animation: nothing stretched, nothing moving against its wearer.
                if !status.asleep {
                    live.window.clear();
                    *status = ClothStatus { asleep: true, stretch: 0.0, mean_stretch: 0.0, speed: 0.0, settled: false, inside_body: 0, ..status.clone() };
                }
                continue;
            }
            match &live.backend {
                #[cfg(feature = "jolt")]
                Backend::Jolt(body) => {
                    let Some(physics) = &physics else { continue };
                    physics.read(body, &mut live.positions, &mut live.velocities);
                }
                Backend::Own(own) => {
                    let origin = own.solver.origin;
                    live.positions.clear();
                    live.positions.extend(own.solver.positions.iter().map(|p| (*p + origin).to_array()));
                    live.velocities.clear();
                    live.velocities.extend(own.solver.velocities.iter().map(|v| v.to_array()));
                }
                Backend::Gpu(_) => continue,
            }
            places.clear();
            places.extend(live.positions.iter().map(|p| Vec3::from_array(*p)));
            report(live, &mut status, &places, None, 1, dt);
        }
    }

    /// Every frame, before cloths are drawn: takes the steps that came back from the
    /// graphics card. A cloth there is drawn and measured a frame or two behind its
    /// simulation, against where its wearer and joints were at that step.
    pub fn collect(gpu: Option<Res<Gpu>>, fixed: Res<Time<Fixed>>, mut cloths: Query<(&mut ClothRun, &mut ClothStatus)>, mut places: Local<Vec<Vec3>>) {
        let Some(gpu) = gpu else { return };
        let dt = fixed.timestep().as_secs_f32();
        for (mut run, mut status) in &mut cloths {
            let Some(live) = run.live.as_deref_mut() else { continue };
            let Backend::Gpu(on) = &mut live.backend else { continue };
            let Some(step) = gpu.collect(&mut on.cloth, &mut places, false) else { continue };
            while on.sent.front().is_some_and(|sent| sent.step < step) {
                on.sent.pop_front();
            }
            if step < on.from || on.sent.front().is_none_or(|sent| sent.step != step) {
                continue;
            }
            let Some(sent) = on.sent.pop_front() else { continue };
            let origin = sent.origin;
            let steps = (step - on.seen) as u32;
            on.seen = step;
            for place in places.iter_mut() {
                *place += origin;
            }
            live.positions.clear();
            live.positions.extend(places.iter().map(|p| p.to_array()));
            live.root_at_step = sent.root;
            for (at, &i) in sent.skin.iter().zip(&live.near_held) {
                live.skin_at_step[i as usize] = *at;
            }
            report(live, &mut status, &places, Some(&sent.colliders), steps, dt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Solver;
    use super::run::{AUTO_GPU_PARTICLES, AUTO_GPU_SELF_PARTICLES, Which, choose};

    #[test]
    fn a_files_solver_comes_to_what_the_game_can_run() {
        let big = AUTO_GPU_PARTICLES;
        // (asked, particles, wants the game's bodies, the game is on Jolt, a graphics card)
        #[cfg(feature = "jolt")]
        let on_jolt = Which::Jolt;
        #[cfg(not(feature = "jolt"))]
        let on_jolt = Which::Own;
        assert_eq!(choose(Solver::Cpu, big, true, false, true, true), on_jolt);
        assert_eq!(choose(Solver::Cpu, big, true, false, false, true), Which::Own);
        assert_eq!(choose(Solver::Gpu, 10, true, false, true, true), Which::Gpu);
        // No graphics card to compute on (or a run without a window): the same solver on the CPU.
        assert_eq!(choose(Solver::Gpu, big, true, false, true, false), Which::Own);
        // Auto: the graphics card for big cloths that give nothing up by it.
        assert_eq!(choose(Solver::Auto, big - 1, false, false, false, true), Which::Own);
        assert_eq!(choose(Solver::Auto, big, false, false, false, true), Which::Gpu);
        assert_eq!(choose(Solver::Auto, big, true, false, false, true), Which::Gpu);
        assert_eq!(choose(Solver::Auto, big, false, false, true, true), Which::Gpu);
        assert_eq!(choose(Solver::Auto, big, true, false, true, true), on_jolt);
        assert_eq!(choose(Solver::Auto, big, false, false, false, false), Which::Own);
        // A cloth that keeps off itself: never Jolt's (it can't), and the graphics card sooner.
        let big = AUTO_GPU_SELF_PARTICLES;
        assert_eq!(choose(Solver::Cpu, 10, true, true, true, true), Which::Own);
        assert_eq!(choose(Solver::Auto, big - 1, true, true, true, true), Which::Own);
        assert_eq!(choose(Solver::Auto, big, true, true, true, true), Which::Gpu);
        assert_eq!(choose(Solver::Auto, big, true, true, true, false), Which::Own);
    }
}
