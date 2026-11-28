// An impact's volume decal (impacts.rs): the surface under each pixel (from the depth prepass) is
// painted where it lies inside the sphere, after the responses of Ultra Elements' arena material
// (char, frost, wet, heat glow, acid, holy glow, corruption, electric). Drawn premultiplied over
// the scene: darkening is coverage over black, coats are lit colour, glows are added light.
// params[0]: centre, radius. params[1]: type (0 scorch, 1 frost, 2 wet, 3 magma, 4 acid, 5 holy,
// 6 corruption, 7 electric), age, strength (amount x fade, applied), seed. params[2]: colour.

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx;
import z3d_engine::vfx::scene;

// Lit albedo, as Bevy lights a diffuse surface (impacts paint over the game's own surfaces, so
// they're lit as those are: the same as the ground field's overlay).
fn lit(albedo: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let sun = fx::fx.sun_color.rgb * (10000.0 / fx::PI) * max(dot(n, fx::fx.sun_dir.xyz), 0.0);
    return albedo * (sun + fx::fx.ambient.rgb * 500.0) * view.exposure;
}

// Coverage of crack lines along a noise's cell borders (0 on the borders of inverted Worley).
fn cracks(w: f32, width: f32) -> f32 {
    return 1.0 - smoothstep(width * 0.3, width, w);
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    if (!scene::has_scene_depth()) {
        discard;
    }
    let depth = scene::scene_depth(mesh.position);
    if (depth <= 0.0) {
        discard;
    }
    let s0 = fx::param(0u);
    let s1 = fx::param(1u);
    let glow_color = fx::param(2u).rgb;
    let p = scene::scene_world(mesh.position);
    let w = s1.z * smoothstep(1.0, 0.55, length(p - s0.xyz) / s0.w);
    if (w <= 0.003) {
        discard;
    }
    let kind = i32(s1.x + 0.5);
    let t = fx::time();
    var n = normalize(cross(dpdx(p), dpdy(p)));
    if (dot(n, view.world_position - p) < 0.0) {
        n = -n;
    }
    let seed = s1.w;
    let q = p * 0.11 + vec3<f32>(seed * 0.173, 0.31, seed * 0.07);
    let nS = fx::noise3v(q);

    var cover = 0.0;
    var coat = vec3<f32>(0.0);
    var glow = vec3<f32>(0.0);

    if (kind == 0 || kind == 3) {
        // Scorch: soot, uneven; heat while fresh. Magma: a dark crust, heat in its cracks.
        var ch = 0.0;
        var ht = 0.0;
        if (kind == 0) {
            ch = clamp(w * (0.75 + 0.5 * nS.r), 0.0, 1.0);
            ht = clamp(0.3 * w * w, 0.0, 1.0);
        } else {
            ch = clamp(0.6 * w, 0.0, 1.0);
            ht = clamp(w, 0.0, 1.0);
        }
        let crust = smoothstep(0.04, 0.45, ht);
        cover = max(0.85 * ch, 0.8 * crust);
        if (ht > 0.01) {
            let nH = fx::noise3v(p * 0.55 + vec3<f32>(0.71, 0.23, seed));
            let hl = clamp(ht * (0.6 + 0.55 * nH.r) * (0.85 + 0.3 * nS.g), 0.0, 1.0);
            let big = cracks(fx::worley3(p * 0.35 + 0.13), 0.04 + 0.08 * hl) * smoothstep(0.25, 0.55, hl);
            let fine = cracks(nH.b, 0.05 + 0.06 * hl) * smoothstep(0.72, 0.95, hl);
            let tc = max(big, fine * 0.7);
            let tcore = 620.0 + 1250.0 * hl;
            let tsurf = tcore - 200.0;
            let rc = pow(tcore / 1500.0, 4.0) * smoothstep(760.0, 1050.0, tcore);
            let rs = pow(tsurf / 1500.0, 4.0) * smoothstep(760.0, 1100.0, tsurf);
            let pore = smoothstep(0.8, 0.86, nH.a) * smoothstep(0.55, 0.9, hl);
            glow += fx::blackbody(tcore) * (rc * 3.2 * tc) + fx::blackbody(tsurf) * (rs * (0.35 * pore + 0.08 * smoothstep(0.75, 1.0, hl) + 0.12 * tc * tc));
            cover = max(cover, 0.7 * tc);
        }
    } else if (kind == 1) {
        // Frost: hoarfrost carpet with a feathery, broken front; thicker drifts in patches.
        let nF = fx::noise3v(p * 2.3 + vec3<f32>(0.17, 0.61, seed));
        let nG = fx::noise3v(p * 0.6 + vec3<f32>(0.43, 0.09, seed));
        let fr = clamp(w, 0.0, 1.0);
        let g = fr - 0.45 + (nS.r - 0.5) * 0.34 + (nG.r - 0.5) * 0.36 + (nF.r - 0.5) * 0.2;
        let lace = max(1.0 - smoothstep(0.0, 0.16, nF.b), 0.8 - 0.8 * smoothstep(0.0, 0.09, nG.b));
        let needle = pow(1.0 - abs(nF.g * 2.0 - 1.0), 6.0);
        let gf = max(lace, needle) * (0.7 + 0.6 * nF.a) - 1.0 + 1.25 * smoothstep(-0.34, 0.04, g);
        let aw = fwidth(g) * 0.7 + 0.004;
        let af = fwidth(gf) * 0.7 + 0.01;
        let rime = max(smoothstep(-aw, aw, g), smoothstep(-af, af, gf) * smoothstep(-0.36, -0.24, g));
        let thick = smoothstep(0.0, 0.45, g) * (0.3 + 0.7 * smoothstep(0.3, 0.75, nS.g * 0.4 + nG.a * 0.6 + 0.2 * (fr - 0.6)));
        let rime_col = mix(vec3<f32>(0.30, 0.34, 0.40), vec3<f32>(0.68, 0.74, 0.82), thick) * (0.8 + 0.4 * nF.a);
        cover = rime * mix(0.5, 0.9, thick);
        coat = lit(rime_col, n) * cover;
        // Glints: one plate per small cell catching the sun.
        let gq = p * 140.0;
        let gh = fx::hash33(floor(gq) + 23.0);
        if (gh.z > 0.55) {
            let nf = normalize(vec3<f32>((gh.x - 0.5) * 2.4, 1.0, (gh.y - 0.5) * 2.4));
            let hs = normalize(fx::fx.sun_dir.xyz + normalize(view.world_position - p));
            let spot = 1.0 - smoothstep(0.12, 0.2, length(fract(gq) - 0.5));
            let px = length(fwidth(gq));
            let fine = (1.0 - smoothstep(0.3, 0.75, px)) * rime;
            coat += fx::sun_light() * spot * pow(max(dot(nf, hs), 0.0), 900.0) * fine * 60.0 * fx::LIT_NITS * view.exposure;
        }
    } else if (kind == 2) {
        // Wet: darker, with a glossy film.
        let wt = clamp(w, 0.0, 1.0);
        cover = 0.4 * wt;
        let v = normalize(view.world_position - p);
        let f = scene::fresnel(dot(n, v), 0.02) * wt * 0.75;
        coat = scene::env_reflect(reflect(-v, n), 0.1) * f * view.exposure * 1000.0;
    } else if (kind == 4) {
        // Acid: a yellow-brown stain in blotches, dark and glossy where still wet under a thin
        // yellow-green film, a chalky bloom at the edge, fizzing foam where fresh.
        let ac = clamp(w, 0.0, 1.0);
        let nF = fx::noise3v(p * 0.9 + vec3<f32>(0.0, 0.0, seed));
        let mott = nS.a * 0.6 + nS.r * 0.4 - 0.5;
        let stain = smoothstep(0.02, 0.45, ac + mott * 0.35);
        let wet_a = smoothstep(0.35, 0.9, ac + mott * 0.5);
        let bloom = stain * (1.0 - smoothstep(0.08, 0.35, ac + mott * 0.4)) * (0.6 + 0.8 * (nF.a - 0.5));
        let ph = fract(t * 0.7 + nF.r * 3.0);
        let foam = smoothstep(0.1 + 0.2 * ph, 0.04 + 0.16 * ph, 1.0 - nF.b) * (1.0 - smoothstep(0.8, 1.0, ph)) * step(nF.g, ac * 1.1 - 0.3);
        let a_stain = stain * 0.55;
        let a_wet = 0.45 * wet_a;
        cover = clamp(a_stain + a_wet + bloom * 0.45 + foam * ac * 0.8, 0.0, 1.0);
        let col = vec3<f32>(0.42, 0.33, 0.18) * a_stain + vec3<f32>(0.58, 0.57, 0.5) * bloom * 0.45 + vec3<f32>(0.4, 0.46, 0.3) * foam * ac * 0.8 + vec3<f32>(0.10, 0.13, 0.05) * a_wet;
        coat = lit(col, n);
        glow += vec3<f32>(0.25, 1.0, 0.08) * ac * (0.004 + 0.1 * foam);
    } else if (kind == 5) {
        // Holy: gold-white light pouring off the surface, brighter in its joints.
        let gc = mix(vec3<f32>(1.0, 0.8, 0.48), glow_color, step(1e-3, dot(glow_color, glow_color)) * 0.5);
        let crevice = cracks(fx::worley3(p * 0.3 + 0.41), 0.05);
        glow += gc * clamp(w, 0.0, 1.0) * (0.35 + 3.0 * crevice) * 2.5;
    } else if (kind == 6) {
        // Corruption: a blackened stain, dead cracks, glowing violet near the source.
        let co = clamp(w, 0.0, 1.0);
        let nC = fx::noise3v(p * 0.23 + vec3<f32>(0.29, 0.83, seed));
        let warp = (nC.rgb - 0.5) * 0.6;
        let primary = cracks(fx::worley3(p * 0.22 + warp * 0.3), 0.03 + 0.07 * co);
        let secondary = cracks(fx::noise3v(p * 0.6 + warp).b, 0.03 + 0.04 * co) * smoothstep(0.1, 0.4, co);
        let crack = max(primary, secondary);
        let live_p = smoothstep(0.45, 1.0, w);
        let live_s = smoothstep(0.75, 1.3, w);
        let pulse = 0.75 + 0.25 * sin(t * 2.3 - length(p.xz) * 1.5 + nC.b * 6.0);
        cover = clamp(co * 0.5 + 0.9 * crack * (1.0 - co * 0.5), 0.0, 1.0);
        coat = lit(vec3<f32>(0.02, 0.0, 0.03), n) * co * 0.5;
        glow += (vec3<f32>(0.3, 0.04, 0.8) * (primary * 0.3 * live_p) + vec3<f32>(0.7, 0.22, 1.0) * ((primary * primary * live_p + secondary * secondary * live_s * 0.6) * 3.0)) * (co * pulse);
    } else {
        // Electric: thin wandering lines, reseeded at 20 Hz.
        let tj = floor(t * 20.0);
        let nF = fx::noise3v(p * 0.21 + vec3<f32>(tj * 0.137, tj * 0.291, seed));
        let line = smoothstep(0.03, 0.0, abs(nF.r - 0.5)) + 0.6 * smoothstep(0.02, 0.0, abs(nF.g - 0.5));
        let ec = mix(vec3<f32>(0.45, 0.65, 1.0), glow_color, step(1e-3, dot(glow_color, glow_color)) * 0.6);
        glow += ec * line * min(w, 1.0) * 10.0;
    }
    return vec4<f32>(coat + fx::emit(glow), cover);
}
