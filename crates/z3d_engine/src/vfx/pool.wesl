// The effect particle pool's two looks. Glow: additive quads stretched from the particle back
// along its motion, never thinner than 1.5 pixels (they keep their energy when clamped, so far
// sparks don't vanish). Media: soft lit puffs, a ball's thickness eaten away by noise.

import bevy_pbr::render::mesh_view_bindings::view;

struct Look {
    // x: 0 glow, 1 media.
    mode: vec4<f32>,
    // xyz: the sun's direction (towards it, world); w: unused.
    sun_dir: vec4<f32>,
    // rgb: the sun's colour times its strength.
    sun_color: vec4<f32>,
    // rgb: ambient light.
    ambient: vec4<f32>,
    // x: glowing effects' brightness (nits per unit).
    gain: vec4<f32>,
    // Effect lights, three vec4s each: pos and range, colour times intensity and whether a line,
    // the line's other end.
    lights: array<vec4<f32>, 24>,
    // x: how many.
    light_count: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> look: Look;
// The baked noise (the original's 3D Perlin-Worley fbm, repeating, one unit across).
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var noise_texture: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var noise_sampler: sampler;

fn noise3(p: vec3<f32>) -> f32 {
    return textureSampleLevel(noise_texture, noise_sampler, p, 0.0).r;
}

// Lit effects in the original's units (calibrated against Ultra Elements with emission): its sun
// is 9.7 units where our 6000 lux sun gives sun_color 0.6, its sky about 2.4 times our ambient,
// and a unit of its light is NITS_PER_UNIT nits here, as emission is.
const SUN_UNITS: f32 = 16.17;
const SKY_UNITS: f32 = 2.4;
const LIT_NITS: f32 = 370.0;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) tail: vec3<f32>,
    @location(2) corner: vec2<f32>,
    @location(3) color: vec4<f32>,
    // size, emissive, seed, density
    @location(4) data: vec4<f32>,
    // erosion, light response, smoke (flames turning to smoke), soot albedo
    @location(5) data2: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) data: vec4<f32>,
    @location(3) data2: vec4<f32>,
    // glow: share of the quad that's the streak (not the caps). media: unused.
    @location(4) soft: f32,
    // media: world position and the sun in view space.
    @location(5) world: vec3<f32>,
    @location(6) sun_view: vec3<f32>,
    // media: the effect lights' in-scatter at the puff (the original's units).
    @location(7) scatter: vec3<f32>,
}

// The original's light falloff: a smooth window at its range over the inverse square.
fn light_falloff(d: f32, range: f32) -> f32 {
    var x = d / range;
    x *= x;
    x *= x;
    let w = clamp(1.0 - x, 0.0, 1.0);
    return w * w / (d * d + 1.0);
}

// The effect lights' in-scatter at p towards the camera (the original's spellLightScatter).
fn light_scatter(p: vec3<f32>, g: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let v = normalize(view.world_position - p);
    let n = i32(look.light_count.x);
    for (var i = 0; i < 8; i++) {
        if (i >= n) {
            break;
        }
        let a = look.lights[i * 3];
        let b = look.lights[i * 3 + 1];
        var lp = a.xyz;
        if (b.w > 0.5) {
            let e = look.lights[i * 3 + 2].xyz;
            let ab = e - a.xyz;
            let t = clamp(dot(p - a.xyz, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
            lp = a.xyz + ab * t;
        }
        let d = lp - p;
        let dist = length(d);
        let l = d / max(dist, 1e-4);
        let mu = dot(l, -v);
        let g2 = g * g;
        let phase = (1.0 - g2) / pow(max(1.0 + g2 - 2.0 * g * mu, 1e-4), 1.5);
        sum += b.rgb * light_falloff(dist, a.w) * phase;
    }
    return sum;
}

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let size = v.data.x;
    let head = (view.view_from_world * vec4<f32>(v.position, 1.0)).xyz;
    let view_z = max(-head.z, 0.05);
    let px_world = 2.0 * view_z / (view.clip_from_view[1][1] * view.viewport.w);
    out.uv = v.corner;
    out.data = v.data;
    out.data2 = v.data2;
    out.world = v.position;
    out.scatter = vec3<f32>(0.0);
    if (look.mode.x >= 0.5 && v.data2.y > 0.0) {
        out.scatter = light_scatter(v.position, 0.35) * v.data2.y;
    }
    out.soft = 0.0;
    if (look.mode.x < 0.5) {
        // Glow: from head (x = -1) to tail (x = +1), with round caps half a width long.
        var tail = (view.view_from_world * vec4<f32>(v.position + v.tail, 1.0)).xyz;
        // A tail reaching behind the camera would project to infinity: clip it just in front.
        if (tail.z > -0.05 && head.z < -0.05) {
            tail = mix(head, tail, (head.z + 0.05) / (head.z - tail.z));
        } else if (head.z >= -0.05) {
            tail = head;
        }
        let w = max(size, 1.5 * px_world);
        let aa = size / max(w, 1e-6);
        let axis = tail.xy - head.xy;
        let len = length(axis);
        var dir = vec2<f32>(1.0, 0.0);
        if (len > 1e-4) {
            dir = axis / len;
        }
        let perp = vec2<f32>(-dir.y, dir.x);
        let along = (v.corner.x * 0.5 + 0.5);
        var p = mix(head, tail, along);
        p = vec3<f32>(p.xy + dir * v.corner.x * w * 0.5 + perp * v.corner.y * w * 0.5, p.z);
        out.soft = len / (len + w);
        // Stretched streaks spread the same energy over a longer quad.
        // (and sparks right at the lens fade out instead of filling the frame)
        let near = clamp((view_z - 0.25) / 0.5, 0.0, 1.0);
        out.color = vec4<f32>(v.color.rgb * v.data.y * v.color.a * aa * (2.0 * w / (len + 2.0 * w)) * near * near * (3.0 - 2.0 * near), 1.0);
        out.clip = view.clip_from_view * vec4<f32>(p, 1.0);
    } else {
        // Media: a camera-facing disc as big as the puff.
        let radius = max(size * 0.5, 1.0 * px_world);
        let p = head + vec3<f32>(v.corner * radius, 0.0);
        out.color = v.color;
        out.sun_view = normalize((view.view_from_world * vec4<f32>(look.sun_dir.xyz, 0.0)).xyz);
        out.clip = view.clip_from_view * vec4<f32>(p, 1.0);
    }
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    if (look.mode.x < 0.5) {
        // A capsule's falloff, brighter at the head.
        let x = in.uv.x * 0.5 + 0.5;
        let ends = 1.0 - in.soft;
        var dx = 0.0;
        if (x < ends * 0.5) {
            dx = (ends * 0.5 - x) / max(ends * 0.5, 1e-3);
        } else if (x > 1.0 - ends * 0.5) {
            dx = (x - 1.0 + ends * 0.5) / max(ends * 0.5, 1e-3);
        }
        let d2 = dx * dx + in.uv.y * in.uv.y;
        let core = exp(-d2 * 4.0);
        let tail_fade = mix(1.0, 0.35, x);
        return vec4<f32>(in.color.rgb * core * tail_fade * look.gain.x * view.exposure, 0.0);
    }
    let r2 = dot(in.uv, in.uv);
    if (r2 >= 1.0 || in.color.a <= 0.001) {
        discard;
    }
    let size = in.data.x;
    let emissive = in.data.y;
    let seed = in.data.z;
    let density = in.data.w;
    let erosion = in.data2.x;
    let radius = size * 0.5;
    let thick = 2.0 * sqrt(1.0 - r2) * radius;
    // Lumpy, as the original: the baked noise at the puff's place (riding with it) eats the
    // edge away, a finer octave rags it. (A plain value noise here sits near 0.5 and leaves round
    // blobs: the thresholds below are for the stretched Perlin-Worley's whole range.)
    let nq = in.world * 0.35 + seed;
    let n = noise3(nq + vec3<f32>(in.uv * 0.42, 0.0)) * 0.72 + noise3(nq * 2.7 + vec3<f32>(in.uv * 1.1, 0.0)) * 0.28;
    let er = smoothstep(erosion, erosion + 0.35, n * (1.15 - r2 * 0.6));
    let billow = smoothstep(0.22, 0.62, n);
    var a = (1.0 - exp(-density * thick * (0.35 + 0.65 * billow))) * er * in.color.a;
    // Shading, as the original's media: a dense puff is a lit sphere with a dark side, a dark
    // core against the sun and billows that shadow each other; thin wisps scatter evenly. The
    // sun scatters forward (Henyey-Greenstein, g = 0.35), so dust and smoke glow against it.
    let normal = vec3<f32>(in.uv, sqrt(1.0 - r2));
    let up_view = normalize((view.view_from_world * vec4<f32>(0.0, 1.0, 0.0, 0.0)).xyz);
    let dense = 1.0 - exp(-density * radius * 2.0);
    let ns = noise3(nq + vec3<f32>((in.uv + in.sun_view.xy * 0.3) * 0.42, 0.0));
    let self_shadow = clamp(0.5 + (n - ns) * 4.5, 0.0, 1.0);
    let lam = clamp((dot(normal, in.sun_view) + 0.35) / 1.35, 0.0, 1.0);
    let through = exp(-density * thick);
    let sun_shade = mix(through, lam, clamp(in.sun_view.z * 0.5 + 0.5, 0.0, 1.0)) * mix(1.0, self_shadow, 0.85) * 2.2;
    let amb_shade = (0.65 + 0.35 * dot(normal, up_view)) * (0.5 + 0.5 * sqrt(r2)) * 1.7;
    let smoke = in.data2.z;
    let flame = smoke > 0.0;
    // Flames glow; what scatters light is their soot (grey, data2.w), never their own colour.
    var albedo = in.color.rgb;
    if (flame) {
        albedo = vec3<f32>(in.data2.w);
    }
    let g = 0.35;
    let mu = dot(look.sun_dir.xyz, normalize(in.world - view.world_position));
    let phase = (1.0 - g * g) * 0.6 / pow(max(1.0 + g * g - 2.0 * g * mu, 1e-4), 1.5);
    let sun_light = albedo * look.sun_color.rgb * SUN_UNITS * phase;
    // The sky, and what the effect lights scatter (an acid pool tints its haze green, a fire lights
    // its smoke), as the original's ambient term.
    let sky_light = albedo * (look.ambient.rgb * SKY_UNITS * 1.4 + in.scatter);
    let lit = (sun_light * mix(1.0, sun_shade, dense) + sky_light * mix(1.0, amb_shade, dense)) * LIT_NITS * view.exposure;
    // A pure emitter is mostly glow, little occlusion; its coverage grows as it turns to smoke.
    if (flame) {
        a = a * (0.25 + 0.75 * smoke);
    }
    // Fire is hottest deep in a billow: thin edges and gaps run redder and much dimmer.
    let core = billow * (1.0 - r2);
    let heat = mix(vec3<f32>(0.5, 0.2, 0.08), vec3<f32>(1.5, 1.35, 1.2), core * core);
    let glow = in.color.rgb * heat * emissive * a * 2.0 * look.gain.x * view.exposure;
    let rgb = lit * a + glow;
    return vec4<f32>(rgb, a);
}
