// What every effect shape's shader shares (`z3d_engine::vfx::fx`): its uniforms, the baked noise
// (a 3D noise texture, a 3D curl texture and a blackbody table), hashes, and turning an effect's
// brightness into the scene's light. Shapes draw with Bevy's mesh vertex shader unless they bring
// their own; fragment shaders import `bevy_pbr::render::forward_io::VertexOutput`.
//
// Sampling contract (the same as Ultra Elements', whose spells these come from): the noise
// textures repeat, one unit across; noise3 is a Perlin-Worley fbm in 0..1, worley3 an inverted
// Worley fbm, curl3 a divergence-free field around -1..1, blackbody(kelvin) a colour with Y = 1.

import bevy_pbr::render::mesh_view_bindings::view;

struct Fx {
    // A shape's own numbers: what each shader reads from them is up to it.
    params: array<vec4<f32>, 16>,
    // x: seconds (wraps at an hour), y: glowing effects' brightness (nits per unit),
    // z: the shape's opacity, w: the height of the floor it stands on.
    globals: vec4<f32>,
    // xyz: towards the sun (world).
    sun_dir: vec4<f32>,
    // rgb: the sun's colour times its strength.
    sun_color: vec4<f32>,
    // rgb: ambient light.
    ambient: vec4<f32>,
    // More of a shape's own numbers, for shaders with many.
    more: array<vec4<f32>, 64>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> fx: Fx;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var noise_texture: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var noise_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var curl_texture: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var blackbody_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var blackbody_sampler: sampler;
// The shape's own texture (white if it has none).
@group(constants::MATERIAL_BIND_GROUP) @binding(6) var shape_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(7) var shape_sampler: sampler;
// A second texture of its own (white if it has none).
@group(constants::MATERIAL_BIND_GROUP) @binding(8) var shape_texture2: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(9) var shape_sampler2: sampler;

const PI: f32 = 3.14159265359;

fn param(i: u32) -> vec4<f32> {
    return fx.params[i];
}

fn more(i: u32) -> vec4<f32> {
    return fx.more[i];
}

// The height of the floor the shape stands on (`FxShape::floor`).
fn floor_height() -> f32 {
    return fx.globals.w;
}

fn time() -> f32 {
    return fx.globals.x;
}

// Lit effects (smoke, dust, gas, liquids) in the original's units: its sun is 9.7 units where our
// 6000 lux sun gives sun_color 0.6, its sky about 2.4 times our ambient, and a unit of its light
// is NITS_PER_UNIT nits here, as emission is (calibrated against Ultra Elements).
const SUN_UNITS: f32 = 16.17;
const SKY_UNITS: f32 = 2.4;
const LIT_NITS: f32 = 370.0;

// The sun's colour and strength in the original's units.
fn sun_light() -> vec3<f32> {
    return fx.sun_color.rgb * SUN_UNITS;
}

// The sky's (ambient) light in the original's units.
fn sky_light() -> vec3<f32> {
    return fx.ambient.rgb * SKY_UNITS;
}

// Light scattered by an effect, in the original's units, as light in the scene (not scaled by
// the effects' brightness setting, which is for what glows).
fn lit(c: vec3<f32>) -> vec3<f32> {
    return c * LIT_NITS * view.exposure;
}

// An effect's colour in the original's units, as light in the scene: times the brightness and
// the camera's exposure (so flashes and exposure reach it like lit surfaces).
fn emit(c: vec3<f32>) -> vec3<f32> {
    return c * fx.globals.y * view.exposure;
}

// Hash without Sine (Dave Hoskins, MIT).
fn hash11(q: f32) -> f32 {
    var p = fract(q * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}
fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}
fn hash21(p: f32) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.xx + p3.yz) * p3.zy);
}
fn hash31(p: f32) -> vec3<f32> {
    var p3 = fract(vec3<f32>(p) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.xxy + p3.yzz) * p3.zyx);
}
fn hash33(q: vec3<f32>) -> vec3<f32> {
    var p3 = fract(q * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yxz + 33.33);
    return fract((p3.xxy + p3.yxx) * p3.zyx);
}
fn hash41(p: f32) -> vec4<f32> {
    var p4 = fract(vec4<f32>(p) * vec4<f32>(0.1031, 0.1030, 0.0973, 0.1099));
    p4 += dot(p4, p4.wzxy + 33.33);
    return fract((p4.xxyz + p4.yzzw) * p4.zywx);
}

fn random_in_sphere(r: vec3<f32>) -> vec3<f32> {
    let z = r.x * 2.0 - 1.0;
    let a = r.y * 2.0 * PI;
    let s = sqrt(1.0 - z * z);
    return vec3<f32>(s * cos(a), z, s * sin(a)) * pow(r.z, 1.0 / 3.0);
}
fn random_on_sphere(r: vec2<f32>) -> vec3<f32> {
    let z = r.x * 2.0 - 1.0;
    let a = r.y * 2.0 * PI;
    let s = sqrt(1.0 - z * z);
    return vec3<f32>(s * cos(a), z, s * sin(a));
}
// An orthonormal basis whose third column is n.
fn basis_from(n: vec3<f32>) -> mat3x3<f32> {
    var t = vec3<f32>(1.0, 0.0, 0.0);
    if (abs(n.y) < 0.99) {
        t = normalize(cross(n, vec3<f32>(0.0, 1.0, 0.0)));
    }
    return mat3x3<f32>(t, cross(t, n), n);
}
// Henyey-Greenstein phase.
fn hg_phase(mu: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (4.0 * PI * pow(1.0 + g2 - 2.0 * g * mu, 1.5));
}

fn noise3v(p: vec3<f32>) -> vec4<f32> {
    return textureSampleLevel(noise_texture, noise_sampler, p, 0.0);
}
fn noise3(p: vec3<f32>) -> f32 {
    return textureSampleLevel(noise_texture, noise_sampler, p, 0.0).r;
}
fn worley3(p: vec3<f32>) -> f32 {
    return textureSampleLevel(noise_texture, noise_sampler, p, 0.0).g;
}
fn curl3(p: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(curl_texture, noise_sampler, p, 0.0).rgb * 2.0 - 1.0;
}
fn fbm3(p: vec3<f32>) -> f32 {
    return noise3(p) * 0.7 + noise3(p * 2.63 + 0.37) * 0.3;
}
// A blackbody's colour at `kelvin` (500 K to 20 000 K), linear, with luminance 1.
fn blackbody(kelvin: f32) -> vec3<f32> {
    let u = clamp(log(kelvin / 500.0) / log(40.0), 0.0, 1.0);
    return textureSampleLevel(blackbody_texture, blackbody_sampler, vec2<f32>(u, 0.5), 0.0).rgb;
}

fn texture_at(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(shape_texture, shape_sampler, uv);
}

fn texture2_at(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(shape_texture2, shape_sampler2, uv);
}

// The camera's position in the world.
fn camera_position() -> vec3<f32> {
    return view.world_position;
}

// The scene's depth behind a fragment, as a distance along the view (for soft edges against
// surfaces). `clip` is the fragment's @builtin(position).
fn linear_depth(ndc_depth: f32) -> f32 {
    // Bevy's reversed infinite-far projection: view depth = near / ndc.
    return view.clip_from_view[3][2] / max(ndc_depth, 1e-7);
}
