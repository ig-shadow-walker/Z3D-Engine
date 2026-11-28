// Gravitational lensing (lens.rs; a port of Ultra Elements' Lens.js fragment shader). Drawn by a
// plane filling the view at the nearest lens's depth; reads the scene behind it.
// Lens i (0, 1) is params[7i .. 7i + 7] = the original's uA..uG:
//   A: centre (x * aspect, y; y up), thetaE^2 * strength, shadow radius (screen-height units)
//   B: lens view depth, horizon world radius, ring gain, 1 / depth ramp (m)
//   C: disk: hole centre (world), rs (world; 0 = no disk)
//   D: disk normal, emission scale
//   E: inner, outer radius (rs), inner temperature (K), orbital speed (fraction of Kepler)
//   F: bending 0..1, shadow 0..1, rotation phase (s), one pixel in rs at the hole
//   G: tint rgb, spin (rad/s at the inner edge)
// params[14]: shell centre (world), radius. params[15]: shell thickness, amount, twist 0, twist 1.

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx;
import z3d_engine::vfx::scene;

const STEPS: i32 = 72;

fn lp(i: i32, k: u32) -> vec4<f32> {
    return fx::param(u32(i) * 7u + k);
}

fn twist(i: i32) -> f32 {
    let t = fx::param(15u);
    if (i == 0) {
        return t.z;
    }
    return t.w;
}

// The critical impact parameter for bending k (k = 1: Schwarzschild, 3 sqrt(3) / 2).
fn crit_b(k: f32) -> f32 {
    if (k >= 0.6667) {
        return 2.598076 * k;
    }
    return inverseSqrt(max(1.0 - k, 1e-3));
}

// Banded turbulence in the disk frame: a circle through the noise for the angle (no seam).
fn bands(a: f32, rho: f32, seed: f32, stretch: f32) -> f32 {
    let cs = vec2<f32>(cos(a), sin(a)) * stretch;
    let n0 = fx::noise3(vec3<f32>(cs * 0.05 + 0.5, rho * 0.06 + seed * 0.3));
    let n1 = fx::noise3(vec3<f32>(cs * 0.16, rho * 0.15 + seed));
    let n2 = fx::noise3(vec3<f32>(cs * 0.4 + 0.31, rho * 0.45 + seed * 1.7 + 0.17));
    let n3 = fx::noise3(vec3<f32>(cs * 1.1 + 0.63, rho * 1.4 + seed * 2.3 + 0.41));
    return (n1 * 0.55 + n2 * 0.3 + n3 * 0.15) * (0.55 + 0.9 * n0);
}

struct Light {
    em: vec3<f32>,
    tr: f32,
}

// One pass of the ray (direction v, photon going -v) through the disk plane at xc (rs units).
fn disk_hit(i: i32, xc: vec3<f32>, v: vec3<f32>, n: vec3<f32>, e1: vec3<f32>, e2: vec3<f32>, acc: Light) -> Light {
    var out = acc;
    let E = lp(i, 4u);
    let F = lp(i, 5u);
    let G = lp(i, 6u);
    let D = lp(i, 3u);
    let rho = length(xc);
    let rin = E.x;
    let rout = E.y;
    if (rho < rin * 0.8 || rho > rout) {
        return out;
    }
    let e_r = xc / rho;
    let e_t = cross(n, e_r);
    let vd = normalize(v);
    let x = rho / rin;
    // Kepler speed (static frame) -> Doppler, times gravitational redshift.
    let beta = min(E.w * sqrt(0.5 / max(rho - 1.0, 0.6)), 0.95);
    let dop = sqrt(1.0 - beta * beta) / (1.0 - beta * dot(e_t, -vd));
    let g = dop * sqrt(max(1.0 - F.x / rho, 0.04));
    // Differential rotation; two half-period-shifted layers hide each layer's shear reset.
    let a0 = atan2(dot(e_r, e2), dot(e_r, e1));
    let om = G.w * pow(x, -1.5);
    let period = 3.0;
    let f0 = fract(F.z / period);
    let f1 = fract(F.z / period + 0.5);
    let w0 = 1.0 - abs(2.0 * f0 - 1.0);
    // No bending = the blast ring after the collapse: torn into clumps rather than lanes.
    var stretch = 1.0;
    if (F.x < 1e-3) {
        stretch = 5.0;
    }
    var dn = mix(bands(a0 - om * f1 * period, 3.0 * x, 0.53, stretch), bands(a0 - om * f0 * period, 3.0 * x, 0.0, stretch), w0);
    dn = smoothstep(0.3, 0.75, dn);
    if (stretch > 1.0) {
        dn *= dn;
    }
    let edge = smoothstep(rin * 0.8, rin * 1.25, rho) * (1.0 - smoothstep(mix(rin, rout, 0.3), rout, rho));
    let dens = edge * (0.35 + 1.8 * dn * dn);
    let cos_i = abs(dot(vd, n));
    let a = 1.0 - exp(-2.2 * dens / max(cos_i, 0.05));
    // Thin disk: T ~ r^-3/4 (Shakura-Sunyaev, inner zero softened), hot lanes a little hotter.
    let t = E.z * pow(x, -0.75) * pow(max(1.0 - 0.9 * inverseSqrt(max(x, 1.0)), 0.02), 0.25) * 1.6 * (0.85 + 0.3 * dn) * g;
    let intensity = D.w * pow(x, -1.8) * g * g * g * (0.15 + 1.4 * dn);
    out.em += out.tr * a * fx::blackbody(t) * G.rgb * intensity;
    out.tr *= 1.0 - a;
    return out;
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let tuv = scene::screen_uv(mesh.position);
    let v_uv = vec2<f32>(tuv.x, 1.0 - tuv.y);
    let res = view.viewport.zw;
    let aspect = res.x / res.y;
    let px = 1.0 / res.y;
    let asp = vec2<f32>(aspect, 1.0);
    let p = v_uv * asp;
    let zp = scene::scene_view_z(mesh.position);
    let cam = view.world_position;
    let rd = normalize(mesh.world_position.xyz - cam);
    let fwd = -normalize(view.world_from_view[2].xyz);
    let cos_v = dot(rd, fwd);

    var q = p;
    var shadow = 1.0;
    var ring = 0.0;
    var light = Light(vec3<f32>(0.0), 1.0);
    for (var i = 0; i < 2; i++) {
        let A = lp(i, 0u);
        let B = lp(i, 1u);
        let C = lp(i, 2u);
        let t = p - A.xy;
        let r2 = max(dot(t, t), 1e-10);
        let r = sqrt(r2);
        var w = clamp((zp - B.x) * B.w, 0.0, 1.0);
        w *= w * (3.0 - 2.0 * w);
        q -= t * (A.z * w / r2);
        let rs = C.w;
        let tw = twist(i);
        if (tw != 0.0) {
            // Frame dragging: the background swirls round a spinning hole, ~1 / r^2.
            let ang = tw * w * A.z / (r2 + 0.3 * A.z);
            let cs = cos(ang);
            let sn = sin(ang);
            let tq = q - A.xy;
            q = A.xy + mat2x2<f32>(cs, sn, -sn, cs) * tq;
        }
        if (rs <= 0.0) {
            if (zp < B.x - B.y * 1.05) {
                continue;
            }
            shadow *= smoothstep(A.w - px, A.w + px, r);
            // Einstein ring brightening where the magnification peaks.
            let te = sqrt(A.z * w);
            let x = (r - te) / (0.1 * te + 2.0 * px);
            ring += B.z * exp(-x * x);
            continue;
        }
        // The disk: trace the camera ray through the hole's region (units of rs).
        let D = lp(i, 3u);
        let E = lp(i, 4u);
        let F = lp(i, 5u);
        let G = lp(i, 6u);
        let rout = E.y;
        let rb = rout * 1.08 + 3.0;
        if (zp < B.x - rb * rs) {
            continue;
        }
        let o = (cam - C.xyz) / rs;
        let bo = dot(o, rd);
        let disc = bo * bo - dot(o, o) + rb * rb;
        let lm = cross(o, rd);
        let h2 = dot(lm, lm);
        let b = sqrt(h2);
        let k = F.x;
        let bc = crit_b(k);
        let aa = F.w;
        let n = D.xyz;
        var up = vec3<f32>(1.0, 0.0, 0.0);
        if (abs(n.y) < 0.9) {
            up = vec3<f32>(0.0, 1.0, 0.0);
        }
        let e1 = normalize(cross(n, up));
        let e2 = cross(n, e1);
        if (disc > 0.0 && -bo + sqrt(disc) > 0.0) {
            let t0 = max(-bo - sqrt(disc), 0.0);
            var x = o + rd * t0;
            var v = rd;
            // The scene's hit distance along the ray (rs).
            let zs = zp / cos_v / rs;
            // Something between the camera and the hole.
            let front = zp < B.x - 2.0 * rs;
            if (k < 1e-3) {
                // No bending (after the collapse): one straight crossing.
                let den = dot(rd, n);
                var tc = -1.0;
                if (abs(den) > 1e-5) {
                    tc = -dot(o, n) / den;
                }
                if (tc > 0.0 && tc < zs + 0.3 / rs) {
                    light = disk_hit(i, o + rd * tc, rd, n, e1, e2, light);
                }
            } else {
                let kb = 1.5 * k * h2;
                var y0 = dot(x, n);
                var travelled = 0.0;
                var rr = dot(x, x);
                var acc = -kb * x / (rr * rr * sqrt(rr));
                for (var s = 0; s < STEPS; s++) {
                    let rx = sqrt(rr);
                    let dt = clamp(0.11 * rx, 0.03, 2.5);
                    // Kick-drift-kick leapfrog.
                    v += acc * (0.5 * dt);
                    let xn = x + v * dt;
                    rr = dot(xn, xn);
                    acc = -kb * xn / (rr * rr * sqrt(rr));
                    v += acc * (0.5 * dt);
                    let y1 = dot(xn, n);
                    if (y0 * y1 < 0.0) {
                        let xc = mix(x, xn, y0 / (y0 - y1));
                        // Nearly straight rays meet the scene at its depth; bent ones are images
                        // of the far side, hidden only by what stands in front of the hole.
                        let straight = dot(normalize(v), rd) > 0.985;
                        var visible = !front;
                        if (straight) {
                            visible = t0 + travelled + length(xc - x) < zs + 0.3 / rs;
                        }
                        if (visible) {
                            light = disk_hit(i, xc, v, n, e1, e2, light);
                        }
                    }
                    travelled += dt * length(v);
                    y0 = y1;
                    x = xn;
                    if (rr < 1.0 || light.tr < 0.01 || (rr > rb * rb && dot(x, v) > 0.0)) {
                        break;
                    }
                }
            }
        }
        // The shadow's edge at the critical impact parameter, and the photon ring hugging it.
        let sh = F.y;
        if (sh > 0.0 && zp > B.x - 1.5 * bc * rs - 0.35) {
            shadow *= 1.0 - sh * (1.0 - smoothstep(bc - aa, bc + aa, b));
            let rw = max(aa * 0.9, 0.006 * bc);
            let xr = (b - bc - 1.6 * rw) / rw;
            let c = o - rd * bo;
            let ce = c - n * dot(c, n);
            let beta = 0.5 * min(E.w, 1.9);
            let dop = sqrt(1.0 - beta * beta) / (1.0 - beta * dot(cross(n, normalize(ce + 1e-5)), -rd));
            light.em += light.tr * sh * exp(-xr * xr) * fx::blackbody(E.z * 1.3 * dop) * G.rgb * (D.w * 0.7 * dop * dop * dop);
        }
    }
    // Keep lookups out of the hole's own image.
    for (var i = 0; i < 2; i++) {
        let A = lp(i, 0u);
        let B = lp(i, 1u);
        if (lp(i, 2u).w > 0.0) {
            continue;
        }
        if (zp < B.x - B.y * 1.05) {
            continue;
        }
        let t = q - A.xy;
        let r = length(t);
        let rmin = A.w * 1.08 + 2.0 * px;
        if (r < rmin) {
            var dir = vec2<f32>(0.0, 1.0);
            if (r > 1e-6) {
                dir = t / r;
            }
            q = A.xy + dir * rmin;
        }
    }

    var uv = q / asp;
    let e = min(uv, 1.0 - uv);
    let fade = smoothstep(0.0, 0.06, min(e.x, e.y));
    uv = mix(v_uv, uv, fade);
    let em = fx::emit(light.em);
    if (!scene::has_scene_color()) {
        // No scene to bend yet: the shadow and the disk alone.
        return vec4<f32>(em, 1.0 - shadow * light.tr);
    }
    var col = scene::scene_color(vec2<f32>(uv.x, 1.0 - uv.y)) * ((1.0 + ring * fade) * shadow * light.tr) + em;

    // The photographic-negative spherical shell: path length through it, brightest at its limb.
    let s1 = fx::param(14u);
    let s2 = fx::param(15u);
    if (s2.y > 0.0) {
        let c = s1.xyz - cam;
        let tc = dot(c, rd);
        let d2 = dot(c, c) - tc * tc;
        let big = s1.w;
        let ri = max(big - s2.x, 0.0);
        let chord = sqrt(max(big * big - d2, 0.0)) - sqrt(max(ri * ri - d2, 0.0));
        var m = chord / max(sqrt(big * big - ri * ri), 1e-4);
        m *= smoothstep(-0.2, 0.2, zp / cos_v - (tc - sqrt(max(big * big - d2, 0.0))));
        // The original works on display-referred colour; judge brightness in its units.
        let l = dot(col / max(fx::fx.globals.y * view.exposure, 1e-6), vec3<f32>(0.2126, 0.7152, 0.0722));
        let neg = vec3<f32>(0.55, 0.42, 1.0) * (2.2 / (1.0 + 3.0 * l)) + vec3<f32>(0.9, 0.95, 1.0) * 0.6 * exp(-24.0 * (1.0 - m) * (1.0 - m));
        col = mix(col, fx::emit(neg), clamp(m * s2.y, 0.0, 1.0));
    }
    return vec4<f32>(col, 1.0);
}
