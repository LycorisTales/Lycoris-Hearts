//! The vector unit's random register (R) as the particle code drives it.

/// The VU0 R register: always 0x3f800000 | 23 random bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng {
    pub r: u32,
}

impl Default for Rng {
    fn default() -> Self {
        Self { r: 0x3f80_0000 }
    }
}

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self {
            r: 0x3f80_0000 | (seed & 0x7f_ffff),
        }
    }

    /// VRXOR R, fs: R = 1.0-exponent | ((R ^ fs) & 0x7fffff).
    fn xor(&mut self, fs: u32) {
        self.r = 0x3f80_0000 | ((self.r ^ fs) & 0x7f_ffff);
    }

    /// VRNEXT: one LFSR step (bit 0 gets bit 4 ^ bit 22).
    fn next(&mut self) -> u32 {
        let x = (self.r >> 4) & 1;
        let y = (self.r >> 22) & 1;
        let r = (self.r << 1) ^ x ^ y;
        self.r = (r & 0x7f_ffff) | 0x3f80_0000;
        self.r
    }

    /// The draw the ppp random programs inline: five rounds of
    /// VRXOR R, 0xffffffff then VRNEXT, giving a value in [0, 1).
    pub fn sample(&mut self) -> f32 {
        let mut v = 0;
        for _ in 0..5 {
            self.xor(0xffff_ffff);
            v = self.next();
        }
        f32::from_bits(v) - 1.0
    }

    /// `r1 + r1`, or `r1 + r2` when `two` is set: a value in [0, 2).
    pub fn pair(&mut self, two: bool) -> f32 {
        let a = self.sample();
        if two { a + self.sample() } else { a + a }
    }

    /// The shared integer helper (one xor and step): 0..=32767.
    pub fn rand15(&mut self) -> i32 {
        self.xor(0xffff_ffff);
        let v = f32::from_bits(self.next()) - 1.0;
        (v * 32768.0) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lfsr_step_by_hand() {
        // R = 0x3f800010: bit 4 set, bit 22 clear. xor with ones flips the low
        // 23 bits to 0x7fffef; the step shifts in bit4(0)^bit22(1) = 1.
        let mut g = Rng { r: 0x3f80_0010 };
        g.xor(0xffff_ffff);
        assert_eq!(g.r, 0x3fff_ffef);
        assert_eq!(g.next(), 0x3f80_0000 | ((0x7f_ffef << 1) & 0x7f_ffff) | 1);
    }

    #[test]
    fn sample_range_and_determinism() {
        let mut a = Rng::new(0x1234);
        let mut b = Rng::new(0x1234);
        for _ in 0..1000 {
            let x = a.sample();
            assert!((0.0..1.0).contains(&x));
            assert_eq!(x.to_bits(), b.sample().to_bits());
            let n = a.rand15();
            assert!((0..32768).contains(&n));
            b.rand15();
        }
    }
}
