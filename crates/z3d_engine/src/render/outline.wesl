// z3d's outlines: lines where the depth jumps (an object's edge against what's behind it) or
// the surface turns sharply (a cube's edges), drawn over the lit picture.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

@group(0) @binding(0) var screen_texture: texture_2d<f32>;
@group(0) @binding(1) var screen_sampler: sampler;
@group(0) @binding(2) var depth_texture: texture_depth_2d;
@group(0) @binding(3) var normal_texture: texture_2d<f32>;

struct Outline {
    // Linear colour; alpha is how strongly the line covers the picture.
    color: vec4<f32>,
    // x: width in pixels; y: 1 for a perspective camera, 0 for orthographic;
    // z: the depth jump that's an edge; w: the turn of the surface that's an edge.
    params: vec4<f32>,
}

@group(0) @binding(4) var<uniform> outline: Outline;

fn depth_at(p: vec2<i32>, size: vec2<i32>) -> f32 {
    return textureLoad(depth_texture, clamp(p, vec2<i32>(0), size - 1), 0);
}

fn normal_at(p: vec2<i32>, size: vec2<i32>) -> vec3<f32> {
    return textureLoad(normal_texture, clamp(p, vec2<i32>(0), size - 1), 0).xyz * 2.0 - 1.0;
}

// How much farther `far` is than `near`, as a share of the distance (0 when it isn't farther).
// Depth is reversed: 1 at the near plane, 0 at the far plane (the sky).
fn farther_by(near: f32, far: f32) -> f32 {
    if (far >= near) {
        return 0.0;
    }
    if (outline.params.y > 0.5) {
        // Perspective: the distance is the near plane's divided by depth.
        return near / max(far, 1e-7) - 1.0;
    }
    // Orthographic: depth is linear in distance.
    return (near - far) * 100.0;
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(screen_texture, screen_sampler, in.uv);
    let size = vec2<i32>(textureDimensions(depth_texture));
    let here = vec2<i32>(in.uv * vec2<f32>(size));
    let width = max(i32(round(outline.params.x)), 1);
    let depth = depth_at(here, size);
    if (depth <= 0.0) {
        // The sky: nothing to outline.
        return color;
    }
    let normal = normal_at(here, size);

    var edge = 0.0;
    let around = array<vec2<i32>, 4>(
        vec2<i32>(width, 0),
        vec2<i32>(-width, 0),
        vec2<i32>(0, width),
        vec2<i32>(0, -width),
    );
    for (var i = 0; i < 4; i++) {
        let there = here + around[i];
        let depth_there = depth_at(there, size);
        // The nearer side of a depth jump draws the line, so it's `width` thick.
        if (farther_by(depth, depth_there) > outline.params.z) {
            edge = 1.0;
        }
        // A sharp turn of the surface: only towards two sides, so it's `width` thick too.
        if (i % 2 == 0 && depth_there > 0.0 && 1.0 - dot(normal, normal_at(there, size)) > outline.params.w) {
            edge = 1.0;
        }
    }
    return vec4<f32>(mix(color.rgb, outline.color.rgb, edge * outline.color.a), color.a);
}
