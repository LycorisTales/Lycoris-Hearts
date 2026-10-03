// Each copy has distinct, equally sized Rgba8Unorm source and destination
// targets. At 4x, copy each stored sample without resolving or averaging it.
@group(0) @binding(0) var destination: GS_DESTINATION_TEXTURE;

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[index], 0., 1.);
}

@fragment
fn copy_destination(@builtin(position) position: vec4<f32> GS_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    return textureLoad(destination, vec2<i32>(position.xy), GS_SAMPLE_INDEX);
}
