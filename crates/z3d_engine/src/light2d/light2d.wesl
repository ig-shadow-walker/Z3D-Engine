// z3d's 2D lighting, in three passes over a 2D camera's picture:
// 1. `field`: how far each point of the light map is from the nearest shadow-casting shape.
// 2. `light`: each point's light: the ambient, plus each light's, dimmed by distance, its cone,
//    the shapes between (marched across the field, softly), and normal maps.
// 3. `blend`: the picture times its light, plus what glows.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct Light {
    // xy: where; z: height (for normal maps); w: radius.
    position: vec4<f32>,
    // rgb: colour × intensity; w: falloff.
    color: vec4<f32>,
    // xy: direction; z: cosine of the cone's inner edge; w: of its outer edge (-2: all round).
    cone: vec4<f32>,
    // x: casts shadows; y: softness.
    flags: vec4<f32>,
}

struct Occluder {
    // x: kind (0 box, 1 circle, 2 capsule); yz: centre (or a capsule's start); w: rotation.
    a: vec4<f32>,
    // box: half size xy; circle: radius x; capsule: end xy, radius z.
    b: vec4<f32>,
}

struct Lighting {
    clip_from_world: mat4x4<f32>,
    world_from_clip: mat4x4<f32>,
    ambient: vec4<f32>,
    // x: lights, y: occluders, z: mode (0 lit, 1 the light map alone), w: has normal maps.
    params: vec4<f32>,
    lights: array<Light, 64>,
    occluders: array<Occluder, 256>,
}

@group(0) @binding(0) var<uniform> lighting: Lighting;

fn world_at(uv: vec2<f32>) -> vec2<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    let w = lighting.world_from_clip * ndc;
    return w.xy / w.w;
}

fn uv_at(world: vec2<f32>) -> vec2<f32> {
    let c = lighting.clip_from_world * vec4<f32>(world, 0.0, 1.0);
    let ndc = c.xy / c.w;
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

fn rotate(p: vec2<f32>, angle: f32) -> vec2<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec2<f32>(c * p.x + s * p.y, -s * p.x + c * p.y);
}

// The signed distance from a point to the nearest shape (inside: negative).
fn field_at(p: vec2<f32>) -> f32 {
    var d = 1e9;
    let n = i32(lighting.params.y);
    for (var i = 0; i < 256; i++) {
        if i >= n { break; }
        let o = lighting.occluders[i];
        let kind = o.a.x;
        if kind < 0.5 {
            let q = abs(rotate(p - o.a.yz, o.a.w)) - o.b.xy;
            d = min(d, length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0));
        } else if kind < 1.5 {
            d = min(d, length(p - o.a.yz) - o.b.x);
        } else {
            let pa = p - o.a.yz;
            let ba = o.b.xy - o.a.yz;
            let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
            d = min(d, length(pa - ba * h) - o.b.z);
        }
    }
    return d;
}

@fragment
fn field(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(field_at(world_at(in.uv)), 0.0, 0.0, 1.0);
}

@group(0) @binding(1) var field_texture: texture_2d<f32>;
@group(0) @binding(2) var linear: sampler;
@group(0) @binding(3) var normal_texture: texture_2d<f32>;

fn field_sample(p: vec2<f32>) -> f32 {
    let uv = uv_at(p);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        // Off the map: the shapes there, worked out.
        return field_at(p);
    }
    return textureSampleLevel(field_texture, linear, uv, 0.0).x;
}

// How much of a light reaches `p` past the shapes between: 1 lit, 0 in shadow, softly between.
fn shadow(p: vec2<f32>, light: vec2<f32>, softness: f32) -> f32 {
    let to_light = light - p;
    let distance = length(to_light);
    if distance < 1e-3 {
        return 1.0;
    }
    let dir = to_light / distance;
    let k = mix(64.0, 4.0, clamp(softness, 0.0, 1.0));
    // Start just off the point itself: a lit wall's own face isn't its shadow. A point inside a
    // shape (a character's own collider, a wall's top) first steps out of it towards the light:
    // that shape doesn't shade it, the others do.
    let here = field_sample(p);
    var t = max(here, 0.0) + 0.5;
    if here < 0.0 {
        for (var i = 0; i < 32; i++) {
            if t >= distance { break; }
            let d = field_sample(p + dir * t);
            if d >= 0.0 { break; }
            t += max(-d, 0.5);
        }
        t += 0.5;
    }
    var lit = 1.0;
    for (var i = 0; i < 48; i++) {
        if t >= distance { break; }
        let d = field_sample(p + dir * t);
        if d < 0.05 {
            return 0.0;
        }
        lit = min(lit, k * d / t);
        t += max(d, 0.5);
    }
    return clamp(lit, 0.0, 1.0);
}

@fragment
fn light(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let p = world_at(in.uv);
    var normal = vec3<f32>(0.0, 0.0, 1.0);
    var bump = 0.0;
    if lighting.params.w > 0.5 {
        let n = textureSampleLevel(normal_texture, linear, in.uv, 0.0);
        if n.a > 0.01 {
            normal = normalize(n.rgb / n.a * 2.0 - 1.0);
            bump = n.a;
        }
    }
    var total = lighting.ambient.rgb;
    let count = i32(lighting.params.x);
    for (var i = 0; i < 64; i++) {
        if i >= count { break; }
        let l = lighting.lights[i];
        let to_light = l.position.xy - p;
        let distance = length(to_light);
        let radius = l.position.w;
        if distance >= radius { continue; }
        var amount = pow(1.0 - clamp(distance / radius, 0.0, 1.0), l.color.w);
        if l.cone.w > -1.5 {
            let along = dot(-to_light / max(distance, 1e-4), l.cone.xy);
            amount *= smoothstep(l.cone.w, l.cone.z, along);
        }
        if amount <= 0.0 { continue; }
        // Shapes in the way.
        if l.flags.x > 0.5 {
            amount *= shadow(p, l.position.xy, l.flags.y);
        }
        // Normal maps: lit by how much they face the light, against a flat surface's (so a
        // flat part looks as an unmapped one does; edges facing the light are brighter).
        if bump > 0.0 {
            let dir = normalize(vec3<f32>(to_light, l.position.z));
            let shade = clamp(max(dot(normal, dir), 0.0) / max(dir.z, 0.25), 0.0, 2.0);
            amount *= mix(1.0, shade, bump);
        }
        total += l.color.rgb * amount;
    }
    return vec4<f32>(total, 1.0);
}

@group(0) @binding(1) var scene_texture: texture_2d<f32>;
@group(0) @binding(2) var light_texture: texture_2d<f32>;
@group(0) @binding(3) var glow_texture: texture_2d<f32>;
@group(0) @binding(4) var blend_sampler: sampler;

@fragment
fn blend(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let light = textureSampleLevel(light_texture, blend_sampler, in.uv, 0.0).rgb;
    if lighting.params.z > 0.5 {
        return vec4<f32>(light, 1.0);
    }
    let scene = textureSampleLevel(scene_texture, blend_sampler, in.uv, 0.0);
    let glow = textureSampleLevel(glow_texture, blend_sampler, in.uv, 0.0);
    return vec4<f32>(scene.rgb * light + glow.rgb, scene.a);
}
