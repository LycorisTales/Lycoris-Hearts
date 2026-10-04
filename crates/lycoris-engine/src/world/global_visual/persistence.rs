//! USA CPersistence stores (2D7A64) and packet arithmetic (207420).
//! Pixels and native97 initialization belong to the accepted Draw consumer.
use std::io;

pub const HISTORY_WIDTH: u16 = 128;
pub const HISTORY_HEIGHT: u16 = 256;
pub const MAX_LAYERS: usize = 8;
pub const STATE_WORDS: usize = 38;
pub const ALPHA_CAP: f32 = f32::from_bits(0x3f7e_353f);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// All validation precedes stores, including the native eight-row limit.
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
            if usize::from(count) > MAX_LAYERS {
                return Err(unsupported(
                    "CPersistence layer count exceeds native eight-row storage",
                ));
            }
            candidate.layer_count = count;
            for index in 0..usize::from(count) {
                candidate.layer_rgba[index] = read()?;
                candidate.layer_offsets[index] = [read()?, read()?];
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

    /// Compile the actual inherited TEX1_1 supplied by the preceding scene
    /// records. Camera construction writes0x61; CPPersistence does not write it.
    pub fn compile(self, initialized: bool, tex1: u64) -> io::Result<PersistencePlan> {
        if usize::from(self.layer_count) > MAX_LAYERS || self.layer_count == 0 {
            return Err(invalid("CPersistence has an invalid retained layer count"));
        }
        let sampling = SpriteSampling::from_tex1(tex1)?;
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
            layers: [PersistenceLayer::default(); MAX_LAYERS],
            sampling,
        };
        if !self.enabled {
            return Ok(plan);
        }
        plan.capture_alpha =
            native_integer(128.0 * coefficient(self.capture_coefficient_bits)?)? as u8;
        for (out, bits) in plan.warp_xy.iter_mut().zip(self.warp_bits) {
            *out = fixed_coordinate(bits)?;
        }
        // 208720..2087D4: first layer's coefficient is obtained by dividing
        // d8/count by (1-f6) count-1 times. Each later layer multiplies by
        // (1-d8/count). The intermediate operations retain f32 precision.
        let divided = coefficient(self.image_coefficient_bits)? / f32::from(self.layer_count);
        let mut alpha = divided;
        for _ in 1..self.layer_count {
            alpha /= 1.0 - alpha;
        }
        for index in 0..usize::from(self.layer_count) {
            let alpha_byte = native_integer(128.0 * alpha)? as u8;
            plan.layers[index] = PersistenceLayer {
                // Native ORs the authored alpha byte instead of replacing it.
                rgba: self.layer_rgba[index] | (u32::from(alpha_byte) << 24),
                offset_xy: [
                    fixed_coordinate(self.layer_offsets[index][0])?,
                    fixed_coordinate(self.layer_offsets[index][1])?,
                ],
            };
            alpha *= 1.0 - divided;
        }
        Ok(plan)
    }

    pub fn words(self) -> [u32; STATE_WORDS] {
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
        words
    }

    pub fn from_words(words: &[u32]) -> io::Result<Self> {
        if words.len() != STATE_WORDS
            || words[..5].iter().any(|value| *value > 1)
            || !(1..=MAX_LAYERS as u32).contains(&words[5])
        {
            return Err(invalid("CPersistence retained descriptor is malformed"));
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
        })
    }

    pub fn fold_digest(self, mut word: impl FnMut(u32)) {
        for value in self.words() {
            word(value);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpriteSampling {
    pub magnify_linear: bool,
    pub minify_linear: bool,
}
impl SpriteSampling {
    pub fn from_tex1(tex1: u64) -> io::Result<Self> {
        let minify = (tex1 >> 6) & 7;
        if tex1 & 0x1c != 0 || minify > 1 || tex1 >> 32 != 0 {
            return Err(unsupported(
                "CPersistence inherited TEX1 requires an unqualified mip/LOD consumer",
            ));
        }
        Ok(Self {
            magnify_linear: tex1 & 0x20 != 0,
            minify_linear: minify == 1,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PersistenceLayer {
    pub rgba: u32,
    pub offset_xy: [i32; 2],
}

/// Execute after buckets0..3, before4..12 (1F1BE8..1F1C30). History is
/// PSMCT32 128x256; all XY values retain GS four-bit fractional precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub layers: [PersistenceLayer; MAX_LAYERS],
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

fn coefficient(bits: u32) -> io::Result<f32> {
    let value = f32::from_bits(bits);
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(unsupported(
            "CPersistence coefficient is outside the qualified ordinary domain",
        ));
    }
    Ok(value)
}
fn fixed_coordinate(bits: u32) -> io::Result<i32> {
    let value = native_integer(16.0 * f32::from_bits(bits))?;
    if !(-32_768..=32_767).contains(&value) {
        return Err(unsupported(
            "CPersistence XY wrap needs an unqualified VRAM consumer",
        ));
    }
    Ok(value)
}
fn native_integer(value: f32) -> io::Result<i32> {
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        return Err(unsupported(
            "CPersistence conversion is outside finite EE CVT.W.S range",
        ));
    }
    Ok(value.trunc() as i32)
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
