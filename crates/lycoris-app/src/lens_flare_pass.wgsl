// CLensFlare's packet: untextured Gouraud triangles with ALPHA_1 = 0x48
// (Cs * As / 128 + Cd), ZMSK and ZTST ALWAYS. The frame's alpha takes As.
struct VertexOut {
    @builtin(position) position: vec4<f32>,
    // RGBAQ lanes on the GS 0..255 scale.
    @location(0) colour: vec4<f32>,
}

@vertex
fn vertex(@location(0) position: vec2<f32>, @location(1) colour: vec4<f32>) -> VertexOut {
    var out: VertexOut;
    out.position = vec4<f32>(position, 0.0, 1.0);
    out.colour = colour;
    return out;
}

@fragment
fn fragment(input: VertexOut) -> @location(0) vec4<f32> {
    let colour = floor(input.colour + vec4<f32>(0.5));
    let added = floor(colour.rgb * colour.a / 128.0);
    return vec4<f32>(added / 255.0, colour.a / 255.0);
}

// CFlareCoverageInvestigator's SetDefStoreImage: 16x16 GS Z words from each
// query's window origin, the frame's depth turned back into GS Z.
struct Coverage {
    // Target pixel of GS window pixel (0, 0).
    origin: vec2<f32>,
    // Target pixels per GS pixel.
    scale: vec2<f32>,
    // The colour target's size in pixels.
    target_size: vec2<i32>,
    // The GS window's size; reads past it return zero.
    window: vec2<i32>,
}

@group(0) @binding(0) var depth: DEPTH_TEXTURE_TYPE;
@group(0) @binding(1) var<storage, read> origins: array<vec4<i32>>;
@group(0) @binding(2) var<storage, read_write> words: array<u32>;
@group(0) @binding(3) var<uniform> coverage_frame: Coverage;

@compute @workgroup_size(16, 16)
fn coverage(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    let gs = origins[group.x].xy + vec2<i32>(local.xy);
    let point = coverage_frame.origin + (vec2<f32>(gs) + vec2<f32>(0.5)) * coverage_frame.scale;
    let texel = vec2<i32>(floor(point));
    var z = 0u;
    if all(gs < coverage_frame.window) && all(texel >= vec2<i32>(0)) && all(texel < coverage_frame.target_size) {
        let value = textureLoad(depth, texel, 0);
        z = u32(round((1.0 - value) * 16777215.0));
    }
    words[group.x * 256u + local.y * 16u + local.x] = z;
}
