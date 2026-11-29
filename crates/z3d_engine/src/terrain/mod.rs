//! Terrain: big landscapes from heightmaps, a port of the core of Terrain3D
//! (<https://github.com/TokisanGames/Terrain3D>, MIT, Copyright © 2023-2026 Cory Petkovsek,
//! Roope Palmroos, and Contributors; see LICENSE-Terrain3D.txt). The engine's `terrain`
//! feature; z3d turns it on for games whose z3d.toml has a `[terrain]` table.
//!
//! - [`Terrain`]: put a terrain in a scene, `Terrain { source: "terrain/hills" }`, naming its
//!   folder in `assets/` (`terrain.toml` and the region files; see FORMAT.md).
//! - [`TerrainHeight`]: the ground's height and normal anywhere, for gameplay (ground
//!   snapping, spawning things on the ground).
//! - [`TerrainData`]: the regions and maps themselves (an asset: change it through
//!   `Assets<TerrainData>` and the terrain follows; save it with [`format::save`]).
//! - [`TerrainTarget`]: the entity the detail follows (else the camera).
//! - The instancer ([`instancer`], [`scatter`]): grass, rocks and other meshes scattered over
//!   the ground, kept per region and cell, drawn with GPU instancing and LODs.
//! - Collision ([`collision`]): static heightfields matching the drawn ground, for every region
//!   or only around the target (`terrain.toml`'s `[collision]`), with any of the four physics
//!   engines. With `[navigation]`, the terrain's ground is walked on too (holes left out, and
//!   only the control map's painted ground once any is painted).
//! - [`GroundSnap`]: keeps an entity on the ground without physics.
//! - Editing ([`edit`], [`brush`]): Terrain3D's editor tools as functions (sculpt, paint,
//!   holes, navigation, regions, undo), used by `z3d terrain` in the running game.
//!
//! The world is a grid of up to 32×32 regions of `region_size` pixels; one pixel is one
//! vertex. The mesh is a geometry clipmap ([`mesher`]) centred on the camera, its vertices lifted
//! by the shader (`terrain.wesl`), which also blends up to 32 ground textures by the control
//! map ([`control`]) and lights them with Bevy's PBR, shadows and fog.
//!
//! `[terrain]` in z3d.toml:
//!
//! ```toml
//! [terrain]
//! target = "Player"   # the entity (by name) the clipmap follows; default: the camera
//! ```

pub mod brush;
pub mod collision;
pub mod control;
pub mod data;
pub mod edit;
pub mod format;
pub mod ground;
pub mod instance_assets;
pub mod instance_draw;
pub mod instancer;
pub mod io;
pub mod material;
pub mod mesher;
#[cfg(feature = "navigation")]
pub mod navmesh;
pub mod scatter;
pub mod settings;
pub mod textures;

use bevy::asset::embedded_asset;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::NoAutoAabb;
use bevy::ecs::system::SystemParam;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::transform::TransformSystems;
use serde::Deserialize;

pub use collision::{TerrainCollider, TerrainGround};
pub use control::Control;
pub use ground::GroundSnap;
pub use data::{MapType, Region, TerrainData};
pub use material::{TerrainExtension, TerrainMaterial};
pub use settings::{CollisionMode, CollisionSettings, DebugView, MaterialSettings, MeshSettings, TerrainSettings, TextureSettings, WorldBackground};

/// A terrain in the world, from its folder in `assets/` (`"terrain/hills"`, which holds
/// `terrain.toml`; a path ending in `.toml` names the file itself).
///
/// The terrain's position comes from its data, not this entity's Transform: region (0, 0)'s
/// corner is always at the world's origin, as in Terrain3D.
#[derive(Component, Reflect, Default, Debug, Clone, PartialEq)]
#[reflect(Component, Default)]
pub struct Terrain {
    pub source: String,
}

impl Terrain {
    /// The asset path of the terrain's `terrain.toml`.
    pub fn settings_path(&self) -> String {
        if self.source.ends_with(".toml") { self.source.clone() } else { format!("{}/{}", self.source.trim_end_matches('/'), format::SETTINGS_FILE) }
    }
}

/// The clipmap follows this entity instead of the camera (Terrain3D's clipmap target).
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default)]
pub struct TerrainTarget;

/// A terrain's loaded data (z3d adds it to every [`Terrain`]).
#[derive(Component, Debug, Clone)]
pub struct TerrainHandle(pub Handle<TerrainData>);

/// `[terrain]` in z3d.toml.
#[derive(Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainConfig {
    /// The name of the entity the clipmap follows (default: the camera).
    pub target: Option<String>,
}

impl TerrainConfig {
    pub fn from_table(table: &toml::Table) -> Result<Self, String> {
        toml::Value::Table(table.clone()).try_into().map_err(|e: toml::de::Error| format!("[terrain] {}", e.message()))
    }
}

pub struct TerrainPlugin {
    pub config: TerrainConfig,
}

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "terrain.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
            .init_asset::<TerrainData>()
            .init_asset_loader::<format::TerrainLoader>()
            .register_type::<Terrain>()
            .register_type::<TerrainTarget>()
            .insert_resource(Config(self.config.clone()))
            .init_resource::<Shared>()
            .add_observer(on_runtime_removed)
            .add_systems(Update, (load_terrains, build_terrains).chain())
            .add_systems(PostUpdate, follow_target.after(TransformSystems::Propagate));
        collision::plugin(app);
        ground::plugin(app);
        app.add_plugins(instance_draw::InstancerPlugin);
    }
}

#[derive(Resource)]
struct Config(TerrainConfig);

/// Images every terrain shares: the procedural ground textures (made when first needed) and
/// the macro variation noise.
#[derive(Resource, Default)]
struct Shared {
    procedural: Option<(Handle<Image>, Handle<Image>)>,
    noise: Option<Handle<Image>>,
}

/// What a terrain has made to draw itself.
#[derive(Component)]
struct TerrainRuntime {
    pieces: Vec<(Entity, mesher::Piece)>,
    material: Handle<TerrainMaterial>,
    maps: [Handle<Image>; 3],
    offsets: mesher::Offsets,
    /// The mesh settings and textures the pieces and material were made for.
    made_for: (MeshSettings, Option<AssetId<Image>>),
    last_target: Option<Vec2>,
    last_light: Vec3,
}

/// A piece of a terrain's clipmap.
#[derive(Component)]
struct TerrainPiece;

fn on_runtime_removed(event: On<Remove<TerrainRuntime>>, runtimes: Query<&TerrainRuntime>, mut commands: Commands) {
    if let Ok(runtime) = runtimes.get(event.entity) {
        for (piece, _) in &runtime.pieces {
            commands.entity(*piece).try_despawn();
        }
    }
}

/// Starts loading each new or changed terrain's data.
fn load_terrains(terrains: Query<(Entity, &Terrain), Changed<Terrain>>, assets: Res<AssetServer>, mut commands: Commands) {
    for (entity, terrain) in &terrains {
        if terrain.source.is_empty() {
            continue;
        }
        let handle: Handle<TerrainData> = assets.load(terrain.settings_path());
        commands.entity(entity).insert(TerrainHandle(handle)).remove::<TerrainRuntime>();
    }
}

fn piece_aabb(data: &TerrainData, size: (u32, u32)) -> Aabb {
    let m = &data.settings.material;
    let range = data.height_range();
    let mut margin = data.settings.mesh.cull_margin;
    if m.world_background == WorldBackground::Noise {
        // The noise hills the CPU doesn't know about.
        margin += m.world_noise_height.abs() * 20.0 + m.world_noise_offset[1].abs() * 100.0;
    }
    let lo = range.x.min(m.ground_level) - margin - 0.1;
    let hi = range.y.max(m.ground_level) + margin + 0.1;
    Aabb::from_min_max(Vec3::new(0.0, lo, 0.0), Vec3::new(size.0 as f32, hi, size.1 as f32))
}

/// Builds each loaded terrain's clipmap and material, and updates them when its data changes.
#[allow(clippy::too_many_arguments)]
fn build_terrains(
    mut commands: Commands,
    mut events: MessageReader<AssetEvent<TerrainData>>,
    mut terrains: Query<(Entity, &TerrainHandle, Option<&mut TerrainRuntime>)>,
    data: Res<Assets<TerrainData>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
    mut shared: ResMut<Shared>,
    mut pieces: Query<&mut Aabb, With<TerrainPiece>>,
) {
    let changed: Vec<AssetId<TerrainData>> = events.read().filter_map(|e| if let AssetEvent::Modified { id } = e { Some(*id) } else { None }).collect();
    for (entity, handle, runtime) in &mut terrains {
        let Some(terrain) = data.get(&handle.0) else { continue };
        let textures = terrain.textures_albedo.as_ref().map(Handle::id);
        if let Some(mut runtime) = runtime {
            if !changed.contains(&handle.0.id()) {
                continue;
            }
            if runtime.made_for == (terrain.settings.mesh.clone(), textures) {
                // Same mesh and textures: new maps and uniform only. The height and control
                // arrays are written over in place; the colour array gets a new image, as
                // Bevy's in-place update writes only the first mip level of each layer and
                // would read the layers out of place.
                let [heights, controls, colors] = material::map_images(terrain);
                let _ = images.insert(runtime.maps[0].id(), heights);
                let _ = images.insert(runtime.maps[1].id(), controls);
                runtime.maps[2] = images.add(colors);
                if let Some(mut mat) = materials.get_mut(&runtime.material) {
                    let target = mat.extension.uniform.target_pos;
                    let light = mat.extension.uniform.light;
                    mat.extension.uniform = material::TerrainUniform::from_data(terrain, texture_count(terrain));
                    mat.extension.uniform.target_pos = target;
                    mat.extension.uniform.light = light;
                    mat.extension.color_maps = runtime.maps[2].clone();
                }
                for (piece, kind) in &runtime.pieces {
                    if let Ok(mut aabb) = pieces.get_mut(*piece) {
                        *aabb = piece_aabb(terrain, kind.mesh_type().size(terrain.settings.mesh.size));
                    }
                }
                continue;
            }
            // Different mesh or textures: start again.
            commands.entity(entity).remove::<TerrainRuntime>();
        }

        // Everything the terrain draws with.
        let noise = shared.noise.get_or_insert_with(|| images.add(textures::noise_texture())).clone();
        let (albedo, normal) = match (&terrain.textures_albedo, &terrain.textures_normal) {
            (Some(a), Some(n)) => (a.clone(), n.clone()),
            _ => shared
                .procedural
                .get_or_insert_with(|| {
                    let (a, n) = textures::procedural(terrain.settings.material.texture_filtering);
                    (images.add(a), images.add(n))
                })
                .clone(),
        };
        let maps = material::map_images(terrain).map(|image| images.add(image));
        let material = materials.add(TerrainMaterial {
            base: StandardMaterial { perceptual_roughness: 1.0, reflectance: 0.5, ..default() },
            extension: TerrainExtension {
                uniform: material::TerrainUniform::from_data(terrain, texture_count(terrain)),
                height_maps: maps[0].clone(),
                control_maps: maps[1].clone(),
                color_maps: maps[2].clone(),
                albedo,
                normal,
                noise,
            },
        });
        let mesh_size = terrain.settings.mesh.size;
        let mesh_handles: Vec<(mesher::MeshType, Handle<Mesh>)> = mesher::MESH_TYPES.iter().map(|t| (*t, meshes.add(mesher::grid_mesh(t.size(mesh_size), t.standard())))).collect();
        let mut spawned = Vec::new();
        for piece in mesher::pieces(terrain.settings.mesh.lods) {
            let kind = piece.mesh_type();
            let mesh = mesh_handles.iter().find(|(t, _)| *t == kind).map(|(_, h)| h.clone()).expect("every mesh type is made");
            let mut e = commands.spawn((
                Name::new(format!("Terrain clipmap LOD{} {:?}", piece.lod, kind)),
                TerrainPiece,
                Mesh3d(mesh),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::default(),
                piece_aabb(terrain, kind.size(mesh_size)),
                NoAutoAabb,
            ));
            if !terrain.settings.mesh.cast_shadows {
                e.insert(NotShadowCaster);
            }
            spawned.push((e.id(), piece));
        }
        commands.entity(entity).insert(TerrainRuntime {
            pieces: spawned,
            material,
            maps,
            offsets: mesher::Offsets::new(mesh_size),
            made_for: (terrain.settings.mesh.clone(), textures),
            last_target: None,
            last_light: Vec3::ZERO,
        });
    }
}

fn texture_count(terrain: &TerrainData) -> usize {
    if terrain.settings.textures.is_empty() { 4 } else { terrain.settings.textures.len() }
}

/// Moves each terrain's clipmap to follow its target, and gives the shader the target and the
/// sun (Terrain3D's `snap()` and light tracking).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn follow_target(
    config: Res<Config>,
    mut terrains: Query<(&TerrainHandle, &mut TerrainRuntime)>,
    data: Res<Assets<TerrainData>>,
    targets: Query<&GlobalTransform, (With<TerrainTarget>, Without<TerrainPiece>)>,
    named: Query<(&Name, &GlobalTransform), Without<TerrainPiece>>,
    cameras: Query<(&Camera, &GlobalTransform), (With<Camera3d>, Without<TerrainPiece>)>,
    suns: Query<&GlobalTransform, (With<DirectionalLight>, Without<TerrainPiece>)>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
    mut pieces: Query<(&mut Transform, &mut GlobalTransform), With<TerrainPiece>>,
) {
    let target = targets
        .iter()
        .next()
        .or_else(|| config.0.target.as_ref().and_then(|name| named.iter().find(|(n, _)| n.as_str() == name).map(|(_, g)| g)))
        .or_else(|| cameras.iter().filter(|(c, _)| c.is_active).max_by_key(|(c, _)| c.order).map(|(_, g)| g))
        .map(GlobalTransform::translation)
        .unwrap_or(Vec3::ZERO);
    let light = suns.iter().next().map_or(Vec3::Y, |g| g.back().as_vec3());
    for (handle, mut runtime) in &mut terrains {
        let Some(terrain) = data.get(&handle.0) else { continue };
        let spacing = terrain.vertex_spacing();
        let moved = runtime.last_target.is_none_or(|l| l != Vec2::new(target.x, target.z));
        if moved || runtime.last_light != light {
            if let Some(mut mat) = materials.get_mut(&runtime.material) {
                mat.extension.uniform.target_pos = target.extend(0.0);
                mat.extension.uniform.light = light.extend(0.0);
            }
            runtime.last_light = light;
        }
        if !mesher::should_snap(runtime.last_target, target, spacing) {
            continue;
        }
        runtime.last_target = Some(Vec2::new(target.x, target.z));
        let placements = mesher::snap(target, terrain.settings.mesh.lods, spacing);
        for (entity, piece) in &runtime.pieces {
            let Ok((mut transform, mut global)) = pieces.get_mut(*entity) else { continue };
            let (origin, scale) = mesher::place(&runtime.offsets, *piece, &placements[piece.lod as usize]);
            *transform = Transform::from_translation(origin).with_scale(Vec3::new(scale, 1.0, scale));
            // The pieces stand alone, so their global transform is their transform; set now, as
            // this runs after transforms are worked out.
            *global = GlobalTransform::from(*transform);
        }
    }
}

/// The ground's height and normal anywhere, from every loaded terrain, for gameplay:
///
/// ```ignore
/// fn snap_to_ground(ground: TerrainHeight, mut q: Query<&mut Transform, With<Player>>) {
///     for mut t in &mut q {
///         if let Some(h) = ground.height(t.translation) { t.translation.y = h; }
///     }
/// }
/// ```
#[derive(SystemParam)]
pub struct TerrainHeight<'w, 's> {
    terrains: Query<'w, 's, &'static TerrainHandle>,
    data: Res<'w, Assets<TerrainData>>,
}

impl TerrainHeight<'_, '_> {
    /// Every loaded terrain's data.
    pub fn terrains(&self) -> impl Iterator<Item = &TerrainData> {
        self.terrains.iter().filter_map(|h| self.data.get(&h.0))
    }
    /// The first loaded terrain's data.
    pub fn data(&self) -> Option<&TerrainData> {
        self.terrains().next()
    }
    /// The ground's height under a world position (X and Z; Y is ignored), interpolated as the
    /// mesh is. `None` outside regions and in holes.
    pub fn height(&self, position: Vec3) -> Option<f32> {
        self.terrains().map(|t| t.surface_height(position)).find(|h| h.is_finite())
    }
    /// The ground's normal under a world position. `None` outside regions and in holes.
    pub fn normal(&self, position: Vec3) -> Option<Vec3> {
        self.terrains().map(|t| t.normal(position)).find(|n| n.is_finite())
    }
    /// The point on the ground under a world position.
    pub fn ground(&self, position: Vec3) -> Option<Vec3> {
        self.height(position).map(|h| Vec3::new(position.x, h, position.z))
    }
    /// Whether there's a hole in the ground under a world position.
    pub fn is_hole(&self, position: Vec3) -> bool {
        self.terrains().any(|t| t.hole(position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_reads() {
        assert_eq!(TerrainConfig::from_table(&toml::Table::new()).unwrap(), TerrainConfig::default());
        let t: toml::Table = "target = \"Player\"".parse().unwrap();
        assert_eq!(TerrainConfig::from_table(&t).unwrap().target.as_deref(), Some("Player"));
        let bad: toml::Table = "targt = 1".parse().unwrap();
        assert!(TerrainConfig::from_table(&bad).unwrap_err().contains("targt"));
        assert_eq!(Terrain { source: "terrain/hills".into() }.settings_path(), "terrain/hills/terrain.toml");
        assert_eq!(Terrain { source: "terrain/hills/terrain.toml".into() }.settings_path(), "terrain/hills/terrain.toml");
    }
}
