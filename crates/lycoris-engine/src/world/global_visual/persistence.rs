//! USA CPersistence stores (2D7A64) and packet arithmetic (207420).
//! Pixels and native97 initialization belong to the accepted Draw consumer.
use std::io;

pub const HISTORY_WIDTH: u16 = 128;
pub const HISTORY_HEIGHT: u16 = 256;
pub const MAX_LAYERS: usize = 8;
/// USA2D7B64 stores the four-bit count unclamped and 2D7B98..2D7CF0 writes
/// rows +B8/+DC/+FC with no bound. The ninth and tenth rows still land
/// inside the object, on +D8/+FC/+11C and +DC/+100/+120;
/// PrepareForRendering207420 reads them back the same way.
pub const DRAWN_LAYERS: usize = MAX_LAYERS + 2;
/// The tenth to thirteenth rows store their y on +120..+12C, the last words
/// of the 0x130-byte object (new at CObjectManager ctor 1F561C). A
/// fourteenth row reaches +130, heap memory past the object.
pub const STORED_LAYERS: usize = 13;
/// +120 DMA quadword count (Request207394), +124 history VRAM base
/// (Init208C04), +128 CDB (InitializePersist2B5A88, ResetDB1F0598) and
/// +12C CPrimitive (constructor208E40).
pub const TAIL_WORDS: usize = 4;
pub const STATE_WORDS: usize = 38;
pub const ALPHA_CAP: f32 = f32::from_bits(0x3f7e_353f);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersistenceState {
    pub enabled: bool,
    pub image: bool,
    pub capture: bool,
    pub warp: bool,
    /// Independent global37F130; Command68 never changes this byte.
    pub alpha_cap_enabled: bool,
    pub layer_count: u8,
    pub image_coefficient_bits: u32,
    pub capture_coefficient_bits: u32,
    pub warp_bits: [u32; 4],
    pub warp_rgba: u32,
    pub image_rgba: u32,
    pub layer_rgba: [u32; MAX_LAYERS],
    pub layer_offsets: [[u32; 2]; MAX_LAYERS],
    /// +120..+12C ([`TAIL_WORDS`]) holding a y row's raw script word
    /// (2D7CFC); `None` is the native value. PrepareForRendering208B48
    /// rewrites only +120, with its packet size, on every painted frame.
    pub tail_rows: [Option<u32>; TAIL_WORDS],
    /// InitializePersist (USA 2B5A40) runs after the MainLoop's first only
    /// from InitializeDB (2B5E08); each clears +97 (2B5ADC), so the next
    /// painted frame initialises the history again (207680). +97 belongs to
    /// the Draw consumer, which follows this count of later restarts.
    pub restarts: u32,
}

impl Default for PersistenceState {
    fn default() -> Self {
        // Constructor208D50. Init208BA0 supplies 7/8 texture powers.
        Self {
            enabled: false,
            image: true,
            capture: true,
            warp: false,
            alpha_cap_enabled: false,
            layer_count: 1,
            image_coefficient_bits: 0x3f00_0000,
            capture_coefficient_bits: 0x3f00_0000,
            warp_bits: [0; 4],
            warp_rgba: 0x7c80_8080,
            image_rgba: 0x8080_8080,
            layer_rgba: [0x0080_8080; MAX_LAYERS],
            layer_offsets: [[0; 2]; MAX_LAYERS],
            tail_rows: [None; TAIL_WORDS],
            restarts: 0,
        }
    }
}

impl PersistenceState {
    /// Exact ordinary MainLoop setup2B5A40, after Init(7,8).
    pub fn ordinary_main_loop() -> Self {
        Self {
            enabled: true,
            warp: true,
            alpha_cap_enabled: true,
            image_coefficient_bits: 0x3f4c_cccd,
            capture_coefficient_bits: 0x3e38_51ec,
            warp_bits: [0xbe4c_cccd, 0xbf6b_851f, 0x3e4c_cccd, 0],
            ..Self::default()
        }
    }

    /// Read the control and only its selected words. `words` starts at the
    /// CPersistence cursor, after AA's unconditional two-word advance.
    /// USA2D7A64..2D7D74 stores raw words with no domain check; only rows
    /// past the thirteenth, which write past the object, refuse.
    pub fn command(&mut self, words: &[u32]) -> io::Result<bool> {
        let control = *words
            .first()
            .ok_or_else(|| invalid("CPersistence control is missing"))?;
        let mut candidate = *self;
        let mut cursor = 1;
        let mut read = || -> io::Result<u32> {
            let value = words
                .get(cursor)
                .copied()
                .ok_or_else(|| invalid("CPersistence selected operand is missing"))?;
            cursor += 1;
            Ok(value)
        };
        if control & 0x0100 != 0 {
            candidate.image_coefficient_bits = read()?;
        }
        if control & 0x0200 != 0 {
            candidate.capture_coefficient_bits = read()?;
        }
        if control & 0x0400 != 0 {
            candidate.image_rgba = read()?;
        }
        if control & 0x0800 != 0 {
            candidate.warp_rgba = read()?;
        }
        if control & 0x1000 != 0 {
            for value in &mut candidate.warp_bits {
                *value = read()?;
            }
            candidate.warp = true;
        }
        let count = (control >> 28) as u8;
        if count != 0 {
            if usize::from(count) > STORED_LAYERS {
                // Row 13's y lands on +130 and row 14's on +134, past the
                // 0x130-byte object (operator new at 1F561C): heap memory
                // outside any object.
                return Err(unsupported(
                    "CPersistence rows past thirteen write past the 0x130-byte object",
                ));
            }
            candidate.layer_count = count;
            // USA2D7B98..2D7CF0: per row RGBA, x, y in that order; later
            // rows overwrite fields earlier selectors stored. Rows 9..12
            // store their y on +120..+12C.
            for index in 0..usize::from(count) {
                for row in [index, 9 + index, 17 + index] {
                    let value = read()?;
                    candidate.store_row(row, value)?;
                }
            }
        }
        // These switch writes follow optional parameters; warp-clear wins.
        if (control >> 6) & 3 == 1 {
            candidate.warp = false;
        }
        for (shift, value) in [
            (4, &mut candidate.capture),
            (2, &mut candidate.image),
            (0, &mut candidate.enabled),
        ] {
            let selected = (control >> shift) & 3;
            if selected != 0 {
                *value = selected != 1;
            }
        }
        let changed = candidate != *self;
        *self = candidate;
        Ok(changed)
    }

    /// The word at CPersistence+B8+4*index: RGBA rows end at +D8 (image
    /// coefficient), x rows run +DC..+F8, y rows +FC..+118, then +11C
    /// (capture coefficient) and the +120..+12C tail. Constructor208D50
    /// lays them out contiguously.
    fn row_mut(&mut self, index: usize) -> Option<&mut u32> {
        match index {
            0..=7 => self.layer_rgba.get_mut(index),
            8 => Some(&mut self.image_coefficient_bits),
            9..=16 => self
                .layer_offsets
                .get_mut(index - 9)
                .map(|pair| &mut pair[0]),
            17..=24 => self
                .layer_offsets
                .get_mut(index - 17)
                .map(|pair| &mut pair[1]),
            25 => Some(&mut self.capture_coefficient_bits),
            _ => None,
        }
    }

    fn store_row(&mut self, index: usize, value: u32) -> io::Result<()> {
        if let Some(word) = self.row_mut(index) {
            *word = value;
            return Ok(());
        }
        *self
            .tail_rows
            .get_mut(index.wrapping_sub(26))
            .ok_or_else(|| invalid("CPersistence row is outside its object"))? = Some(value);
        Ok(())
    }

    fn row(mut self, index: usize) -> io::Result<u32> {
        if let Some(word) = self.row_mut(index) {
            return Ok(*word);
        }
        match (index, self.tail_rows.get(index.wrapping_sub(26))) {
            // +120 between paints holds the last packet's quadword count
            // (208B48, at most CPrimitive::Alloc's 0x400): an exponent-zero
            // word, which the EE reads as +0.0 like this zero.
            (26, Some(None)) => Ok(0),
            (_, Some(Some(word))) => Ok(*word),
            _ => Err(invalid("CPersistence row is outside its drawn object")),
        }
    }

    /// MakePaintingListSub1F1C08 paints CPersistence on every MainLoop whose
    /// +96 is set, and PrepareForRendering208B48 then replaces +120 with its
    /// packet size after reading the rows. Call once per completed MainLoop.
    pub fn painted(&mut self) {
        if self.enabled {
            self.tail_rows[0] = None;
        }
    }

    /// PrepareForRendering's first uses of the tail, in order: 207458
    /// dereferences +12C (CPrimitive), 2074B0 reads CDB+3C6C through +128,
    /// and 2075F4 builds FRAME/TEX0 from +124. A script word in any of them
    /// is a garbage pointer, or a VRAM base outside the 128x256 history.
    fn check_painted_tail(self) -> io::Result<()> {
        for (word, message) in [
            (
                3,
                "CPersistence+12C holds a script word that PrepareForRendering dereferences as its CPrimitive",
            ),
            (
                2,
                "CPersistence+128 holds a script word that PrepareForRendering dereferences as its CDB",
            ),
            (
                1,
                "CPersistence+124 holds a script word that places the history on GS memory outside its 128x256 allocation",
            ),
        ] {
            if self.tail_rows[word].is_some() {
                return Err(unsupported(message));
            }
        }
        Ok(())
    }

    /// Compile the actual inherited TEX1_1 supplied by the preceding scene
    /// records. Camera construction writes0x61; CPPersistence does not write it.
    pub fn compile(self, initialized: bool, tex1: u64) -> io::Result<PersistencePlan> {
        if usize::from(self.layer_count) > STORED_LAYERS || self.layer_count == 0 {
            return Err(invalid("CPersistence has an invalid retained layer count"));
        }
        // 207450 returns before any packet or sprite while +96 is clear.
        let sampling = if self.enabled {
            self.check_painted_tail()?;
            SpriteSampling::from_tex1(tex1)?
        } else {
            SpriteSampling::default()
        };
        if self.enabled && usize::from(self.layer_count) > DRAWN_LAYERS {
            return Err(invalid("CPersistence rows past ten have no stored tail"));
        }
        let mut plan = PersistencePlan {
            enabled: self.enabled,
            initialize: self.enabled && !initialized,
            image: self.image,
            capture: self.capture,
            warp: self.warp,
            warp_rgba: self.warp_rgba,
            image_rgba: self.image_rgba,
            warp_xy: [0; 4],
            capture_alpha: 0,
            layer_count: self.layer_count,
            layers: [PersistenceLayer::default(); DRAWN_LAYERS],
            sampling,
        };
        if !self.enabled {
            return Ok(plan);
        }
        // 2083E4..208418: FIX keeps the low byte of cvt.w.s(128 * +11C).
        plan.capture_alpha = ee_word(ee_mul(128.0, ee_value(self.capture_coefficient_bits))) as u8;
        for (out, bits) in plan.warp_xy.iter_mut().zip(self.warp_bits) {
            *out = fixed_coordinate(bits);
        }
        // 207AF8..207B08: the warp sprite needs +97, +9A and +98.
        if !plan.initialize && plan.capture && plan.warp {
            let [x0, y0, x1, y1] = plan.warp_xy;
            // 207FD4..2080A0: corners (0,0) and the history's 128x256.
            packed_coordinate(ORIGIN[0], x0)?;
            packed_coordinate(ORIGIN[1], y0)?;
            packed_coordinate(ORIGIN[0] + i32::from(HISTORY_WIDTH) * 16, x1)?;
            packed_coordinate(ORIGIN[1] + i32::from(HISTORY_HEIGHT) * 16, y1)?;
        }
        // 208720..2087D4: first layer's coefficient is obtained by dividing
        // d8/count by (1-f6) count-1 times. Each later layer multiplies by
        // (1-d8/count). The intermediate operations retain f32 precision;
        // any +D8 bit pattern is used as the EE reads it, with no domain.
        let count = f32::from(self.layer_count);
        let divided = ee_div(ee_value(self.image_coefficient_bits), count);
        let mut alpha = divided;
        for _ in 1..self.layer_count {
            alpha = ee_div(alpha, ee_sub(1.0, alpha));
        }
        for index in 0..usize::from(self.layer_count) {
            // 20885C..2088B8: unsigned conversion, then sll 24 keeps the low byte.
            let alpha_byte = ee_unsigned(ee_mul(128.0, alpha)) as u8;
            let offset_xy = [
                fixed_coordinate(self.row(9 + index)?),
                fixed_coordinate(self.row(17 + index)?),
            ];
            // 208998..208A78: strip k spans X base+512k..base+512(k+1) and
            // Y base..base+16*height; the extremes bound every vertex.
            packed_coordinate(ORIGIN[0], offset_xy[0])?;
            packed_coordinate(ORIGIN[0] + LAYER_EXTENT[0], offset_xy[0])?;
            packed_coordinate(ORIGIN[1], offset_xy[1])?;
            packed_coordinate(ORIGIN[1] + LAYER_EXTENT[1], offset_xy[1])?;
            plan.layers[index] = PersistenceLayer {
                // Native ORs the authored alpha byte instead of replacing it.
                // 208894/208970: rows +B8/+DC/+FC, aliased past row 8.
                rgba: self.row(index)? | (u32::from(alpha_byte) << 24),
                offset_xy,
            };
            alpha = ee_mul(alpha, ee_sub(1.0, divided));
        }
        Ok(plan)
    }

    /// [`STATE_WORDS`], then a present/value pair per tail word only when a
    /// row has stored one or a restart follows, then the nonzero restart
    /// count, so earlier descriptors and digests are unchanged.
    pub fn words(self) -> Vec<u32> {
        let mut words = [0; STATE_WORDS];
        words[..6].copy_from_slice(&[
            u32::from(self.enabled),
            u32::from(self.image),
            u32::from(self.capture),
            u32::from(self.warp),
            u32::from(self.alpha_cap_enabled),
            u32::from(self.layer_count),
        ]);
        words[6..8].copy_from_slice(&[self.image_coefficient_bits, self.capture_coefficient_bits]);
        words[8..12].copy_from_slice(&self.warp_bits);
        words[12..14].copy_from_slice(&[self.warp_rgba, self.image_rgba]);
        words[14..22].copy_from_slice(&self.layer_rgba);
        for (out, pair) in words[22..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(self.layer_offsets)
        {
            *out = pair;
        }
        let mut words = words.to_vec();
        if self.tail_rows.iter().any(Option::is_some) || self.restarts != 0 {
            for row in self.tail_rows {
                words.extend([u32::from(row.is_some()), row.unwrap_or(0)]);
            }
        }
        if self.restarts != 0 {
            words.push(self.restarts);
        }
        words
    }

    pub fn from_words(words: &[u32]) -> io::Result<Self> {
        let extension = words.get(STATE_WORDS..).unwrap_or_default();
        let (tail, restarts) = match extension.split_at_checked(2 * TAIL_WORDS) {
            Some((tail, &[restarts])) if restarts != 0 => (tail, restarts),
            _ => (extension, 0),
        };
        if words.len() < STATE_WORDS
            || !(tail.is_empty() || tail.len() == 2 * TAIL_WORDS)
            || tail
                .chunks(2)
                .any(|pair| pair[0] > 1 || (pair[0] == 0 && pair[1] != 0))
            || words[..5].iter().any(|value| *value > 1)
            || !(1..=STORED_LAYERS as u32).contains(&words[5])
        {
            return Err(invalid("CPersistence retained descriptor is malformed"));
        }
        let mut tail_rows = [None; TAIL_WORDS];
        for (row, pair) in tail_rows.iter_mut().zip(tail.chunks(2)) {
            *row = (pair[0] != 0).then_some(pair[1]);
        }
        Ok(Self {
            enabled: words[0] != 0,
            image: words[1] != 0,
            capture: words[2] != 0,
            warp: words[3] != 0,
            alpha_cap_enabled: words[4] != 0,
            layer_count: words[5] as u8,
            image_coefficient_bits: words[6],
            capture_coefficient_bits: words[7],
            warp_bits: std::array::from_fn(|index| words[8 + index]),
            warp_rgba: words[12],
            image_rgba: words[13],
            layer_rgba: std::array::from_fn(|index| words[14 + index]),
            layer_offsets: std::array::from_fn(|index| {
                [words[22 + index * 2], words[23 + index * 2]]
            }),
            tail_rows,
            restarts,
        })
    }

    pub fn fold_digest(self, mut word: impl FnMut(u32)) {
        for value in self.words() {
            word(value);
        }
    }
}

/// One filter serves the warp, image and layer sprites. All four are PRIM
/// 0x156 (FST UV sprites: 207EFC, 208168, 2083F4, 208670) under the
/// inherited TEX1_1, and the GS picks the filter from LOD, never from the
/// sprite's size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SpriteSampling {
    pub linear: bool,
}
impl SpriteSampling {
    /// MXL 0 ignores MMIN (PCSX2 GSVertexTrace::Update, tested on the
    /// console). Otherwise LCM 1 fixes LOD at K (bits 32..43, signed 7.4):
    /// MMAG at or below zero, MMIN above it.
    pub fn from_tex1(tex1: u64) -> io::Result<Self> {
        let magnify = Self {
            linear: tex1 & 0x20 != 0,
        };
        if (tex1 >> 2) & 7 == 0 {
            return Ok(magnify);
        }
        if tex1 & 1 == 0 {
            // LCM 0 takes log2(1/|Q|) of a UV sprite whose A+D RGBAQ carries
            // Q = 0.0 (2083B4, 2088C4); no GS reference fixes that LOD.
            return Err(unsupported(
                "CPersistence inherited TEX1 takes a UV sprite's LOD from its zero Q",
            ));
        }
        let k = ((tex1 >> 32) as u32 & 0xfff) << 20;
        if k as i32 <= 0 {
            return Ok(magnify);
        }
        match (tex1 >> 6) & 7 {
            0 => Ok(Self { linear: false }),
            1 => Ok(Self { linear: true }),
            // Mipmapped minification reads levels through the inherited
            // MIPTBP1/2 bases, GS memory outside the 128x256 history.
            _ => Err(unsupported(
                "CPersistence inherited TEX1 minifies through mip levels outside its history",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PersistenceLayer {
    pub rgba: u32,
    pub offset_xy: [i32; 2],
}

/// Execute after buckets0..3, before4..12 (1F1BE8..1F1C30). History is
/// PSMCT32 128x256; all XY values retain GS four-bit fractional precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersistencePlan {
    pub enabled: bool,
    pub initialize: bool,
    pub image: bool,
    pub capture: bool,
    pub warp: bool,
    pub warp_rgba: u32,
    pub image_rgba: u32,
    pub warp_xy: [i32; 4],
    pub capture_alpha: u8,
    pub layer_count: u8,
    pub layers: [PersistenceLayer; DRAWN_LAYERS],
    pub sampling: SpriteSampling,
}

/// PrepareLight20CB58. Constructor copies global37F130 to bit1, so an
/// absent runtime write retains the ordinary constructor's disabled cap.
pub fn prepare_alpha(global_enabled: bool, flags_59d: Option<u8>, alpha: f32) -> f32 {
    if global_enabled && flags_59d.is_some_and(|flags| flags & 2 == 0) && alpha > ALPHA_CAP {
        ALPHA_CAP
    } else {
        alpha
    }
}

/// 208970..208984: cvt.w.s(16 * value).
fn fixed_coordinate(bits: u32) -> i32 {
    ee_word(ee_mul(16.0, ee_value(bits)))
}

/// XYOFFSET-relative sprite origin, (2048 - CDB+3C6C/2, 2048 - CDB+3C6E/2)
/// in 12.4 (2074BC..207510).
const ORIGIN: [i32; 2] = [
    (2048 - super::DRAW_WIDTH as i32 / 2) * 16,
    (2048 - super::DRAW_HEIGHT as i32 / 2) * 16,
];
/// A layer's 32-pixel strips (CDB+3C6C / 32, 2087D8) and its full height.
const LAYER_EXTENT: [i32; 2] = [
    super::DRAW_WIDTH as i32 / 32 * 512,
    super::DRAW_HEIGHT as i32 * 16,
];

/// Each XYZ2 adds the offset to its base with a 32-bit addu, then ORs the
/// sign-extended X into the whole word and Y << 16 into bits 16..63
/// (207FD4..2080A0, 208998..208A78). Outside 0..=0xFFFF a coordinate
/// spills into the Y or Z field or wraps, and the GS sorts those corners
/// into another, possibly reversed sprite that this pass does not draw.
fn packed_coordinate(base: i32, offset: i32) -> io::Result<()> {
    if (0..=0xffff).contains(&base.wrapping_add(offset)) {
        Ok(())
    } else {
        Err(unsupported(
            "CPersistence XYZ2 coordinate spills past its 16-bit GS field",
        ))
    }
}

// EE FPU operands as in battle_geometry: exponent-255 patterns are finite
// magnitudes (represented by IEEE's finite maximum), denormals read as zero
// and division by zero saturates. Instruction rounding is not emulated.
// Primary reference: PCSX2 pcsx2/FPU.cpp checkDivideByZero/checkOverflow.
pub(super) fn ee_value(bits: u32) -> f32 {
    let sign = f32::from_bits(bits & 0x8000_0000 | 0x3f80_0000);
    match bits & 0x7f80_0000 {
        0 => 0.0f32.copysign(sign),
        0x7f80_0000 => f32::MAX.copysign(sign),
        _ => f32::from_bits(bits),
    }
}
fn ee_bound(value: f32) -> f32 {
    if value.is_infinite() {
        f32::MAX.copysign(value)
    } else if value.is_subnormal() {
        0.0f32.copysign(value)
    } else {
        value
    }
}
fn ee_sub(a: f32, b: f32) -> f32 {
    ee_bound(a - b)
}
pub(super) fn ee_mul(a: f32, b: f32) -> f32 {
    ee_bound(a * b)
}
fn ee_div(a: f32, b: f32) -> f32 {
    if b == 0.0 {
        f32::from_bits((a.to_bits() ^ b.to_bits()) & 0x8000_0000 | f32::MAX.to_bits())
    } else {
        ee_bound(a / b)
    }
}
/// cvt.w.s truncates and saturates outside the signed word range.
pub(super) fn ee_word(value: f32) -> i32 {
    value as i32
}
/// 208864..2088AC: values from 2^31 subtract it, convert and set bit 31.
fn ee_unsigned(value: f32) -> u32 {
    const TWO_31: f32 = 2_147_483_648.0;
    if TWO_31 <= value {
        ee_word(ee_sub(value, TWO_31)) as u32 | 0x8000_0000
    } else {
        ee_word(value) as u32
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[cfg(test)]
#[path = "../../../tests/unit/world/global_visual/persistence.rs"]
mod tests;
