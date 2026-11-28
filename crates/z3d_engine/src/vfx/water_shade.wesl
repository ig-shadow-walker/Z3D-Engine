// The shared water look (`z3d_engine::vfx::water_shade`), after Ultra Elements' SHADE (its port of
// Ultra Water's ocean surface, MIT): a Beer-Lambert body over the refracted scene, column
// in-scatter, Atlas-style crest SSS, roughness-aware Fresnel over the sky, a GGX sun with geometric
// specular AA, and whitewater as a density eroded through a lace pattern into coverage. The lace
// comes from Ultra Water's baked foam texture: give the shape `ParticleFluid::foam_texture` as its
// texture.
//
// Units: the original's (its sun is about 9.7, the sky a little over 1). The scene seen through the
// water is already light in the scene; everything the water adds goes through `fx::emit`.
// `bump`, `water_surface` and `foam_surface` use screen derivatives: fragment shaders only.

import z3d_engine::vfx::fx;

// The sun and sky in the original's units, from the engine's (calibrated against the arena: a
// 6000 lux sun reads as the original's 9.7, the default ambient as its sky).
const SUN_K: f32 = 16.0;
const SKY_K: f32 = 2.4;

struct WaterLook {
    absorption: vec3<f32>,
    roughness: f32,
    scatter: vec3<f32>,
    refraction: f32,
    emission: vec3<f32>,
    aeration: f32,
    // thin foam: the water showing through the bubbles
    foam_tint: vec3<f32>,
    // crest SSS
    sss: f32,
    // dense whitewater albedo
    foam_color: vec3<f32>,
    // 1/m: bubbles and sand
    turbidity: f32,
}

// The look from a shape's params (see `water::look_params`).
fn look_at(base: u32) -> WaterLook {
    let a = fx::fx.params[base];
    let b = fx::fx.params[base + 1u];
    let c = fx::fx.params[base + 2u];
    let d = fx::fx.params[base + 3u];
    let e = fx::fx.params[base + 4u];
    return WaterLook(a.xyz, a.w, b.xyz, b.w, c.xyz, c.w, d.xyz, d.w, e.xyz, e.w);
}

fn sun_dir() -> vec3<f32> {
    return fx::fx.sun_dir.xyz;
}

fn sun_color() -> vec3<f32> {
    return fx::fx.sun_color.rgb * SUN_K;
}

// The sky along r: ambient above, darker below, the sun's lobe for sharp reflections (a stand-in
// for the original's sky cube).
fn env(r: vec3<f32>, roughness: f32) -> vec3<f32> {
    let up = clamp(r.y * 0.5 + 0.5, 0.0, 1.0);
    let sky = fx::fx.ambient.rgb * SKY_K * mix(0.3, 1.5, up);
    let sharp = pow(max(1.0 - roughness, 0.0), 2.0);
    let lobe = pow(max(dot(r, sun_dir()), 0.0), mix(8.0, 1200.0, sharp));
    return sky + sun_color() * lobe * mix(0.02, 1.5, sharp);
}

fn sky_up() -> vec3<f32> {
    return env(vec3<f32>(0.0, 1.0, 0.0), 1.0);
}

// A bump from a height field h (m) by screen derivatives (Mikkelsen 2010, surface gradient).
fn bump(pw: vec3<f32>, n: vec3<f32>, h: f32) -> vec3<f32> {
    let dpx = dpdx(pw);
    let dpy = dpdy(pw);
    let r1 = cross(dpy, n);
    let r2 = cross(n, dpx);
    let det = dot(dpx, r1);
    let grad = sign(det) * (dpdx(h) * r1 + dpdy(h) * r2);
    let out = abs(det) * n - grad;
    if (dot(out, out) < 1e-12) {
        return n;
    }
    return normalize(out);
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// refr: the scene behind (scene light); dep: metres of water on the view ray; hs: crest height
// driving the SSS (m); lip: thin breaking lip glow 0..1; rough: base roughness. Returns scene light.
fn water_surface(pw: vec3<f32>, n: vec3<f32>, v: vec3<f32>, refr: vec3<f32>, dep: f32, hs: f32, lip: f32, rough: f32, l: WaterLook) -> vec3<f32> {
    let nov = max(dot(n, v), 1e-4);
    let nol = dot(n, sun_dir());
    let nl = max(nol, 0.0);
    // geometric specular AA (Kaplanyan): the normal changing across the pixel widens the lobe
    let dndx = dpdx(n);
    let dndy = dpdy(n);
    let geo_var = min(0.25 * (dot(dndx, dndx) + dot(dndy, dndy)), 0.18);
    let alpha = sqrt(rough * rough + geo_var);
    let t = exp(-(l.absorption + l.turbidity) * dep);
    let sun = sun_color();
    let back = clamp(dot(sun_dir(), -v), 0.0, 1.0);
    let inscatter = l.scatter * (sky_up() + sun * max(sun_dir().y, 0.0));
    let k1 = l.sss * hs * pow(back, 4.0) * pow(0.5 - 0.5 * nol, 3.0);
    let k2 = 0.06 * nov * nov;
    let sun_w = mix(sun, vec3<f32>(luma(sun)), 0.8);
    var sss = (k1 + k2) * l.scatter * sun_w + 0.05 * nl * l.scatter * sun;
    sss += lip * sun_w * exp(-l.absorption * 2.0) * 0.06 * (0.3 + 2.5 * pow(back, 3.0));
    let body = refr * t + fx::emit((inscatter + sss) * (1.0 - t));
    let f90 = max(1.0 - 0.7 * sqrt(alpha), 0.02);
    let f = 0.02 + (f90 - 0.02) * pow(1.0 - nov, 5.0);
    let refl = fx::emit(env(reflect(-v, n), sqrt(alpha)));
    // the sun: GGX, alpha floored so it acts as a small area light
    let a_s = max(alpha, 0.015);
    let a2 = a_s * a_s;
    let hv = normalize(sun_dir() + v);
    let noh = max(dot(n, hv), 0.0);
    let dd = noh * noh * (a2 - 1.0) + 1.0;
    let d = a2 / (fx::PI * dd * dd);
    let vis = 0.5 / (nl * sqrt(nov * nov * (1.0 - a2) + a2) + nov * sqrt(nl * nl * (1.0 - a2) + a2) + 1e-5);
    let fs = 0.02 + 0.98 * pow(1.0 - max(dot(v, hv), 0.0), 5.0);
    return mix(body, refl, f) + fx::emit(sun * (fx::PI * d * vis * fs * nl));
}

// Ultra Water's shore foam: lace (high where bubbles gather on cell borders) and billow height, its
// foam texture riding a flow (p in metres on the surface, vel its drift in m/s) with two phases
// crossfaded every half period. Returns (lace, billow height).
fn foam_pattern(p: vec2<f32>, vel: vec2<f32>) -> vec2<f32> {
    let ft = 2.5;
    let f0 = fract(fx::time() / ft);
    let f1 = fract(fx::time() / ft + 0.5);
    let wb = abs(2.0 * f0 - 1.0);
    let b0 = textureSampleLevel(fx::shape_texture, fx::shape_sampler, (p - vel * (f0 * ft)) * 0.15, 0.0);
    let b1 = textureSampleLevel(fx::shape_texture, fx::shape_sampler, (p - vel * (f1 * ft)) * 0.15 + 0.43, 0.0);
    let b2 = textureSampleLevel(fx::shape_texture, fx::shape_sampler, (p - vel * (f0 * ft)) * 0.55 + 0.21, 0.0);
    let b3 = textureSampleLevel(fx::shape_texture, fx::shape_sampler, p * 0.023 + 0.5, 0.0);
    let fh = mix(b0.g, b1.g, wb);
    let pat = mix(b0.r, b1.r, wb) * 0.3 + (b2.r + b2.g - 1.0) * 0.2 * (1.0 - wb) + fh * 0.45 + b3.r * 0.25;
    return vec2<f32>(pat, fh);
}

fn ss(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// Whitewater over the water colour (scene light): dens 0..1+, pat the lace (high = bubbles gather),
// fh billow height 0..1, view_z the fragment's distance. rgb: the colour; a: how much is foam.
fn foam_surface(col: vec3<f32>, pw: vec3<f32>, n: vec3<f32>, v: vec3<f32>, dens: f32, pat_in: f32, fh_in: f32, view_z: f32, l: WaterLook) -> vec4<f32> {
    var pat = pat_in;
    var fh = fh_in;
    let churn = ss(1.0, 1.4, dens) * (1.0 - ss(10.0, 18.0, view_z));
    let near_k = max(1.0 - ss(0.004, 0.014, length(fwidth(pw))), churn) * ss(0.6, 1.0, dens);
    if (near_k > 0.0) {
        let q = pw + vec3<f32>(0.0, -0.4 * fx::time(), 0.0);
        var froth = fx::noise3(q * 0.33) * 0.3 + fx::noise3(q * 1.1 + 0.37) * 0.4 + fx::noise3(q * 3.7 + 0.71) * 0.3;
        froth = clamp((froth - 0.5) * 1.8 + 0.5, 0.0, 1.0);
        fh = mix(fh, froth, near_k);
        pat = mix(pat, 0.4 + 0.5 * froth, near_k);
    }
    let cover = ss(1.05 - dens, 1.3 - dens, pat) * sqrt(clamp(dens, 0.0, 1.0));
    if (cover <= 0.0) {
        return vec4<f32>(col, 0.0);
    }
    let f_n = bump(pw, n, fh * (0.03 + 0.05 * min(dens, 1.0)) * (1.0 - near_k));
    let fl = dot(f_n, sun_dir());
    let ao = mix(mix(0.45, 1.0, ss(0.15, 0.75, fh)), mix(0.55, 1.0, ss(0.15, 0.85, fh)), near_k);
    let solid = ss(0.2, 0.9, dens * (0.55 + 0.7 * fh));
    let alb = mix(l.foam_tint, l.foam_color, max(solid, ss(0.3, 0.9, pat) * 0.6));
    let back = clamp(dot(sun_dir(), -v), 0.0, 1.0);
    let sl = clamp(fl * mix(0.75, 0.6, solid) + mix(0.25, 0.3, solid), 0.0, 1.0);
    var lit = sun_color() * (0.08 + 0.92 * sl * sl) * ao * ao + mix(env(f_n, 1.0), sky_up(), 0.5) * 1.6 * mix(ao, 1.0, 0.4);
    lit += sun_color() * pow(back, 3.0) * (0.4 * (1.0 - solid) + 0.35 * solid * pow(1.0 - max(dot(n, v), 0.0), 2.0));
    lit = mix(vec3<f32>(luma(lit)), lit, mix(0.4, 1.0, ao));
    let c = mix(col, fx::emit(0.85 * alb * lit), cover * mix(0.8, 1.0, max(solid, near_k)));
    return vec4<f32>(c, cover);
}
