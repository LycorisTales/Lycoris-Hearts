// Host-side FXAA smoothing option (FXAA 3.11 "quality" luma edge search) for
// the shown host AA picture. Host-only: it reads the raw blend history and
// writes only the opaque GUI derivative, never history or a checkpoint.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_clamp: sampler;
@group(0) @binding(2) var result: texture_storage_2d<rgba8unorm, write>;

const EDGE_THRESHOLD: f32 = 0.125;
const EDGE_THRESHOLD_MIN: f32 = 0.0312;
const SUBPIXEL: f32 = 0.75;
const STEPS: i32 = 12;

fn luma(rgb: vec3<f32>) -> f32 {
    return dot(rgb, vec3<f32>(0.299, 0.587, 0.114));
}

fn luma_at(uv: vec2<f32>) -> f32 {
    return luma(textureSampleLevel(source, linear_clamp, uv, 0.0).rgb);
}

// Preset 39 widths: exact texels near the pixel, coarser strides further out.
fn stride(i: i32) -> f32 {
    if i < 5 { return 1.0; }
    if i == 5 { return 1.5; }
    if i < 10 { return 2.0; }
    if i == 10 { return 4.0; }
    return 8.0;
}

@compute @workgroup_size(8, 8)
fn fxaa(@builtin(global_invocation_id) position: vec3<u32>) {
    let size = textureDimensions(source);
    if position.x >= size.x || position.y >= size.y { return; }
    let at = vec2<i32>(position.xy);
    let texel = 1.0 / vec2<f32>(size);
    let uv = (vec2<f32>(position.xy) + 0.5) * texel;
    let centre = textureLoad(source, at, 0);
    let m = luma(centre.rgb);
    let n = luma_at(uv + vec2<f32>(0.0, -texel.y));
    let s = luma_at(uv + vec2<f32>(0.0, texel.y));
    let w = luma_at(uv + vec2<f32>(-texel.x, 0.0));
    let e = luma_at(uv + vec2<f32>(texel.x, 0.0));
    let highest = max(m, max(max(n, s), max(w, e)));
    let range = highest - min(m, min(min(n, s), min(w, e)));
    if range < max(EDGE_THRESHOLD_MIN, highest * EDGE_THRESHOLD) {
        textureStore(result, at, vec4<f32>(centre.rgb, 1.0));
        return;
    }
    let nw = luma_at(uv - texel);
    let se = luma_at(uv + texel);
    let ne = luma_at(uv + vec2<f32>(texel.x, -texel.y));
    let sw = luma_at(uv + vec2<f32>(-texel.x, texel.y));
    // Second derivatives across rows and columns pick the edge orientation.
    let horizontal = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
    let vertical = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
    let is_horizontal = horizontal >= vertical;
    // Side 1 is the negative neighbour (north or west), side 2 the positive.
    let luma1 = select(w, n, is_horizontal);
    let luma2 = select(e, s, is_horizontal);
    let gradient1 = luma1 - m;
    let gradient2 = luma2 - m;
    let steepest1 = abs(gradient1) >= abs(gradient2);
    let gradient = 0.25 * max(abs(gradient1), abs(gradient2));
    var across = select(texel.x, texel.y, is_horizontal);
    var average = 0.5 * (luma2 + m);
    if steepest1 {
        across = -across;
        average = 0.5 * (luma1 + m);
    }
    // Walk both ways along the half-texel seam between this pixel and its
    // steepest neighbour until the seam's luma leaves the local average.
    var seam = uv;
    var along = vec2<f32>(0.0, texel.y);
    if is_horizontal {
        seam.y += 0.5 * across;
        along = vec2<f32>(texel.x, 0.0);
    } else {
        seam.x += 0.5 * across;
    }
    var uv1 = seam - along;
    var uv2 = seam + along;
    var end1 = luma_at(uv1) - average;
    var end2 = luma_at(uv2) - average;
    var reached1 = abs(end1) >= gradient;
    var reached2 = abs(end2) >= gradient;
    for (var i = 1; i < STEPS && !(reached1 && reached2); i++) {
        if !reached1 {
            uv1 -= along * stride(i);
            end1 = luma_at(uv1) - average;
            reached1 = abs(end1) >= gradient;
        }
        if !reached2 {
            uv2 += along * stride(i);
            end2 = luma_at(uv2) - average;
            reached2 = abs(end2) >= gradient;
        }
    }
    let distance1 = select(uv.y - uv1.y, uv.x - uv1.x, is_horizontal);
    let distance2 = select(uv2.y - uv.y, uv2.x - uv.x, is_horizontal);
    let toward1 = distance1 < distance2;
    // Blend only when the nearer end varies opposite to this pixel.
    let end = select(end2, end1, toward1);
    var offset = 0.0;
    if (end < 0.0) != (m < average) {
        offset = 0.5 - min(distance1, distance2) / (distance1 + distance2);
    }
    // Subpixel aliasing: contrast of the 3x3 low-pass against the centre.
    let low_pass = (2.0 * (n + s + w + e) + nw + ne + sw + se) / 12.0;
    let contrast = clamp(abs(low_pass - m) / range, 0.0, 1.0);
    let curve = (3.0 - 2.0 * contrast) * contrast * contrast;
    offset = max(offset, curve * curve * SUBPIXEL);
    var pick = uv;
    if is_horizontal {
        pick.y += offset * across;
    } else {
        pick.x += offset * across;
    }
    let rgb = textureSampleLevel(source, linear_clamp, pick, 0.0).rgb;
    textureStore(result, at, vec4<f32>(rgb, 1.0));
}
