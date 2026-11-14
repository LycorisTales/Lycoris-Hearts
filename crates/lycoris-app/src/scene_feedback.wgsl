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

// Multisampled copies, once per pixel where every source sample holds the
// same value: that one value is then exact for every sample. Elsewhere it
// writes nothing, and copy_destination copies those pixels sample by sample.
@fragment
fn copy_uniform_pixel(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let value = textureLoad(destination, pixel, 0);
    var same = true;
    for (var sample = 1u; sample < GS_SAMPLE_COUNT; sample += 1u) {
        same = same & all(textureLoad(destination, pixel, i32(sample)) == value);
    }
    if !same {
        discard;
    }
    return value;
}

// Drawn with colour writes off, only to rewrite the copy's stencil marks.
@fragment
fn reset_marks() -> @location(0) vec4<f32> {
    return vec4(0.);
}
