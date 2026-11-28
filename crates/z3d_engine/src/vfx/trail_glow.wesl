// Trail ribbons, the glow round the core (Ultra Elements' TRAIL_FX path): wide, gaussian across,
// faded in over the first two points so it never ends in a square cap. Its vertex stage also
// serves the trail's distortion (trail_distort.wesl).

import z3d_engine::vfx::fx::emit;
import z3d_engine::vfx::ribbon::{strip_side, view_depth, wire_half_width, distort_per_metre};
import bevy_pbr::render::mesh_view_bindings::view;

struct TrailVertex {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) shape: vec4<f32>,
    @location(3) color: vec4<f32>,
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
    let cap = v.look.z;
    let w = wire_half_width(v.shape.w * v.look.y * mix(0.4, 1.0, cap), view_z);
    o.color = v.color.rgb * v.color.a * v.look.x * w.y * cap;
    o.dist = distort_per_metre(v.position, side, view_z) * v.look.w * v.look.x;
    o.uv = v.uv;
    o.clip = view.clip_from_world * vec4<f32>(v.position + side * v.uv.y * w.x, 1.0);
    return o;
}

@fragment
fn fragment(o: TrailOut) -> @location(0) vec4<f32> {
    let v = o.uv.y;
    // A gaussian that's zero at the strip's edge.
    let g = max(exp(-4.0 * v * v) - 0.0183, 0.0);
    return vec4<f32>(emit(o.color * g), 1.0);
}
