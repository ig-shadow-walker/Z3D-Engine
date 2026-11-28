// Rock spikes (after Ultra Elements' Spikes.js): Bevy's PBR with the original's rock. Strata
// warped by noise, three straight fractures through the spike, fine dark cracks, dust caked on the
// foot and settled on ledges, a derivative bump, and heat: blackbody glow deep in the fractures, a
// dull-red rim beside them, and the broken face towards what threw it up.

import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::alpha_discard,
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};

struct Rock {
    inv0: vec4<f32>,
    inv1: vec4<f32>,
    inv2: vec4<f32>,
    // variant, heat, fade, seed
    spike: vec4<f32>,
    // radius, height
    size: vec4<f32>,
    // strata contrast, vein width, heat glow, bump
    look: vec4<f32>,
    dust: vec4<f32>,
    // xyz: the spike's axis; w: glow brightness (nits per unit)
    lean: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> rock: Rock;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var rock_noise: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var rock_noise_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var rock_blackbody: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var rock_blackbody_sampler: sampler;

fn noise3v(p: vec3<f32>) -> vec4<f32> {
    return textureSampleLevel(rock_noise, rock_noise_sampler, p, 0.0);
}

fn blackbody(kelvin: f32) -> vec3<f32> {
    let u = clamp(log(kelvin / 500.0) / log(40.0), 0.0, 1.0);
    return textureSampleLevel(rock_blackbody, rock_blackbody_sampler, vec2<f32>(u, 0.5), 0.0).rgb;
}

fn hash33(q: vec3<f32>) -> vec3<f32> {
    var p3 = fract(q * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yxz + 33.33);
    return fract((p3.xxy + p3.yxx) * p3.zyx);
}

// Zero crossings of the fbm as a closed vein network, about constant in pixels.
fn vein(n: f32, w: f32) -> f32 {
    let fw = fwidth(n);
    return (1.0 - smoothstep(w, w + fw * 1.5, abs(n - 0.5))) * w / (w + 0.75 * fw);
}

// One through-going fracture. x: coverage, y: metres to it, z: taper (0 at the tips).
fn fracture(o: vec3<f32>, h: vec3<f32>, h2: vec3<f32>, jag: f32, r: f32, height: f32) -> vec3<f32> {
    let th = h2.x * 6.2831853;
    let n = normalize(vec3<f32>(cos(th), (h2.y - 0.5) * 0.7, sin(th)));
    let q = o - vec3<f32>((h.x - 0.5) * 0.9 * r, (0.2 + 0.55 * h.y) * height, (h.z - 0.5) * 0.9 * r);
    let d = dot(q, n) + jag;
    let l = (0.22 + 0.33 * h2.z) * height;
    let qp = q - n * dot(q, n);
    let taper = clamp(1.0 - dot(qp, qp) / (l * l), 0.0, 1.0);
    let w = 0.004 + 0.012 * taper * taper;
    let fw = fwidth(d);
    return vec3<f32>((1.0 - smoothstep(w * 0.3, w + fw, abs(d))) * w / (w + 0.75 * fw) * step(0.0, taper - 0.02), abs(d), taper);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wpos = in.world_position.xyz;
    let unit = vec3<f32>(dot(rock.inv0.xyz, wpos) + rock.inv0.w, dot(rock.inv1.xyz, wpos) + rock.inv1.w, dot(rock.inv2.xyz, wpos) + rock.inv2.w);
    let obj = unit * vec3<f32>(rock.size.x, rock.size.y, rock.size.x);
    let vrock = in.uv;
    let spike = rock.spike;
    let look = rock.look;

    let o = obj + spike.w * vec3<f32>(3.7, 1.3, 5.1);
    let n_a = noise3v(o * 0.33);
    let n_b = noise3v(o * 1.1 + 0.37);
    let n_c = noise3v(o * 3.4 + 0.71);
    let b = obj.y * 4.5 + (n_a.r - 0.5) * 0.7 + vrock.x * 2.0;
    let s = fract(b);
    let strata_band = smoothstep(0.62, 0.68, s) * (1.0 - smoothstep(0.84, 0.9, s)) * smoothstep(0.3, 0.55, n_a.b);
    let lam = smoothstep(0.8, 0.92, fract(obj.y * 17.0 + n_b.r * 0.8)) * 0.35;
    let basalt = vec3<f32>(0.04, 0.038, 0.036) * (0.7 + 0.6 * n_b.r) * (0.85 + 0.3 * vrock.x) * (0.8 + 0.4 * n_c.g);
    let strata = vec3<f32>(0.12, 0.1, 0.08) * (0.8 + 0.4 * n_a.g) * (0.85 + 0.3 * n_c.b);
    var albedo = mix(basalt, strata, clamp((strata_band + lam) * look.x, 0.0, 1.0));
    let wn = normalize(in.world_normal);
    let hu = obj.y / max(rock.size.y, 0.01);
    var dirt = max(1.0 - smoothstep(0.02, 0.18 + 0.2 * n_a.b, hu), smoothstep(0.45, 0.85, wn.y) * smoothstep(0.4, 0.62, n_b.g + 0.1 * n_c.r) * 0.75);
    dirt *= 1.0 - 0.85 * smoothstep(0.05, 0.35, spike.y);
    albedo *= 1.0 - 0.55 * smoothstep(0.1, 0.6, spike.y);
    albedo = mix(albedo, rock.dust.rgb * (0.7 + 0.6 * n_c.r), dirt);
    albedo *= 0.75 + 0.25 * smoothstep(0.25, 0.6, n_c.a);
    let heat = clamp(spike.y, 0.0, 1.0);

    let crack = vein(n_b.r, look.y * 0.35);
    let sd = spike.w;
    let jag = (n_b.r - 0.5) * 0.016 + (n_c.g - 0.5) * 0.006;
    let warm = 1.0 - 0.65 * smoothstep(0.1, 0.9, hu);
    var g_vein = 0.0;
    var g_halo = 0.0;
    var g_glow = 0.0;
    for (var k = 0; k < 3; k++) {
        let hk = hash33(vec3<f32>(sd, f32(k), 3.1));
        var on = 1.0;
        if (k == 2 && hk.y <= 0.5) {
            on = 0.0;
        }
        let f = fracture(obj, hk, hash33(vec3<f32>(sd, f32(k), 8.7)), jag, rock.size.x, rock.size.y) * on;
        g_vein = max(g_vein, f.x);
        g_glow = max(g_glow, f.x * f.z * warm);
        g_halo = max(g_halo, exp(-f.y / 0.02) * f.z * warm);
    }
    let lean = rock.lean.xz / max(length(rock.lean.xyz), 1e-4);
    let face = smoothstep(0.2, 0.75, dot(normalize(wn.xz + 1e-5), -lean / max(length(lean), 1e-4))) * smoothstep(0.1, 0.35, length(lean)) * smoothstep(0.15, 0.5, length(wn.xz));
    let g_face = face * (1.0 - smoothstep(0.0, 0.22, hu + (n_b.g - 0.5) * 0.15)) * smoothstep(0.45, 0.75, n_b.r + (n_c.r - 0.5) * 0.3);
    albedo *= 1.0 - 0.6 * face * smoothstep(0.1, 0.5, spike.y);
    let seam = vrock.y * smoothstep(0.45, 0.7, n_a.g);
    g_vein = max(g_vein, seam * face);
    g_glow = max(g_glow, seam * face * warm * 0.6);
    let g_bump = (n_b.r * 0.45 + n_a.r * 0.3 + n_c.r * 0.25) - g_vein * 0.6 - crack * 0.2 + strata_band * 0.15;
    albedo *= 1.0 - max(max(g_vein, seam) * 0.75, max(crack * 0.3, g_halo * 0.25));

    pbr_input.material.base_color = vec4<f32>(albedo, pbr_input.material.base_color.a);
    pbr_input.material.perceptual_roughness = mix(mix(0.88, 0.62, strata_band) - g_vein * 0.25, 0.97, dirt);

    // Surface-gradient bump from screen derivatives (Mikkelsen 2010).
    let dpdx_p = dpdx(wpos);
    let dpdy_p = dpdy(wpos);
    let dhx = dpdx(g_bump);
    let dhy = dpdy(g_bump);
    let nrm = pbr_input.N;
    let r1 = cross(dpdy_p, nrm);
    let r2 = cross(nrm, dpdx_p);
    let det = dot(dpdx_p, r1);
    let grad = sign(det) * (dhx * r1 + dhy * r2) * look.w * 0.02;
    pbr_input.N = normalize(abs(det) * nrm - grad);

    // Heat: the fractures at 800..1500 K, a dull-red rim, the broken face, the crust near full heat.
    let t = mix(800.0, 1500.0, heat);
    let h2 = heat * heat;
    let e = (blackbody(t) * g_glow * h2 * 10.0 + blackbody(t * 0.7) * (g_halo * h2 * 0.9 + g_face * h2 * 0.35 + smoothstep(0.85, 1.0, heat) * 0.05)) * look.z;
    pbr_input.material.emissive = vec4<f32>(e * rock.lean.w, 1.0);

    pbr_input.material.base_color = alpha_discard(pbr_input.material.flags, pbr_input.material.alpha_cutoff, pbr_input.material.base_color);
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
