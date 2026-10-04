// Host-resolution presentation derivative of CDB ALPHA_2. There is no
// native strip rescale, FIELD offset, or scanout cadence in this path.
struct Parameters { header: vec4<u32>, }; // width, height, enabled, coefficient
@group(0) @binding(0) var current: texture_2d<f32>;
@group(0) @binding(1) var preceding: texture_2d<f32>;
@group(0) @binding(2) var result: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(3) var<uniform> parameters: Parameters;

@compute @workgroup_size(8, 8)
fn composite(@builtin(global_invocation_id) position: vec3<u32>) {
    if position.x >= parameters.header.x || position.y >= parameters.header.y { return; }
    let at = vec2<i32>(position.xy);
    let source = vec4<u32>(round(textureLoad(current, at, 0) * 255.0));
    var output = source;
    if parameters.header.z != 0u {
        let coefficient = i32(parameters.header.w);
        if coefficient != 128 {
            let destination = vec3<i32>(round(textureLoad(preceding, at, 0).rgb * 255.0));
            // Signed arithmetic shift is the GS floor, including negative
            // differences. Dividing by 128 would truncate them toward zero.
            let rgb = ((vec3<i32>(source.rgb) - destination) * coefficient >> vec3<u32>(7u)) + destination;
            output = vec4<u32>(vec3<u32>(clamp(rgb, vec3<i32>(0), vec3<i32>(255))), parameters.header.w);
        } else {
            output.a = parameters.header.w;
        }
    }
    textureStore(result, at, vec4<f32>(output) / 255.0);
}
