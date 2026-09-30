//! Original Pass1 interpolation instruction sequence, with explicit VU arithmetic.
//!
//! There is deliberately no default host-float backend: callers must supply the
//! arithmetic policy being verified. This implements interpolation, scratch
//! preparation and the following pair transform, not IDCT, overlap or PCM.
use std::io;

/// Original Pass1 reference contents, before subsequent IDCT uploads overwrite
/// part of VU memory. Values retain source bits; no host float conversion occurs.
#[derive(Debug, Clone)]
pub struct Tables {
    pub transform: [[u32; 4]; 16],
    pub lookup: [[u32; 2]; 512],
}

impl Tables {
    /// Read the exact 4,400-byte static reference shape verified in debug/USA.
    /// This decodes its data layout, not execution of a concatenated VIF stream.
    pub fn from_static_reference(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() != 4400 {
            return Err(super::invalid(
                "SAC Pass1 table reference must be 4400 bytes",
            ));
        }
        let reader = crate::reader::Reader::new(bytes);
        let word = |offset| reader.u32(offset).map_err(io::Error::other);
        let mut transform = [[0; 4]; 16];
        let mut lookup = [[0; 2]; 512];
        let mut offset = 0;
        for (destination, count, components) in [
            (0x1f0, 16, 4),
            (0x200, 128, 2),
            (0x280, 128, 2),
            (0x300, 128, 2),
            (0x380, 128, 2),
        ] {
            let command = if components == 4 {
                0x6c00_0000
            } else {
                0x6400_0000
            } | (count << 16)
                | destination;
            if word(offset)? != 0x0100_0404 || word(offset + 4)? != command {
                return Err(super::invalid("unexpected SAC Pass1 table command"));
            }
            let packet = crate::vif::unpack(bytes, offset + 4)?
                .ok_or_else(|| super::invalid("missing SAC table UNPACK"))?;
            for vector in 0..packet.count {
                for lane in 0..packet.components {
                    // Signed 32-bit UNPACK returns i64, preserving the source's
                    // low 32 bits when converted back to raw register contents.
                    let bits = packet.integer(vector, lane)? as u32;
                    if destination == 0x1f0 {
                        transform[vector][lane] = bits;
                    } else {
                        lookup[destination as usize - 0x200 + vector][lane] = bits;
                    }
                }
            }
            offset += 8 + packet.data.len();
        }
        if word(offset)? != 0x1400_0000 || word(offset + 4)? != 0x1100_0000 {
            return Err(super::invalid("unexpected SAC static table terminator"));
        }
        Ok(Self { transform, lookup })
    }
}

/// Raw VU register bits in and out; each call represents one instruction. Implementations own
/// rounding, exceptional operands, saturation and division. Binary operands retain source order:
/// hardware multiplication can distinguish 1 * 129.5 from 129.5 * 1.
pub trait VuArithmetic {
    fn itof0(&mut self, value: i32) -> io::Result<u32>;
    fn ftoi0(&mut self, bits: u32) -> io::Result<i32>;
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32>;
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32>;
    fn mul(&mut self, a: u32, b: u32) -> io::Result<u32>;
    fn div(&mut self, a: u32, b: u32) -> io::Result<u32>;
}

/// Accumulator operations are separate from scalar MUL/ADD. The backend must
/// decide accumulator precision and rounding; no fused/nonfused default is assumed.
pub trait VuAccumulator: VuArithmetic {
    type Accumulator;
    fn mula(&mut self, a: u32, b: u32) -> io::Result<Self::Accumulator>;
    fn madd(&mut self, acc: Self::Accumulator, a: u32, b: u32) -> io::Result<u32>;
    fn msub(&mut self, acc: Self::Accumulator, a: u32, b: u32) -> io::Result<u32>;
}

/// Materialize the 216 interpolated vectors and 40 copies of the entry vf1.
/// The raw register argument keeps numeric zeroing an explicit precondition.
pub fn prepare_scratch(groups: &[[u32; 32]; 27], vf1: [u32; 4]) -> [[u32; 4]; 256] {
    let mut memory = [vf1; 256];
    for (group_index, group) in groups.iter().enumerate() {
        for (vector_index, vector) in group.as_chunks::<4>().0.iter().enumerate() {
            memory[group_index * 8 + vector_index].copy_from_slice(vector);
        }
    }
    memory
}

/// Translate the stored results of VU 0x133..0x18d, in original pair/lane order.
///
/// Input includes the original scratch tail beyond the 216 interpolated vectors;
/// callers must establish those values instead of assuming uninitialized memory
/// is zero. Returns a copy so arithmetic failure cannot partially modify input.
/// Dead final-prefetch arithmetic and final flags are not reproduced by this
/// stored-result stage; a full instruction verifier must account for them.
pub fn transform_groups(
    memory: &[[u32; 4]; 256],
    tables: &Tables,
    arithmetic: &mut impl VuAccumulator,
) -> io::Result<[[u32; 4]; 256]> {
    let mut output = *memory;
    for group in 0..27 {
        let center = 8 + group * 8;
        for pair in 0..4 {
            let left = memory[center - 1 - pair];
            let right = memory[center + pair];
            let mut a = [0; 4];
            let mut b = [0; 4];
            for lane in 0..4 {
                let reversed = 3 - lane;
                let acc = arithmetic.mula(left[reversed], tables.transform[pair][lane])?;
                a[reversed] =
                    arithmetic.msub(acc, tables.transform[15 - pair][reversed], right[lane])?;
                let acc = arithmetic.mula(right[lane], tables.transform[7 - pair][reversed])?;
                b[lane] = arithmetic.madd(acc, tables.transform[8 + pair][lane], left[reversed])?;
            }
            output[center - 1 - pair] = a;
            output[center + pair] = b;
        }
    }
    Ok(output)
}

/// Expand the 27 selector-controlled groups into the 864 scalar values written
/// at VU data 0x000..0x0d7 before Pass1's following transform. Zero groups do not
/// consume coefficients or perform interpolation. Preconditions from
/// `interpolate` apply; this does not establish the arithmetic backend's fidelity.
pub fn expand_groups(
    channel: &super::Pass1Channel<'_>,
    tables: &Tables,
    arithmetic: &mut impl VuArithmetic,
) -> io::Result<[[u32; 32]; 27]> {
    let initial = usize::try_from(channel.initial_table_index)
        .ok()
        .and_then(|i| tables.lookup.get(i))
        .ok_or_else(|| super::invalid("SAC initial scale index outside table"))?[1];
    let curve = tables.lookup.map(|pair| pair[0]);
    let mut output = [[0; 32]; 27];
    for (group, output) in channel.groups.iter().zip(output.iter_mut()) {
        if group.selector == 0 {
            if !group.coefficients.is_empty() {
                return Err(super::invalid("zero SAC group contains coefficients"));
            }
            continue;
        }
        if group.coefficients.len() != 32 {
            return Err(super::invalid("nonzero SAC group requires 32 coefficients"));
        }
        // Original LQ.y at vi3+0x280, followed by MULy vf3, vf3, vf2.y.
        let group_scale = usize::try_from(group.selector)
            .ok()
            .and_then(|i| i.checked_add(0x80))
            .and_then(|i| tables.lookup.get(i))
            .ok_or_else(|| super::invalid("SAC group scale index outside table"))?[1];
        let scale = arithmetic.mul(group_scale, initial)?;
        for (&coefficient, output) in group.coefficients.iter().zip(output.iter_mut()) {
            *output = interpolate(coefficient, scale, &curve, arithmetic)?;
        }
    }
    Ok(output)
}

/// Reconstruct one coefficient through SAC's original VU 0x1a3..0x281 sequence.
///
/// `scale` is the already-computed product of the two table.y values; `curve`
/// contains the current VU memory x lanes beginning at data address 0x200.
/// This reduction requires vf1 to have been established as positive zero and
/// MAC zero/sign classification to match the signed halfword coefficient.
/// The caller must verify those preconditions for its execution backend.
pub fn interpolate(
    coefficient: i16,
    scale: u32,
    curve: &[u32],
    arithmetic: &mut impl VuArithmetic,
) -> io::Result<u32> {
    let signed = arithmetic.itof0(i32::from(coefficient))?;
    let absolute = signed & 0x7fff_ffff; // Original ABS instruction.
    let scaled = arithmetic.mul(absolute, scale)?;
    let index_float = arithmetic.mul(scaled, 0x4400_0000)?; // 512
    let upper_float = arithmetic.add(index_float, 0x3f80_0000)?; // +1 before FTOI0
    let lower_index = arithmetic.ftoi0(index_float)?;
    let lower_float = arithmetic.itof0(lower_index)?;
    let lower_endpoint = arithmetic.mul(lower_float, 0x3b00_0000)?; // 1/512
    let upper_index = arithmetic.ftoi0(upper_float)?;
    let upper_float = arithmetic.itof0(upper_index)?;
    let upper_endpoint = arithmetic.mul(upper_float, 0x3b00_0000)?;
    let numerator = arithmetic.sub(scaled, lower_endpoint)?;
    let denominator = arithmetic.sub(upper_endpoint, lower_endpoint)?;
    let q = arithmetic.div(numerator, denominator)?;

    // FMAND's zero bit selects zero endpoints but does not skip the DIV above.
    let (lower, upper) = if coefficient == 0 {
        (0, 0)
    } else {
        let index = usize::try_from(lower_index)
            .map_err(|_| super::invalid("negative SAC interpolation index"))?;
        if index == 511
            && curve.len() == 512
            && q & 0x7fff_ffff == 0
            && curve[index] > 0
            && curve[index] <= 0x4000_0000
        {
            // Original LQ at 0x23d wraps the upper address 0x400 to scratch0.
            // In the supported finite reconstruction state, an exact zero Q
            // makes that upper value irrelevant: subtracting a positive <=2
            // endpoint from finite scratch cannot overflow host f32, and its
            // product with zero adds back to the same nonzero lower endpoint.
            // Keep the remaining arithmetic calls; do not clamp fractional
            // out-of-table values or infer arbitrary scratch contents.
            (curve[index], curve[index])
        } else {
            let pair = index
                .checked_add(2)
                .and_then(|end| curve.get(index..end))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("SAC interpolation index {index} outside VU table (coefficient {coefficient}, scale {scale:08x})")))?;
            (pair[0], pair[1])
        }
    };
    let fraction = arithmetic.add(0, q)?; // ADDq vf4, vf1, Q
    let difference = arithmetic.sub(upper, lower)?;
    let weighted = arithmetic.mul(difference, fraction)?;
    let interpolated = arithmetic.add(weighted, lower)?;
    arithmetic.mul(
        interpolated,
        if coefficient < 0 {
            0xbf80_0000
        } else {
            0x3f80_0000
        },
    )
}

#[cfg(test)]
#[path = "../../tests/unit/sac/pass1/tests.rs"]
mod tests;
