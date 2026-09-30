// PS2 framebuffer colour arithmetic, kept in integer GS byte space.
//
// Everything below works on 0..255 GS bytes, where 128 is 1.0 for a MODULATE
// multiply and for the ALPHA register's C term. Nothing performs an sRGB
// transfer; every attachment is Rgba8Unorm (render-scene-audit.md finding 3).
//
// Exactness: Ct and Cf are whole bytes in 0..255, so Ct*Cf <= 65025 is exact in
// f32 and the divide by 128 is a power of two, which makes floor(Ct*Cf/128) the
// GS's (Ct*Cf)>>7 bit for bit. Cf itself is interpolated, and the interpolation
// is where a float shader stops matching the GS's fixed-point Gouraud walk.
// The GS walks RGBA in screen space; the inspection camera's equal W used to
// hide that a game camera's unequal W made default perspective interpolation
// wrong. The other two documented deviations are in scene_pass.rs: the
// source-alpha blend factor saturates at 1.0 where the GS allows 255/128, and
// the premultiplied source term is rounded once at framebuffer write instead
// of being truncated by >>7 before D is added.

struct Camera {
    clip_rows: array<vec4<f32>, 4>,
    view_rows: array<vec4<f32>, 4>,
    fog: vec4<f32>,
    fog_colour: vec4<f32>,
    eye_world: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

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
// `_$Vu1SphereMapReflectionShader`, second-pass selector 8.
const FLAG_SPHERE_MAP: u32 = 16u;
// Native Add truncates its source contribution before ONE+ONE blending.
const FLAG_GS_ADD_TRUNCATE: u32 = 32u;

// 128 is the GS 1.0. 255 is the byte ceiling every stage clamps to.
const GS_ONE: f32 = 128.0;
const GS_MAX: f32 = 255.0;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    // RGBAQ is Gouraud-walked in GS screen space. Q belongs to ST texture
    // correction only; it never divides the colour lanes. `linear` is WGSL's
    // noperspective interpolation, matching the GS while `uv` below keeps the
    // default perspective correction.
    @location(0) @interpolate(linear) colour: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) flags: u32,
    // The GS fog byte. `linear` is noperspective: the GS walks F across a
    // primitive in screen space, exactly as it walks RGBA, and never divides it
    // by Q. The value emitted per vertex is already the whole byte FTOI4 left.
    @location(3) @interpolate(linear) fog: f32,
    // Selector 8 emits raw (S,T,Q) and the GS walks all three in screen space
    // before dividing ST by Q. Keeping this separate prevents clip.w's ordinary
    // perspective interpolation from replacing the sphere shader's own Q.
    @location(4) @interpolate(linear) sphere_stq: vec3<f32>,
}

@vertex
fn vs_main(
    @location(0) point: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) colour: vec4<u32>,
    @location(3) flags: u32,
    @location(4) normal_world: vec3<f32>,
) -> VertexOutput {
    let v = vec4(point, 1.0);
    var output: VertexOutput;
    output.clip = vec4(dot(camera.clip_rows[0], v), dot(camera.clip_rows[1], v),
                       dot(camera.clip_rows[2], v), dot(camera.clip_rows[3], v));

    output.colour = vec4<f32>(colour);
    output.uv = uv;
    output.sphere_stq = vec3<f32>(uv, 1.0);
    if (flags & FLAG_SPHERE_MAP) != 0u {
        // VU1 0x39B150..0x39B208. The posed normal has already passed through
        // its record's own bone weights and world matrix. Native uses that
        // matrix itself, never an inverse transpose, then normalises here.
        // The 1e-12 guards are inherited from the read-only legacy viewer's
        // sphere_map_uvs. They only define malformed zero-length inputs and the
        // exact projection pole; no retained Queen sample reaches a guard and
        // the value is not a fit to console ST.
        let n = normal_world / max(length(normal_world), 1e-12);
        let to_eye = camera.eye_world.xyz - point;
        let w = to_eye / max(length(to_eye), 1e-12);
        let r = 2.0 * dot(n, w) * n - w;
        let q = sqrt(max(8.0 * (1.0 - r.y), 1e-12));
        // VU1 emits this raw STQ tuple. The fragment stage performs the GS's
        // post-interpolation divide, rather than normalising each vertex here.
        output.sphere_stq = vec3<f32>(r.x + 0.5 * q, r.z + 0.5 * q, q);
    }
    output.flags = flags;
    // VU1 program 0 slots 19D/19E/1A3/1A4/1A8/1AD:
    //   MULAz.w ACC, vf0, vf13     ; A
    //   MADDq.w vf18, vf13, Q      ; A + B * (1/w)
    //   MINIi.w vf18, vf18, 255.0
    //   MAXx.w  vf18, vf18, 0.0
    //   FTOI4   -> the GS reads bits 4..11, so the 16 divides straight out.
    // A non-positive w never reaches the raster (near_clip rejected it); the
    // clamp below keeps the lane defined rather than propagating an infinity.
    output.fog = 255.0;
    if (flags & FLAG_FOGGED) != 0u && camera.fog.z != 0.0 && output.clip.w > 0.0 {
        output.fog = floor(clamp(camera.fog.x + camera.fog.y / output.clip.w, 0.0, GS_MAX));
    }
    return output;
}

fn resolved_texture_coordinate(input: VertexOutput) -> vec2<f32> {
    if (input.flags & FLAG_SPHERE_MAP) != 0u {
        return input.sphere_stq.xy / input.sphere_stq.z;
    }
    return input.uv;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let cf = input.colour;
    var rgb: vec3<f32>;
    var alpha_byte: f32;
    if (input.flags & FLAG_TEXTURED) != 0u {
        // Rgba8Unorm sampling returns byte/255; multiplying back recovers the
        // exact stored byte for every value a texel can hold.
        let texel = textureSample(image, image_sampler, resolved_texture_coordinate(input)) * GS_MAX;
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
    // this differs from the hardware's fixed-point walk (fog.md, deviations).
    if (input.flags & FLAG_FOGGED) != 0u && camera.fog.z != 0.0 {
        let f = floor(clamp(input.fog, 0.0, GS_MAX));
        rgb = min(vec3(GS_MAX),
                  floor((rgb * f + camera.fog_colour.rgb * (GS_MAX - f)) / 256.0));
    }
    if (input.flags & FLAG_ALPHA_TEST) != 0u && alpha_byte < 1.0 {
        discard;
    }
    // As on the 1.0 = 128 scale. Values above 1.0 are real GS over-bright and
    // are clamped by the Rgba8Unorm target; that clamp is the measured
    // deviation recorded in docs/migration/scene-pass.md.
    let source_alpha = alpha_byte / GS_ONE;
    var out_rgb = rgb / GS_MAX;
    if (input.flags & FLAG_PREMULTIPLY) != 0u {
        if (input.flags & FLAG_GS_ADD_TRUNCATE) != 0u {
            // GS Add truncates the integer-byte source contribution before
            // fixed-function ONE+ONE adds the destination.
            out_rgb = floor(rgb * alpha_byte / GS_ONE) / GS_MAX;
        } else {
            out_rgb = out_rgb * source_alpha;
        }
    }
    return vec4(out_rgb, source_alpha);
}
