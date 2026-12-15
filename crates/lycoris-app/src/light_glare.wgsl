// Light-glare composite and its prepare pass. The composite is N sequential
// ALPHA44 sprites, Cd' = ((Cs - Cd) * As >> 7) + Cd with As up to 255, so it is
// evaluated in one fragment from a destination snapshot instead of N hardware
// blends.
struct GlareParams {
    // Picture rectangle origin and size (the size the packet stretches to).
    origin: vec2<f32>,
    size: vec2<f32>,
    // A8 RGB bytes: the composite's RGBAQ colour.
    colour: vec4<f32>,
    // x: level index, y: alpha byte trunc(128 w), z, w: level width, height.
    layers: array<vec4<f32>, 5>,
    count: u32,
    // 1: AE masked mode, TEST_1 0x3000D (alpha GREATER 0, keep on fail).
    masked: u32,
    _pad: vec2<u32>,
}
@group(0) @binding(0) var destination: GS_DESTINATION_TEXTURE;
@group(1) @binding(0) var<uniform> params: GlareParams;
@group(2) @binding(0) var level0: texture_2d<f32>;
@group(2) @binding(1) var level1: texture_2d<f32>;
@group(2) @binding(2) var level2: texture_2d<f32>;
@group(2) @binding(3) var level3: texture_2d<f32>;
@group(2) @binding(4) var level4: texture_2d<f32>;

@vertex fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@group(2) @binding(5) var linear_sampler: sampler;

fn tap(image: texture_2d<f32>, at: vec2<f32>) -> vec4<f32> {
    let uv = (at + 0.5) / vec2<f32>(textureDimensions(image));
    let rgb = textureSampleLevel(image, linear_sampler, uv, 0.0).rgb;
    // Keep the original integer alpha. Even a one-byte error can change
    // whether a masked layer discards or replaces the destination alpha.
    let origin = (floor(at) + 1.0) / vec2<f32>(textureDimensions(image));
    let a = vec4<i32>(round(textureGather(3, image, linear_sampler, origin) * 255.0));
    let w = vec2<i32>(fract(at) * 16.0);
    let top = a.w * (16 - w.x) + a.z * w.x;
    let bottom = a.x * (16 - w.x) + a.y * w.x;
    let alpha = (top * (16 - w.y) + bottom * w.y) >> 8u;
    return vec4(rgb, f32(alpha) / 255.0);
}

const NATIVE_PER_TEXEL = vec2(576.0 / 256.0, 416.0 / 256.0);

// Full-picture stretch with UV 0..size and no half-texel offset; GS bilinear.
// The GS evaluates UV at a console pixel's integer coordinate, half a
// console pixel before the picture pixel's centre.
fn sample_level(level: u32, size: vec2<f32>, pixel: vec2<f32>) -> vec4<i32> {
    let natives = size * exp2(f32(level)) * NATIVE_PER_TEXEL;
    let texel = ((pixel + 0.5) / params.size * natives - 0.5) * size / natives - 0.5;
    let at = clamp(floor(texel * 16.0) / 16.0, vec2(0.), size - 1.0);
    var value: vec4<f32>;
    switch level {
        case 0u: { value = tap(level0, at); }
        case 1u: { value = tap(level1, at); }
        case 2u: { value = tap(level2, at); }
        case 3u: { value = tap(level3, at); }
        default: { value = tap(level4, at); }
    }
    return vec4<i32>(round(value * 255.0));
}

@fragment fn composite(@builtin(position) position: vec4<f32> GS_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let stored = textureLoad(destination, vec2<i32>(position.xy), GS_SAMPLE_INDEX);
    var cd = vec3<i32>(round(clamp(stored.rgb, vec3(0.0), vec3(1.0)) * 255.0));
    var ad = i32(round(clamp(stored.a, 0.0, 1.0) * 255.0));
    let pixel = position.xy - 0.5 - params.origin;
    let colour = vec3<i32>(params.colour.rgb);
    for (var i = 0u; i < params.count; i++) {
        let layer = params.layers[i];
        let texel = sample_level(u32(layer.x), layer.zw, pixel);
        // MODULATE: (T * V) >> 7 for RGB and alpha.
        let cs = min((texel.rgb * colour) >> vec3<u32>(7u), vec3(255));
        let alpha = min((texel.a * i32(layer.y)) >> 7u, 255);
        if params.masked != 0u && alpha == 0 {
            continue;
        }
        cd = clamp(((cs - cd) * alpha >> vec3<u32>(7u)) + cd, vec3(0), vec3(255));
        // FBA_1 0: the written alpha byte is As.
        ad = alpha;
    }
    return vec4(vec3<f32>(cd), f32(ad)) / 255.0;
}

// Prepare pass: FRAME FBMSK 0x00FFFFFF, RGBAQ 0 — alpha only to zero.
@fragment fn prepare() -> @location(0) vec4<f32> {
    return vec4(0.0);
}

// One, scaled by the blend constant: alpha only, to the constant's alpha.
@fragment fn alpha_fill() -> @location(0) vec4<f32> {
    return vec4(1.0);
}
