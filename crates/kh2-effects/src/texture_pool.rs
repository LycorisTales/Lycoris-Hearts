//! Texture lookup by TEX0: the textures one effect can see (the shared
//! texcommon set below the per-DPD area and the DPD's own above it) placed at
//! their buffer positions, read through a TEX0 window with the CLUT it names.
//!
//! The DPD textures are 8-bit indexed uploads into whole 128x64 pages of a
//! buffer as wide as their TBW, so a TEX0 whose base and width match reads
//! them back linearly: page `n` past the base sits at
//! `((n % per_row) * 128, (n / per_row) * 64)`.

use crate::dpd::{PSMT8, Tex0, Texture, csm1_swizzle};
use crate::render::OWN_TEXTURE_BASE;

/// Blocks per 8-bit page and the page size in texels.
const PAGE_BLOCKS: i32 = 32;
const PAGE_W: i32 = 128;
const PAGE_H: i32 = 64;

/// A TEX0 window read back as GS-scale RGBA (alpha 0x80 = opaque), row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The textures an effect samples from.
#[derive(Clone, Copy, Debug)]
pub struct TexturePool<'a> {
    /// Shared textures (TBP below the per-DPD area).
    pub common: &'a [Texture],
    /// The effect DPD's own textures.
    pub own: &'a [Texture],
}

impl TexturePool<'_> {
    fn bank(&self, tbp: u16) -> &[Texture] {
        if tbp < OWN_TEXTURE_BASE {
            self.common
        } else {
            self.own
        }
    }

    /// The image a TEX0 samples, or `None` when nothing it names is loaded
    /// (no upload in its window, or no CLUT at its CBP). Texels no upload
    /// covers come out transparent.
    pub fn image(&self, tex0: &Tex0) -> Option<Image> {
        if tex0.psm as i16 != PSMT8 {
            return None;
        }
        let bank = self.bank(tex0.tbp);
        let clut = bank
            .iter()
            .find(|t| t.clut_dbp as u16 == tex0.cbp && t.palette.len() == 256)?;
        let w = 1i32 << (tex0.tw & 15);
        let h = 1i32 << (tex0.th & 15);
        let tbw = tex0.tbw as i32;
        let per_row = (tbw * 64 / PAGE_W).max(1);
        let mut index = vec![None::<u8>; (w * h) as usize];
        let mut any = false;
        for t in bank.iter().filter(|t| t.format == PSMT8) {
            if t.dbw as i32 != tbw {
                continue;
            }
            let pages = (t.tex_dbp as u16 as i32) - tex0.tbp as i32;
            if pages < 0 || pages % PAGE_BLOCKS != 0 {
                continue;
            }
            let n = pages / PAGE_BLOCKS;
            let ox = (n % per_row) * PAGE_W + t.x as i32;
            let oy = (n / per_row) * PAGE_H + t.y as i32;
            for y in 0..t.height as i32 {
                let ty = oy + y;
                if ty >= h {
                    break;
                }
                for x in 0..t.width as i32 {
                    let tx = ox + x;
                    if tx >= w {
                        break;
                    }
                    index[(ty * w + tx) as usize] =
                        Some(t.indices[(y * t.width as i32 + x) as usize]);
                    any = true;
                }
            }
        }
        if !any {
            return None;
        }
        let mut rgba = Vec::with_capacity(index.len() * 4);
        for i in index {
            match i {
                Some(i) => {
                    let slot = if tex0.csm == 0 { csm1_swizzle(i) } else { i } as usize;
                    let c = clut.palette.get(slot).copied();
                    rgba.extend_from_slice(&c.unwrap_or([0; 4]));
                }
                None => rgba.extend_from_slice(&[0; 4]),
            }
        }
        Some(Image {
            width: w as u32,
            height: h as u32,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(dbp: u16, clut: u16, x: i16, y: i16, w: u16, h: u16, fill: u8) -> Texture {
        let mut palette = vec![[0u8; 4]; 256];
        for (i, p) in palette.iter_mut().enumerate() {
            *p = [i as u8, clut as u8, 0, 0x80];
        }
        Texture {
            tex_dbp: dbp as i16,
            clut_dbp: clut as i16,
            dbw: 2,
            format: PSMT8,
            x,
            y,
            width: w,
            height: h,
            tex0: Tex0::new(0),
            clut_start: 0,
            tex_vram_size: 0,
            clut_vram_size: 0,
            indices: vec![fill; w as usize * h as usize],
            palette,
        }
    }

    fn tex0(tbp: u16, cbp: u16, tw: u64, th: u64) -> Tex0 {
        Tex0::new(tbp as u64 | 2 << 14 | 0x13 << 20 | tw << 26 | th << 30 | (cbp as u64) << 37)
    }

    #[test]
    fn atlas_places_uploads_and_reads_one_clut() {
        // Two uploads share a page at x 0 and x 32; a third fills the page below.
        let common = [
            tex(0x2c40, 0x2e00, 0, 0, 32, 32, 9),
            tex(0x2c40, 0x2e08, 32, 0, 32, 64, 10),
            tex(0x2c60, 0x2e04, 0, 0, 64, 64, 11),
        ];
        let pool = TexturePool {
            common: &common,
            own: &[],
        };
        let img = pool.image(&tex0(0x2c40, 0x2e00, 7, 7)).unwrap();
        assert_eq!((img.width, img.height), (128, 128));
        let at = |x: usize, y: usize| &img.rgba[(y * 128 + x) * 4..(y * 128 + x) * 4 + 4];
        // CSM1: index 9 reads slot 17 (bits 3 and 4 swapped), all through CLUT 0x2e00.
        assert_eq!(at(0, 0), &[17, 0x00, 0, 0x80]);
        assert_eq!(at(40, 10), &[18, 0x00, 0, 0x80]);
        assert_eq!(at(5, 70), &[19, 0x00, 0, 0x80]);
        // Nothing uploaded past the first upload's 32 rows at x < 32.
        assert_eq!(at(5, 40), &[0, 0, 0, 0]);
        // An unknown CLUT finds nothing.
        assert!(pool.image(&tex0(0x2c40, 0x2e10, 7, 6)).is_none());
    }
}
