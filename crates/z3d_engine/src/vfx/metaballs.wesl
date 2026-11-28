// A metaball blob (metaballs.rs, after Ultra Elements' Metaballs.js): the smooth union of up to
// 10 spheres, sphere-traced inside a bounding sphere, shaded as liquid over the refracted scene.
// params[0..10]: spheres (centre, radius). [10]: k, wobble, bubbles, corrosion. [11]: ior,
// roughness, refraction, rim. [12]: absorption rgb, turbidity. [13]: scatter rgb, count.
// [14]: emission rgb, bound radius. [15]: bound centre.

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx;
import z3d_engine::vfx::scene;

const BUBBLE_CELL: f32 = 0.12;
const BUBBLE_H: f32 = 0.01386;
const HIT_PX: f32 = 0.5;
const STEPS: i32 = 32;

fn sph(i: i32) -> vec4<f32> {
    return fx::fx.params[i];
}

fn count() -> i32 {
    return i32(fx::param(13u).w);
}

fn blend(d: f32, p: vec3<f32>, s: vec4<f32>, k: f32) -> f32 {
    let a = length(p - s.xyz) - s.w;
    let h = max(k - abs(a - d), 0.0) / k;
    return min(a, d) - h * h * k * 0.25;
}

fn base(p: vec3<f32>) -> f32 {
    var d = 1e4;
    let k = max(fx::param(10u).x, 1e-4);
    for (var j = 0; j < count(); j++) {
        d = blend(d, p, sph(j), k);
    }
    return d;
}

fn base_grad(p: vec3<f32>) -> vec3<f32> {
    var d = 1e4;
    var g = vec3<f32>(0.0, 1.0, 0.0);
    let k = max(fx::param(10u).x, 1e-4);
    for (var j = 0; j < count(); j++) {
        let s = sph(j);
        let dp = p - s.xyz;
        let l = length(dp);
        let a = l - s.w;
        let h = max(k - abs(a - d), 0.0) / k;
        let ga = dp / max(l, 1e-6);
        if (a < d) {
            g = mix(ga, g, 0.5 * h);
        } else {
            g = mix(g, ga, 0.5 * h);
        }
        d = min(a, d) - h * h * k * 0.25;
    }
    return g;
}

const W1: vec3<f32> = vec3<f32>(5.1, 3.3, -2.7);
const W2: vec3<f32> = vec3<f32>(-2.2, 6.3, 3.9);
const W3: vec3<f32> = vec3<f32>(3.7, -1.9, 5.8);

fn wobble(q: vec3<f32>) -> f32 {
    let t = fx::time();
    return (sin(dot(q, W1) + t * 3.1) + sin(dot(q, W2) - t * 2.3) + sin(dot(q, W3) + t * 4.2)) * (1.0 / 3.0);
}

fn wobble_grad(q: vec3<f32>) -> vec3<f32> {
    let t = fx::time();
    return (W1 * cos(dot(q, W1) + t * 3.1) + W2 * cos(dot(q, W2) - t * 2.3) + W3 * cos(dot(q, W3) + t * 4.2)) * (1.0 / 3.0);
}

struct Blister {
    h: f32,
    g: vec3<f32>,
    glow: f32,
}

fn blister(q: vec3<f32>) -> Blister {
    let c = floor(q / BUBBLE_CELL);
    let h = fx::hash33(c);
    let life = fract(h.x * 7.0 + fx::time() * (0.25 + 0.5 * h.y));
    let o = q - (c + 0.5 + (h - 0.5) * 0.3) * BUBBLE_CELL;
    let rad = max(BUBBLE_CELL * 0.33 * sqrt(life), 1e-4);
    let s = max(1.0 - dot(o, o) / (rad * rad), 0.0);
    var b: Blister;
    b.g = -1.4 * s * o / rad;
    b.glow = s * s * smoothstep(0.7, 1.0, life);
    b.h = 0.35 * rad * s * s;
    return b;
}

fn detail(p: vec3<f32>, anchor: vec3<f32>) -> f32 {
    let q = p - anchor;
    let sh = fx::param(10u);
    var d = sh.y * wobble(q);
    if (sh.z > 0.0) {
        d += sh.z * blister(q).h;
    }
    return d;
}

const R1: vec3<f32> = vec3<f32>(17.0, 9.0, -11.0);
const R2: vec3<f32> = vec3<f32>(-8.0, 19.0, 12.0);

fn ripple_grad(q: vec3<f32>) -> vec3<f32> {
    let a = dot(q, R1) + fx::time() * 7.0;
    let b = dot(q, R2) - fx::time() * 5.3;
    return R1 * cos(a) * sin(b) + R2 * sin(a) * cos(b);
}

fn d_ggx(nh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / (fx::PI * d * d);
}

fn v_smith(nv: f32, nl: f32, a: f32) -> f32 {
    return 0.5 / max(mix(2.0 * nl * nv, nl + nv, a), 1e-5);
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let ro = view.world_position;
    let rd = normalize(mesh.world_position.xyz - ro);
    let sh = fx::param(10u);
    let op = fx::param(11u);
    let k = sh.x;
    let pad = sh.y + sh.z * BUBBLE_H;
    let anchor = sph(0).xyz;
    let pxs = 2.0 / (view.clip_from_view[1][1] * view.viewport.w);

    // The march range: the bounding sphere, and the liquid chord (to the farthest exit).
    let bc = fx::param(15u).xyz;
    let br = fx::param(14u).w;
    let ob = bc - ro;
    let tb = dot(ob, rd);
    let hb = br * br - (dot(ob, ob) - tb * tb);
    if (hb <= 0.0) {
        discard;
    }
    let t0 = max(tb - sqrt(hb), 0.0);
    let t1 = tb + sqrt(hb);
    var t_exit = 0.0;
    for (var i = 0; i < count(); i++) {
        let s = sph(i);
        let oc = s.xyz - ro;
        let b = dot(oc, rd);
        let c = dot(oc, oc) - b * b;
        let r = s.w + 0.25 * k;
        let h = r * r - c;
        if (h > 0.0) {
            t_exit = max(t_exit, b + sqrt(h));
        }
    }

    let relax = 1.0 / (1.0 + 7.2 * sh.y + 0.55 * sh.z);
    var t = t0;
    var best = 1e9;
    var t_best = t0;
    var hit = false;
    var dd = 0.0;
    var have_d = false;
    var tp = t0;
    var dp = 1e9;
    for (var i = 0; i < STEPS; i++) {
        let p = ro + rd * t;
        let b = base(p);
        let px = t * pxs;
        let far = b > 2.0 * pad;
        if (!far && !have_d) {
            dd = detail(p, anchor);
            have_d = true;
        }
        var d = b - dd;
        if (far) {
            d = b - pad;
        }
        let bar = (HIT_PX + f32(i) * 0.03125) * px;
        if (!far && d < bar) {
            dd = detail(p, anchor);
            d = b - dd;
        }
        if (!far && d < 0.0 && dp < 1e8) {
            t -= (t - tp) * -d / (dp - d);
            hit = true;
            break;
        }
        if (d < best * px) {
            best = d / px;
            t_best = t;
        }
        if (d < bar) {
            hit = true;
            break;
        }
        var r = d;
        if (!far) {
            r = max(d * relax, b - pad);
            if (dp < 1e8 && dp > d) {
                r = clamp(d * (t - tp) / (dp - d), r, 3.0 * r);
            }
        }
        tp = t;
        dp = 1e9;
        if (!far) {
            dp = d;
        }
        t += r;
        if (t > t1) {
            break;
        }
    }
    var cov = 1.0;
    if (!hit) {
        cov = 1.0 - smoothstep(HIT_PX, HIT_PX + 1.0, best);
    }
    if (cov < 0.01) {
        discard;
    }

    var t_hit = t_best;
    if (hit) {
        t_hit = t;
    }
    let px = t_hit * pxs;
    let p = ro + rd * t_hit;
    let q = p - anchor;
    let gb = base_grad(p);
    var gbl = vec3<f32>(0.0);
    var glow = 0.0;
    if (sh.z > 0.0) {
        let bl = blister(q);
        gbl = bl.g;
        glow = bl.glow;
    }
    let rip = sh.y * 0.25 * (1.0 - smoothstep(0.004, 0.03, px));
    let n = normalize(gb - sh.y * wobble_grad(q) - sh.z * gbl - rip * ripple_grad(q));
    let thick = max(t_exit - t_hit, 0.0);

    let v = -rd;
    let nov = max(dot(n, v), 0.0);
    let rough = op.y;
    let f = scene::fresnel_rough(nov, 0.02, rough);
    let refl = scene::env_reflect(reflect(rd, n), rough);
    let a_s = max(rough * rough, 0.015);
    let sun = fx::fx.sun_dir.xyz;
    let hv = normalize(sun + v);
    let nol = max(dot(n, sun), 0.0);
    let spec = fx::sun_light() * (fx::PI * d_ggx(max(dot(n, hv), 0.0), a_s) * v_smith(max(nov, 1e-4), nol, a_s) * nol * scene::fresnel(dot(v, hv), 0.02));

    let refr = scene::scene_refract(mesh.position, p, n, v, op.x, thick * op.z);
    let ab = fx::param(12u);
    let tr = scene::beer_lambert(ab.xyz + ab.w, thick);
    let fwd = pow(clamp(dot(rd, sun), 0.0, 1.0), 12.0);
    let scat = fx::param(13u).xyz;
    let inscatter = scat * (fx::sky_light() + fx::sun_light() * (max(sun.y, 0.0) + 1.5 * fwd));
    var body = refr.rgb * tr + fx::emit(inscatter) * (1.0 - tr);

    let edge = smoothstep(0.05, 0.6, nov);
    let em = fx::param(14u).xyz;
    var own = vec3<f32>(0.0);
    if (dot(em, em) > 0.0) {
        let qs = q + vec3<f32>(0.0, fx::time() * 0.06, 0.0);
        let swirl = fx::noise3((qs + rd * thick * 0.3) * 0.7) * 0.6 + fx::noise3((qs + rd * thick * 0.7) * 1.3 + 0.5) * 0.4;
        let core = 1.0 - exp(-thick * 2.0);
        own = em * (core * core * (0.1 + 2.5 * swirl * swirl) * mix(1.0, edge * edge, sh.w) + glow * sh.z * 4.0);
    }
    body *= mix(1.0, 0.25 + 0.75 * edge, sh.w);
    let rim = pow(1.0 - nov, 5.0) * op.w;
    let lit = mix(body, fx::emit(refl), f) + fx::emit(spec + own + rim * mix(fx::sky_light() + fx::sun_light() * 0.3, em * 0.8, sh.w));
    return vec4<f32>(lit * cov, cov);
}
