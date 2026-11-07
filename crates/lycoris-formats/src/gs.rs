//! GS page/block/column addresses; stride is explicit, not inferred from image width.
use crate::gs_tables::{PAGE_POSITION_32, page_offset_4, page_offset_8, page_offset_32};
use std::io;
/// Texture alpha expansion state, supplied by the active GS environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Texa {
    pub ta0: u8,
    pub aem: bool,
    pub ta1: u8,
}
impl Texa {
    pub fn initial_camera_profile() -> Self {
        Self::from_raw(0x0000008000008080)
    }
    pub fn from_raw(value: u64) -> Self {
        Self {
            ta0: value as u8,
            aem: value & (1 << 15) != 0,
            ta1: (value >> 32) as u8,
        }
    }
    pub fn expand_rgb24(self, rgb: [u8; 3]) -> [u8; 4] {
        let alpha = if self.aem && rgb == [0; 3] {
            0
        } else {
            self.ta0
        };
        [rgb[0], rgb[1], rgb[2], alpha]
    }
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum Layout {
    Psmct32,
    Psmt8,
    Psmt4,
}

pub struct Clut32 {
    entries: [Option<[u8; 4]>; 256],
    saved_cbp: [Option<u16>; 2],
}
impl Default for Clut32 {
    fn default() -> Self {
        Self {
            entries: [None; 256],
            saved_cbp: [None; 2],
        }
    }
}
impl Clut32 {
    pub fn apply_i4(&mut self, tex0: u64, source: &[[u8; 4]]) -> io::Result<bool> {
        let psm = ((tex0 >> 20) & 63) as u8;

        if psm & 7 < 3 {
            return Ok(false);
        }
        let cld = (tex0 >> 61) as u8;
        if matches!(cld, 0 | 6 | 7) {
            return Ok(false);
        }
        if psm != 0x14 || (tex0 >> 51) & 15 != 0 || (tex0 >> 55) & 1 != 0 {
            return Err(invalid("CLUT load requires another format/CSM decoder"));
        }
        let cbp = ((tex0 >> 37) & 0x3fff) as u16;
        let register = match cld {
            2 | 4 => Some(0),
            3 | 5 => Some(1),
            _ => None,
        };
        if matches!(cld, 4 | 5) {
            let old = self.saved_cbp[if cld == 4 { 0 } else { 1 }]
                .ok_or_else(|| invalid("conditional CLUT load needs prior CBP state"))?;
            if old == cbp {
                return Ok(false);
            }
        }
        self.load_i4(source, ((tex0 >> 56) & 31) as u8)?;
        if let Some(index) = register {
            self.saved_cbp[index] = Some(cbp);
        }
        Ok(true)
    }

    pub fn load_i4(&mut self, source: &[[u8; 4]], csa: u8) -> io::Result<()> {
        if source.len() < 16 {
            return Err(invalid("short CSM1 I4 source block"));
        }
        let destination = usize::from(csa & 15) * 16;
        for index in 0..16 {
            let at = Layout::Psmct32.address(index % 8, index / 8, 1)?;
            self.entries[destination + index] = Some(source[at]);
        }
        Ok(())
    }
    pub fn read_i4(&self, csa: u8, index: u8) -> io::Result<[u8; 4]> {
        if index > 15 {
            return Err(invalid("I4 palette index exceeds four bits"));
        }
        self.entries[usize::from(csa & 15) * 16 + usize::from(index)]
            .ok_or_else(|| invalid("read from unloaded CLUT slot"))
    }
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Surface {
    pub width: usize,
    pub height: usize,
    pub pages_across: usize,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
/// The indices of a zero-origin PSMCT32 upload read back as PSMT8 or PSMT4:
/// the engine stores some indexed textures pre-swizzled so they upload as
/// 32-bit words and are sampled as 8 or 4 bits. This is that permutation
/// computed directly per texel (the word its indexed address names, the upload
/// pixel that wrote the word, and the byte or nibble in it); no GS memory is
/// modelled (fix log §140). `max_vram_bytes` bounds the addresses the view
/// reads. A texel whose word no upload pixel wrote is an error; where an
/// aliasing pitch makes two pixels write one word, the later one counts, as
/// the upload order would leave it.
pub fn indexed_upload(
    data: &[u8],
    upload: Surface,
    view: Surface,
    layout: Layout,
    max_pixels: usize,
    max_vram_bytes: usize,
) -> io::Result<Vec<u8>> {
    let units_per_word = match layout {
        Layout::Psmt8 => 4,
        Layout::Psmt4 => 8,
        Layout::Psmct32 => return Err(invalid("indexed view requires PSMT8/4")),
    };
    let count = |s: Surface| -> io::Result<usize> {
        let n = s
            .width
            .checked_mul(s.height)
            .ok_or_else(|| invalid("surface size overflow"))?;
        if n == 0 || n > max_pixels {
            return Err(invalid("surface pixel budget exceeded"));
        }
        Ok(n)
    };
    let source_count = count(upload)?;
    let output_count = count(view)?;
    if source_count.checked_mul(4) != Some(data.len()) {
        return Err(invalid("PSMCT32 upload byte count mismatch"));
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(output_count)
        .map_err(io::Error::other)?;
    let mut words = 0usize;
    for y in 0..view.height {
        for x in 0..view.width {
            let at = layout.address(x, y, view.pages_across)?;
            let word = at / units_per_word;
            words = words.max(word + 1);
            let [ux, uy] = psmct32_writer(word, upload)
                .ok_or_else(|| invalid("indexed texel reads unwritten VRAM"))?;
            let pixel = (uy * upload.width + ux) * 4;
            output.push(if units_per_word == 4 {
                data[pixel + at % 4]
            } else {
                (data[pixel + (at % 8) / 2] >> ((at % 2) * 4)) & 15
            });
        }
    }
    if words
        .checked_mul(4)
        .is_none_or(|bytes| bytes > max_vram_bytes)
    {
        return Err(invalid("VRAM byte budget exceeded"));
    }
    Ok(output)
}

/// The upload pixel whose PSMCT32 write leaves `word` as it is: the last in
/// row order of those that address it, or none.
fn psmct32_writer(word: usize, upload: Surface) -> Option<[usize; 2]> {
    let page = word / 2048;
    let [px, py] = PAGE_POSITION_32[word % 2048].map(usize::from);
    if upload.pages_across == 0 {
        // Every page row aliases the first; the lowest such row wins.
        let ux = page * 64 + px;
        if ux >= upload.width || py >= upload.height {
            return None;
        }
        return Some([ux, py + (upload.height - 1 - py) / 32 * 32]);
    }
    let stride = upload.pages_across * 64;
    let x = (page % upload.pages_across) * 64 + px;
    let y = (page / upload.pages_across) * 32 + py;
    // Pixels a stride further right and a page row higher address the same
    // word. The first inside the surface has the highest row, so is written last.
    let mut k = 0;
    loop {
        let ux = x + k * stride;
        if ux >= upload.width || y < k * 32 {
            return None;
        }
        let uy = y - k * 32;
        if uy < upload.height {
            return Some([ux, uy]);
        }
        k += 1;
    }
}
impl Layout {
    /// Address units: words for PSMCT32, bytes for PSMT8, nibbles for PSMT4.
    /// Caller must translate these units before indexing VRAM.
    pub fn address(self, x: usize, y: usize, pages_across: usize) -> io::Result<usize> {
        let (pw, ph, page_offset) = match self {
            Self::Psmct32 => (64, 32, page_offset_32(x, y)),
            Self::Psmt8 => (128, 64, page_offset_8(x, y)),
            Self::Psmt4 => (128, 128, page_offset_4(x, y)),
        };
        // GS pitch is a row increment, not a coordinate bound. A zero pitch
        // (e.g. TBW=1 for indexed formats) is meaningful and can alias rows.
        (y / ph)
            .checked_mul(pages_across)
            .and_then(|v| v.checked_add(x / pw))
            .and_then(|v| v.checked_mul(pw * ph))
            .and_then(|v| v.checked_add(page_offset))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "GS address overflow"))
    }
}
