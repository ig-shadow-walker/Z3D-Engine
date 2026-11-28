// Reading the ground field (`z3d_engine::vfx::ground_field`) from an effect shape's shader. The
// field is one RGBA16F texture n texels wide and 2n tall: the top half is A (heat, char, wet,
// frost), the bottom half B (crack, acid, corruption, glow). Give a shape `GroundField::texture()`
// as its texture and the field's rect and size, then sample with these uvs (they stay on texel
// centres, so the halves never bleed into each other).
//
// Values: heat 0..2, char/wet/acid 0..1, frost 0..4, crack and corruption 0..4 and glow 0..8
// (above 1: potential, how far a front can still spread). Shaders mostly clamp them to 0..1.

// The field uv (0..1 over its rect) of world xz; rect = (min x, min z, size, 1 / size).
fn ground_uv(xz: vec2<f32>, rect: vec4<f32>) -> vec2<f32> {
    return (xz - rect.xy) * rect.w;
}

// Where to sample A for field uv `uv` (n: texels across).
fn field_uv_a(uv: vec2<f32>, n: f32) -> vec2<f32> {
    let c = clamp(uv, vec2<f32>(0.5 / n), vec2<f32>(1.0 - 0.5 / n));
    return vec2<f32>(c.x, c.y * 0.5);
}

// Where to sample B for field uv `uv`.
fn field_uv_b(uv: vec2<f32>, n: f32) -> vec2<f32> {
    let c = clamp(uv, vec2<f32>(0.5 / n), vec2<f32>(1.0 - 0.5 / n));
    return vec2<f32>(c.x, 0.5 + c.y * 0.5);
}
