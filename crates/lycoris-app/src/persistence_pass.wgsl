// CPersistence207420. Texture coordinates retain GS four-bit precision.
// The main-target layers test and write alpha sequentially, including DATE.
struct Parameters {
    flags: vec4<u32>, // initialize, image, capture, warp
    colours: vec4<u32>, // warp RGBA, image RGBA, capture FIX, layer count
    warp_xy: vec4<i32>,
    sampling: vec4<u32>, // the one TEX1 filter every UV sprite uses
    viewport: vec4<u32>, // host origin and extent for the native576x416 picture
    layers: array<vec4<u32>, 10>, // RGBA, signed X/Y offsets, reserved; the ninth and tenth alias +D8/+FC/+11C and +DC/+100/+120
};
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var preceding: texture_2d<f32>;
@group(0) @binding(2) var<uniform> parameters: Parameters;
@group(0) @binding(3) var next: texture_storage_2d<rgba8unorm, write>;

@group(0) @binding(4) var history_sampler: sampler;
@group(0) @binding(5) var<storage, read_write> next_visible: atomic<u32>;
@group(0) @binding(6) var<uniform> visible: vec4<u32>;

fn texel(which: u32, at: vec2<i32>) -> vec4<u32> {
    if which == 0u {
        let native = clamp(at, vec2(0), vec2(575, 415));
        let host = vec2<i32>(parameters.viewport.xy) + vec2<i32>(
            (vec2<f32>(native) + vec2(0.5)) * vec2<f32>(parameters.viewport.zw) / vec2(576., 416.));
        return vec4<u32>(round(textureLoad(scene, host, 0) * 255.0));
    }
    return vec4<u32>(round(textureLoad(preceding, clamp(at, vec2(0), vec2(127, 255)), 0) * 255.0));
}
fn filtered(which: u32, u: i32, v: i32, linear: bool) -> vec4<u32> {
    if !linear {
        return texel(which, vec2((u + 8) >> 4, (v + 8) >> 4));
    }
    let x = u >> 4;
    let y = v >> 4;
    let fx = u32(u & 15);
    let fy = u32(v & 15);
    let top = (texel(which, vec2(x, y)) * (16u - fx) + texel(which, vec2(x + 1, y)) * fx) / 16u;
    let bottom = (texel(which, vec2(x, y + 1)) * (16u - fx) + texel(which, vec2(x + 1, y + 1)) * fx) / 16u;
    return (top * (16u - fy) + bottom * fy) / 16u;
}
fn rgba(word: u32) -> vec4<u32> {
    return vec4(word & 255u, (word >> 8u) & 255u, (word >> 16u) & 255u, word >> 24u);
}
fn modulate(sampled: vec4<u32>, colour: u32) -> vec4<u32> {
    return min((sampled * rgba(colour)) >> vec4<u32>(7u), vec4<u32>(255u));
}
fn alpha_blend(source: vec4<u32>, destination: vec4<u32>) -> vec4<u32> {
    let blended = ((vec3<i32>(source.rgb) - vec3<i32>(destination.rgb)) * i32(source.a) >> vec3<u32>(7u)) + vec3<i32>(destination.rgb);
    return vec4(vec3<u32>(clamp(blended, vec3<i32>(0), vec3<i32>(255))), source.a);
}
// The GS takes a UV sprite's LOD from TEX1 alone, so magnified and minified
// sprites share one filter.
fn linear_filter() -> bool {
    return parameters.sampling.x != 0u;
}

@compute @workgroup_size(8, 8)
fn history(@builtin(global_invocation_id) position: vec3<u32>) {
    if position.x >= 128u || position.y >= 256u { return; }
    let at = vec2<i32>(position.xy);
    let xy = at * 16;
    var destination = vec4<u32>(0u);
    if parameters.flags.x == 0u {
        destination = texel(1u, at);
        if parameters.flags.z != 0u {
            if parameters.flags.w != 0u {
                let start = parameters.warp_xy.xy;
                let end = vec2(2048, 4096) + parameters.warp_xy.zw;
                let extent = end - start;
                if all(xy >= start) && all(xy < end) && all(extent > vec2(0)) {
                    let uv = (xy - start) * vec2(2048, 4096) / extent;
                    let sampled = filtered(1u, uv.x, uv.y, linear_filter());
                    destination = alpha_blend(modulate(sampled, parameters.colours.x), destination);
                }
            } else {
                // Without warp, the same identity sprite still applies B0.
                destination = alpha_blend(modulate(texel(1u, at), parameters.colours.x), destination);
            }
        }
    }
    if parameters.flags.y != 0u {
        var strip = 0;
        while strip < 17 && xy.x >= 2048 * (strip + 1) / 18 { strip += 1; }
        let start = 2048 * strip / 18;
        let end = 2048 * (strip + 1) / 18;
        let u = strip * 512 + (xy.x - start) * 512 / (end - start) - 8;
        let v = xy.y * 416 / 256 - 8;
        let source = modulate(filtered(0u, u, v, linear_filter()), parameters.colours.y);
        // TEST30805: source alpha LESS128, AFAIL KEEP.
        if source.a < 128u {
            let blended = source.rgb + ((destination.rgb * parameters.colours.z) >> vec3<u32>(7u));
            destination = vec4(min(blended, vec3<u32>(255u)), source.a);
        }
    }
    // Only zero alpha everywhere proves that all layer tests must fail.
    // Keep RGB history even for transparent texels.
    if destination.a != 0u { atomicStore(&next_visible, 1u); }
    textureStore(next, at, vec4<f32>(destination) / 255.0);
}

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let positions = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(positions[i], 0., 1.);
}
// Only the displayed layers use hardware interpolation. Keep the integer
// filter in history() so rounding differences never feed into the next frame.
fn layer_sample(u: i32, v: i32) -> vec4<u32> {
    if !linear_filter() {
        return filtered(1u, u, v, false);
    }
    let at = vec2<f32>(f32(u), f32(v)) / 16.0;
    let uv = (at + 0.5) / vec2<f32>(textureDimensions(preceding));
    return vec4<u32>(round(textureSampleLevel(preceding, history_sampler, uv, 0.0) * 255.0));
}

@fragment fn composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let host = vec2<i32>(position.xy);
    let relative = host - vec2<i32>(parameters.viewport.xy);
    var destination = vec4<u32>(round(textureLoad(scene, host, 0) * 255.0));
    if visible.x == 0u || any(relative < vec2(0)) || any(relative >= vec2<i32>(parameters.viewport.zw)) {
        return vec4<f32>(destination) / 255.0;
    }
    let at = vec2<i32>((vec2<f32>(relative) + vec2(0.5)) * vec2(576., 416.) / vec2<f32>(parameters.viewport.zw));
    let xy = at * 16;
    for (var index = 0u; index < parameters.colours.w; index += 1u) {
        let layer = parameters.layers[index];
        let start = vec2<i32>(bitcast<i32>(layer.y), bitcast<i32>(layer.z));
        let local = xy - start;
        // TEST3C00D: GREATER0 source alpha with AFAIL KEEP, DATE/DATM1
        // destination alpha MSB. A passing texel writes alpha; the next layer
        // tests that new byte. A zero-alpha texel writes nothing.
        if destination.a < 128u || any(local < vec2(0)) || any(local >= vec2(9216, 6656)) { continue; }
        let strip = local.x / 512;
        let u0 = 2048 * strip / 18;
        let u1 = 2048 * (strip + 1) / 18;
        let u = u0 + (local.x - strip * 512) * (u1 - u0) / 512 - 8;
        let v = local.y * 256 / 416 - 8;
        let source = modulate(layer_sample(u, v), layer.x);
        if source.a == 0u { continue; }
        destination = alpha_blend(source, destination);
    }
    return vec4<f32>(destination) / 255.0;
}
