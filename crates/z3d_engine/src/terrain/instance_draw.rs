//! Drawing the instancer's instances: each cell of each mesh is drawn at the LOD its distance
//! from the camera picks, or not at all past the last LOD's range (Terrain3D's per-cell
//! MultiMeshes with visibility ranges).
//!
//! Every instance is an entity with the mesh asset's mesh and material, so Bevy batches all of
//! one mesh's instances into instanced draws (one per mesh and material, GPU-built) and culls
//! them against the view one by one, finer than Terrain3D's per-cell culling. Only the cells
//! within range have entities: a cell's are spawned when it comes in range or changes LOD,
//! and despawned when it goes out of range, so a big field costs nothing far away. A cell's
//! distance is to its nearest point, so the cell under the camera is always at LOD0
//! (Terrain3D measures to its centre).
//!
//! The drawing follows the data: when a region's instances change (or `terrain.toml`'s
//! `[[meshes]]`, or a file while the game runs), only the cells whose instances changed are
//! redrawn.

use std::collections::{HashMap, HashSet};

use bevy::asset::embedded_asset;
use bevy::camera::primitives::MeshAabb;
use bevy::ecs::system::SystemParam;
use bevy::gltf::{Gltf, GltfMaterial, GltfMesh, GltfNode};
use bevy::light::NotShadowCaster;
use bevy::mesh::MeshTag;
use bevy::prelude::*;

use super::data::TerrainData;
use crate::render::textures;
use super::instance_assets::{self, InstanceExtension, InstanceMaterial, InstanceUniform, MeshAssetSettings, MeshMaterialSettings};
use super::{TerrainHandle, TerrainTarget};

pub struct InstancerPlugin;

impl Plugin for InstancerPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "instance.wesl");
        app.add_plugins((MaterialPlugin::<InstanceMaterial>::default(), crate::render::textures::MaterialTexturesPlugin::<InstanceMaterial>::default()))
            .register_type::<InstancerStats>()
            .init_resource::<GrassPicture>()
            .add_observer(on_instancer_removed)
            .add_systems(Update, (reset_instancers, draw_instances).chain());
    }
}

/// What a terrain's instancer draws now (on the terrain's entity, for `z3d query` and
/// playtests).
#[derive(Component, Reflect, Default, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct InstancerStats {
    /// Instances in the data.
    pub instances: usize,
    /// Instances drawn (in cells within range).
    pub drawn: usize,
    /// Cells with instances, and those drawn.
    pub cells: usize,
    pub cells_drawn: usize,
    /// Cells drawn at each LOD.
    pub cells_by_lod: Vec<usize>,
}

/// z3d's grass picture, made once and shared.
#[derive(Resource, Default)]
struct GrassPicture(Option<Handle<Image>>);

/// One LOD's mesh with its material (a glTF mesh has a part per primitive).
#[derive(Clone)]
struct Part {
    mesh: Handle<Mesh>,
    material: Handle<InstanceMaterial>,
}

enum AssetState {
    /// Disabled, or no such mesh asset.
    Off,
    Loading(Vec<Handle<Gltf>>),
    /// Each LOD's parts, nearest first.
    Ready(Vec<Vec<Part>>),
    Failed,
}

struct AssetDraw {
    settings: MeshAssetSettings,
    state: AssetState,
}

/// (region location, mesh id, cell).
type CellKey = (IVec2, u32, UVec2);

struct CellDraw {
    revision: u64,
    min: Vec3,
    max: Vec3,
    count: usize,
    /// The LOD drawn and the entity holding its instances.
    shown: Option<(usize, Entity)>,
    /// Its instances or its mesh changed since it was spawned.
    stale: bool,
}

/// A terrain's instancer: what it has made to draw the instances.
#[derive(Component)]
pub struct Instancer {
    data: AssetId<TerrainData>,
    root: Entity,
    assets: Vec<AssetDraw>,
    cells: HashMap<CellKey, CellDraw>,
    synced: bool,
}

fn on_instancer_removed(event: On<Remove<Instancer>>, instancers: Query<&Instancer>, mut commands: Commands) {
    if let Ok(instancer) = instancers.get(event.entity) {
        commands.entity(instancer.root).try_despawn();
    }
}

/// Starts again when a terrain's data handle changes (its source changed).
fn reset_instancers(terrains: Query<(Entity, &TerrainHandle, &Instancer), Changed<TerrainHandle>>, mut commands: Commands) {
    for (entity, handle, instancer) in &terrains {
        if instancer.data != handle.0.id() {
            commands.entity(entity).remove::<Instancer>();
        }
    }
}

#[derive(SystemParam)]
struct MeshSources<'w> {
    server: Res<'w, AssetServer>,
    gltfs: Res<'w, Assets<Gltf>>,
    nodes: Res<'w, Assets<GltfNode>>,
    gltf_meshes: Res<'w, Assets<GltfMesh>>,
    gltf_materials: Res<'w, Assets<GltfMaterial>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    materials: ResMut<'w, Assets<InstanceMaterial>>,
    grass: ResMut<'w, GrassPicture>,
}

#[allow(clippy::type_complexity)]
fn draw_instances(
    mut commands: Commands,
    mut events: MessageReader<AssetEvent<TerrainData>>,
    mut terrains: Query<(Entity, &TerrainHandle, Option<&mut Instancer>, Option<&mut InstancerStats>)>,
    data: Res<Assets<TerrainData>>,
    mut sources: MeshSources,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    targets: Query<&GlobalTransform, With<TerrainTarget>>,
) {
    let changed: HashSet<AssetId<TerrainData>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } | AssetEvent::Added { id } => Some(*id),
            _ => None,
        })
        .collect();
    // Distances are from the camera that's drawing (else the terrain's target).
    let eye = cameras
        .iter()
        .filter(|(c, _)| c.is_active)
        .max_by_key(|(c, _)| c.order)
        .map(|(_, g)| g.translation())
        .or_else(|| targets.iter().next().map(GlobalTransform::translation))
        .unwrap_or(Vec3::ZERO);

    for (entity, handle, instancer, stats) in &mut terrains {
        let Some(terrain) = data.get(&handle.0) else { continue };
        let Some(mut instancer) = instancer else {
            if terrain.settings.meshes.is_empty() && terrain.instance_count(None) == 0 {
                continue;
            }
            let root = commands.spawn((Name::new("Terrain instances"), Transform::default(), Visibility::default())).id();
            commands.entity(entity).insert((
                Instancer { data: handle.0.id(), root, assets: Vec::new(), cells: HashMap::new(), synced: false },
                InstancerStats::default(),
            ));
            continue;
        };
        let instancer = &mut *instancer;
        let data_changed = !instancer.synced || changed.contains(&handle.0.id());
        if data_changed {
            sync_assets(instancer, terrain, &mut sources);
            sync_cells(instancer, terrain, &mut commands);
            instancer.synced = true;
        }
        poll_assets(instancer, &mut sources);
        let lod_counts = update_lods(instancer, terrain, eye, &mut commands);
        if let Some(mut stats) = stats {
            let new = InstancerStats {
                instances: instancer.cells.values().map(|c| c.count).sum(),
                drawn: instancer.cells.values().filter(|c| c.shown.is_some()).map(|c| c.count).sum(),
                cells: instancer.cells.len(),
                cells_drawn: instancer.cells.values().filter(|c| c.shown.is_some()).count(),
                cells_by_lod: lod_counts,
            };
            stats.set_if_neq(new);
        }
    }
}

/// Makes each mesh asset's meshes and materials again when its settings changed.
fn sync_assets(instancer: &mut Instancer, terrain: &TerrainData, sources: &mut MeshSources) {
    let wanted = &terrain.settings.meshes;
    for (id, settings) in wanted.iter().enumerate() {
        if instancer.assets.get(id).is_some_and(|a| a.settings == *settings) {
            continue;
        }
        let state = if !settings.enabled {
            AssetState::Off
        } else if settings.is_card() {
            AssetState::Ready(vec![card_parts(settings, sources)])
        } else {
            let files: Vec<&String> = if settings.lods.is_empty() { vec![&settings.scene] } else { settings.lods.iter().collect() };
            AssetState::Loading(files.into_iter().map(|f| sources.server.load::<Gltf>(f.clone())).collect())
        };
        let draw = AssetDraw { settings: settings.clone(), state };
        if id < instancer.assets.len() {
            instancer.assets[id] = draw;
        } else {
            instancer.assets.push(draw);
        }
        mark_stale(instancer, id as u32);
    }
    // Mesh assets taken off the end of the list.
    while instancer.assets.len() > wanted.len() {
        instancer.assets.pop();
        mark_stale(instancer, instancer.assets.len() as u32);
    }
}

fn mark_stale(instancer: &mut Instancer, mesh: u32) {
    for (key, cell) in instancer.cells.iter_mut() {
        if key.1 == mesh {
            cell.stale = true;
        }
    }
}

/// The generated card's one LOD.
fn card_parts(settings: &MeshAssetSettings, sources: &mut MeshSources) -> Vec<Part> {
    let mesh = sources.meshes.add(instance_assets::card_mesh(settings.generated_faces, settings.generated_size));
    let base = match &settings.material {
        Some(m) => override_material(m, true, sources),
        None => StandardMaterial {
            base_color_texture: Some(grass_picture(sources)),
            alpha_mode: AlphaMode::Mask(0.5),
            cull_mode: None,
            perceptual_roughness: 0.85,
            reflectance: 0.25,
            ..default()
        },
    };
    let uniform = InstanceUniform::new(settings, 0.0, settings.generated_size[1]);
    vec![Part { mesh, material: sources.materials.add(InstanceMaterial { base, extension: InstanceExtension { uniform } }) }]
}

fn grass_picture(sources: &mut MeshSources) -> Handle<Image> {
    if let Some(h) = &sources.grass.0 {
        return h.clone();
    }
    let h = sources.images.add(instance_assets::grass_texture());
    sources.grass.0 = Some(h.clone());
    h
}

/// A `[meshes.material]` as a StandardMaterial.
fn override_material(m: &MeshMaterialSettings, card: bool, sources: &mut MeshSources) -> StandardMaterial {
    let texture = if !m.albedo.is_empty() {
        Some(sources.server.load(m.albedo.clone()))
    } else if card {
        Some(grass_picture(sources))
    } else {
        None
    };
    let [r, g, b, a] = m.albedo_color;
    StandardMaterial {
        base_color: Color::srgba(r, g, b, a),
        base_color_texture: texture,
        normal_map_texture: (!m.normal_map.is_empty()).then(|| data_texture(&m.normal_map, sources)),
        metallic_roughness_texture: (!m.roughness_map.is_empty()).then(|| data_texture(&m.roughness_map, sources)),
        perceptual_roughness: m.roughness,
        metallic: m.metallic,
        alpha_mode: if m.alpha_cutoff > 0.0 { AlphaMode::Mask(m.alpha_cutoff) } else { AlphaMode::Opaque },
        // Cards are seen from both sides, lit as the ground (their normals point up).
        cull_mode: if card || m.double_sided { None } else { Some(bevy::render::render_resource::Face::Back) },
        double_sided: m.double_sided && !card,
        ..default()
    }
}

/// A normal or roughness map from `[meshes.material]`: a picture, or a channel list made into
/// one (the textures module reads it linear and gives the meshes tangents).
fn data_texture(path: &str, sources: &mut MeshSources) -> Handle<Image> {
    match textures::split_packed(path) {
        Ok((picture, Some(packing))) => {
            let target = sources.images.add(textures::placeholder());
            textures::request_packed(sources.server.load(picture.to_string()), target.clone(), packing);
            target
        }
        Ok((picture, None)) => sources.server.load(picture.to_string()),
        Err(e) => {
            warn!("terrain [meshes.material]: {e}");
            sources.server.load(path.split('#').next().unwrap_or(path).to_string())
        }
    }
}

/// Finishes mesh assets whose glTF files have loaded.
fn poll_assets(instancer: &mut Instancer, sources: &mut MeshSources) {
    let mut ready = Vec::new();
    for (id, asset) in instancer.assets.iter_mut().enumerate() {
        let AssetState::Loading(files) = &asset.state else { continue };
        if files.iter().any(|f| sources.server.load_state(f).is_failed()) {
            warn!("terrain [[meshes]] {id} ({}): couldn't load {:?}", asset.settings.name, if asset.settings.lods.is_empty() { vec![asset.settings.scene.clone()] } else { asset.settings.lods.clone() });
            asset.state = AssetState::Failed;
            continue;
        }
        if !files.iter().all(|f| sources.server.is_loaded_with_dependencies(f)) {
            continue;
        }
        let files = files.clone();
        asset.state = match gltf_parts(&asset.settings, &files, sources) {
            Some(lods) if !lods.is_empty() => AssetState::Ready(lods),
            _ => {
                warn!("terrain [[meshes]] {id} ({}): its glTF has no meshes", asset.settings.name);
                AssetState::Failed
            }
        };
        ready.push(id as u32);
    }
    for id in ready {
        mark_stale(instancer, id);
    }
}

/// Each LOD's meshes, from the glTF files: Terrain3D's search for LODs in a scene (meshes
/// named `*LOD0`, `*LOD1`, ... in that order; else every mesh in order; at most 10), or the
/// first mesh of each file in `lods`. The meshes' transforms in the file are ignored, as in
/// Terrain3D.
fn gltf_parts(settings: &MeshAssetSettings, files: &[Handle<Gltf>], sources: &mut MeshSources) -> Option<Vec<Vec<Part>>> {
    let mut lod_meshes: Vec<Handle<GltfMesh>> = Vec::new();
    for file in files {
        let gltf = sources.gltfs.get(file)?;
        let found = lod_search(gltf, &sources.nodes);
        if settings.lods.is_empty() {
            lod_meshes = found;
        } else if let Some(first) = found.into_iter().next() {
            lod_meshes.push(first);
        }
    }
    lod_meshes.truncate(instance_assets::MAX_LODS);
    let primitives: Vec<Vec<Primitive>> =
        lod_meshes.iter().filter_map(|m| sources.gltf_meshes.get(m)).map(|m| m.primitives.iter().map(|p| (p.mesh.clone(), p.material.clone())).collect()).collect();
    // How tall the nearest LOD is, for the wind.
    let (mut bottom, mut top) = (f32::MAX, f32::MIN);
    for (mesh, _) in primitives.first().into_iter().flatten() {
        if let Some(aabb) = sources.meshes.get(mesh).and_then(MeshAabb::get_aabb) {
            bottom = bottom.min(aabb.min().y);
            top = top.max(aabb.max().y);
        }
    }
    if bottom > top {
        (bottom, top) = (0.0, 1.0);
    }
    let extension = InstanceExtension { uniform: InstanceUniform::new(settings, bottom, top) };
    let shared = settings.material.as_ref().map(|m| {
        let base = override_material(m, false, sources);
        sources.materials.add(InstanceMaterial { base, extension: extension.clone() })
    });
    let mut by_material: HashMap<Option<AssetId<GltfMaterial>>, Handle<InstanceMaterial>> = HashMap::new();
    let mut lods = Vec::new();
    for parts in primitives {
        let mut lod = Vec::new();
        for (mesh, material) in parts {
            let material = match &shared {
                Some(m) => m.clone(),
                None => by_material
                    .entry(material.as_ref().map(Handle::id))
                    .or_insert_with(|| {
                        let base = material.as_ref().and_then(|m| sources.gltf_materials.get(m)).map(bevy::pbr::gltf::standard_material_from_gltf_material).unwrap_or_default();
                        sources.materials.add(InstanceMaterial { base, extension: extension.clone() })
                    })
                    .clone(),
            };
            lod.push(Part { mesh, material });
        }
        if !lod.is_empty() {
            lods.push(lod);
        }
    }
    Some(lods)
}

/// A glTF primitive's mesh and material.
type Primitive = (Handle<Mesh>, Option<Handle<GltfMaterial>>);

/// A glTF's LOD meshes, nearest first.
fn lod_search(gltf: &Gltf, nodes: &Assets<GltfNode>) -> Vec<Handle<GltfMesh>> {
    let with_mesh: Vec<(&str, Handle<GltfMesh>)> = gltf.nodes.iter().filter_map(|n| nodes.get(n)).filter_map(|n| n.mesh.clone().map(|m| (n.name.as_str(), m))).collect();
    let mut numbered: Vec<(u32, Handle<GltfMesh>)> = with_mesh.iter().filter_map(|(name, m)| lod_number(name).map(|n| (n, m.clone()))).collect();
    if !numbered.is_empty() {
        numbered.sort_by_key(|(n, _)| *n);
        return numbered.into_iter().map(|(_, m)| m).collect();
    }
    if !with_mesh.is_empty() {
        return with_mesh.into_iter().map(|(_, m)| m).collect();
    }
    gltf.meshes.clone()
}

/// The LOD number in a name ending `LOD<digits>` (any case).
fn lod_number(name: &str) -> Option<u32> {
    let digits = name.len() - name.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (head, number) = name.split_at(digits);
    (!number.is_empty() && head.to_ascii_lowercase().ends_with("lod")).then(|| number.parse().ok()).flatten()
}

/// Brings the instancer's cells in step with the data's: new cells, changed ones (marked to
/// be redrawn), and gone ones (despawned).
fn sync_cells(instancer: &mut Instancer, terrain: &TerrainData, commands: &mut Commands) {
    let mut seen = HashSet::new();
    for region in terrain.regions() {
        for (mesh, cell, c) in region.instances.cells() {
            let key = (region.location, mesh, cell);
            seen.insert(key);
            let draw = instancer.cells.entry(key).or_insert(CellDraw { revision: 0, min: Vec3::ZERO, max: Vec3::ZERO, count: 0, shown: None, stale: true });
            if draw.revision == c.revision() {
                continue;
            }
            let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
            for i in &c.instances {
                let p = terrain.instance_to_world(region.location, i.position);
                min = min.min(p);
                max = max.max(p);
            }
            *draw = CellDraw { revision: c.revision(), min, max, count: c.instances.len(), shown: draw.shown, stale: true };
        }
    }
    instancer.cells.retain(|key, draw| {
        let keep = seen.contains(key);
        if !keep && let Some((_, e)) = draw.shown {
            commands.entity(e).try_despawn();
        }
        keep
    });
}

/// Picks each cell's LOD by its distance and respawns those whose LOD or instances changed.
/// Returns the count of cells drawn at each LOD.
fn update_lods(instancer: &mut Instancer, terrain: &TerrainData, eye: Vec3, commands: &mut Commands) -> Vec<usize> {
    let mut by_lod = Vec::new();
    let root = instancer.root;
    for (&(location, mesh, cell_id), cell) in instancer.cells.iter_mut() {
        let asset = instancer.assets.get(mesh as usize);
        let want = match asset.map(|a| (&a.settings, &a.state)) {
            Some((settings, AssetState::Ready(lods))) => settings.lod_for_distance(lods.len(), instance_assets::distance_to_box(eye, cell.min, cell.max)),
            _ => None,
        };
        if let Some(lod) = want {
            if by_lod.len() <= lod {
                by_lod.resize(lod + 1, 0);
            }
            by_lod[lod] += 1;
        }
        if want == cell.shown.map(|(lod, _)| lod) && !cell.stale {
            continue;
        }
        if let Some((_, e)) = cell.shown.take() {
            commands.entity(e).try_despawn();
        }
        cell.stale = false;
        let (Some(lod), Some(asset)) = (want, asset) else { continue };
        let AssetState::Ready(lods) = &asset.state else { continue };
        let Some(instances) = terrain.region(location).and_then(|r| r.instances.cell(mesh, cell_id)) else { continue };
        let parent = commands.spawn((Transform::default(), Visibility::default(), ChildOf(root))).id();
        let shadows = asset.settings.lod_casts_shadows(lod);
        let parts = &lods[lod];
        let bundles = instances.instances.iter().flat_map(|i| {
            let transform = terrain.instance_transform(location, i);
            let tag = MeshTag::new(instance_assets::tint_tag(i.color));
            parts.iter().map(move |p| (Mesh3d(p.mesh.clone()), MeshMaterial3d(p.material.clone()), transform, tag.clone(), ChildOf(parent)))
        });
        if shadows {
            commands.spawn_batch(bundles.collect::<Vec<_>>());
        } else {
            commands.spawn_batch(bundles.map(|b| (b, NotShadowCaster)).collect::<Vec<_>>());
        }
        cell.shown = Some((lod, parent));
    }
    by_lod
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lod_names() {
        assert_eq!(lod_number("RockLOD0"), Some(0));
        assert_eq!(lod_number("tree_lod12"), Some(12));
        assert_eq!(lod_number("Rock1"), None);
        assert_eq!(lod_number("LOD"), None);
        assert_eq!(lod_number("Mesh_LOD3"), Some(3));
    }
}
