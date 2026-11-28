// What effect shapes can read of the scene behind them (`z3d_engine::vfx::scene`): its colour (the
// view's transmission texture, for `FxBlend::Refract` shapes) and its depth (the depth prepass,
// when the camera has one), plus the shared optics of refracting surfaces, after Ultra Elements'
// Refraction.js. Without a transmission texture `scene_color` is black and `has_scene_color()`
// false; without a depth prepass `scene_depth` is 0 (as far as can be).
//
// Units: metres, linear radiance, absorption in 1/m, cosines of unit vectors. `frag` is the
// fragment's @builtin(position) (`mesh.position`).

import bevy_pbr::render::mesh_view_bindings as vb;
import bevy_pbr::render::mesh_view_bindings::view;
import bevy_pbr::prepass::utils;
import z3d_engine::vfx::fx;

@if(VIEW_TRANSMISSION_TEXTURE)
fn scene_color(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(vb::view_transmission_texture, vb::view_transmission_sampler, uv, 0.0).rgb;
}
@if(!VIEW_TRANSMISSION_TEXTURE)
fn scene_color(uv: vec2<f32>) -> vec3<f32> {
    return vec3<f32>(0.0);
}

@if(VIEW_TRANSMISSION_TEXTURE)
fn has_scene_color() -> bool {
    return true;
}
@if(!VIEW_TRANSMISSION_TEXTURE)
fn has_scene_color() -> bool {
    return false;
}

// The opaque scene's depth (reversed: 1 near, 0 far) under this fragment.
@if(DEPTH_PREPASS)
fn scene_depth(frag: vec4<f32>) -> f32 {
    return utils::prepass_depth(frag, 0u);
}
@if(!DEPTH_PREPASS)
fn scene_depth(frag: vec4<f32>) -> f32 {
    return 0.0;
}

@if(DEPTH_PREPASS)
fn has_scene_depth() -> bool {
    return true;
}
@if(!DEPTH_PREPASS)
fn has_scene_depth() -> bool {
    return false;
}

// The fragment's place on the screen, 0..1 with y down (texture space).
fn screen_uv(frag: vec4<f32>) -> vec2<f32> {
    return (frag.xy - view.viewport.xy) / view.viewport.zw;
}

// Metres along the view axis from the camera to a world point.
fn view_z(p: vec3<f32>) -> f32 {
    return -(view.view_from_world * vec4<f32>(p, 1.0)).z;
}

// Metres along the view axis to the opaque scene under this fragment (very far without depth).
fn scene_view_z(frag: vec4<f32>) -> f32 {
    return fx::linear_depth(scene_depth(frag));
}

// 0 where a fragment at view depth `z` touches the scene behind it, 1 `dist` metres in front.
fn soft_fade(frag: vec4<f32>, z: f32, dist: f32) -> f32 {
    return clamp((scene_view_z(frag) - z) / dist, 0.0, 1.0);
}

// The world position of the opaque scene under this fragment (needs the depth prepass).
fn scene_world(frag: vec4<f32>) -> vec3<f32> {
    let uv = screen_uv(frag);
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, scene_depth(frag), 1.0);
    let w = view.world_from_clip * ndc;
    return w.xyz / w.w;
}

// A world point on the screen, 0..1 with y down.
fn world_to_uv(p: vec3<f32>) -> vec2<f32> {
    let c = view.clip_from_world * vec4<f32>(p, 1.0);
    let ndc = c.xy / c.w;
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

// Schlick. cos_theta = dot(n, v); f0 = 0.02 for water and ice (IOR ~1.33).
fn fresnel(cos_theta: f32, f0: f32) -> f32 {
    let m = 1.0 - clamp(cos_theta, 0.0, 1.0);
    let m2 = m * m;
    return f0 + (1.0 - f0) * m2 * m2 * m;
}

// Rough surfaces stop short of a white rim at grazing (Lagarde 2014).
fn fresnel_rough(cos_theta: f32, f0: f32, roughness: f32) -> f32 {
    let f90 = max(1.0 - 0.7 * roughness, f0);
    let m = 1.0 - clamp(cos_theta, 0.0, 1.0);
    let m2 = m * m;
    return f0 + (f90 - f0) * m2 * m2 * m;
}

// Transmittance after `dist` metres of a medium with `absorption` (1/m) per channel.
fn beer_lambert(absorption: vec3<f32>, dist: f32) -> vec3<f32> {
    return exp(-absorption * dist);
}

// The sky along r, without a sky cube: ambient above, darker below, the sun's lobe for sharp
// reflections. A stand-in for the original's mipmapped sky cube.
fn env_reflect(r: vec3<f32>, roughness: f32) -> vec3<f32> {
    let up = clamp(r.y * 0.5 + 0.5, 0.0, 1.0);
    let sky = fx::fx.ambient.rgb * mix(0.35, 1.6, up);
    let sharp = pow(max(1.0 - roughness, 0.0), 2.0);
    let lobe = pow(max(dot(r, fx::fx.sun_dir.xyz), 0.0), mix(8.0, 900.0, sharp));
    return sky + fx::fx.sun_color.rgb * lobe * mix(0.5, 30.0, sharp);
}

// The scene seen through a surface at `world` (normal n, v towards the camera): the lookup moves
// to where the refracted ray is after `thickness` metres. If it lands on something in front of the
// surface it falls back to the straight-through lookup, so edges get no outline. rgb: the scene;
// a: metres (view z) from the surface to the opaque scene behind the lookup.
fn scene_refract(frag: vec4<f32>, world: vec3<f32>, n: vec3<f32>, v: vec3<f32>, ior: f32, thickness: f32) -> vec4<f32> {
    let px = 1.0 / view.viewport.zw;
    let uv0 = screen_uv(frag);
    let rd = refract(-v, n, 1.0 / ior);
    let uv = clamp(world_to_uv(world + rd * thickness), px, 1.0 - px);
    let zs = view_z(world);
    let z0 = scene_view_z(frag);
    var z1 = z0;
    if (has_scene_depth()) {
        let frag1 = vec4<f32>(uv * view.viewport.zw + view.viewport.xy, frag.z, frag.w);
        z1 = fx::linear_depth(scene_depth(frag1));
    }
    let keep = smoothstep(zs - 0.3, zs + 0.3, z1);
    let behind = max(mix(z0, z1, keep) - zs, 0.0);
    return vec4<f32>(scene_color(mix(uv0, uv, keep)), behind);
}
