//! Portable reconstruction uses host IEEE rounding and preserves host subnormals.
//! Accumulators are non-fused and rounded; documented conversions are used.
//! This makes no PS2 bit-exact claim and is not a hardware backend.
use super::{
    comparison,
    conversion::{ftoi0, itof0},
    pass1::VuArithmetic,
};
use std::io;

/// Portable reconstruction arithmetic; not bit-exact PS2 or hardware validation.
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
        if a & 0x7fffffff == 0 && b & 0x7fffffff == 0 {
            Ok(b)
        } else {
            comparison::mini(a, b)
        }
    }
    fn max(&mut self, a: u32, b: u32) -> io::Result<u32> {
        if a & 0x7fffffff == 0 && b & 0x7fffffff == 0 {
            Ok(b)
        } else {
            comparison::max(a, b)
        }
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
