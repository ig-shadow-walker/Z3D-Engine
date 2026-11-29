//! The navmeshes: one per kind of agent, in tiles, built from what's in the scene on worker
//! threads, and rebuilt tile by tile when what they're built from changes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, futures_lite::future};
use z3d_physics::{Collider, RigidBody, Sensor};

use super::config::NavConfig;
use super::detour::{self, AreaBox, Crowd, Filter, Link, NavMesh, TileConfig, TileData};
use super::geometry::{self, Triangles};
use super::{NavArea, NavGeometry, NavIgnore, NavLink, NavObstacle, NavSurface};

pub struct KindState {
    // Dropped before the mesh it steers on.
    pub crowd: Option<Crowd>,
    pub mesh: Option<NavMesh>,
    pub filter: Filter,
}

struct Source {
    tris: Arc<Triangles>,
    aabb: (Vec3, Vec3),
    key: u64,
}

type Built = (usize, IVec2, u64, Result<Option<TileData>, String>);

/// Everything navigation knows: its settings, meshes, crowds and what they're built from.
#[derive(Resource)]
pub struct NavWorld {
    pub config: NavConfig,
    pub kinds: Vec<KindState>,
    pub origin: Vec3,
    pub tile_size: f32,
    pub tiles: IVec2,
    pub top: f32,
    sources: HashMap<Entity, Source>,
    ground: Option<Arc<Triangles>>,
    obstacles: HashMap<Entity, ((Vec3, Vec3), u64)>,
    areas: HashMap<Entity, ((Vec3, Vec3), u8, u64)>,
    links: HashMap<Entity, Link>,
    dirty: HashSet<IVec2>,
    /// Each tile's version: a build that finishes after a newer change is dropped.
    versions: HashMap<IVec2, u64>,
    building: Vec<Task<Built>>,
    /// Changes whenever a tile or the meshes change (drawings and agents follow).
    pub generation: u64,
    /// Changes when the meshes are made anew (agents join the new crowds).
    pub epoch: u64,
    pub built: bool,
    pub pending: usize,
    pub errors: Vec<String>,
    /// Bounds the meshes were made for (Recast space).
    pub bounds: Option<(Vec3, Vec3)>,
    pub draw_cache: Option<(u64, Vec<Vec<([Vec3; 3], u8)>>)>,
}

impl NavWorld {
    pub fn new(config: NavConfig) -> Self {
        let kinds = (0..config.kinds.len()).map(|k| KindState { crowd: None, mesh: None, filter: config.filter(k) }).collect();
        NavWorld {
            config,
            kinds,
            origin: Vec3::ZERO,
            tile_size: 1.0,
            tiles: IVec2::ZERO,
            top: 0.0,
            sources: HashMap::new(),
            ground: None,
            obstacles: HashMap::new(),
            areas: HashMap::new(),
            links: HashMap::new(),
            dirty: HashSet::new(),
            versions: HashMap::new(),
            building: Vec::new(),
            generation: 0,
            epoch: 0,
            built: false,
            pending: 0,
            errors: Vec::new(),
            bounds: None,
            draw_cache: None,
        }
    }

    /// Query extents for a kind: how far from the mesh a point may be and still count.
    pub fn extents(&self, kind: usize) -> Vec3 {
        let k = &self.config.kinds[kind];
        if self.config.two_d { Vec3::new(k.radius * 2.0, 2.0, k.radius * 2.0) } else { Vec3::new(k.radius * 2.0, k.height.max(1.0), k.radius * 2.0) }
    }

    fn tiles_over(&self, (min, max): (Vec3, Vec3), out: &mut HashSet<IVec2>) {
        if self.bounds.is_none() {
            return;
        }
        let border = self.config.kinds.iter().map(|k| k.radius).fold(0.0, f32::max) + self.config.cell * 4.0;
        let lo = ((min.xz() - self.origin.xz() - border) / self.tile_size).floor().as_ivec2().max(IVec2::ZERO);
        let hi = ((max.xz() - self.origin.xz() + border) / self.tile_size).floor().as_ivec2().min(self.tiles - 1);
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                out.insert(IVec2::new(x, y));
            }
        }
    }
}

fn key_of(transform: &GlobalTransform, extra: u64) -> u64 {
    let m = transform.affine();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ extra;
    // To the millimetre (and -0 the same as 0): physics writing back the same place isn't a move.
    for f in m.to_cols_array() {
        let q = (f * 1000.0).round() as i64;
        h = (h ^ q as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn shape_key(shape: &Collider) -> u64 {
    let text = format!("{shape:?}");
    text.bytes().fold(0x9e37_79b9_7f4a_7c15u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// Whether an entity or one above it is a moving body (not walked on; obstacles are marked).
fn moving(entity: Entity, bodies: &Query<&RigidBody>, parents: &Query<&ChildOf>) -> bool {
    std::iter::once(entity).chain(parents.iter_ancestors(entity)).any(|e| matches!(bodies.get(e), Ok(RigidBody::Dynamic | RigidBody::Kinematic)))
}

/// Finds what the meshes are built from, and marks the tiles where it changed.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn gather(
    mut world: ResMut<NavWorld>,
    colliders: Query<(Entity, &Collider, &GlobalTransform, Option<&Mesh3d>, Has<NavIgnore>, Has<NavObstacle>, Option<&NavArea>, Has<NavSurface>, Has<Sensor>)>,
    surfaces: Query<(Entity, &Mesh3d, &GlobalTransform), (With<NavSurface>, Without<Collider>)>,
    geometries: Query<(Entity, &NavGeometry), (Without<Collider>, Without<NavIgnore>)>,
    links: Query<(Entity, &NavLink, &GlobalTransform)>,
    targets: Query<(&Name, &GlobalTransform)>,
    bodies: Query<&RigidBody>,
    parents: Query<&ChildOf>,
    meshes: Option<Res<Assets<Mesh>>>,
) {
    let no_meshes = Assets::<Mesh>::default();
    let meshes = meshes.as_deref().unwrap_or(&no_meshes);
    let world = &mut *world;
    let two_d = world.config.two_d;
    let mut seen = HashSet::new();
    let mut changed: Vec<(Vec3, Vec3)> = Vec::new();
    let mut obstacles_seen = HashSet::new();
    let mut areas_seen = HashSet::new();
    for (entity, shape, transform, mesh, ignore, obstacle, area, surface, sensor) in &colliders {
        if ignore {
            continue;
        }
        let mesh_asset = mesh.and_then(|m| meshes.get(&m.0));
        if obstacle {
            if let Some(b) = geometry::world_box(shape, transform, two_d) {
                obstacles_seen.insert(entity);
                let key = key_of(transform, shape_key(shape));
                if world.obstacles.get(&entity).is_none_or(|(_, k)| *k != key) {
                    if let Some((old, _)) = world.obstacles.insert(entity, (b, key)) {
                        changed.push(old);
                    }
                    changed.push(b);
                }
            }
            continue;
        }
        if let Some(area) = area {
            let id = world.config.area(&area.area);
            match (geometry::world_box(shape, transform, two_d), id) {
                (Some(b), Some(id)) => {
                    areas_seen.insert(entity);
                    let key = key_of(transform, shape_key(shape) ^ id as u64);
                    if world.areas.get(&entity).is_none_or(|(_, _, k)| *k != key) {
                        if let Some((old, _, _)) = world.areas.insert(entity, (b, id, key)) {
                            changed.push(old);
                        }
                        changed.push(b);
                    }
                }
                (_, None) => {
                    let message = format!("NavArea `{}` isn't one of [navigation.areas]", area.area);
                    if !world.errors.contains(&message) {
                        world.errors.push(message);
                    }
                }
                _ => {}
            }
            continue;
        }
        if (sensor && !surface) || (!surface && moving(entity, &bodies, &parents)) {
            continue;
        }
        seen.insert(entity);
        let key = key_of(transform, shape_key(shape) ^ mesh_asset.map_or(0, |_| 1));
        if world.sources.get(&entity).is_some_and(|s| s.key == key) {
            continue;
        }
        let Some(tris) = geometry::collider(shape, transform, mesh_asset, two_d) else { continue };
        let aabb = tris.aabb();
        if let Some(old) = world.sources.insert(entity, Source { tris: Arc::new(tris), aabb, key }) {
            changed.push(old.aabb);
        }
        changed.push(aabb);
    }
    for (entity, mesh, transform) in &surfaces {
        let Some(asset) = meshes.get(&mesh.0) else { continue };
        seen.insert(entity);
        let key = key_of(transform, 7);
        if world.sources.get(&entity).is_some_and(|s| s.key == key) {
            continue;
        }
        let Some(tris) = geometry::mesh(asset, transform) else { continue };
        let tris = if two_d { Triangles { verts: tris.verts.iter().map(|v| Vec3::new(v.x, 0.0, v.y)).collect(), tris: tris.tris } } else { tris };
        let aabb = tris.aabb();
        if let Some(old) = world.sources.insert(entity, Source { tris: Arc::new(tris), aabb, key }) {
            changed.push(old.aabb);
        }
        changed.push(aabb);
    }
    for (entity, geometry) in &geometries {
        seen.insert(entity);
        let key = geometry.version ^ 0x5bd1_e995;
        if world.sources.get(&entity).is_some_and(|s| s.key == key) {
            continue;
        }
        let aabb = geometry.triangles.aabb();
        if let Some(old) = world.sources.insert(entity, Source { tris: geometry.triangles.clone(), aabb, key }) {
            changed.push(old.aabb);
        }
        changed.push(aabb);
    }
    // What went.
    let gone: Vec<Entity> = world.sources.keys().filter(|e| !seen.contains(*e)).copied().collect();
    for e in gone {
        changed.push(world.sources.remove(&e).unwrap().aabb);
    }
    let gone: Vec<Entity> = world.obstacles.keys().filter(|e| !obstacles_seen.contains(*e)).copied().collect();
    for e in gone {
        changed.push(world.obstacles.remove(&e).unwrap().0);
    }
    let gone: Vec<Entity> = world.areas.keys().filter(|e| !areas_seen.contains(*e)).copied().collect();
    for e in gone {
        changed.push(world.areas.remove(&e).unwrap().0);
    }
    // Links: from the entity to its target (an entity's name, or a point).
    let mut new_links = HashMap::new();
    for (entity, link, transform) in &links {
        let start = world.config.to_recast(transform.translation());
        let end = if link.to.is_empty() {
            world.config.to_recast(link.point)
        } else {
            let name = link.to.rsplit(['/', '#']).next().unwrap_or(&link.to);
            match targets.iter().find(|(n, _)| n.as_str() == name) {
                Some((_, t)) => world.config.to_recast(t.translation()),
                None => continue,
            }
        };
        let area = world.config.area(&link.area).unwrap_or(0);
        let radius = if link.radius > 0.0 { link.radius } else { world.config.kinds[0].radius };
        new_links.insert(entity, Link { start: start.to_array(), end: end.to_array(), radius, both_ways: link.both_ways as u8, area, user_id: entity.index().index() });
    }
    for (e, l) in &new_links {
        let same = world.links.get(e).is_some_and(|o| o.start == l.start && o.end == l.end && o.area == l.area && o.both_ways == l.both_ways);
        if !same {
            let s = Vec3::from(l.start);
            changed.push((s - l.radius, s + l.radius));
        }
    }
    for (e, l) in &world.links {
        if !new_links.contains_key(e) {
            let s = Vec3::from(l.start);
            changed.push((s - l.radius, s + l.radius));
        }
    }
    world.links = new_links;

    if world.sources.is_empty() && world.bounds.is_none() {
        return;
    }
    // The meshes' bounds: the settings', or around what's there.
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for s in world.sources.values() {
        lo = lo.min(s.aabb.0);
        hi = hi.max(s.aabb.1);
    }
    let wanted = match world.config.bounds {
        Some((a, b)) if two_d => (Vec3::new(a.x, -1.0, a.y), Vec3::new(b.x, geometry::WALL_2D - 1.0, b.y)),
        Some(b) => b,
        None if two_d => {
            let margin = world.config.kinds.iter().map(|k| k.radius).fold(0.0, f32::max) * 6.0;
            (Vec3::new(lo.x - margin, -1.0, lo.z - margin), Vec3::new(hi.x + margin, geometry::WALL_2D - 1.0, hi.z + margin))
        }
        None => (lo - Vec3::splat(0.5), hi + Vec3::splat(0.5)),
    };
    let outside = world.bounds.is_none_or(|(a, b)| wanted.0.cmplt(a - 0.01).any() || wanted.1.cmpgt(b + 0.01).any());
    if outside {
        reset(world, wanted);
        return;
    }
    for b in changed {
        let mut tiles = std::mem::take(&mut world.dirty);
        world.tiles_over(b, &mut tiles);
        world.dirty = tiles;
    }
}

/// Makes the meshes anew for new bounds: every tile dirty.
fn reset(world: &mut NavWorld, bounds: (Vec3, Vec3)) {
    let c = &world.config;
    world.tile_size = c.tile as f32 * c.cell;
    world.origin = bounds.0;
    world.top = bounds.1.y;
    let extent = bounds.1 - bounds.0;
    world.tiles = IVec2::new((extent.x / world.tile_size).ceil().max(1.0) as i32, (extent.z / world.tile_size).ceil().max(1.0) as i32);
    world.bounds = Some(bounds);
    world.ground = if c.two_d { Some(Arc::new(geometry::ground_2d(bounds.0.xz(), bounds.1.xz()))) } else { None };
    let max_tiles = (world.tiles.x * world.tiles.y).max(1);
    let errors = &mut world.errors;
    for (k, state) in world.kinds.iter_mut().enumerate() {
        state.crowd = None;
        state.mesh = NavMesh::new(bounds.0, world.tile_size, max_tiles);
        if state.mesh.is_none() {
            errors.push(format!("couldn't make a navmesh for {} tiles", max_tiles));
            continue;
        }
        let radius = c.kinds[k].radius;
        state.crowd = Crowd::new(state.mesh.as_ref().unwrap(), 512, radius * 1.5, &state.filter);
    }
    world.dirty = (0..world.tiles.x).flat_map(|x| (0..world.tiles.y).map(move |y| IVec2::new(x, y))).collect();
    world.versions.clear();
    world.built = false;
    world.epoch += 1;
    world.generation += 1;
}

/// Starts building dirty tiles on worker threads, and puts finished ones in.
pub fn build(mut world: ResMut<NavWorld>) {
    let world = &mut *world;
    // Finished builds.
    let mut done = Vec::new();
    world.building.retain_mut(|task| match block_on(future::poll_once(task)) {
        Some(result) => {
            done.push(result);
            false
        }
        None => true,
    });
    for (kind, tile, version, result) in done {
        if world.versions.get(&tile).copied().unwrap_or(0) != version {
            continue;
        }
        match result {
            Ok(data) => {
                if let Some(mesh) = world.kinds[kind].mesh.as_mut() {
                    mesh.set_tile(tile.x, tile.y, data);
                    world.generation += 1;
                }
            }
            Err(e) => {
                if !world.errors.contains(&e) {
                    world.errors.push(e);
                }
            }
        }
    }
    world.pending = world.building.len();
    if world.pending == 0 && world.dirty.is_empty() && world.bounds.is_some() {
        world.built = true;
    }
    if world.dirty.is_empty() || world.bounds.is_none() {
        return;
    }
    let pool = AsyncComputeTaskPool::get();
    let mut tiles: Vec<IVec2> = world.dirty.drain().collect();
    tiles.sort_by_key(|t| (t.y, t.x));
    let (lo, hi) = world.bounds.unwrap();
    for tile in tiles {
        let version = world.versions.get(&tile).copied().unwrap_or(0) + 1;
        world.versions.insert(tile, version);
        let tmin = world.origin.xz() + tile.as_vec2() * world.tile_size;
        let tmax = tmin + world.tile_size;
        for (k, kind) in world.config.kinds.iter().enumerate() {
            let border = ((kind.radius / world.config.cell).ceil() + 3.0) * world.config.cell;
            let (gmin, gmax) = (tmin - border, tmax + border);
            let overlaps = |(a, b): (Vec3, Vec3)| a.x <= gmax.x && b.x >= gmin.x && a.z <= gmax.y && b.z >= gmin.y;
            let mut verts: Vec<f32> = Vec::new();
            let mut tris: Vec<i32> = Vec::new();
            let mut add = |t: &Triangles| {
                let base = (verts.len() / 3) as i32;
                for v in &t.verts {
                    verts.extend_from_slice(&[v.x, v.y, v.z]);
                }
                for tri in &t.tris {
                    tris.extend_from_slice(&[base + tri[0] as i32, base + tri[1] as i32, base + tri[2] as i32]);
                }
            };
            if let Some(g) = &world.ground {
                add(g);
            }
            for s in world.sources.values() {
                if overlaps(s.aabb) {
                    add(&s.tris);
                }
            }
            let mut boxes: Vec<AreaBox> = Vec::new();
            for (b, _) in world.obstacles.values() {
                if overlaps(*b) {
                    boxes.push(AreaBox { bmin: b.0.to_array(), bmax: b.1.to_array(), area: 0 });
                }
            }
            for (b, id, _) in world.areas.values() {
                if overlaps(*b) {
                    boxes.push(AreaBox { bmin: b.0.to_array(), bmax: b.1.to_array(), area: *id });
                }
            }
            let links: Vec<Link> = world.links.values().copied().collect();
            let config = TileConfig {
                cell_size: world.config.cell,
                cell_height: world.config.cell_height,
                agent_radius: kind.radius,
                agent_height: kind.height,
                agent_climb: kind.climb,
                agent_slope: kind.slope,
                tile_cells: world.config.tile as i32,
                tile_x: tile.x,
                tile_y: tile.y,
                bmin: [tmin.x, lo.y, tmin.y],
                bmax: [tmax.x, hi.y, tmax.y],
            };
            world.building.push(pool.spawn(async move { (k, tile, version, detour::build_tile(&config, &verts, &tris, &boxes, &links)) }));
        }
    }
    world.pending = world.building.len();
    world.built = false;
}

/// Builds every pending tile now, on this thread (for tests and playtests that need the mesh at once).
pub fn finish_now(world: &mut NavWorld) {
    while !world.building.is_empty() {
        let tasks = std::mem::take(&mut world.building);
        let results: Vec<Built> = tasks.into_iter().map(block_on).collect();
        for (kind, tile, version, result) in results {
            if world.versions.get(&tile).copied().unwrap_or(0) != version {
                continue;
            }
            if let (Ok(data), Some(mesh)) = (result, world.kinds[kind].mesh.as_mut()) {
                mesh.set_tile(tile.x, tile.y, data);
                world.generation += 1;
            }
        }
    }
    world.pending = 0;
    world.built = world.dirty.is_empty();
}
