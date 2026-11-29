// Instanced meshes on the terrain (grass, rocks): Bevy's standard mesh vertex and PBR fragment,
// plus wind sway and the instance's tint. Terrain3D's instancer leaves both to the mesh's own
// material; the sway is after the grass shader in Terrain3D's particle example (MIT, Copyright ©
// 2023-2026 Cory Petkovsek, Roope Palmroos, and Contributors; see LICENSE-Terrain3D.txt).
//
// The sway grows with the square of the vertex's height up the mesh (0 at its base), so a
// blade's root stays put; a gust rolls across the field with the wind, and each instance
// flutters sideways at its own pace (a phase from its position). It runs in every pass
// (shadows and prepasses too) so the shadows and motion vectors follow the blades.

import bevy_pbr::render::{
    mesh_functions,
    view_transformations::position_world_to_clip,
};
import bevy_render::globals::Globals;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::mesh_view_bindings::globals;

@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::io::{Vertex, VertexOutput, decompress_vertex};
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
};
@if(!PREPASS_PIPELINE && VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;

struct InstanceUniform {
    // The wind's direction on X and Z, strength (metres the top sways), speed.
    wind: vec4<f32>,
    // The mesh's lowest local Y, 1 / its height.
    shape: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> instance: InstanceUniform;

// The clock: the prepasses bind it in another slot than the main pass.
@if(PREPASS_PIPELINE)
@group(0) @binding(1) var<uniform> prepass_globals: Globals;
@if(PREPASS_PIPELINE)
fn clock() -> Globals { return prepass_globals; }
@if(!PREPASS_PIPELINE)
fn clock() -> Globals { return globals; }

// How far the wind moves a vertex (local position) of the instance at `origin`, at a time.
fn sway(local: vec3<f32>, origin: vec3<f32>, time: f32) -> vec3<f32> {
    let strength = instance.wind.z;
    if strength <= 0.0 {
        return vec3<f32>(0.0);
    }
    let h = clamp((local.y - instance.shape.x) * instance.shape.y, 0.0, 1.0);
    let bend = h * h;
    let dir = instance.wind.xy;
    let side = vec2<f32>(-dir.y, dir.x);
    let t = time * instance.wind.w;
    let gust = 0.5 + 0.5 * sin(dot(origin.xz, dir) * 0.15 - t * 1.7) * cos(dot(origin.xz, side) * 0.11 + t * 0.6);
    let phase = fract(sin(dot(origin.xz, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let flutter = sin(t * 2.0 * (1.0 + phase) + phase * 6.28318) * 0.25;
    let force = strength * bend * (0.35 + 0.65 * gust);
    let xz = dir * force + side * flutter * strength * bend;
    // Lower as it bends, so the blade doesn't stretch (Terrain3D's "flatten").
    return vec3<f32>(xz.x, -force * bend * 0.5, xz.y);
}

@if(!PREPASS_PIPELINE)
@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
    var world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    world_position = vec4<f32>(world_position.xyz + sway(vertex.position, world_from_local[3].xyz, clock().time), 1.0);
    out.world_position = world_position;
    out.position = position_world_to_clip(world_position.xyz);
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = vertex.uv_b;
@if(VERTEX_TANGENTS)
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world_from_local, vertex.tangent, vertex_in.instance_index);
@if(VERTEX_COLORS)
    out.color = vertex.color;
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
    return out;
}

@if(PREPASS_PIPELINE)
@vertex
fn vertex(vertex_in: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(vertex_in, vertex_in.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vertex_in.instance_index);
    var world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    world_position = vec4<f32>(world_position.xyz + sway(vertex.position, world_from_local[3].xyz, clock().time), 1.0);
    out.world_position = world_position;
    out.position = position_world_to_clip(world_position.xyz);
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
    out.unclipped_depth = out.position.z;
    out.position.z = min(out.position.z, 1.0);
}
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_UVS_B)
    out.uv_b = vertex.uv_b;
@if(NORMAL_PREPASS_OR_DEFERRED_PREPASS) {
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex_in.instance_index);
@if(VERTEX_TANGENTS)
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world_from_local, vertex.tangent, vertex_in.instance_index);
}
@if(VERTEX_COLORS)
    out.color = vertex.color;
@if(MOTION_VECTOR_PREPASS) {
    // Where the vertex was last frame, swayed as it was then.
    let prev_model = mesh_functions::get_previous_world_from_local(vertex_in.instance_index);
    let prev = mesh_functions::mesh_position_local_to_world(prev_model, vec4<f32>(vertex.position, 1.0));
    out.previous_world_position = vec4<f32>(prev.xyz + sway(vertex.position, prev_model[3].xyz, clock().time - clock().delta_time), 1.0);
}
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex_in.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(vertex_in.instance_index, world_from_local[3]);
    return out;
}

@if(!PREPASS_PIPELINE)
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    // The instance's tint, sRGB in its mesh tag, inverted (0: white).
    let tint = vec4<f32>(1.0) - unpack4x8unorm(mesh_functions::get_tag(in.instance_index));
    let linear_tint = pow(tint.rgb, vec3<f32>(2.2));
    pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * linear_tint, pbr_input.material.base_color.a);
    pbr_input.material.base_color = alpha_discard(pbr_input.material.flags, pbr_input.material.alpha_cutoff, pbr_input.material.base_color);
    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
