//! Characters dressed on the Zetta 3D platform: their garments' cloth, moved by Zetta's own solver
//! (ported from the platform's outfit loader: `rig.rs`, `sim.rs`, `draw.rs`), so a garment moves in
//! a game the way it moved in the Studio.
//!
//! **Nothing to set up.** `z3d zetta import` puts the outfit config into the model's GLB (its scene's
//! extras, `zettaOutfit`), and a model spawned with one has its cloth running as soon as it appears,
//! whatever spawned it. A model whose GLB doesn't carry it can be given the config file:
//!
//! ```text
//! #Witch
//! WorldAssetRoot("models/witch.glb#Scene0")
//! Outfit { file: "models/witch.outfit.json" }
//! ```
//!
//! and `Outfit { enabled: false }` on an entity turns the cloth off for the models under it (they're
//! then drawn as their GLB skins them).
//!
//! **How closely the cloth meets the skin** is [`SkinContact`]: on its own (all of it on a computer,
//! lighter on a phone) unless an `Outfit` above says, or the game does (the `SkinContact` resource). It
//! can be changed while the game runs: the cloth is then made again.
//!
//! How it runs: each cloth garment gets a few hundred handles spread over it (`rig.rs`); every frame,
//! after the animation has posed the body, the handles are given where the bones carry them and the
//! solids (the config's hulls and capsules, on their bones) and stepped by the solver (`sim.rs`), which
//! also keeps the cloth on the body's side of the arms and hands (`arms.rs`, read off the skeleton), and
//! the garment's mesh is redrawn on the triangles of its handles (`draw.rs`). Its own vertices are
//! never simulated, so nothing in it can tear.
//!
//! The solids are only round the body. What the cloth lies on is the body's real skin (`skin.rs`, found
//! by `worn_on.rs`), moved by the bones as it's drawn: the handles are kept out of it, and then the
//! points about to be drawn (`cover.rs`), so a knee doesn't come through between two handles.

mod arms;
mod cells;
mod config;
mod cover;
mod draw;
mod faces;
mod layers;
mod rig;
mod sim;
mod skin;
mod worn_on;

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::camera::primitives::Aabb;
use bevy::gltf::GltfSceneExtras;
use bevy::math::DMat4;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::mesh::{MeshVertexAttribute, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::VertexFormat;
use bevy::transform::TransformSystems;

pub use config::OutfitConfig;
use arms::{ClothArms, Nodes, PROBE, UnderArms};
use cover::ClothCover;
use rig::{CARRIED, ClothRig, NEAR};
use sim::{ClothFeel, Solid, XpbdSim};
use skin::{Carrier, ClothTies};
use worn_on::{Bound, Met, worn_on};

/// A garment's painted cloth freedom (`_CLOTH_FREEDOM` in the GLB): how far each vertex may swing,
/// 0 (held) to 1 (not painted: the garment's own pins decide).
pub const ATTRIBUTE_CLOTH_FREEDOM: MeshVertexAttribute = MeshVertexAttribute::new("ClothFreedom", 0x5A_E77A_0001, VertexFormat::Float32);

/// The key an outfit config is kept under in a GLB's scene extras.
pub const EXTRAS_KEY: &str = "zettaOutfit";

/// How far apart a garment's handles are (metres), and how many one has at most.
const SPACING: f64 = 0.036;
const HANDLES_MOST: usize = 640;
/// Flat sides each solid's shape is cut with.
const SIDES: usize = 64;
/// A handle is kept out of skin it was made no further than this from (metres), and under what lies over
/// the garment within the second of it.
const SKIN_WITHIN: f64 = 0.3;
const OVER_WITHIN: f64 = 0.06;
/// Cloth this much an arm's is its sleeve, and lies on it.
const SLEEVE: f32 = 0.2;
/// On a phone the skin under the cloth is known by points this much further apart.
const LIGHT_SKIN: f64 = 1.4;

/// How closely an outfit's cloth meets the skin under it. As a resource, the whole game's choice; on an
/// [`Outfit`], that character's.
#[derive(Resource, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
pub enum SkinContact {
    /// On an `Outfit`, as the game has it; for the game, `Light` on a phone or a tablet and `Full`
    /// everywhere else.
    #[default]
    Automatic,
    /// The cloth lies on the body's real skin, and every point of it that's drawn is kept outside.
    Full,
    /// The same with fewer points and every second frame: about half the work.
    Light,
    /// Only the outfit's own simple shapes round the body. The cheapest; skin shows through now and
    /// then.
    Off,
}

/// Whether this is a phone or a tablet.
fn by_finger() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        static FINGER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *FINGER.get_or_init(|| js_sys::eval("matchMedia('(pointer: coarse)').matches").is_ok_and(|v| v.as_bool() == Some(true)))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(any(target_os = "android", target_os = "ios"))
    }
}

/// How the cloth of the model at `entity` meets the skin: never `Automatic`.
fn contact_of(world: &World, entity: Entity) -> SkinContact {
    let mut at = Some(entity);
    while let Some(e) = at {
        match world.get::<Outfit>(e).map(|o| o.skin_contact) {
            None | Some(SkinContact::Automatic) => at = world.get::<ChildOf>(e).map(ChildOf::parent),
            Some(contact) => return contact,
        }
    }
    match world.get_resource::<SkinContact>() {
        None | Some(SkinContact::Automatic) if by_finger() => SkinContact::Light,
        None | Some(SkinContact::Automatic) => SkinContact::Full,
        Some(contact) => *contact,
    }
}

/// Gives the models under this entity a Zetta outfit config from a file, or (`enabled: false`)
/// turns their cloth off. Not needed for a model `z3d zetta import` brought in: its GLB carries its
/// outfit.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default)]
pub struct Outfit {
    /// The outfit config, in assets/ (`models/witch.outfit.json`); empty: the one in the GLB.
    pub file: String,
    /// Whether the cloth runs.
    pub enabled: bool,
    /// How closely the cloth meets the skin under it.
    pub skin_contact: SkinContact,
}

impl Default for Outfit {
    fn default() -> Self {
        Outfit { file: String::new(), enabled: true, skin_contact: SkinContact::Automatic }
    }
}

/// How a model's outfit is doing, on the model's root (what `z3d query "OutfitStatus"` shows).
#[derive(Component, Reflect, Clone, Debug, Default)]
#[reflect(Component, Default)]
pub struct OutfitStatus {
    /// "starting", "running", "off" (nothing in it is free cloth) or "failed".
    pub state: String,
    /// Why it failed.
    pub error: String,
    /// Garments that are cloth, and meshes of theirs simulated.
    pub garments: u32,
    pub meshes: u32,
    /// Handles in all, those held to the body, and those free.
    pub handles: u32,
    pub held: u32,
    /// Vertices drawn on the triangles of handles, of all the garments' vertices.
    pub tied: u32,
    pub vertices: u32,
    /// Solids (hulls and capsules on bones) the cloth stays out of.
    pub solids: u32,
    /// Scene units in a metre, as the outfit reads them.
    pub metre: f32,
    /// How the cloth meets the skin (`Full`, `Light` or `Off`), and the points that skin is known by.
    pub skin_contact: SkinContact,
    pub skin: u32,
}

/// An outfit config file in assets/.
#[derive(Asset, TypePath, Debug)]
pub struct OutfitFile(pub serde_json::Value);

#[derive(Default, TypePath)]
struct OutfitFileLoader;

impl AssetLoader for OutfitFileLoader {
    type Asset = OutfitFile;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), _: &mut LoadContext<'_>) -> Result<OutfitFile, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        serde_json::from_slice(&bytes).map(OutfitFile).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    fn extensions(&self) -> &[&str] {
        &["outfit.json"]
    }
}

pub struct OutfitPlugin;

impl Plugin for OutfitPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<Outfit>()
            .register_type::<OutfitStatus>()
            .register_type::<SkinContact>()
            .init_resource::<SkinContact>()
            .init_asset::<OutfitFile>()
            .init_asset_loader::<OutfitFileLoader>()
            .add_systems(PostUpdate, (find_outfits, start_outfits, step_outfits).chain().after(TransformSystems::Propagate));
    }
}

/// A model's outfit: its config, and its cloth once it runs.
#[derive(Component)]
struct OutfitRun {
    config: OutfitConfig,
    live: Option<Live>,
    tried: bool,
}

/// Marks an entity already looked at for an outfit.
#[derive(Component)]
struct OutfitChecked;

/// An `Outfit { file }` waiting for its file.
#[derive(Component)]
struct OutfitLoading(Handle<OutfitFile>);

struct Live {
    solid_bones: Vec<Entity>,
    solids_now: Vec<f32>,
    parts: Vec<LivePart>,
    ground: Option<f64>,
    /// The model's nodes, as `arms` numbers them, and the arms of each garment's skeleton.
    entities: Vec<Entity>,
    nodes: Nodes,
    arms: Vec<BodyArms>,
    /// The body's skeletons, for its skin.
    skeletons: Vec<BodySkeleton>,
    contact: SkinContact,
}

/// A skeleton that moves some of the body's skin: from the space a garment was bound in to the scene.
struct BodySkeleton {
    joints: Vec<Entity>,
    inverse: Vec<Mat4>,
    matrices: Vec<f32>,
}

/// What moves a mesh the cloth's skin was read from: one of the live `skeletons`, or it's one of the
/// live `parts`, drawn before this one.
#[derive(Clone, Copy)]
enum From {
    Skeleton(usize),
    Part(usize),
}

/// One skeleton's arms, and where their probes are this frame.
struct BodyArms {
    arms: ClothArms,
    now: Vec<f32>,
}

struct LivePart {
    entity: Entity,
    mesh: Handle<Mesh>,
    /// What it was before its cloth was made, to put back.
    skinned: SkinnedMesh,
    whole: Handle<Mesh>,
    joints: Vec<Entity>,
    inverse: Vec<Mat4>,
    rig: ClothRig,
    sim: XpbdSim,
    used: Vec<u16>,
    points: Vec<f32>,
    normals: Option<Vec<[f32; 3]>>,
    tangents: Option<Vec<[f32; 4]>>,
    smooth: Option<draw::SmoothDraw>,
    /// Each frame: the skeleton's matrices (rig space to the scene), its bones' turns, where the bones
    /// carry each handle and how they've turned it, and each handle's matrix.
    matrices: Vec<f32>,
    bone_turn: Vec<f32>,
    base: Vec<f32>,
    carried_turn: Vec<f32>,
    handle_matrices: Vec<f32>,
    scale: f64,
    /// Which of the live `arms` this cloth is kept on the body's side of.
    arms: Option<usize>,
    /// What moves each surface the cloth is kept out of (`XpbdSim::surfaces`), and the last pass over
    /// what's drawn.
    skins: Vec<Vec<From>>,
    cover: Option<ClothCover>,
    /// Every point where it's drawn now, in the scene, and how its normal and tangent have turned.
    scene: Vec<f32>,
    turned: Vec<[[f64; 3]; 2]>,
    /// The normals again, where another garment is worn over this one.
    met: bool,
    scene_normal: Vec<f32>,
}

fn below(world: &World, entity: Entity) -> Vec<Entity> {
    // Depth first, in order: the first of a name is the one three.js's `getObjectByName` finds.
    let mut out = Vec::new();
    let mut stack = vec![entity];
    while let Some(e) = stack.pop() {
        out.push(e);
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter().rev());
        }
    }
    out
}

fn named(world: &World, under: &[Entity], name: &str) -> Option<Entity> {
    under.iter().copied().find(|e| world.get::<Name>(*e).is_some_and(|n| n.as_str() == name))
}

fn off_above(world: &World, entity: Entity) -> bool {
    let mut at = Some(entity);
    while let Some(e) = at {
        if world.get::<Outfit>(e).is_some_and(|o| !o.enabled) {
            return true;
        }
        at = world.get::<ChildOf>(e).map(ChildOf::parent);
    }
    false
}

/// Finds models with an outfit: in their GLB, or given by an `Outfit { file }`.
fn find_outfits(world: &mut World) {
    let extras: Vec<(Entity, String)> = world.query_filtered::<(Entity, &GltfSceneExtras), Without<OutfitChecked>>().iter(world).map(|(e, x)| (e, x.value.clone())).collect();
    let files: Vec<(Entity, String)> = world.query_filtered::<(Entity, &Outfit), Without<OutfitChecked>>().iter(world).filter(|(_, o)| o.enabled && !o.file.is_empty()).map(|(e, o)| (e, o.file.clone())).collect();
    for (entity, value) in extras {
        world.entity_mut(entity).insert(OutfitChecked);
        if !value.contains(EXTRAS_KEY) || off_above(world, entity) {
            continue;
        }
        // An `Outfit { file }` above gives its own.
        let mut up = world.get::<ChildOf>(entity).map(ChildOf::parent);
        let mut given = false;
        while let Some(e) = up {
            given |= world.get::<Outfit>(e).is_some_and(|o| !o.file.is_empty());
            up = world.get::<ChildOf>(e).map(ChildOf::parent);
        }
        if given {
            continue;
        }
        let parsed = serde_json::from_str::<serde_json::Value>(&value).map_err(|e| e.to_string()).and_then(|v| OutfitConfig::parse(&v[EXTRAS_KEY]));
        attach(world, entity, parsed);
    }
    for (entity, file) in files {
        world.entity_mut(entity).insert(OutfitChecked);
        let handle = world.resource::<AssetServer>().load::<OutfitFile>(file);
        world.entity_mut(entity).insert(OutfitLoading(handle));
    }
    // Files that have come in.
    let loading: Vec<(Entity, Handle<OutfitFile>)> = world.query::<(Entity, &OutfitLoading)>().iter(world).map(|(e, l)| (e, l.0.clone())).collect();
    for (entity, handle) in loading {
        let server = world.resource::<AssetServer>();
        if let Some(bevy::asset::LoadState::Failed(e)) = server.get_load_state(&handle) {
            world.entity_mut(entity).remove::<OutfitLoading>();
            attach(world, entity, Err(format!("couldn't read its outfit file: {e}")));
            continue;
        }
        let Some(file) = world.resource::<Assets<OutfitFile>>().get(&handle) else { continue };
        let parsed = OutfitConfig::parse(&file.0);
        world.entity_mut(entity).remove::<OutfitLoading>();
        attach(world, entity, parsed);
    }
}

fn attach(world: &mut World, entity: Entity, parsed: Result<OutfitConfig, String>) {
    match parsed {
        Ok(config) => {
            world.entity_mut(entity).insert((OutfitRun { config, live: None, tried: false }, OutfitStatus { state: "starting".into(), ..default() }));
        }
        Err(error) => {
            warn!("{}: its outfit can't be used: {error}", name_of(world, entity));
            world.entity_mut(entity).insert(OutfitStatus { state: "failed".into(), error, ..default() });
        }
    }
}

fn name_of(world: &World, entity: Entity) -> String {
    world.get::<Name>(entity).map_or_else(|| format!("{entity}"), |n| n.to_string())
}

/// Cloth whose skin contact was changed is taken off, to be made again.
fn change_contact(world: &mut World) {
    let mut runs = world.query::<(Entity, &OutfitRun)>();
    let changed: Vec<Entity> = runs.iter(world).filter(|(e, run)| run.live.as_ref().is_some_and(|live| live.contact != contact_of(world, *e))).map(|(e, _)| e).collect();
    for root in changed {
        let mut run = world.get_mut::<OutfitRun>(root).unwrap();
        run.tried = false;
        let Some(live) = run.live.take() else { continue };
        for part in live.parts {
            if let Ok(mut e) = world.get_entity_mut(part.entity) {
                e.insert((part.skinned, Mesh3d(part.whole)));
            }
        }
    }
}

fn start_outfits(world: &mut World) {
    change_contact(world);
    let waiting: Vec<Entity> = world.query::<(Entity, &OutfitRun)>().iter(world).filter(|(_, r)| !r.tried).map(|(e, _)| e).collect();
    for root in waiting {
        let config = world.get::<OutfitRun>(root).unwrap().config.clone();
        match build(world, root, &config) {
            Ok(None) => {}
            Ok(Some((live, status))) => {
                let mut e = world.entity_mut(root);
                e.insert(status);
                let mut run = e.get_mut::<OutfitRun>().unwrap();
                run.live = live;
                run.tried = true;
            }
            Err(error) => {
                warn!("{}: its outfit's cloth can't run: {error}", name_of(world, root));
                let mut e = world.entity_mut(root);
                e.insert(OutfitStatus { state: "failed".into(), error, ..default() });
                e.get_mut::<OutfitRun>().unwrap().tried = true;
            }
        }
    }
}

/// The world scale of a matrix (column-major) that is a turn and one scale.
fn scale_of(m: &Mat4) -> f64 {
    sim::scale_of(&m.to_cols_array())
}

/// The turn of a matrix that is a turn and one scale, as a quaternion into `out`; returns the scale.
fn turn_of(m: &[f32], out: &mut [f32]) -> f64 {
    let scale = sim::scale_of(m);
    let s = if scale > 1e-20 { 1.0 / scale } else { 0.0 };
    let e = |i: usize| m[i] as f64 * s;
    let (m11, m21, m31, m12, m22, m32, m13, m23, m33) = (e(0), e(1), e(2), e(4), e(5), e(6), e(8), e(9), e(10));
    let trace = m11 + m22 + m33;
    let (x, y, z, w);
    if trace > 0.0 {
        let k = 0.5 / (trace + 1.0).sqrt();
        w = 0.25 / k;
        x = (m32 - m23) * k;
        y = (m13 - m31) * k;
        z = (m21 - m12) * k;
    } else if m11 > m22 && m11 > m33 {
        let k = 2.0 * (1.0 + m11 - m22 - m33).sqrt();
        w = (m32 - m23) / k;
        x = 0.25 * k;
        y = (m12 + m21) / k;
        z = (m13 + m31) / k;
    } else if m22 > m33 {
        let k = 2.0 * (1.0 + m22 - m11 - m33).sqrt();
        w = (m13 - m31) / k;
        x = (m12 + m21) / k;
        y = 0.25 * k;
        z = (m23 + m32) / k;
    } else {
        let k = 2.0 * (1.0 + m33 - m11 - m22).sqrt();
        w = (m21 - m12) / k;
        x = (m13 + m31) / k;
        y = (m23 + m32) / k;
        z = 0.25 * k;
    }
    let mut size = (x * x + y * y + z * z + w * w).sqrt();
    if size == 0.0 || !size.is_finite() {
        size = 1.0;
    }
    out[0] = (x / size) as f32;
    out[1] = (y / size) as f32;
    out[2] = (z / size) as f32;
    out[3] = (w / size) as f32;
    scale
}

/// Bones taken for the trunk by their names, when the config doesn't list them.
fn trunk_by_name(name: &str) -> bool {
    let n = name.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| n.contains(w));
    any(&["hips", "pelvis", "spine", "chest", "torso", "waist", "neck", "head", "root"])
        && !any(&["arm", "leg", "hand", "foot", "toe", "finger", "thumb", "thigh", "calf", "shin", "knee", "elbow", "wrist", "ankle", "shoulder", "clavicle"])
}

/// What each joint of a skin is part of: 0 the trunk, and for any other the number of the limb
/// (all of one chain that hangs off the trunk), by the joint it begins at.
fn carriers_of(world: &World, joints: &[Entity], trunk: &[u8]) -> Vec<u16> {
    let at = |e: Entity| joints.iter().position(|j| *j == e);
    joints
        .iter()
        .enumerate()
        .map(|(n, joint)| {
            if trunk[n] != 0 {
                return 0;
            }
            let mut top = n;
            let mut up = world.get::<ChildOf>(*joint).map(ChildOf::parent);
            while let Some(parent) = up {
                match at(parent) {
                    Some(above) if trunk[above] == 0 => top = above,
                    _ => break,
                }
                up = world.get::<ChildOf>(parent).map(ChildOf::parent);
            }
            (top + 1) as u16
        })
        .collect()
}

/// A garment mesh as it was bound (rig space: the mesh's own), and its handles when it's cloth with
/// something free on it.
struct Worn {
    entity: Entity,
    handle: Handle<Mesh>,
    skinned: SkinnedMesh,
    joints: Vec<Entity>,
    inverse: Vec<Mat4>,
    bound: Bound,
    unit: f64,
    rig: Option<ClothRig>,
    freedom: Option<Vec<f32>>,
    tangents: Option<Vec<[f32; 4]>>,
    morphs: bool,
}

fn global(world: &World, e: Entity) -> Mat4 {
    world.get::<GlobalTransform>(e).map_or(Mat4::IDENTITY, GlobalTransform::to_matrix)
}

/// Builds the cloth for an outfit over its model. `Ok(None)`: its meshes aren't in yet.
#[allow(clippy::type_complexity)]
fn build(world: &mut World, root: Entity, config: &OutfitConfig) -> Result<Option<(Option<Live>, OutfitStatus)>, String> {
    let cloth_garments: Vec<&config::Garment> = config.cloths().collect();
    let mut status = OutfitStatus { garments: cloth_garments.len() as u32, ..default() };
    if cloth_garments.is_empty() {
        status.state = "off".into();
        return Ok(Some((None, status)));
    }
    let all = below(world, root);
    if !all.iter().any(|e| world.get::<SkinnedMesh>(*e).is_some()) {
        return Ok(None);
    }
    let root_global = world.get::<GlobalTransform>(root).copied().unwrap_or_default();
    let (root_scale3, _, root_at) = root_global.to_scale_rotation_translation();
    let root_scale = if root_scale3.x != 0.0 { root_scale3.x as f64 } else { 1.0 };
    let root_up = if root_scale3.y != 0.0 { root_scale3.y as f64 } else { 1.0 };
    let metre = root_scale / config.meters_per_unit;
    status.metre = metre as f32;

    // THE SOLIDS: each bone's hull, and a capsule only for a bone with no hull; the small first.
    let directions = sim::solid_directions(SIDES);
    let hulled: std::collections::HashSet<&str> = config.colliders.iter().filter(|c| matches!(c, config::Collider::Hull { .. })).map(|c| c.bone()).collect();
    let mut found: Vec<(Entity, Solid, f64)> = Vec::new();
    for collider in &config.colliders {
        if matches!(collider, config::Collider::Capsule { .. }) && hulled.contains(collider.bone()) {
            continue;
        }
        let Some(bone) = named(world, &all, collider.bone()) else { continue };
        let shape = match collider {
            config::Collider::Hull { points, .. } => sim::solid_from_points(&points.iter().flatten().copied().collect::<Vec<f64>>(), &directions, 0.0),
            config::Collider::Capsule { start, end, radius, .. } => sim::solid_from_capsule(*start, *end, *radius, &directions),
        };
        let size = shape.radius * scale_of(&global(world, bone));
        found.push((bone, shape, size));
    }
    found.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
    let solid_bones: Vec<Entity> = found.iter().map(|f| f.0).collect();
    let shapes: Vec<Solid> = found.into_iter().map(|f| f.1).collect();
    status.solids = shapes.len() as u32;

    let trunk_names: Option<std::collections::HashSet<&str>> = config.trunk.as_ref().map(|t| t.iter().map(String::as_str).collect());
    let of_trunk = |name: &str| trunk_names.as_ref().map_or_else(|| trunk_by_name(name), |t| t.contains(name));

    // WHAT IS WORN: every cloth garment's meshes, and those of the garments one is worn over.
    let under: std::collections::HashSet<&str> = cloth_garments.iter().flat_map(|g| g.over.iter().map(String::as_str)).collect();
    let mut worn: std::collections::HashMap<String, Vec<Worn>> = std::collections::HashMap::new();
    let mut hung: std::collections::HashMap<String, Vec<Entity>> = std::collections::HashMap::new();
    let meshes = world.resource::<Assets<Mesh>>();
    let binds = world.resource::<Assets<SkinnedMeshInverseBindposes>>();
    for garment in &config.garments {
        let is_cloth = cloth_garments.iter().any(|g| std::ptr::eq(*g, garment));
        if !is_cloth && !under.contains(garment.mesh.as_str()) {
            continue;
        }
        let node = named(world, &all, &garment.mesh);
        if !is_cloth {
            let plain = node.map(|n| below(world, n).into_iter().filter(|e| world.get::<Mesh3d>(*e).is_some() && world.get::<SkinnedMesh>(*e).is_none()).collect()).unwrap_or_default();
            hung.insert(garment.mesh.clone(), plain);
        }
        // Each part by its own name; a part split into several meshes keeps its pins on the first.
        let mut list: Vec<(Entity, &[u32])> = Vec::new();
        for part in &garment.parts {
            let Some(part_node) = named(world, &all, &part.mesh) else { continue };
            let mut first = true;
            for e in below(world, part_node) {
                if world.get::<SkinnedMesh>(e).is_none() || list.iter().any(|(s, _)| *s == e) {
                    continue;
                }
                list.push((e, if first { &part.pinned } else { &[] }));
                first = false;
            }
        }
        if let Some(node) = node {
            for e in below(world, node) {
                if world.get::<SkinnedMesh>(e).is_some() && !list.iter().any(|(s, _)| *s == e) {
                    list.push((e, &[]));
                }
            }
        }
        let mut out = Vec::new();
        for (entity, pins) in list {
            let Some(handle) = world.get::<Mesh3d>(entity).map(|m| m.0.clone()) else { continue };
            let Some(mesh) = meshes.get(&handle) else { return Ok(None) };
            let skin = world.get::<SkinnedMesh>(entity).unwrap().clone();
            let Some(inverse) = binds.get(&skin.inverse_bindposes) else { return Ok(None) };
            let inverse: Vec<Mat4> = (0..skin.joints.len()).map(|k| inverse.get(k).copied().unwrap_or(Mat4::IDENTITY)).collect();
            let Some(bound) = Bound::read(mesh) else { continue };
            let total = bound.points.len() / 3;
            // Scene units in one of the garment's own: what its bones scale it by, as they stand.
            let b = bound.lead(0);
            let matrix = skin.joints.get(b).map_or(Mat4::IDENTITY, |j| global(world, *j) * inverse.get(b).copied().unwrap_or(Mat4::IDENTITY));
            let unit = match scale_of(&matrix) {
                u if u > 0.0 && u.is_finite() => u,
                _ => 1.0,
            };
            let freedom = match mesh.attribute(ATTRIBUTE_CLOTH_FREEDOM) {
                Some(VertexAttributeValues::Float32(v)) => Some(v.iter().map(|f| f.clamp(0.0, 1.0)).collect::<Vec<f32>>()),
                _ => None,
            };
            let mut rig = None;
            if is_cloth {
                let mut pinned = vec![0u8; total];
                for &i in pins {
                    if (i as usize) < total {
                        pinned[i as usize] = 1;
                    }
                }
                // Painted: the brush has the last word.
                if let Some(freedom) = &freedom {
                    for i in 0..total.min(freedom.len()) {
                        pinned[i] = u8::from(sim::held_point(Some(freedom[i]), pinned[i] == 1));
                    }
                }
                let trunk: Vec<u8> = skin.joints.iter().map(|j| u8::from(world.get::<Name>(*j).is_some_and(|n| of_trunk(n.as_str())))).collect();
                let carrier = carriers_of(world, &skin.joints, &trunk);
                let built = rig::build(&rig::RigInput { points: &bound.points, skin_index: &bound.bones, skin_weight: &bound.shares, pinned: &pinned, spacing: (SPACING * metre) / unit, most: HANDLES_MOST, trunk: Some(&trunk), carrier: Some(&carrier) });
                // Nothing on it is free: it stays a skinned garment.
                if built.count >= 3 && built.held.contains(&0) {
                    rig = Some(built);
                }
            }
            out.push(Worn {
                entity,
                handle,
                joints: skin.joints.clone(),
                skinned: skin,
                inverse,
                bound,
                unit,
                rig,
                freedom,
                tangents: match mesh.attribute(Mesh::ATTRIBUTE_TANGENT) {
                    Some(VertexAttributeValues::Float32x4(v)) => Some(v.clone()),
                    _ => None,
                },
                morphs: mesh.morph_targets().is_some(),
            });
        }
        worn.insert(garment.mesh.clone(), out);
    }

    // A GARMENT WORN OVER ANOTHER STAYS OUT OF IT TOO: what the body holds of the one under is added
    // to the solid of the bone carrying each point most.
    let solid_of = |e: Entity| solid_bones.iter().position(|b| *b == e);
    let shapes_over = |names: &[String]| -> Vec<Solid> {
        let mut more: Vec<Vec<f64>> = vec![Vec::new(); shapes.len()];
        for name in names {
            for w in worn.get(name).map_or(&[][..], Vec::as_slice) {
                let mut into: std::collections::HashMap<usize, Option<(usize, Mat4)>> = std::collections::HashMap::new();
                for i in 0..w.bound.points.len() / 3 {
                    if let Some(rig) = &w.rig {
                        let held = (i * NEAR..i * NEAR + NEAR).all(|k| rig.weights[k] <= 0.0 || rig.held[rig.near[k] as usize] != 0);
                        if !held {
                            continue;
                        }
                    }
                    let lead = w.bound.lead(i);
                    let to = *into.entry(lead).or_insert_with(|| {
                        // A bone with no solid of its own: the nearest above it that has one.
                        let mut bone = w.joints.get(lead).copied();
                        while let Some(b) = bone {
                            if solid_of(b).is_some() {
                                break;
                            }
                            bone = world.get::<ChildOf>(b).map(ChildOf::parent);
                        }
                        let b = bone?;
                        let at = w.joints.iter().position(|j| *j == b)?;
                        Some((solid_of(b)?, w.inverse[at]))
                    });
                    let Some((solid, e)) = to else { continue };
                    let p = e.transform_point3(Vec3::from_slice(&w.bound.points[i * 3..i * 3 + 3]));
                    more[solid].extend([p.x as f64, p.y as f64, p.z as f64]);
                }
            }
            for &mesh_entity in hung.get(name).map_or(&[][..], Vec::as_slice) {
                let mut bone = world.get::<ChildOf>(mesh_entity).map(ChildOf::parent);
                while let Some(b) = bone {
                    if solid_of(b).is_some() {
                        break;
                    }
                    bone = world.get::<ChildOf>(b).map(ChildOf::parent);
                }
                let Some(b) = bone else { continue };
                let Some(handle) = world.get::<Mesh3d>(mesh_entity) else { continue };
                let Some(Some(VertexAttributeValues::Float32x3(positions))) = meshes.get(&handle.0).map(|m| m.attribute(Mesh::ATTRIBUTE_POSITION)) else { continue };
                let e = global(world, b).inverse() * global(world, mesh_entity);
                let list = &mut more[solid_of(b).unwrap()];
                for p in positions {
                    let p = e.transform_point3(Vec3::from_array(*p));
                    list.extend([p.x as f64, p.y as f64, p.z as f64]);
                }
            }
        }
        shapes.iter().enumerate().map(|(c, shape)| if more[c].is_empty() { shape.clone() } else { sim::solid_with(shape, &more[c]) }).collect()
    };

    // THE ARMS each garment's skeleton has (`arms.rs`), read once a skeleton.
    let node_of: std::collections::HashMap<Entity, usize> = all.iter().enumerate().map(|(n, e)| (*e, n)).collect();
    let nodes = {
        let mut bone = vec![false; all.len()];
        for joint in all.iter().filter_map(|e| world.get::<SkinnedMesh>(*e)).flat_map(|s| s.joints.iter()) {
            if let Some(n) = node_of.get(joint) {
                bone[*n] = true;
            }
        }
        let parents = all.iter().map(|e| world.get::<ChildOf>(*e).and_then(|p| node_of.get(&p.parent()).copied())).collect();
        Nodes::new(all.iter().map(|e| world.get::<Name>(*e).map_or("", |n| n.as_str())), parents, bone)
    };
    let place = |n: usize| global(world, all[n]).w_axis.truncate().to_array().map(f64::from);
    let mut body_arms: Vec<BodyArms> = Vec::new();
    let mut looked: Vec<(Vec<Entity>, Option<usize>)> = Vec::new();

    // THE BODY ITSELF, for its skin: the meshes the config names, or every skinned mesh that's no
    // garment's where one of those isn't there.
    let contact = contact_of(world, root);
    status.skin_contact = contact;
    let light = contact == SkinContact::Light;
    let mut skeletons: Vec<BodySkeleton> = Vec::new();
    let mut bodies: Vec<(Bound, Vec<Entity>, Vec<Mat4>)> = Vec::new();
    if contact != SkinContact::Off {
        let mut clothes: std::collections::HashSet<Entity> = worn.values().flatten().map(|w| w.entity).collect();
        clothes.extend(config.garments.iter().filter_map(|g| named(world, &all, &g.mesh)).flat_map(|node| below(world, node)));
        let bare = |e: &Entity| world.get::<SkinnedMesh>(*e).is_some() && !clothes.contains(e);
        let nodes: Vec<Entity> = config.body_meshes.iter().filter_map(|name| named(world, &all, name)).collect();
        let whose: std::collections::HashSet<Entity> = nodes.iter().flat_map(|node| below(world, *node)).filter(|e| bare(e)).collect();
        let every = nodes.len() < config.body_meshes.len() || whose.is_empty();
        for e in all.iter().filter(|e| bare(e) && (every || whose.contains(e))) {
            let Some(mesh) = world.get::<Mesh3d>(*e).map(|m| meshes.get(&m.0)) else { continue };
            let skin = world.get::<SkinnedMesh>(*e).unwrap();
            let (Some(mesh), Some(inverse)) = (mesh, binds.get(&skin.inverse_bindposes)) else { return Ok(None) };
            let Some(bound) = Bound::read(mesh) else { continue };
            bodies.push((bound, skin.joints.clone(), (0..skin.joints.len()).map(|k| inverse.get(k).copied().unwrap_or(Mat4::IDENTITY)).collect()));
        }
    }

    // THE CLOTHS.
    struct Made {
        worn_key: String,
        index: usize,
        sim: XpbdSim,
        arms: Option<usize>,
        skins: Vec<Vec<From>>,
        smooth: Option<draw::SmoothDraw>,
        met: bool,
    }
    let mut made: Vec<Made> = Vec::new();
    for garment in &cloth_garments {
        let solids = if garment.over.is_empty() { shapes.clone() } else { shapes_over(&garment.over) };
        let cloth = garment.cloth.as_ref().unwrap();
        for (index, w) in worn.get(&garment.mesh).map_or(&[][..], Vec::as_slice).iter().enumerate() {
            let Some(rig) = &w.rig else { continue };
            let feel = ClothFeel {
                metre,
                stiffness: cloth.stiffness,
                bending: cloth.bending,
                damping: cloth.damping,
                friction: cloth.friction,
                gravity: cloth.gravity,
                g: config.gravity,
                max_distance: cloth.max_distance * root_scale,
            };
            // The handles the arms stay outside of, by where the bones were as the garment was made.
            let joints: Vec<Option<usize>> = w.joints.iter().map(|j| node_of.get(j).copied()).collect();
            let known = looked.iter().find(|(j, _)| *j == w.joints).map(|(_, a)| *a);
            let known = known.unwrap_or_else(|| {
                let found = arms::find(&nodes, &joints, &place, metre).map(|arms| {
                    body_arms.push(BodyArms { now: vec![0.0; arms.count * PROBE], arms });
                    body_arms.len() - 1
                });
                looked.push((w.joints.clone(), found));
                found
            });
            let under = known.and_then(|a| {
                let rest_of = |n: usize| joints.iter().position(|j| *j == Some(n)).map(|at| w.inverse[at].as_dmat4().inverse().w_axis.truncate().to_array());
                let arms = &body_arms[a].arms;
                let under = arms.under(rig, &joints, &rest_of)?;
                let solids = solid_bones.iter().map(|b| u8::from(node_of.get(b).is_some_and(|b| arms.is_lower_arm(&nodes, *b)))).collect();
                Some(UnderArms { under, solids, count: arms.count })
            });
            let arms = known.filter(|_| under.is_some());

            // THE SKIN IT LIES ON, AND WHAT LIES ON IT. A robe isn't tied to the arms: they're outside it,
            // and have their own say (`arms.rs`); a sleeve is, to its own.
            let mut surfaces: Vec<ClothTies> = Vec::new();
            let mut skins: Vec<Vec<From>> = Vec::new();
            if contact != SkinContact::Off {
                let trunk: Vec<u8> = w.joints.iter().map(|j| u8::from(world.get::<Name>(*j).is_some_and(|n| of_trunk(n.as_str())))).collect();
                let limb = carriers_of(world, &w.joints, &trunk);
                let arm_limbs: std::collections::HashSet<u16> = known.map_or_else(Default::default, |a| joints.iter().zip(&limb).filter(|(j, _)| j.is_some_and(|j| body_arms[a].arms.is_upper_arm(j))).map(|(_, l)| *l).collect());
                let is_arm = |l: u16| arm_limbs.contains(&l);
                let sleeve: Vec<bool> = (0..rig.count).map(|n| (n * CARRIED..n * CARRIED + CARRIED).filter(|k| rig.shares[*k] > 0.0 && is_arm(limb[rig.bones[*k] as usize])).map(|k| rig.shares[k]).sum::<f32>() > SLEEVE).collect();
                let barred = |n: usize, l: u16| arms.is_some() && is_arm(l) && !sleeve[n];

                // What it meets, each with what moves it: the body, and the garments it's worn over (where
                // they were last drawn, for those that are cloth).
                let mut from: Vec<From> = Vec::new();
                let mut met = |bound, theirs: &[Entity], inverse: &[Mat4], part: Option<usize>| -> Option<Met> {
                    let (b, at) = theirs.iter().enumerate().find_map(|(b, j)| Some((b, w.joints.iter().position(|o| o == j)?)))?;
                    let into = w.inverse[at].as_dmat4().inverse() * inverse[b].as_dmat4();
                    let into = (!is_nothing(&into, metre / w.unit)).then_some(into);
                    let remap = theirs
                        .iter()
                        .map(|j| {
                            let name = world.get::<Name>(*j);
                            w.joints.iter().position(|o| o == j).or_else(|| w.joints.iter().position(|o| name.is_some() && world.get::<Name>(*o) == name)).unwrap_or(0)
                        })
                        .collect();
                    from.push(part.map_or_else(
                        || {
                            let back = into.map_or(Mat4::IDENTITY, |into| into.inverse().as_mat4());
                            let inverse: Vec<Mat4> = if into.is_some() { inverse.iter().map(|m| *m * back).collect() } else { inverse.to_vec() };
                            let known = skeletons.iter().position(|s| s.joints == theirs && s.inverse == inverse);
                            From::Skeleton(known.unwrap_or_else(|| {
                                skeletons.push(BodySkeleton { joints: theirs.to_vec(), matrices: vec![0.0; inverse.len() * 16], inverse });
                                skeletons.len() - 1
                            }))
                        },
                        From::Part,
                    ));
                    Some(Met { mesh: bound, remap, into, drawn: part.is_some() })
                };
                let body: Vec<Met> = bodies.iter().filter_map(|(bound, joints, inverse)| met(bound, joints, inverse, None)).collect();
                let mut unders: Vec<Met> = Vec::new();
                for name in &garment.over {
                    for (at, under) in worn.get(name).map_or(&[][..], Vec::as_slice).iter().enumerate() {
                        let part = made.iter().position(|m| m.worn_key == *name && m.index == at && m.smooth.is_some());
                        if under.rig.is_some() && part.is_none() {
                            continue;
                        }
                        unders.extend(met(&under.bound, &under.joints, &under.inverse, part));
                    }
                }
                let skeleton = worn_on::Skeleton {
                    places: w.inverse.iter().map(|m| m.as_dmat4().inverse().w_axis.truncate()).collect(),
                    next: w.joints.iter().map(|j| world.get::<Children>(*j).map_or_else(Vec::new, |c| c.iter().filter_map(|c| w.joints.iter().position(|j| *j == c)).collect())).collect(),
                    limb: &limb,
                    is_arm: &is_arm,
                };
                if let Some(on) = worn_on(&body, &w.bound, &unders, &skeleton, metre / w.unit, if light { LIGHT_SKIN } else { 1.0 }) {
                    if let Some((over, of)) = on.over {
                        surfaces.push(ClothTies::new(over, &rig.rest, (OVER_WITHIN * metre) / w.unit, &barred));
                        skins.push(of.iter().map(|b| from[*b]).collect());
                    }
                    surfaces.push(ClothTies::new(on.under, &rig.rest, (SKIN_WITHIN * metre) / w.unit, &barred));
                    skins.push(from.clone());
                }
                for part in from.iter().filter_map(|f| if let From::Part(p) = f { Some(*p) } else { None }) {
                    made[part].met = true;
                }
                status.skin += surfaces.iter().map(|ties| ties.skin.count as u32).sum::<u32>();
            }
            let mut sim = XpbdSim::new(rig, &feel, solids.clone(), w.unit, sim::handle_freedom(rig, w.freedom.as_deref()), under, surfaces);
            // Where each handle was fitted against each solid: both as the body was bound.
            let mut places = vec![0f32; rig.count * 3];
            let matrices: Vec<Mat4> = w.joints.iter().zip(&w.inverse).map(|(j, i)| global(world, *j) * *i).collect();
            for (c, bone) in solid_bones.iter().enumerate() {
                let at = w.joints.iter().position(|j| j == bone);
                // A solid on a bone this garment's skeleton doesn't have: as the two stand now.
                let into = at.map_or_else(|| global(world, *bone).inverse(), |at| w.inverse[at]);
                for n in 0..rig.count {
                    let mut p = Vec3::new(rig.rest[n * 3], rig.rest[n * 3 + 1], rig.rest[n * 3 + 2]);
                    if at.is_none() {
                        let mut s = Vec3::ZERO;
                        for k in n * CARRIED..n * CARRIED + CARRIED {
                            let share = rig.shares[k];
                            if share <= 0.0 {
                                continue;
                            }
                            s += share * matrices.get(rig.bones[k] as usize).copied().unwrap_or(Mat4::IDENTITY).transform_point3(p);
                        }
                        p = s;
                    }
                    let q = into.transform_point3(p);
                    places[n * 3..n * 3 + 3].copy_from_slice(&q.to_array());
                }
                sim.fit(c, &places);
            }
            let smooth = if w.morphs { None } else { draw::SmoothDraw::new(rig, &w.bound.points) };
            made.push(Made { worn_key: garment.mesh.clone(), index, sim, arms, skins, smooth, met: false });
        }
    }
    if made.is_empty() {
        status.state = "off".into();
        return Ok(Some((None, status)));
    }

    // THE COPY THAT IS DRAWN: the garment's own mesh with no skeleton, written each frame.
    let mut parts = Vec::new();
    for Made { worn_key, index, sim, arms, skins, smooth, met } in made {
        let w = worn.get_mut(&worn_key).unwrap().swap_remove_placeholder(index);
        let rig = w.rig.unwrap();
        let Bound { points, normals, index, .. } = w.bound;
        let cover = smooth.as_ref().and_then(|_| {
            let ties: Vec<&ClothTies> = sim.surfaces().collect();
            ClothCover::new(&rig, &points, index.as_deref(), &ties, metre / w.unit, if light { cover::LIGHT } else { cover::FULL })
        });
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let Some(mut copy) = meshes.get(&w.handle).cloned() else { return Err("one of its meshes is gone".into()) };
        copy.remove_attribute(Mesh::ATTRIBUTE_JOINT_INDEX);
        copy.remove_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT);
        let mesh = meshes.add(copy);
        world.entity_mut(w.entity).remove::<SkinnedMesh>().insert(Mesh3d(mesh.clone()));
        status.meshes += 1;
        status.handles += rig.count as u32;
        status.held += rig.held.iter().filter(|h| **h != 0).count() as u32;
        status.vertices += (points.len() / 3) as u32;
        status.tied += smooth.as_ref().map_or(0, |s| s.tied as u32);
        let used: Vec<u16> = {
            let mut seen = Vec::new();
            for k in 0..rig.shares.len() {
                if rig.shares[k] > 0.0 && !seen.contains(&rig.bones[k]) {
                    seen.push(rig.bones[k]);
                }
            }
            seen
        };
        let count = rig.count;
        let joints = w.joints.len();
        parts.push(LivePart {
            entity: w.entity,
            mesh,
            skinned: w.skinned,
            whole: w.handle,
            joints: w.joints,
            inverse: w.inverse,
            sim,
            used,
            scene: vec![0.0; points.len()],
            turned: vec![[[0.0; 3]; 2]; points.len() / 3],
            scene_normal: if met && normals.is_some() { vec![0.0; points.len()] } else { Vec::new() },
            met,
            skins,
            cover,
            points,
            normals,
            tangents: w.tangents,
            smooth,
            matrices: vec![0.0; joints * 16],
            bone_turn: vec![0.0; joints * 4],
            base: vec![0.0; count * 3],
            carried_turn: vec![0.0; count * 4],
            handle_matrices: vec![0.0; count * 16],
            scale: w.unit,
            rig,
            arms,
        });
    }
    status.state = "running".into();
    let ground = config.ground.map(|g| root_at.y as f64 + g * root_up);
    let mut live = Live { solids_now: vec![0.0; solid_bones.len() * 16], solid_bones, parts, ground, entities: all, nodes, arms: body_arms, skeletons, contact };
    let transforms = |e: Entity| global(world, e);
    carry(&mut live, &transforms);
    // One garment after another: one worn over another meets it where it has just been drawn.
    for n in 0..live.parts.len() {
        let (before, rest) = live.parts.split_at_mut(n);
        let part = &mut rest[0];
        pose_skins(part, before, &live.skeletons, true);
        if let Some(cover) = &mut part.cover {
            cover.forget();
        }
        part.sim.reset(&part.base, &live.solids_now, live.ground, part.arms.map(|a| &live.arms[a].now[..]));
        place_points(part, 0.0);
    }
    Ok(Some((Some(live), status)))
}

/// Whether a matrix leaves a space `size` units to the metre as it is.
fn is_nothing(matrix: &DMat4, size: f64) -> bool {
    let nothing = DMat4::IDENTITY.to_cols_array();
    matrix.to_cols_array().iter().zip(nothing).enumerate().all(|(i, (v, one))| (v - one).abs() < if (12..15).contains(&i) { 1e-4 * size } else { 1e-4 })
}

/// Takes the worn mesh at `index` out of the list, leaving a hollow one in its place so the other
/// indices stay put.
trait SwapOut {
    fn swap_remove_placeholder(&mut self, index: usize) -> Worn;
}

impl SwapOut for Vec<Worn> {
    fn swap_remove_placeholder(&mut self, index: usize) -> Worn {
        let hollow = Worn {
            entity: Entity::PLACEHOLDER,
            handle: Handle::default(),
            skinned: SkinnedMesh::default(),
            joints: Vec::new(),
            inverse: Vec::new(),
            bound: Bound { points: Vec::new(), bones: Vec::new(), shares: Vec::new(), normals: None, index: None },
            unit: 1.0,
            rig: None,
            freedom: None,
            tangents: None,
            morphs: false,
        };
        std::mem::replace(&mut self[index], hollow)
    }
}

/// Reads where the body's bones carry every handle now, and where the solids and the arms are.
fn carry(live: &mut Live, global: &dyn Fn(Entity) -> Mat4) {
    for (c, bone) in live.solid_bones.iter().enumerate() {
        live.solids_now[c * 16..c * 16 + 16].copy_from_slice(&global(*bone).to_cols_array());
    }
    let entities = &live.entities;
    for body in &mut live.arms {
        body.arms.read(&live.nodes, &|n| global(entities[n]).w_axis.truncate().to_array().map(f64::from), &mut body.now);
    }
    for skeleton in &mut live.skeletons {
        for (matrix, (joint, inverse)) in skeleton.matrices.chunks_exact_mut(16).zip(skeleton.joints.iter().zip(&skeleton.inverse)) {
            matrix.copy_from_slice(&(global(*joint) * *inverse).to_cols_array());
        }
    }
    for part in &mut live.parts {
        for (k, (joint, inverse)) in part.joints.iter().zip(&part.inverse).enumerate() {
            part.matrices[k * 16..k * 16 + 16].copy_from_slice(&(global(*joint) * *inverse).to_cols_array());
        }
        let e = &part.matrices;
        for (u, &bone) in part.used.iter().enumerate() {
            let b = bone as usize;
            if b * 16 + 16 > e.len() {
                continue;
            }
            let scale = turn_of(&e[b * 16..b * 16 + 16], &mut part.bone_turn[b * 4..b * 4 + 4]);
            if u == 0 {
                part.scale = if scale > 0.0 { scale } else { 1.0 };
            }
        }
        let rig = &part.rig;
        for n in 0..rig.count {
            let (rx, ry, rz) = (rig.rest[n * 3] as f64, rig.rest[n * 3 + 1] as f64, rig.rest[n * 3 + 2] as f64);
            let (mut x, mut y, mut z) = (0.0, 0.0, 0.0);
            let (mut qx, mut qy, mut qz, mut qw) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for k in n * CARRIED..n * CARRIED + CARRIED {
                let share = rig.shares[k] as f64;
                if share <= 0.0 {
                    continue;
                }
                let b = rig.bones[k] as usize * 16;
                if b + 16 > e.len() {
                    continue;
                }
                let m = |i: usize| e[b + i] as f64;
                x += share * (m(0) * rx + m(4) * ry + m(8) * rz + m(12));
                y += share * (m(1) * rx + m(5) * ry + m(9) * rz + m(13));
                z += share * (m(2) * rx + m(6) * ry + m(10) * rz + m(14));
                // The bones' turns, blended: each the same way round as those before it.
                let t = rig.bones[k] as usize * 4;
                let bt = |i: usize| part.bone_turn[t + i] as f64;
                let way = if qx * bt(0) + qy * bt(1) + qz * bt(2) + qw * bt(3) < 0.0 { -share } else { share };
                qx += way * bt(0);
                qy += way * bt(1);
                qz += way * bt(2);
                qw += way * bt(3);
            }
            let size = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
            if size > 1e-9 {
                qx /= size;
                qy /= size;
                qz /= size;
                qw /= size;
            } else {
                (qx, qy, qz, qw) = (0.0, 0.0, 0.0, 1.0);
            }
            part.base[n * 3..n * 3 + 3].copy_from_slice(&[x as f32, y as f32, z as f32]);
            part.carried_turn[n * 4..n * 4 + 4].copy_from_slice(&[qx as f32, qy as f32, qz as f32, qw as f32]);
        }
    }
}

/// Each handle's matrix (the rig's space to the scene): its whole turn (as the bones carry it, then
/// as the cloth has turned from there), from where it rests.
fn handle_matrices(part: &mut LivePart) {
    let s = part.scale;
    for n in 0..part.rig.count {
        let a = |i: usize| part.sim.turn[n * 4 + i] as f64;
        let b = |i: usize| part.carried_turn[n * 4 + i] as f64;
        let (ax, ay, az, aw) = (a(0), a(1), a(2), a(3));
        let (bx, by, bz, bw) = (b(0), b(1), b(2), b(3));
        let x = ax * bw + aw * bx + ay * bz - az * by;
        let y = ay * bw + aw * by + az * bx - ax * bz;
        let z = az * bw + aw * bz + ax * by - ay * bx;
        let w = aw * bw - ax * bx - ay * by - az * bz;
        let e0 = (1.0 - 2.0 * (y * y + z * z)) * s;
        let e1 = 2.0 * (x * y + w * z) * s;
        let e2 = 2.0 * (x * z - w * y) * s;
        let e4 = 2.0 * (x * y - w * z) * s;
        let e5 = (1.0 - 2.0 * (x * x + z * z)) * s;
        let e6 = 2.0 * (y * z + w * x) * s;
        let e8 = 2.0 * (x * z + w * y) * s;
        let e9 = 2.0 * (y * z - w * x) * s;
        let e10 = (1.0 - 2.0 * (x * x + y * y)) * s;
        let (px, py, pz) = (part.sim.at[n * 3] as f64, part.sim.at[n * 3 + 1] as f64, part.sim.at[n * 3 + 2] as f64);
        let (rx, ry, rz) = (part.rig.rest[n * 3] as f64, part.rig.rest[n * 3 + 1] as f64, part.rig.rest[n * 3 + 2] as f64);
        let o = n * 16;
        let out = &mut part.handle_matrices[o..o + 16];
        out.copy_from_slice(&[
            e0 as f32,
            e1 as f32,
            e2 as f32,
            0.0,
            e4 as f32,
            e5 as f32,
            e6 as f32,
            0.0,
            e8 as f32,
            e9 as f32,
            e10 as f32,
            0.0,
            (px - (e0 * rx + e4 * ry + e8 * rz)) as f32,
            (py - (e1 * rx + e5 * ry + e9 * rz)) as f32,
            (pz - (e2 * rx + e6 * ry + e10 * rz)) as f32,
            1.0,
        ]);
    }
}

/// Puts the skin a garment is kept out of where the body has it now. `before`: the parts drawn before it.
/// `anew`: the cloth starts again.
fn pose_skins(part: &mut LivePart, before: &[LivePart], skeletons: &[BodySkeleton], anew: bool) {
    for (ties, from) in part.sim.surfaces_mut().zip(&part.skins) {
        let carriers: Vec<Carrier> = from
            .iter()
            .map(|from| match from {
                From::Skeleton(s) => Carrier::Bones(&skeletons[*s].matrices),
                From::Part(p) => Carrier::Drawn { at: &before[*p].scene, normal: (!before[*p].scene_normal.is_empty()).then_some(&before[*p].scene_normal) },
            })
            .collect();
        ties.skin.pose(&carriers, anew);
    }
}

/// Puts every point of a garment on its handles where the solver has them, and the ones that ended up
/// under the skin back over it. `dt`: seconds since the last time.
fn place_points(part: &mut LivePart, dt: f64) {
    handle_matrices(part);
    if let Some(smooth) = &mut part.smooth {
        smooth.update(&part.sim.at);
    }
    for i in 0..part.turned.len() {
        let rest_normal = part.normals.as_ref().map_or([0.0, 1.0, 0.0], |n| n[i]);
        let rest_tangent = part.tangents.as_ref().map_or([1.0, 0.0, 0.0, 1.0], |t| t[i]);
        let mut dirs = [[rest_normal[0] as f64, rest_normal[1] as f64, rest_normal[2] as f64], [rest_tangent[0] as f64, rest_tangent[1] as f64, rest_tangent[2] as f64]];
        let place = match part.smooth.as_ref().and_then(|s| s.point(i, &mut dirs)) {
            Some(x) => x,
            None => {
                // Tied to no triangle: the handles' skin.
                let p = [part.points[i * 3] as f64, part.points[i * 3 + 1] as f64, part.points[i * 3 + 2] as f64];
                let rest = dirs;
                let mut x = [0f64; 3];
                dirs = [[0.0; 3]; 2];
                for k in i * NEAR..i * NEAR + NEAR {
                    let w = part.rig.weights[k] as f64;
                    if w <= 0.0 {
                        continue;
                    }
                    let o = part.rig.near[k] as usize * 16;
                    let h = |j: usize| part.handle_matrices[o + j] as f64;
                    for a in 0..3 {
                        x[a] += w * (h(a) * p[0] + h(4 + a) * p[1] + h(8 + a) * p[2] + h(12 + a));
                        for (d, r) in dirs.iter_mut().zip(&rest) {
                            d[a] += w * (h(a) * r[0] + h(4 + a) * r[1] + h(8 + a) * r[2]);
                        }
                    }
                }
                x
            }
        };
        for a in 0..3 {
            part.scene[i * 3 + a] = place[a] as f32;
        }
        part.turned[i] = dirs;
        if part.met && part.normals.is_some() {
            for a in 0..3 {
                part.scene_normal[i * 3 + a] = dirs[0][a] as f32;
            }
        }
    }
    if let Some(cover) = &mut part.cover {
        let ties: Vec<&ClothTies> = part.sim.surfaces().collect();
        cover.settle(&mut part.scene, &ties, &part.sim.pressed, part.scale, dt);
    }
}

fn step_outfits(mut runs: Query<&mut OutfitRun>, transforms: Query<&GlobalTransform>, time: Res<Time>, mut meshes: ResMut<Assets<Mesh>>, mut bounds: Query<&mut Aabb>, mut commands: Commands) {
    let dt = time.delta_secs_f64();
    let global = |e: Entity| transforms.get(e).map_or(Mat4::IDENTITY, GlobalTransform::to_matrix);
    for mut run in &mut runs {
        let Some(live) = run.live.as_mut() else { continue };
        carry(live, &global);
        let ground = live.ground;
        for n in 0..live.parts.len() {
            let (before, rest) = live.parts.split_at_mut(n);
            let part = &mut rest[0];
            pose_skins(part, before, &live.skeletons, false);
            part.sim.step(dt, &part.base, &live.solids_now, ground, part.arms.map(|a| &live.arms[a].now[..]));
            place_points(part, dt);
            let Ok(transform) = transforms.get(part.entity) else { continue };
            let Some(mut mesh) = meshes.get_mut(&part.mesh) else { continue };
            let to_local = transform.affine().inverse();
            let normal_to_local = Mat3::from(transform.affine().matrix3).transpose();
            let (mut low, mut high) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            if let Some(VertexAttributeValues::Float32x3(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
                for (out, place) in out.iter_mut().zip(part.scene.chunks_exact(3)) {
                    let local = to_local.transform_point3(Vec3::from_slice(place));
                    low = low.min(local);
                    high = high.max(local);
                    *out = local.to_array();
                }
            }
            if part.normals.is_some()
                && let Some(VertexAttributeValues::Float32x3(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL)
            {
                for (out, dirs) in out.iter_mut().zip(&part.turned) {
                    let n = normal_to_local * Vec3::new(dirs[0][0] as f32, dirs[0][1] as f32, dirs[0][2] as f32);
                    *out = n.normalize_or(Vec3::Y).to_array();
                }
            }
            if part.tangents.is_some()
                && let Some(VertexAttributeValues::Float32x4(out)) = mesh.attribute_mut(Mesh::ATTRIBUTE_TANGENT)
            {
                for (out, dirs) in out.iter_mut().zip(&part.turned) {
                    let t = (normal_to_local * Vec3::new(dirs[1][0] as f32, dirs[1][1] as f32, dirs[1][2] as f32)).normalize_or(Vec3::X);
                    *out = [t.x, t.y, t.z, out[3]];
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
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use bevy::mesh::{Indices, PrimitiveTopology};

    use super::*;

    /// A dressed character's run as the platform's loader made it in three.js, played again here from the
    /// same mesh, bones and movement.
    ///
    /// A folder has `outfit.json` (the character's config), `run.bin` (numbers of four bytes) and
    /// `run.json`: `names` and `parents` of the nodes, `meshes` (each `[from, count]` into the numbers),
    /// `matrices` (every node's place in the scene, frame by frame), and where every point of each of the
    /// `cloths` was drawn in every frame, from `full`, `light` and `off` on.
    struct Recorded {
        about: serde_json::Value,
        numbers: Vec<u8>,
        config: OutfitConfig,
    }

    impl Recorded {
        fn read(folder: &std::path::Path) -> Recorded {
            let json = |name: &str| serde_json::from_str(&std::fs::read_to_string(folder.join(name)).unwrap()).unwrap();
            Recorded { about: json("run.json"), numbers: std::fs::read(folder.join("run.bin")).unwrap(), config: OutfitConfig::parse(&json("outfit.json")).unwrap() }
        }

        fn floats(&self, from: usize, count: usize) -> Vec<f32> {
            self.numbers[from * 4..(from + count) * 4].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
        }

        fn list(&self, of: &serde_json::Value) -> Option<Vec<f32>> {
            Some(self.floats(of[0].as_u64()? as usize, of[1].as_u64()? as usize))
        }

        fn number(&self, key: &str) -> usize {
            self.about[key].as_u64().unwrap() as usize
        }

        /// Every node's place in the scene in one frame.
        fn matrices(&self, frame: usize, nodes: usize) -> Vec<Mat4> {
            self.floats(self.about["matrices"][0].as_u64().unwrap() as usize + frame * nodes * 16, nodes * 16).as_chunks::<16>().0.iter().map(Mat4::from_cols_array).collect()
        }

        /// The character as a loaded GLB has it: its nodes, and the mesh of each a child of its node.
        fn spawn(&self, world: &mut World) -> (Vec<Entity>, Vec<(Entity, usize)>) {
            let names = self.about["names"].as_array().unwrap();
            let nodes: Vec<Entity> = names.iter().map(|name| world.spawn((Name::new(name.as_str().unwrap().to_owned()), GlobalTransform::default())).id()).collect();
            for (node, parent) in nodes.iter().zip(self.about["parents"].as_array().unwrap()) {
                if let Some(parent) = parent.as_u64() {
                    world.entity_mut(*node).insert(ChildOf(nodes[parent as usize]));
                }
            }
            let mut meshes = Vec::new();
            for made in self.about["meshes"].as_array().unwrap() {
                let read = |key: &str| self.list(&made[key]);
                let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, default());
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, read("points").unwrap().as_chunks::<3>().0.to_vec());
                if let Some(normals) = read("normals") {
                    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.as_chunks::<3>().0.to_vec());
                }
                if let Some(freedom) = read("freedom") {
                    mesh.insert_attribute(ATTRIBUTE_CLOTH_FREEDOM, freedom);
                }
                mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(read("joints").unwrap().as_chunks::<4>().0.iter().map(|j| j.map(|j| j as u16)).collect()));
                mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, read("weights").unwrap().as_chunks::<4>().0.to_vec());
                if let Some(index) = read("index") {
                    mesh.insert_indices(Indices::U32(index.iter().map(|i| i.to_bits()).collect()));
                }
                let inverse: Vec<Mat4> = read("inverse").unwrap().as_chunks::<16>().0.iter().map(Mat4::from_cols_array).collect();
                let inverse_bindposes = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>().add(SkinnedMeshInverseBindposes::from(inverse));
                let joints = made["bones"].as_array().unwrap().iter().map(|b| nodes[b.as_u64().unwrap() as usize]).collect();
                let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
                let node = made["node"].as_u64().unwrap() as usize;
                meshes.push((world.spawn((Mesh3d(mesh), SkinnedMesh { inverse_bindposes, joints }, GlobalTransform::default(), ChildOf(nodes[node]))).id(), node));
            }
            (nodes, meshes)
        }
    }

    /// `Z3D_OUTFIT_CHARACTERS=<folder of recordings> cargo test -p z3d_engine replay_characters -- --ignored --nocapture`
    #[test]
    #[ignore = "needs recordings of the platform's loader"]
    fn replay_characters_recorded_from_three_js() {
        let folder = std::env::var("Z3D_OUTFIT_CHARACTERS").expect("Z3D_OUTFIT_CHARACTERS is the folder the recordings are in");
        let mut runs: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).filter(|p| p.join("run.json").exists()).collect();
        runs.sort();
        for path in runs {
            let run = Recorded::read(&path);
            for (contact, key) in [(SkinContact::Off, "off"), (SkinContact::Light, "light"), (SkinContact::Full, "full")] {
                let mut world = World::new();
                world.init_resource::<Assets<Mesh>>();
                world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();
                world.init_resource::<Time>();
                world.insert_resource(contact);
                let (nodes, meshes) = run.spawn(&mut world);
                let place = |world: &mut World, frame: usize| {
                    let matrices = run.matrices(frame, nodes.len());
                    for (entity, node) in nodes.iter().copied().zip(0..).chain(meshes.iter().copied()) {
                        *world.get_mut::<GlobalTransform>(entity).unwrap() = GlobalTransform::from(matrices[node]);
                    }
                };
                place(&mut world, 0);
                attach(&mut world, nodes[0], Ok(run.config.clone()));
                let began = std::time::Instant::now();
                start_outfits(&mut world);
                let made = began.elapsed().as_secs_f64() * 1000.0;
                assert_eq!(world.get::<OutfitStatus>(nodes[0]).unwrap().state, "running");

                let cloths: Vec<Entity> = run.about["cloths"].as_array().unwrap().iter().map(|name| meshes.iter().find(|(_, node)| run.about["names"][*node] == *name).unwrap().0).collect();
                let metre = run.about["metre"].as_f64().unwrap();
                let mut from = run.number(key);
                let mut apart: Vec<f64> = Vec::new();
                let mut spent = 0.0;
                let mut start = 0.0f64;
                // Of every number drawn: two builds that give the same one drew the same cloth, bit for bit.
                let mut sum = 0xcbf2_9ce4_8422_2325_u64;
                let frames = run.number("frames");
                for frame in 0..frames {
                    place(&mut world, frame);
                    world.resource_mut::<Time>().advance_by(std::time::Duration::from_secs_f64(if frame == 0 { 0.0 } else { 1.0 / 60.0 }));
                    if frame > 0 {
                        let began = std::time::Instant::now();
                        world.run_system_once(step_outfits).unwrap();
                        spent += began.elapsed().as_secs_f64() * 1000.0;
                    }
                    let live = world.get::<OutfitRun>(nodes[0]).unwrap().live.as_ref().unwrap();
                    for cloth in &cloths {
                        let part = live.parts.iter().find(|p| p.entity == *cloth).unwrap();
                        let theirs = run.floats(from, part.scene.len());
                        from += theirs.len();
                        let mesh = world.resource::<Assets<Mesh>>().get(&part.mesh).unwrap();
                        for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
                            let Some(VertexAttributeValues::Float32x3(drawn)) = mesh.attribute(attribute) else { continue };
                            // Drawn from the second frame on: until a step, the mesh is the one it was copied from.
                            sum = drawn.as_flattened().iter().fold(sum, |sum, v| (sum ^ v.to_bits() as u64).wrapping_mul(0x0100_0000_01b3));
                        }
                        for (a, b) in part.scene.as_chunks::<3>().0.iter().zip(theirs.as_chunks::<3>().0) {
                            let d = Vec3::from_array(*a).distance(Vec3::from_array(*b)) as f64 / metre * 1000.0;
                            assert!(d.is_finite());
                            apart.push(d);
                            if frame == 0 {
                                start = start.max(d);
                            }
                        }
                    }
                }
                let mean = apart.iter().sum::<f64>() / apart.len() as f64;
                apart.sort_by(f64::total_cmp);
                println!(
                    "{:<24} {key:<6} mm apart: mean {mean:7.3}  median {:7.3}  99th {:7.3}  most {:8.3}  at the start {start:7.4} | {:5.2} ms a frame, {made:4.0} ms to make | {sum:016x}",
                    path.file_name().unwrap().to_string_lossy(),
                    apart[apart.len() / 2],
                    apart[apart.len() * 99 / 100],
                    apart[apart.len() - 1],
                    spent / (frames - 1) as f64
                );
            }
        }
    }
}
