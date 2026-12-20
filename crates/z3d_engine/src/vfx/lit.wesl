// Lighting a solid effect shape with the scene's own lights, shadows and environment
// (`z3d_engine::vfx::lit`): for effect shapes that are things (crystals, rock, metal, paper),
// where `emit` is for things that glow. A shape that should also cast shadows sets
// `ShapeDesc::shadows`.
//
//   var s = surface_new();
//   s.color = albedo; s.normal = n; s.roughness = 0.4;
//   return shade(s, in.world_position.xyz, in.position);

import bevy_pbr::render::pbr_types::{pbr_input_new, STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing, calculate_view};
import bevy_pbr::render::mesh_types::MESH_FLAGS_SHADOW_RECEIVER_BIT;
import z3d_engine::vfx::fx::fx;

struct Surface {
    // Its colour without light (linear).
    color: vec3<f32>,
    // 0..1; below 1 only with a blend that mixes (FxBlend::Blend or Premultiplied).
    alpha: f32,
    // World space, normalised.
    normal: vec3<f32>,
    roughness: f32,
    metallic: f32,
    // 0.5 is 4% reflectance (most things).
    reflectance: f32,
    // Its own glow, in effect units (as `emit` takes).
    emissive: vec3<f32>,
    // 0..1: how much ambient light reaches it.
    occlusion: f32,
}

fn surface_new() -> Surface {
    var s: Surface;
    s.color = vec3<f32>(0.8);
    s.alpha = 1.0;
    s.normal = vec3<f32>(0.0, 1.0, 0.0);
    s.roughness = 0.5;
    s.metallic = 0.0;
    s.reflectance = 0.5;
    s.emissive = vec3<f32>(0.0);
    s.occlusion = 1.0;
    return s;
}

// The surface under the scene's lights (with their shadows, the environment and fog), as the
// frame's colour. `frag_coord` is the fragment's position (`in.position`).
fn shade(s: Surface, world: vec3<f32>, frag_coord: vec4<f32>) -> vec4<f32> {
    var p = pbr_input_new();
    p.material.base_color = vec4<f32>(s.color, s.alpha);
    p.material.perceptual_roughness = clamp(s.roughness, 0.045, 1.0);
    p.material.metallic = clamp(s.metallic, 0.0, 1.0);
    p.material.reflectance = vec3<f32>(s.reflectance);
    // Bevy multiplies emissive by the exposure itself.
    p.material.emissive = vec4<f32>(s.emissive * fx.globals.y, 1.0);
    p.material.flags = p.material.flags | STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
    p.diffuse_occlusion = vec3<f32>(s.occlusion);
    p.frag_coord = frag_coord;
    p.world_position = vec4<f32>(world, 1.0);
    p.world_normal = s.normal;
    p.N = s.normal;
    p.V = calculate_view(p.world_position, false);
    p.flags = MESH_FLAGS_SHADOW_RECEIVER_BIT;
    var color = apply_pbr_lighting(p);
    color = main_pass_post_lighting_processing(p, color);
    return vec4<f32>(color.rgb, s.alpha * fx.globals.z);
}
