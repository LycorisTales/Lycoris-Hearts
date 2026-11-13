//! Borrowed FIS storage metadata. No dimension repair, unswizzle or alpha conversion.
use crate::reader::Reader;
use std::io;
fn invalid(v: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, v.to_string())
}
#[derive(Debug, Clone, Copy)]
pub struct Image<'a> {
    pub image_packet_offset: usize,
    pub offset: usize,
    pub flags: u16,
    pub clut_entries: u16,
    pub name: [u8; 4],
    pub raw_dimensions: [u16; 2],
    pub psm: u16,
    pub log2_dimensions: [u8; 2],
    pub pixels: &'a [u8],
    pub palette_storage: &'a [u8],
    pub clut_packet_offset: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClutSelection {
    /// Declared 16-entry slices (PSMT4) or the single 256-entry cache (PSMT8).
    pub variants: usize,
    pub entries_per_variant: usize,

    pub csa_selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AlphaScale {
    /// Alpha bytes exactly as the GS stores them: 0x80 opaque, above it over-bright.
    GsStored,
    /// Host 0..255 alpha, `min(2 * stored, 255)` in integer arithmetic.
    /// 0x00 -> 0, 0x40 -> 0x80, 0x7F -> 0xFE, 0x80 -> 0xFF, 0xFF -> 0xFF.
    /// Over-bright bytes saturate: the expansion is deliberately not reversible.
    Host8Bit,
}
impl AlphaScale {
    /// The single integer step used by `Host8Bit`; no float or division.
    pub const fn expand(alpha: u8) -> u8 {
        let doubled = alpha as u16 * 2;
        if doubled > 255 { 255 } else { doubled as u8 }
    }
    pub const fn convert(self, pixel: [u8; 4]) -> [u8; 4] {
        match self {
            Self::GsStored => pixel,
            Self::Host8Bit => [pixel[0], pixel[1], pixel[2], Self::expand(pixel[3])],
        }
    }
}
/// Decoded pixels retain GS alpha bytes; renderer blending is a separate step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RgbaImage {
    pub dimensions: [u32; 2],
    pub pixels: Vec<[u8; 4]>,
    /// Scale of `pixels[..][3]`. Decoders produce `GsStored`; expansion is a
    /// deliberate caller step through `into_scale`.
    pub alpha: AlphaScale,
}
impl RgbaImage {
    /// Restate the image in another alpha scale. Expansion saturates and loses
    /// the over-bright range, so returning to `GsStored` is refused rather than
    /// approximated.
    pub fn into_scale(mut self, scale: AlphaScale) -> io::Result<Self> {
        if self.alpha == scale {
            return Ok(self);
        }
        if scale == AlphaScale::GsStored {
            return Err(invalid(
                "expanded host alpha cannot be restored to GS scale",
            ));
        }
        for pixel in &mut self.pixels {
            pixel[3] = AlphaScale::expand(pixel[3]);
        }
        self.alpha = scale;
        Ok(self)
    }
}
impl Image<'_> {
    /// Linear PSMCT24 requires camera/environment TEXA, not an opaque default.
    pub fn linear_rgb24_rgba(
        &self,
        texa: crate::gs::Texa,
        max_pixels: usize,
    ) -> io::Result<RgbaImage> {
        if self.psm != 1 || self.flags & 0x2000 != 0 {
            return Err(invalid("image is not linear PSMCT24"));
        }
        self.validate_pixel_size()?;
        let count = self.pixels.len() / 3;
        if count > max_pixels {
            return Err(invalid("decoded pixel budget exceeded"));
        }
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(io::Error::other)?;
        for rgb in self.pixels.as_chunks::<3>().0 {
            pixels.push(texa.expand_rgb24(*rgb));
        }
        Ok(RgbaImage {
            dimensions: self.dimensions()?,
            pixels,
            alpha: AlphaScale::GsStored,
        })
    }
    /// Decode a direct-colour PSMCT32 body. The stored R,G,B,A byte order is the
    /// GS memory order, so no channel swap is applied and alpha stays as stored.
    ///
    /// A special-flag body is accepted only when its own transfer packet proves
    /// the upload is the identity: a zero-origin PSMCT32 rectangle equal to the
    /// stored dimensions. Any other special PSMCT32 upload needs a GS replay and
    /// fails rather than being read as if it were linear.
    pub fn direct_rgba(&self, package: &[u8], max_pixels: usize) -> io::Result<RgbaImage> {
        if self.psm != 0 {
            return Err(invalid(format!(
                "FIS {:#x}: PSM {:#x} is not direct-colour PSMCT32",
                self.offset, self.psm
            )));
        }
        if self.flags & 0x2000 != 0 {
            let transfer = validate_upload(package, self.image_packet_offset, self.pixels.len())?;
            if transfer.destination_psm() != 0
                || transfer.trxpos != 0
                || transfer.dimensions() != self.raw_dimensions
            {
                return Err(invalid(format!(
                    "FIS {:#x}: special PSMCT32 upload is not an identity rectangle",
                    self.offset
                )));
            }
        }
        Ok(RgbaImage {
            dimensions: self.dimensions()?,
            pixels: self.psmct32_words(max_pixels)?,
            alpha: AlphaScale::GsStored,
        })
    }
    /// Bounded copy of a validated PSMCT32 body; alpha bytes are untouched.
    fn psmct32_words(&self, max_pixels: usize) -> io::Result<Vec<[u8; 4]>> {
        self.validate_pixel_size()?;
        let count = self.pixels.len() / 4;
        if count > max_pixels {
            return Err(invalid("decoded pixel budget exceeded"));
        }
        let mut output = Vec::new();
        output.try_reserve_exact(count).map_err(io::Error::other)?;
        output.extend_from_slice(self.pixels.as_chunks::<4>().0);
        Ok(output)
    }
    /// Resolve a declared stored palette variant, without synthesizing absent ones.
    pub fn indexed_rgba(
        &self,
        package: &[u8],
        variant: usize,
        max_pixels: usize,
        max_vram_bytes: usize,
    ) -> io::Result<RgbaImage> {
        // The palette is checked first, as before the index read.
        let palettes = self.palettes_from_upload(package, 16)?;
        if palettes.get(variant).is_none() {
            return Err(invalid(format!(
                "FIS {:#x}: missing palette variant {variant}",
                self.offset
            )));
        }
        let indices = self.indices(package, max_pixels, max_vram_bytes)?;
        self.rgba_from_indices(package, variant, &indices)
    }

    /// [`Self::indexed_rgba_with_storage`] over indices [`Self::indices`]
    /// already read, so a palette change costs only the lookup.
    pub fn indexed_rgba_from_indices(
        &self,
        package: &[u8],
        storage: &[u8],
        variant: usize,
        indices: &[u8],
    ) -> io::Result<RgbaImage> {
        if storage.len() != self.palette_storage.len() {
            return Err(invalid(
                "substituted CLUT storage changes the stored length",
            ));
        }
        let [w, h] = self.dimensions()?;
        if indices.len() != w as usize * h as usize {
            return Err(invalid("index plane does not cover the image"));
        }
        let replaced = Image {
            palette_storage: storage,
            pixels: self.pixels,
            ..*self
        };
        replaced.rgba_from_indices(package, variant, indices)
    }

    fn rgba_from_indices(
        &self,
        package: &[u8],
        variant: usize,
        indices: &[u8],
    ) -> io::Result<RgbaImage> {
        let palettes = self.palettes_from_upload(package, 16)?;
        let palette = palettes.get(variant).ok_or_else(|| {
            invalid(format!(
                "FIS {:#x}: missing palette variant {variant}",
                self.offset
            ))
        })?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(indices.len())
            .map_err(io::Error::other)?;
        for &index in indices {
            pixels.push(
                *palette
                    .get(usize::from(index))
                    .ok_or_else(|| invalid("pixel index exceeds palette"))?,
            );
        }
        Ok(RgbaImage {
            dimensions: self.dimensions()?,
            pixels,
            alpha: AlphaScale::GsStored,
        })
    }

    pub fn indexed_rgba_with_storage(
        &self,
        package: &[u8],
        storage: &[u8],
        variant: usize,
        max_pixels: usize,
        max_vram_bytes: usize,
    ) -> io::Result<RgbaImage> {
        if storage.len() != self.palette_storage.len() {
            return Err(invalid(
                "substituted CLUT storage changes the stored length",
            ));
        }
        let replaced = Image {
            palette_storage: storage,
            pixels: self.pixels,
            ..*self
        };
        replaced.indexed_rgba(package, variant, max_pixels, max_vram_bytes)
    }
    /// Validate the upload shape required by the stored full-cache permutation.
    /// Other shapes require replaying their GS transfer before palette selection.
    pub fn palettes_from_upload(
        &self,
        package: &[u8],
        max_variants: usize,
    ) -> io::Result<Vec<Vec<[u8; 4]>>> {
        let offset = self
            .clut_packet_offset
            .ok_or_else(|| invalid("indexed FIS has no CLUT upload"))?;
        let transfer = validate_upload(package, offset, self.palette_storage.len())?;
        let [width, height] = transfer.dimensions();
        if transfer.destination_psm() != 0 || transfer.trxpos != 0 || width != 16 || height > 16 {
            return Err(invalid(format!(
                "FIS {:#x}: unsupported CLUT upload shape {width}x{height}, PSM {:#x}, TRXPOS {:#x}",
                self.offset,
                transfer.destination_psm(),
                transfer.trxpos
            )));
        }
        self.palettes(max_variants)
    }

    pub fn stored_clut_block(&self, package: &[u8]) -> io::Result<u16> {
        let offset = self
            .clut_packet_offset
            .ok_or_else(|| invalid("indexed FIS has no CLUT upload"))?;
        Ok((transfer(package, offset)?.bitbltbuf >> 32) as u16 & 0x3fff)
    }

    pub fn clut_selection(&self) -> io::Result<ClutSelection> {
        match (self.psm, self.clut_entries) {
            (0x13, 256) => Ok(ClutSelection {
                variants: 1,
                entries_per_variant: 256,
                csa_selected: false,
            }),

            (0x14, count) if count != 0 && count <= 256 && count % 16 == 0 => Ok(ClutSelection {
                variants: usize::from(count) / 16,
                entries_per_variant: 16,
                csa_selected: true,
            }),
            _ => Err(invalid(format!(
                "FIS {:#x}: unsupported CLUT PSM {:#x}, declared entries {}",
                self.offset, self.psm, self.clut_entries
            ))),
        }
    }

    pub fn palette_for_csa(&self, csa: u8) -> io::Result<Vec<[u8; 4]>> {
        let selection = self.clut_selection()?;
        let variant = if selection.csa_selected {
            usize::from(csa)
        } else {
            0
        };
        if variant >= selection.variants {
            return Err(invalid(format!(
                "FIS {:#x}: CSA {csa} selects variant {variant} of {}",
                self.offset, selection.variants
            )));
        }
        let mut palettes = self.palettes(selection.variants)?;
        if variant >= palettes.len() {
            return Err(invalid("selected CLUT variant was not decoded"));
        }
        Ok(palettes.swap_remove(variant))
    }

    pub fn palettes(&self, max_variants: usize) -> io::Result<Vec<Vec<[u8; 4]>>> {
        let ClutSelection {
            variants,
            entries_per_variant: colors,
            ..
        } = self.clut_selection()?;
        if variants > max_variants {
            return Err(invalid("palette variant budget exceeded"));
        }
        let mut output = Vec::new();
        output
            .try_reserve_exact(variants)
            .map_err(io::Error::other)?;
        let storage = Reader::new(self.palette_storage);
        for variant in 0..variants {
            let mut palette = Vec::new();
            palette
                .try_reserve_exact(colors)
                .map_err(io::Error::other)?;
            for index in 0..colors {
                let cache_index = variant * colors + index;
                let source =
                    (cache_index & !24) | ((cache_index & 8) << 1) | ((cache_index & 16) >> 1);
                palette.push(storage.array(source * 4).map_err(invalid)?);
            }
            output.push(palette);
        }
        Ok(output)
    }
    /// Decode FIS indexed storage with the engine-derived view pitch.
    pub fn indices(
        &self,
        package: &[u8],
        max_pixels: usize,
        max_vram_bytes: usize,
    ) -> io::Result<Vec<u8>> {
        use crate::gs::{Layout, Surface, indexed_upload};
        let layout = match self.psm {
            0x13 => Layout::Psmt8,
            0x14 => Layout::Psmt4,
            _ => return Err(invalid("FIS is not an indexed image")),
        };
        self.validate_pixel_size()?;
        let [w, h] = self.dimensions()?;
        let count = (w as usize)
            .checked_mul(h as usize)
            .ok_or_else(|| invalid("index count overflow"))?;
        if count > max_pixels {
            return Err(invalid("index pixel budget exceeded"));
        }
        if self.flags & 0x2000 == 0 {
            let mut result = Vec::new();
            result.try_reserve_exact(count).map_err(io::Error::other)?;
            if self.psm == 0x13 {
                result.extend_from_slice(self.pixels);
            } else {
                for byte in self.pixels {
                    result.push(byte & 15);
                    if result.len() < count {
                        result.push(byte >> 4);
                    }
                }
            }
            return Ok(result);
        }
        let transfer = validate_upload(package, self.image_packet_offset, self.pixels.len())?;
        if transfer.destination_psm() != 0 || transfer.trxpos != 0 {
            return Err(invalid("indexed FIS requires zero-origin PSMCT32 upload"));
        }
        let [uw, uh] = transfer.dimensions();
        if [uw, uh] != self.raw_dimensions {
            return Err(invalid("FIS stored/upload dimensions disagree"));
        }

        indexed_upload(
            self.pixels,
            Surface {
                width: uw as usize,
                height: uh as usize,
                pages_across: ((transfer.bitbltbuf >> 48) & 63) as usize,
            },
            Surface {
                width: w as usize,
                height: h as usize,
                pages_across: (w as usize) >> 7,
            },
            layout,
            max_pixels,
            max_vram_bytes,
        )
    }
    /// Stored dimensions undo the engine's special PSMCT32 upload packing.
    /// No size-based/log2 fallback is used to conceal inconsistent metadata.
    pub fn dimensions(&self) -> io::Result<[u32; 2]> {
        let [mut w, mut h] = self.raw_dimensions.map(u32::from);
        if self.flags & 0x2000 != 0 {
            match self.psm {
                0x13 => {
                    w *= 2;
                    h *= 2;
                }
                0x14 => {
                    w *= 2;
                    h *= 4;
                }
                _ => {}
            }
        }
        if w == 0 || h == 0 {
            return Err(invalid("empty FIS image dimensions"));
        }
        Ok([w, h])
    }
    pub fn validate_pixel_size(&self) -> io::Result<()> {
        let [w, h] = self.dimensions()?;
        let bits = match self.psm {
            0 => 32,
            1 => 24,
            2 | 0x0a => 16,
            0x13 => 8,
            0x14 => 4,
            psm => return Err(invalid(format!("unsupported FIS image PSM {psm:#x}"))),
        };
        let expected = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(bits))
            .and_then(|n| n.checked_add(7))
            .map(|n| n / 8)
            .ok_or_else(|| invalid("FIS pixel size overflow"))?;
        if expected != self.pixels.len() {
            return Err(invalid(format!(
                "FIS dimensions require {expected} bytes, storage has {}",
                self.pixels.len()
            )));
        }
        Ok(())
    }
    /// Decode only linear PSMCT32, keeping the raw GS alpha bytes for rendering.
    pub fn linear_rgba(&self, max_pixels: usize) -> io::Result<Vec<[u8; 4]>> {
        if self.psm != 0 || self.flags & 0x2000 != 0 {
            return Err(invalid("image requires a different pixel decoder"));
        }
        self.psmct32_words(max_pixels)
    }
}
pub fn parse(package: &[u8], offset: usize, max_image_bytes: usize) -> io::Result<Image<'_>> {
    let p = Reader::new(package);
    let h = Reader::new(p.bytes(offset, 0x28).map_err(invalid)?);
    if h.bytes(0, 4).map_err(invalid)? != b"FIS\0" {
        return Err(invalid("expected FIS header"));
    }
    let ihdr = offset
        .checked_add(0x10)
        .and_then(|n| n.checked_add(h.u32(0x1c).ok()? as usize))
        .ok_or_else(|| invalid("FIS image header overflow"))?;
    let i = Reader::new(p.bytes(ihdr, 16).map_err(invalid)?);
    let bytes = i.u32(4).map_err(invalid)? as usize;
    if bytes > max_image_bytes {
        return Err(invalid("FIS image byte budget exceeded"));
    }
    let image_offset = offset
        .checked_add(i.u32(8).map_err(invalid)? as usize)
        .and_then(|n| n.checked_add(0x90))
        .ok_or_else(|| invalid("FIS image offset overflow"))?;
    let palette_bytes = h.u32(0x20).map_err(invalid)? as usize;
    if palette_bytes > max_image_bytes {
        return Err(invalid("FIS palette byte budget exceeded"));
    }
    let palette_offset = ihdr
        .checked_sub(palette_bytes)
        .ok_or_else(|| invalid("FIS palette underflow"))?;
    if palette_offset < offset {
        return Err(invalid("FIS palette precedes header"));
    }
    let clut_packet_offset = if palette_bytes == 0 {
        None
    } else {
        let at = offset
            .checked_add(0x10)
            .and_then(|n| n.checked_add(h.u32(0x24).ok()? as usize))
            .ok_or_else(|| invalid("FIS CLUT packet overflow"))?;
        p.bytes(at, 0x80).map_err(invalid)?;
        Some(at)
    };
    Ok(Image {
        image_packet_offset: image_offset
            .checked_sub(0x80)
            .ok_or_else(|| invalid("FIS setup underflow"))?,
        offset,
        flags: h.u16(0x10).map_err(invalid)?,
        clut_entries: h.u16(0x12).map_err(invalid)?,
        name: h.array(0x14).map_err(invalid)?,
        raw_dimensions: [i.u16(0).map_err(invalid)?, i.u16(2).map_err(invalid)?],
        psm: i.u16(12).map_err(invalid)?,
        log2_dimensions: i.array(14).map_err(invalid)?,
        pixels: p.bytes(image_offset, bytes).map_err(invalid)?,
        palette_storage: p.bytes(palette_offset, palette_bytes).map_err(invalid)?,
        clut_packet_offset,
    })
}

/// Four A+D writes in the FIS upload setup. Values remain raw GS words.
#[derive(Debug, PartialEq, Eq)]
pub struct Transfer {
    pub bitbltbuf: u64,
    pub trxpos: u64,
    pub trxreg: u64,
    pub trxdir: u64,
}
impl Transfer {
    pub fn dimensions(&self) -> [u16; 2] {
        [
            (self.trxreg & 0xfff) as u16,
            ((self.trxreg >> 32) & 0xfff) as u16,
        ]
    }
    pub fn destination_psm(&self) -> u8 {
        ((self.bitbltbuf >> 56) & 63) as u8
    }
    pub fn required_bytes(&self) -> io::Result<usize> {
        if self.trxdir & 3 != 0 {
            return Err(invalid("FIS upload is not host-to-local"));
        }
        let bits = match self.destination_psm() {
            0 => 32,
            1 => 24,
            2 | 0x0a => 16,
            0x13 => 8,
            0x14 => 4,
            psm => return Err(invalid(format!("unsupported FIS upload PSM {psm:#x}"))),
        };
        let [w, h] = self.dimensions();
        if w == 0 || h == 0 {
            return Err(invalid("empty FIS transfer rectangle"));
        }
        (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(bits))
            .and_then(|n| n.checked_add(7))
            .map(|n| n / 8)
            .ok_or_else(|| invalid("transfer size overflow"))
    }
}
pub fn validate_upload(
    package: &[u8],
    offset: usize,
    storage_bytes: usize,
) -> io::Result<Transfer> {
    let transfer = transfer(package, offset)?;
    let expected = transfer.required_bytes()?;
    let padded = expected
        .checked_add(15)
        .ok_or_else(|| invalid("transfer padding overflow"))?
        & !15;
    if padded != storage_bytes {
        return Err(invalid(format!(
            "FIS transfer needs {expected} bytes ({padded} padded), storage has {storage_bytes}"
        )));
    }
    let p = Reader::new(Reader::new(package).bytes(offset, 0x80).map_err(invalid)?);
    let image = u64::from_le_bytes(p.array(0x70).map_err(invalid)?);

    {
        let (at, quadwords) = (0x6c, 1 + storage_bytes / 16);
        let word = p.u32(at).map_err(invalid)?;
        let command = (word >> 24) & 0x7f;
        let length = if word & 65535 == 0 {
            65536
        } else {
            (word & 65535) as usize
        };
        if !matches!(command, 0x50 | 0x51) || length != quadwords {
            return Err(invalid(format!(
                "FIS setup {offset:#x}+{at:#x}: VIF {word:#010x}, expected DIRECT length {quadwords}"
            )));
        }
    }
    if (image >> 58) & 3 != 2 || (image & 0x7fff) as usize * 16 != storage_bytes {
        return Err(invalid("FIS IMAGE tag length/mode differs from storage"));
    }
    Ok(transfer)
}

pub fn prepare_upload(
    package: &[u8],
    offset: usize,
    storage_bytes: usize,
    bitbltbuf: u64,
    vu_entry: u16,
) -> io::Result<[u8; 128]> {
    validate_upload(package, offset, storage_bytes)?;
    let source = Reader::new(package).bytes(offset, 128).map_err(invalid)?;

    for (i, expected) in (0x50u64..=0x53).enumerate() {
        let id =
            u64::from_le_bytes(Reader::new(source).array(0x28 + i * 16).map_err(invalid)?) & 255;
        if id != expected {
            return Err(invalid("runtime upload requires engine register order"));
        }
    }
    let mut result = [0u8; 128];
    result[0x0c..0x10].copy_from_slice(&0x6c050060u32.to_le_bytes());
    result[0x10..0x18].copy_from_slice(&0x1000000000008004u64.to_le_bytes());
    result[0x18..0x20].copy_from_slice(&14u64.to_le_bytes());
    result[0x38..0x40].copy_from_slice(&0x51u64.to_le_bytes());
    result[0x58..0x60].copy_from_slice(&0x53u64.to_le_bytes());
    result[0x60..0x64].copy_from_slice(&(0x15000000u32 | u32::from(vu_entry)).to_le_bytes());
    for (start, end) in [(0x20, 0x30), (0x40, 0x50), (0x68, 0x70), (0x70, 0x80)] {
        result[start..end].copy_from_slice(&source[start..end]);
    }
    result[0x20..0x28].copy_from_slice(&bitbltbuf.to_le_bytes());
    Ok(result)
}
pub fn transfer(package: &[u8], offset: usize) -> io::Result<Transfer> {
    let p = Reader::new(Reader::new(package).bytes(offset, 0x80).map_err(invalid)?);
    let tag = u64::from_le_bytes(p.array(0x10).map_err(invalid)?);
    let regs = u64::from_le_bytes(p.array(0x18).map_err(invalid)?);
    if tag & 0x7fff != 4 || (tag >> 58) & 3 != 0 || tag >> 60 != 1 || regs & 15 != 14 {
        return Err(invalid("FIS setup is not four packed A+D writes"));
    }
    let mut values = [None; 4];
    for i in 0..4 {
        let at = 0x20 + i * 16;
        let register = u64::from_le_bytes(p.array(at + 8).map_err(invalid)?) & 255;
        if !(0x50..=0x53).contains(&register) {
            return Err(invalid("unexpected FIS transfer register"));
        }
        let slot = &mut values[(register - 0x50) as usize];
        if slot.is_some() {
            return Err(invalid("duplicate FIS transfer register"));
        }
        *slot = Some(u64::from_le_bytes(p.array(at).map_err(invalid)?));
    }
    Ok(Transfer {
        bitbltbuf: values[0].ok_or_else(|| invalid("missing BITBLTBUF"))?,
        trxpos: values[1].ok_or_else(|| invalid("missing TRXPOS"))?,
        trxreg: values[2].ok_or_else(|| invalid("missing TRXREG"))?,
        trxdir: values[3].ok_or_else(|| invalid("missing TRXDIR"))?,
    })
}
