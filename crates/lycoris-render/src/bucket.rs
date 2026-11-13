use lycoris_assets::renderer_colour::RendererColour;
use lycoris_formats::fps::TransparencyHeader;
use std::io;

/// Bucket 0: painted first and never sorted, in object-creation order. This is
/// the majority of every map and every character on the disc.
pub const UNSORTED_DEFAULT: u8 = 0;
/// Bucket 2: the sorted default for a mesh whose header `+0x04` is non-zero.
pub const OPAQUE_DEFAULT: u8 = 2;
/// Bucket 7: node `+0x1C` bit 0x1000, the forced-transparent flag.
pub const BLENDED_DEFAULT: u8 = 7;
/// Bucket 8: mesh header `+0x54` bit 0, the clip-to-UV projection.
pub const SPECIAL_TEXTURE: u8 = 8;
/// Bucket 10: the renderer's runtime layer flag, which the file cannot predict.
pub const RUNTIME_LAYER: u8 = 10;
/// Bucket 12: a screen-locked node, decided before any transparency test.
pub const SCREEN_LOCKED: u8 = 12;
/// Buckets 0..=12.
pub const BUCKET_COUNT: u8 = 13;

pub const SORTED_BUCKETS: [u8; 5] = [2, 3, 5, 7, 10];

pub fn is_sorted(bucket: u8) -> bool {
    SORTED_BUCKETS.contains(&bucket)
}

pub const SORT_IS_DESCENDING_AND_UNSTABLE: bool = true;

pub fn layer_select(kind: u8) -> Option<u8> {
    match kind {
        2 => Some(1),
        3 => Some(3),
        4 => Some(6),
        5 => Some(8),
        6 => Some(11),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BucketInputs {
    pub screen_locked: bool,

    pub fade_object_active: bool,
    /// The object's forced-transparent flag, from SSF node `+0x1C` bit 0x1000.
    pub forced_transparent: bool,
    /// The renderer's runtime layer flag (bit 4 of its flag byte).
    pub runtime_layer: bool,

    pub extend_transparent: bool,
    /// The mesh's FPS header fields, absent when the object has no FPS body.
    pub header: Option<TransparencyHeader>,
}

pub fn assign(inputs: BucketInputs) -> io::Result<u8> {
    if inputs.screen_locked {
        return Ok(SCREEN_LOCKED);
    }
    if inputs.fade_object_active {
        return Ok(SPECIAL_TEXTURE);
    }
    // Bit 3 of the flag byte is the recompute flag; the constructor sets it, so the
    // base rule computes rather than returning a cached byte. Bit 4 is the
    // runtime layer flag the derived rule cannot see.
    let mut renderer = RendererColour::from_constructor(0, 0);
    renderer.transparency_210 = u8::from(inputs.extend_transparent);
    if inputs.runtime_layer {
        renderer.flags_59d |= 0x10;
    }
    let object_flags = if inputs.forced_transparent { 0x1000 } else { 0 };
    renderer.polygon_transparency(object_flags, UNSORTED_DEFAULT, || Ok(inputs.header))
}

pub fn extend_transparent_for(amount: f32) -> io::Result<bool> {
    let mut renderer = RendererColour::from_constructor(0, 0);
    renderer.set_auto_transparent(amount)?;
    Ok(renderer.transparency_210 != 0)
}

#[cfg(test)]
#[path = "../tests/unit/bucket/tests.rs"]
mod tests;
