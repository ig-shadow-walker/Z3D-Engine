//! Declarations for z3d's C interface to Recast and Detour (wrapper/z3d_recast.cpp). Use them
//! through `z3d_engine::navigation`.

#![allow(non_camel_case_types)]

use std::ffi::c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Z3dNavConfig {
    pub cell_size: f32,
    pub cell_height: f32,
    pub agent_radius: f32,
    pub agent_height: f32,
    pub agent_climb: f32,
    pub agent_slope: f32,
    pub tile_cells: i32,
    pub tile_x: i32,
    pub tile_y: i32,
    pub bmin: [f32; 3],
    pub bmax: [f32; 3],
}

/// A box marking an area (0: not walkable, cut out).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Z3dNavAreaBox {
    pub bmin: [f32; 3],
    pub bmax: [f32; 3],
    pub area: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Z3dNavLink {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub radius: f32,
    pub both_ways: u8,
    pub area: u8,
    pub user_id: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Z3dNavFilter {
    pub costs: [f32; 16],
    pub include: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Z3dAgentParams {
    pub radius: f32,
    pub height: f32,
    pub max_speed: f32,
    pub max_accel: f32,
    pub separation: f32,
    pub avoid: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Z3dAgentInfo {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub target: [f32; 3],
    pub state: i32,
    pub target_state: i32,
    pub corners: i32,
    pub corner: [f32; 12],
    pub partial: u8,
    pub active: u8,
}

/// Detour's crowd agent states.
pub const AGENT_STATE_INVALID: i32 = 0;
pub const AGENT_STATE_WALKING: i32 = 1;
pub const AGENT_STATE_OFFMESH: i32 = 2;
/// Detour's move-target states.
pub const TARGET_NONE: i32 = 0;
pub const TARGET_FAILED: i32 = 1;
pub const TARGET_VALID: i32 = 2;

unsafe extern "C" {
    pub fn z3d_nav_build_tile(
        config: *const Z3dNavConfig,
        verts: *const f32,
        nverts: i32,
        tris: *const i32,
        ntris: i32,
        boxes: *const Z3dNavAreaBox,
        nboxes: i32,
        links: *const Z3dNavLink,
        nlinks: i32,
        data: *mut *mut u8,
        size: *mut i32,
    ) -> i32;
    pub fn z3d_nav_free(data: *mut u8);
    pub fn z3d_navmesh_new(origin: *const f32, tile_width: f32, tile_height: f32, max_tiles: i32) -> *mut c_void;
    pub fn z3d_navmesh_free(mesh: *mut c_void);
    pub fn z3d_navmesh_add_tile(mesh: *mut c_void, data: *mut u8, size: i32, tx: i32, ty: i32) -> i32;
    pub fn z3d_navmesh_stats(mesh: *mut c_void, tiles: *mut i32, polys: *mut i32);
    pub fn z3d_navmesh_triangles(mesh: *mut c_void, out: *mut f32, areas: *mut u8, max: i32) -> i32;
    pub fn z3d_query_new(mesh: *mut c_void, max_nodes: i32) -> *mut c_void;
    pub fn z3d_query_free(query: *mut c_void);
    pub fn z3d_query_nearest(query: *mut c_void, filter: *const Z3dNavFilter, pos: *const f32, extents: *const f32, out: *mut f32) -> i32;
    pub fn z3d_query_path(query: *mut c_void, filter: *const Z3dNavFilter, start: *const f32, end: *const f32, extents: *const f32, out: *mut f32, max_points: i32, complete: *mut i32) -> i32;
    pub fn z3d_query_raycast(query: *mut c_void, filter: *const Z3dNavFilter, start: *const f32, end: *const f32, extents: *const f32, t: *mut f32, normal: *mut f32) -> i32;
    pub fn z3d_query_random_around(query: *mut c_void, filter: *const Z3dNavFilter, center: *const f32, radius: f32, extents: *const f32, seed: u32, out: *mut f32) -> i32;
    pub fn z3d_crowd_new(mesh: *mut c_void, max_agents: i32, max_radius: f32) -> *mut c_void;
    pub fn z3d_crowd_free(crowd: *mut c_void);
    pub fn z3d_crowd_set_filter(crowd: *mut c_void, filter: *const Z3dNavFilter);
    pub fn z3d_crowd_add(crowd: *mut c_void, pos: *const f32, params: *const Z3dAgentParams) -> i32;
    pub fn z3d_crowd_remove(crowd: *mut c_void, idx: i32);
    pub fn z3d_crowd_update_params(crowd: *mut c_void, idx: i32, params: *const Z3dAgentParams);
    pub fn z3d_crowd_target(crowd: *mut c_void, idx: i32, pos: *const f32) -> i32;
    pub fn z3d_crowd_stop(crowd: *mut c_void, idx: i32);
    pub fn z3d_crowd_update(crowd: *mut c_void, dt: f32);
    pub fn z3d_crowd_info(crowd: *mut c_void, idx: i32, out: *mut Z3dAgentInfo) -> i32;
    pub fn z3d_crowd_place(crowd: *mut c_void, idx: i32, pos: *const f32);
    pub fn z3d_crowd_teleport(crowd: *mut c_void, idx: i32, pos: *const f32);
}
