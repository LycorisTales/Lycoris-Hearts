// CLightFlare (USA PrepareForRendering 0x1E0210) as five GS-register passes.
// Colours are GS bytes: MODULATE is (t*v)>>7, blends clamp to 255.
struct Params {
    // GS UV at a fragment centre: u = position * scale + bias (texels).
    scale: vec2<f32>,
    bias: vec2<f32>,
    // Destination rectangle origin (composite only).
    origin: vec2<f32>,
    // Last valid source texel (CLAMP_1 clamp).
    limit: vec2<f32>,
    // RGBAQ RGB byte for MODULATE (0x80 = 1.0); may exceed 255 only in theory.
    modulate: f32,
    // Composite/subtract alpha byte As.
    alpha: f32,
    // 1: AE masked mode (alpha test GREATER 0, prefilled black).
    masked: u32,
    _pad: u32,
    // Bright-pass threshold RGB bytes and alpha byte (A8 | 0x80).
    threshold: vec4<f32>,
}
@group(1) @binding(0) var<uniform> params: Params;
@group(0) @binding(0) var source: texture_2d<f32>;

@vertex fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn bytes(colour: vec4<f32>) -> vec4<i32> {
    return vec4<i32>(round(clamp(colour, vec4(0.0), vec4(1.0)) * 255.0));
}
fn unbytes(colour: vec4<i32>) -> vec4<f32> {
    return vec4<f32>(clamp(colour, vec4(0), vec4(255))) / 255.0;
}

// GS bilinear: texel coordinate u - 0.5, four-bit fractional weights.
fn bilinear_texel(point: vec2<i32>) -> vec4<i32> {
    let clamped = clamp(point, vec2(0), vec2<i32>(params.limit));
    return bytes(textureLoad(source, clamped, 0));
}
// The GS evaluates a sprite's UV at the pixel's integer coordinate, not at
// the fragment centre: the console's own chain (kick_effect_glow.p2s, levels
// 1-4 at FBP 0x19C/0x1A4/0x1A6/0x1DD) is reproduced only by u = 2p + 1.
fn bilinear(pixel: vec2<f32>) -> vec4<i32> {
    let texel = (pixel - 0.5) * params.scale + params.bias - 0.5;
    let lower = vec2<i32>(floor(texel));
    let weight = vec2<i32>(floor(fract(texel) * 16.0));
    let inverse = vec2(16) - weight;
    let a = bilinear_texel(lower);
    let b = bilinear_texel(lower + vec2(1, 0));
    let c = bilinear_texel(lower + vec2(0, 1));
    let d = bilinear_texel(lower + vec2(1, 1));
    return (a * inverse.x * inverse.y + b * weight.x * inverse.y
        + c * inverse.x * weight.y + d * weight.x * weight.y) >> vec4<u32>(8u);
}
fn modulate(texel: vec4<i32>) -> vec4<i32> {
    let v = i32(params.modulate);
    return vec4(min((texel.rgb * v) >> vec3<u32>(7u), vec3(255)), texel.a);
}

// Level n (n >= 1): 2:1 box with the +1 texel UV offset, gain k/128.
@fragment fn level(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return unbytes(modulate(bilinear(position.xy)));
}

// Level 0's bright pass, written to the accumulator: ALPHA42 subtracts
// A8.rgb*(A8.a|0x80)>>7, then ALPHA49 doubles; RGBAQ alpha 0x80 is written.
@fragment fn bright(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = bytes(textureLoad(source, vec2<i32>(position.xy), 0));
    let threshold = vec3<i32>(params.threshold.rgb);
    let subtract = (threshold * i32(params.threshold.a)) >> vec3<u32>(7u);
    let reduced = max(texel.rgb - subtract, vec3(0));
    return unbytes(vec4(min(reduced * 2, vec3(255)), 128));
}

// ALPHA48 (Cs*As>>7 + Cd), FBMSK alpha: one chosen level stretched to 256.
@fragment fn accumulate(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = modulate(bilinear(position.xy));
    return unbytes(vec4((texel.rgb * texel.a) >> vec3<u32>(7u), 0));
}

// ALPHA48 onto the frame: RGBAQ 0x00FFFFFF | (128*A0)<<24 MODULATE level 0.
@fragment fn composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = bilinear(position.xy - params.origin);
    let colour = min((texel.rgb * 255) >> vec3<u32>(7u), vec3(255));
    let alpha = (i32(params.alpha) * texel.a) >> 7u;
    if params.masked != 0u && alpha == 0 {
        discard;
    }
    return unbytes(vec4((colour * alpha) >> vec3<u32>(7u), alpha));
}
