//! The terrain's ground for navigation: its triangles, straight from its data, as navmesh
//! geometry (`NavGeometry`), so navigation works with or without physics and follows the
//! control map's walkable marks. Terrain3D's `generate_nav_mesh_source_geometry` (MIT, Copyright
//! © 2023-2026 Cory Petkovsek, Roope Palmroos, and Contributors; see LICENSE-Terrain3D.txt).
//!
//! - The triangles are the collider's (and the drawn mesh's): the same vertices ([`Block`]),
//!   split along the same diagonal, without the triangles around holes.
//! - The control map's navigation bit: once any vertex of the terrain is painted walkable, only
//!   triangles whose three corners are painted are walked on (Terrain3D's painted navigation);
//!   with nothing painted, the whole terrain is.
//! - The ground comes in chunks of 64×64 squares, each its own entity, so a navmesh tile is built
//!   from the few chunks under it, and a change re-bakes only the tiles over chunks that changed
//!   (navigation's own re-bake, tile by tile, when a `NavGeometry`'s version changes).
//!
//! It's rebuilt with the collision: at once for new data, else once changes stop for
//! `[collision] rebuild_delay`.

use std::collections::HashSet;
use std::sync::Arc;

use bevy::prelude::*;

use super::TerrainHandle;
use super::collision::{Block, Hash, Piece, TerrainGround};
use super::data::TerrainData;
use crate::navigation::geometry::Triangles;
use crate::navigation::{NavGeometry, NavWorld};

/// Squares along a navmesh ground chunk's side (regions are at least 64 across, so it divides
/// them).
pub const CHUNK: u32 = 64;

/// A chunk of a terrain's navmesh ground (z3d makes them).
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Debug)]
pub struct TerrainNavChunk {
    /// The terrain it's part of.
    pub terrain: Entity,
}

/// Whether the terrain has any vertex painted walkable (then only painted ground is walked on).
pub fn painted(data: &TerrainData) -> bool {
    data.regions().any(|r| r.control.iter().any(|c| super::control::is_nav(*c)))
}

/// The walkable triangles of `size` squares each way from `(column, row)` in a block, in the
/// world. `painted`: only triangles whose corners are all painted walkable.
pub fn chunk_triangles(block: &Block, column: u32, row: u32, size: u32, painted: bool) -> Triangles {
    let n = size + 1;
    let mut verts = Vec::with_capacity((n * n) as usize);
    for r in 0..n {
        for c in 0..n {
            verts.push(block.world(column + c, row + r));
        }
    }
    let at = |c: u32, r: u32| r * n + c;
    let mut tris = Vec::new();
    for r in 0..size {
        for c in 0..size {
            let (bc, br) = (column + c, row + r);
            // A corner beyond the regions takes its walkability from the square's first corner, as
            // Terrain3D's region edges do.
            let first = block.navigation(bc, br);
            let walkable = |dc: u32, dr: u32| -> bool {
                let (x, z) = (bc + dc, br + dr);
                !block.hole(x, z) && (!painted || if block.outside(x, z) { first } else { block.navigation(x, z) })
            };
            let (corner, opposite) = (walkable(0, 0), walkable(1, 1));
            // The two triangles as the collider splits the square, wound counter-clockwise seen
            // from above (Recast's walkable side up).
            if corner && opposite && walkable(0, 1) {
                tris.push([at(c, r), at(c, r + 1), at(c + 1, r + 1)]);
            }
            if corner && opposite && walkable(1, 0) {
                tris.push([at(c, r), at(c + 1, r + 1), at(c + 1, r)]);
            }
        }
    }
    Triangles { verts, tris }
}

/// Builds and rebuilds each terrain's navmesh ground (when the game has navigation).
pub(super) fn update_navmesh(mut commands: Commands, nav: Option<Res<NavWorld>>, data: Res<Assets<TerrainData>>, mut terrains: Query<(Entity, &TerrainHandle, &mut TerrainGround)>) {
    let Some(nav) = nav else { return };
    if nav.config.two_d {
        return;
    }
    for (entity, handle, mut ground) in &mut terrains {
        let Some(terrain) = data.get(&handle.0) else { continue };
        if ground.nav_built {
            continue;
        }
        ground.nav_built = true;
        let painted = painted(terrain);
        let rs = terrain.region_size();
        let chunk = CHUNK.min(rs);
        let mut keep = HashSet::new();
        for &location in terrain.region_locations() {
            let block = ground.block(terrain, location).clone();
            for row in (0..rs).step_by(chunk as usize) {
                for column in (0..rs).step_by(chunk as usize) {
                    let first = block.origin + IVec2::new(column as i32, row as i32);
                    let triangles = chunk_triangles(&block, column, row, chunk, painted);
                    if triangles.tris.is_empty() {
                        continue;
                    }
                    keep.insert(first);
                    let mut h = Hash::new();
                    for v in &triangles.verts {
                        h.add(u64::from(v.x.to_bits()) | u64::from(v.y.to_bits()) << 32);
                        h.add(u64::from(v.z.to_bits()));
                    }
                    for t in &triangles.tris {
                        h.add(u64::from(t[0]) | u64::from(t[1]) << 21 | u64::from(t[2]) << 42);
                    }
                    let fingerprint = h.0;
                    if ground.nav_chunks.get(&first).is_some_and(|p| p.fingerprint == fingerprint) {
                        continue;
                    }
                    let geometry = NavGeometry { triangles: Arc::new(triangles), version: fingerprint };
                    match ground.nav_chunks.get_mut(&first) {
                        Some(piece) => {
                            commands.entity(piece.entity).insert(geometry);
                            piece.fingerprint = fingerprint;
                        }
                        None => {
                            let e = commands.spawn((Name::new(format!("Terrain navmesh ground ({}, {})", first.x, first.y)), geometry, TerrainNavChunk { terrain: entity })).id();
                            ground.nav_chunks.insert(first, Piece { entity: e, fingerprint });
                        }
                    }
                }
            }
        }
        ground.nav_chunks.retain(|at, piece| {
            let stays = keep.contains(at);
            if !stays {
                commands.entity(piece.entity).try_despawn();
            }
            stays
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::navigation::{NavConfig, Navigation, NavigationPlugin};
    use crate::terrain::collision::tests::{add_terrain, steps, unfinished_app};
    use crate::terrain::settings::{TerrainSettings, WorldBackground};
    use crate::terrain::{Control, Region};

    /// A flat 32 m terrain (one 64 region, 0.5 m apart) with a 2 m hole in it, and a slope.
    fn ground() -> TerrainData {
        let mut s = TerrainSettings { region_size: 64, vertex_spacing: 0.5, ..Default::default() };
        s.material.world_background = WorldBackground::None;
        s.collision.rebuild_delay = 0.0;
        let mut t = TerrainData::new(s);
        let mut region = Region::blank(IVec2::ZERO, 64);
        for z in 40..44 {
            for x in 40..44 {
                region.control[z * 64 + x] = Control(region.control[z * 64 + x]).with_hole(true).0;
            }
        }
        t.add_region(region).unwrap();
        t
    }

    fn nav_app() -> App {
        let mut app = unfinished_app(false);
        let config = NavConfig::from_table(&toml::Table::new(), false).unwrap();
        app.add_plugins(NavigationPlugin { config });
        app.finish();
        app.cleanup();
        app
    }

    /// Runs frames until the navmesh is built.
    fn bake(app: &mut App) {
        let start = Instant::now();
        loop {
            app.update();
            let w = app.world().resource::<NavWorld>();
            if w.built && w.bounds.is_some() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "the navmesh never got built: {:?}", w.errors);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The nearest point on the navmesh, within half a metre across.
    fn on_mesh(app: &mut App, x: f32, z: f32) -> bool {
        let p = Vec3::new(x, 0.0, z);
        app.world_mut().run_system_once(move |nav: Navigation| nav.nearest(p, "")).unwrap().is_some_and(|q| q.xz().distance(p.xz()) < 0.5)
    }

    #[test]
    fn chunks_leave_holes_and_unpainted_ground_out() {
        let t = ground();
        let block = Block::region(&t, IVec2::ZERO);
        let all = chunk_triangles(&block, 0, 0, 64, false);
        // 64×64 squares, two triangles each, less the triangles touching the 4×4 holes (the 5×5
        // squares around them, but for one triangle each in the two corners the diagonal points
        // away from) and the last row and column (no regions beyond them, and the background is
        // "none").
        assert_eq!(all.tris.len(), 2 * 64 * 64 - (2 * 5 * 5 - 2) - 2 * (64 + 63));
        // Every triangle faces up.
        for t in &all.tris {
            let [a, b, c] = t.map(|i| all.verts[i as usize]);
            assert!((b - a).cross(c - a).y > 0.0);
        }
        // Painted: only squares whose corners are all painted.
        let mut painted = t.clone();
        for z in 0..10 {
            for x in 0..10 {
                painted.set_navigation(Vec3::new(x as f32 * 0.5, 0.0, z as f32 * 0.5), true);
            }
        }
        assert!(super::painted(&painted));
        let some = chunk_triangles(&Block::region(&painted, IVec2::ZERO), 0, 0, 64, true);
        assert_eq!(some.tris.len(), 2 * 9 * 9);
    }

    #[test]
    fn the_navmesh_walks_the_terrain_but_not_its_holes() {
        let mut app = nav_app();
        let (terrain, handle) = add_terrain(&mut app, ground());
        steps(&mut app, 2);
        bake(&mut app);
        let chunks = app.world().get::<TerrainGround>(terrain).unwrap().nav_chunks().count();
        assert_eq!(chunks, 1, "one 64-square chunk");
        assert!(on_mesh(&mut app, 5.0, 5.0), "flat ground is walkable");
        assert!(on_mesh(&mut app, 28.0, 10.0));
        // The hole spans 20 to 22 m (vertices 40 to 43, and the squares around them: 19.5 to 22).
        assert!(!on_mesh(&mut app, 20.75, 20.75), "not in the hole");

        // Painting navigation on part of the ground: only that part is walked on now, re-baked
        // through navigation's tiles once the terrain rebuilds.
        {
            let mut assets = app.world_mut().resource_mut::<Assets<TerrainData>>();
            let mut data = assets.get_mut(&handle).unwrap();
            for z in 0..40 {
                for x in 0..30 {
                    data.set_navigation(Vec3::new(x as f32 * 0.5, 0.0, z as f32 * 0.5), true);
                }
            }
        }
        steps(&mut app, 3);
        bake(&mut app);
        assert!(on_mesh(&mut app, 5.0, 5.0), "painted ground is walkable");
        assert!(!on_mesh(&mut app, 28.0, 10.0), "unpainted ground isn't, once some is painted");
    }
}
