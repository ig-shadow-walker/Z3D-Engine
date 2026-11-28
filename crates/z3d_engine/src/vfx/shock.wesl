// A shockwave (shocks.rs, after Ultra Elements' Shockwaves.js): a radial distortion of the scene
// behind it, proportional to how much shell the view ray crosses, and a glow hugging its rim.
// params[0]: centre, ground (1) or sphere (0). params[1]: radius, thickness, progress.
// params[2]: emission rgb (already times its envelope), distortion (metres, envelope applied).

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx;
import z3d_engine::vfx::scene;

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let s0 = fx::param(0u);
    let s1 = fx::param(1u);
    let s2 = fx::param(2u);
    let c = s0.xyz;
    let r = s1.x;
    let th = s1.y;
    let world = mesh.world_position.xyz;
    let cam = view.world_position;
    var prof = 0.0;
    if (s0.w > 0.5) {
        // Sharp leading edge, soft wake behind it.
        let x = (length(world.xz - c.xz) - r) / (0.5 * th);
        var k = 0.8;
        if (x > 0.0) {
            k = 6.0;
        }
        prof = exp(-x * x * k);
    } else {
        let rd = normalize(world - cam);
        let oc = c - cam;
        let tc = dot(oc, rd);
        let rho2 = max(dot(oc, oc) - tc * tc, 0.0);
        let ro = r + 0.5 * th;
        let ri = max(r - 0.5 * th, 0.0);
        let chord = sqrt(max(ro * ro - rho2, 0.0)) - sqrt(max(ri * ri - rho2, 0.0));
        prof = chord / sqrt(max(ro * ro - ri * ri, 1e-6));
    }
    if (prof < 1e-3) {
        discard;
    }
    let vz = scene::view_z(world);
    let fade = scene::soft_fade(mesh.position, vz, 0.3);
    // Sample nearer the centre: the background bulges outward under the rim.
    let centre = scene::world_to_uv(c) * view.viewport.zw + view.viewport.xy;
    var dir = mesh.position.xy - centre;
    if (dot(dir, dir) > 1e-6) {
        dir = normalize(dir);
    } else {
        dir = vec2<f32>(0.0);
    }
    let h = 0.5 * view.clip_from_view[1][1] / max(vz, 1e-3);
    let res = view.viewport.zw;
    let offset = -dir * vec2<f32>(h * res.y / res.x, h) * s2.w * fade * prof;
    // Emission hugs the rim (seen through, the shell's two walls would otherwise glow as a dome).
    let p2 = prof * prof;
    let glow = fx::emit(s2.rgb * p2 * p2 * fade);
    if (!scene::has_scene_color() || s2.w <= 0.0) {
        return vec4<f32>(glow, 0.0);
    }
    let uv = clamp(scene::screen_uv(mesh.position) + offset, vec2<f32>(0.0), vec2<f32>(1.0));
    return vec4<f32>(scene::scene_color(uv) + glow, 1.0);
}
