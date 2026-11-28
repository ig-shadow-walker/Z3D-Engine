// What an effect shape draws while its own shader loads: nothing.
import bevy_pbr::render::forward_io::VertexOutput;

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    discard;
}
