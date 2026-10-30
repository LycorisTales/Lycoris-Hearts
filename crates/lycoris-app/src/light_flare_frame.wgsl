// CLightFlare/CLightGlare level 0 (USA 0x1E0600 / 0x1E2D70): the frame
// squashed to 256x256.
// Unmasked: FBA_1=1 sets alpha bit 7. Masked (AE): the level was prefilled
// black A=0, and TEST_1 0x3000D keeps only filtered texels with alpha > 0.
struct Params {
    scale: vec2<f32>,
    bias: vec2<f32>,
    origin: vec2<f32>,
    limit: vec2<f32>,
    modulate: f32,
    alpha: f32,
    masked: u32,
    _pad: u32,
    threshold: vec4<f32>,
}
@group(1) @binding(0) var<uniform> params: Params;
@group(0) @binding(0) var frame: FRAME_TEXTURE;

@vertex fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// A stored multisampled pixel is read as the average of its samples, which
// is what the presented (resolved) frame shows.
fn frame_texel(point: vec2<i32>) -> vec4<i32> {
    let clamped = clamp(point, vec2(0), vec2<i32>(params.limit));
    var sum = vec4(0.0);
    for (var sample = 0; sample < FRAME_SAMPLES; sample++) {
        sum += textureLoad(frame, clamped + vec2<i32>(params.origin), FRAME_SAMPLE_ARGUMENT);
    }
    return vec4<i32>(round(clamp(sum / f32(FRAME_SAMPLES), vec4(0.0), vec4(1.0)) * 255.0));
}

@fragment fn frame_level(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // UV at the pixel's integer coordinate, as the GS evaluates a sprite.
    let texel = ((position.xy - 0.5) * params.scale) + params.bias - 0.5;
    let lower = vec2<i32>(floor(texel));
    let weight = vec2<i32>(floor(fract(texel) * 16.0));
    let inverse = vec2(16) - weight;
    let a = frame_texel(lower);
    let b = frame_texel(lower + vec2(1, 0));
    let c = frame_texel(lower + vec2(0, 1));
    let d = frame_texel(lower + vec2(1, 1));
    var filtered = (a * inverse.x * inverse.y + b * weight.x * inverse.y
        + c * inverse.x * weight.y + d * weight.x * weight.y) >> vec4<u32>(8u);
    // _pad bit 0: the glare's prefill is RGBAQ 0x00FFFFFF (white, A=0)
    // (0x1E2D70); the flare's is black. Bit 1: FBA_1 0 (the unmasked glare
    // keeps the frame's own alpha byte).
    if params.masked != 0u && filtered.a == 0 {
        if (params._pad & 1u) != 0u {
            return vec4(1.0, 1.0, 1.0, 0.0);
        }
        return vec4(0.0);
    }
    if (params._pad & 2u) == 0u {
        filtered.a = filtered.a | 0x80;
    }
    return vec4<f32>(filtered) / 255.0;
}
