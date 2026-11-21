//! Portable reconstruction uses host IEEE rounding and preserves host subnormals.
//! Accumulators are non-fused and rounded; documented conversions are used.
//! This makes no bit-exact hardware claim and is not a hardware backend.
use super::{
    comparison,
    conversion::{ftoi0, itof0},
    pass1::VuArithmetic,
};
use std::io;

/// Portable reconstruction arithmetic; not bit-exact hardware arithmetic.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Portable {
    signs: u8,
    lanes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PortableCheckpoint {
    pub signs: u8,
    pub lanes: u8,
}

impl Portable {
    pub fn snapshot(&self) -> PortableCheckpoint {
        PortableCheckpoint {
            signs: self.signs,
            lanes: self.lanes as u8,
        }
    }

    pub fn from_snapshot(saved: PortableCheckpoint) -> io::Result<Self> {
        let allowed = if saved.lanes == 0 {
            0
        } else {
            0xf0u8 & (0xffu8 << (8 - saved.lanes.min(4)))
        };
        if saved.lanes > 4 || saved.signs & !allowed != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid portable SAC arithmetic checkpoint",
            ));
        }
        Ok(Self {
            signs: saved.signs,
            lanes: usize::from(saved.lanes),
        })
    }
}
fn valid(v: u32) -> io::Result<f32> {
    if v >> 23 & 255 == 255 {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported nonfinite VU value",
        ))
    } else {
        Ok(f32::from_bits(v))
    }
}
fn finish(v: f32) -> io::Result<u32> {
    if v.is_finite() {
        Ok(v.to_bits())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "nonfinite arithmetic result",
        ))
    }
}
impl super::pass1::VuArithmetic for Portable {
    fn itof0(&mut self, v: i32) -> io::Result<u32> {
        Ok(itof0(v))
    }
    fn ftoi0(&mut self, v: u32) -> io::Result<i32> {
        Ok(ftoi0(v))
    }
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32> {
        finish(valid(a)? + valid(b)?)
    }
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32> {
        finish(valid(a)? - valid(b)?)
    }
    fn mul(&mut self, a: u32, b: u32) -> io::Result<u32> {
        finish(valid(a)? * valid(b)?)
    }
    fn div(&mut self, a: u32, b: u32) -> io::Result<u32> {
        finish(valid(a)? / valid(b)?)
    }
}
impl super::pass1::VuAccumulator for Portable {
    type Accumulator = u32;
    fn mula(&mut self, a: u32, b: u32) -> io::Result<u32> {
        self.mul(a, b)
    }
    fn madd(&mut self, a: u32, b: u32, c: u32) -> io::Result<u32> {
        let p = self.mul(b, c)?;
        let v = self.add(a, p)?;
        if self.lanes >= 4 {
            self.lanes = 0;
            self.signs = 0
        }
        if v & 0x80000000 != 0 {
            self.signs |= 0x80 >> self.lanes
        }
        self.lanes += 1;
        Ok(v)
    }
    fn msub(&mut self, a: u32, b: u32, c: u32) -> io::Result<u32> {
        let p = self.mul(b, c)?;
        self.sub(a, p)
    }
}
impl super::idct::VuDotAccumulator for Portable {
    fn madda(&mut self, a: u32, b: u32, c: u32) -> io::Result<u32> {
        let p = self.mul(b, c)?;
        self.add(a, p)
    }
}
impl super::output::VuOutputArithmetic for Portable {
    fn mini(&mut self, a: u32, b: u32) -> io::Result<u32> {
        select_mini(a, b)
    }
    fn max(&mut self, a: u32, b: u32) -> io::Result<u32> {
        select_max(a, b)
    }
}
impl super::pass3::VuPass3Arithmetic for Portable {
    fn take_window_sign_mask(&mut self) -> io::Result<u8> {
        if self.lanes != 4 {
            return Err(io::Error::other("incomplete window lanes"));
        }
        let s = self.signs;
        self.lanes = 0;
        self.signs = 0;
        Ok(s)
    }
}
#[inline]
fn select_mini(a: u32, b: u32) -> io::Result<u32> {
    if a & 0x7fffffff == 0 && b & 0x7fffffff == 0 {
        Ok(b)
    } else {
        comparison::mini(a, b)
    }
}
#[inline]
fn select_max(a: u32, b: u32) -> io::Result<u32> {
    if a & 0x7fffffff == 0 && b & 0x7fffffff == 0 {
        Ok(b)
    } else {
        comparison::max(a, b)
    }
}

/// The top bit is set exactly when the exponent is 255.
#[inline(always)]
fn nonfinite_mark(bits: u32) -> u32 {
    (bits & 0x7f80_0000).wrapping_add(0x0080_0000)
}

/// Whether any word has exponent 255, which [`Portable`] refuses as an operand.
pub(crate) fn any_nonfinite(words: &[u32]) -> bool {
    let mut marks = 0;
    for &word in words {
        marks |= nonfinite_mark(word);
    }
    marks & 0x8000_0000 != 0
}

/// [`Portable`] with its non-finite checks deferred: the same IEEE operations
/// on the same operands, inlined, recording a non-finite result instead of
/// failing at it. A run is only worth keeping when nothing was recorded; any
/// other run must be repeated with [`Portable`] from the same starting state.
pub(crate) struct Deferred {
    signs: u8,
    lanes: usize,
    marks: u32,
}

impl Deferred {
    pub(crate) fn new(start: &Portable) -> Self {
        Self {
            signs: start.signs,
            lanes: start.lanes,
            marks: 0,
        }
    }

    /// The equivalent [`Portable`], or `None` once any result was non-finite.
    pub(crate) fn into_portable(self) -> Option<Portable> {
        if self.marks & 0x8000_0000 != 0 {
            return None;
        }
        Some(Portable {
            signs: self.signs,
            lanes: self.lanes,
        })
    }

    #[inline(always)]
    fn mark(&mut self, bits: u32) -> u32 {
        self.marks |= nonfinite_mark(bits);
        bits
    }

    /// Portable's MADD sign bookkeeping without branches.
    #[inline(always)]
    fn record_sign(&mut self, value: u32) {
        // A MADD after four lanes starts a new group.
        let restart = self.lanes >= 4;
        let lanes = if restart { 0 } else { self.lanes };
        let signs = if restart { 0 } else { self.signs };
        self.signs = signs | ((((value >> 31) as u8) << 7) >> lanes);
        self.lanes = lanes + 1;
    }
}

#[inline(always)]
fn lane_products(a: [u32; 4], b: [u32; 4]) -> [f32; 4] {
    std::array::from_fn(|lane| f32::from_bits(a[lane]) * f32::from_bits(b[lane]))
}

impl super::pass1::VuArithmetic for Deferred {
    #[inline(always)]
    fn itof0(&mut self, v: i32) -> io::Result<u32> {
        Ok(itof0(v))
    }
    #[inline(always)]
    fn ftoi0(&mut self, v: u32) -> io::Result<i32> {
        Ok(ftoi0(v))
    }
    #[inline(always)]
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(self.mark((f32::from_bits(a) + f32::from_bits(b)).to_bits()))
    }
    #[inline(always)]
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(self.mark((f32::from_bits(a) - f32::from_bits(b)).to_bits()))
    }
    #[inline(always)]
    fn mul(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(self.mark((f32::from_bits(a) * f32::from_bits(b)).to_bits()))
    }
    #[inline(always)]
    fn div(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(self.mark((f32::from_bits(a) / f32::from_bits(b)).to_bits()))
    }
}
impl super::pass1::VuAccumulator for Deferred {
    type Accumulator = u32;
    #[inline(always)]
    fn mula(&mut self, a: u32, b: u32) -> io::Result<u32> {
        self.mul(a, b)
    }
    #[inline(always)]
    fn madd(&mut self, a: u32, b: u32, c: u32) -> io::Result<u32> {
        let p = self.mul(b, c)?;
        let v = self.add(a, p)?;
        self.record_sign(v);
        Ok(v)
    }
    #[inline(always)]
    fn msub(&mut self, a: u32, b: u32, c: u32) -> io::Result<u32> {
        let p = self.mul(b, c)?;
        self.sub(a, p)
    }
}
impl super::idct::VuDotAccumulator for Deferred {
    #[inline(always)]
    fn madda(&mut self, a: u32, b: u32, c: u32) -> io::Result<u32> {
        let p = self.mul(b, c)?;
        self.add(a, p)
    }

    /// All four lanes at once, each in its own instruction order. Only the
    /// four results are marked: a non-finite operand, product or partial sum
    /// leaves every later sum non-finite, and nothing here divides or selects.
    #[inline(always)]
    fn dot_lanes<const N: usize>(
        &mut self,
        a: &[[u32; 4]; N],
        b: &[[u32; 4]; N],
    ) -> io::Result<[u32; 4]> {
        const { assert!(N >= 2) };
        if (1..4).contains(&self.lanes) {
            return super::idct::dot_lanes_in_order(self, a, b);
        }
        let mut sums = lane_products(a[0], b[0]);
        for (x, y) in a[1..].iter().zip(&b[1..]) {
            for (sum, product) in sums.iter_mut().zip(lane_products(*x, *y)) {
                *sum += product;
            }
        }
        let values = sums.map(f32::to_bits);
        let mut mask = 0;
        for (lane, &value) in values.iter().enumerate() {
            self.mark(value);
            mask |= ((value >> 31) as u8) << (7 - lane);
        }
        // Four MADDs from an empty or a complete group leave a complete one.
        self.signs = if self.lanes == 0 {
            self.signs | mask
        } else {
            mask
        };
        self.lanes = 4;
        Ok(values)
    }
}
impl super::output::VuOutputArithmetic for Deferred {
    #[inline(always)]
    fn mini(&mut self, a: u32, b: u32) -> io::Result<u32> {
        select_mini(a, b)
    }
    #[inline(always)]
    fn max(&mut self, a: u32, b: u32) -> io::Result<u32> {
        select_max(a, b)
    }
}
impl super::pass3::VuPass3Arithmetic for Deferred {
    #[inline(always)]
    fn take_window_sign_mask(&mut self) -> io::Result<u8> {
        if self.lanes != 4 {
            return Err(io::Error::other("incomplete window lanes"));
        }
        let s = self.signs;
        self.lanes = 0;
        self.signs = 0;
        Ok(s)
    }
}
