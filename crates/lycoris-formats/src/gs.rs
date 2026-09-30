//! GS page/block/column addresses; stride is explicit, not inferred from image width.
use crate::gs_tables::{page_offset_4, page_offset_8, page_offset_32};
use std::io;
/// Texture alpha expansion state, supplied by the active GS environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy)]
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
#[derive(Debug, Clone, Copy)]
pub struct Surface {
    pub width: usize,
    pub height: usize,
    pub pages_across: usize,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
/// Replay a zero-origin PSMCT32 upload and read indices from the same memory.
/// Strides must be supplied from preparation; unwritten memory is an error.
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
    let mut words = 0usize;
    for (surface, format, units) in [(upload, Layout::Psmct32, 1), (view, layout, units_per_word)] {
        for y in 0..surface.height {
            for x in 0..surface.width {
                let at = format.address(x, y, surface.pages_across)? / units;
                words = words.max(
                    at.checked_add(1)
                        .ok_or_else(|| invalid("VRAM size overflow"))?,
                );
            }
        }
    }
    let bytes = words
        .checked_mul(4)
        .ok_or_else(|| invalid("VRAM byte size overflow"))?;
    if bytes > max_vram_bytes {
        return Err(invalid("VRAM byte budget exceeded"));
    }
    let mut memory = Vec::new();
    memory.try_reserve_exact(bytes).map_err(io::Error::other)?;
    memory.resize(bytes, 0u8);
    let mut written = Vec::new();
    written.try_reserve_exact(words).map_err(io::Error::other)?;
    written.resize(words, false);
    for y in 0..upload.height {
        for x in 0..upload.width {
            let word = Layout::Psmct32.address(x, y, upload.pages_across)?;
            let source = (y * upload.width + x) * 4;
            memory[word * 4..word * 4 + 4].copy_from_slice(&data[source..source + 4]);
            written[word] = true;
        }
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(output_count)
        .map_err(io::Error::other)?;
    for y in 0..view.height {
        for x in 0..view.width {
            let at = layout.address(x, y, view.pages_across)?;
            if !written[at / units_per_word] {
                return Err(invalid("indexed texel reads unwritten VRAM"));
            }
            output.push(if units_per_word == 4 {
                memory[at]
            } else {
                (memory[at / 2] >> ((at % 2) * 4)) & 15
            });
        }
    }
    Ok(output)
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
