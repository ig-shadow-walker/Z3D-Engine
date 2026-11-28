// Ice spikes (after Ultra Elements' Spikes.js): each crystal is a convex polytope (6 side planes,
// 6 tip planes, a base), so the refracted ray's exit is exact; the exit face refracts again (or
// totally internally reflects); Beer-Lambert absorption, interior veils and bubbles, frost on the
// edges and at the base, glints, and a glowing growth front.
//
// params: 0..2 world to the unit spike (rows, w translation); 3 variant, heat, fade, seed;
// 4 radius, height, front, glow; 5 absorption; 6 ior, frost, interior, glints; 7 front glow.
// The shape's texture holds each crystal's planes (row per crystal: (b, w), (a, L), (s, T)).

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::{view, view_transmission_texture, view_transmission_sampler};
import z3d_engine::vfx::fx::{fx, param, time, emit, PI, hash33, noise3v, shape_texture};

var<private> c0: vec4<f32>;
var<private> c1: vec4<f32>;
var<private> c2: vec4<f32>;

struct Exit {
    t: f32,
    n: vec3<f32>,
    edge: f32,
}

struct Plane {
    t_min: f32,
    n_exit: vec3<f32>,
    s1: f32,
    s2: f32,
}

// Half-space dot(p, n) <= off: the nearest exit along d, and the two largest signed distances (the
// fragment's own face, about 0, and the nearest other face: the distance to the nearest edge).
fn ice_plane(n: vec3<f32>, off: f32, o: vec3<f32>, d: vec3<f32>, acc: Plane) -> Plane {
    var r = acc;
    let dn = dot(d, n);
    let sd = dot(o, n) - off;
    if (dn > 1e-5) {
        let t = -sd / dn;
        if (t < r.t_min) {
            r.t_min = t;
            r.n_exit = n;
        }
    }
    if (sd > r.s1) {
        r.s2 = r.s1;
        r.s1 = sd;
    } else if (sd > r.s2) {
        r.s2 = sd;
    }
    return r;
}

fn crystal_exit(o: vec3<f32>, d: vec3<f32>) -> Exit {
    let b = c0.xyz;
    let a = c1.xyz;
    let s = c2.xyz;
    let u = cross(a, s);
    let w = c0.w;
    let l = c1.w;
    let t = c2.w;
    let apex = b + a * (l + t);
    let il = inverseSqrt(t * t + w * w);
    var acc = Plane(1e3, a, -1e3, -1e3);
    var cs = vec2<f32>(1.0, 0.0);
    for (var k = 0; k < 6; k++) {
        let n = cs.x * s + cs.y * u;
        acc = ice_plane(n, dot(b, n) + w, o, d, acc);
        let m = (n * t + a * w) * il;
        acc = ice_plane(m, dot(apex, m), o, d, acc);
        cs = vec2<f32>(cs.x * 0.5 - cs.y * 0.8660254, cs.y * 0.5 + cs.x * 0.8660254);
    }
    acc = ice_plane(-a, -dot(b, a), o, d, acc);
    return Exit(clamp(acc.t_min, 0.0, 4.0), acc.n_exit, -acc.s2);
}

fn to_uv(p: vec3<f32>) -> vec2<f32> {
    let c = view.clip_from_world * vec4<f32>(p, 1.0);
    let ndc = c.xy / c.w;
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

fn ign(px: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(px, vec2<f32>(0.06711056, 0.00583715))));
}

fn d_ggx(nh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn v_smith(nv: f32, nl: f32, a: f32) -> f32 {
    return 0.5 / mix(2.0 * nl * nv, nl + nv, a);
}

// The original's units (its sun 9.7 against our nominal 0.6) to the scene's light, as the pool's
// lit media.
fn lit(c: vec3<f32>) -> vec3<f32> {
    return c * view.exposure * 370.0;
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let spike = param(3u);
    let size_p = param(4u);
    let fade = spike.z;
    if (fade < 1.0 && fade + (ign(mesh.position.xy) - 0.5) * 0.25 < ign(mesh.position.yx + 17.0)) {
        discard;
    }
    let ci = i32(round(mesh.uv.x));
    c0 = textureLoad(shape_texture, vec2<i32>(0, ci), 0);
    c1 = textureLoad(shape_texture, vec2<i32>(1, ci), 0);
    c2 = textureLoad(shape_texture, vec2<i32>(2, ci), 0);
    let r0 = param(0u);
    let r1 = param(1u);
    let r2 = param(2u);
    let world = mesh.world_position.xyz;
    let local = vec3<f32>(dot(r0.xyz, world) + r0.w, dot(r1.xyz, world) + r1.w, dot(r2.xyz, world) + r2.w);
    let absorb = param(5u).xyz;
    let ice_look = param(6u);
    let ice_glow = param(7u).xyz;
    let sun_dir = fx.sun_dir.xyz;
    let sun_color = fx.sun_color.rgb * 16.0;
    let ambient = fx.ambient.rgb * 2.4;

    let n = normalize(mesh.world_normal);
    let v = normalize(view.world_position - world);
    let nov = max(dot(n, v), 1e-3);
    let ior = ice_look.x;
    let size = vec3<f32>(size_p.x, size_p.y, size_p.x);
    let hf = local.y;

    // Through the crystal: enter, exact convex exit, refract out (or reflect inside).
    let r = refract(-v, n, 1.0 / ior);
    let ld = vec3<f32>(dot(r0.xyz, r), dot(r1.xyz, r), dot(r2.xyz, r));
    let ex = crystal_exit(local, ld);
    let thick = ex.t;
    let nx = normalize(r0.xyz * ex.n.x + r1.xyz * ex.n.y + r2.xyz * ex.n.z);
    var r_out = refract(r, -nx, ior);
    var tir = 0.0;
    if (dot(r_out, r_out) < 1e-4) {
        tir = 1.0;
        r_out = reflect(r, nx);
    }
    let p_exit = world + r * thick;
    // (The scene's depth isn't at hand here: the bent ray is taken about a metre past the exit.)
    let ruv = clamp(to_uv(p_exit + r_out * 0.5), vec2<f32>(0.002), vec2<f32>(0.998));
    let bg = textureSampleLevel(view_transmission_texture, view_transmission_sampler, ruv, 0.0).rgb;
    let path = thick + tir * size_p.x * 0.6;
    let tr = exp(-absorb * path);

    // Light: the sun (GGX on the flat facet) and the ambient light.
    let nol = max(dot(n, sun_dir), 0.0);
    let h = normalize(sun_dir + v);
    let ga = 0.0016;
    let sun_spec = d_ggx(max(dot(n, h), 0.0), ga) * v_smith(nov, nol, ga) * nol * PI;
    let irr = ambient + sun_color * nol;
    let irr_omni = ambient + sun_color * 0.5;

    // Fake interior: three taps along the refracted ray read as bubbles, veils and cracks.
    let seed_off = spike.w * 0.13;
    var scat = 0.0;
    let lds = ld * size;
    for (var i = 1; i <= 3; i++) {
        let f = f32(i) * 0.25;
        let q = local * size + lds * thick * f;
        let nn = noise3v(q * 0.42 + seed_off);
        let veil = smoothstep(0.6, 0.95, nn.r) * 0.35;
        let bubble = smoothstep(0.84, 0.95, nn.a) * 1.6;
        let crack = smoothstep(0.03, 0.0, abs(nn.g - 0.55)) * smoothstep(0.3, 0.6, nn.r) * 1.4;
        scat += (veil + bubble + crack) * exp(-absorb.r * thick * f);
    }
    scat *= ice_look.z / 3.0;

    // Frost: rough white on the edges, at the base and in noisy patches.
    let fnn = noise3v(local * size * 1.7 + seed_off);
    let ew = c0.w * 0.07;
    let fe = noise3v(local * size * 5.0 + seed_off);
    let ewl = ew * (0.2 + 1.8 * fe.r * fe.r);
    var frost = smoothstep(ewl, ewl * 0.15, ex.edge - (fe.g - 0.5) * ew * 0.8);
    frost = max(frost, smoothstep(0.12, 0.0, hf + (fnn.g - 0.5) * 0.12));
    frost = max(frost, smoothstep(0.84, 0.97, fnn.b) * 0.3);
    let front = size_p.z;
    let glow = size_p.w;
    let above = smoothstep(front - 0.02, front + 0.02, hf) * glow;
    frost = clamp(max(frost, above) * ice_look.y, 0.0, 1.0);

    // Compose.
    let fr = 0.018 + 0.982 * pow(1.0 - nov, 5.0);
    let up = reflect(-v, n).y;
    let refl = ambient * mix(0.8, 1.4, clamp(up * 0.5 + 0.5, 0.0, 1.0));
    let inscat = vec3<f32>(0.04, 0.34, 0.62) * irr_omni * 0.5;
    var body = bg * tr + lit(inscat * (1.0 - tr) + vec3<f32>(0.8, 0.92, 1.0) * irr_omni * scat * 0.2);
    body += lit(tir * inscat * 0.4);
    var col = body * (1.0 - fr) + lit(refl * fr + sun_color * fr * sun_spec) * (1.0 - frost * 0.8);
    let frost_col = lit(vec3<f32>(0.82, 0.9, 1.0) * irr);
    col = mix(col, frost_col, frost * 0.85);

    // Glints: tiny facets that flick as the view moves, faded when smaller than a pixel.
    let gq = local * size * 26.0;
    let cell = floor(gq);
    let gh = hash33(cell + floor(v * 5.0) * 17.0);
    let tw = pow(0.5 + 0.5 * sin(time() * 7.0 + gh.y * 60.0), 6.0);
    let spot = smoothstep(0.35, 0.0, length(fract(gq) - 0.5 - (gh - 0.5) * 0.4));
    let px = length(fwidth(gq));
    let glint = step(0.93, gh.x) * spot * tw * smoothstep(1.2, 0.4, px) * (0.4 + frost);
    col += lit(glint * irr * 6.0 * ice_look.w);

    let band = exp(-abs(hf - front) * 26.0) * glow;
    col += emit(ice_glow * (band * 3.0 + above * 0.35));
    return vec4<f32>(col, 1.0);
}
