// The ground field's floor overlay: what spells left on the floor, drawn over the game's own floor
// (after Ultra Elements' arena floor material: its responses to the field, its crack network,
// crater fractures and fissure vents).
//
// The overlay doesn't know the floor's colour, so it works on it as `floor * K + C`:
// darkening and tints scale K, colours laid over it (frost, salt, foam) mix C in lit by the sun
// and ambient, and glows are added. Premultiplied: alpha = 1 - K (by luminance), rgb = C + glow.
//
// Params: 0 rect (min x, min z, size, 1 / size); 1 (texels across, -, -, -);
// 2..5 craters (x, z, radius, strength); 6..9 fissures (x, z, x2, z2);
// 10..13 fissures (half width, strength, seed, -).
// Textures: the field (texture), the baked stone noise (texture2: 256², repeating, mipmapped;
// r, g fbm, b voronoi F2 - F1, a fine fbm).

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx::{fx, param, time, emit, hash33, blackbody, shape_texture, shape_sampler, shape_texture2, shape_sampler2, PI};
import z3d_engine::vfx::ground_field::{field_uv_a, field_uv_b};

diagnostic(off, derivative_uniformity);

// smoothstep, defined for reversed edges too (the original uses them: GLSL computes the formula).
fn ss(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

var<private> gdx: vec2<f32>;
var<private> gdy: vec2<f32>;
var<private> K: vec3<f32>;
var<private> C: vec3<f32>;

// The stone noise at `uv`, which moves `s` times as fast as world xz (for its mip level).
fn stone(uv: vec2<f32>, s: f32) -> vec4<f32> {
    return textureSampleGrad(shape_texture2, shape_sampler2, uv, gdx * s, gdy * s);
}

fn stone_lod0(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(shape_texture2, shape_sampler2, uv, 0.0);
}

fn field_a(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(shape_texture, shape_sampler, field_uv_a(uv, param(1u).x), 0.0);
}

fn field_b(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(shape_texture, shape_sampler, field_uv_b(uv, param(1u).x), 0.0);
}

// The sun's irradiance on the floor, and the ambient light, as Bevy lights a diffuse surface.
fn lit(albedo: vec3<f32>) -> vec3<f32> {
    let sun = fx.sun_color.rgb * (10000.0 / PI) * max(fx.sun_dir.y, 0.0);
    let ambient = fx.ambient.rgb * 500.0;
    return albedo * (sun + ambient) * view.exposure;
}

// albedo *= k
fn mul3(k: vec3<f32>) {
    K *= k;
    C *= k;
}
fn mul(k: f32) {
    mul3(vec3<f32>(k));
}
// albedo = mix(albedo, colour, t)
fn mix_to(colour: vec3<f32>, t: f32) {
    K *= 1.0 - t;
    C = C * (1.0 - t) + lit(colour) * t;
}

// coverage of a crack d metres away, half-width w, pixel footprint px
fn crack_cov(d: f32, w: f32, px: f32) -> f32 {
    return (1.0 - ss(w * 0.3, w + px, d)) * w / (w + 0.75 * px);
}

fn crater(i: u32) -> vec4<f32> {
    return param(2u + i);
}
fn fiss_a(i: u32) -> vec4<f32> {
    return param(6u + i);
}
fn fiss_b(i: u32) -> vec4<f32> {
    return param(10u + i);
}

struct Fiss {
    dist: f32,
    u: f32,
    v: f32,
    len: f32,
}

// metres from p to fissure i's line, and where along it (u) and across it (v)
fn fiss_dist(i: u32, p: vec2<f32>) -> Fiss {
    let a = fiss_a(i);
    let ab = a.zw - a.xy;
    let len = max(length(ab), 1e-3);
    let t = ab / len;
    let q = p - a.xy;
    let u = dot(q, t);
    let v = dot(q, vec2<f32>(-t.y, t.x));
    return Fiss(length(q - t * clamp(u, 0.0, len)), u, v, len);
}

fn fissures_on() -> bool {
    return fiss_b(0u).y + fiss_b(1u).y + fiss_b(2u).y + fiss_b(3u).y > 0.0;
}

// how near a crater or a fissure vent this is
fn crater_near(p: vec2<f32>) -> f32 {
    var c = 0.0;
    if (crater(0u).w + crater(1u).w + crater(2u).w + crater(3u).w <= 0.0 && !fissures_on()) {
        return 0.0;
    }
    for (var i = 0u; i < 4u; i++) {
        let s = crater(i);
        c = max(c, ss(2.6, 1.9, length(p - s.xy) / max(s.z, 0.1)) * min(s.w, 1.0));
        c = max(c, ss(2.6, 1.8, fiss_dist(i, p).dist) * min(fiss_b(i).y, 1.0));
    }
    return c;
}

struct Vor {
    d: vec3<f32>,
    id: vec2<f32>,
}

// F1, F2, F3 to jittered feature points (3x3 cells), and the nearest cell
fn vor3(x: vec2<f32>, seed: f32) -> Vor {
    let c = floor(x);
    let fr = x - c;
    var d = vec3<f32>(8.0);
    var id = c;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let g = vec2<f32>(f32(i), f32(j));
            let e = length(g + hash33(vec3<f32>(c + g, seed)).xy * 0.8 + 0.1 - fr);
            if (e < d.x) {
                d = vec3<f32>(e, d.xy);
                id = c + g;
            } else if (e < d.y) {
                d = vec3<f32>(d.x, e, d.y);
            } else {
                d.z = min(d.z, e);
            }
        }
    }
    return Vor(d, id);
}

// Desiccation / lava-crust network: ~2.6 m primary plates, each broken into its own secondary
// cells. x: primary coverage, y: secondary coverage, z: metres to a primary.
fn crack_net(p: vec2<f32>, px: f32, wp: f32, ws: f32) -> vec3<f32> {
    let a = vor3(p * (1.0 / 2.6), 11.0);
    let hc = hash33(vec3<f32>(a.id, 5.0));
    let cell_s = mix(0.35, 1.1, hc.x);
    let b = vor3(p / cell_s, 12.0 + floor(hc.y * 8.0));
    let ep = (a.d.y - a.d.x) * 1.3;
    let es = (b.d.y - b.d.x) * 0.5 * cell_s;
    let tp = mix(0.2, 1.0, ss(0.0, 0.25, (a.d.z - a.d.y) * 2.6));
    let ts = mix(0.15, 1.0, ss(0.0, 0.3, b.d.z - b.d.y));
    return vec3<f32>(crack_cov(ep, wp * tp, px), crack_cov(es, ws * ts, px) * step(0.2, hc.z), ep);
}

fn max4(v: vec4<f32>) -> f32 {
    return max(max(v.x, v.y), max(v.z, v.w));
}

// GGX distribution and Smith visibility (as the original's spell lights).
fn d_ggx(nh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}
fn v_smith(nv: f32, nl: f32, a: f32) -> f32 {
    return 0.5 / mix(2.0 * nl * nv, nl + nv, a);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let rect = param(0u);
    let wpos = in.world_position.xyz;
    let p = wpos.xz;
    gdx = dpdx(p);
    gdy = dpdy(p);
    let fwp = fwidth(wpos);
    let px = max(max(fwp.x, fwp.y), fwp.z);
    let uv = (p - rect.xy) * rect.w;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        discard;
    }
    let st_a = field_a(uv);
    let st_b = field_b(uv);
    let fiss = fissures_on();
    let vent = crater_near(p);
    if (max4(st_a) < 0.004 && max4(st_b) < 0.004 && vent <= 0.0) {
        discard;
    }
    K = vec3<f32>(1.0);
    C = vec3<f32>(0.0);
    var e = vec3<f32>(0.0);
    var crevice = 0.0;
    var gloss = 0.0;
    var glint = 0.0;
    let t = time();

    // --- cracks: along the stone's voronoi network where the field cracked; craters' radiating
    // fractures and concentric arcs; fissure vents with en-echelon side cracks
    let na = stone(p * 0.09, 0.09);
    let ck = min(st_b.x, 1.0);
    var cr = ss((0.02 + 0.1 * ck) * (0.5 + na.g), 0.0, na.b) * step(0.01, ck);
    var cr_hot = cr;
    if (ck > 0.01) {
        cr *= 1.0 - vent;
        let nj = stone(p * 0.9 + vec2<f32>(0.37, 0.71), 0.9);
        let jag = (nj.r - 0.5) * 0.16 + (nj.g - 0.5) * 0.07;
        var rc = 0.0;
        var rh = 0.0;
        var wr = 0.0;
        for (var i = 0u; i < 4u; i++) {
            let s = crater(i);
            let q = p - s.xy;
            let r = length(q);
            let big_r = max(s.z, 0.1);
            let wi = ss(1.9 * big_r, 1.35 * big_r, r) * min(s.w, 1.0);
            if (wi <= 0.0) {
                continue;
            }
            let h0 = fract(s.x * 0.173 + s.y * 0.311) * 13.0;
            let th = atan2(q.y, q.x) / 6.2831853 + 0.5;
            var line = 0.0;
            let hot = ss(1.25 * big_r, 0.4 * big_r, r + jag * 2.0);
            for (var o = 0; o < 2; o++) {
                let fo = f32(o);
                let k = 7.0 * f32(1 + o);
                let an = th * k + h0 + fo * 0.37 + jag * k / (6.2831853 * max(r, 0.15));
                let ci = floor(an + 0.5);
                let hs = fract(sin(ci * 12.9898 + fo * 78.233 + h0) * 43758.5453);
                let len = big_r * (0.95 + 0.75 * hs);
                var start = (0.5 + 0.35 * hs) * big_r;
                var keep = 0.6 * step(0.3, hs);
                if (fo < 0.5) {
                    start = 0.12 * big_r;
                    keep = 1.0;
                }
                let w = (0.006 + 0.03 * clamp(1.0 - r / len, 0.0, 1.0)) * ss(len, 0.7 * len, r) * ss(start, start + 0.25, r) * keep;
                line = max(line, crack_cov(abs(an - ci) * 6.2831853 * r / k, w, px));
            }
            for (var j = 0; j < 2; j++) {
                let fj = f32(j);
                let cell = floor(th * 7.0 + h0);
                let on = step(0.45, fract(sin(cell * 7.77 + fj * 3.3 + h0) * 43758.5453));
                let wob = sin(th * 18.85 + h0 + fj * 2.1) * 0.05 + sin(th * 43.98 + h0 * 1.7) * 0.025;
                line = max(line, crack_cov(abs(r - big_r * (0.5 + 0.4 * fj) * (1.0 + wob) - jag * 0.5), 0.011 * on, px));
            }
            rc = max(rc, line);
            rh = max(rh, line * hot);
            wr = max(wr, wi);
        }
        cr_hot = mix(cr, rh, wr);
        cr = mix(cr, rc, wr);
    }
    if (fiss) {
        var fz = 0.0;
        var fh = 0.0;
        var fw = 0.0;
        var fe = 0.0;
        var vm = 9.0;
        for (var i = 0u; i < 4u; i++) {
            let b = fiss_b(i);
            if (b.y <= 0.0) {
                continue;
            }
            let f = fiss_dist(i, p);
            let wi = ss(2.4, 1.6, f.dist) * min(b.y, 1.0);
            if (wi <= 0.0) {
                continue;
            }
            let nw = stone_lod0(vec2<f32>(f.u * 0.11, b.z * 0.371 + 0.13));
            let nw2 = stone_lod0(vec2<f32>(f.u * 0.6, b.z * 0.533 + 0.71));
            let v0 = (nw.r - 0.5) * 0.45 + (nw2.g - 0.5) * 0.14;
            let ends = clamp(min(f.u, f.len - f.u) / 0.7, 0.0, 1.0);
            var line = crack_cov(abs(f.v - v0), (0.006 + 0.03 * ends) * (0.3 + 1.4 * nw2.r) * step(0.0, ends), px);
            let hot = line * (0.45 + 0.55 * ss(0.3, 0.7, nw.g));
            let k = floor(f.u / 1.3);
            let h = hash33(vec3<f32>(k, b.z, 7.0));
            var side = 1.0;
            if (h.x < 0.5) {
                side = -1.0;
            }
            let off = side * (0.45 + 0.45 * h.y) * clamp(b.x / 0.75, 0.5, 2.0);
            let len = 0.5 + 0.7 * h.z;
            let du = f.u - k * 1.3 - (1.3 - len) * fract(h.x * 7.3);
            let su = du / len;
            let ve = off + (du - 0.5 * len) * 0.22 * side + v0;
            let we = 0.009 * sin(3.14159 * clamp(su, 0.0, 1.0)) * step(0.0, su) * step(su, 1.0) * step(0.3, fract(h.y * 5.1)) * step(0.5, ends + 0.5);
            let ech = crack_cov(abs(f.v - ve), we, px);
            line = max(line, ech);
            fe = max(fe, ech * wi * ss(1.0, 1.9, b.y) * (0.5 + 0.5 * h.z));
            fz = max(fz, line * wi);
            fh = max(fh, hot * wi);
            fw = max(fw, wi);
            vm = min(vm, abs(f.v - v0) + (1.0 - ends) * 0.5 + (1.0 - wi) * 2.0);
        }
        if (fw > 0.0) {
            let nsp = stone(p * 2.3 + vec2<f32>(0.53, 0.29), 2.3);
            let lip = exp(-vm / 0.45) * fw;
            mul(1.0 - 0.7 * lip);
            let spatter = ss(0.7, 0.85, nsp.r) * ss(0.6, 0.8, nsp.g) * exp(-vm / 0.14) * fw;
            cr_hot = max(mix(cr_hot, fh, fw), spatter * 0.4);
            cr = max(mix(cr, fz, fw), spatter * 0.3);
            e += blackbody(1250.0) * fe * 2.0;
        }
    }
    mul(1.0 - 0.92 * cr);
    crevice = max(crevice, cr);
    let heat_open = cr_hot;

    // --- responses (a = heat, char, wet, frost; b = crack, acid, corruption, glow)
    let ns = stone(p * 0.11 + 0.31, 0.11);
    // char: soot, uneven
    let ch = clamp(st_a.y * (0.75 + 0.5 * ns.r), 0.0, 1.0);
    mul(1.0 - 0.85 * ch);
    // wet: darker, glossy film; it pools where the noise is low
    let wt = clamp(st_a.z, 0.0, 1.0);
    let puddle = ss(0.35, 0.7, wt * (0.6 + 0.8 * ns.g));
    mul(1.0 - 0.4 * wt);
    gloss = max(wt * 0.75, puddle);
    crevice *= 1.0 - puddle;
    // frost: hoarfrost carpet with a feathery front, glints at the sun; over water an ice sheet
    var fr = clamp(st_a.w, 0.0, 1.0);
    if (fr > 0.004) {
        let nf = stone(p * 2.3 + vec2<f32>(0.17, 0.61), 2.3);
        let ng = stone(p * 0.6 + vec2<f32>(0.43, 0.09), 0.6);
        let wq = (vec2<f32>(ng.g, nf.g) - 0.5) * 2.4 / param(1u).x;
        fr = clamp(field_a(uv + wq).w, 0.0, 1.0);
        let g = fr - 0.45 + (ns.r - 0.5) * 0.34 + (ng.r - 0.5) * 0.36 + (nf.r - 0.5) * 0.2;
        let lace = max(1.0 - ss(0.0, 0.16, nf.b), 0.8 - 0.8 * ss(0.0, 0.09, ng.b));
        let needle = pow(1.0 - abs(nf.g * 2.0 - 1.0), 6.0) * (1.0 - ss(0.004, 0.012, px));
        let gf = max(lace, needle) * (0.7 + 0.6 * nf.a) - 1.0 + 1.25 * ss(-0.34, 0.04, g);
        let aw = fwidth(g) * 0.7 + 0.004;
        let af = fwidth(gf) * 0.7 + 0.01;
        let cover = max(ss(-aw, aw, g), ss(-af, af, gf) * ss(-0.36, -0.24, g));
        let sheet = min(cover, max(puddle, wt));
        let rime = cover * (1.0 - sheet);
        let thick = ss(0.0, 0.45, g) * (0.3 + 0.7 * ss(0.3, 0.75, ns.g * 0.4 + ng.a * 0.6 + 0.2 * (fr - 0.6)));
        let rime_col = mix(vec3<f32>(0.30, 0.34, 0.40), vec3<f32>(0.68, 0.74, 0.82), thick) * (0.8 + 0.4 * nf.a);
        mix_to(rime_col, rime * mix(0.5, 0.9, thick));
        mul3(mix(vec3<f32>(1.0), vec3<f32>(0.7, 0.9, 1.1), sheet));
        gloss = max(gloss * (1.0 - rime), sheet);
        crevice *= 1.0 - cover * 0.8;
        let gq = p * 140.0;
        let gh = hash33(vec3<f32>(floor(gq), 23.0));
        let fine = (1.0 - ss(0.3, 0.75, px * 140.0)) * rime * step(0.55, gh.z);
        if (fine > 0.0) {
            let nfa = normalize(vec3<f32>((gh.x - 0.5) * 2.4, 1.0, (gh.y - 0.5) * 2.4));
            let hs = normalize(fx.sun_dir.xyz + normalize(view.world_position - wpos));
            let sd = fract(gq) - 0.5 - (gh.yx - 0.5) * 0.35;
            let aa = fwidth(gq.x) + fwidth(gq.y);
            let spot = 1.0 - ss(0.16 - aa, 0.16 + aa, length(sd));
            glint = spot * pow(max(dot(nfa, hs), 0.0), 900.0) * fine * 60.0;
        }
    }
    // heat: hot stone glows only where it is open (thermal cracks, the field's cracks, pores),
    // through a dark char crust; radiance ~T^4 above the Draper point
    let ht = clamp(st_a.x, 0.0, 1.0);
    if (ht > 0.01) {
        let nh = stone(p * 0.55 + vec2<f32>(0.71, 0.23), 0.55);
        let crust = ss(0.04, 0.45, ht);
        mul(1.0 - 0.8 * crust);
        let hl = clamp(ht * (0.6 + 0.55 * nh.r) * (0.85 + 0.3 * ns.g), 0.0, 1.0);
        let bw = (0.005 + 0.014 * hl) * (0.4 + 1.2 * nh.r);
        let fb = fwidth(ns.b);
        let big = (1.0 - ss(bw * 0.3, bw + fb, ns.b)) * bw / (bw + 0.75 * fb) * ss(0.25, 0.55, hl) * ss(0.42, 0.62, nh.g + 0.12 * hl);
        let fw = 0.006 + 0.012 * hl;
        let ff = fwidth(nh.b);
        let fine = (1.0 - ss(fw * 0.3, fw + ff, nh.b)) * fw / (fw + 0.75 * ff) * ss(0.72, 0.95, hl) * ss(0.45, 0.6, nh.g);
        let tc = max(big, fine * 0.7) * (1.0 - vent);
        let op = max(tc, heat_open);
        mul(1.0 - 0.7 * tc);
        let pore = ss(0.8, 0.86, nh.a) * ss(0.55, 0.9, hl);
        let tcore = 620.0 + 1250.0 * hl;
        let tsurf = tcore - 200.0;
        let rc = pow(tcore / 1500.0, 4.0) * ss(760.0, 1050.0, tcore);
        let rs = pow(tsurf / 1500.0, 4.0) * ss(760.0, 1100.0, tsurf);
        e += blackbody(tcore) * (rc * 3.2 * op) + blackbody(tsurf) * (rs * (0.35 * pore + 0.08 * ss(0.75, 1.0, hl) + 0.12 * tc * tc));
    }
    // acid eating stone: dark glossy film where still wet, rust-brown stain, chalky salt bloom at
    // the edge, fresh acid fizzing in small bubbles
    let ac = clamp(st_b.y, 0.0, 1.0);
    if (ac > 0.01) {
        let nf = stone(p * 0.9, 0.9);
        let mott = ns.a * 0.6 + ns.r * 0.4 - 0.5;
        let stain = ss(0.02, 0.45, ac + mott * 0.35);
        let wet_a = ss(0.35, 0.9, ac + mott * 0.5);
        let grain = (nf.a - 0.5) * (1.0 - ss(0.004, 0.015, px));
        let bloom = stain * (1.0 - ss(0.08, 0.35, ac + mott * 0.4)) * (0.6 + 0.8 * (nf.a - 0.5));
        let ph = fract(t * 0.7 + nf.r * 3.0);
        let foam = ss(0.1 + 0.2 * ph, 0.04 + 0.16 * ph, nf.b) * (1.0 - ss(0.8, 1.0, ph)) * step(nf.g, ac * 1.1 - 0.3);
        mul3(mix(vec3<f32>(1.0), vec3<f32>(0.78, 0.64, 0.42), stain * 0.8));
        mix_to(vec3<f32>(0.58, 0.57, 0.5), bloom * 0.45);
        mul((1.0 + grain * 0.3 * stain) * (1.0 - 0.45 * wet_a));
        mul3(mix(vec3<f32>(1.0), vec3<f32>(0.85, 1.0, 0.6), wet_a * 0.6));
        mix_to(vec3<f32>(0.4, 0.46, 0.3), foam * ac);
        gloss = max(gloss, max(wet_a * 0.85, foam * ac));
        e += vec3<f32>(0.25, 1.0, 0.08) * ac * (0.004 + 0.1 * foam);
    }
    // corruption: dead, dark fissures through a blackened stain, glowing near the source
    let co = clamp(st_b.z, 0.0, 1.0);
    if (co > 0.01) {
        let nc = stone(p * 0.23 + vec2<f32>(0.29, 0.83), 0.23);
        let nj = stone(p * 1.7 + vec2<f32>(0.61, 0.17), 1.7);
        let wv = 0.5 + nj.b;
        let cn = crack_net(p + (nc.rg - 0.5) * 0.6 + (nj.rg - 0.5) * 0.035, px, (0.006 + 0.016 * co) * wv, (0.003 + 0.005 * co) * wv);
        let crack = max(cn.x, cn.y * ss(0.1, 0.4, co));
        let live_p = ss(0.9, 2.0, st_b.z);
        let live_s = ss(1.5, 2.6, st_b.z);
        let halo = exp(-cn.z / 0.03) * live_p;
        let pulse = 0.75 + 0.25 * sin(t * 2.3 - length(p) * 1.5 + nc.b * 6.0);
        mix_to(vec3<f32>(0.02, 0.0, 0.03), co * 0.5);
        mul(1.0 - 0.9 * crack);
        e += (vec3<f32>(0.3, 0.04, 0.8) * (halo * 0.45) + vec3<f32>(0.7, 0.22, 1.0) * ((cn.x * cn.x * live_p + cn.y * cn.y * live_s * 0.6) * 3.0)) * (co * pulse);
        crevice = max(crevice, crack * co);
    }
    // holy glow: gold-white light pouring out of the cracks, a soft sheen on the surface
    let gl = clamp(st_b.w, 0.0, 1.0);
    e += vec3<f32>(1.0, 0.8, 0.48) * gl * (0.35 + 3.0 * crevice) * 2.5;

    // gloss (puddles, ice, acid film): the sky and the sun mirrored, over whatever the floor does
    var spec = vec3<f32>(0.0);
    let v = normalize(view.world_position - wpos);
    let nv = max(v.y, 1e-4);
    let sun_irr = fx.sun_color.rgb * 10000.0;
    if (gloss > 0.001) {
        let f_env = 0.04 + 0.96 * pow(1.0 - nv, 5.0);
        let rough = mix(0.5, 0.04, gloss);
        let a = max(rough * rough, 0.002);
        let nl = max(fx.sun_dir.y, 0.0);
        let h = normalize(fx.sun_dir.xyz + v);
        let f_sun = 0.04 + 0.96 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
        spec = (fx.ambient.rgb * 500.0 * f_env + sun_irr * nl * f_sun * d_ggx(max(h.y, 0.0), a) * v_smith(nv, max(nl, 1e-4), a)) * gloss;
    }
    spec += sun_irr / PI * glint;
    let alpha = clamp(1.0 - dot(K, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    return vec4<f32>(C + spec * view.exposure + emit(e), alpha) * fx.globals.z;
}
