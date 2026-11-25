// z3d's toon shading: a StandardMaterial lit as usual, then the light it gets put into
// `toon.bands` flat bands. Glow (emissive) is added after, unbanded.

import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::alpha_discard,
};

@if(PREPASS_PIPELINE)
import bevy_pbr::{
    prepass::io::{VertexOutput, FragmentOutput},
    deferred::functions::deferred_output,
};
@else
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_view_bindings::view,
};

struct Toon {
    // x: how many bands.
    params: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> toon: Toon;

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );

    var out: FragmentOutput;
@if(PREPASS_PIPELINE) {
    out = deferred_output(in, pbr_input);
} @else {
    let base = pbr_input.material.base_color;
    let emissive = pbr_input.material.emissive;

    // The light the surface gets: lit as a white surface without glow.
    var white = pbr_input;
    white.material.base_color = vec4<f32>(1.0, 1.0, 1.0, base.a);
    white.material.emissive = vec4<f32>(0.0);
    let light = apply_pbr_lighting(white).rgb;
    let amount = dot(light, vec3<f32>(0.2126, 0.7152, 0.0722));

    // In bands, each at its brightest, so a lit side is fully lit and a side in shade still
    // shows its colour. The light's own colour is kept.
    let bands = toon.params.x;
    let banded = ceil(amount * bands) / bands;
    let tint = light / max(amount, 1e-4);
    let glow = emissive.rgb * mix(1.0, view.exposure, emissive.a);

    out.color = vec4<f32>(base.rgb * tint * banded + glow, base.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
}
    return out;
}
