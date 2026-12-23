//! PAX caster tables and the DPX effect list they point at.

use crate::Error;
use crate::dpd::Dpd;
use crate::read::*;

/// BAR entry kind that holds a PAX.
pub const BAR_KIND_PAX: u16 = 18;

/// One caster row (0x50 bytes): which effect to play, where and when.
#[derive(Clone, Debug, PartialEq)]
pub struct PaxElement {
    pub effect: u16,
    pub id: u16,
    pub group: u8,
    pub fadeout_frame: u8,
    pub bone: i16,
    pub category: u64,
    pub flags: u32,
    pub start_wait: f32,
    pub sound: i32,
    /// Translation, rotation and scale, each stored x, z, y.
    pub translation: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    pub bone_a: u16,
    pub bone_b: u16,
    pub ratio_a: f32,
    pub ratio_b: f32,
    pub adjust: u8,
}

#[derive(Clone, Debug)]
pub struct Pax {
    pub debug_offset: i32,
    pub elements: Vec<PaxElement>,
    pub dpx: Dpx,
}

/// One DPX effect: a PDT inside one of the DPDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpxEffect {
    pub dpd_offset: u32,
    /// Index into `Dpx::dpds`, or `None` when the offset matches no DPD.
    pub dpd: Option<usize>,
    pub pdt: u32,
    pub number: u32,
    pub reserve: i32,
    pub category: [u32; 2],
    pub category3: u64,
}

#[derive(Clone, Debug)]
pub struct Dpx {
    pub version: u32,
    pub effects: Vec<DpxEffect>,
    pub dpds: Vec<Dpd>,
}

impl Pax {
    pub fn parse(p: &[u8]) -> Result<Self, Error> {
        if p.get(..4) != Some(b"PAX_") {
            return Err(Error::new("PAX: bad signature"));
        }
        let debug_offset = i32_at(p, 4, "PAX header")?;
        let n = u32_at(p, 8, "PAX header")? as usize;
        let dpx_off = u32_at(p, 12, "PAX header")? as usize;
        if n > p.len() / 0x50 {
            return Err(Error::new(format!("PAX: {n} elements cannot fit")));
        }
        let mut elements = Vec::with_capacity(n);
        for i in 0..n {
            let o = 0x10 + i * 0x50;
            let w = "PAX element";
            let f3 = |at: usize| -> Result<[f32; 3], Error> {
                Ok([
                    f32_at(p, at, w)?,
                    f32_at(p, at + 4, w)?,
                    f32_at(p, at + 8, w)?,
                ])
            };
            elements.push(PaxElement {
                effect: u16_at(p, o, w)?,
                id: u16_at(p, o + 2, w)?,
                group: u8_at(p, o + 4, w)?,
                fadeout_frame: u8_at(p, o + 5, w)?,
                bone: i16_at(p, o + 6, w)?,
                category: u64_at(p, o + 8, w)?,
                flags: u32_at(p, o + 0x10, w)?,
                start_wait: f32_at(p, o + 0x14, w)?,
                sound: i32_at(p, o + 0x18, w)?,
                translation: f3(o + 0x1c)?,
                rotation: f3(o + 0x28)?,
                scale: f3(o + 0x34)?,
                bone_a: u16_at(p, o + 0x40, w)?,
                bone_b: u16_at(p, o + 0x42, w)?,
                ratio_a: f32_at(p, o + 0x44, w)?,
                ratio_b: f32_at(p, o + 0x48, w)?,
                adjust: u8_at(p, o + 0x4c, w)?,
            });
        }
        let dpx = p
            .get(dpx_off..)
            .ok_or_else(|| Error::new(format!("PAX: DPX offset {dpx_off:#x} past end")))?;
        Ok(Self {
            debug_offset,
            elements,
            dpx: Dpx::parse(dpx)?,
        })
    }

    /// The PAX entry of a BAR archive such as `obj/W_EX010.a.fm`.
    pub fn from_bar(bar: &[u8]) -> Result<Self, Error> {
        let entries = kh2_formats::bar::entries(bar).map_err(|e| Error::new(e.to_string()))?;
        let e = entries
            .iter()
            .find(|e| e.kind == BAR_KIND_PAX)
            .ok_or_else(|| Error::new("BAR has no PAX entry"))?;
        Self::parse(e.data(bar).map_err(|e| Error::new(e.to_string()))?)
    }
}

impl Dpx {
    pub fn parse(x: &[u8]) -> Result<Self, Error> {
        let w = "DPX header";
        let version = u32_at(x, 0, w)?;
        let n = u32_at(x, 12, w)? as usize;
        if n > x.len() / 32 {
            return Err(Error::new(format!("DPX: {n} effects cannot fit")));
        }
        let mut raw = Vec::with_capacity(n);
        for i in 0..n {
            let o = 16 + i * 32;
            let w = "DPX effect";
            raw.push(DpxEffect {
                dpd_offset: u32_at(x, o, w)?,
                dpd: None,
                pdt: u32_at(x, o + 4, w)?,
                number: u32_at(x, o + 8, w)?,
                reserve: i32_at(x, o + 12, w)?,
                category: [u32_at(x, o + 16, w)?, u32_at(x, o + 20, w)?],
                category3: u64_at(x, o + 24, w)?,
            });
        }
        let (offs, _) = offset_list(x, 16 + n * 32, "DPX DPD list")?;
        for e in &mut raw {
            e.dpd = offs.iter().position(|&o| o == e.dpd_offset);
        }
        let mut dpds = Vec::with_capacity(offs.len());
        for (k, &o) in offs.iter().enumerate() {
            let end = offs.get(k + 1).map(|&e| e as usize).unwrap_or(x.len());
            let o = o as usize;
            if o > end || end > x.len() {
                return Err(Error::new(format!(
                    "DPX: DPD {k} range {o:#x}..{end:#x} invalid"
                )));
            }
            dpds.push(Dpd::parse(&x[o..end])?);
        }
        Ok(Self {
            version,
            effects: raw,
            dpds,
        })
    }

    /// The DPD and PDT index an effect plays.
    pub fn effect_pdt(&self, effect: usize) -> Option<(&Dpd, usize)> {
        let e = self.effects.get(effect)?;
        let dpd = self.dpds.get(e.dpd?)?;
        let pdt = e.pdt as usize;
        (pdt < dpd.pdts.len()).then_some((dpd, pdt))
    }
}
