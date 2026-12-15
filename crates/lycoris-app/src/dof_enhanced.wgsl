// Enhanced depth of field: a per-pixel circle of confusion from the same
// optics the game's filter uses (`FocusOptics`, `DofPlan`), gathered at a
// working resolution (`WORK` full pixels per texel: 2, or 4 from 1440p) in
// linear light and composited at full resolution.
//
// Signed CoC convention: positive behind the focus plane, negative in front.
// The prefilter stores CoC in half-resolution pixels and every later stage in
// working pixels. Thresholds drawn in half-resolution pixels are scaled by
// `K` (2 / WORK), so they keep their full-resolution size; at a half working
// resolution that factor is 1.

struct Lens {
    // The letterboxed rectangle the scene was drawn into: x, y, width, height.
    rect: vec4<f32>,
    // Working size, then the tile grid's size.
    half: vec4<f32>,
    // Depth law: native GS z flag, GS depth offset and scale, MSAA samples.
    law: vec4<f32>,
    // Inspection law: screen offset and scale; distance clamp near and far.
    screen: vec4<f32>,
    // Focal length, focused image distance, aperture gain, focus distance.
    optics: vec4<f32>,
    // Full-resolution pixels per optics unit, far cap, near cap (optics
    // units; zero disables that side), dilation radius in tiles.
    coc: vec4<f32>,
    // Linear-light flag, the largest CoC this frame can reach (working
    // pixels), focus tolerance (full-resolution pixels), strength.
    misc: vec4<f32>,
    // The working rows the shown black bars cover: the top bar's start and
    // end (exclusive), then the bottom bar's.
    covered: vec4<f32>,
    // The behind layer's knot radius, alpha, mask gain and palette alpha
    // floor; a zero knot radius leaves the far blur opaque.
    far: vec4<f32>,
}

// Full-resolution pixels per working texel (`work_scale`), set per target.
const WORK: f32 = WORK_SCALE.0;
const K: f32 = 2. / WORK;
const TILE: f32 = 16.0;
// Working texels per side of the tile maximum's first step.
const TILE_STEP: i32 = 4;
const GOLDEN_ANGLE: f32 = 2.39996323;
const GS_Z_MAX: f32 = 16777215.0;

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> lens: Lens;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var first: texture_2d<f32>;
@group(0) @binding(4) var second: texture_2d<f32>;
@group(0) @binding(5) var scene_depth: DEPTH_TEXTURE_TYPE;
// The composite's near texels around each working texel (`near_columns`).
@group(0) @binding(6) var third: texture_2d<f32>;
// Each full-resolution pixel's distance (`distance`), made once per filter.
@group(0) @binding(7) var distances: texture_2d<f32>;

@vertex fn fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(p[i], 0., 1.);
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    if lens.misc.x == 0. { return c; }
    return pow(max(c, vec3(0.)), vec3(2.2));
}

fn to_display(c: vec3<f32>) -> vec3<f32> {
    if lens.misc.x == 0. { return c; }
    return pow(max(c, vec3(0.)), vec3(1. / 2.2));
}

// The nearest of a pixel's samples, as a single-sample z buffer keeps it.
fn depth_distance(at: vec2<i32>) -> f32 {
    let samples = i32(max(lens.law.w, 1.));
    let native = lens.law.x != 0.;
    var nearest_z = 0.;
    var nearest = lens.screen.w;
    for (var s = 0; s < samples; s = s + 1) {
        let depth = textureLoad(scene_depth, at, s);
        if native {
            nearest_z = max(nearest_z, GS_Z_MAX - depth * GS_Z_MAX);
        } else {
            var d = lens.screen.y / (depth - lens.screen.x);
            if !(d > 0.) || d > lens.screen.w { d = lens.screen.w; }
            nearest = min(nearest, d);
        }
    }
    if native {
        // `console_depth`'s inverse: z = a + b / distance.
        var d = lens.law.z / (nearest_z - lens.law.y);
        if !(d > 0.) || d > lens.screen.w { d = lens.screen.w; }
        nearest = d;
    }
    return max(nearest, lens.screen.z);
}

// E0: every pixel's distance once, stored as the same f32, so no later pass
// reads the depth samples again.
@fragment fn distance(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4(depth_distance(vec2<i32>(p.xy)), 0., 0., 1.);
}

fn pixel_distance(at: vec2<i32>) -> f32 {
    return textureLoad(distances, at, 0).r;
}

// `FocusOptics::blur_radius`, in optics units.
fn optics_radius(distance: f32) -> f32 {
    let focal = lens.optics.x;
    let image = distance * focal / max(distance - focal, 1e-6);
    return abs(image - lens.optics.y) * lens.optics.z;
}

// `FocusOptics::blur_radius`, capped per side by the plan, in full-res pixels.
fn coc_full(distance: f32) -> f32 {
    let raw = optics_radius(distance);
    var cap = lens.coc.z;
    var side = -1.;
    if distance >= lens.optics.w {
        cap = lens.coc.y;
        side = 1.;
    }
    // Defocus finer than the tolerance reads as in focus, as it does at
    // native resolution. Past it a near blur ramps in from zero, scaled by
    // the strength and never past its widest layer; behind the focus the
    // whole behind layer blurs at its radius and `far_opacity` fades it in.
    let cap_px = cap * lens.coc.x;
    let optics_px = min(raw, cap) * lens.coc.x;
    var px = min(max(optics_px - lens.misc.z, 0.) * lens.misc.w, cap_px);
    if side > 0. {
        px = select(cap_px, 0., optics_px <= lens.misc.z);
    }
    return select(side * px, 0., px < 0.5);
}

// How much of the far blur shows over the picture. The layer pass lays the
// behind layer over the frame rather than replacing it: a pixel's weight is
// its palette G (`clut_g`: 0.5 + 128 r over the knot radius, opaque at 128),
// none under the palette's alpha floor, then the mask's doubled gain
// saturating at 128 (`mask_weight`), times the layer's own alpha, which a
// blur under 1.2 holds at r / 1.2 (`layer_blur`). The picture shows through
// the rest, so a glowing blade on a far backdrop keeps its edges.
fn far_opacity(distance: f32) -> f32 {
    let knot = lens.far.x;
    if knot <= 0. {
        return 1.;
    }
    let g = min(floor(0.5 + 128. * optics_radius(distance) / knot), 128.);
    if g < lens.far.w {
        return 0.;
    }
    let stamped = min(min(g * 2. * lens.far.z / 128., 255.), 128.);
    return stamped / 128. * lens.far.y / 128.;
}

fn clamp_full(p: vec2<f32>) -> vec2<i32> {
    let lo = lens.rect.xy;
    let hi = lens.rect.xy + lens.rect.zw - vec2(1.);
    return vec2<i32>(clamp(floor(p), lo, hi));
}

// E1: 2x2 full pixels per texel, linear colour, signed CoC in half pixels.
@fragment fn prefilter(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let base = lens.rect.xy + floor(p.xy) * 2.;
    var samples: array<vec4<f32>, 4>;
    var near = 0.;
    var far = -65504.;
    for (var i = 0; i < 4; i = i + 1) {
        let at = clamp_full(base + vec2(f32(i % 2), f32(i / 2)));
        let c = coc_full(pixel_distance(at)) * 0.5;
        samples[i] = vec4(to_linear(textureLoad(source, at, 0).rgb), c);
        near = min(near, c);
        far = max(far, c);
    }
    // A texel touching the near field keeps that CoC, so the near edge
    // reaches as far as its most defocused pixel. Otherwise keep the far CoC.
    let coc = select(far, near, near < -0.5);
    var colour = vec3(0.);
    var weight = 0.;
    for (var i = 0; i < 4; i = i + 1) {
        let s = samples[i];
        // A 2x2 block can straddle a silhouette. Merely favouring blurrier
        // samples still bakes sharp subject colour into the background;
        // later gathers cannot separate it. Keep only the selected surface's
        // blur side and similar CoC. The full-resolution composite retains
        // sharp pixels directly from the source.
        let same_side = (coc > 0. && s.a > 0.) || (coc < 0. && s.a < 0.)
            || (coc == 0. && s.a == 0.);
        let w = select(0., clamp(1.5 - abs(s.a - coc), 0., 1.), same_side);
        colour += s.rgb * w;
        weight += w;
    }
    // The sample that supplied coc always has weight one.
    return vec4(colour / weight, coc);
}

// E1b: from 1440p, one more halving to the quarter-resolution working size:
// the prefilter's rule on 2x2 of its texels, CoC halved with the resolution.
@fragment fn reduce(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let base = vec2<i32>(floor(p.xy)) * 2;
    let limit = vec2<i32>(ceil(lens.rect.zw * 0.5)) - vec2(1);
    var samples: array<vec4<f32>, 4>;
    var near = 0.;
    var far = -65504.;
    for (var i = 0; i < 4; i = i + 1) {
        let at = clamp(base + vec2(i % 2, i / 2), vec2(0), limit);
        let texel = textureLoad(first, at, 0);
        let c = texel.a * 0.5;
        samples[i] = vec4(texel.rgb, c);
        near = min(near, c);
        far = max(far, c);
    }
    let coc = select(far, near, near < -0.5 * K);
    var colour = vec3(0.);
    var weight = 0.;
    for (var i = 0; i < 4; i = i + 1) {
        let s = samples[i];
        let same_side = (coc > 0. && s.a > 0.) || (coc < 0. && s.a < 0.)
            || (coc == 0. && s.a == 0.);
        let w = select(0., clamp(1.5 - abs(s.a - coc) / K, 0., 1.), same_side);
        colour += s.rgb * w;
        weight += w;
    }
    return vec4(colour / weight, coc);
}

// E3: the largest near CoC and largest |CoC| per 16x16 working tile, in two
// steps: 4x4 working texels, then 4x4 of those.
@fragment fn tile_reduce(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let origin = vec2<i32>(floor(p.xy)) * TILE_STEP;
    let limit = vec2<i32>(lens.half.xy) - vec2(1);
    var near = 0.;
    var widest = 0.;
    for (var y = 0; y < TILE_STEP; y = y + 1) {
        for (var x = 0; x < TILE_STEP; x = x + 1) {
            let c = textureLoad(first, min(origin + vec2(x, y), limit), 0).a;
            near = max(near, -c);
            widest = max(widest, abs(c));
        }
    }
    return vec4(near, widest, 0., 1.);
}

@fragment fn tile_max(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let origin = vec2<i32>(floor(p.xy)) * TILE_STEP;
    let limit = vec2<i32>(ceil(lens.half.xy / f32(TILE_STEP))) - vec2(1);
    var out = vec2(0.);
    for (var y = 0; y < TILE_STEP; y = y + 1) {
        for (var x = 0; x < TILE_STEP; x = x + 1) {
            out = max(out, textureLoad(first, min(origin + vec2(x, y), limit), 0).xy);
        }
    }
    return vec4(out, 0., 1.);
}

// E4: spread each tile's near CoC to every tile it can reach. Separable, so
// corners over-reach slightly, which only costs taps.
fn dilate(p: vec2<f32>, axis: vec2<i32>) -> vec4<f32> {
    let here = vec2<i32>(floor(p));
    let limit = vec2<i32>(lens.half.zw) - vec2(1);
    let own = textureLoad(first, here, 0);
    var near = own.x;
    let reach = i32(lens.coc.w);
    for (var k = 1; k <= reach; k = k + 1) {
        let gap = f32(k - 1) * TILE;
        let a = textureLoad(first, clamp(here + axis * k, vec2(0), limit), 0).x;
        let b = textureLoad(first, clamp(here - axis * k, vec2(0), limit), 0).x;
        near = max(near, select(0., a, a > gap));
        near = max(near, select(0., b, b > gap));
    }
    return vec4(near, max(own.y, near), 0., 1.);
}

@fragment fn dilate_h(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return dilate(p.xy, vec2(1, 0));
}

@fragment fn dilate_v(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return dilate(p.xy, vec2(0, 1));
}

// Working texels the composite's choice of near path looks across:
// `foreground` reads two texels each way, so a near blur no wider than the
// window reaches two texels past the window's.
const NEAR_SPAN: i32 = NEAR_WINDOW / i32(WORK) + 2;
// Working texels each way that hold every pixel of the window.
const NEAR_HOLD: i32 = NEAR_WINDOW / i32(WORK);

// E4b: the near texels around each working texel, for the composite: the
// widest near CoC within `NEAR_SPAN` texels and the widest within
// `NEAR_HOLD`, each a maximum taken along rows here, then along columns.
@fragment fn near_rows(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(floor(p.xy));
    let limit = vec2<i32>(lens.half.xy) - vec2(1);
    var span = vec2(0.);
    for (var d = -NEAR_SPAN; d <= NEAR_SPAN; d = d + 1) {
        let c = textureLoad(first, clamp(here + vec2(d, 0), vec2(0), limit), 0).a;
        span = max(span, vec2(-c, select(0., -c, abs(d) <= NEAR_HOLD)));
    }
    return vec4(span, 0., 1.);
}

@fragment fn near_columns(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(floor(p.xy));
    let limit = vec2<i32>(lens.half.xy) - vec2(1);
    var span = vec2(0.);
    for (var d = -NEAR_SPAN; d <= NEAR_SPAN; d = d + 1) {
        let row = textureLoad(first, clamp(here + vec2(0, d), vec2(0), limit), 0).xy;
        span = max(span, vec2(row.x, select(0., row.y, abs(d) <= NEAR_HOLD)));
    }
    return vec4(span, 0., 1.);
}

struct Gathered {
    // Background: blurred colour, and the centre's own CoC for the upsample.
    @location(0) background: vec4<f32>,
    // Foreground: premultiplied colour and coverage.
    @location(1) foreground: vec4<f32>,
}

// Point reads only: a filtered read across a silhouette would return a
// sample that is half subject, half background, with a CoC in between that
// the occlusion test below cannot refuse.
fn half_texel(at: vec2<f32>) -> vec4<f32> {
    let texel = clamp(floor(at), vec2(0.), lens.half.xy - vec2(1.));
    return textureLoad(first, vec2<i32>(texel), 0);
}

// E5: scatter-as-gather over a Vogel disc. A sample contributes where its own
// circle reaches the centre. Background samples are additionally limited by
// the centre's CoC, so a sharper (nearer) pixel never bleeds onto a blurrier
// one behind it; near samples gather separately with coverage. The disc
// reaches as far as the tile's dilated near CoC, so an out-of-focus
// foreground spreads past its silhouette over whatever lies behind it.
@fragment fn gather(@builtin(position) p: vec4<f32>) -> Gathered {
    let centre = half_texel(p.xy);
    let c0 = centre.a;
    var radius = abs(c0);
    if lens.coc.z > 0.0 {
        radius = max(radius, textureLoad(second, vec2<i32>(floor(p.xy / TILE)), 0).x);
    }
    var out: Gathered;
    if radius < 0.5 * K {
        out.background = vec4(centre.rgb, c0);
        out.foreground = vec4(0.);
        return out;
    }
    let taps = select(select(24, 48, radius > 6.), 80, radius > 18.);
    // Rotate the spiral per pixel so ringing turns into fine noise.
    let jitter = fract(52.9829189 * fract(dot(p.xy, vec2(0.06711056, 0.00583715))));
    let far_reach = max(c0, 0.);
    // A near-field centre is see-through at its edges, so its background
    // layer is what lies behind it: the non-near samples around it. Any
    // other centre starts from itself.
    let near_centre = c0 < 0.;
    var bg = select(centre.rgb, vec3(0.), near_centre);
    var bg_weight = select(1., 0., near_centre);
    var fg = vec3(0.);
    var fg_weight = 0.;
    var coverage = 0.;
    // Taps inside the picture; the part of the disc there stands for the
    // whole of it in the foreground's coverage.
    var inside = 0.;
    let area = radius * radius / f32(taps);
    for (var i = 0; i < taps; i = i + 1) {
        let fi = f32(i);
        let r = radius * sqrt((fi + 0.5) / f32(taps));
        let angle = (fi + jitter) * GOLDEN_ANGLE;
        let offset = vec2(cos(angle), sin(angle)) * r;
        let q = p.xy + offset;
        // Nothing lies past the picture's edge, or under a shown black bar.
        // Clamping such a tap onto the edge row would repeat whatever touches
        // the edge, and a near surface under a bar would spread out from it
        // as a solid band.
        if any(q < vec2(0.)) || any(q >= lens.half.xy)
            || (q.y >= lens.covered.x && q.y < lens.covered.y)
            || (q.y >= lens.covered.z && q.y < lens.covered.w) {
            continue;
        }
        inside += 1.;
        let s = half_texel(q);
        let cs = s.a;
        if cs >= 0. {
            let w = select(clamp(min(cs, far_reach) - r + 1., 0., 1.), 1., near_centre);
            bg += s.rgb * w;
            bg_weight += w;
        } else {
            let reach = -cs;
            let w = clamp(reach - r + 1., 0., 1.);
            fg += s.rgb * w;
            fg_weight += w;
            coverage += w * min(area / max(reach * reach, 0.25), 1.);
        }
    }
    let alpha = clamp(coverage * f32(taps) / max(inside, 1.), 0., 1.);
    if bg_weight == 0. {
        bg = centre.rgb;
        bg_weight = 1.;
    }
    out.background = vec4(bg / bg_weight, c0);
    out.foreground = vec4(fg / max(fg_weight, 1e-4) * alpha, alpha);
    return out;
}

// Full-resolution pixels around a silhouette whose near blur is gathered
// at full resolution, when no near pixel there blurs wider: two working
// texels, past which the working gather's own blur hides their steps.
const NEAR_WINDOW: i32 = 2 * i32(WORK);
const PI: f32 = 3.14159265;

// The near field's blur at full resolution: every near pixel in the window
// spreads its colour over its own circle, as the working gather does with
// its texels. The working texels count as near when any of their four
// pixels is, so a silhouette blurred by a few pixels came out on their 2x2
// grid, a sawtooth along a cheek; here it keeps the shape the picture drew.
// Premultiplied linear colour and coverage. No near pixel `reach` or more
// away blurs as far as `pixel`, so only the taps inside it are read.
fn near_field(pixel: vec2<i32>, reach: f32) -> vec4<f32> {
    var out = vec4(0.);
    let lo = vec2<i32>(lens.rect.xy);
    let hi = vec2<i32>(lens.rect.xy + lens.rect.zw) - vec2(1);
    let span = min(NEAR_WINDOW, i32(reach));
    for (var dy = -span; dy <= span; dy = dy + 1) {
        // The row's taps inside the circle, with one to spare.
        let room = reach * reach - f32(dy * dy);
        if room <= 0. {
            continue;
        }
        let row = min(span, i32(sqrt(room)) + 1);
        for (var dx = -row; dx <= row; dx = dx + 1) {
            if f32(dx * dx + dy * dy) >= reach * reach {
                continue;
            }
            let at = pixel + vec2(dx, dy);
            if any(at < lo) || any(at > hi) {
                continue;
            }
            let c = coc_full(pixel_distance(at));
            if c >= 0. {
                continue;
            }
            let reach = -c;
            let w = clamp(reach - length(vec2(f32(dx), f32(dy))) + 0.5, 0., 1.)
                / (PI * reach * reach);
            if w > 0. {
                out += vec4(to_linear(textureLoad(source, at, 0).rgb), 1.) * w;
            }
        }
    }
    // The discrete circle holds a little more or less than its area.
    return out / max(out.a, 1.);
}

// Which near surfaces lie within `NEAR_SPAN` texels, the reach of the
// working gather's spread: none, only blurs that fit the window (whose
// full-resolution gather is then the whole answer, no coverage included),
// or a wider one, which the working gather keeps. `widest` is the widest
// near CoC there, in working pixels.
const NEAR_NONE: i32 = 0;
const NEAR_NARROW: i32 = 1;
const NEAR_WIDE: i32 = 2;

fn near_kind(widest: f32) -> i32 {
    if widest <= 0. {
        return NEAR_NONE;
    }
    return select(NEAR_NARROW, NEAR_WIDE, widest * WORK > f32(NEAR_WINDOW));
}

// Whether near-field blur may cover `pixel`: false only when a near pixel
// lies within two pixels and none of them blurs as far as `pixel`.
fn near_reaches(pixel: vec2<i32>) -> bool {
    var close = false;
    for (var dy = -2; dy <= 2; dy = dy + 1) {
        for (var dx = -2; dx <= 2; dx = dx + 1) {
            if dx == 0 && dy == 0 {
                continue;
            }
            let at = clamp_full(vec2<f32>(pixel + vec2(dx, dy)));
            let c = coc_full(pixel_distance(at));
            if c < 0. {
                if -c >= length(vec2(f32(dx), f32(dy))) {
                    return true;
                }
                close = true;
            }
        }
    }
    return !close;
}

// Interleaved gradient noise for the final 8-bit dither.
fn noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

// The working foreground at a full-resolution pixel: a [1, 2, 1] tent over
// the texels, then linear, read as two bilinear fetches per axis. Each
// texel's coverage and colour come from the gather's jittered taps, so
// neighbours differ by whole taps; read alone, they stipple a near
// silhouette's blur.
fn foreground(p: vec2<f32>) -> vec4<f32> {
    let at = (p - lens.rect.xy) / WORK - vec2(0.5);
    let base = floor(at);
    let f = at - base;
    // Texels base - 1 and base, then base + 1 and base + 2.
    let low = vec2(0.75) - 0.5 * f;
    let high = vec2(0.25) + 0.5 * f;
    let low_at = base - vec2(1.) + (vec2(0.5) - 0.25 * f) / low;
    let high_at = base + vec2(1.) + 0.25 * f / high;
    let limit = lens.half.xy - vec2(1.);
    let size = vec2<f32>(textureDimensions(second));
    var out = vec4(0.);
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2(f32(i % 2), f32(i / 2));
        let w = mix(low, high, o);
        let uv = (clamp(mix(low_at, high_at, o), vec2(0.), limit) + vec2(0.5)) / size;
        out += textureSampleLevel(second, linear_sampler, uv, 0.) * (w.x * w.y);
    }
    return out;
}

// E7: full-resolution CoC decides sharp versus blurred; the background is
// upsampled with weights that refuse texels whose CoC disagrees with this
// pixel's, so a sharp subject's half-resolution texel cannot halo outward.
@fragment fn composite(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(p.xy);
    let sharp_texel = textureLoad(source, pixel, 0);
    let sharp = to_linear(sharp_texel.rgb);
    let distance = pixel_distance(pixel);
    let coc = coc_full(distance) / WORK;

    let at = (p.xy - lens.rect.xy) / WORK - vec2(0.5);
    let base = floor(at);
    let f = at - base;
    let limit = lens.half.xy - vec2(1.);
    var bg = vec3(0.);
    var bg_weight = 0.;
    for (var i = 0; i < 4; i = i + 1) {
        let o = vec2(f32(i % 2), f32(i / 2));
        let texel = textureLoad(first, vec2<i32>(clamp(base + o, vec2(0.), limit)), 0);
        let bilinear = mix(1. - f.x, f.x, o.x) * mix(1. - f.y, f.y, o.y);
        // Texels more than a pixel of CoC away from this one belong to a
        // different surface: a sharp subject's texel never reaches a blurred
        // background pixel beside it, nor the reverse.
        let agree = clamp(1.5 - abs(texel.a - coc) / K, 0., 1.);
        let w = bilinear * agree + 1e-5;
        bg += texel.rgb * w;
        bg_weight += w;
    }
    bg /= bg_weight;
    // Near pixels take the background layer too: it holds what lies behind
    // them, and the foreground's coverage decides how much of it shows.
    var t = smoothstep(0.25 * K, K, abs(coc));
    if coc > 0. {
        t *= far_opacity(distance);
    }
    var colour = mix(sharp, bg, t);

    var fg = vec4(0.);
    if lens.coc.z > 0.0 {
        fg = foreground(p.xy);
    }
    // Along a near silhouette (a near pixel the working coverage leaves
    // see-through, or a far one it reaches) where every near surface that
    // could reach the pixel blurs no wider than the window, the near field
    // is gathered at full resolution, and that is the whole of it: past the
    // window it has no coverage, whatever the working texels' fringe holds.
    var narrow = false;
    if (coc < 0. && fg.a < 0.98) || (coc >= 0. && fg.a > 0.) {
        let around = textureLoad(third, vec2<i32>(floor((p.xy - lens.rect.xy) / WORK)), 0);
        if near_kind(around.x) == NEAR_NARROW {
            // Every near pixel within the window blurs at most `around.y`
            // texels, give or take the half-float rounding of its stored
            // CoC, and reaches half a pixel past that. A pixel blurred by a
            // pixel or less may be missing from its texel, hence the floor.
            let reach = max(around.y * WORK, 1.) * (1. + 1. / 512.) + 0.5 + 1. / 64.;
            fg = near_field(pixel, reach);
            narrow = true;
        }
    }
    // A wider near blur keeps the working coverage. A working texel counts
    // as near when any of its pixels is, so a far pixel takes that coverage
    // only when a near pixel close by reaches it, or none is close by (a
    // wider blur from further off).
    if !narrow && coc >= 0. && fg.a > 0. && !near_reaches(pixel) {
        fg = vec4(0.);
    }
    colour = colour * (1. - fg.a) + fg.rgb;
    // A near pixel defocused by less than a working texel is all but in
    // focus. Its own full-resolution colour keeps the silhouette where the
    // picture drew it; the working texels' coverage would lay it on their
    // 2x2 grid as a stepped edge.
    let settled = select(0., 1. - smoothstep(0.5 * K, 1.5 * K, -coc), coc < 0.);
    colour = mix(colour, sharp, settled);

    let dithered = to_display(colour) + (noise(p.xy) - 0.5) / 255.;
    return vec4(dithered, sharp_texel.a);
}
