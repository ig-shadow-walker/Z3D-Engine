//! Terrain collision: static heightfield colliders built from the terrain's data, a port of
//! Terrain3D's `Terrain3DCollision` (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos,
//! and Contributors; see LICENSE-Terrain3D.txt) onto z3d's physics, so it works with whichever
//! engine a game picks (Rapier, Avian, Jolt or PhysX).
//!
//! `terrain.toml`'s `[collision]` (see FORMAT.md and [`CollisionSettings`]) picks the mode:
//!
//! - `full`: one heightfield per region, `region_size + 1` vertices a side (the last row and
//!   column are the next region's first, so neighbours meet without a seam).
//! - `dynamic`: heightfields of `shape_size` vertices only within `radius` vertices of the
//!   target ([`TerrainTarget`](super::TerrainTarget), the `[terrain] target`, else the camera),
//!   added and dropped as it moves, on Terrain3D's grid.
//! - `off`.
//!
//! Each piece is an entity with `RigidBody::Static`, `Collider::Heightfield`, the settings'
//! `CollisionLayers`, `Friction` and `Restitution`. Its surface is the drawn one: every vertex
//! at the height the mesh puts it ([`TerrainData::mesh_vertex_height`], with the flat
//! background blended in at region edges), each square split along the same diagonal as the
//! mesh's, and holes taking away the triangles around a hole vertex, as the shader drops them.
//!
//! When the data changes (live reload now, editing later) the pieces are rebuilt once changes
//! stop for `rebuild_delay` seconds, since a heightfield can only be rebuilt whole. Pieces
//! whose vertices came out the same are left alone. Without a 3D physics engine (`[physics]` in
//! z3d.toml) there's no collision.
//!
//! The same vertices ([`Block`]) give the navmesh its ground (`navmesh.rs`).

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use z3d_physics::{Collider, CollisionLayers, Friction, PhysicsSettings, Restitution, RigidBody};

use super::control::{is_hole, is_nav};
use super::data::{Region, TerrainData, lerp, smoothstep};
use super::settings::{CollisionMode, CollisionSettings, WorldBackground};
use super::{Config, TerrainHandle, TerrainTarget};

/// Adds terrain collision (and, with navigation, the navmesh's ground) to the terrain plugin.
pub(super) fn plugin(app: &mut App) {
    #[cfg(feature = "navigation")]
    app.register_type::<super::navmesh::TerrainNavChunk>();
    app.register_type::<TerrainCollider>().add_observer(on_ground_removed).add_systems(
        Update,
        (
            track_changes,
            update_collision,
            #[cfg(feature = "navigation")]
            super::navmesh::update_navmesh,
        )
            .chain()
            .after(super::load_terrains),
    );
}

// ---- The terrain's vertices ----

/// A vertex in a hole (its triangles are gone).
const HOLE: u8 = 1;
/// A vertex the control map marks walkable for navigation.
const NAV: u8 = 2;
/// A vertex outside every region (the background).
const OUTSIDE: u8 = 4;

/// The terrain's vertices over a square of the vertex grid, at the heights it draws them: what a
/// collision piece and the navmesh's ground are made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// The first vertex's place on the vertex grid (world X and Z over `vertex_spacing`).
    pub origin: IVec2,
    /// Squares along each side: there are `size + 1` vertices a side.
    pub size: u32,
    /// Metres between vertices.
    pub spacing: f32,
    /// Heights, row by row from -Z (`row * (size + 1) + column`), as the mesh draws them. Always
    /// finite: a hole has no height, so it takes the lowest height in the block, which keeps
    /// the collider's height range (and so Jolt's and PhysX's 16-bit precision) tight.
    pub heights: Vec<f32>,
    flags: Vec<u8>,
}

impl Block {
    /// The vertices from `origin` (a vertex grid position) over `size` squares each way.
    ///
    /// Inside regions, a vertex is at [`TerrainData::mesh_vertex_height`] (with the flat
    /// background's blend at region edges), or a hole. Outside regions it's the background:
    /// flat at `ground_level` (the `noise` background's hills are the shader's alone), or
    /// nothing (a hole) with `world_background = "none"`, as the mesh draws it.
    pub fn sample(data: &TerrainData, origin: IVec2, size: u32) -> Block {
        let n = size as i32 + 1;
        let rs = data.region_size() as i32;
        let material = &data.settings.material;
        let background = material.world_background;
        let ground = material.ground_level;

        // What each column and row shares, worked out once: its region, its pixel there, and
        // its terms of the region blend, exactly as `TerrainData::region_blend` works them out
        // (so the heights are the same to the bit; a test checks).
        struct Axis {
            location: i32,
            pixel: u32,
            cells: (i32, i32),
            weight: f32,
        }
        let blend_factor = 2.0 + 126.0 * (1.0 - material.region_blend);
        let axis = |v: i32| -> Axis {
            let uv = v as f32 / rs as f32 - 0.5011;
            let f = (uv - uv.floor()).clamp(1e-8, 1.0 - 1e-8);
            Axis {
                location: v.div_euclid(rs),
                pixel: v.rem_euclid(rs) as u32,
                cells: (uv.floor() as i32, (uv + 1.0).floor() as i32),
                weight: 1.0 / (1.0 + (blend_factor * ((1.0 - f) / f).ln()).exp()),
            }
        };
        let columns: Vec<Axis> = (0..n).map(|c| axis(origin.x + c)).collect();
        let rows: Vec<Axis> = (0..n).map(|r| axis(origin.y + r)).collect();

        // The regions the block covers, looked up once.
        let (lx0, lz0) = (columns[0].location, rows[0].location);
        let lw = (columns[n as usize - 1].location - lx0 + 1) as usize;
        let lh = (rows[n as usize - 1].location - lz0 + 1) as usize;
        let mut regions: Vec<Option<&Region>> = Vec::with_capacity(lw * lh);
        for lz in 0..lh {
            for lx in 0..lw {
                regions.push(data.region(IVec2::new(lx0 + lx as i32, lz0 + lz as i32)));
            }
        }
        let present = |x: i32, z: i32| -> f32 {
            TerrainData::region_map_index(IVec2::new(x, z)).map_or(0.0, |i| if data.region_map()[i] > 0 { 1.0 } else { 0.0 })
        };

        let count = (n * n) as usize;
        let mut heights = Vec::with_capacity(count);
        let mut flags = Vec::with_capacity(count);
        let mut lowest = f32::MAX;
        for row in &rows {
            for column in &columns {
                let region = regions[(row.location - lz0) as usize * lw + (column.location - lx0) as usize];
                let Some(region) = region else {
                    if background == WorldBackground::None {
                        heights.push(f32::NAN);
                        flags.push(OUTSIDE | HOLE);
                    } else {
                        heights.push(ground);
                        flags.push(OUTSIDE);
                        lowest = lowest.min(ground);
                    }
                    continue;
                };
                let i = (row.pixel * region.size + column.pixel) as usize;
                let control = region.control[i];
                let nav = if is_nav(control) { NAV } else { 0 };
                let mut height = region.height[i];
                if is_hole(control) || !height.is_finite() {
                    heights.push(f32::NAN);
                    flags.push(HOLE | nav);
                    continue;
                }
                if background != WorldBackground::None {
                    // `TerrainData::region_blend`, its column and row terms put together.
                    let (cx, cz) = (column.cells, row.cells);
                    let a = present(cx.0, cz.1);
                    let b = present(cx.1, cz.1);
                    let c = present(cx.1, cz.0);
                    let d = present(cx.0, cz.0);
                    let blend = lerp(lerp(d, c, column.weight), lerp(a, b, column.weight), row.weight);
                    height = lerp(height, ground, smoothstep(0.0, 1.0, (1.0 - blend) * 2.0));
                }
                heights.push(height);
                flags.push(nav);
                lowest = lowest.min(height);
            }
        }
        let fill = if lowest == f32::MAX { 0.0 } else { lowest };
        for h in heights.iter_mut().filter(|h| h.is_nan()) {
            *h = fill;
        }
        Block { origin, size, spacing: data.vertex_spacing(), heights, flags }
    }

    /// A whole region: its `region_size` squares each way, and the next region's first row and
    /// column to close the last squares.
    pub fn region(data: &TerrainData, location: IVec2) -> Block {
        let rs = data.region_size();
        Block::sample(data, location * rs as i32, rs)
    }

    /// Vertices along a side.
    pub fn width(&self) -> u32 {
        self.size + 1
    }
    fn index(&self, column: u32, row: u32) -> usize {
        (row * self.width() + column) as usize
    }
    pub fn height(&self, column: u32, row: u32) -> f32 {
        self.heights[self.index(column, row)]
    }
    pub fn hole(&self, column: u32, row: u32) -> bool {
        self.flags[self.index(column, row)] & HOLE != 0
    }
    /// Whether the control map marks the vertex walkable (never outside regions).
    pub fn navigation(&self, column: u32, row: u32) -> bool {
        self.flags[self.index(column, row)] & NAV != 0
    }
    pub fn outside(&self, column: u32, row: u32) -> bool {
        self.flags[self.index(column, row)] & OUTSIDE != 0
    }
    /// Whether any vertex is in a region (else there's nothing to collide with here).
    pub fn in_region(&self) -> bool {
        self.flags.iter().any(|f| f & OUTSIDE == 0)
    }
    /// Whether any vertex in a region is painted walkable.
    pub fn any_navigation(&self) -> bool {
        self.flags.iter().any(|f| f & NAV != 0)
    }
    /// Whether every vertex is a hole.
    pub fn all_holes(&self) -> bool {
        self.flags.iter().all(|f| f & HOLE != 0)
    }
    /// A vertex's place in the world.
    pub fn world(&self, column: u32, row: u32) -> Vec3 {
        let v = self.origin + IVec2::new(column as i32, row as i32);
        Vec3::new(v.x as f32 * self.spacing, self.height(column, row), v.y as f32 * self.spacing)
    }

    /// The block as a heightfield collider, and where its entity goes: z3d's heightfield grid is
    /// centred on its entity, so that's the block's middle, at height 0. Columns run along X and
    /// rows along Z from the block's first vertex, as the terrain's maps do.
    pub fn collider(&self) -> (Collider, Transform) {
        let holes: Vec<bool> = self.flags.iter().map(|f| f & HOLE != 0).collect();
        let half = self.size as f32 / 2.0;
        let middle = Vec3::new((self.origin.x as f32 + half) * self.spacing, 0.0, (self.origin.y as f32 + half) * self.spacing);
        let collider = Collider::Heightfield {
            heights: self.heights.clone(),
            columns: self.width(),
            rows: self.width(),
            scale: Vec3::new(self.spacing, 1.0, self.spacing),
            holes: if holes.iter().any(|h| *h) { holes } else { Vec::new() },
        };
        (collider, Transform::from_translation(middle))
    }

    /// A number that changes when what's built from the block would: its place, spacing,
    /// heights and holes (and, with `navigation`, the walkable marks).
    pub fn fingerprint(&self, navigation: bool) -> u64 {
        let mut h = Hash::new();
        h.add(self.origin.x as u32 as u64 | (self.origin.y as u32 as u64) << 32);
        h.add(u64::from(self.size) | u64::from(self.spacing.to_bits()) << 32);
        for chunk in self.heights.chunks(2) {
            h.add(u64::from(chunk[0].to_bits()) | chunk.get(1).map_or(0, |v| u64::from(v.to_bits()) << 32));
        }
        let mask = if navigation { HOLE | NAV } else { HOLE };
        for chunk in self.flags.chunks(8) {
            h.add(chunk.iter().enumerate().fold(0u64, |a, (i, f)| a | u64::from(f & mask) << (i * 8)));
        }
        h.0
    }
}

/// A quick hash for fingerprints (FxHash's mix): not for anything an attacker picks.
pub(super) struct Hash(pub u64);

impl Hash {
    pub fn new() -> Self {
        Hash(0x243f_6a88_85a3_08d3)
    }
    pub fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// A region's collider as `full` mode builds it, and where its entity goes. `None` where there's
/// no region, or the region is all holes.
pub fn region_collider(data: &TerrainData, location: IVec2) -> Option<(Collider, Transform)> {
    if !data.has_region(location) {
        return None;
    }
    let block = Block::region(data, location);
    (!block.all_holes()).then(|| block.collider())
}

/// The height of the terrain's triangles under a world position (X and Z): what a ray straight
/// down meets on the collider and the drawn mesh. Between vertices it's flat on each triangle,
/// where [`TerrainData::surface_height`] blends the four corners; the two agree on vertices and
/// on planar ground. NaN in holes and where there's no ground.
pub fn triangle_height(data: &TerrainData, position: Vec3) -> f32 {
    let p = Vec2::new(position.x, position.z) / data.vertex_spacing();
    let cell = p.floor().as_ivec2();
    let block = Block::sample(data, cell, 1);
    if !block.in_region() {
        return f32::NAN;
    }
    let f = p - cell.as_vec2();
    let h = |c: u32, r: u32| block.height(c, r);
    // The diagonal runs from (0, 0) to (1, 1): above it (+Z side) the triangle has corner
    // (0, 1), below it corner (1, 0).
    if f.y >= f.x {
        if block.hole(0, 0) || block.hole(1, 1) || block.hole(0, 1) {
            return f32::NAN;
        }
        h(0, 0) + (h(1, 1) - h(0, 1)) * f.x + (h(0, 1) - h(0, 0)) * f.y
    } else {
        if block.hole(0, 0) || block.hole(1, 1) || block.hole(1, 0) {
            return f32::NAN;
        }
        h(0, 0) + (h(1, 0) - h(0, 0)) * f.x + (h(1, 1) - h(1, 0)) * f.y
    }
}

// ---- Rebuilding when the data changes ----

/// Holds a rebuild back while changes keep coming, and lets it through once they've stopped for
/// a while.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Debounce {
    changed_at: Option<f64>,
}

impl Debounce {
    /// Something changed at `now` (seconds).
    pub fn changed(&mut self, now: f64) {
        self.changed_at = Some(now);
    }
    /// Whether a change is waiting.
    pub fn waiting(&self) -> bool {
        self.changed_at.is_some()
    }
    /// Whether it's time to rebuild: something changed, then nothing for `delay` seconds. Once
    /// it says yes, it waits for the next change.
    pub fn due(&mut self, now: f64, delay: f64) -> bool {
        match self.changed_at {
            Some(at) if now - at >= delay => {
                self.changed_at = None;
                true
            }
            _ => false,
        }
    }
}

/// A piece built from the terrain: its entity, and the fingerprint of the vertices it was built
/// from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Piece {
    pub entity: Entity,
    pub fingerprint: u64,
}

/// What z3d has built from a terrain's data to collide with and to walk on (it adds this to every
/// loaded terrain): collision pieces and navmesh ground.
#[derive(Component, Default)]
pub struct TerrainGround {
    /// The data it's built from.
    data: Option<AssetId<TerrainData>>,
    debounce: Debounce,
    /// Rebuild this frame (the data's new, or changes have stopped).
    pub(super) due: bool,
    /// Regions' vertices sampled this frame, shared by collision and navigation.
    blocks: HashMap<IVec2, Block>,
    /// Collision pieces, by their first vertex.
    pieces: HashMap<IVec2, Piece>,
    /// The settings the pieces were made with.
    made_for: Option<CollisionSettings>,
    /// The target's snapped place when `dynamic` pieces were last placed.
    last_snapped: Option<IVec2>,
    /// Navmesh ground, by its first vertex.
    pub(super) nav_chunks: HashMap<IVec2, Piece>,
    /// Whether the navmesh ground has been built since the data last changed.
    pub(super) nav_built: bool,
}

impl TerrainGround {
    /// The collision pieces: each one's first vertex (on the vertex grid) and entity.
    pub fn collision_pieces(&self) -> impl Iterator<Item = (IVec2, Entity)> + '_ {
        self.pieces.iter().map(|(at, p)| (*at, p.entity))
    }
    /// The navmesh ground's entities (each with a `NavGeometry`), by first vertex.
    pub fn nav_chunks(&self) -> impl Iterator<Item = (IVec2, Entity)> + '_ {
        self.nav_chunks.iter().map(|(at, p)| (*at, p.entity))
    }
    /// Whether a change is waiting for the rebuild delay to pass.
    pub fn rebuild_waiting(&self) -> bool {
        self.debounce.waiting()
    }
    /// A region's vertices, sampled once a frame.
    pub(super) fn block(&mut self, data: &TerrainData, location: IVec2) -> &Block {
        self.blocks.entry(location).or_insert_with(|| Block::region(data, location))
    }
}

/// A collision piece of a terrain (z3d makes them).
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Debug)]
pub struct TerrainCollider {
    /// The terrain it's part of.
    pub terrain: Entity,
}

fn on_ground_removed(event: On<Remove<TerrainGround>>, grounds: Query<&TerrainGround>, mut commands: Commands) {
    if let Ok(ground) = grounds.get(event.entity) {
        for piece in ground.pieces.values().chain(ground.nav_chunks.values()) {
            commands.entity(piece.entity).try_despawn();
        }
    }
}

/// Notes each terrain's data changing, and says when it's time to rebuild: at once for new data,
/// else once changes have stopped for `rebuild_delay` seconds (on the real clock, so a paused game
/// rebuilds too).
fn track_changes(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut events: MessageReader<AssetEvent<TerrainData>>,
    data: Res<Assets<TerrainData>>,
    mut terrains: Query<(Entity, &TerrainHandle, Option<&mut TerrainGround>)>,
) {
    let modified: HashSet<AssetId<TerrainData>> = events.read().filter_map(|e| if let AssetEvent::Modified { id } = e { Some(*id) } else { None }).collect();
    let now = time.elapsed_secs_f64();
    for (entity, handle, ground) in &mut terrains {
        let Some(terrain) = data.get(&handle.0) else { continue };
        let id = handle.0.id();
        let Some(mut ground) = ground else {
            commands.entity(entity).insert(TerrainGround { data: Some(id), due: true, ..default() });
            continue;
        };
        ground.blocks.clear();
        ground.due = false;
        if ground.data != Some(id) {
            // Another terrain in this entity: everything anew.
            ground.data = Some(id);
            ground.debounce = Debounce::default();
            ground.made_for = None;
            ground.due = true;
            continue;
        }
        if modified.contains(&id) {
            ground.debounce.changed(now);
        }
        if ground.debounce.due(now, f64::from(terrain.settings.collision.rebuild_delay)) {
            ground.due = true;
        }
        if ground.due {
            ground.nav_built = false;
        }
    }
}

/// Where the dynamic collision follows: the `TerrainTarget`, the `[terrain] target` by name, else
/// the active camera (as the clipmap does).
type Targets<'w, 's> = (
    Query<'w, 's, &'static GlobalTransform, With<TerrainTarget>>,
    Query<'w, 's, (&'static Name, &'static GlobalTransform)>,
    Query<'w, 's, (&'static Camera, &'static GlobalTransform), With<Camera3d>>,
);

fn target_position(config: &Config, (targets, named, cameras): &Targets) -> Vec3 {
    targets
        .iter()
        .next()
        .or_else(|| config.0.target.as_ref().and_then(|name| named.iter().find(|(n, _)| n.as_str() == name).map(|(_, g)| g)))
        .or_else(|| cameras.iter().filter(|(c, _)| c.is_active).max_by_key(|(c, _)| c.order).map(|(_, g)| g))
        .map(GlobalTransform::translation)
        .unwrap_or(Vec3::ZERO)
}

/// The vertex grid place of the dynamic piece grid's centre: the target over the spacing,
/// rounded to the nearest multiple of `shape_size` (Terrain3D's `_snap_to_grid`).
fn snap(target: Vec3, spacing: f32, shape_size: u32) -> IVec2 {
    let s = shape_size as f32;
    let p = target / spacing;
    IVec2::new((p.x / s + 0.5).floor() as i32, (p.z / s + 0.5).floor() as i32) * shape_size as i32
}

/// The first vertices of the dynamic pieces around a snapped target: the cells of Terrain3D's grid
/// whose centres are within `radius` of it.
pub fn dynamic_pieces(snapped: IVec2, radius: u32, shape_size: u32) -> Vec<IVec2> {
    let size = shape_size as i32;
    // Terrain3D's grid: radius * 2 / shape_size cells, rounded up to a multiple of 4.
    let width = ((radius * 2 / shape_size + 3) & !3) as i32;
    let corner = snapped - IVec2::splat(width / 2) * size;
    let r2 = i64::from(radius) * i64::from(radius);
    let mut out = Vec::new();
    for z in 0..width {
        for x in 0..width {
            let first = corner + IVec2::new(x, z) * size;
            let d = (first + IVec2::splat(size / 2) - snapped).as_i64vec2();
            if d.length_squared() <= r2 {
                out.push(first);
            }
        }
    }
    out
}

/// Builds and rebuilds each terrain's collision pieces.
#[allow(clippy::type_complexity)]
fn update_collision(
    mut commands: Commands,
    physics: Option<Res<PhysicsSettings>>,
    config: Res<Config>,
    data: Res<Assets<TerrainData>>,
    mut terrains: Query<(Entity, &TerrainHandle, &mut TerrainGround)>,
    targets: Targets,
) {
    let physics_3d = physics.is_some_and(|p| p.dimensions == 3);
    for (entity, handle, mut ground) in &mut terrains {
        let Some(terrain) = data.get(&handle.0) else { continue };
        let settings = &terrain.settings.collision;
        if !physics_3d || settings.mode == CollisionMode::Off {
            for (_, piece) in ground.pieces.drain() {
                commands.entity(piece.entity).try_despawn();
            }
            ground.made_for = None;
            continue;
        }
        let mut rebuild = ground.due;
        if ground.made_for.as_ref() != Some(settings) {
            // New settings: new pieces.
            for (_, piece) in ground.pieces.drain() {
                commands.entity(piece.entity).try_despawn();
            }
            ground.made_for = Some(settings.clone());
            ground.last_snapped = None;
            rebuild = true;
        }
        let spacing = terrain.vertex_spacing();
        let wanted: Vec<(IVec2, u32)> = match settings.mode {
            CollisionMode::Full => {
                if !rebuild {
                    continue;
                }
                let rs = terrain.region_size();
                terrain.region_locations().iter().map(|l| (*l * rs as i32, rs)).collect()
            }
            CollisionMode::Dynamic => {
                let snapped = snap(target_position(&config, &targets), spacing, settings.shape_size);
                if !rebuild && ground.last_snapped == Some(snapped) {
                    continue;
                }
                ground.last_snapped = Some(snapped);
                dynamic_pieces(snapped, settings.radius, settings.shape_size).into_iter().map(|p| (p, settings.shape_size)).collect()
            }
            CollisionMode::Off => unreachable!(),
        };
        let keep: HashSet<IVec2> = wanted.iter().map(|(p, _)| *p).collect();
        ground.pieces.retain(|at, piece| {
            let stays = keep.contains(at);
            if !stays {
                commands.entity(piece.entity).try_despawn();
            }
            stays
        });
        let rs = terrain.region_size();
        for (first, size) in wanted {
            if !rebuild && ground.pieces.contains_key(&first) {
                continue;
            }
            let block = if size == rs && first.rem_euclid(IVec2::splat(rs as i32)) == IVec2::ZERO {
                ground.block(terrain, first.div_euclid(IVec2::splat(rs as i32))).clone()
            } else {
                Block::sample(terrain, first, size)
            };
            if !block.in_region() || block.all_holes() {
                if let Some(old) = ground.pieces.remove(&first) {
                    commands.entity(old.entity).try_despawn();
                }
                continue;
            }
            let fingerprint = block.fingerprint(false);
            if ground.pieces.get(&first).is_some_and(|p| p.fingerprint == fingerprint) {
                continue;
            }
            let (collider, transform) = block.collider();
            let parts = (
                collider,
                transform,
                // Placed now, not when transforms are next worked out: an engine that adds the body
                // before then (Jolt, PhysX) would otherwise put it at the origin for a step.
                GlobalTransform::from(transform),
                RigidBody::Static,
                CollisionLayers { member_of: settings.member_of, collides_with: settings.collides_with },
                Friction(settings.friction),
                Restitution(settings.restitution),
                TerrainCollider { terrain: entity },
            );
            match ground.pieces.get_mut(&first) {
                Some(piece) => {
                    commands.entity(piece.entity).insert(parts);
                    piece.fingerprint = fingerprint;
                }
                None => {
                    let e = commands.spawn((Name::new(format!("Terrain collision ({}, {})", first.x, first.y)), parts)).id();
                    // Navigation takes the terrain's ground straight from its data (with the
                    // control map's walkable marks), not from these.
                    #[cfg(feature = "navigation")]
                    commands.entity(e).insert(crate::navigation::NavIgnore);
                    ground.pieces.insert(first, Piece { entity: e, fingerprint });
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::terrain::control::Control;
    use crate::terrain::settings::TerrainSettings;

    /// A terrain of `region_size` regions at these locations, with smooth hills (so heights
    /// differ at every vertex and between regions).
    pub fn hills(region_size: u32, spacing: f32, locations: &[IVec2], background: WorldBackground) -> TerrainData {
        let mut s = TerrainSettings { region_size, vertex_spacing: spacing, ..Default::default() };
        s.material.world_background = background;
        let mut t = TerrainData::new(s);
        for l in locations {
            let mut region = Region::blank(*l, region_size);
            for pz in 0..region_size {
                for px in 0..region_size {
                    let v = *l * region_size as i32 + IVec2::new(px as i32, pz as i32);
                    let (x, z) = (v.x as f32 * spacing, v.y as f32 * spacing);
                    region.height[(pz * region_size + px) as usize] = 3.0 + 2.0 * (x * 0.11).sin() + 1.5 * (z * 0.07).cos() + 0.02 * x;
                }
            }
            t.add_region(region).unwrap();
        }
        t
    }

    #[test]
    fn a_region_block_is_its_vertices_in_order() {
        let mut t = hills(64, 2.0, &[IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(-1, -1)], WorldBackground::None);
        t.set_hole(Vec3::new(10.0 * 2.0, 0.0, 6.0 * 2.0), true);
        let b = Block::region(&t, IVec2::new(0, 0));
        assert_eq!((b.origin, b.size, b.width()), (IVec2::ZERO, 64, 65));
        // Row by row from -Z, each row from -X: (column, row) is vertex (column, row).
        for (c, r) in [(0, 0), (5, 0), (0, 7), (63, 63), (31, 2)] {
            let v = IVec2::new(c as i32, r as i32);
            assert_eq!(b.height(c, r), t.mesh_vertex_height(0, false, v), "({c}, {r})");
            assert_eq!(b.world(c, r), Vec3::new(c as f32 * 2.0, t.mesh_vertex_height(0, false, v), r as f32 * 2.0));
        }
        // The last column is the next region's first; the last row has no region below it
        // (and the background is "none"): holes.
        assert_eq!(b.height(64, 10), t.mesh_vertex_height(0, false, IVec2::new(64, 10)));
        assert!(!b.hole(64, 10) && !b.outside(64, 10));
        assert!(b.hole(10, 64) && b.outside(10, 64));
        // The hole maps through, with the block's lowest height standing in.
        assert!(b.hole(10, 6) && !b.hole(11, 6));
        let lowest = b.heights.iter().enumerate().filter(|(i, _)| b.flags[*i] & HOLE == 0).map(|(_, h)| *h).fold(f32::MAX, f32::min);
        assert_eq!(b.height(10, 6), lowest);
        // A region elsewhere starts at its own corner.
        let w = Block::region(&t, IVec2::new(-1, -1));
        assert_eq!(w.origin, IVec2::new(-64, -64));
        assert_eq!(w.world(0, 0).xz(), Vec2::new(-128.0, -128.0));
    }

    #[test]
    fn heights_match_the_drawn_mesh_with_the_flat_background() {
        // The flat background blends region edges to ground level; a missing neighbour (+Z of
        // (0, 0)) and wide blending make every kind of edge.
        let mut t = hills(64, 1.0, &[IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(1, 1)], WorldBackground::Flat);
        t.settings.material.ground_level = -4.0;
        for blend in [0.25, 1.0] {
            t.settings.material.region_blend = blend;
            let b = Block::sample(&t, IVec2::new(-3, -3), 140);
            for r in 0..b.width() {
                for c in 0..b.width() {
                    let v = b.origin + IVec2::new(c as i32, r as i32);
                    let drawn = t.mesh_vertex_height(0, false, v);
                    if b.outside(c, r) {
                        assert!(drawn.is_nan());
                        assert_eq!(b.height(c, r), -4.0, "the background is at ground level");
                    } else {
                        assert_eq!(b.height(c, r).to_bits(), drawn.to_bits(), "vertex {v} at blend {blend}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_region_collider_lines_up_with_the_data() {
        let mut t = hills(64, 2.0, &[IVec2::new(0, 0), IVec2::new(-1, 0)], WorldBackground::None);
        t.set_hole(Vec3::new(-40.0, 0.0, 20.0), true);
        let location = IVec2::new(-1, 0);
        let (collider, transform) = region_collider(&t, location).unwrap();
        let Collider::Heightfield { columns, rows, scale, ref holes, .. } = collider else { panic!() };
        assert_eq!((columns, rows, scale), (65, 65, Vec3::new(2.0, 1.0, 2.0)));
        // Centred on the region's middle: region (-1, 0) spans x -128..0, z 0..128.
        assert_eq!(transform.translation, Vec3::new(-64.0, 0.0, 64.0));
        for (c, r) in [(0, 0), (64, 0), (0, 64), (64, 64), (17, 40)] {
            let world = transform.translation + collider.heightfield_point(c, r).unwrap();
            let v = location * 64 + IVec2::new(c as i32, r as i32);
            assert_eq!(world.xz(), v.as_vec2() * 2.0, "sample ({c}, {r})");
            let drawn = t.mesh_vertex_height(0, false, v);
            if drawn.is_finite() {
                assert_eq!(world.y, drawn);
            }
        }
        // The hole at world (-40, 20) is vertex (-20, 10): sample (44, 10).
        let hole = |c: u32, r: u32| holes[(r * 65 + c) as usize];
        assert!(hole(44, 10) && !hole(45, 10) && !hole(44, 11));
        // The last row has no region below (background "none"): holes too.
        assert!(hole(3, 64));
        assert!(region_collider(&t, IVec2::new(5, 5)).is_none());
        // A region that's all holes collides with nothing.
        let mut holey = hills(64, 1.0, &[IVec2::ZERO], WorldBackground::None);
        let region = holey.region_mut(IVec2::ZERO).unwrap();
        region.control.iter_mut().for_each(|c| *c = Control(*c).with_hole(true).0);
        assert!(region_collider(&holey, IVec2::ZERO).is_none());
    }

    #[test]
    fn triangle_heights_agree_with_the_data() {
        let t = hills(64, 1.0, &[IVec2::new(0, 0), IVec2::new(1, 0)], WorldBackground::None);
        // On vertices, the same as surface_height; between them, close on smooth hills.
        for (x, z) in [(3.0, 4.0), (64.0, 10.0), (30.25, 7.5), (63.5, 20.75), (70.1, 33.3)] {
            let p = Vec3::new(x, 0.0, z);
            let (tri, bilinear) = (triangle_height(&t, p), t.surface_height(p));
            assert!((tri - bilinear).abs() < 0.05, "at {p}: {tri} vs {bilinear}");
        }
        assert_eq!(triangle_height(&t, Vec3::new(5.0, 0.0, 9.0)), t.surface_height(Vec3::new(5.0, 0.0, 9.0)));
        assert!(triangle_height(&t, Vec3::new(-5.0, 0.0, 9.0)).is_nan());
    }

    #[test]
    fn debounce_waits_for_changes_to_stop() {
        let mut d = Debounce::default();
        assert!(!d.due(0.0, 0.25), "nothing changed");
        d.changed(1.0);
        assert!(!d.due(1.1, 0.25));
        d.changed(1.2);
        assert!(!d.due(1.4, 0.25), "a change at 1.2 holds it to 1.45");
        assert!(d.due(1.45, 0.25));
        assert!(!d.due(2.0, 0.25), "once");
        d.changed(3.0);
        assert!(d.due(3.0, 0.0), "no delay: at once");
    }

    #[test]
    fn dynamic_pieces_follow_terrain3ds_grid() {
        // Radius 64, pieces of 16: an 8×8 grid, the cells whose centres are within 64.
        let pieces = dynamic_pieces(IVec2::ZERO, 64, 16);
        assert!(pieces.contains(&IVec2::new(-16, -16)) && pieces.contains(&IVec2::new(0, 0)));
        assert!(!pieces.contains(&IVec2::new(-64, -64)), "the grid's corners are outside the circle");
        assert!(pieces.iter().all(|p| (*p + 8).as_vec2().length() <= 64.0));
        assert_eq!(pieces.len(), 52);
        assert_eq!(snap(Vec3::new(7.9, 0.0, 8.1), 1.0, 16), IVec2::new(0, 16));
        assert_eq!(snap(Vec3::new(-30.0, 5.0, 100.0), 2.0, 16), IVec2::new(-16, 48));
    }

    // ---- In a running app ----

    use std::time::Duration;

    use bevy::ecs::system::RunSystemOnce;
    use bevy::time::TimeUpdateStrategy;
    use z3d_physics::{Physics, PhysicsPlugin, RayHit};

    use crate::terrain::TerrainConfig;

    /// A headless app with the terrain's collision (and physics, when `physics`), its clock moving
    /// 1/60 s each update.
    pub fn app(physics: bool) -> App {
        let mut app = unfinished_app(physics);
        app.finish();
        app.cleanup();
        app
    }

    /// [`app`], before it's finished (to add more plugins).
    pub fn unfinished_app(physics: bool) -> App {
        let mut app = App::new();
        let settings = if physics { PhysicsSettings::compiled() } else { None };
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin, PhysicsPlugin { settings }))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)))
            .init_asset::<TerrainData>()
            .insert_resource(Config(TerrainConfig::default()));
        plugin(&mut app);
        app
    }

    pub fn add_terrain(app: &mut App, data: TerrainData) -> (Entity, Handle<TerrainData>) {
        let handle = app.world_mut().resource_mut::<Assets<TerrainData>>().add(data);
        (app.world_mut().spawn(TerrainHandle(handle.clone())).id(), handle)
    }

    pub fn steps(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    fn pieces(app: &App, terrain: Entity) -> HashMap<IVec2, Entity> {
        app.world().get::<TerrainGround>(terrain).map(|g| g.collision_pieces().collect()).unwrap_or_default()
    }

    fn ray_down(app: &mut App, x: f32, z: f32) -> Option<RayHit> {
        let from = Vec3::new(x, 100.0, z);
        app.world_mut().run_system_once(move |physics: Physics| physics.cast_ray(from, Dir3::NEG_Y, 500.0, &default())).unwrap()
    }

    #[test]
    fn without_physics_theres_no_collision() {
        let mut app = app(false);
        let (terrain, _) = add_terrain(&mut app, hills(64, 1.0, &[IVec2::ZERO], WorldBackground::Flat));
        steps(&mut app, 3);
        assert!(app.world().get::<TerrainGround>(terrain).is_some());
        assert!(pieces(&app, terrain).is_empty());
    }

    #[cfg(any(feature = "rapier3d", feature = "avian3d", feature = "jolt", feature = "physx"))]
    #[test]
    fn rays_meet_the_collider_where_the_data_puts_the_ground() {
        let mut app = app(true);
        // Three regions in an L, the flat background blending the outer edges, 1.5 m apart.
        let mut data = hills(64, 1.5, &[IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(0, 1)], WorldBackground::Flat);
        data.settings.material.ground_level = 1.0;
        data.set_hole(Vec3::new(30.0, 0.0, 30.0), true);
        let (terrain, _) = add_terrain(&mut app, data.clone());
        steps(&mut app, 3);
        let built = pieces(&app, terrain);
        assert_eq!(built.len(), 3, "one piece per region");
        assert!(built.contains_key(&IVec2::new(64, 0)));

        // Many places, a hair off the vertex grid's lines (an upright ray exactly on a line can
        // miss parry's triangles), and region borders on purpose: x = 96 and z = 96 metres.
        let mut places = vec![(95.999, 10.3), (96.001, 10.3), (40.2, 95.999), (40.2, 96.002), (95.997, 95.996), (96.004, 50.5), (0.003, 0.004)];
        let mut seed = 12345u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for _ in 0..300 {
            places.push((0.01 + next() * 191.98, 0.01 + next() * 191.98));
        }
        let mut checked = 0;
        for (x, z) in places {
            let p = Vec3::new(x, 0.0, z);
            let ground = triangle_height(&data, p);
            let hit = ray_down(&mut app, x, z);
            if ground.is_nan() {
                assert!(hit.is_none() || data.region_at(p).is_none(), "at ({x}, {z}) there's no ground, but the ray hit {hit:?}");
                continue;
            }
            let hit = hit.unwrap_or_else(|| panic!("at ({x}, {z}) the ray misses the ground at {ground}"));
            assert!((hit.point.y - ground).abs() < 2e-3, "at ({x}, {z}) the ground is at {ground}, the ray hit {}", hit.point.y);
            assert_eq!(app.world().get::<TerrainCollider>(hit.entity).map(|c| c.terrain), Some(terrain));
            // And where TerrainHeight answers (it blends the four corners), close to it.
            let smooth = data.surface_height(p);
            if smooth.is_finite() {
                assert!((hit.point.y - smooth).abs() < 0.05, "at ({x}, {z}) surface_height is {smooth}, the ray hit {}", hit.point.y);
            }
            checked += 1;
        }
        assert!(checked > 200, "{checked}");
        // The hole at (30, 30) is vertex (20, 20): its triangles are gone.
        assert_eq!(ray_down(&mut app, 30.01, 30.02), None);
        assert_eq!(ray_down(&mut app, 29.3, 29.9), None);
        assert!(ray_down(&mut app, 27.1, 27.2).is_some());
    }

    #[cfg(any(feature = "rapier3d", feature = "avian3d", feature = "jolt", feature = "physx"))]
    #[test]
    fn edits_rebuild_once_they_stop() {
        let mut app = app(true);
        let (terrain, handle) = add_terrain(&mut app, hills(64, 1.0, &[IVec2::new(0, 0), IVec2::new(1, 0)], WorldBackground::None));
        steps(&mut app, 3);
        let built = pieces(&app, terrain);
        let (first, second) = (built[&IVec2::ZERO], built[&IVec2::new(64, 0)]);
        let ticks = |app: &App, e: Entity| app.world().entity(e).get_change_ticks::<Collider>().unwrap().changed;
        let (first_tick, second_tick) = (ticks(&app, first), ticks(&app, second));
        let before = ray_down(&mut app, 10.2, 10.3).unwrap().point.y;

        // A brush stroke: a change every few frames for half a second.
        for i in 0..6 {
            let mut assets = app.world_mut().resource_mut::<Assets<TerrainData>>();
            let mut data = assets.get_mut(&handle).unwrap();
            for z in 8..13 {
                for x in 8..13 {
                    data.set_height(Vec3::new(x as f32, 0.0, z as f32), 20.0 + i as f32);
                }
            }
            drop(data);
            steps(&mut app, 5);
            assert_eq!(ticks(&app, first), first_tick, "no rebuild while changes keep coming (change {i})");
            assert!(app.world().get::<TerrainGround>(terrain).unwrap().rebuild_waiting());
        }
        assert!((ray_down(&mut app, 10.2, 10.3).unwrap().point.y - before).abs() < 1e-3, "the old ground until then");
        // A quarter of a second after the last change (15 frames), once.
        steps(&mut app, 12);
        assert_ne!(ticks(&app, first), first_tick, "rebuilt once changes stopped");
        assert_eq!(ticks(&app, second), second_tick, "the region that didn't change is left alone");
        assert_eq!(pieces(&app, terrain)[&IVec2::ZERO], first, "the same entity, a new collider");
        let rebuilt = ticks(&app, first);
        steps(&mut app, 30);
        assert_eq!(ticks(&app, first), rebuilt, "and only once");
        let hit = ray_down(&mut app, 10.2, 10.3).unwrap();
        assert!((hit.point.y - 25.0).abs() < 1e-3, "the new ground: {}", hit.point.y);
    }

    #[cfg(any(feature = "rapier3d", feature = "avian3d", feature = "jolt", feature = "physx"))]
    #[test]
    fn dynamic_collision_follows_the_target() {
        let mut app = app(true);
        let mut data = hills(64, 1.0, &[IVec2::new(0, 0), IVec2::new(1, 0)], WorldBackground::Flat);
        data.settings.collision = CollisionSettings { mode: CollisionMode::Dynamic, radius: 32, shape_size: 16, ..default() };
        let (terrain, handle) = add_terrain(&mut app, data);
        let target = app.world_mut().spawn((TerrainTarget, Transform::from_xyz(16.0, 0.0, 16.0))).id();
        steps(&mut app, 3);
        let expected = |snapped: IVec2| -> HashSet<IVec2> {
            dynamic_pieces(snapped, 32, 16).into_iter().filter(|p| p.x >= -16 && p.y >= -16 && p.x < 128 && p.y < 64).collect()
        };
        let near: HashSet<IVec2> = pieces(&app, terrain).into_keys().collect();
        assert_eq!(near, expected(IVec2::new(16, 16)));
        assert!(near.contains(&IVec2::new(0, 0)) && !near.contains(&IVec2::new(80, 16)));
        // Pieces of 17×17 vertices, at the drawn heights.
        let some = pieces(&app, terrain)[&IVec2::new(16, 0)];
        let Some(Collider::Heightfield { columns: 17, rows: 17, .. }) = app.world().get::<Collider>(some) else { panic!("a 17×17 heightfield") };
        assert!(ray_down(&mut app, 20.3, 5.2).is_some());
        assert!(ray_down(&mut app, 100.3, 20.2).is_none(), "nothing collides far from the target");

        // The target walks to x = 100: pieces come there and go behind it.
        // (A frame for the target's move to reach its GlobalTransform, one to place the pieces,
        // and one for Jolt and PhysX, which add bodies at their next step.)
        app.world_mut().get_mut::<Transform>(target).unwrap().translation = Vec3::new(100.0, 0.0, 20.0);
        steps(&mut app, 3);
        let there: HashSet<IVec2> = pieces(&app, terrain).into_keys().collect();
        assert_eq!(there, expected(IVec2::new(96, 16)));
        assert!(app.world().get_entity(some).is_err(), "the old piece is gone");
        let hit = ray_down(&mut app, 100.3, 20.2).expect("the ground near the target collides");
        let data = app.world().resource::<Assets<TerrainData>>().get(&handle).unwrap().clone();
        assert!((hit.point.y - triangle_height(&data, Vec3::new(100.3, 0.0, 20.2))).abs() < 2e-3);
        assert!(ray_down(&mut app, 20.3, 5.2).is_none());

        // Off: no pieces at all.
        app.world_mut().resource_mut::<Assets<TerrainData>>().get_mut(&handle).unwrap().settings.collision.mode = CollisionMode::Off;
        steps(&mut app, 2);
        assert!(pieces(&app, terrain).is_empty());
    }

    /// How long a 1024×1024 region's collider takes: sampling the vertices, then the physics
    /// engine's build. `cargo test -p z3d_engine --features terrain,rapier3d --lib region_build_time -- --ignored --nocapture`
    #[cfg(any(feature = "rapier3d", feature = "avian3d", feature = "jolt", feature = "physx"))]
    #[test]
    #[ignore]
    fn region_build_time() {
        use std::time::Instant;
        for background in [WorldBackground::Flat, WorldBackground::None] {
            let data = hills(1024, 1.0, &[IVec2::ZERO, IVec2::new(1, 0)], background);
            let start = Instant::now();
            let block = Block::region(&data, IVec2::ZERO);
            let sampled = start.elapsed();
            let (collider, transform) = block.collider();
            let fingerprint = Instant::now();
            let _ = block.fingerprint(false);
            let fingerprinted = fingerprint.elapsed();
            let mut app = app(true);
            steps(&mut app, 2);
            app.world_mut().spawn((RigidBody::Static, collider, transform));
            let start = Instant::now();
            app.update();
            let built = start.elapsed();
            println!("{background:?} background: sampling {sampled:?}, fingerprint {fingerprinted:?}, physics build (one frame) {built:?}");
        }
    }
}
