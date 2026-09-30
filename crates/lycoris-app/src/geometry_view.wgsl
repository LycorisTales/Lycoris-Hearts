struct Camera { clip_rows: array<vec4<f32>, 4>, view_rows: array<vec4<f32>, 4> }
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;
struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) textured: f32,
}
@vertex fn vs_main(@location(0) point: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) textured: f32) -> VertexOutput {
    // Oblique inspection camera; no claim of an engine camera or hierarchy pose.
    let v = vec4(point, 1.);
    let p = vec3(dot(camera.view_rows[0], v), dot(camera.view_rows[1], v), dot(camera.view_rows[2], v));
    var output: VertexOutput;
    output.clip = vec4(dot(camera.clip_rows[0], v), dot(camera.clip_rows[1], v),
                       dot(camera.clip_rows[2], v), dot(camera.clip_rows[3], v));
    output.view_position = p;
    output.uv = uv;
    output.textured = textured;
    return output;
}
@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let n = normalize(cross(dpdx(input.view_position), dpdy(input.view_position)));
    let light = 0.35 + 0.65 * abs(dot(n, normalize(vec3<f32>(0.4, 0.7, 1.0))));
    let sampled = textureSample(image, image_sampler, input.uv);
    // Inspection of stored RGB only. GS alpha/test/blend and second pass pending.
    if input.textured > 0.5 { return vec4<f32>(sampled.rgb, 1.0); }
    return vec4<f32>(vec3<f32>(0.52, 0.68, 0.79) * light, 1.0);
}
