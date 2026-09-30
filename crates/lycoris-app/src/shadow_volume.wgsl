struct Transform { rows: array<vec4<f32>, 4> }
@group(0) @binding(0) var<uniform> transform: Transform;
@vertex fn vertex(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    let p = vec4(position, 1.);
    return vec4(dot(transform.rows[0], p), dot(transform.rows[1], p),
                dot(transform.rows[2], p), dot(transform.rows[3], p));
}
@fragment fn fragment() -> @location(0) vec4<f32> { return vec4(0.); }
