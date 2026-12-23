//! DPD particle data (version 0x96): PDTs, textures, shapes, models and VSFs.

use crate::Error;
use crate::model::Model;
use crate::pdt::Pdt;
use crate::read::*;

pub const DPD_VERSION: u32 = 0x96;

#[derive(Clone, Debug)]
pub struct Dpd {
    pub pdt_offsets: Vec<u32>,
    pub pdts: Vec<Pdt>,
    pub textures: Vec<Texture>,
    pub shapes: Vec<Shape>,
    pub models: Vec<Model>,
    /// VSF blobs, kept undecoded.
    pub vsfs: Vec<Vec<u8>>,
    pub tex_vram: [i32; 2],
    pub clut_vram: [i32; 2],
}

/// GS TEX0 register fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tex0 {
    pub raw: u64,
    pub tbp: u16,
    pub tbw: u8,
    pub psm: u8,
    pub tw: u8,
    pub th: u8,
    pub tcc: u8,
    pub tfx: u8,
    pub cbp: u16,
    pub cpsm: u8,
    pub csm: u8,
    pub csa: u8,
    pub cld: u8,
}

impl Tex0 {
    pub fn new(v: u64) -> Self {
        Self {
            raw: v,
            tbp: (v & 0x3fff) as u16,
            tbw: (v >> 14 & 0x3f) as u8,
            psm: (v >> 20 & 0x3f) as u8,
            tw: (v >> 26 & 0xf) as u8,
            th: (v >> 30 & 0xf) as u8,
            tcc: (v >> 34 & 1) as u8,
            tfx: (v >> 35 & 3) as u8,
            cbp: (v >> 37 & 0x3fff) as u16,
            cpsm: (v >> 51 & 0xf) as u8,
            csm: (v >> 55 & 1) as u8,
            csa: (v >> 56 & 0x1f) as u8,
            cld: (v >> 61 & 7) as u8,
        }
    }
}

pub const PSMT8: i16 = 0x13;
pub const PSMT4: i16 = 0x14;

#[derive(Clone, Debug)]
pub struct Texture {
    pub tex_dbp: i16,
    pub clut_dbp: i16,
    pub dbw: i16,
    /// 0x13 = 8 bpp with 256 colours, 0x14 = 4 bpp with 16 colours.
    pub format: i16,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub tex0: Tex0,
    pub clut_start: i32,
    pub tex_vram_size: i16,
    pub clut_vram_size: i16,
    /// Palette indices, one byte per pixel (4 bpp are unpacked low nibble first).
    pub indices: Vec<u8>,
    /// Palette in GS byte order (R, G, B, A with 0x80 = opaque), as stored.
    pub palette: Vec<[u8; 4]>,
}

impl Texture {
    fn parse(d: &[u8], o: usize) -> Result<Self, Error> {
        let w = "DPD texture";
        let format = i16_at(d, o + 6, w)?;
        let width = i16_at(d, o + 12, w)?;
        let height = i16_at(d, o + 14, w)?;
        if width <= 0 || height <= 0 {
            return Err(Error::new(format!(
                "DPD texture at {o:#x}: size {width}x{height}"
            )));
        }
        let (width, height) = (width as u16, height as u16);
        let pixels = width as usize * height as usize;
        let (data_len, colours) = match format {
            PSMT4 => (pixels.div_ceil(2), 16),
            PSMT8 => (pixels, 256),
            f => return Err(Error::new(format!("DPD texture at {o:#x}: format {f:#x}"))),
        };
        let data = slice(d, o + 0x20, data_len, w)?;
        let indices = if format == PSMT4 {
            let mut v = Vec::with_capacity(pixels);
            for &b in data {
                v.push(b & 0xf);
                v.push(b >> 4);
            }
            v.truncate(pixels);
            v
        } else {
            data.to_vec()
        };
        let pal = slice(d, o + 0x20 + data_len, colours * 4, w)?;
        Ok(Self {
            tex_dbp: i16_at(d, o, w)?,
            clut_dbp: i16_at(d, o + 2, w)?,
            dbw: i16_at(d, o + 4, w)?,
            format,
            x: i16_at(d, o + 8, w)?,
            y: i16_at(d, o + 10, w)?,
            width,
            height,
            tex0: Tex0::new(u64_at(d, o + 16, w)?),
            clut_start: i32_at(d, o + 24, w)?,
            tex_vram_size: i16_at(d, o + 28, w)?,
            clut_vram_size: i16_at(d, o + 30, w)?,
            indices,
            palette: pal.as_chunks::<4>().0.to_vec(),
        })
    }

    /// Palette entry a pixel index selects. 256-colour CLUTs stored for CSM1
    /// swap index bits 3 and 4, as the GS reads them.
    pub fn palette_slot(&self, index: u8) -> usize {
        if self.format == PSMT8 && self.tex0.csm == 0 {
            csm1_swizzle(index) as usize
        } else {
            index as usize
        }
    }

    /// Decoded RGBA8 pixels, row by row; alpha 0x80 maps to 255.
    pub fn rgba8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.indices.len() * 4);
        for &i in &self.indices {
            let c = self
                .palette
                .get(self.palette_slot(i))
                .copied()
                .unwrap_or([0; 4]);
            out.extend_from_slice(&[c[0], c[1], c[2], ps2_alpha(c[3])]);
        }
        out
    }
}

/// CSM1 CLUT order: bits 3 and 4 of the index are exchanged.
pub fn csm1_swizzle(i: u8) -> u8 {
    (i & 0xe7) | (i & 0x08) << 1 | (i & 0x10) >> 1
}

/// PS2 alpha (0x80 = 1.0) to 8-bit alpha, rounded and clamped.
pub fn ps2_alpha(a: u8) -> u8 {
    ((a as u32 * 255 + 64) / 128).min(255) as u8
}

/// One sprite of a shape frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Sprite {
    /// Corner positions: two (x0, y0, x3, y3) or four corners for rotated
    /// sprites (frame flag 8).
    pub corners: Vec<[i16; 2]>,
    pub s: i16,
    pub t: i16,
    pub w: i16,
    pub h: i16,
    /// R G B A, 0x80 = 1.0.
    pub colour: [u8; 4],
    /// GS ALPHA low byte and FIX the sprite draws with.
    pub alpha: u8,
    pub alpha_fix: u8,
    pub alpha_code: u8,
    /// Added to the CLUT pointer of the frame's TEX0.
    pub pad: u8,
}

/// One animation frame of a shape.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeFrame {
    pub address: i16,
    pub wait: i16,
    pub seq_flag: u8,
    pub flag: i16,
    pub vu_address: i32,
    pub tex0: Tex0,
    pub sprites: Vec<Sprite>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub number: i16,
    pub tex_base: i16,
    pub clut_base: i16,
    pub packet_size: i32,
    pub anim_id: u8,
    pub anim_version: u8,
    pub anim_flag: i16,
    pub seq_count: i16,
    pub x: i16,
    pub y: i16,
    pub size: u16,
    pub frames: Vec<ShapeFrame>,
}

impl Shape {
    /// Frames sit at their head's address past the 16-byte shape head; each
    /// frame keeps its sprites at +0x20 and their colours at its colour offset.
    fn parse(d: &[u8], o: usize) -> Result<Self, Error> {
        let w = "DPD shape";
        let count = i16_at(d, o + 20, w)?;
        if count < 0 || count as usize > d.len() / 8 {
            return Err(Error::new(format!("DPD shape at {o:#x}: {count} frames")));
        }
        let mut frames = Vec::with_capacity(count as usize);
        for k in 0..count as usize {
            let h = o + 32 + 8 * k;
            let address = i16_at(d, h, w)?;
            let wait = i16_at(d, h + 2, w)?;
            let seq_flag = u8_at(d, h + 4, w)?;
            let p = usize::try_from(address as i32 + 16)
                .ok()
                .and_then(|a| o.checked_add(a))
                .ok_or_else(|| Error::new(format!("DPD shape at {o:#x}: frame at {address}")))?;
            let flag = i16_at(d, p, w)?;
            let n = i16_at(d, p + 2, w)?;
            if n < 0 || n as usize > d.len() / 16 {
                return Err(Error::new(format!("DPD shape at {o:#x}: {n} sprites")));
            }
            let vu_address = i32_at(d, p + 4, w)?;
            let tex0 = Tex0::new(u64_at(d, p + 16, w)?);
            let rotated = flag & 8 != 0;
            let k = if rotated { 4 } else { 2 };
            let stride = 4 * k + 8;
            let colours = usize::try_from(vu_address)
                .ok()
                .and_then(|v| p.checked_add(v))
                .ok_or_else(|| {
                    Error::new(format!("DPD shape at {o:#x}: colours at {vu_address}"))
                })?;
            let mut sprites = Vec::with_capacity(n as usize);
            for i in 0..n as usize {
                let s = p + 32 + stride * i;
                let mut corners = Vec::with_capacity(k);
                for c in 0..k {
                    corners.push([i16_at(d, s + 4 * c, w)?, i16_at(d, s + 4 * c + 2, w)?]);
                }
                let q = s + 4 * k;
                let c = slice(d, colours + 8 * i, 8, w)?;
                sprites.push(Sprite {
                    corners,
                    s: i16_at(d, q, w)?,
                    t: i16_at(d, q + 2, w)?,
                    w: i16_at(d, q + 4, w)?,
                    h: i16_at(d, q + 6, w)?,
                    colour: [c[0], c[1], c[2], c[3]],
                    alpha: c[4],
                    alpha_fix: c[5],
                    alpha_code: c[6],
                    pad: c[7],
                });
            }
            frames.push(ShapeFrame {
                address,
                wait,
                seq_flag,
                flag,
                vu_address,
                tex0,
                sprites,
            });
        }
        Ok(Self {
            number: i16_at(d, o, w)?,
            tex_base: i16_at(d, o + 2, w)?,
            clut_base: i16_at(d, o + 4, w)?,
            packet_size: i32_at(d, o + 8, w)?,
            anim_id: u8_at(d, o + 16, w)?,
            anim_version: u8_at(d, o + 17, w)?,
            anim_flag: i16_at(d, o + 18, w)?,
            seq_count: i16_at(d, o + 22, w)?,
            x: i16_at(d, o + 24, w)?,
            y: i16_at(d, o + 26, w)?,
            size: u16_at(d, o + 30, w)?,
            frames,
        })
    }
}

/// A vertex set: indices into one model's vertex list, for the emitters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vsf {
    pub number: u32,
    /// Model slot whose vertices the indices pick.
    pub model: i32,
    pub indices: Vec<u16>,
}

impl Vsf {
    /// Number, model slot, count, then the indices.
    pub fn parse(v: &[u8]) -> Result<Self, Error> {
        let w = "DPD VSF";
        let n = i32_at(v, 8, w)?;
        let n = usize::try_from(n)
            .ok()
            .filter(|&n| n <= v.len() / 2)
            .ok_or_else(|| Error::new(format!("DPD VSF: {n} indices")))?;
        let indices = (0..n)
            .map(|i| u16_at(v, 12 + 2 * i, w))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            number: u32_at(v, 0, w)?,
            model: i32_at(v, 4, w)?,
            indices,
        })
    }
}

impl Dpd {
    pub fn parse(d: &[u8]) -> Result<Self, Error> {
        let version = u32_at(d, 0, "DPD header")?;
        if version != DPD_VERSION {
            return Err(Error::new(format!("DPD: version {version:#x}, want 0x96")));
        }
        let mut at = 4;
        let mut lists = Vec::with_capacity(5);
        for name in [
            "DPD PDT list",
            "DPD texture list",
            "DPD shape list",
            "DPD model list",
            "DPD VSF list",
        ] {
            let (l, next) = offset_list(d, at, name)?;
            lists.push(l);
            at = next;
        }
        let w = "DPD VRAM range";
        let tex_vram = [i32_at(d, at, w)?, i32_at(d, at + 4, w)?];
        let clut_vram = [i32_at(d, at + 8, w)?, i32_at(d, at + 12, w)?];
        let [pdt_offsets, tex, shp, mdl, vsf]: [Vec<u32>; 5] =
            lists.try_into().expect("five lists");

        // Each blob ends where the next section offset begins.
        let mut all: Vec<usize> = pdt_offsets
            .iter()
            .chain(&tex)
            .chain(&shp)
            .chain(&mdl)
            .chain(&vsf)
            .map(|&o| o as usize)
            .collect();
        all.sort_unstable();
        let end_of = |o: usize| -> usize {
            all.iter()
                .copied()
                .find(|&e| e > o)
                .unwrap_or(d.len())
                .min(d.len())
        };
        let blob = |o: u32, what: &str| -> Result<Vec<u8>, Error> {
            let o = o as usize;
            let e = end_of(o);
            d.get(o..e)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| Error::new(format!("{what} at {o:#x} past end")))
        };

        let mut pdts = Vec::with_capacity(pdt_offsets.len());
        for &o in &pdt_offsets {
            let o = o as usize;
            let region = d
                .get(o..end_of(o))
                .ok_or_else(|| Error::new(format!("DPD PDT at {o:#x} past end")))?;
            pdts.push(Pdt::parse(region)?);
        }
        Ok(Self {
            pdts,
            textures: tex
                .iter()
                .map(|&o| Texture::parse(d, o as usize))
                .collect::<Result<_, _>>()?,
            shapes: shp
                .iter()
                .map(|&o| Shape::parse(d, o as usize))
                .collect::<Result<_, _>>()?,
            models: mdl
                .iter()
                .map(|&o| Model::parse(&blob(o, "DPD model")?))
                .collect::<Result<_, _>>()?,
            vsfs: vsf
                .iter()
                .map(|&o| blob(o, "DPD VSF"))
                .collect::<Result<_, _>>()?,
            pdt_offsets,
            tex_vram,
            clut_vram,
        })
    }
}
