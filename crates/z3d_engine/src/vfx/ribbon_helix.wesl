// A sample analytic ribbon path: a helix rising from p0.xyz (p0.w: phase), radius p1.x, height
// p1.y, turns p1.z, width p1.w. The pattern every spell's ribbon path follows (see ribbon.wesl).

import z3d_engine::vfx::fx::time;
import z3d_engine::vfx::ribbon::{RibbonVertex, RibbonOut, place, path_step};

fn path(t: f32, v: RibbonVertex) -> vec4<f32> {
    let a = t * v.p1.z * 6.2832 + v.p0.w + time() * 2.0;
    let p = v.p0.xyz + vec3<f32>(cos(a) * v.p1.x, t * v.p1.y, sin(a) * v.p1.x);
    return vec4<f32>(p, v.p1.w * (1.0 - t));
}

@vertex
fn vertex(v: RibbonVertex) -> RibbonOut {
    let t = v.uv.x;
    let h = path_step();
    let c = path(t, v);
    return place(v, c.xyz, path(min(t + h, 1.0), v).xyz - path(max(t - h, 0.0), v).xyz, c.w);
}
