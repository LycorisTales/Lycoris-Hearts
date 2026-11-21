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

fn load(level: u32, point: vec2<i32>, size: vec2<f32>) -> vec4<i32> {
    let p = clamp(point, vec2(0), vec2<i32>(size) - 1);
    var texel: vec4<f32>;
    switch level {
        case 0u: { texel = textureLoad(level0, p, 0); }
        case 1u: { texel = textureLoad(level1, p, 0); }
        case 2u: { texel = textureLoad(level2, p, 0); }
        case 3u: { texel = textureLoad(level3, p, 0); }
        default: { texel = textureLoad(level4, p, 0); }
    }
    return vec4<i32>(round(clamp(texel, vec4(0.0), vec4(1.0)) * 255.0));
}

// Console pixels per level-0 texel: the 576x416 draw buffer squashed to 256².
const NATIVE_PER_TEXEL = vec2(576.0 / 256.0, 416.0 / 256.0);

// Full-picture stretch with UV 0..size and no half-texel offset; GS bilinear.
// The GS evaluates UV at a console pixel's integer coordinate, half a
// console pixel before the picture pixel's centre.
fn sample_level(level: u32, size: vec2<f32>, pixel: vec2<f32>) -> vec4<i32> {
    let natives = size * exp2(f32(level)) * NATIVE_PER_TEXEL;
    let texel = ((pixel + 0.5) / params.size * natives - 0.5) * size / natives - 0.5;
    let lower = vec2<i32>(floor(texel));
    let weight = vec2<i32>(floor(fract(texel) * 16.0));
    let inverse = vec2(16) - weight;
    let a = load(level, lower, size);
    let b = load(level, lower + vec2(1, 0), size);
    let c = load(level, lower + vec2(0, 1), size);
    let d = load(level, lower + vec2(1, 1), size);
    return (a * inverse.x * inverse.y + b * weight.x * inverse.y
        + c * inverse.x * weight.y + d * weight.x * weight.y) >> vec4<u32>(8u);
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
