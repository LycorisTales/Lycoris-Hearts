// Ordinary CDB copy: exact strip endpoints, GS four-bit bilinear filtering,
// and signed integer ALPHA_2. H alpha is retained independently of GUI opacity.
struct Parameters {
    header: vec4<u32>, // height, FIELD, ABE, coefficient
    strips: array<vec4<i32>, 18>, // XY0, XY1, UV0, UV1
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var preceding: texture_2d<f32>;
@group(0) @binding(2) var next: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(3) var<uniform> parameters: Parameters;

fn source_texel(x: i32, y: i32) -> vec4<u32> {
    let at = vec2<i32>(clamp(x, 0, 575), clamp(y, 0, 415));
    return vec4<u32>(round(textureLoad(source, at, 0) * 255.0));
}
fn filtered(u: i32, v: i32) -> vec4<u32> {
    // Arithmetic shift and low bits implement Euclidean division also at -8.
    let x = u >> 4;
    let y = v >> 4;
    let fx = u32(u & 15);
    let fy = u32(v & 15);
    let top = (source_texel(x, y) * (16u - fx) + source_texel(x + 1, y) * fx) / 16u;
    let bottom = (source_texel(x, y + 1) * (16u - fx) + source_texel(x + 1, y + 1) * fx) / 16u;
    return (top * (16u - fy) + bottom * fy) / 16u;
}
@compute @workgroup_size(8, 8)
fn copy(@builtin(global_invocation_id) position: vec3<u32>) {
    if position.x >= 640u || position.y >= parameters.header.x { return; }
    let xy = i32(position.x) * 16;
    var index = 0u;
    while index < 17u && xy >= parameters.strips[index].y { index += 1u; }
    let strip = parameters.strips[index];
    let u = strip.z + (xy - strip.x) * (strip.w - strip.z) / (strip.y - strip.x) - 8;
    let height = i32(parameters.header.x);
    let field_v = i32(parameters.header.y) * 8 * 416 / height;
    let v = field_v + i32(position.y) * 16 * 416 / height - 8;
    let sampled = filtered(u, v);
    var result = sampled;
    if parameters.header.z != 0u {
        let coefficient = i32(parameters.header.w);
        if coefficient != 128 {
            let destination = vec3<i32>(round(textureLoad(preceding, vec2<i32>(position.xy), 0).rgb * 255.0));
            let blended = ((vec3<i32>(sampled.rgb) - destination) * coefficient >> vec3<u32>(7u)) + destination;
            result = vec4<u32>(vec3<u32>(clamp(blended, vec3<i32>(0), vec3<i32>(255))), parameters.header.w);
        } else {
            result.a = parameters.header.w;
        }
    }
    textureStore(next, vec2<i32>(position.xy), vec4<f32>(result) / 255.0);
}
