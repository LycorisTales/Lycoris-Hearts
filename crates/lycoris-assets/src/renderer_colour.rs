//! Retained renderer colour and automatic transparency, debug22CBF0/212E80.
use std::io;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RendererColour {
    pub base_560: [f32; 4],
    pub multiplier_570: [f32; 4],
    pub combined_580: [f32; 4],
    pub transparency_210: u8,
    pub flags_59d: u8,
}

impl RendererColour {
    /// Polygon virtual4C21E910: returned class publishes both cached792 and60.
    /// Missing payload retains the dirty bit; a present payload clears it.
    /// The callback is deliberately lazy for forced and cached paths.
    pub fn polygon_transparency(
        &mut self,
        object_flags: u16,
        cached_792: u8,
        payload: impl FnOnce() -> io::Result<Option<lycoris_formats::fps::TransparencyHeader>>,
    ) -> io::Result<u8> {
        if object_flags & 0x1000 != 0 {
            return Ok(7);
        }
        if self.flags_59d & 8 == 0 {
            return Ok(cached_792);
        }
        if self.flags_59d & 0x10 != 0 {
            return Ok(10);
        }
        let mut class = if self.transparency_210 == 0 { 0 } else { 2 };
        let Some(header) = payload()? else {
            return Ok(class);
        };
        self.flags_59d &= !8;
        if header.flags_54 & 1 != 0 {
            return Ok(8);
        }
        if header.field_04 != 0 {
            class = match header.kind_3c {
                2 => 1,
                4 => 6,
                3 => 3,
                5 => 8,
                6 => 11,
                _ => 2,
            };
        }
        Ok(class)
    }

    /// Renderer constructor22D0C0 initializes each colour vector to one and
    /// transparency to zero.59D bits5..7 survive; bits0/3 become one, bits2/4
    /// zero and bit1 copies the manager byte's low bit. Keep those inputs
    /// explicit rather than guessing allocator bytes or global manager state.
    pub fn from_constructor(previous_flags_59d: u8, manager_3b0bb0: u8) -> Self {
        Self {
            base_560: [1.; 4],
            multiplier_570: [1.; 4],
            combined_580: [1.; 4],
            transparency_210: 0,
            flags_59d: (previous_flags_59d & 0xe0) | 9 | ((manager_3b0bb0 & 1) << 1),
        }
    }

    pub fn set_auto_transparent(&mut self, amount: f32) -> io::Result<bool> {
        if !amount.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite automatic transparency",
            ));
        }
        if amount < 0. {
            return Ok(false);
        }
        let mut multiplier = self.multiplier_570;
        multiplier[3] = if amount < 1. { amount } else { 1. };
        let combined = std::array::from_fn(|i| self.base_560[i] * multiplier[i]);
        if !combined.iter().all(|v: &f32| v.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "renderer colour overflow",
            ));
        }
        self.transparency_210 = if amount < 1. { 2 } else { 0 };
        self.flags_59d |= 8;
        self.multiplier_570 = multiplier;
        self.combined_580 = combined;
        Ok(true)
    }
}
