// Rgba8Unorm input and output must be distinct, equally sized targets with the
// same sample count. `SHADOW_DESTINATION_TEXTURE`, `SHADOW_SAMPLE_PARAM` and
// `SHADOW_SAMPLE_INDEX` are substituted by `shadow_resolve.rs` before
// compilation: at several samples they are the multisampled texture, the
// `sample_index` builtin and that index; at one sample they are the plain
// texture, no extra parameter and mip level zero, because a one-sample
// attachment has no `sample_index` to declare and `texture_multisampled_2d`
// cannot be bound to it.
@group(0) @binding(0) var destination: SHADOW_DESTINATION_TEXTURE;
@group(0) @binding(1) var<uniform> colour: vec4<u32>;

struct PrimeVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) mode: u32,
}
@vertex fn prime_vertex(@builtin(vertex_index) index: u32, @builtin(instance_index) mode: u32) -> PrimeVertex {
    var output: PrimeVertex;
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    output.position = vec4(points[index], 0., 1.);
    output.mode = mode;
    return output;
}
@fragment fn prime_stencil(input: PrimeVertex SHADOW_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let alpha = u32(round(textureLoad(destination, vec2<i32>(input.position.xy), SHADOW_SAMPLE_INDEX).a * 255.));
    let date = (input.mode & 512u) != 0u;
    let seven = (input.mode & 1024u) != 0u;
    let primed = prime_counter(alpha, date, seven);
    // Bit4 is an internal touched-sample marker. Only a native alpha write
    // discards the original low nibble; an unprimed, uncovered sample keeps it.
    let written = (date && (alpha & 128u) == 0u) || (seven && (!date || (alpha & 128u) != 0u));
    let value = (primed >> 4u) | select(0u, 16u, written);
    if value != (input.mode & 31u) { discard; }
    return vec4(0.);
}

@fragment fn counter_alpha(input: PrimeVertex SHADOW_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    return vec4(0., 0., 0., f32((input.mode & 15u) << 4u) / 255.);
}

@fragment fn clear_alpha128() -> @location(0) vec4<f32> {
    return vec4(0., 0., 0., 128. / 255.);
}

// Colour writes are masked; the pipeline replaces the stencil with the
// reference, as a batch's stencil clear would (`shadow_fetch`).
@fragment fn fill_stencil() -> @location(0) vec4<f32> {
    return vec4(0.);
}

@vertex fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[index], 0., 1.);
}

@fragment fn copy_colour(@builtin(position) position: vec4<f32> SHADOW_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    return textureLoad(destination, vec2<i32>(position.xy), SHADOW_SAMPLE_INDEX);
}

@fragment fn shadow_colour(@builtin(position) position: vec4<f32> SHADOW_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let previous = textureLoad(destination, vec2<i32>(position.xy), SHADOW_SAMPLE_INDEX);
    let bytes = vec3<u32>(round(previous.rgb * 255.));
    let alpha = colour.a & 255u;
    let written_alpha = alpha | select(0u, 128u, (colour.a & 256u) != 0u);
    return vec4(vec3<f32>(resolve_shadow_rgb(colour.rgb, bytes, alpha)) / 255., f32(written_alpha) / 255.);
}
