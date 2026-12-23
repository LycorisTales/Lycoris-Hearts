// GS framebuffer colour arithmetic, kept in integer GS byte space: 0..255
// bytes, where 128 is 1.0 for a MODULATE multiply and the ALPHA register's C
// term. Nothing performs an sRGB transfer; every attachment is Rgba8Unorm.
//
// Ct and Cf are whole bytes, so Ct*Cf <= 65025 is exact in f32 and
// floor(Ct*Cf/128) is the GS's (Ct*Cf)>>7 bit for bit; only the interpolated
// Cf departs from the GS's fixed-point screen-space walk. Add and Subtract
// quantize their source contributions before hardware blending. Alpha reads
// the preceding destination through fs_feedback and performs its signed GS
// shift before adding D. All four channels store native bytes/255; As/128
// remains only the RGB blending multiplier.

struct Camera {
    clip_rows: array<vec4<f32>, 4>,
    view_rows: array<vec4<f32>, 4>,
    // x, y: fog A and B; z: fog on; w: Settings' Cut-out Edges (1 = Smooth).
    fog: vec4<f32>,
    fog_colour: vec4<f32>,
    // xyz eye; w the game camera's far plane (0 for inspection).
    eye_world: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;
// Source and output attachments are distinct. The host specializes these
// placeholders for a plain or multisampled destination, matching the target.
@group(2) @binding(0) var destination: GS_DESTINATION_TEXTURE;

// PRIM.TME: this record samples a texture at all.
const FLAG_TEXTURED: u32 = 1u;
// The blend equation's source factor is applied here, not by the fixed-function
// source factor, because the recorded equations pair (ONE, ONE_MINUS_SRC_ALPHA)
// / (ONE, ONE) with a shader-side Cs*As.
const FLAG_PREMULTIPLY: u32 = 2u;
// TEST_1 ATE=1, ATST=GREATER, AREF=0: discard a fragment whose GS alpha byte is
// zero. See AlphaTestPolicy in scene_pass.rs for why this is a named policy.
const FLAG_ALPHA_TEST: u32 = 4u;

const FLAG_FOGGED: u32 = 8u;
// The sphere-map reflection shaders, second-pass selectors 22 and 28. The
// object-eye one (22) carries its object's world origin in `island.xyz` with
// `island.w` = 1; the vertex-eye one (28) leaves those lanes zero.
const FLAG_SPHERE_MAP: u32 = 16u;
// Add truncates its source contribution before ONE+ONE blending.
const FLAG_GS_ADD_TRUNCATE: u32 = 32u;
// floor(-Cs*As/128) is -ceil(Cs*As/128), including non-integral products.
const FLAG_GS_SUBTRACT_CEIL: u32 = 64u;
// Program 3 emits GS POINT. Host triangles cover its one native raster pixel.
const FLAG_PARTICLE_POINT: u32 = 128u;
// The node's framebuffer-alpha flag sets FBA_1. This affects the written
// alpha byte after pixel tests and RGB blending, never their As.
const FLAG_FRAMEBUFFER_ALPHA: u32 = 256u;
// The screen-UV shader over the filter texture: ST is the vertex's own
// projected position in the frame captured before bucket 8. The bound image is that
// capture at target resolution, so the texel is its pixel under the fragment.
const FLAG_SCREEN_CAPTURE: u32 = 512u;
// TEST_1 DATE=1, DATM=1 (destination-alpha mode 2: mesh node flag 0x400, or a
// projected shadow node with its force-alpha byte set): a pixel is drawn only where the
// destination alpha byte's bit 7 is set. The host reads that byte from the
// destination snapshot captured before this record's layer.
const FLAG_DESTINATION_ALPHA_TEST: u32 = 1024u;
// Program 4 (line particles) emits a GS LINESTRIP. Each host
// segment is a quad whose vertices carry the other end in `normal_world` and
// their side in `uv.x`; it is widened to one native raster pixel here.
const FLAG_PARTICLE_LINE: u32 = 2048u;
// Program 8 (filter-sprite particles): ST/Q is the filter-texture
// capture's position for clip.xy scaled by `uv_scale * (Sx, Sy)` (VU 0x26),
// carried per vertex in `normal_world.xy` and walked in `sphere_stq.xy`.
const FLAG_PARTICLE_FILTER: u32 = 4096u;
// The projector pass (the projection shader): `normal_world` carries the
// shader's (s, t, q); the standard polygonizer multiplies it by Q = 1/w and
// the GS walks it in screen space before dividing S and T by Q.
const FLAG_PROJECTOR: u32 = 8192u;
// The island lanes are live: a filtered tap stays inside the UV island.
const FLAG_UV_ISLAND: u32 = 16384u;
const FLAG_DESTINATION_ADD: u32 = 131072u;
// The bound image is the last finished picture. `normal_world` carries the
// world point whose place on screen this vertex samples it at; that place is
// walked linearly across the screen (Q = 1) and read through the display
// buffer's geometry. The texture gives colour only: alpha is the vertex's.
const FLAG_DISPLAYED_FRAME: u32 = 32768u;
// With FLAG_DISPLAYED_FRAME: the texture is the frame being drawn, read at
// the sample point's own place.
const FLAG_DRAWING_FRAME: u32 = 65536u;

// 128 is the GS 1.0. 255 is the byte ceiling every stage clamps to.
const GS_ONE: f32 = 128.0;
// Smooth cut-outs (Settings' Cut-out Edges, a host presentation choice): the
// edge is where the filtered alpha falls to this fraction of the most opaque of
// the four texels it filters. A region of any even, nonzero alpha (a faint
// glass fill, a crystal drawn opaque from low alpha) stays whole, as under the
// hard `alpha > 0` test; only a falling edge moves. A quarter keeps shapes
// close to the hard test's, which reach a whole texel past the last opaque one.
const SMOOTH_CUTOUT_FRACTION: f32 = 0.25;
// The native draw grid, the one the particle POINT snap below also uses.
const NATIVE_DRAW: vec2<f32> = vec2(576.0, 416.0);
const GS_MAX: f32 = 255.0;

// How much of this pixel a smooth cut-out's edge covers; 1 everywhere else.
var<private> cutout_coverage: f32 = 1.0;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    // RGBAQ is Gouraud-walked in GS screen space. Q belongs to ST texture
    // correction only; it never divides the colour lanes. `linear` is WGSL's
    // noperspective interpolation, matching the GS while `uv` below keeps the
    // default perspective correction.
    @location(0) @interpolate(linear) colour: vec4<f32>,
    // The GS walks STQ only over pixels whose centre the primitive covers, so
    // a texture coordinate is never read outside its triangle. Host MSAA also
    // shades pixels whose centre lies outside (any covered sample), and
    // centre sampling extrapolates ST past the edge: across a mirrored face
    // seam at u ~ 0.99 (1491 MorphObject, REPEAT) that wraps to the hair at
    // u = 0 and draws a dotted line down the face. `centroid` evaluates at a
    // covered sample instead; with one sample it is the centre, unchanged.
    @location(1) @interpolate(perspective, centroid) uv: vec2<f32>,
    @location(2) @interpolate(flat) flags: u32,
    // The GS fog byte. `linear` is noperspective: the GS walks F across a
    // primitive in screen space, exactly as it walks RGBA, and never divides it
    // by Q. The value emitted per vertex is already the whole byte FTOI4 left.
    @location(3) @interpolate(linear) fog: f32,
    // The sphere map emits raw (S,T,Q) and the GS walks all three in screen space
    // before dividing ST by Q. Keeping this separate prevents clip.w's ordinary
    // perspective interpolation from replacing the sphere shader's own Q.
    // Centroid for the same reason as `uv`.
    @location(4) @interpolate(linear, centroid) sphere_stq: vec3<f32>,
    @location(5) view_depth: f32,
    // Normalized device position, walked linearly in screen space, so the
    // alpha test can find the native pixel a fragment belongs to. Location 6
    // is the ordered-Alpha collector's.
    @location(7) @interpolate(linear) ndc: vec2<f32>,
    // The UV island's lowest and highest u, then v. Every corner of a
    // triangle carries the same box and it is read flat, so an island edge on
    // a texel boundary stays exactly on it at every pixel.
    @location(8) @interpolate(flat) island: vec4<f32>,
}

@vertex
fn vs_main(
    @location(0) point: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) colour: vec4<u32>,
    @location(3) flags: u32,
    @location(4) normal_world: vec3<f32>,
    @location(5) island: vec4<f32>,
) -> VertexOutput {
    let v = vec4(point, 1.0);
    var output: VertexOutput;
    output.clip = vec4(dot(camera.clip_rows[0], v), dot(camera.clip_rows[1], v),
                       dot(camera.clip_rows[2], v), dot(camera.clip_rows[3], v));
    if (flags & FLAG_PARTICLE_POINT) != 0u && output.clip.w > 0.0 {
        // The GS POINT raster drops XY's four fractional bits. Snap once at
        // the native 576x416 draw grid, then emit its pixel's corners; camera
        // distance, SSFPARTICLE width and texture scale cannot enlarge it.
        let half_size = vec2<f32>(288.0, 208.0);
        let ndc = output.clip.xy / output.clip.w;
        let pixel = floor(vec2<f32>(ndc.x + 1.0, 1.0 - ndc.y) * half_size);
        let corner = (pixel + normal_world.xy) / half_size;
        output.clip.x = (corner.x - 1.0) * output.clip.w;
        output.clip.y = (1.0 - corner.y) * output.clip.w;
    }
    if (flags & FLAG_PARTICLE_LINE) != 0u {
        // The line program stores a vertex with ADC when either end of its
        // segment fails CLIPw, so a segment with an end
        // behind the eye draws nothing: both ends stay unwidened and the quad
        // has no area. Otherwise widen by half a native pixel on each side,
        // perpendicular to the projected segment on the 576x416 grid.
        let o = vec4(normal_world, 1.0);
        let other = vec4(dot(camera.clip_rows[0], o), dot(camera.clip_rows[1], o),
                         dot(camera.clip_rows[2], o), dot(camera.clip_rows[3], o));
        if output.clip.w > 0.0 && other.w > 0.0 {
            let half_size = vec2<f32>(288.0, 208.0);
            let here = output.clip.xy / output.clip.w * half_size;
            let there = other.xy / other.w * half_size;
            let delta = there - here;
            let span = length(delta);
            if span > 0.0 {
                let side = vec2(-delta.y, delta.x) / span * (0.5 * uv.x) / half_size;
                output.clip.x += side.x * output.clip.w;
                output.clip.y += side.y * output.clip.w;
            }
        }
    }
    output.ndc = select(vec2(0.0), output.clip.xy / output.clip.w, output.clip.w > 0.0);

    output.view_depth = dot(camera.view_rows[2], v);
    output.colour = vec4<f32>(colour);
    output.uv = uv;
    output.island = island;
    output.sphere_stq = vec3<f32>(uv, 1.0);
    if (flags & FLAG_PARTICLE_FILTER) != 0u {
        // The same scale on every corner, so the walk returns it unchanged.
        output.sphere_stq = vec3<f32>(normal_world.xy, 1.0);
    }
    if (flags & FLAG_SPHERE_MAP) != 0u {
        // The sphere-map VU1 program. The posed normal has already passed
        // through its record's own bone weights and world matrix, used as is
        // (never an inverse transpose), then normalised here. The 1e-12
        // guards only define malformed zero-length inputs and the exact
        // projection pole.
        let n = normal_world / max(length(normal_world), 1e-12);
        // The object-eye shader reflects one direction for the whole record,
        // from the object's origin to the eye; the vertex-eye shader the
        // direction from this vertex.
        let eye_from = select(point, island.xyz, island.w != 0.0);
        let to_eye = camera.eye_world.xyz - eye_from;
        let w = to_eye / max(length(to_eye), 1e-12);
        let r = 2.0 * dot(n, w) * n - w;
        let q = sqrt(max(8.0 * (1.0 - r.y), 1e-12));
        // VU1 emits this raw STQ tuple. The fragment stage performs the GS's
        // post-interpolation divide, rather than normalising each vertex here.
        output.sphere_stq = vec3<f32>(r.x + 0.5 * q, r.z + 0.5 * q, q);
    }
    if (flags & FLAG_PROJECTOR) != 0u && output.clip.w != 0.0 {
        output.sphere_stq = normal_world / output.clip.w;
    }
    if (flags & FLAG_DISPLAYED_FRAME) != 0u {
        let s = vec4(normal_world, 1.0);
        let at = vec4(dot(camera.clip_rows[0], s), dot(camera.clip_rows[1], s),
                      dot(camera.clip_rows[2], s), dot(camera.clip_rows[3], s));
        output.sphere_stq = vec3(select(vec2(0.0), at.xy / at.w, at.w != 0.0), 1.0);
    }
    output.flags = flags;
    // VU1 program 0's fog:
    //   MULAz.w ACC, vf0, vf13     ; A
    //   MADDq.w vf18, vf13, Q      ; A + B * (1/w)
    //   MINIi.w vf18, vf18, 255.0
    //   MAXx.w  vf18, vf18, 0.0
    //   FTOI4   -> the GS reads bits 4..11, so the 16 divides straight out.
    // A non-positive w reaches the raster only in a scissoring mesh's
    // near-crossing triangle. That corner keeps fog 255, as the polygonizer
    // gives a vertex behind the eye, and its ndc above is a placeholder (0, 0);
    // the clamp below keeps the lane defined rather than propagating an
    // infinity.
    output.fog = 255.0;
    if (flags & FLAG_FOGGED) != 0u && camera.fog.z != 0.0 && output.clip.w > 0.0 {
        output.fog = floor(clamp(camera.fog.x + camera.fog.y / output.clip.w, 0.0, GS_MAX));
    }
    return output;
}

// The texture coordinate before any island clamp. Its change across a pixel
// is the tap's footprint, which picks the mip level.
fn footprint_texture_coordinate(input: VertexOutput) -> vec2<f32> {
    if (input.flags & (FLAG_SPHERE_MAP | FLAG_PROJECTOR)) != 0u {
        return input.sphere_stq.xy / input.sphere_stq.z;
    }
    return input.uv;
}

fn resolved_texture_coordinate(input: VertexOutput) -> vec2<f32> {
    if (input.flags & (FLAG_SPHERE_MAP | FLAG_PROJECTOR)) != 0u {
        return input.sphere_stq.xy / input.sphere_stq.z;
    }
    if (input.flags & FLAG_UV_ISLAND) != 0u {
        // A filtered tap reads the next texel once it passes a texel's
        // centre. Past its island's edge that texel is another island's:
        // Jiorus's mirrored face drew the moustache's grey down its centre
        // line. The tap stays between its island's first and last texel
        // centres, as a clamp to that island's edge would hold it; inside,
        // and so for every tap that does not reach an edge texel's outer
        // half, the coordinate is unchanged.
        let size = vec2<f32>(textureDimensions(image));
        let first_cell = floor(input.island.xz * size);
        let low = first_cell + 0.5;
        let high = max(ceil(input.island.yw * size) - 0.5, low);
        let position = input.uv * size;
        // An axis on which the island lies inside one texel cell, such as a
        // cap mapped to a single texel row, has no texels of its own: its
        // taps blend the texels around that coordinate, unclamped.
        let one_cell = first_cell == floor(input.island.yw * size);
        return select(clamp(position, low, high), position, one_cell) / size;
    }
    return input.uv;
}

// Where in the picture a displayed-frame sample at `ndc` reads, as a fraction
// of the picture. The display buffer holds the 512x416 frame stretched to 448
// lines, and the draw reads it with the frame's own offsets, 16 lines apart:
// frame row r is display row r + 16. Taps are held to display columns 0..510
// and rows 0..414.
fn displayed_frame_source(ndc: vec2<f32>) -> vec2<f32> {
    let frame = vec2((ndc.x * 0.5 + 0.5) * 512.0, (0.5 - ndc.y * 0.5) * 416.0);
    let display = clamp(frame + vec2(-0.5, 15.5), vec2(0.0), vec2(510.0, 414.0));
    // Display row b shows frame row b * 416 / 448 (texel centres).
    let source = vec2(display.x, display.y * 416.0 / 448.0);
    return (source + 0.5) / vec2(512.0, 416.0);
}

// Where in the picture a sample of the frame being drawn at `ndc` reads, as a
// fraction of the picture: the 512x416 frame itself, with taps held to
// columns 0..510 and rows 0..414.
fn drawing_frame_source(ndc: vec2<f32>) -> vec2<f32> {
    let frame = vec2((ndc.x * 0.5 + 0.5) * 512.0, (0.5 - ndc.y * 0.5) * 416.0);
    let source = clamp(frame - vec2(0.5), vec2(0.0), vec2(510.0, 414.0));
    return (source + 0.5) / vec2(512.0, 416.0);
}

// Source colour and alpha after texture, fog, and tests, still in GS bytes.
fn shade_fragment(input: VertexOutput) -> vec4<f32> {
    // Cameras share native 24-bit GS Z, while each retains its own far plane.
    // Perspective-interpolated view Z preserves that clipping boundary.
    if camera.eye_world.w > 0.0 && input.view_depth > camera.eye_world.w {
        discard;
    }
    let cf = input.colour;
    // Texel-space position and its per-pixel footprint, taken in uniform
    // control flow for the alpha test below.
    let texel_position = resolved_texture_coordinate(input) * vec2<f32>(textureDimensions(image));
    let texel_footprint = fwidth(texel_position);
    let texel_dx = dpdx(texel_position);
    let texel_dy = dpdy(texel_position);
    // The same position on the native 576x416 draw grid, and how far one
    // host pixel moves along it.
    let native = vec2((input.ndc.x * 0.5 + 0.5) * NATIVE_DRAW.x,
                      (0.5 - input.ndc.y * 0.5) * NATIVE_DRAW.y);
    let native_step = vec2(dpdx(native.x), dpdy(native.y));
    // The mip level follows the unclamped coordinate. The island clamp holds
    // a tap still along an island's edge; its own derivatives would read that
    // as no footprint and drop those pixels alone to the base level.
    let footprint = footprint_texture_coordinate(input);
    let footprint_dx = dpdx(footprint);
    let footprint_dy = dpdy(footprint);
    var rgb: vec3<f32>;
    var alpha_byte: f32;
    // The texture's own alpha at the base level, for smooth cut-outs.
    var texture_alpha = 0.0;
    if (input.flags & FLAG_TEXTURED) != 0u {
        // Rgba8Unorm sampling returns byte/255; multiplying back recovers the
        // exact stored byte for every value a texel can hold.
        var texel = textureSampleGrad(
            image, image_sampler, resolved_texture_coordinate(input), footprint_dx, footprint_dy) * GS_MAX;
        if (input.flags & FLAG_ALPHA_TEST) != 0u {
            // The GS samples with MXL 0, so an alpha-tested cut-out's coverage
            // is the base level's. A host mip chain spreads each transparent
            // border by 2^level texels (the Jack's House clock hand drawn as
            // a white bar); where the mip is more transparent than the base,
            // keep the base texel. Interiors keep the mipped colour.
            let base = textureSampleLevel(image, image_sampler, resolved_texture_coordinate(input), 0.0) * GS_MAX;
            if texel.a < base.a || base.a < 1.0 {
                texel = base;
            }
            texture_alpha = base.a;
        }
        if (input.flags & FLAG_SCREEN_CAPTURE) != 0u {
            var pixel = input.clip.xy;
            if (input.flags & FLAG_PARTICLE_FILTER) != 0u
                && native_step.x != 0.0 && native_step.y != 0.0 {
                // ST/Q = the capture UV of scale * clip.xy / clip.w: the pixel
                // under the scaled position. Scaling about the view axis moves
                // the sample by ndc * (scale - 1), turned into host pixels by
                // this fragment's own native-grid step, so any viewport,
                // picture size or aspect maps the same way. CLAMP_1 is 0x5
                // (WMS = WMT = CLAMP). `uv` holds
                // the engine's VU 0x27 offset already in native GS pixels.
                let moved = input.ndc * (input.sphere_stq.xy - vec2(1.0));
                pixel += (vec2(moved.x * 288.0, -moved.y * 208.0) + input.uv) / native_step;
            }
            let last = vec2<f32>(textureDimensions(image)) - vec2(1.0);
            let texel_xy = vec2<i32>(clamp(floor(pixel), vec2(0.0), last));
            texel = round(textureLoad(image, texel_xy, 0) * GS_MAX);
        }
        if (input.flags & FLAG_DISPLAYED_FRAME) != 0u {
            // The picture's place in the image: this fragment's own
            // native-grid step gives the viewport, so any picture size,
            // aspect or viewport maps the same way.
            let size = vec2<f32>(textureDimensions(image));
            var extent = size;
            var origin = vec2(0.0);
            if native_step.x != 0.0 && native_step.y != 0.0 {
                extent = NATIVE_DRAW / native_step;
                origin = input.clip.xy - native / native_step;
            }
            var source = displayed_frame_source(input.sphere_stq.xy);
            if (input.flags & FLAG_DRAWING_FRAME) != 0u {
                source = drawing_frame_source(input.sphere_stq.xy);
            }
            let at = (origin + source * extent) / size;
            texel = vec4(textureSampleLevel(image, image_sampler, at, 0.0).rgb * GS_MAX, GS_ONE);
        }
        // MODULATE (TFX = 0): C = min(255, (Ct * Cf) >> 7) on every lane.
        rgb = min(vec3(GS_MAX), floor(texel.rgb * cf.rgb / GS_ONE));
        alpha_byte = min(GS_MAX, floor(texel.a * cf.a / GS_ONE));
    } else {
        // Untextured records are on the plain 0..255 scale, not the 128 = 1.0
        // MODULATE one (SHADOW_RGB_SCALE 255 vs SHADOW_COLOUR_SCALE 128).
        rgb = min(vec3(GS_MAX), floor(cf.rgb));
        alpha_byte = min(GS_MAX, floor(cf.a));
    }
    // Fogging sits between the texture function and the pixel tests in the GS
    // pixel pipeline, so it happens here — before the alpha test and before the
    // alpha blend, whose source term is therefore the fogged colour. Alpha is
    // never fogged: the stage writes the three colour lanes only.
    //
    //   Cv = (C * F + FOGCOL * (255 - F)) >> 8
    //
    // Every term is a whole byte, so C*F <= 65025 and the sum <= 130050 are
    // exact in f32 and the divide by 256 is a power of two: floor() is the >>8
    // bit for bit. The interpolated F is floored first, which is the one place
    // this differs from the hardware's fixed-point walk.
    if (input.flags & FLAG_FOGGED) != 0u && camera.fog.z != 0.0 {
        let f = floor(clamp(input.fog, 0.0, GS_MAX));
        rgb = min(vec3(GS_MAX),
                  floor((rgb * f + camera.fog_colour.rgb * (GS_MAX - f)) / 256.0));
    }
    // The camera setup's TEX1_1 0x61 filters bilinearly, and ATST GREATER 0 tests
    // that filtered alpha once per native pixel, at the pixel's integer
    // coordinate. Magnified on the host, the extra fragments between an opaque
    // and a transparent texel would pass and widen a cut-out by a texel (the
    // Jack's House clock hand), so test the filtered alpha at the native
    // pixel's own sample instead. That is not the nearest texel: a texture
    // magnified natively too keeps every native pixel whose sample has
    // alpha, as on the mirrored seam of the Limit Break logo's EyeFlashRing1
    // (2271), whose last texel column is clear. Colour stays filtered at the
    // host pixel and minified draws keep the filtered test.
    var test_alpha = alpha_byte;
    let cut_out = (input.flags & (FLAG_TEXTURED | FLAG_ALPHA_TEST | FLAG_SCREEN_CAPTURE))
        == (FLAG_TEXTURED | FLAG_ALPHA_TEST);
    if cut_out && camera.fog.w != 0.0 {
        // Smooth: the edge is where the base texture's filtered alpha crosses
        // its threshold (SMOOTH_CUTOUT_FRACTION) at this host pixel, not the
        // native pixel's sample, so it is a clean line at any resolution. Its coverage of
        // the pixel (the alpha's distance from the threshold over its change
        // across one pixel) keeps that many MSAA samples. The change is taken
        // from explicit-level samples one pixel over, so no derivative runs
        // in this branch.
        let dimensions = vec2<f32>(textureDimensions(image));
        let here = textureSampleLevel(image, image_sampler, texel_position / dimensions, 0.0).a;
        let across = textureSampleLevel(
            image, image_sampler, (texel_position + texel_dx) / dimensions, 0.0).a;
        let down = textureSampleLevel(
            image, image_sampler, (texel_position + texel_dy) / dimensions, 0.0).a;
        let width = max((abs(across - here) + abs(down - here)) * GS_MAX, 1.0);
        let texels = textureGather(3, image, image_sampler, texel_position / dimensions) * GS_MAX;
        let threshold = max(
            1.0, SMOOTH_CUTOUT_FRACTION * max(max(texels.x, texels.y), max(texels.z, texels.w)));
        cutout_coverage = clamp((texture_alpha - threshold) / width + 0.5, 0.0, 1.0);
        if cutout_coverage <= 0.0 {
            discard;
        }
    } else if cut_out && max(texel_footprint.x, texel_footprint.y) < 1.0 {
        var sample = texel_position;
        if native_step.x != 0.0 && native_step.y != 0.0 {
            let to_sample = floor(native) - native;
            sample += texel_dx * (to_sample.x / native_step.x)
                + texel_dy * (to_sample.y / native_step.y);
        }
        let dimensions = vec2<f32>(textureDimensions(image));
        // The native sample can lie outside this primitive, past a silhouette
        // edge, where the GS draws nothing for that pixel. Inside a texture
        // tile that extrapolation only reaches neighbouring texels, but where
        // its bilinear footprint crosses a tile edge REPEAT wraps it onto the
        // texture's opposite edge (map 680's Plane01 town card: its
        // transparent top rows wrapped onto its opaque bottom row drew lines
        // in the sky). There the host pixel's own filtered alpha stands.
        let own_low = floor((texel_position - 0.5) / dimensions);
        let own_high = floor((texel_position + 0.5) / dimensions);
        let sample_low = floor((sample - 0.5) / dimensions);
        let sample_high = floor((sample + 0.5) / dimensions);
        let same_tile = all(floor(sample / dimensions) == floor(texel_position / dimensions));
        let new_wrap = any((sample_low != sample_high) & (own_low == own_high));
        if same_tile && !new_wrap {
            let native_alpha = round(
                textureSampleLevel(image, image_sampler, sample / dimensions, 0.0).a * GS_MAX);
            test_alpha = min(GS_MAX, floor(native_alpha * cf.a / GS_ONE));
        }
    }
    if (input.flags & FLAG_ALPHA_TEST) != 0u && test_alpha < 1.0 {
        discard;
    }
    return vec4(rgb, alpha_byte);
}

fn framebuffer_alpha(source_alpha: f32, flags: u32) -> f32 {
    var byte = u32(source_alpha);
    if (flags & FLAG_FRAMEBUFFER_ALPHA) != 0u { byte |= 128u; }
    return f32(byte) / GS_MAX;
}

// The samples a smooth cut-out's edge covers, lowest first; every sample
// elsewhere. One sample keeps the pixel at half coverage, the threshold.
fn cutout_mask() -> u32 {
    let samples = GS_SAMPLE_COUNT;
    var mask = 0u;
    for (var sample = 0u; sample < samples; sample += 1u) {
        if cutout_coverage > (f32(sample) + 0.5) / f32(samples) {
            mask |= 1u << sample;
        }
    }
    return mask;
}

struct SceneOutput {
    @location(0) colour: vec4<f32>,
    @builtin(sample_mask) mask: u32,
}

// The DATE/DATM1 test: false only for a DATE record over a destination byte
// below 128. Like the GS, it follows the alpha test and decides before any
// colour, alpha or depth write.
fn date_test_passes(previous: vec4<f32>, flags: u32) -> bool {
    return (flags & FLAG_DESTINATION_ALPHA_TEST) == 0u || round(previous.a * GS_MAX) >= 128.0;
}

@fragment
fn fs_main(input: VertexOutput) -> SceneOutput {
    return hardware_blend_output(input, shade_fragment(input));
}

// Opaque, Add and Subtract records with DATE=1, DATM=1. RGB blending stays
// fixed-function; only the test reads this sample of the snapshot.
@fragment
fn fs_destination_alpha(input: VertexOutput GS_SAMPLE_PARAM) -> SceneOutput {
    let source = shade_fragment(input);
    let previous = textureLoad(destination, vec2<i32>(input.clip.xy), GS_SAMPLE_INDEX);
    if !date_test_passes(previous, input.flags) {
        discard;
    }
    return hardware_blend_output(input, source);
}

// The colour fs_main hands fixed-function blending for `source`.
fn hardware_blend_output(input: VertexOutput, source: vec4<f32>) -> SceneOutput {
    // Source alpha is the RGB coefficient, independent of the stored byte.
    let source_alpha = source.a / GS_ONE;
    var out_rgb = source.rgb / GS_MAX;
    if (input.flags & FLAG_DESTINATION_ADD) != 0u {
        out_rgb = vec3<f32>(source_alpha);
    } else if (input.flags & FLAG_PREMULTIPLY) != 0u {
        if (input.flags & FLAG_GS_ADD_TRUNCATE) != 0u {
            // GS Add truncates the integer-byte source contribution before
            // fixed-function ONE+ONE adds the destination.
            out_rgb = floor(source.rgb * source.a / GS_ONE) / GS_MAX;
        } else if (input.flags & FLAG_GS_SUBTRACT_CEIL) != 0u {
            // ReverseSubtract then computes Cd - ceil(Cs*As/128), which is
            // Cd + ((-Cs*As)>>7). Clipping a contribution above 255 at the
            // normalized source input is equivalent to the final zero clamp.
            out_rgb = ceil(source.rgb * source.a / GS_ONE) / GS_MAX;
        } else {
            out_rgb = out_rgb * source_alpha;
        }
    }
    return SceneOutput(vec4(out_rgb, framebuffer_alpha(source.a, input.flags)), cutout_mask());
}

// Alpha in fixed-function blending (ONE, ONE_MINUS_SRC_ALPHA) without a
// second blend source: the output alpha carries the coefficient, and the
// blend state keeps the frame's alpha byte.
@fragment
fn fs_hardware_alpha(input: VertexOutput) -> SceneOutput {
    let source = shade_fragment(input);
    let coefficient = clamp(source.a / GS_ONE, 0.0, 1.0);
    return SceneOutput(vec4(source.rgb / GS_MAX * coefficient, coefficient), cutout_mask());
}

// The GS Alpha equation over one destination value.
fn feedback_blend(input: VertexOutput, source: vec4<f32>, previous: vec4<f32>) -> SceneOutput {
    // Rgba8Unorm stores whole destination bytes. Round only the normalized
    // texture decode; the GS multiply itself uses a signed arithmetic shift.
    let cs = vec3<i32>(source.rgb);
    let cd = vec3<i32>(round(previous.rgb * GS_MAX));
    let alpha = i32(source.a);
    let difference = select(cs - cd, cd, (input.flags & FLAG_DESTINATION_ADD) != 0u);
    let product = difference * vec3<i32>(alpha);
    let rgb = clamp((product >> vec3<u32>(7u)) + cd, vec3<i32>(0), vec3<i32>(255));
    return SceneOutput(
        vec4(vec3<f32>(rgb) / GS_MAX, framebuffer_alpha(source.a, input.flags)),
        cutout_mask(),
    );
}

// Multisampled Alpha, shaded once per pixel where every destination sample
// holds the same value: one blended colour is then exact for each covered
// sample. Elsewhere it discards, and fs_feedback draws those samples one by
// one in a second draw that the stencil limits to them.
@fragment
fn fs_feedback_pixel(input: VertexOutput) -> SceneOutput {
    let source = shade_fragment(input);
    let pixel = vec2<i32>(input.clip.xy);
    let previous = textureLoad(destination, pixel, 0);
    for (var sample = 1u; sample < GS_SAMPLE_COUNT; sample += 1u) {
        if any(textureLoad(destination, pixel, i32(sample)) != previous) {
            discard;
        }
    }
    if !date_test_passes(previous, input.flags) {
        discard;
    }
    return feedback_blend(input, source, previous);
}

@fragment
fn fs_feedback(input: VertexOutput GS_SAMPLE_PARAM) -> SceneOutput {
    let source = shade_fragment(input);
    let previous = textureLoad(destination, vec2<i32>(input.clip.xy), GS_SAMPLE_INDEX);
    if !date_test_passes(previous, input.flags) {
        discard;
    }
    return feedback_blend(input, source, previous);
}
