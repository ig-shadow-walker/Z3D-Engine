// The particle fluid's surface (`water.rs` meshes it each step): refraction through the water's
// depth, Ultra Water's look (`water_shade`), the churned parts white. uv.x: aeration, uv.y: metres
// of water below (its depth for Beer-Lambert).

import bevy_pbr::render::forward_io::VertexOutput;
import z3d_engine::vfx::fx;
import z3d_engine::vfx::scene;
import z3d_engine::vfx::water_shade as ws;

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let l = ws::look_at(0u);
    let pw = mesh.world_position.xyz;
    let n0 = normalize(mesh.world_normal);
    let v = normalize(fx::camera_position() - pw);
    // the surface's chop: small, moving
    let hgt = fx::noise3(pw * 0.6 + vec3<f32>(0.0, -fx::time() * 0.3, 0.0)) * 0.6 + fx::noise3(pw * 2.1 + vec3<f32>(fx::time() * 0.2, 0.0, 0.0)) * 0.4;
    let n = ws::bump(pw, n0, hgt * 0.012);
    let thick = max(mesh.uv.y, 0.02);
    let r = scene::scene_refract(mesh.position, pw, n, v, 1.33, clamp(thick, 0.05, 1.0) * l.refraction);
    var dep = thick * 1.2 + 0.03;
    if (scene::has_scene_depth()) {
        dep = min(dep, r.a + 0.03);
    }
    dep = clamp(dep, 0.02, 4.0);
    var col = ws::water_surface(pw, n, v, r.rgb, dep, min(thick, 1.5), 0.0, l.roughness, l);
    col += fx::emit(l.emission) * (1.0 - exp(-dep * 2.0));
    let fp = ws::foam_pattern(pw.xz, vec2<f32>(0.0));
    let dens = clamp(mesh.uv.x * l.aeration * 1.4, 0.0, 1.5);
    let f = ws::foam_surface(col, pw, n, v, dens, fp.x, fp.y, scene::view_z(pw), l);
    return vec4<f32>(f.rgb, 1.0);
}
