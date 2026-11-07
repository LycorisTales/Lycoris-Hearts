//! Package-relative SPFTEXTURE references; no VRAM relocation or pixel decoding.
use crate::{chain::Segment, reader::Reader};
use std::{collections::BTreeSet, io};
fn invalid(value: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, value.to_string())
}
#[derive(Debug)]
pub enum ImageReference {
    ClutHeader { package_offset: usize },
    Named([u32; 2]),
    Unsupported { kind: i16, raw_relative: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NamedTarget {
    FilterTexture,
    Multipass { one_based_index: u32 },
    Database([u32; 2]),
}
impl NamedTarget {
    pub fn from_name(name: [u32; 2]) -> Self {
        match name[0] {
            0x4674404c => Self::FilterTexture,
            0x4d6c5073 => Self::Multipass {
                one_based_index: name[1],
            },
            _ => Self::Database(name),
        }
    }
}
#[derive(Debug)]
pub struct Entry<'a> {
    pub package_offset: usize,
    pub id: i16,
    pub kind: i16,
    pub raw: &'a [u8],
    pub image: ImageReference,
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct DecodeOptions {
    pub max_image_bytes: usize,
    pub max_pixels: usize,
    pub max_vram_bytes: usize,
    pub texa: Option<crate::gs::Texa>,
}
/// Resolve the stored material ID, not its ordinal in the linked texture list.
/// Duplicate IDs need runtime cache ordering; static decoding refuses ambiguity.
pub fn by_id<'a, 'data>(list: &'a [Entry<'data>], id: u32) -> io::Result<&'a Entry<'data>> {
    let id =
        i16::try_from(id).map_err(|_| invalid("material texture ID outside local signed range"))?;
    let mut matches = list.iter().filter(|entry| entry.id == id);
    let entry = matches
        .next()
        .ok_or_else(|| invalid(format!("missing local texture ID {id}")))?;
    if matches.next().is_some() {
        return Err(invalid(format!("ambiguous local texture ID {id}")));
    }
    Ok(entry)
}
impl Entry<'_> {
    /// Decode immutable local FIS storage for a normal material texture slot.
    /// Named database references and runtime-mutated entries require a resolver.
    pub fn decode_rgba(
        &self,
        package: &[u8],
        selector: u32,
        max_image_bytes: usize,
        max_pixels: usize,
        max_vram_bytes: usize,
    ) -> io::Result<crate::fis::RgbaImage> {
        self.decode_with_options(
            package,
            selector,
            DecodeOptions {
                max_image_bytes,
                max_pixels,
                max_vram_bytes,
                texa: None,
            },
        )
    }
    pub fn decode_with_options(
        &self,
        package: &[u8],
        selector: u32,
        options: DecodeOptions,
    ) -> io::Result<crate::fis::RgbaImage> {
        let DecodeOptions {
            max_image_bytes,
            max_pixels,
            max_vram_bytes,
            texa,
        } = options;
        let offset = match self.image {
            ImageReference::ClutHeader { package_offset } => package_offset
                .checked_sub(16)
                .ok_or_else(|| invalid("FIS reference underflow"))?,
            ImageReference::Named(name) => {
                return Err(invalid(format!(
                    "texture ID {} requires named target {:?}",
                    self.id,
                    NamedTarget::from_name(name)
                )));
            }
            ImageReference::Unsupported { kind, .. } => {
                return Err(invalid(format!(
                    "texture ID {} has unsupported reference kind {kind}",
                    self.id
                )));
            }
        };
        let image = crate::fis::parse(package, offset, max_image_bytes)?;
        match image.psm {
            1 => image.linear_rgb24_rgba(
                texa.ok_or_else(|| invalid("PSMCT24 requires incoming TEXA state"))?,
                max_pixels,
            ),
            0x14 => {
                if selector > 15 {
                    return Err(invalid(
                        "PSMT4 selector outside supported 32-bit CLUT slices",
                    ));
                }
                image.indexed_rgba(package, selector as usize, max_pixels, max_vram_bytes)
            }

            0x13 => image.indexed_rgba(package, 0, max_pixels, max_vram_bytes),
            0 => image.direct_rgba(package, max_pixels),
            psm => Err(invalid(format!(
                "texture ID {} requires PSM {psm:#x} decoder",
                self.id
            ))),
        }
    }
}
pub fn entries<'a>(
    package: &'a [u8],
    segment: &Segment<'_>,
    limit: usize,
) -> io::Result<Vec<Entry<'a>>> {
    if &segment.magic != b"FPS\0" {
        return Err(invalid("expected FPS textures"));
    }
    let r = Reader::new(segment.data);
    let count = r.u32(0x50).map_err(invalid)? as usize;
    if count > limit {
        return Err(invalid("texture entry budget exceeded"));
    }
    let base = segment
        .offset
        .checked_add(0x10)
        .ok_or_else(|| invalid("texture base overflow"))?;
    let mut next = r.u32(0x18).map_err(invalid)? as usize;
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut seen = BTreeSet::new();
    let p = Reader::new(package);
    while next != 0 {
        if output.len() >= count {
            return Err(invalid("texture list exceeds declared count"));
        }
        let offset = base
            .checked_add(next)
            .ok_or_else(|| invalid("texture offset overflow"))?;
        if !seen.insert(offset) {
            return Err(invalid("texture list cycle"));
        }
        let raw = p.bytes(offset, 0x30).map_err(invalid)?;
        let h = Reader::new(raw);
        let kind = h.u16(4).map_err(invalid)? as i16;
        let relative = h.u32(0x28).map_err(invalid)? as i32;
        let image = match kind {
            0 | 4 => {
                let target = if kind == 0 {
                    offset.checked_add(0x40)
                } else {
                    offset.checked_add_signed(relative as isize)
                }
                .ok_or_else(|| invalid("texture CLUT reference overflow"))?;
                p.bytes(target, 16).map_err(invalid)?;
                ImageReference::ClutHeader {
                    package_offset: target,
                }
            }
            1 => ImageReference::Named([h.u32(8).map_err(invalid)?, h.u32(12).map_err(invalid)?]),
            _ => ImageReference::Unsupported {
                kind,
                raw_relative: relative,
            },
        };
        output.push(Entry {
            package_offset: offset,
            id: h.u16(6).map_err(invalid)? as i16,
            kind,
            raw,
            image,
        });
        next = h.u32(0).map_err(invalid)? as usize;
    }
    if output.len() != count {
        return Err(invalid("texture list ends before declared count"));
    }
    Ok(output)
}
