// Sigils: procedural magic circles from signed distances, ported from Ultra Elements' SIGIL_GLSL.
// Concentric rings, a rotating band of runes (12 glyphs of segments and arcs), a star polygon
// drawn one pen stroke per closed path, ticks / sunburst / spiral arms per style, and a halo from
// the union distance. Lines are box-filtered with fwidth and never drawn thinner than about
// 0.6 px (below that their energy is scaled down, so a far sigil dims rather than shimmers).
// Reveal is arc length: rings sweep in clockwise, runes flash on as the pen passes them, then the
// star strokes, then the core. White-hot filaments in a saturated sheath, hot knots streaming
// round, a halo whose red spreads wider than its blue, and grinder sparks off the outer ring.
//
// The quad's uv runs -1..1 (sigils.rs); params[0]: colour times intensity, reveal;
// params[1]: style (0 holy, 1 arcane, 2 void), seed, rotation (radians).

import bevy_pbr::render::forward_io::VertexOutput;
import z3d_engine::vfx::fx::{emit, param, time, hash11, hash41, PI};

var<private> g_px: f32;
var<private> g_core: f32;
var<private> g_dist: f32;

fn gmod(x: f32, y: f32) -> f32 {
    return x - y * floor(x / y);
}
fn sat(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}
fn seg(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    return length(pa - ba * clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0));
}
fn circle(p: vec2<f32>, c: vec2<f32>, r: f32) -> f32 {
    return abs(length(p - c) - r);
}
// An arc of radius r about c, from angle a0 (from +x towards +y) over da.
fn arc(p: vec2<f32>, c: vec2<f32>, r: f32, a0: f32, da: f32) -> f32 {
    let q = p - c;
    if (gmod(atan2(q.y, q.x) - a0, 2.0 * PI) < da) {
        return abs(length(q) - r);
    }
    return min(length(q - r * vec2<f32>(cos(a0), sin(a0))), length(q - r * vec2<f32>(cos(a0 + da), sin(a0 + da))));
}

// 12 runes. Cell x in -0.5..0.5, y in -1..1; the distance to the strokes.
fn glyph(id: i32, p: vec2<f32>) -> f32 {
    var d = 1e3;
    switch (id) {
        case 0: {
            d = min(d, seg(p, vec2(-0.25, -0.9), vec2(-0.25, 0.9)));
            d = min(d, seg(p, vec2(-0.25, 0.15), vec2(0.35, 0.6)));
            d = min(d, seg(p, vec2(-0.25, -0.35), vec2(0.35, 0.1)));
        }
        case 1: {
            d = min(d, seg(p, vec2(0.0, -0.9), vec2(0.0, 0.9)));
            d = min(d, seg(p, vec2(0.0, 0.9), vec2(-0.38, 0.45)));
            d = min(d, seg(p, vec2(0.0, 0.9), vec2(0.38, 0.45)));
        }
        case 2: {
            d = min(d, seg(p, vec2(0.0, 0.85), vec2(0.4, 0.0)));
            d = min(d, seg(p, vec2(0.4, 0.0), vec2(0.0, -0.85)));
            d = min(d, seg(p, vec2(0.0, -0.85), vec2(-0.4, 0.0)));
            d = min(d, seg(p, vec2(-0.4, 0.0), vec2(0.0, 0.85)));
        }
        case 3: {
            d = min(d, seg(p, vec2(0.0, -0.9), vec2(0.0, 0.9)));
            d = min(d, circle(p, vec2(0.0, 0.3), 0.28));
        }
        case 4: {
            d = min(d, seg(p, vec2(-0.3, 0.85), vec2(0.3, 0.3)));
            d = min(d, seg(p, vec2(0.3, 0.3), vec2(-0.3, -0.3)));
            d = min(d, seg(p, vec2(-0.3, -0.3), vec2(0.3, -0.85)));
        }
        case 5: {
            d = min(d, seg(p, vec2(0.0, -0.9), vec2(0.0, 0.9)));
            d = min(d, seg(p, vec2(0.0, 0.2), vec2(-0.4, 0.8)));
            d = min(d, seg(p, vec2(0.0, 0.2), vec2(0.4, 0.8)));
        }
        case 6: {
            d = arc(p, vec2(0.12, 0.0), 0.55, 0.5 * PI, PI);
            d = min(d, circle(p, vec2(0.12, 0.0), 0.08));
        }
        case 7: {
            d = min(d, seg(p, vec2(-0.35, -0.9), vec2(-0.35, 0.9)));
            d = min(d, seg(p, vec2(0.35, -0.9), vec2(0.35, 0.9)));
            d = min(d, seg(p, vec2(-0.35, 0.3), vec2(0.35, -0.3)));
        }
        case 8: {
            d = min(d, seg(p, vec2(-0.4, -0.8), vec2(-0.4, 0.8)));
            d = min(d, seg(p, vec2(0.4, -0.8), vec2(0.4, 0.8)));
            d = min(d, seg(p, vec2(-0.4, 0.8), vec2(0.4, -0.8)));
            d = min(d, seg(p, vec2(-0.4, -0.8), vec2(0.4, 0.8)));
        }
        case 9: {
            d = circle(p, vec2(0.0), 0.42);
            d = min(d, seg(p, vec2(0.0, -0.8), vec2(0.0, 0.8)));
            d = min(d, seg(p, vec2(-0.42, 0.0), vec2(0.42, 0.0)));
        }
        case 10: {
            d = min(d, seg(p, vec2(0.0, 0.85), vec2(0.38, 0.35)));
            d = min(d, seg(p, vec2(0.38, 0.35), vec2(0.0, -0.15)));
            d = min(d, seg(p, vec2(0.0, -0.15), vec2(-0.38, 0.35)));
            d = min(d, seg(p, vec2(-0.38, 0.35), vec2(0.0, 0.85)));
            d = min(d, seg(p, vec2(-0.25, 0.18), vec2(0.35, -0.9)));
            d = min(d, seg(p, vec2(0.25, 0.18), vec2(-0.35, -0.9)));
        }
        default: {
            d = min(d, seg(p, vec2(0.35, 0.8), vec2(-0.3, 0.0)));
            d = min(d, seg(p, vec2(-0.3, 0.0), vec2(0.35, -0.8)));
            d = min(d, seg(p, vec2(0.05, 0.0), vec2(0.42, 0.0)));
        }
    }
    return d;
}

// Smooth periodic value noise; period in cells.
fn sg_noise(x: f32, period: f32) -> f32 {
    let i = floor(x);
    var f = fract(x);
    f = f * f * (3.0 - 2.0 * f);
    return mix(hash11(gmod(i, period) + 0.37), hash11(gmod(i + 1.0, period) + 0.37), f);
}

// Adds one stroke: d distance, w half width, k brightness (0: not revealed). acc.z: the inner 35%
// of the stroke, the incandescent core.
fn line(d: f32, w: f32, k: f32, acc: ptr<function, vec3<f32>>) {
    if (k <= 0.0) {
        return;
    }
    let we = max(w, g_px * 0.6);
    (*acc).x = max((*acc).x, sat((we - d) / g_px + 0.5) * (w / we) * k);
    (*acc).y = min((*acc).y, d);
    let wc = 0.35 * w;
    let wce = max(wc, g_px * 0.5);
    (*acc).z = max((*acc).z, sat((wce - d) / g_px + 0.5) * (wc / wce) * k);
}

// Grinder sparks thrown off the outer ring: one per angular slot and cycle (about 30% of slots
// fire), flying out (dir 1) or in (dir -1), slanted along the spin, as short streaks.
fn sparks(r: f32, cw: f32, t_: f32, seed: f32, dir: f32) -> f32 {
    let n = 96.0;
    let a = cw * n;
    let cell = floor(a);
    let h = hash41(cell * 1.618 + seed * 7.31);
    let t = t_ / (0.3 + 0.45 * h.x) + h.y * 17.0;
    let ph = fract(t);
    if (hash11(floor(t) * 3.17 + cell * 0.71 + seed) > 0.3) {
        return 0.0;
    }
    let v = (r - 1.0) * dir - 0.004 - ph * (0.03 + 0.07 * h.z);
    let u = (fract(a) - 0.5 - (h.w - 0.5) * 0.5) * 6.2832 * r / n + v * 0.6;
    let len = 0.012 + 0.03 * ph;
    let d = length(vec2<f32>(u, max(v, 0.0) + max(-v - len, 0.0)));
    let w = 0.0022;
    let we = max(w, g_px * 0.6);
    let k = 1.0 - ph;
    return sat((we - d) / g_px + 0.5) * (w / we) * k * k * 2.5;
}

// Clockwise sweep mask: visible where cw < p (p >= 1: the whole ring, no seam).
fn sweep(p: f32, cw: f32, r: f32) -> f32 {
    if (p >= 1.0) {
        return 1.0;
    }
    return sat((p - cw) * 6.2832 * r / g_px + 0.5);
}
fn polar(r: f32, cw: f32) -> vec2<f32> {
    let a = cw * 6.2832;
    return r * vec2<f32>(sin(a), -cos(a));
}
fn pen(q: vec2<f32>, r: f32, p: f32) -> f32 {
    if (p <= 0.0 || p >= 1.0) {
        return 0.0;
    }
    let e = q - polar(r, p);
    return exp(-dot(e, e) * 2500.0);
}
// A ring drawn clockwise from north up to p (a true arc: round caps, a seamless halo).
fn ring(q: vec2<f32>, r: f32, cw: f32, rr: f32, w: f32, p: f32, k: f32, acc: ptr<function, vec3<f32>>, front: ptr<function, f32>) {
    if (p <= 0.0) {
        return;
    }
    var d: f32;
    if (p >= 1.0 || cw <= p) {
        d = abs(r - rr);
    } else {
        d = min(length(q - vec2<f32>(0.0, -rr)), length(q - polar(rr, p)));
    }
    line(d, w, k, acc);
    *front += pen(q, rr, p);
}
// A rune band: n cells centred on radius rc, half height hh, turning with rot.
fn runes(r: f32, cw: f32, rot: f32, n: f32, rc: f32, hh: f32, seed: f32, p: f32, t: f32, glitch: f32, acc: ptr<function, vec3<f32>>) {
    if (abs(r - rc) > hh * 1.3) {
        return;
    }
    let a = fract(cw + rot / 6.2832) * n;
    let cell = floor(a);
    let g = vec2<f32>((fract(a) - 0.5) * (6.2832 * rc / n) / hh, (r - rc) / hh);
    let id = i32(hash11(cell * 7.31 + seed * 13.7) * 12.0);
    let at = (cell + 0.5) / n;
    let on = sat((p - at) * n * 2.0 + 0.5);
    let flash = 1.0 + 1.5 * exp(-max(p - at, 0.0) * n * 1.2) * on;
    // (pow of a value that can round just below 0 is NaN on some GPUs.)
    var pulse = 0.75 + 0.5 * pow(max(0.5 + 0.5 * sin(t * 2.2 - cell * 0.9), 0.0), 6.0);
    if (glitch > 0.0) {
        pulse *= step(0.12, hash11(cell + floor(t * 9.0) * 3.1));
    }
    line(glyph(id, g) * hh, 0.07 * hh, on * flash * pulse, acc);
}
// A star polygon {n/k} on radius rr, g closed strokes, each drawn chord after chord as p goes 0 -> 1.
fn star(q: vec2<f32>, rr: f32, n: i32, k: i32, g: i32, rot: f32, p: f32, w: f32, acc: ptr<function, vec3<f32>>, front: ptr<function, f32>) {
    if (p <= 0.0 || dot(q, q) > (rr + 0.03) * (rr + 0.03)) {
        return;
    }
    let per = n / g;
    let st = 6.2832 * f32(k) / f32(n);
    let turn = mat2x2<f32>(vec2<f32>(cos(st), sin(st)), vec2<f32>(-sin(st), cos(st)));
    for (var s = 0; s < g; s++) {
        let a0 = rot + 6.2832 * f32(s) / f32(n);
        var a = rr * vec2<f32>(sin(a0), -cos(a0));
        for (var m = 0; m < per; m++) {
            let cp = sat(p * f32(per) - f32(m));
            if (cp <= 0.0) {
                break;
            }
            let b = turn * a;
            let e = mix(a, b, cp);
            line(seg(q, a, e), w, 1.0, acc);
            if (cp < 1.0) {
                *front += exp(-dot(q - e, q - e) * 2500.0);
            }
            a = b;
        }
    }
}
// n radial strokes from r0 to r1 (every major-th one longer by ext).
fn spokes(r: f32, cw: f32, rot: f32, n: f32, r0: f32, r1: f32, major: f32, ext: f32, w: f32, k: f32, acc: ptr<function, vec3<f32>>) {
    let a = fract(cw + rot / 6.2832) * n;
    let i = floor(a + 0.5);
    var lo = r0;
    if (gmod(i, major) < 0.5) {
        lo = r0 - ext;
    }
    let t = (a - i) * 6.2832 * r / n;
    line(length(vec2<f32>(t, max(max(lo - r, r - r1), 0.0))), w, k, acc);
}

// x: line coverage (energy-normalised), y: halo, z: the reveal front's sparkle.
fn sigil_pattern(q: vec2<f32>, px: f32, style: i32, reveal: f32, rot: f32, seed: f32, t: f32) -> vec3<f32> {
    g_px = max(px, 1e-4);
    let r = length(q);
    let cw = fract(atan2(q.x, -q.y) / 6.2832);
    let p_o = sat(reveal / 0.35);
    let p_r = sat((reveal - 0.12) / 0.45);
    let p_i = sat((reveal - 0.3) / 0.35);
    let p_s = sat((reveal - 0.42) / 0.4);
    let p_c = sat((reveal - 0.7) / 0.3);
    var acc = vec3<f32>(0.0, 1e3, 0.0);
    var front = 0.0;
    var near_rim = r > 0.99;
    var dir = 1.0;
    if (style == 2) {
        near_rim = r > 0.86 && r < 1.01;
        dir = -1.0;
    }
    if (near_rim) {
        front += sparks(r, cw, t, seed, dir) * p_o;
    }
    let shimmer = 0.85 + 0.3 * sin(cw * 56.5 + r * 30.0 - t * 3.0) * sin(cw * 31.4 - t * 1.7);
    if (style == 0) {
        // Holy: double ring, runes, ticks, hexagram, sunburst.
        ring(q, r, cw, 1.0, 0.010, p_o, shimmer, &acc, &front);
        ring(q, r, cw, 0.965, 0.0035, p_o, 1.0, &acc, &front);
        ring(q, r, cw, 0.82, 0.004, p_r, 1.0, &acc, &front);
        runes(r, cw, rot, 16.0, 0.89, 0.042, seed, p_r, t, 0.0, &acc);
        if (r > 0.77 && r < 0.815) {
            spokes(r, cw, rot, 72.0, 0.79, 0.81, 6.0, 0.012, 0.0022, sweep(p_r, cw, 0.8), &acc);
        }
        ring(q, r, cw, 0.76, 0.003, p_i, 1.0, &acc, &front);
        star(q, 0.76, 6, 2, 2, -rot * 0.6, p_s, 0.0045, &acc, &front);
        ring(q, r, cw, 0.38, 0.004, p_i, 1.0, &acc, &front);
        if (r < 0.36) {
            spokes(r, cw, -rot * 0.6, 24.0, 0.17, 0.33, 2.0, -0.06, 0.003, p_c, &acc);
        }
        ring(q, r, cw, 0.12, 0.006, p_c, 1.0, &acc, &front);
        line(max(r - 0.03, 0.0), 0.006, p_c, &acc);
    } else if (style == 1) {
        // Arcane: dashed counter ring, two rune bands, heptagram.
        ring(q, r, cw, 1.0, 0.009, p_o, shimmer, &acc, &front);
        let dash = step(fract(cw * 48.0 - t * 0.12), 0.6);
        line(abs(r - 0.972), 0.0035, sweep(p_o, cw, 0.972) * dash, &acc);
        ring(q, r, cw, 0.94, 0.003, p_r, 1.0, &acc, &front);
        ring(q, r, cw, 0.83, 0.004, p_r, 1.0, &acc, &front);
        runes(r, cw, rot, 20.0, 0.885, 0.038, seed, p_r, t, 0.0, &acc);
        ring(q, r, cw, 0.8, 0.003, p_i, 1.0, &acc, &front);
        star(q, 0.8, 7, 2, 1, -rot * 0.5, p_s, 0.004, &acc, &front);
        ring(q, r, cw, 0.5, 0.004, p_i, 1.0, &acc, &front);
        ring(q, r, cw, 0.42, 0.0025, p_c, 1.0, &acc, &front);
        runes(r, cw, -rot * 1.4, 8.0, 0.36, 0.05, seed + 3.0, p_c, t, 0.0, &acc);
        ring(q, r, cw, 0.3, 0.0025, p_c, 1.0, &acc, &front);
        star(q, 0.2, 4, 1, 1, rot, p_c, 0.004, &acc, &front);
        line(max(r - 0.025, 0.0), 0.006, p_c, &acc);
    } else {
        // Void: broken ring, glitching runes, octagram, inward spiral arms.
        let gap = step(sin(cw * 31.4159 + rot * 3.0), 0.82);
        line(abs(r - 1.0), 0.011, sweep(p_o, cw, 1.0) * gap * shimmer, &acc);
        front += pen(q, 1.0, p_o);
        ring(q, r, cw, 0.95, 0.003, p_o, 1.0, &acc, &front);
        ring(q, r, cw, 0.81, 0.004, p_r, 1.0, &acc, &front);
        runes(r, cw, rot, 12.0, 0.88, 0.046, seed, p_r, t, 1.0, &acc);
        star(q, 0.78, 8, 3, 1, -rot * 0.4, p_s, 0.004, &acc, &front);
        if (r > 0.1 && r < 0.66) {
            // 5 logarithmic arms (theta = 2.2 ln r), turning inwards; the distance across an arm.
            let arms = 5.0;
            let kk = 2.2;
            let ph = fract(cw - kk * log(r) / 6.2832 + t * 0.08 + rot / 6.2832) * arms;
            let d = abs(fract(ph) - 0.5) * 6.2832 * r / arms / sqrt(1.0 + kk * kk);
            // (smoothstep with its edges reversed is undefined on Metal: 1 - smoothstep instead.)
            line(d, 0.0035 * smoothstep(0.1, 0.25, r) * (1.0 - smoothstep(0.45, 0.66, r)), p_i, &acc);
        }
        ring(q, r, cw, 0.3, 0.003, p_i, 1.0, &acc, &front);
        ring(q, r, cw, 0.1, 0.008, p_c, 1.4, &acc, &front);
    }
    // Hot knots streaming round the circle and a slow flicker: the strokes burn unevenly.
    let flow = sg_noise(cw * 24.0 - t * 1.7 + seed, 24.0) * 0.65 + sg_noise(cw * 80.0 + t * 4.1 + r * 13.0 + seed, 80.0) * 0.35;
    let energy = (0.45 + 1.15 * flow * flow) * (0.9 + 0.2 * sg_noise(t * 7.0 + seed * 3.0, 4096.0));
    g_core = acc.z * energy;
    g_dist = acc.y;
    // A halo from the union distance, a wide glow hugging the outer ring, a faint inner fill.
    var halo = (exp(-acc.y / 0.012) * 0.3 + exp(-acc.y / 0.05) * 0.07) * step(acc.y, 1e2);
    halo += 0.12 * exp(-abs(r - 1.0) / 0.04) * p_o;
    return vec3<f32>(acc.x * mix(1.0, energy, 0.75), halo * mix(1.0, energy, 0.5), front);
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let q = mesh.uv * 1.1;
    let r = length(q);
    if (r > 1.1) {
        discard;
    }
    let px = length(fwidth(q)) * 0.7071;
    let look = param(0u);
    let sty = param(1u);
    let s = sigil_pattern(q, px, i32(sty.x + 0.5), look.a, sty.z, sty.y, time());
    if (s.x + s.y + s.z < 0.003) {
        discard;
    }
    let c = look.rgb;
    let peak = max(c.r, max(c.g, c.b));
    // Plasma layering: a white-hot filament core, a saturated sheath, then a deeper halo whose red
    // spreads wider than its blue; the pen front and sparks burn white.
    let deep = c * c / max(peak, 1e-4);
    let disp = exp(min(g_dist, 0.15) / 0.04 * vec3<f32>(0.3, 0.0, -0.3));
    let col = vec3<f32>(peak) * g_core * 2.2 + mix(c, vec3<f32>(peak), 0.12) * s.x * 1.1 + mix(c, deep, 0.45) * s.y * disp + vec3<f32>(peak) * s.z * 1.5;
    return vec4<f32>(emit(col), 1.0);
}
