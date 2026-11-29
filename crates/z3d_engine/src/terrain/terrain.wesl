// The terrain: Terrain3D's shader on Bevy's PBR.
//
// Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
// Contributors; see LICENSE-Terrain3D.txt): src/shaders/main.glsl with auto_shader,
// dual_scaling, macro_variation, projection, backgrounds, debug_views, pbr_views and overlays.
//
// The vertex stage lifts the flat clipmap to the heightmap, morphing each ring's outer vertices
// onto the next ring's grid, and drops holes. The fragment stage works out normals from the
// heightmap and blends up to four vertices' textures (two per vertex, picked by the control
// map or the autoshader), then hands the result to Bevy's lighting. Terrain3D toggles features
// by rewriting its shader; here they're bits in a uniform, so one shader serves every setting.

import bevy_pbr::render::{
    mesh_functions,
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
    pbr_fragment::pbr_input_from_standard_material,
};

// The main pass, the deferred prepass (fragment and vertex), and the other prepasses
// (shadows, depth, normals: vertex only, with Bevy's own fragment).
@if(PREPASS_PIPELINE && DEFERRED_PREPASS)
import bevy_pbr::{
    prepass::io::{VertexOutput, FragmentOutput},
    deferred::functions::deferred_output,
};
@if(PREPASS_PIPELINE && !DEFERRED_PREPASS)
import bevy_pbr::prepass::io::VertexOutput;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};

struct TextureParams {
    color: vec4<f32>,
    // normal depth, AO strength, AO light affect, roughness modifier
    params: vec4<f32>,
    // UV scale, detiling rotation, detiling shift
    scale: vec4<f32>,
}

struct Terrain {
    target_pos: vec4<f32>,
    // vertex spacing, vertex density, region size, region texel size
    grid: vec4<f32>,
    // mesh size, subdivisions, cull margin
    mesh: vec4<f32>,
    // background mode, feature bits, debug view, overlay bits
    modes: vec4<u32>,
    // blend sharpness, distant normal scale, flat terrain normals, texture count
    general: vec4<f32>,
    // bias distance, mipmap bias, depth blur
    mips: vec4<f32>,
    // ground level, region blend
    flat_bg: vec4<f32>,
    // auto slope, auto height reduction, auto base, auto overlay
    auto_shader: vec4<f32>,
    // dual scale texture, reduction, tri reduction, far
    dual: vec4<f32>,
    // dual scale near
    dual2: vec4<f32>,
    macro1: vec4<f32>,
    macro2: vec4<f32>,
    // noise 1 angle, noise 1 offset, noise 2 scale
    macro3: vec4<f32>,
    // world noise: max octaves, min octaves, LOD distance, scale
    noise1: vec4<f32>,
    // world noise height
    noise2: vec4<f32>,
    // world noise offset
    noise3: vec4<f32>,
    // towards the sun
    light: vec4<f32>,
    // heightmap black, white, slope low, high
    debug1: vec4<f32>,
    // contour interval
    debug2: vec4<f32>,
    textures: array<TextureParams, 32>,
    region_map: array<vec4<i32>, 256>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> terrain: Terrain;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var height_maps: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var control_maps: texture_2d_array<u32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var color_maps: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var color_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var texture_array_albedo: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var texture_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var texture_array_normal: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var noise_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var noise_sampler: sampler;

const FEATURE_AUTO_SHADER: u32 = 1u;
const FEATURE_DUAL_SCALING: u32 = 2u;
const FEATURE_MACRO_VARIATION: u32 = 4u;
const FEATURE_PROJECTION: u32 = 8u;
const FEATURE_FILTER_LINEAR: u32 = 16u;
const OVERLAY_VERTEX_GRID: u32 = 1u;
const OVERLAY_CONTOURS: u32 = 2u;
const OVERLAY_SLOPE: u32 = 4u;
const OVERLAY_REGION_GRID: u32 = 8u;

const COLOR_MAP_DEF: vec4<f32> = vec4<f32>(1.0, 1.0, 1.0, 0.5);
const DIV_255: f32 = 0.003921568627450;
const DIV_1024: f32 = 0.0009765625;
const TAU_16TH: f32 = -0.392699081698724;
const TAU: f32 = 6.283185307179586;
const REGION_MAP_SIZE: i32 = 32;

fn vertex_spacing() -> f32 { return terrain.grid.x; }
fn vertex_density() -> f32 { return terrain.grid.y; }
fn region_size() -> f32 { return terrain.grid.z; }
fn region_texel_size() -> f32 { return terrain.grid.w; }
fn background_mode() -> u32 { return terrain.modes.x; }
fn has_feature(bit: u32) -> bool { return (terrain.modes.y & bit) != 0u; }

// GLSL's mod: x - y * floor(x / y) (WGSL's % truncates).
fn fmod(x: f32, y: f32) -> f32 { return x - y * floor(x / y); }
fn fmod2(x: vec2<f32>, y: f32) -> vec2<f32> { return x - y * floor(x / y); }

fn decode_blend(control: u32) -> f32 { return f32(((control >> 14u) & 0xFFu)) * DIV_255; }
fn decode_angle(control: u32) -> f32 { return f32(((control >> 10u) & 0xFu)) * TAU_16TH; }
// Recreates the scale value directly rather than using an 8 float const array.
fn decode_scale(control: u32) -> f32 { return 0.9 - f32(((((control >> 7u) & 0x7u)) + 3u) % 8u + 1u) * 0.1; }
fn decode_hole(control: u32) -> bool { return (((control >> 2u) & 0x1u)) == 1u; }

fn region_map_value(pos: vec2<i32>) -> i32 {
    let i = pos.y * REGION_MAP_SIZE + pos.x;
    return terrain.region_map[i >> 2u][i & 3];
}

// World space XZ (vertex grid) coordinates to (0 to region_size - 1) coordinates in a region,
// and z the region's layer, -1 outside regions.
fn get_index_coord(uv: vec2<f32>) -> vec3<i32> {
    let r_uv = round(uv);
    let pos = vec2<i32>(floor(r_uv * region_texel_size())) + REGION_MAP_SIZE / 2;
    var layer = -1;
    if u32(pos.x | pos.y) < u32(REGION_MAP_SIZE) {
        layer = region_map_value(pos) - 1;
    }
    return vec3<i32>(vec2<i32>(fmod2(r_uv, region_size())), layer);
}

// Region space (world / region size) XZ coordinates to 0-1 coordinates in a region, and z
// its layer, -1 outside regions.
fn get_index_uv(uv2: vec2<f32>) -> vec3<f32> {
    let pos = vec2<i32>(floor(uv2)) + REGION_MAP_SIZE / 2;
    var layer = -1;
    if u32(pos.x | pos.y) < u32(REGION_MAP_SIZE) {
        layer = region_map_value(pos) - 1;
    }
    return vec3<f32>(uv2 - floor(uv2), f32(layer));
}

// The maps, texel by texel. Outside regions there's no texel: height 0, control 0.
fn height_load(index: vec3<i32>) -> f32 {
    if index.z < 0 { return 0.0; }
    return textureLoad(height_maps, index.xy, index.z, 0).r;
}
fn control_load(index: vec3<i32>) -> u32 {
    if index.z < 0 { return 0u; }
    return textureLoad(control_maps, index.xy, index.z, 0).r;
}
fn color_load(index: vec3<i32>) -> vec4<f32> {
    if index.z < 0 { return COLOR_MAP_DEF; }
    return textureLoad(color_maps, index.xy, index.z, 0);
}

// ---- Backgrounds ----

// Whether a vertex grid position should be part of the NONE background (no mesh).
fn is_none_bg(uv: vec2<f32>) -> bool {
    let regions = vec4<i32>(
        get_index_coord(uv - vec2<f32>(0.5, 0.0)).z,
        get_index_coord(uv - vec2<f32>(0.0, 0.5)).z,
        get_index_coord(uv + vec2<f32>(1.0, 0.0)).z,
        get_index_coord(uv + vec2<f32>(0.0, 1.0)).z);
    return any(regions == vec4<i32>(-1));
}

// 1 where a region is, 0 where not (region space).
fn check_region(uv2: vec2<f32>) -> f32 {
    let pos = vec2<i32>(floor(uv2)) + REGION_MAP_SIZE / 2;
    if u32(pos.x | pos.y) < u32(REGION_MAP_SIZE) && region_map_value(pos) > 0 {
        return 1.0;
    }
    return 0.0;
}

// A blend value (0 - 2) between empty and valid regions.
fn get_region_blend(uv2_in: vec2<f32>) -> f32 {
    let uv2 = uv2_in - 0.5011; // correct for floating point error
    let a = check_region(uv2 + vec2<f32>(0.0, 1.0));
    let b = check_region(uv2 + vec2<f32>(1.0, 1.0));
    let c = check_region(uv2 + vec2<f32>(1.0, 0.0));
    let d = check_region(uv2);
    let blend_factor = vec2<f32>(2.0 + 126.0 * (1.0 - terrain.flat_bg.y));
    let f = clamp(fract(uv2), vec2<f32>(1e-6), vec2<f32>(1.0 - 1e-6));
    let w = 1.0 / (1.0 + exp(blend_factor * log((1.0 - f) / f)));
    let blend = mix(mix(d, c, w.x), mix(a, b, w.x), w.y);
    return (1.0 - blend) * 2.0;
}

// Intentionally and subtly different from get_region_blend().
fn get_noise_region_blend(uv2_in: vec2<f32>) -> f32 {
    let uv2 = uv2_in - 0.5011;
    let a = check_region(uv2 + vec2<f32>(0.0, 1.0));
    let b = check_region(uv2 + vec2<f32>(1.0, 1.0));
    let c = check_region(uv2 + vec2<f32>(1.0, 0.0));
    let d = check_region(uv2);
    let w = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), fract(uv2));
    let blend = mix(mix(d, c, w.x), mix(a, b, w.x), w.y);
    return 1.0 - blend * 2.0;
}

fn hashv2(v: vec2<f32>) -> f32 {
    return fract(1e4 * sin(fma(17.0, v.x, v.y * 0.1)) * (0.1 + abs(sin(fma(v.y, 13.0, v.x)))));
}

// https://iquilezles.org/articles/morenoise/
fn noise2d(x: vec2<f32>) -> vec3<f32> {
    let f = fract(x);
    // Quintic Hermite curve, similar to smoothstep().
    let f2 = f * f;
    let f3 = f2 * f;
    let s = f - 1.0;
    let s2 = s * s;
    let u = f3 * fma(vec2<f32>(6.0), f2, fma(vec2<f32>(-15.0), f, vec2<f32>(10.0)));
    let du = 30.0 * f2 * s2;
    let p = floor(x);
    let a = hashv2(p + vec2<f32>(0.0, 0.0));
    let b = hashv2(p + vec2<f32>(1.0, 0.0));
    let c = hashv2(p + vec2<f32>(0.0, 1.0));
    let d = hashv2(p + vec2<f32>(1.0, 1.0));
    let k0 = a;
    let k1 = b - a;
    let k2 = c - a;
    let k3 = d - (b + k2);
    return vec3<f32>(fma(k2, u.y, fma(u.x, fma(k3, u.y, k1), k0)), du * fma(vec2<f32>(k3), u.yx, vec2<f32>(k1, k2)));
}

fn world_noise(p_in: vec2<f32>, xz_dist: f32) -> f32 {
    var p = p_in;
    var a = 0.0;
    var b = 1.0;
    var d = vec2<f32>(0.0);
    let octaves = i32(clamp(terrain.noise1.x - floor(xz_dist / terrain.noise1.z), terrain.noise1.y, terrain.noise1.x));
    for (var i = 0; i < octaves; i++) {
        let n = noise2d(p);
        d += n.yz;
        a += b * n.x / (1.0 + dot(d, d));
        b *= 0.5;
        p = mat2x2<f32>(vec2<f32>(0.8, -0.6), vec2<f32>(0.6, 0.8)) * p * 2.0;
    }
    return a;
}

fn get_noise_height(uv: vec2<f32>, xz_dist: f32) -> f32 {
    var weight = get_noise_region_blend(uv);
    // Only calculate world noise when it would be visible.
    if weight <= 0.5 {
        return 0.0;
    }
    let rs = region_size();
    let noise = world_noise((uv + terrain.noise3.xz * 1024.0 / rs) * terrain.noise1.w * rs / 1024.0 * 0.1, xz_dist) * terrain.noise2.x * 10.0 + terrain.noise3.y * 100.0;
    weight = smoothstep(0.5, 1.0, weight);
    return mix(0.0, noise, weight);
}

// ---- Vertex ----

struct TerrainVertex {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
}

// Height from an index, with the flat background blended in (FLAT_FRAGMENT).
fn get_height(index: vec3<i32>, index_id: vec2<f32>, offset: vec2<f32>) -> f32 {
    var height = height_load(index);
    if background_mode() != 0u {
        let blend = get_region_blend(index_id * region_texel_size() + offset * region_texel_size());
        height = mix(height, terrain.flat_bg.x, smoothstep(0.0, 1.0, blend));
    }
    return height;
}

@vertex
fn vertex(vin: TerrainVertex) -> VertexOutput {
    var out: VertexOutput;
    let world_from_local = mesh_functions::get_world_from_local(vin.instance_index);
    // The vertex of the flat plane in world coordinates.
    var v = (world_from_local * vec4<f32>(vin.position, 1.0)).xyz;
    let target_pos = terrain.target_pos.xyz;
    let xz_dist = length(v.xz - target_pos.xz);

    // Geomorph across clipmap LODs: set the end and start for the height lerp.
    let scale = world_from_local[0][0];
    let inv_scale = 1.0 / scale;
    let mesh_size = terrain.mesh.x;
    let max_xz = max(abs(v.x - target_pos.x), abs(v.z - target_pos.z));
    let vertex_lerp = smoothstep(0.0, 1.0, (max_xz * inv_scale - mesh_size - 4.0) / (mesh_size - 4.0));
    let vertex_fract = fract(vin.position.xz * 0.5) * 2.0;
    var shift: vec2<f32>;
    if scale < vertex_spacing() / terrain.mesh.y + 1e-6 {
        // LOD0: shift from the regular grid to the symmetric one LOD1+ uses.
        let k = round(fract(round(fmod(v.z * inv_scale, 4.0)) * round(fmod(v.x * inv_scale, 4.0)) * 0.25));
        shift = mix(vertex_fract, vec2<f32>(vertex_fract.x, -vertex_fract.y), k);
    } else {
        shift = vertex_fract * round((fract(v.xz * 0.25 * inv_scale) - 0.5) * 4.0);
    }
    let start_pos = v.xz * vertex_density();
    let end_pos = (v.xz - shift * scale) * vertex_density();
    v = vec3<f32>(v.x - shift.x * scale * vertex_lerp, v.y, v.z - shift.y * scale * vertex_lerp);
    // UV in vertex grid space: 1 per vertex.
    let uv = v.xz * vertex_density();

    // Holes, and the NONE background, drop the vertex (and so its triangles). 1 lookup.
    let start_index = get_index_coord(start_pos);
    let hole = decode_hole(control_load(start_index));
    var normal = vec3<f32>(0.0, 1.0, 0.0);
    if hole || (background_mode() == 0u && is_none_bg(uv)) {
        // NaN, made at run time (a constant NaN isn't valid WGSL).
        v.x = bitcast<f32>(0x7fc00000u | (terrain.modes.x & 0u));
    } else {
        let end_index = get_index_coord(end_pos);
        var h = mix(height_load(start_index), height_load(end_index), vertex_lerp);
        if background_mode() != 0u {
            // The flat background's ground level, blended in at region edges.
            h = mix(h, terrain.flat_bg.x, smoothstep(0.0, 1.0, get_region_blend(uv * region_texel_size())));
        }
        if background_mode() == 2u {
            let nuv_a = start_pos * region_texel_size();
            let nuv_b = end_pos * region_texel_size();
            h += mix(get_noise_height(nuv_a, xz_dist), get_noise_height(nuv_b, xz_dist), vertex_lerp);
        }
        v.y = h;
        // An approximate normal for passes that read it from the vertex (the normal prepass
        // for SSAO); the main pass works the real one out per pixel.
        let id = floor(start_pos);
        let h0 = get_height(start_index, id, vec2<f32>(0.0));
        let hx = get_height(get_index_coord(id + vec2<f32>(1.0, 0.0)), id, vec2<f32>(1.0, 0.0));
        let hz = get_height(get_index_coord(id + vec2<f32>(0.0, 1.0)), id, vec2<f32>(0.0, 1.0));
        normal = normalize(vec3<f32>(h0 - hx, vertex_spacing(), h0 - hz));
    }

    out.world_position = vec4<f32>(v, 1.0);
    out.position = position_world_to_clip(v);
@if(!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS)
    out.world_normal = normal;
    // The LOD and how far this vertex has morphed, for the LOD debug view (the meshes carry
    // a UV channel only so the pipeline passes this on).
@if(VERTEX_UVS_A)
    out.uv = vec2<f32>(round(log2(scale * vertex_density())), vertex_lerp);
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vin.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = 0;
@if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS)
    out.previous_world_position = out.world_position;
@if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) {
    out.unclipped_depth = out.position.z;
    out.position.z = min(out.position.z, 1.0);
}
    return out;
}

// ---- Fragment ----

struct Mat {
    albedo_height: vec4<f32>,
    normal_rough: vec4<f32>,
    normal_map_depth: f32,
    ao: f32,
    ao_affect: f32,
    total_weight: f32,
}

fn random(xy: vec2<f32>) -> f32 {
    return fract(sin(dot(xy, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

fn rotate_vec2(v: vec2<f32>, cs: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(fma(cs.x, v.x, cs.y * v.y), fma(cs.x, v.y, -cs.y * v.x));
}

// One texture's lookups at a vertex: albedo+height and normal+roughness, detiled and rotated.
struct Sampled {
    alb: vec4<f32>,
    nrm: vec4<f32>,
    ao: f32,
}

fn sample_texture(id: i32, id_scale: f32, i_uv: vec2<f32>, i_pos: vec2<f32>, i_dd: vec4<f32>, c_cs_angle: vec2<f32>, p_align: mat2x2<f32>) -> Sampled {
    let tex = terrain.textures[id];
    var id_dd = i_dd * id_scale;
    // Detiling and control map rotation.
    let uv_center = floor(fma(i_pos, vec2<f32>(id_scale), vec2<f32>(0.5)));
    let id_detile = fma(random(uv_center), 2.0, -1.0) * tex.scale.yz * TAU;
    var id_cs_angle = vec2<f32>(cos(id_detile.x), sin(id_detile.x));
    // UV rotation and shift around the pivot.
    let id_uv = rotate_vec2(fma(i_uv, vec2<f32>(id_scale), -uv_center), id_cs_angle) + uv_center + id_detile.y - 0.5;
    // Rotate derivatives and normals counter to the UV rotation, with the control map's.
    id_cs_angle = vec2<f32>(
        fma(id_cs_angle.x, c_cs_angle.x, -id_cs_angle.y * c_cs_angle.y),
        fma(id_cs_angle.y, c_cs_angle.x, id_cs_angle.x * c_cs_angle.y));
    id_dd = vec4<f32>(rotate_vec2(id_dd.xy, id_cs_angle), rotate_vec2(id_dd.zw, id_cs_angle));

    var s: Sampled;
    s.alb = textureSampleGrad(texture_array_albedo, texture_sampler, id_uv, id, id_dd.xy, id_dd.zw);
    s.nrm = textureSampleGrad(texture_array_normal, texture_sampler, id_uv, id, id_dd.xy, id_dd.zw);
    s.alb = vec4<f32>(s.alb.rgb * tex.color.rgb, s.alb.a);
    s.nrm.a = clamp(s.nrm.a + tex.params.w, 0.0, 1.0);
    // Unpack and rotate the normal map; its length carries baked AO.
    var n = fma(s.nrm.xzy, vec3<f32>(2.0), vec3<f32>(-1.0));
    var ao = length(n) * 2.0 - 1.0;
    ao = mix(ao * ao * tex.params.y + 1.0 - tex.params.y, 1.0, s.alb.a * s.alb.a);
    n = normalize(n);
    let nxz = rotate_vec2(n.xz, id_cs_angle) * p_align;
    s.nrm = vec4<f32>(nxz.x, n.y, nxz.y, s.nrm.a);
    s.ao = ao;
    return s;
}

fn add_weighted(mat: ptr<function, Mat>, s: Sampled, id: i32, id_weight: f32) {
    let tex = terrain.textures[id];
    (*mat).albedo_height = fma(s.alb, vec4<f32>(id_weight), (*mat).albedo_height);
    (*mat).normal_rough = fma(s.nrm, vec4<f32>(id_weight), (*mat).normal_rough);
    (*mat).normal_map_depth = fma(tex.params.x, id_weight, (*mat).normal_map_depth);
    (*mat).ao = fma(s.ao, id_weight, (*mat).ao);
    (*mat).ao_affect = fma(tex.params.z, id_weight, (*mat).ao_affect);
    (*mat).total_weight += id_weight;
}

// 2-4 lookups (2-6 with dual scaling).
fn accumulate_material(base_ddx_in: vec3<f32>, base_ddy_in: vec3<f32>, tnb: mat3x3<f32>, weight: f32, index: vec3<i32>, index_pos: vec2<f32>,
        control: u32, texture_weight: vec2<f32>, texture_id: vec2<i32>, i_normal: vec3<f32>, h_in: f32, v_vertex: vec3<f32>, camera_pos: vec3<f32>,
        mat: ptr<function, Mat>) {
    // Control map scale. Scaling before projection saves multiplies.
    let control_scale = decode_scale(control);
    let base_ddx = base_ddx_in * control_scale;
    let base_ddy = base_ddy_in * control_scale;
    let i_vertex = v_vertex * control_scale;
    let h = h_in * control_scale;

    // The index's position, for detiling.
    var i_pos = index_pos * vertex_spacing() * control_scale;

    // Projection: on steep slopes, textures go sideways (snapped to 45 degrees) instead of
    // stretching down from above.
    var i_uv = i_vertex.xz;
    var i_dd = vec4<f32>(base_ddx.xz, base_ddy.xz);
    var p_align = mat2x2<f32>(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0));
    if has_feature(FEATURE_PROJECTION) && i_normal.y <= 0.7071067811865475 {
        p_align = mat2x2<f32>(vec2<f32>(i_normal.z, -i_normal.x), vec2<f32>(i_normal.x, i_normal.z));
        // Fast 45 degree snapping, https://iquilezles.org/articles/noatan/
        var xz = round(normalize(-i_normal.xz) * 1.3065629648763765);
        if abs(xz.x) + abs(xz.y) > 1.5 {
            xz *= 0.7071067811865475;
        }
        xz = vec2<f32>(-xz.y, xz.x);
        i_pos = floor(vec2<f32>(dot(i_pos, xz), -h));
        i_uv = vec2<f32>(dot(i_vertex.xz, xz), -i_vertex.y);
        i_dd = vec4<f32>(dot(base_ddx.xz, xz), -base_ddx.y, dot(base_ddy.xz, xz), -base_ddy.y);
    }

    // Control map rotation, applied apart from detiling to keep UVs continuous.
    let c_angle = decode_angle(control);
    let c_cs_angle = vec2<f32>(cos(c_angle), sin(c_angle));
    i_uv = rotate_vec2(i_uv, c_cs_angle);
    i_pos = rotate_vec2(i_pos, c_cs_angle);

    // The overlay's blend is adjusted by the base's normal map, in world space.
    var world_normal = 1.0;
    let blend = decode_blend(control); // only used for branching
    let sharpness = fma(60.0, terrain.general.x, 4.0);

    // Dual scaling: one texture also sampled at a larger scale far away.
    let dual_on = has_feature(FEATURE_DUAL_SCALING);
    let dual_id = i32(terrain.dual.x);
    var far_factor = 0.0;
    var far: Sampled;
    far.alb = vec4<f32>(0.0);
    far.nrm = vec4<f32>(0.0);
    far.ao = 1.0;
    if dual_on {
        far_factor = clamp(smoothstep(terrain.dual2.x, terrain.dual.w, length(v_vertex - camera_pos)), 0.0, 1.0);
        if far_factor > 0.0 && any(texture_id == vec2<i32>(dual_id)) {
            var far_scale = terrain.textures[dual_id].scale.x * terrain.dual.y;
            if index.z < 0 {
                far_scale *= terrain.dual.z;
            }
            far = sample_texture(dual_id, far_scale, i_uv, i_pos, i_dd, c_cs_angle, p_align);
            // Weighted here when fully far, as the near lookup is skipped.
            if far_factor == 1.0 {
                let id_w = select(texture_weight.y, texture_weight.x, texture_id.x == dual_id);
                let id_weight = exp2(sharpness * log2(weight + id_w + far.alb.a)) * weight;
                world_normal = (tnb * far.nrm.xyz).y;
                add_weighted(mat, far, dual_id, id_weight);
            }
        }
    }
    let far_only = dual_on && far_factor == 1.0;

    // 1st texture.
    if blend < 1.0 && !(far_only && texture_id.x == dual_id) {
        let id = texture_id.x;
        var s = sample_texture(id, terrain.textures[id].scale.x, i_uv, i_pos, i_dd, c_cs_angle, p_align);
        if dual_on && id == dual_id && far_factor > 0.0 {
            s.alb = mix(s.alb, far.alb, far_factor);
            s.nrm = mix(s.nrm, far.nrm, far_factor);
            s.ao = mix(s.ao, far.ao, far_factor);
        }
        world_normal = (tnb * s.nrm.xyz).y;
        let id_weight = exp2(sharpness * log2(weight + texture_weight.x + s.alb.a)) * weight;
        add_weighted(mat, s, id, id_weight);
    }

    // 2nd texture.
    if blend > 0.0 && texture_id.y != texture_id.x && !(far_only && texture_id.y == dual_id) {
        let id = texture_id.y;
        var s = sample_texture(id, terrain.textures[id].scale.x, i_uv, i_pos, i_dd, c_cs_angle, p_align);
        if dual_on && id == dual_id && far_factor > 0.0 {
            s.alb = mix(s.alb, far.alb, far_factor);
            s.nrm = mix(s.nrm, far.nrm, far_factor);
            s.ao = mix(s.ao, far.ao, far_factor);
        }
        let id_weight = exp2(sharpness * log2(weight + texture_weight.y + s.alb.a * clamp(world_normal, 0.0, 1.0))) * weight;
        add_weighted(mat, s, id, id_weight);
    }
}

// The terrain's surface at a pixel, for lighting and the debug views.
struct Surface {
    albedo: vec3<f32>,
    roughness: f32,
    specular: f32,
    normal: vec3<f32>,
    // The terrain's geometric normal (shadows use it).
    w_normal: vec3<f32>,
    ao: f32,
}

fn single_contour(thickness_in: f32, interval: f32, y: f32, y_fwidth: f32, w_normal: vec3<f32>) -> f32 {
    // Don't draw on perfectly flat ground.
    let thickness = thickness_in * step(0.0000001, 1.0 - w_normal.y);
    let mi = max(0.0, thickness - 1.0);
    let ma = max(1.0, thickness);
    let mx = max(0.0, 1.0 - thickness);
    let inv = 1.0 / interval;
    let f = abs(fract((y + interval * 0.5) * inv) - 0.5);
    let df = y_fwidth * inv;
    return clamp((f - df * mi) / (df * (ma - mi) + 1e-8), mx, 1.0);
}

fn terrain_surface(v_vertex: vec3<f32>, lod_info: vec2<f32>) -> Surface {
    let camera_pos = view.world_position;
    let target_pos = terrain.target_pos.xyz;
    let xz_dist = length(v_vertex.xz - target_pos.xz);
    let uv = v_vertex.xz * vertex_density();
    let uv2 = fma(uv, vec2<f32>(region_texel_size()), vec2<f32>(0.5 * region_texel_size()));

    // Derivatives first, while control flow is uniform.
    var base_ddx = dpdxCoarse(v_vertex);
    var base_ddy = dpdyCoarse(v_vertex);
    let flat_normal = normalize(cross(dpdyCoarse(v_vertex), dpdxCoarse(v_vertex)));
    let uv_ddx = dpdx(uv);
    let uv_ddy = dpdy(uv);
    let y_fwidth = fwidth(v_vertex.y);

    // Lookup offsets, ids and blend weights.
    let region_uv = get_index_uv(uv2);
    let index_id = floor(uv);
    let weight = min(fract(uv), vec2<f32>(1.0 - 1e-7));
    let invert = 1.0 - weight;
    let weights = vec4<f32>(
        invert.x * weight.y, // 0
        weight.x * weight.y, // 1
        weight.x * invert.y, // 2
        invert.x * invert.y  // 3
    );

    var index: array<vec3<i32>, 4>;
    // Fast path: when the (0,0) corner is at least two texels inside a region, every sample
    // this cell needs is in the same layer, by integer arithmetic alone.
    index[3] = get_index_coord(index_id); // (0,0)
    let idx_fast = index[3].z >= 0 && max(index[3].x, index[3].y) < i32(region_size()) - 2;
    if idx_fast {
        index[0] = index[3] + vec3<i32>(0, 1, 0); // (0,1)
        index[1] = index[3] + vec3<i32>(1, 1, 0); // (1,1)
        index[2] = index[3] + vec3<i32>(1, 0, 0); // (1,0)
    } else {
        index[0] = get_index_coord(index_id + vec2<f32>(0.0, 1.0));
        index[1] = get_index_coord(index_id + vec2<f32>(1.0, 1.0));
        index[2] = get_index_coord(index_id + vec2<f32>(1.0, 0.0));
    }
    let index_pos = array<vec2<f32>, 4>(index_id + vec2<f32>(0.0, 1.0), index_id + vec2<f32>(1.0, 1.0), index_id + vec2<f32>(1.0, 0.0), index_id);

    // The effective mip level in region space: when it's coarse, skip the extra lookups of
    // the bilinear blend.
    let region_mip = log2(max(length(base_ddx.xz), length(base_ddy.xz)) * vertex_density());
    let bilerp = region_mip < 4.0 && any(vec4<i32>(index[0].z, index[1].z, index[2].z, index[3].z) > vec4<i32>(-1));

    // Terrain normals from the heightmap.
    var index_normal: array<vec3<f32>, 4>;
    var h: array<f32, 4>;
    // Extra derivatives (the world noise background).
    var u = 0.0;
    var v = 0.0;
    if background_mode() == 2u {
        let noise_height = get_noise_height(uv2, xz_dist);
        u += noise_height - get_noise_height(uv2 + vec2<f32>(region_texel_size(), 0.0), xz_dist);
        v += noise_height - get_noise_height(uv2 + vec2<f32>(0.0, region_texel_size()), xz_dist);
    }
    h[3] = get_height(index[3], index_id, vec2<f32>(0.0, 0.0));
    h[2] = get_height(index[2], index_id, vec2<f32>(1.0, 0.0));
    h[0] = get_height(index[0], index_id, vec2<f32>(0.0, 1.0));
    index_normal[3] = normalize(vec3<f32>(h[3] - h[2] + u, vertex_spacing(), h[3] - h[0] + v));
    // The flat world normal, replaced when bilerp is on.
    var w_normal = index_normal[3];
    index_normal[0] = w_normal;
    index_normal[1] = w_normal;
    index_normal[2] = w_normal;
    h[1] = h[3];

    // Derivatives adjusted for the mipmap bias and the depth blur.
    let bias = mix(terrain.mips.y, terrain.mips.z + 1.0, smoothstep(0.0, 1.0, (xz_dist - terrain.mips.x) * DIV_1024));
    base_ddx *= bias;
    base_ddy *= bias;

    // The colour map.
    var color_map = COLOR_MAP_DEF;
    if region_uv.z > -1.0 {
        color_map = textureSampleLevel(color_maps, color_sampler, region_uv.xy, i32(region_uv.z), region_mip);
    }

    // Smooth normals and a hand-interpolated colour map, which fixes cross-region artifacts.
    if bilerp {
        if has_feature(FEATURE_FILTER_LINEAR) {
            color_map = color_load(index[0]) * weights[0] + color_load(index[1]) * weights[1] + color_load(index[2]) * weights[2] + color_load(index[3]) * weights[3];
        } else {
            color_map = color_load(index[3]);
        }
        h[1] = get_height(index[1], index_id, vec2<f32>(1.0, 1.0));
        var i4: vec3<i32>;
        var i5: vec3<i32>;
        var i6: vec3<i32>;
        var i7: vec3<i32>;
        if idx_fast {
            i4 = index[3] + vec3<i32>(1, 2, 0);
            i5 = index[3] + vec3<i32>(2, 1, 0);
            i6 = index[3] + vec3<i32>(2, 0, 0);
            i7 = index[3] + vec3<i32>(0, 2, 0);
        } else {
            i4 = get_index_coord(index_id + vec2<f32>(1.0, 2.0));
            i5 = get_index_coord(index_id + vec2<f32>(2.0, 1.0));
            i6 = get_index_coord(index_id + vec2<f32>(2.0, 0.0));
            i7 = get_index_coord(index_id + vec2<f32>(0.0, 2.0));
        }
        let h_4 = get_height(i4, index_id, vec2<f32>(1.0, 2.0));
        let h_5 = get_height(i5, index_id, vec2<f32>(2.0, 1.0));
        let h_6 = get_height(i6, index_id, vec2<f32>(2.0, 0.0));
        let h_7 = get_height(i7, index_id, vec2<f32>(0.0, 2.0));
        index_normal[0] = normalize(vec3<f32>(h[0] - h[1] + u, vertex_spacing(), h[0] - h_7 + v));
        index_normal[1] = normalize(vec3<f32>(h[1] - h_5 + u, vertex_spacing(), h[1] - h_4 + v));
        index_normal[2] = normalize(vec3<f32>(h[2] - h_6 + u, vertex_spacing(), h[2] - h[1] + v));
        w_normal = index_normal[0] * weights[0] + index_normal[1] * weights[1] + index_normal[2] * weights[2] + index_normal[3] * weights[3];
    }

    var surface: Surface;
    if terrain.general.z > 0.5 {
        w_normal = flat_normal;
    }
    let w_tangent = normalize(cross(w_normal, vec3<f32>(0.0, 0.0, 1.0)));
    let w_binormal = normalize(cross(w_normal, w_tangent));
    let tnb = mat3x3<f32>(w_tangent, w_normal, w_binormal);

    // The control pixels: 1-4 lookups.
    var control = vec4<u32>(control_load(index[3]));
    if bilerp {
        control = vec4<u32>(control_load(index[0]), control_load(index[1]), control_load(index[2]), control.w);
    }

    // The autoshader: where on (or outside regions), pick textures by slope and height.
    if has_feature(FEATURE_AUTO_SHADER) {
        let auto_blend = clamp(fma(terrain.auto_shader.x * 2.0, w_normal.y - 1.0, 1.0) - terrain.auto_shader.y * 0.01 * v_vertex.y, 0.0, 1.0);
        let is_auto = (control & vec4<u32>(1u)) | select(vec4<u32>(0u), vec4<u32>(1u), vec4<i32>(index[0].z, index[1].z, index[2].z, index[3].z) < vec4<i32>(0));
        let u_auto = ((u32(terrain.auto_shader.z) & 0x1Fu) << 27u) | ((u32(terrain.auto_shader.w) & 0x1Fu) << 22u) | ((u32(fma(auto_blend, 255.0, 0.5)) & 0xFFu) << 14u);
        control = control * (vec4<u32>(1u) - is_auto) + vec4<u32>(u_auto) * is_auto;
    }

    // Texture ids for each index, decoded at once.
    let t_id0 = vec4<i32>((control >> vec4<u32>(27u)) & vec4<u32>(0x1Fu));
    let t_id1 = vec4<i32>((control >> vec4<u32>(22u)) & vec4<u32>(0x1Fu));
    let texture_ids = array<vec2<i32>, 4>(vec2<i32>(t_id0.x, t_id1.x), vec2<i32>(t_id0.y, t_id1.y), vec2<i32>(t_id0.z, t_id1.z), vec2<i32>(t_id0.w, t_id1.w));
    // Uninterpolated weights.
    var weights_id_1 = vec4<f32>((control >> vec4<u32>(14u)) & vec4<u32>(0xFFu)) * DIV_255;
    var weights_id_0 = 1.0 - weights_id_1;
    var t_weights = array<vec2<f32>, 4>(
        vec2<f32>(weights_id_0[0], weights_id_1[0]),
        vec2<f32>(weights_id_0[1], weights_id_1[1]),
        vec2<f32>(weights_id_0[2], weights_id_1[2]),
        vec2<f32>(weights_id_0[3], weights_id_1[3]));
    // Interpolated weights: how much of each id there is over the four corners.
    if bilerp {
        t_weights = array<vec2<f32>, 4>(vec2<f32>(0.0), vec2<f32>(0.0), vec2<f32>(0.0), vec2<f32>(0.0));
        weights_id_0 *= weights;
        weights_id_1 *= weights;
        for (var i = 0; i < 4; i++) {
            let w_0 = vec2<f32>(weights_id_0[i]);
            let w_1 = vec2<f32>(weights_id_1[i]);
            let id_0 = texture_ids[i].xx;
            let id_1 = texture_ids[i].yy;
            for (var j = 0; j < 4; j++) {
                let eq0 = select(vec2<f32>(0.0), vec2<f32>(1.0), texture_ids[j] == id_0);
                let eq1 = select(vec2<f32>(0.0), vec2<f32>(1.0), texture_ids[j] == id_1);
                t_weights[j] += fma(w_0, eq0, w_1 * eq1);
            }
        }
    }

    // Accumulate every texture's data: 2-4 lookups, 6-12 with bilerp.
    var mat: Mat;
    mat.albedo_height = vec4<f32>(0.0);
    mat.normal_rough = vec4<f32>(0.0);
    mat.normal_map_depth = 0.0;
    mat.ao = 0.0;
    mat.ao_affect = 0.0;
    mat.total_weight = 0.0;
    accumulate_material(base_ddx, base_ddy, tnb, weights[3], index[3], index_pos[3], control[3], t_weights[3], texture_ids[3], index_normal[3], h[3], v_vertex, camera_pos, &mat);
    if bilerp {
        accumulate_material(base_ddx, base_ddy, tnb, weights[2], index[2], index_pos[2], control[2], t_weights[2], texture_ids[2], index_normal[2], h[2], v_vertex, camera_pos, &mat);
        accumulate_material(base_ddx, base_ddy, tnb, weights[1], index[1], index_pos[1], control[1], t_weights[1], texture_ids[1], index_normal[1], h[1], v_vertex, camera_pos, &mat);
        accumulate_material(base_ddx, base_ddy, tnb, weights[0], index[0], index_pos[0], control[0], t_weights[0], texture_ids[0], index_normal[0], h[0], v_vertex, camera_pos, &mat);
    }

    // Back to the 0-1 range.
    let weight_inv = 1.0 / max(mat.total_weight, 1e-8);
    mat.albedo_height *= weight_inv;
    mat.normal_rough *= weight_inv;
    mat.normal_map_depth *= weight_inv;
    mat.ao *= weight_inv;
    mat.ao_affect *= weight_inv;

    var normal_map = fma(normalize(mat.normal_rough.xzy), vec3<f32>(0.5), vec3<f32>(0.5));
    let distant_normal_amplifier = clamp(max(length(base_ddx.xz), length(base_ddy.xz)), 1.0, terrain.general.y);
    mat.normal_map_depth *= distant_normal_amplifier;

    // Macro variation: two noise lookups tint the ground.
    if has_feature(FEATURE_MACRO_VARIATION) {
        let angle = terrain.macro3.x;
        let s1 = terrain.macro2.w * 0.1;
        let rot = vec2<f32>(cos(angle), sin(angle));
        let n1_uv = rotate_vec2(fma(uv, vec2<f32>(s1), terrain.macro3.yz), rot);
        let noise1 = textureSampleGrad(noise_texture, noise_sampler, n1_uv, rotate_vec2(uv_ddx * s1, rot), rotate_vec2(uv_ddy * s1, rot)).r;
        let s2 = terrain.macro3.w * 0.1;
        let noise2 = textureSampleGrad(noise_texture, noise_sampler, uv * s2, uv_ddx * s2, uv_ddy * s2).r;
        var macrov = mix(terrain.macro1.rgb, vec3<f32>(1.0), noise1);
        macrov *= mix(terrain.macro2.rgb, vec3<f32>(1.0), noise2);
        mat.albedo_height = vec4<f32>(mat.albedo_height.rgb * mix(vec3<f32>(1.0), macrov, clamp(w_normal.y + terrain.macro1.a, 0.0, 1.0)), mat.albedo_height.a);
    }

    // Wetness: the colour map's alpha, 0-1 to -1..1, as a roughness change.
    let wetness = fma(color_map.a, -2.0, 1.0);
    let roughness = clamp(mat.normal_rough.a - wetness, 0.0, 1.0);
    // Specular, suppressed where the ground faces away from the sun; wetness after, so wet
    // ground still reflects the sky after sunset.
    let terrain_facing_light = clamp(dot(w_normal, normalize(terrain.light.xyz)), 0.0, 1.0);
    var specular = 1.0 - mat.normal_rough.a;
    specular *= terrain_facing_light;
    specular = clamp(specular + wetness, 0.0, 1.0);

    surface.albedo = mat.albedo_height.rgb * color_map.rgb;
    surface.roughness = roughness;
    surface.specular = specular;
    surface.ao = clamp(mat.ao, 0.0, 1.0);
    var normal_depth = mat.normal_map_depth;

    // The debug views (Terrain3D's debug_views and pbr_views).
    let debug = terrain.modes.z;
    if debug != 0u {
        surface.roughness = 0.7;
        surface.specular = 0.0;
        surface.ao = 1.0;
        normal_depth = 0.0;
        let ruv = get_index_coord(floor(uv));
        let rcontrol = control_load(ruv);
        switch debug {
            case 1u: { // checkered
                let p = uv;
                let w = max(abs(uv_ddx), abs(uv_ddy)) + 0.01;
                let i = 2.0 * (abs(fract((p - 0.5 * w) / 2.0) - 0.5) - abs(fract((p + 0.5 * w) / 2.0) - 0.5)) / w;
                surface.albedo = vec3<f32>((0.5 - 0.5 * i.x * i.y) * 0.2 + 0.2);
            }
            case 2u: { surface.albedo = vec3<f32>(0.2); } // grey
            case 3u: { // heightmap
                let lo = min(terrain.debug1.x, terrain.debug1.y);
                let hi = max(terrain.debug1.x, terrain.debug1.y);
                var factor = clamp((v_vertex.y - lo) / max(hi - lo, 1e-6), 0.0, 1.0);
                factor = mix(factor, 1.0 - factor, f32(terrain.debug1.y < terrain.debug1.x));
                surface.albedo = vec3<f32>(smoothstep(0.0, 1.0, factor));
            }
            case 4u: { // jaggedness
                let h0 = height_load(get_index_coord(index_id + vec2<f32>(0.0, 1.0)));
                let h1 = height_load(get_index_coord(index_id + vec2<f32>(1.0, 1.0)));
                let h2 = height_load(get_index_coord(index_id + vec2<f32>(1.0, 0.0)));
                let h3 = height_load(get_index_coord(index_id));
                let h4 = height_load(get_index_coord(index_id + vec2<f32>(2.0, 0.0)));
                let h5 = height_load(get_index_coord(index_id + vec2<f32>(0.0, 2.0)));
                let n0 = normalize(vec3<f32>(h0 - h1, vertex_spacing(), h0 - h5));
                let n1 = normalize(vec3<f32>(h2 - h4, vertex_spacing(), h2 - h1));
                let n2 = normalize(vec3<f32>(h3 - h2, vertex_spacing(), h3 - h0));
                let jag = max(length(n2 - n1), length(n2 - n0));
                surface.albedo = vec3<f32>(0.01 + pow(jag, 8.0));
            }
            case 5u: { // autoshader
                surface.albedo = vec3<f32>(f32((rcontrol & 1u) == 1u || ruv.z < 0));
                surface.roughness = 1.0;
            }
            case 6u: { // control texture
                var colors = array<vec3<f32>, 32>(
                    vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 1.0),
                    vec3<f32>(0.0, 1.0, 1.0), vec3<f32>(1.0, 1.0, 0.0), vec3<f32>(0.2, 0.0, 0.0), vec3<f32>(0.0, 0.2, 0.0),
                    vec3<f32>(0.0, 0.0, 0.35), vec3<f32>(0.2, 0.0, 0.2), vec3<f32>(0.0, 0.2, 0.2), vec3<f32>(0.2, 0.2, 0.0),
                    vec3<f32>(0.1, 0.0, 0.0), vec3<f32>(0.0, 0.1, 0.0), vec3<f32>(0.0, 0.0, 0.15), vec3<f32>(0.1, 0.0, 0.1),
                    vec3<f32>(0.0, 0.1, 0.1), vec3<f32>(0.1, 0.1, 0.0), vec3<f32>(0.2, 0.05, 0.05), vec3<f32>(0.1, 0.3, 0.1),
                    vec3<f32>(0.05, 0.05, 0.2), vec3<f32>(0.1, 0.05, 0.2), vec3<f32>(0.05, 0.15, 0.2), vec3<f32>(0.2, 0.2, 0.1),
                    vec3<f32>(1.0), vec3<f32>(0.5), vec3<f32>(0.35), vec3<f32>(0.25),
                    vec3<f32>(0.15), vec3<f32>(0.1), vec3<f32>(0.05), vec3<f32>(0.0125));
                let c_base = colors[((rcontrol >> 27u) & 0x1Fu)];
                let c_over = colors[((rcontrol >> 22u) & 0x1Fu)];
                let b = f32(((rcontrol >> 14u) & 0xFFu)) * DIV_255;
                let base_over = select(0.0, 1.0, length(fract(uv) - 0.5) < fma(b, 0.45, 0.1));
                surface.albedo = mix(c_base, c_over, base_over);
                surface.roughness = 1.0;
            }
            case 7u: { // control blend
                let is_auto = f32(has_feature(FEATURE_AUTO_SHADER) && ((rcontrol & 1u) == 1u || ruv.z < 0));
                surface.albedo = vec3<f32>(f32(((rcontrol >> 14u) & 0xFFu)) * DIV_255) * (1.0 - is_auto) + vec3<f32>(0.2, 0.0, 0.0) * is_auto;
                surface.roughness = 1.0;
            }
            case 8u: { // control angle
                var colors = array<vec3<f32>, 16>(
                    vec3<f32>(1.0, 0.2, 0.0), vec3<f32>(0.8, 0.0, 0.2), vec3<f32>(0.6, 0.0, 0.4), vec3<f32>(0.4, 0.0, 0.6),
                    vec3<f32>(0.2, 0.0, 0.8), vec3<f32>(0.1, 0.1, 0.8), vec3<f32>(0.0, 0.2, 0.8), vec3<f32>(0.0, 0.4, 0.6),
                    vec3<f32>(0.0, 0.6, 0.4), vec3<f32>(0.0, 0.8, 0.2), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.2, 1.0, 0.0),
                    vec3<f32>(0.4, 1.0, 0.0), vec3<f32>(0.6, 1.0, 0.0), vec3<f32>(0.8, 0.6, 0.0), vec3<f32>(1.0, 0.4, 0.0));
                surface.albedo = colors[((rcontrol >> 10u) & 0xFu)];
                surface.roughness = 1.0;
            }
            case 9u: { // control scale
                var colors = array<vec3<f32>, 8>(
                    vec3<f32>(0.5, 0.5, 0.5), vec3<f32>(0.675, 0.25, 0.375), vec3<f32>(0.75, 0.125, 0.25), vec3<f32>(0.875, 0.0, 0.125),
                    vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0, 0.166, 0.833), vec3<f32>(0.166, 0.333, 0.666));
                surface.albedo = colors[((rcontrol >> 7u) & 0x7u)];
                surface.roughness = 1.0;
            }
            case 10u: { surface.albedo = color_map.rgb; } // colour map
            case 11u: { surface.albedo = vec3<f32>(color_map.a); } // roughness map
            case 12u: { surface.albedo = mat.albedo_height.rgb; } // texture albedo
            case 13u: { surface.albedo = vec3<f32>(mat.albedo_height.a); } // texture height
            case 14u: { surface.albedo = fma(normalize(mat.normal_rough.xzy), vec3<f32>(0.5), vec3<f32>(0.5)); } // texture normal
            case 15u: { surface.albedo = vec3<f32>(mat.normal_rough.a); } // texture roughness
            case 16u: { surface.albedo = vec3<f32>(mat.ao); } // texture AO
            case 17u: { // LODs (z3d's): a colour per clipmap ring, darker where vertices morph
                var colors = array<vec3<f32>, 8>(
                    vec3<f32>(0.9, 0.2, 0.2), vec3<f32>(0.9, 0.6, 0.1), vec3<f32>(0.85, 0.85, 0.2), vec3<f32>(0.2, 0.8, 0.3),
                    vec3<f32>(0.2, 0.7, 0.9), vec3<f32>(0.3, 0.35, 0.9), vec3<f32>(0.7, 0.3, 0.9), vec3<f32>(0.9, 0.9, 0.9));
                let lod = u32(clamp(lod_info.x, 0.0, 7.0));
                surface.albedo = colors[lod] * (1.0 - 0.55 * lod_info.y);
            }
            default: {}
        }
        normal_map = vec3<f32>(0.5, 0.5, 1.0);
    }

    // Overlays.
    let overlays = terrain.modes.w;
    if (overlays & OVERLAY_SLOPE) != 0u {
        let slope_deg = degrees(acos(clamp(w_normal.y, -1.0, 1.0)));
        let softness = 12.0;
        let intensity = smoothstep(terrain.debug1.z - softness * 0.5, terrain.debug1.z + softness * 0.5, slope_deg);
        let ramp = smoothstep(terrain.debug1.w - softness * 0.5, terrain.debug1.w + softness * 0.5, slope_deg);
        let col = mix(vec3<f32>(1.0, 0.835, 0.0), vec3<f32>(1.0, 0.0, 0.0), ramp);
        surface.albedo *= mix(vec3<f32>(1.0), col, intensity);
    }
    if (overlays & OVERLAY_CONTOURS) != 0u {
        let interval = max(terrain.debug2.x, 0.01);
        let index_line = single_contour(2.0, interval, v_vertex.y, y_fwidth, w_normal);
        let inter_line = single_contour(1.2, interval * 0.2, v_vertex.y, y_fwidth, w_normal);
        let contrib = max(1.0 - index_line, (1.0 - inter_line) * 0.8);
        surface.albedo = mix(surface.albedo, vec3<f32>(0.0), contrib * 0.8);
    }
    if (overlays & OVERLAY_VERTEX_GRID) != 0u {
        let grid_line = 0.05;
        let distance_factor = clamp(1.0 - length(camera_pos - v_vertex) / 300.0, 0.0, 1.0);
        var vmul = vec3<f32>(0.0);
        var vadd = vec3<f32>(0.0);
        if fmod(uv.x + grid_line * 0.5, 1.0) < grid_line || fmod(uv.y + grid_line * 0.5, 1.0) < grid_line {
            vmul = vec3<f32>(0.5) * distance_factor;
        }
        if fmod(uv.x + grid_line * 2.0, 1.0) < grid_line * 4.0 && fmod(uv.y + grid_line * 2.0, 1.0) < grid_line * 4.0 {
            vadd = vec3<f32>(0.15) * distance_factor;
        }
        surface.albedo = fma(surface.albedo, 1.0 - vmul, vadd);
    }
    if (overlays & OVERLAY_REGION_GRID) != 0u {
        let r = uv * region_texel_size();
        let w = fwidth(r) * 1.5;
        let g = abs(fract(r + 0.5) - 0.5);
        let line = 1.0 - min(smoothstep(vec2<f32>(0.0), w, g).x, smoothstep(vec2<f32>(0.0), w, g).y);
        surface.albedo = mix(surface.albedo, vec3<f32>(0.9, 0.3, 0.1), line);
    }

    // The final normal: the normal map applied with its depth, as Godot does.
    let nm_xy = normal_map.xy * 2.0 - 1.0;
    let nm = vec3<f32>(nm_xy, sqrt(max(0.0, 1.0 - dot(nm_xy, nm_xy))));
    surface.normal = normalize(mix(w_normal, w_tangent * nm.x + w_binormal * nm.y + w_normal * nm.z, normal_depth));
    surface.w_normal = w_normal;
    return surface;
}

@if(!PREPASS_PIPELINE || DEFERRED_PREPASS)
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    var lod_info = vec2<f32>(0.0);
@if(VERTEX_UVS_A)
    lod_info = in.uv;
    let surface = terrain_surface(in.world_position.xyz, lod_info);
    pbr_input.material.base_color = vec4<f32>(surface.albedo, 1.0);
    pbr_input.material.perceptual_roughness = max(surface.roughness, 0.045);
    pbr_input.material.metallic = 0.0;
    pbr_input.material.reflectance = vec3<f32>(surface.specular);
    pbr_input.diffuse_occlusion *= surface.ao;
    pbr_input.specular_occlusion *= surface.ao;
    pbr_input.world_normal = surface.w_normal;
    pbr_input.N = surface.normal;

    var out: FragmentOutput;
@if(PREPASS_PIPELINE) {
    out = deferred_output(in, pbr_input);
} @else {
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
}
    return out;
}
