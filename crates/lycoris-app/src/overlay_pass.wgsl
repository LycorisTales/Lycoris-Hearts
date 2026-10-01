// The signed-distance arm, for the optional outline message font only
// (`lycoris_render::font_glyphs`), is at the bottom of the fragment entry.
// Everything above it is unchanged: the GS's own point-sampled MODULATE.

struct Canvas { size: vec2<f32>, pad: vec2<f32> }
@group(0) @binding(0) var<uniform> canvas: Canvas;
@group(1) @binding(0) var image: texture_2d<f32>;

@group(1) @binding(1) var image_sampler: sampler;
// Linear, and used by nothing but the field read below. A distance field is a
// continuous function sampled on a grid, so reconstructing it is what the
// filter is *for*; there is no colour texel on this path to point-sample.
@group(1) @binding(2) var field_sampler: sampler;

// PRIM.TME: this item samples a texture at all.
const FLAG_TEXTURED: u32 = 1u;
// The blend equation's source factor is applied here, not by the fixed-function
// source factor. Set for every equation except Opaque, which is (ONE, ZERO).
const FLAG_PREMULTIPLY: u32 = 2u;
// This item's cell holds a signed distance field, not colour.
const FLAG_SDF: u32 = 4u;

const GS_ONE: f32 = 128.0;
const GS_MAX: f32 = 255.0;

// `font_glyphs::SDF_RANGE`: the red byte spans ±4 cell units, 128 at the
// fill's own edge. Asserted against the Rust constant by
// `the_shader_constants_are_the_measured_ones`.
const SDF_RANGE: f32 = 4.0;
// `font_glyphs::OUTLINE_RING`: the ring, in cell units, round *in the cell*.
// The cell is a 2:1 horizontal pre-stretch of the engine's 22x44 glyph box, so
// this one number is 1.46 plane units to the sides and 2.92 above and below on
// screen — the measured anisotropy, with no second constant.
const SDF_RING: f32 = 2.125;
// `lycoris_formats::font::TILE_WIDTH`: cell units across one cell.
const SDF_CELL_UNITS: f32 = 32.0;

const SDF_CUT: f32 = 1.0;
// A footprint floor, so a field that has saturated flat — or a degenerate UV
// window — divides by something.
const MIN_FOOTPRINT: f32 = 1.0e-5;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) flags: u32,
    @location(3) @interpolate(flat) uv_rect: vec4<f32>,
    @location(4) @interpolate(flat) palette: vec3<u32>,
}

@vertex
fn vs_main(
    @location(0) pixel: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) colour: vec4<u32>,
    @location(3) flags: u32,
    @location(4) uv_rect: vec4<f32>,
    @location(5) palette: vec3<u32>,
) -> VertexOutput {
    var output: VertexOutput;
    // The legacy compositor's own mapping, with the same y flip: x/W*2-1 and
    // 1-y/H*2, so a pixel rectangle given in top-left coordinates lands on the
    // rows the readback writes in that order.
    output.clip = vec4(pixel.x / canvas.size.x * 2.0 - 1.0,
                       1.0 - pixel.y / canvas.size.y * 2.0,
                       0.0, 1.0);

    output.colour = vec4<f32>(colour);
    output.uv = uv;
    output.flags = flags;

    output.uv_rect = uv_rect;
    output.palette = palette;
    return output;
}

/// A packed `RGBA` word as four 0..255 bytes, the scale everything here is on.
fn unpack_bytes(word: u32) -> vec4<f32> {
    return vec4<f32>(
        f32(word & 0xFFu),
        f32((word >> 8u) & 0xFFu),
        f32((word >> 16u) & 0xFFu),
        f32((word >> 24u) & 0xFFu),
    );
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let cf = input.colour;
    let tex_size=vec2<f32>(textureDimensions(image,0));
    let footprint_tex=max(length(dpdx(input.uv)*tex_size),length(dpdy(input.uv)*tex_size));
    let script_linear=select((input.flags & 256u)!=0u,(input.flags & 512u)!=0u,footprint_tex>1.0);
    // The field read and its two screen-space derivatives are computed for
    // every fragment, before any branch: `textureSample` and `fwidth` have to
    // sit in uniform control flow, and `flags` is a flat per-vertex word that
    // the uniformity analysis cannot treat as uniform. A non-field item pays
    // one extra sample and discards it.
    let size = max(vec2<f32>(textureDimensions(image, 0)), vec2(1.0));
    // Half a texel in from the cell's own UV window, so the linear filter can
    // never reach the neighbouring cell's field across the atlas seam.
    let half_texel = 0.5 / size;
    let low = min(input.uv_rect.xy, input.uv_rect.zw) + half_texel;
    let high = max(input.uv_rect.xy, input.uv_rect.zw) - half_texel;
    let held = clamp(input.uv, min(low, high), max(low, high));
    // At native resolution the sprite samples its own texel centres. Higher
    // desktop resolutions add samples along its boundary: keep their linear
    // footprint inside the authored window, away from neighbouring atlas art.
    let script_filtered=textureSample(image,field_sampler,held)*GS_MAX;
    let raw = textureSample(image, field_sampler, held).r;
    // Cell units, negative inside the fill: `font_glyphs::decode_distance`.
    let distance = (raw * 2.0 - 1.0) * SDF_RANGE;
    // One pixel of the picture, in cell units, measured on the field itself.
    let footprint = max(fwidth(distance), MIN_FOOTPRINT);
    let span = input.uv_rect.z - input.uv_rect.x;
    let column = select(
        0.0,
        (input.uv.x - input.uv_rect.x) / span * SDF_CELL_UNITS,
        abs(span) > MIN_FOOTPRINT,
    );
    let column_footprint = max(fwidth(column), MIN_FOOTPRINT);

    var rgb: vec3<f32>;
    var alpha_byte: f32;
    if (input.flags & FLAG_SDF) != 0u {
        // The tile path's own two regions and its own colours, with the two
        // coverages taken per *pixel* from the field instead of per texel from
        // a box filter: fill where d <= 0, ring where 0 < d <= OUTLINE_RING,
        // each edge antialiased over exactly one pixel footprint.
        let outline = unpack_bytes(input.palette.x);
        let fill_low = unpack_bytes(input.palette.y);
        let fill_high = unpack_bytes(input.palette.z);
        let fill = clamp(0.5 - distance / footprint, 0.0, 1.0);
        let silhouette = clamp(0.5 - (distance - SDF_RING) / footprint, 0.0, 1.0);
        // Nothing is inked left of cell column SDF_CUT.
        let cut = clamp((column - SDF_CUT) / column_footprint + 0.5, 0.0, 1.0);
        var texel_rgb: vec3<f32>;
        var texel_scale: f32;
        if fill <= 0.0 {
            texel_rgb = outline.rgb;
            texel_scale = outline.a;
        } else {
            texel_rgb = mix(fill_low.rgb, fill_high.rgb, vec3(fill));
            texel_scale = mix(fill_low.a, fill_high.a, fill);
        }
        let texel_alpha = silhouette * texel_scale * cut;
        rgb = min(vec3(GS_MAX), floor(texel_rgb * cf.rgb / GS_ONE));
        alpha_byte = min(GS_MAX, floor(texel_alpha * cf.a / GS_ONE));
    } else if (input.flags & FLAG_TEXTURED) != 0u {
        // Rgba8Unorm sampling returns byte/255; multiplying back recovers the
        // exact stored byte for every value a texel can hold.
        // A GS edge can land on a desktop pixel centre. Float interpolation
        // can then round just outside its UV window (the camp Leader label
        // borders opaque atlas art). Keep point samples in that window too.
        let nearest_texel=textureSample(image,image_sampler,held)*GS_MAX;
        let texel=select(nearest_texel,script_filtered,(input.flags&8u)!=0u && script_linear);
        // MODULATE (TFX = 0): C = min(255, (Ct * Cf) >> 7) on every lane.
        rgb = min(vec3(GS_MAX), floor(texel.rgb * cf.rgb / GS_ONE));
        alpha_byte = min(GS_MAX, floor(texel.a * cf.a / GS_ONE));
        if (input.flags & 8u) != 0u {
            let tfx=(input.flags>>4u)&3u;
            let tcc=(input.flags&64u)!=0u;
            if !tcc { alpha_byte=cf.a; }
            if tfx==1u { rgb=texel.rgb; alpha_byte=select(cf.a,texel.a,tcc); }
            if tfx>=2u {
                rgb=min(vec3(GS_MAX),floor(texel.rgb*cf.rgb/GS_ONE)+vec3(cf.a));
                alpha_byte=select(cf.a,texel.a,tcc);
                if tfx==2u && tcc { alpha_byte=min(GS_MAX,texel.a+cf.a); }
            }
        }

    } else {
        // An untextured item is on the plain 0..255 scale, not the 128 = 1.0
        // MODULATE one.
        rgb = min(vec3(GS_MAX), floor(cf.rgb));
        alpha_byte = min(GS_MAX, floor(cf.a));
    }
    // As on the 1.0 = 128 scale. A byte above 128 is real GS over-bright and is
    // clamped by the Rgba8Unorm blend factor; that clamp is the measured
    // deviation recorded in docs/migration/overlay-pass.md.
    let source_alpha = select(alpha_byte,f32((input.flags>>16u)&255u),(input.flags&1024u)!=0u) / GS_ONE;
    var out_rgb = rgb / GS_MAX;
    if (input.flags & FLAG_PREMULTIPLY) != 0u {
        out_rgb = out_rgb * source_alpha;
    }
    // The alpha lane is still produced, because ONE_MINUS_SRC_ALPHA reads it;
    // the colour write mask is what keeps it out of the framebuffer.
    return vec4(out_rgb, source_alpha);
}
