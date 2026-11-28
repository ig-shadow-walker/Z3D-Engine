// Camera-facing strips (`z3d_engine::vfx::ribbon`), after Ultra Elements' STRIP_GLSL: what trail
// and analytic-ribbon shaders share. A strip is never drawn thinner than 1.5 pixels; the width it
// lacks comes back as intensity (`aa`), so thin wires fade out instead of breaking into dashes.
// Distortion amounts are metres of apparent displacement at the strip's depth.
//
// An analytic ribbon's vertex shader (the spell's own) computes its centreline from t and the
// ribbon's four vec4s, then hands it to `place`:
//
//     import z3d_engine::vfx::ribbon::{RibbonVertex, RibbonOut, place, path_step};
//
//     fn path(t: f32, v: RibbonVertex) -> vec4<f32> {   // xyz: the point, w: its width
//         let a = t * 12.0 + v.p0.w;
//         return vec4<f32>(v.p0.xyz + vec3<f32>(cos(a), t * 2.0, sin(a)) * v.p1.x, 0.05 * (1.0 - t));
//     }
//
//     @vertex
//     fn vertex(v: RibbonVertex) -> RibbonOut {
//         let t = v.uv.x;
//         let h = path_step();
//         let c = path(t, v);
//         return place(v, c.xyz, path(min(t + h, 1.0), v).xyz - path(max(t - h, 0.0), v).xyz, c.w);
//     }

import bevy_pbr::render::mesh_view_bindings::{view, view_transmission_texture, view_transmission_sampler};
import z3d_engine::vfx::fx::fx;

// One vertex of an analytic ribbon: uv.x is t along it (0..1), uv.y the side (-1 or 1); p0..p3
// its four vec4s (the spell decides what they mean); color.rgb its colour times intensity, color.a
// whether it's on.
struct RibbonVertex {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) p0: vec4<f32>,
    @location(3) p1: vec4<f32>,
    @location(4) p2: vec4<f32>,
    @location(5) p3: vec4<f32>,
    @location(6) color: vec4<f32>,
}

// What a ribbon's fragment shaders get: uv (x along 0..1, y across -1..1), its depth, the
// thin-wire intensity, the screen-space distortion per metre, and the ribbon's own numbers.
struct RibbonOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) view_z: f32,
    @location(2) aa: f32,
    @location(3) dist: vec2<f32>,
    @location(4) @interpolate(flat) p0: vec4<f32>,
    @location(5) @interpolate(flat) p1: vec4<f32>,
    @location(6) @interpolate(flat) p2: vec4<f32>,
    @location(7) @interpolate(flat) p3: vec4<f32>,
    @location(8) @interpolate(flat) color: vec3<f32>,
}

// The step between path samples for the tangent: half a segment (fx.params[0].x is the segment
// count, set by AnalyticRibbons).
fn path_step() -> f32 {
    return 0.5 / max(fx.params[0].x, 1.0);
}

// Pixels per metre at view depth 1.
fn px_per_metre() -> f32 {
    return 0.5 * view.viewport.w * view.clip_from_view[1][1];
}

// x: the world half width to expand by; y: aa (true width / drawn width).
fn wire_half_width(width: f32, view_z: f32) -> vec2<f32> {
    let px = width * px_per_metre() / max(view_z, 1e-3);
    let clamped = max(px, 1.5);
    return vec2<f32>(0.5 * width * clamped / max(px, 1e-6), px / clamped);
}

// The unit side vector of a strip through p with tangent t, facing the camera.
fn strip_side(p: vec3<f32>, t: vec3<f32>) -> vec3<f32> {
    let s = cross(t, p - view.world_position);
    let l = length(s);
    if (l > 1e-7) {
        return s / l;
    }
    return vec3<f32>(1.0, 0.0, 0.0);
}

fn view_depth(p: vec3<f32>) -> f32 {
    return -(view.view_from_world * vec4<f32>(p, 1.0)).z;
}

// The screen offset (fraction of the screen, y up) of 1 m of apparent displacement along `dir` at p.
fn distort_per_metre(p: vec3<f32>, dir: vec3<f32>, view_z: f32) -> vec2<f32> {
    let res = view.viewport.zw;
    let a = view.clip_from_world * vec4<f32>(p, 1.0);
    let b = view.clip_from_world * vec4<f32>(p + dir * 0.01 * view_z, 1.0);
    let px = (b.xy / b.w - a.xy / a.w) * res;
    var d = vec2<f32>(1.0, 0.0);
    if (dot(px, px) > 1e-12) {
        d = normalize(px);
    }
    let h = 0.5 * view.clip_from_view[1][1] / max(view_z, 1e-3);
    return d * vec2<f32>(h * res.y / res.x, h);
}

// Nothing drawn (every vertex outside the clip volume).
fn collapsed() -> RibbonOut {
    var o: RibbonOut;
    o.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    o.uv = vec2<f32>(0.0);
    o.view_z = 1.0;
    o.aa = 0.0;
    o.dist = vec2<f32>(0.0);
    o.p0 = vec4<f32>(0.0);
    o.p1 = vec4<f32>(0.0);
    o.p2 = vec4<f32>(0.0);
    o.p3 = vec4<f32>(0.0);
    o.color = vec3<f32>(0.0);
    return o;
}

// An analytic ribbon's vertex, from its centreline point p, tangent and width.
fn place(v: RibbonVertex, p: vec3<f32>, tangent: vec3<f32>, width: f32) -> RibbonOut {
    if (v.color.a <= 0.0) {
        return collapsed();
    }
    var o: RibbonOut;
    let side = strip_side(p, tangent);
    o.view_z = view_depth(p);
    let w = wire_half_width(width, o.view_z);
    o.aa = w.y;
    o.dist = distort_per_metre(p, side, o.view_z);
    o.uv = v.uv;
    o.p0 = v.p0;
    o.p1 = v.p1;
    o.p2 = v.p2;
    o.p3 = v.p3;
    o.color = v.color.rgb;
    o.clip = view.clip_from_world * vec4<f32>(p + side * v.uv.y * w.x, 1.0);
    return o;
}

// The scene behind a fragment at `frag` (its @builtin(position)), shifted by `offset` (a fraction
// of the screen, y up), premultiplied with coverage `alpha`: for Refract shapes.
fn refract_scene(frag: vec4<f32>, offset: vec2<f32>, alpha: f32) -> vec4<f32> {
    let uv = frag.xy / view.viewport.zw + vec2<f32>(offset.x, -offset.y);
    let c = textureSampleLevel(view_transmission_texture, view_transmission_sampler, uv, 0.0).rgb;
    return vec4<f32>(c * alpha, alpha);
}

// How much of a Refract shape covers the scene for a screen offset: none where it doesn't move
// the scene (so its edges never show), whole from a third of a pixel.
fn refract_coverage(offset: vec2<f32>) -> f32 {
    return clamp(length(offset * view.viewport.zw) * 3.0, 0.0, 1.0);
}
