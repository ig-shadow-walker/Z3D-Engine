// Trail ribbons, the heat shimmer: a derivative-of-gaussian profile across the strip, so the
// centreline acts as a cylindrical lens pushing the scene outwards. Drawn with trail_glow.wesl's
// vertex stage.

import z3d_engine::vfx::ribbon::{refract_scene, refract_coverage};

struct TrailOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) dist: vec2<f32>,
}

@fragment
fn fragment(o: TrailOut) -> @location(0) vec4<f32> {
    let v = o.uv.y;
    let offset = o.dist * (v * exp(-3.0 * v * v) * 2.33);
    return refract_scene(o.clip, offset, refract_coverage(offset));
}
