// A gas-grid fluid domain's render (fluid.rs, after Ultra Elements' FluidVolume): march the box
// from the camera to its exit, the floor or the scene's depth, through the scalars (shape_texture:
// temperature, fuel, soot, as slices tiled in an atlas) and the half-resolution light volume
// (shape_texture2: sun optical depth, sky optical depth, occupancy, fire light). Trapezoid slabs
// on a lattice anchored at the ray's entry, refined in place at optically thick surfaces; empty
// space is skipped through the occupancy.
//
// params: 0 origin xyz, voxel h | 1 dim | 2 tiles xy, 1/atlas xy | 3 light dim | 4 light tiles
// xy, 1/atlas xy | 5 march: step m, max steps, sub-grid amplitude (voxels), sub-grid frequency |
// 6 edge fade (voxels), m per px, bottom face open, 1/near fade | 7 lit: g, sun, sky, fire light |
// 8 soot colour | 9 detail: erode, frequency, heat chill, largest stride | 10 detail centre |
// 11 look0: emission, soot extinction, flame extinction, absorb | 12 look1: kelvin at 1, ambient
// kelvin, fuel extinction, chroma | 13 tint

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx::{fx, param, time, emit, sun_light, sky_light, hg_phase, blackbody, curl3, noise3v, shape_texture, shape_sampler, shape_texture2, shape_sampler2, PI};
import z3d_engine::vfx::scene;

fn slice_origin(dim: vec3<f32>, tiles: vec2<f32>, k: f32) -> vec2<f32> {
    let row = floor((k + 0.5) / tiles.x);
    return vec2<f32>(k - row * tiles.x, row) * dim.xy;
}

// Trilinear in a tiled atlas: bilinear inside two slices, mixed between them (clamped so tiles
// never bleed).
fn grid_s(p: vec3<f32>) -> vec4<f32> {
    let dim = param(1u).xyz;
    let a = param(2u);
    let q = clamp(p, vec3<f32>(0.5), dim - 0.5);
    let z = q.z - 0.5;
    let k0 = floor(z);
    let f = z - k0;
    let k1 = min(k0 + 1.0, dim.z - 1.0);
    let s0 = textureSampleLevel(shape_texture, shape_sampler, (slice_origin(dim, a.xy, k0) + q.xy) * a.zw, 0.0);
    let s1 = textureSampleLevel(shape_texture, shape_sampler, (slice_origin(dim, a.xy, k1) + q.xy) * a.zw, 0.0);
    return mix(s0, s1, f);
}

fn grid_l(p: vec3<f32>) -> vec4<f32> {
    let dim = param(3u).xyz;
    let a = param(4u);
    let q = clamp(p, vec3<f32>(0.5), dim - 0.5);
    let z = q.z - 0.5;
    let k0 = floor(z);
    let f = z - k0;
    let k1 = min(k0 + 1.0, dim.z - 1.0);
    let s0 = textureSampleLevel(shape_texture2, shape_sampler2, (slice_origin(dim, a.xy, k0) + q.xy) * a.zw, 0.0);
    let s1 = textureSampleLevel(shape_texture2, shape_sampler2, (slice_origin(dim, a.xy, k1) + q.xy) * a.zw, 0.0);
    return mix(s0, s1, f);
}

// The transfer functions (temperature th: 0 ambient, 1 the flame's kelvin).
fn kelvin_of(th: f32) -> f32 {
    let l1 = param(12u);
    return l1.y + (l1.x - l1.y) * th;
}
fn flame_of(th: f32) -> f32 {
    return smoothstep(0.12, 0.5, th);
}
// Kirchhoff: hot soot and flame gas emit as much as they absorb; B(T) in the visible band
// follows Planck's exp(-hc / (lambda k T)), softened for the display range.
fn glow_of(th: f32) -> f32 {
    let t = kelvin_of(th);
    let k = exp(12000.0 / param(12u).x - 12000.0 / max(t, 400.0));
    return k / (1.0 + 0.08 * k) * smoothstep(0.08, 0.25, th);
}
fn sigma_hot(s: vec4<f32>) -> f32 {
    let l0 = param(11u);
    return l0.y * max(s.b, 0.0) + l0.z * flame_of(s.r);
}
fn sigma_of(s: vec4<f32>) -> f32 {
    return sigma_hot(s) * (1.0 + 6.0 * param(11u).w * flame_of(s.r)) + param(12u).z * max(s.g, 0.0);
}
fn emit_of(s: vec4<f32>) -> vec3<f32> {
    let l0 = param(11u);
    let th = max(s.r, 0.0);
    let g = glow_of(th) * sigma_hot(s) * l0.x * (1.0 - l0.w);
    if (g > 1e-4) {
        return blackbody(kelvin_of(th)) * g * param(13u).rgb;
    }
    return vec3<f32>(0.0);
}

var<private> g_sun_ph: f32;
var<private> g_ms: f32;
var<private> g_fire: vec3<f32>;
var<private> g_kc: vec3<f32>;
var<private> g_rd: vec3<f32>;
var<private> g_cam: vec3<f32>;
// The integrator: transmittance, depth-weighted sums, scattered and emitted light.
var<private> g_t: f32;
var<private> g_zs: f32;
var<private> g_ws: f32;
var<private> g_scat: vec3<f32>;
var<private> g_emit: vec3<f32>;

// Per metre: extinction, in-scattered light (soot only), emitted light; occ false in empty space.
struct Tap {
    sg: f32,
    sc: vec3<f32>,
    em: vec3<f32>,
    occ: bool,
}

fn sample_at(pw: vec3<f32>) -> Tap {
    var out = Tap(0.0, vec3<f32>(0.0), vec3<f32>(0.0), false);
    let origin = param(0u).xyz;
    let h = param(0u).w;
    let dim = param(1u).xyz;
    let march = param(5u);
    let march2 = param(6u);
    let detail = param(9u);
    let p = (pw - origin) / h;
    let l0 = grid_l(p * 0.5);
    if (l0.b <= 0.0) {
        return out;
    }
    out.occ = true;
    // Sub-grid detail: displace the lookup with band-limited curl noise drifting up with the gas,
    // strongest where the resolved flow is turbulent.
    let n = curl3(pw * march.w + vec3<f32>(0.0, -time() * 0.28, 0.0));
    var s = grid_s(p + n * (march.z * clamp(0.2 + max(l0.b - 1.0, 0.0) * 0.06, 0.2, 1.0)));
    // Fade out towards the open faces so the box never shows (jittered by the same noise).
    let e = min(p, dim - p);
    var top = dim.y - p.y;
    if (march2.z > 0.5) {
        top = min(e.y, dim.y - p.y);
    }
    let ed = min(min(e.x, e.z), top);
    let fade = smoothstep(0.5, march2.x, ed + 1.6 * (n.x + n.z));
    s = vec4<f32>(s.rgb * fade * fade, s.a);
    if (detail.y > 0.0) {
        // Worley fbm cells: thin gas erodes harder than the core.
        let wv = noise3v((pw - param(10u).xyz) * detail.y + n * 0.05).gba;
        let crease = 1.0 - dot(wv, vec3<f32>(0.45, 0.35, 0.2));
        let thin = exp(-s.b / max(detail.x, 1e-3));
        s.b = max(s.b - detail.x * crease * (1.0 + thin), 0.0);
        s.r *= 1.0 - detail.z * crease;
    }
    out.sg = sigma_of(s);
    out.em = emit_of(s);
    let ss = param(11u).y * max(s.b, 0.0);
    if (ss < 1e-4) {
        return out;
    }
    // Sun: single scattering through the precomputed optical depth, plus two wider, weaker
    // octaves for multiple scattering; sky through the optical depth above.
    let lit = param(7u);
    let tc = l0.r * g_kc;
    let sun = sun_light() * lit.y * (exp(-tc) * g_sun_ph + g_ms * (0.4 * exp(-0.5 * tc) + 0.15 * exp(-0.25 * tc)));
    let sky = sky_light() * lit.z * (0.04 + 0.96 * exp(-0.7 * l0.g * g_kc));
    out.sc = ss * param(8u).rgb * (sun + sky + g_fire * l0.a);
    return out;
}

// A sample on the ray, with the near fade.
fn tap(t: f32) -> Tap {
    var o = sample_at(g_cam + g_rd * t);
    var k = clamp(t * param(6u).w, 0.0, 1.0);
    k = k * k * (3.0 - 2.0 * k);
    o.sg *= k;
    o.sc *= k;
    o.em *= k;
    return o;
}

// One trapezoid slab (energy conserving) from ta over l.
fn slab(ta: f32, l: f32, a: Tap, b: Tap) {
    let s = 0.5 * (a.sg + b.sg);
    let sc = 0.5 * (a.sc + b.sc);
    let em = 0.5 * (a.em + b.em);
    if (s > 1e-5) {
        let tr = exp(-s * l);
        let w = g_t * (1.0 - tr);
        g_scat += sc * (w / s);
        g_emit += em * (w / s);
        g_zs += w * (ta + 0.5 * l);
        g_ws += w;
        g_t *= tr;
    } else {
        g_emit += g_t * em * l;
    }
}

@fragment
fn fragment(mesh: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let cam = view.world_position;
    let origin = param(0u).xyz;
    let h = param(0u).w;
    let dim = param(1u).xyz;
    let bmin = origin;
    let bmax = origin + dim * h;
    // One fragment per pixel: the box is drawn by its back faces only, with no depth test; the
    // ray is clipped to the box and to the scene's depth below.
    let rd = normalize(mesh.world_position.xyz - cam);
    g_rd = rd;
    g_cam = cam;
    let dd = select(rd, vec3<f32>(1e-6), abs(rd) < vec3<f32>(1e-6));
    let ta = (bmin - cam) / dd;
    let tb = (bmax - cam) / dd;
    let lo = min(ta, tb);
    let hi = max(ta, tb);
    let t0 = max(max(max(lo.x, lo.y), lo.z), 0.0);
    var t1 = min(min(hi.x, hi.y), hi.z);
    let forward = -view.world_from_view[2].xyz;
    let cos_v = max(dot(rd, forward), 1e-3);
    t1 = min(t1, scene::scene_view_z(mesh.position) / cos_v);
    // Below the floor is solid.
    if (rd.y < 0.0 && cam.y > 0.0) {
        t1 = min(t1, -cam.y / rd.y);
    }
    if (t1 <= t0) {
        discard;
    }
    let march = param(5u);
    let lit = param(7u);
    let soot = param(8u).rgb;
    let dt = march.x;
    let mu = dot(fx.sun_dir.xyz, rd);
    // Soot: a forward lobe and a weak back lobe, normalised so isotropic is 1.
    g_sun_ph = mix(hg_phase(mu, lit.x), hg_phase(mu, -0.25), 0.25) * 4.0 * PI;
    g_fire = blackbody(kelvin_of(0.75)) * param(13u).rgb * lit.w;
    g_ms = clamp(dot(soot, vec3<f32>(1.0)), 0.0, 1.0);
    // A coloured gas takes its colour from depth: the channels it absorbs fade faster.
    g_kc = 1.0 + param(12u).w * (1.0 - soot / max(max(soot.r, soot.g), max(soot.b, 1e-3)));
    g_t = 1.0;
    g_zs = 0.0;
    g_ws = 0.0;
    g_scat = vec3<f32>(0.0);
    g_emit = vec3<f32>(0.0);
    var t = t0;
    var prev = tap(t);
    var empties = select(1.0, 0.0, prev.occ);
    let max_stride = param(9u).w;
    for (var n = 0; n < 256; n++) {
        if (g_t < 0.03 || t >= t1) {
            break;
        }
        let stride = clamp(empties - 1.0, 1.0, max_stride);
        var tn = min(t + dt * stride, t1);
        var cur = tap(tn);
        if (cur.occ && stride > 1.0) {
            // Landed in gas: back onto the next lattice point.
            tn = min(t + dt, t1);
            cur = tap(tn);
            empties = 0.0;
        }
        let l = tn - t;
        let w = smoothstep(0.8, 1.6, 0.5 * (cur.sg + prev.sg) * l);
        if (w > 0.0) {
            // Optically thick: also integrate two half slabs through the midpoint and blend by
            // thickness, so the surface sits where it is, not on the lattice.
            let t_0 = g_t;
            let z_0 = g_zs;
            let w_0 = g_ws;
            let s_0 = g_scat;
            let e_0 = g_emit;
            let mid = tap(t + 0.5 * l);
            slab(t, 0.5 * l, prev, mid);
            slab(t + 0.5 * l, 0.5 * l, mid, cur);
            let t_2 = g_t;
            let z_2 = g_zs;
            let w_2 = g_ws;
            let s_2 = g_scat;
            let e_2 = g_emit;
            g_t = t_0;
            g_zs = z_0;
            g_ws = w_0;
            g_scat = s_0;
            g_emit = e_0;
            if (w < 1.0) {
                slab(t, l, prev, cur);
            }
            g_t = mix(g_t, t_2, w);
            g_zs = mix(g_zs, z_2, w);
            g_ws = mix(g_ws, w_2, w);
            g_scat = mix(g_scat, s_2, w);
            g_emit = mix(g_emit, e_2, w);
        } else {
            slab(t, l, prev, cur);
        }
        prev = cur;
        t = tn;
        empties = select(empties + 1.0, 0.0, cur.occ);
    }
    // Stopped on opacity: the rest is more of the same gas, so renormalise to opaque.
    if (g_t < 0.03) {
        let k = 1.0 / (1.0 - g_t);
        g_scat *= k;
        g_emit *= k;
        g_t = 0.0;
    }
    let alpha = 1.0 - g_t;
    if (alpha < 0.002 && dot(g_emit, g_emit) < 1e-6) {
        discard;
    }
    return vec4<f32>(emit(g_scat + g_emit) * fx.globals.z, alpha * fx.globals.z);
}
