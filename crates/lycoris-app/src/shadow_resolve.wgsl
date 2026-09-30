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
    let primed = prime_counter(alpha, (input.mode & 16u) != 0u, (input.mode & 32u) != 0u);
    if (primed >> 4u) != (input.mode & 15u) { discard; }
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
    return vec4(vec3<f32>(resolve_shadow_rgb(colour.rgb, bytes, colour.a)) / 255., previous.a);
}
