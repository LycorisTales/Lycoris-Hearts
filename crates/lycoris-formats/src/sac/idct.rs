//! Stored-result translation of original SAC VU 0x282..0x2d1.
//!
//! The expression/address proof is in sac-idct-expressions.json. Pipeline timing
//! and numeric fidelity remain separate requirements; no default backend exists.
use super::pass1::VuAccumulator;
use std::io;

/// Original 4,144-byte static IDCT reference: four V4-32 uploads followed
/// by the unpatched MSCAL placeholder and three NOP words.
#[derive(Debug, Clone)]
pub struct Tables {
    pub vectors: [[u32; 4]; 256],
}

impl Tables {
    pub fn from_static_reference(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() != 4144 {
            return Err(super::invalid("SAC IDCT reference must be 4144 bytes"));
        }
        let reader = crate::reader::Reader::new(bytes);
        let word = |offset| reader.u32(offset).map_err(io::Error::other);
        let mut vectors = [[0; 4]; 256];
        for block in 0..4 {
            let offset = block * 1032;
            let command = 0x6c40_0300 | (block as u32 * 64);
            if word(offset)? != 0x0100_0404 || word(offset + 4)? != command {
                return Err(super::invalid("unexpected SAC IDCT table command"));
            }
            let packet = crate::vif::unpack(bytes, offset + 4)?
                .ok_or_else(|| super::invalid("missing SAC IDCT UNPACK"))?;
            for vector in 0..64 {
                for (lane, value) in vectors[block * 64 + vector].iter_mut().enumerate() {
                    *value = packet.integer(vector, lane)? as u32;
                }
            }
        }
        if word(4128)? != 0x1400_0000 || (4132..4144).step_by(4).any(|o| word(o).ok() != Some(0)) {
            return Err(super::invalid("unexpected SAC static IDCT terminator"));
        }
        Ok(Self { vectors })
    }
}

/// MADDA retains an accumulator result, unlike MADD's vector-register result.
/// Backends must implement both without assuming identical precision/rounding.
pub trait VuDotAccumulator: VuAccumulator {
    fn madda(&mut self, acc: Self::Accumulator, a: u32, b: u32) -> io::Result<Self::Accumulator>;

    /// Four lane-wise dot products of `N >= 2` vector pairs. Lanes x, y, z
    /// and w run in turn: MULA of the first pair, MADDA of the middle pairs
    /// and MADD of the last. A backend may compute the lanes together only
    /// when that keeps every lane's result and the MADD flag state.
    fn dot_lanes<const N: usize>(
        &mut self,
        a: &[[u32; 4]; N],
        b: &[[u32; 4]; N],
    ) -> io::Result<[u32; 4]>
    where
        Self: Sized,
    {
        dot_lanes_in_order(self, a, b)
    }
}

/// [`VuDotAccumulator::dot_lanes`] one instruction at a time.
pub(crate) fn dot_lanes_in_order<A: VuDotAccumulator, const N: usize>(
    arithmetic: &mut A,
    a: &[[u32; 4]; N],
    b: &[[u32; 4]; N],
) -> io::Result<[u32; 4]> {
    const { assert!(N >= 2) };
    let mut sums = [0; 4];
    for (lane, sum) in sums.iter_mut().enumerate() {
        let mut acc = arithmetic.mula(a[0][lane], b[0][lane])?;
        for (x, y) in a[1..N - 1].iter().zip(&b[1..N - 1]) {
            acc = arithmetic.madda(acc, x[lane], y[lane])?;
        }
        *sum = arithmetic.madd(acc, a[N - 1][lane], b[N - 1][lane])?;
    }
    Ok(sums)
}

/// Transform the 256 scratch vectors using the 256 IDCT table vectors loaded at
/// VU 0x300..0x3ff. Output corresponds to the same VU address range. Tables are
/// passed separately because the original loop overwrites each eight-vector
/// table block only after loading it into registers.
///
/// Preserves eight-product accumulator order, lane-specific horizontal ADD
/// order, and the final MUL by 0.25. Extra pipelined calculations that do not
/// reach stored results and register/flag state at exit are not reproduced.
pub fn transform(
    scratch: &[[u32; 4]; 256],
    tables: &[[u32; 4]; 256],
    arithmetic: &mut impl VuDotAccumulator,
) -> io::Result<[[u32; 4]; 256]> {
    let mut output = [[0; 4]; 256];
    let blocks = scratch.as_chunks::<8>().0;
    for (table, vectors) in tables.as_chunks::<8>().0.iter().enumerate() {
        for (block, inputs) in blocks.iter().enumerate() {
            let sums = arithmetic.dot_lanes(inputs, vectors)?;
            let lane = block % 4;
            let opposite = (lane + 2) % 4;
            let first = arithmetic.add(sums[(lane + 1) % 4], sums[lane])?;
            let second = arithmetic.add(sums[(opposite + 1) % 4], sums[opposite])?;
            let reduced = arithmetic.add(first, second)?;
            output[table * 8 + block / 4][lane] = arithmetic.mul(reduced, 0x3e80_0000)?;
        }
    }
    Ok(output)
}

#[cfg(test)]
#[path = "../../tests/unit/sac/idct/tests.rs"]
mod tests;
