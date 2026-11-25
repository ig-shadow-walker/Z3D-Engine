//! Safe wrappers over z3d_recast_sys: building tiles, navmeshes, queries and crowds. Positions
//! here are Recast's (Y up); `space` turns the game's into them and back (2D games' XY plane
//! is Recast's XZ).

use std::ffi::c_void;

use bevy::math::Vec3;
use z3d_recast_sys as sys;

pub use sys::{Z3dAgentInfo as AgentInfo, Z3dAgentParams as AgentParams, Z3dNavAreaBox as AreaBox, Z3dNavConfig as TileConfig, Z3dNavFilter as Filter, Z3dNavLink as Link};

/// A built tile's data (owned until given to a navmesh).
pub struct TileData {
    data: *mut u8,
    size: i32,
}

unsafe impl Send for TileData {}

impl Drop for TileData {
    fn drop(&mut self) {
        if !self.data.is_null() {
            unsafe { sys::z3d_nav_free(self.data) };
        }
    }
}

/// Builds one tile from triangles (Recast space): Ok(None) when there's nothing to walk on.
pub fn build_tile(config: &TileConfig, verts: &[f32], tris: &[i32], boxes: &[AreaBox], links: &[Link]) -> Result<Option<TileData>, String> {
    let mut data = std::ptr::null_mut();
    let mut size = 0;
    let result = unsafe {
        sys::z3d_nav_build_tile(
            config,
            verts.as_ptr(),
            (verts.len() / 3) as i32,
            tris.as_ptr(),
            (tris.len() / 3) as i32,
            boxes.as_ptr(),
            boxes.len() as i32,
            links.as_ptr(),
            links.len() as i32,
            &mut data,
            &mut size,
        )
    };
    match result {
        1 => Ok(Some(TileData { data, size })),
        0 => Ok(None),
        _ => Err(format!("Recast couldn't build tile {}, {}", config.tile_x, config.tile_y)),
    }
}

/// A navmesh made of tiles, with a query for it.
pub struct NavMesh {
    mesh: *mut c_void,
    query: *mut c_void,
}

unsafe impl Send for NavMesh {}
unsafe impl Sync for NavMesh {}

impl NavMesh {
    pub fn new(origin: Vec3, tile_size: f32, max_tiles: i32) -> Option<NavMesh> {
        let mesh = unsafe { sys::z3d_navmesh_new(origin.to_array().as_ptr(), tile_size, tile_size, max_tiles) };
        if mesh.is_null() {
            return None;
        }
        let query = unsafe { sys::z3d_query_new(mesh, 4096) };
        if query.is_null() {
            unsafe { sys::z3d_navmesh_free(mesh) };
            return None;
        }
        Some(NavMesh { mesh, query })
    }

    /// Puts a tile in (or takes the one there out, given none).
    pub fn set_tile(&mut self, x: i32, y: i32, tile: Option<TileData>) -> bool {
        let (data, size) = match tile {
            Some(mut t) => {
                let d = (t.data, t.size);
                t.data = std::ptr::null_mut();
                d
            }
            None => (std::ptr::null_mut(), 0),
        };
        unsafe { sys::z3d_navmesh_add_tile(self.mesh, data, size, x, y) == 1 }
    }

    pub fn stats(&self) -> (i32, i32) {
        let (mut tiles, mut polys) = (0, 0);
        unsafe { sys::z3d_navmesh_stats(self.mesh, &mut tiles, &mut polys) };
        (tiles, polys)
    }

    /// Every triangle of the mesh (Recast space) with its area, for drawing.
    pub fn triangles(&self) -> Vec<([Vec3; 3], u8)> {
        let n = unsafe { sys::z3d_navmesh_triangles(self.mesh, std::ptr::null_mut(), std::ptr::null_mut(), 0) };
        let mut out = vec![0.0f32; n as usize * 9];
        let mut areas = vec![0u8; n as usize];
        unsafe { sys::z3d_navmesh_triangles(self.mesh, out.as_mut_ptr(), areas.as_mut_ptr(), n) };
        out.chunks_exact(9)
            .zip(areas)
            .map(|(t, a)| ([Vec3::new(t[0], t[1], t[2]), Vec3::new(t[3], t[4], t[5]), Vec3::new(t[6], t[7], t[8])], a))
            .collect()
    }

    pub fn nearest(&self, filter: &Filter, pos: Vec3, extents: Vec3) -> Option<Vec3> {
        let mut out = [0.0; 3];
        (unsafe { sys::z3d_query_nearest(self.query, filter, pos.to_array().as_ptr(), extents.to_array().as_ptr(), out.as_mut_ptr()) } == 1).then(|| Vec3::from(out))
    }

    /// A path's corners, and whether it reaches the end.
    pub fn path(&self, filter: &Filter, from: Vec3, to: Vec3, extents: Vec3) -> Option<(Vec<Vec3>, bool)> {
        let mut out = vec![0.0f32; 256 * 3];
        let mut complete = 0;
        let n = unsafe { sys::z3d_query_path(self.query, filter, from.to_array().as_ptr(), to.to_array().as_ptr(), extents.to_array().as_ptr(), out.as_mut_ptr(), 256, &mut complete) };
        (n > 0).then(|| (out[..n as usize * 3].chunks_exact(3).map(|c| Vec3::new(c[0], c[1], c[2])).collect(), complete == 1))
    }

    /// How far along a straight walk from `from` to `to` gets (1 or more: all the way).
    pub fn raycast(&self, filter: &Filter, from: Vec3, to: Vec3, extents: Vec3) -> Option<f32> {
        let mut t = 0.0;
        let mut normal = [0.0; 3];
        (unsafe { sys::z3d_query_raycast(self.query, filter, from.to_array().as_ptr(), to.to_array().as_ptr(), extents.to_array().as_ptr(), &mut t, normal.as_mut_ptr()) } == 1).then_some(t)
    }

    pub fn random_around(&self, filter: &Filter, center: Vec3, radius: f32, extents: Vec3, seed: u32) -> Option<Vec3> {
        let mut out = [0.0; 3];
        (unsafe { sys::z3d_query_random_around(self.query, filter, center.to_array().as_ptr(), radius, extents.to_array().as_ptr(), seed, out.as_mut_ptr()) } == 1).then(|| Vec3::from(out))
    }

    pub fn raw(&self) -> *mut c_void {
        self.mesh
    }
}

impl Drop for NavMesh {
    fn drop(&mut self) {
        unsafe {
            sys::z3d_query_free(self.query);
            sys::z3d_navmesh_free(self.mesh);
        }
    }
}

/// Agents on a navmesh, steering around each other.
pub struct Crowd {
    crowd: *mut c_void,
}

unsafe impl Send for Crowd {}
unsafe impl Sync for Crowd {}

impl Crowd {
    pub fn new(mesh: &NavMesh, max_agents: i32, max_radius: f32, filter: &Filter) -> Option<Crowd> {
        let crowd = unsafe { sys::z3d_crowd_new(mesh.raw(), max_agents, max_radius) };
        if crowd.is_null() {
            return None;
        }
        unsafe { sys::z3d_crowd_set_filter(crowd, filter) };
        Some(Crowd { crowd })
    }
    pub fn add(&mut self, pos: Vec3, params: &AgentParams) -> Option<i32> {
        let idx = unsafe { sys::z3d_crowd_add(self.crowd, pos.to_array().as_ptr(), params) };
        (idx >= 0).then_some(idx)
    }
    pub fn remove(&mut self, idx: i32) {
        unsafe { sys::z3d_crowd_remove(self.crowd, idx) }
    }
    pub fn set_params(&mut self, idx: i32, params: &AgentParams) {
        unsafe { sys::z3d_crowd_update_params(self.crowd, idx, params) }
    }
    pub fn target(&mut self, idx: i32, pos: Vec3) -> bool {
        unsafe { sys::z3d_crowd_target(self.crowd, idx, pos.to_array().as_ptr()) == 1 }
    }
    pub fn stop(&mut self, idx: i32) {
        unsafe { sys::z3d_crowd_stop(self.crowd, idx) }
    }
    pub fn update(&mut self, dt: f32) {
        unsafe { sys::z3d_crowd_update(self.crowd, dt) }
    }
    pub fn info(&self, idx: i32) -> Option<AgentInfo> {
        let mut info = AgentInfo::default();
        (unsafe { sys::z3d_crowd_info(self.crowd, idx, &mut info) } == 1).then_some(info)
    }
    pub fn place(&mut self, idx: i32, pos: Vec3) {
        unsafe { sys::z3d_crowd_place(self.crowd, idx, pos.to_array().as_ptr()) }
    }

    /// Moves an agent straight to `pos` (onto the mesh's nearest point), still heading for its
    /// target.
    pub fn teleport(&mut self, idx: i32, pos: Vec3) {
        unsafe { sys::z3d_crowd_teleport(self.crowd, idx, pos.to_array().as_ptr()) }
    }
}

impl Drop for Crowd {
    fn drop(&mut self) {
        unsafe { sys::z3d_crowd_free(self.crowd) }
    }
}

pub use sys::{AGENT_STATE_OFFMESH, TARGET_FAILED};
