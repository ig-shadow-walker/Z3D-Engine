// Trail ribbons, the core: a thin hot strip (Ultra Elements' TRAIL_VERT + TRAIL_LINES_FRAG).
// Vertices come from Trails (trails.rs), one pair per committed point.

import z3d_engine::vfx::fx::emit;
import z3d_engine::vfx::ribbon::{strip_side, view_depth, wire_half_width};
import bevy_pbr::render::mesh_view_bindings::view;

struct TrailVertex {
    @location(0) position: vec3<f32>,
    // x: along (0 head .. 1 tail), y: side (-1 or 1).
    @location(1) uv: vec2<f32>,
    // xyz: tangent, w: width (tapered).
    @location(2) shape: vec4<f32>,
    // rgb: colour times intensity, a: the glow's intensity (share of the core's).
    @location(3) color: vec4<f32>,
    // x: fade, y: glow width multiplier, z: head cap (0..1), w: distortion (metres).
    @location(4) look: vec4<f32>,
}

struct TrailOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) dist: vec2<f32>,
}

@vertex
fn vertex(v: TrailVertex) -> TrailOut {
    var o: TrailOut;
    let view_z = view_depth(v.position);
    let side = strip_side(v.position, v.shape.xyz);
    let w = wire_half_width(v.shape.w, view_z);
    o.color = v.color.rgb * v.look.x * w.y;
    o.uv = v.uv;
    o.dist = vec2<f32>(0.0);
    o.clip = view.clip_from_world * vec4<f32>(v.position + side * v.uv.y * w.x, 1.0);
    return o;
}

@fragment
fn fragment(o: TrailOut) -> @location(0) vec4<f32> {
    let v = 1.0 - o.uv.y * o.uv.y;
    return vec4<f32>(emit(o.color * v * v), 1.0);
}
