// An analytic ribbon's default look: a soft added core in its colour (Ultra Elements'
// DEFAULT_SHADE).

import z3d_engine::vfx::fx::emit;
import z3d_engine::vfx::ribbon::RibbonOut;

@fragment
fn fragment(r: RibbonOut) -> @location(0) vec4<f32> {
    let v = 1.0 - r.uv.y * r.uv.y;
    return vec4<f32>(emit(r.color * v * v * r.aa), 1.0);
}
