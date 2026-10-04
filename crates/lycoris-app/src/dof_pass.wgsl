struct Dof {
    // The letterboxed rectangle the scene was drawn into: x, y, width, height.
    rect: vec4<f32>,

    optics: vec4<f32>,

    depth: vec4<f32>,

    steps: vec4<f32>,

    console: vec4<f32>,
    // Slide-record count, the blur direction in buffer pixels, and the slot
    // this draw belongs to (0 behind, 1 front inner, 2 front outer).
    blur: vec4<f32>,
    // This draw's own buffer, in pixels, the slide table's base index and the
    // pixel scale (render pixels per draw-target pixel).
    region: vec4<f32>,

    behind: vec4<f32>,
    // The band's knots +0x04, +0x0C, +0x10, +0x14 (+0x08 equals +0x04 in
    // every layer DOF builds).
    behind_knots: vec4<f32>,
    inner: vec4<f32>,
    inner_knots: vec4<f32>,
    outer: vec4<f32>,
    outer_knots: vec4<f32>,

    sizes_w: vec4<f32>,
    sizes_h: vec4<f32>,

    gates: vec4<f32>,

    masks_w: vec4<f32>,
    masks_h: vec4<f32>,

    mask_gain: vec4<f32>,

    reduced: vec4<f32>,

    grid: vec4<f32>,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> dof: Dof;
@group(0) @binding(2) var<uniform> slide: array<vec4<f32>, 192>;
@group(0) @binding(3) var linear_sampler: sampler;
// The slot's own mask for its two alpha stamps. Gaussian sampling reads the
// stamped layer's RGBA; draws writing a mask bind a placeholder here.
@group(0) @binding(4) var layer_mask: texture_2d<f32>;
@group(0) @binding(5) var<uniform> palettes: array<vec4<f32>, 768>;

@vertex fn fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(p[i], 0., 1.);
}

fn record(index: u32) -> vec2<f32> {
    let slot = u32(dof.region.z) + index * 2u;
    let next = slot + 1u;
    return vec2(slide[slot / 4u][slot % 4u], slide[next / 4u][next % 4u]);
}

fn clamp_to_rect(p: vec2<f32>) -> vec2<f32> {
    let low = dof.rect.xy + vec2(0.5, 0.5);
    let high = dof.rect.xy + dof.rect.zw - vec2(0.5, 0.5);
    return clamp(p, low, high);
}

fn byte_colour(value: vec4<f32>) -> vec4<f32> {
    return floor(clamp(value * 255. + vec4(0.0001), vec4(0.), vec4(255.))) / 255.;
}

fn half_once(index: vec2<f32>) -> vec4<f32> {
    let half_size = floor(dof.grid.xy / 2.);
    let cell = dof.rect.zw / half_size;
    let low = dof.rect.xy + index * cell;
    let high = low + cell;
    let first = floor(low);
    let span = ceil(high) - first;
    var total = vec4(0.);
    var weight = 0.;
    // A native halve uses horizontal truncation before vertical truncation.
    if all(abs(cell - vec2(2.)) < vec2(0.0001)) {
        let p = clamp_to_rect(low + vec2(0.5));
        let sz = vec2<f32>(textureDimensions(source));
        let a = textureSampleLevel(source, linear_sampler, p / sz, 0.);
        let b = textureSampleLevel(source, linear_sampler, clamp_to_rect(p + vec2(1.,0.)) / sz, 0.);
        let c = textureSampleLevel(source, linear_sampler, clamp_to_rect(p + vec2(0.,1.)) / sz, 0.);
        let d = textureSampleLevel(source, linear_sampler, clamp_to_rect(p + vec2(1.,1.)) / sz, 0.);
        return byte_colour((byte_colour((a+b)*0.5) + byte_colour((c+d)*0.5))*0.5);
    }
    for (var y = 0.; y < span.y; y = y + 1.) {
        let py = first.y + y;
        let wy = max(0., min(py + 1., high.y) - max(py, low.y));
        for (var x = 0.; x < span.x; x = x + 1.) {
            let px = first.x + x;
            let wx = max(0., min(px + 1., high.x) - max(px, low.x));
            let at = clamp_to_rect(vec2(px, py) + vec2(0.5));
            total += textureSampleLevel(source, linear_sampler, at / vec2<f32>(textureDimensions(source)), 0.) * (wx*wy);
            weight += wx*wy;
        }
    }
    return byte_colour(total / max(weight, 0.0001));
}

fn reduced_source(index: vec2<f32>) -> vec4<f32> {
    if dof.grid.w < 3. { return half_once(index); }
    let at = index * 2.;
    let top = byte_colour((half_once(at) + half_once(at + vec2(1.,0.))) * 0.5);
    let bottom = byte_colour((half_once(at + vec2(0.,1.)) + half_once(at + vec2(1.,1.))) * 0.5);
    return byte_colour((top + bottom) * 0.5);
}

@fragment fn reduce(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let at = p.xy * dof.reduced.zw / dof.region.xy - vec2(0.5);
    let base = floor(at);
    let f = at - base;
    let limit = dof.reduced.zw - vec2(1.);
    let a = reduced_source(clamp(base, vec2(0.), limit));
    let b = reduced_source(clamp(base + vec2(1.,0.), vec2(0.), limit));
    let c = reduced_source(clamp(base + vec2(0.,1.), vec2(0.), limit));
    let d = reduced_source(clamp(base + vec2(1.,1.), vec2(0.), limit));
    return byte_colour(mix(mix(a,b,f.x),mix(c,d,f.x),f.y));
}

fn mask_alpha(which: i32, layer: vec2<f32>) -> f32 {
    let mask = vec2(dof.masks_w[which], dof.masks_h[which]);
    let region = vec2(dof.sizes_w[which], dof.sizes_h[which]);
    let at = vec2<i32>(clamp(floor(layer * mask / region), vec2(0.), mask - vec2(1.)));
    return textureLoad(layer_mask, at, 0).g;
}

fn slide_blur(centre: vec2<f32>, region: vec2<f32>, use_tex_alpha: bool) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(source));
    let low = vec2(0.5);
    let high = max(region - vec2(0.5), low);
    let base = textureSampleLevel(source, linear_sampler, clamp(centre, low, high) / size, 0.);
    var colour = base.rgb;
    for (var i = 0u; i < u32(dof.blur.x); i++) {
        let entry = record(i);
        let at = clamp(centre + dof.blur.yz * entry.y, low, high);
        let tap = textureSampleLevel(source, linear_sampler, at / size, 0.);
        let filtered_alpha = floor(tap.a * 255. + 0.0001);
        let alpha = select(entry.x, floor(filtered_alpha * entry.x + 0.0001) / 128., use_tex_alpha);
        colour = mix(colour, tap.rgb, clamp(alpha, 0., 1.));
    }
    // FBMSK protects the point-stamped alpha throughout both Gaussian axes.
    return vec4(colour, base.a);
}

@fragment fn layer_reduce(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let which = i32(dof.blur.w);
    let at = p.xy * dof.reduced.xy / dof.region.xy;
    let rgb = textureSampleLevel(source, linear_sampler,
        clamp(at, vec2(0.5), dof.reduced.xy - vec2(0.5)) / vec2<f32>(textureDimensions(source)), 0.).rgb;
    return vec4(byte_colour(vec4(rgb, 0.)).rgb, mask_alpha(which, p.xy));
}

@fragment fn layer_blur(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return slide_blur(p.xy, dof.region.xy, true);
}

// Second mask stamp and exact G-to-A swizzle, followed by DATE saturation.
// MODULATE truncates before doubling; this alpha-only draw loads layer RGB.
@fragment fn layer_alpha_stamp(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let which = i32(dof.blur.w);
    let mask = vec2(dof.masks_w[which], dof.masks_h[which]);
    let at = clamp(p.xy * mask / dof.region.xy, vec2(0.5), mask - vec2(0.5));
    let g = floor(textureSampleLevel(layer_mask, linear_sampler,
        at / vec2<f32>(textureDimensions(layer_mask)), 0.).r * 255. + 0.0001);
    let modulated = min(floor(g * dof.mask_gain[which] / 128.), 255.);
    let alpha = min(2. * modulated, 128.);
    return vec4(0., 0., 0., alpha / 255.);
}

@fragment fn mask_blur(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let blurred = slide_blur(p.xy, dof.region.xy, false);
    let size = dof.steps.xy;
    let low = vec2(0.5, 0.5);
    let high = max(dof.region.xy - vec2(0.5, 0.5), low);
    let base = textureSampleLevel(source, linear_sampler, clamp(p.xy, low, high) / size, 0.);
    return vec4(blurred.r, base.g, 0., 1.);
}

@group(1) @binding(0) var behind_layer: texture_2d<f32>;
@group(1) @binding(1) var inner_layer: texture_2d<f32>;
@group(1) @binding(2) var outer_layer: texture_2d<f32>;
@group(1) @binding(3) var scene_depth: DEPTH_TEXTURE_TYPE;
@group(1) @binding(4) var behind_mask: texture_2d<f32>;
@group(1) @binding(5) var inner_mask: texture_2d<f32>;
@group(1) @binding(6) var outer_mask: texture_2d<f32>;

@group(1) @binding(7) var console_zbuf: texture_2d<f32>;

// One layer's blurred copy, read back out of its reduced buffer. The console
// blits the reduced layer back over the frame through the GS's bilinear
// magnification; this is the same fetch.
fn layer_sample(which: i32, pixel: vec2<f32>) -> vec4<f32> {
    let size = dof.steps.xy;
    // The layer occupies the top-left `sizes` pixels of its own full-size
    // texture; the host sizes the viewport the same way.
    let region = vec2(dof.sizes_w[which], dof.sizes_h[which]);
    let reduced = (pixel - dof.rect.xy) * region / dof.rect.zw;
    let clamped = clamp(reduced, vec2(0.5, 0.5), max(region - vec2(0.5, 0.5), vec2(0.5, 0.5)));
    let uv = clamped / size;
    if which == 0 {
        return textureSampleLevel(behind_layer, linear_sampler, uv, 0.);
    }
    if which == 1 {
        return textureSampleLevel(inner_layer, linear_sampler, uv, 0.);
    }
    return textureSampleLevel(outer_layer, linear_sampler, uv, 0.);
}

// The final source alpha was stamped and saturated at discrete layer texels.
fn composite_weight(layer: vec4<f32>, sample_alpha: f32) -> f32 {
    // Texture filtering produces a byte before alpha MODULATE truncates.
    let filtered_alpha = floor(sample_alpha * 255. + 0.0001);
    let alpha = floor(filtered_alpha * layer.y + 0.0001);
    return select(0., alpha / 128., layer.x != 0.);
}

fn native_gs_depth() -> bool {
    return (u32(dof.depth.w) & 4u) != 0u;
}

fn distance_from_z(z: f32) -> f32 {
    let far = dof.console.w;
    var distance = dof.depth.y / (z - dof.depth.x);
    if !(distance > 0.) || distance > far {
        distance = far;
    }
    return max(distance, dof.console.z);
}

@fragment fn console_depth_resolve(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let cell = dof.rect.zw / dof.grid.xy;
    let low = dof.rect.xy + floor(p.xy) * cell;
    let first = floor(low);
    let span = ceil(low + cell) - first;
    let samples = i32(max(dof.grid.z, 1.));
    let lo = vec2<i32>(dof.rect.xy);
    let hi = vec2<i32>(dof.rect.xy + dof.rect.zw) - vec2(1, 1);
    // Native GameCamera depth is 1 - GS_Z/FFFFFF. Preserve pixels written
    // by an inherited SubCamera before this filter, without inventing a
    // main-lens distance or clamping that camera's high GS band.
    var nearest = select(dof.console.w, 0.0, native_gs_depth());
    for (var y = 0.; y < span.y; y = y + 1.) {
        for (var x = 0.; x < span.x; x = x + 1.) {
            let at = clamp(vec2<i32>(first + vec2(x, y)), lo, hi);
            for (var s = 0; s < samples; s = s + 1) {
                let depth = textureLoad(scene_depth, at, s);
                if native_gs_depth() {
                    nearest = max(nearest, 16777215.0 - depth * 16777215.0);
                } else {
                    nearest = min(nearest, distance_from_z(depth));
                }
            }
        }
    }
    return vec4(nearest, 0., 0., 1.);
}

// One pixel of that rebuilt buffer.
fn console_grid_distance(at: vec2<i32>) -> f32 {
    let limit = vec2<i32>(dof.grid.xy) - vec2(1, 1);
    return textureLoad(console_zbuf, clamp(at, vec2(0, 0), limit), 0).r;
}

fn console_depth(carrier: f32) -> f32 {
    if native_gs_depth() {
        return carrier;
    }
    return dof.console.x + dof.console.y / max(carrier, 1e-6);
}

fn z_probe_x(x: u32) -> i32 {
    let width = u32(dof.grid.x);
    let reduced = u32(dof.reduced.x);
    let point = i32(x * 16u);
    for (var strip = 0u; strip < max(width / 64u, 1u); strip++) {
        let left = i32(strip * 64u * reduced * 16u / width) - 8;
        let right = i32((strip + 1u) * 64u * reduced * 16u / width) - 8;
        if left <= point && point < right {
            return i32(strip * 64u) + (point-left)*64/(right-left);
        }
    }
    return i32(min(u32((f32(x)+0.5)*dof.grid.x/dof.reduced.x),width-1u));
}

// Mode4 PSMT8 addressing selects staged(x,2*y). The staging height is
// twice the palette height, so its Y phase is +0.25, not +0.5.
fn palette(which: i32, grid: vec2<f32>) -> vec2<f32> {
    let at = vec2(z_probe_x(u32(grid.x)), i32(floor((grid.y+0.25)*dof.grid.y/dof.reduced.y)));
    let distance = console_grid_distance(at);
    let z = u32(clamp(floor(console_depth(distance)), 0., 16777215.));
    let step = u32(select(dof.steps.w, dof.steps.z, which == 0));
    let index = min(z / max(step, 1u), 255u);
    return palettes[u32(which)*256u+index].xy;
}

@fragment fn mask_build(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let which = i32(dof.blur.w);
    let region = vec2(dof.masks_w[which], dof.masks_h[which]);
    let source_size = dof.reduced.xy;
    let at = (p.xy) * source_size / region - vec2(0.5, 0.5);
    let base = floor(at);
    let f = at - base;
    let limit = source_size - vec2(1., 1.);
    let g00 = palette(which, clamp(base, vec2(0.), limit));
    let g10 = palette(which, clamp(base + vec2(1., 0.), vec2(0.), limit));
    let g01 = palette(which, clamp(base + vec2(0., 1.), vec2(0.), limit));
    let g11 = palette(which, clamp(base + vec2(1., 1.), vec2(0.), limit));
    let top = mix(g00, g10, f.x);
    let bottom = mix(g01, g11, f.x);
    let value = mix(top, bottom, f.y);
    return byte_colour(vec4(value.x, value.y, 0., 1.));
}

@fragment fn composite(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(p.xy);
    let sharp = textureLoad(source, pixel, 0);
    // The composite's Z test is the GS's own, against the one z buffer the
    // frame has — the console's 576 x 416 grid, not this render's.
    let distance = console_grid_distance(
        vec2<i32>(floor((p.xy - dof.rect.xy) * dof.grid.xy / dof.rect.zw)));
    let flags = u32(dof.depth.w);
    let console_z = console_depth(distance);

    var colour = sharp.rgb;
    if (flags & 1u) != 0u {

        if console_z <= dof.gates.x {
            let layer = layer_sample(0, p.xy);
            colour = mix(colour, layer.rgb, composite_weight(dof.behind, layer.a));
        }
    }
    if (flags & 2u) != 0u {

        let outer = layer_sample(2, p.xy);
        colour = mix(colour, outer.rgb, composite_weight(dof.outer, outer.a));
        let inner = layer_sample(1, p.xy);
        colour = mix(colour, inner.rgb, composite_weight(dof.inner, inner.a));
    }
    return vec4(colour, sharp.a);
}
