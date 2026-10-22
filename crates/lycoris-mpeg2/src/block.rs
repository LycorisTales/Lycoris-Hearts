//! Block coefficients (ITU-T H.262 §7.2–7.4): run/level decoding, inverse
//! scan, inverse quantisation, saturation and mismatch control.
//!
//! The decode functions fuse all of these, so each coefficient is stored
//! once, already reconstructed, at its raster position `v * 8 + u`.

use crate::bits::SliceReader;
use crate::vlc::{ByZeros, Direct, EOB, RunLevel};

/// Zig-zag scan (Figure 7-2): scan index → raster position.
pub const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Alternate scan (Figure 7-3): scan index → raster position.
pub const ALTERNATE: [u8; 64] = [
    0, 8, 16, 24, 1, 9, 2, 10, 17, 25, 32, 40, 48, 56, 57, 49, 41, 33, 26, 18, 3, 11, 4, 12, 19,
    27, 34, 42, 50, 58, 35, 43, 51, 59, 20, 28, 5, 13, 6, 14, 21, 29, 36, 44, 52, 60, 37, 45, 53,
    61, 22, 30, 7, 15, 23, 31, 38, 46, 54, 62, 39, 47, 55, 63,
];

/// Default intra quantiser matrix (§6.3.11), raster order.
pub const DEFAULT_INTRA_MATRIX: [u8; 64] = [
    8, 16, 19, 22, 26, 27, 29, 34, //
    16, 16, 22, 24, 27, 29, 34, 37, //
    19, 22, 26, 27, 29, 34, 34, 38, //
    22, 22, 26, 27, 29, 34, 37, 40, //
    22, 26, 27, 29, 32, 35, 40, 48, //
    26, 27, 29, 32, 35, 40, 48, 58, //
    26, 27, 29, 34, 38, 46, 56, 69, //
    27, 29, 35, 38, 46, 56, 69, 83,
];

/// Default non-intra quantiser matrix: 16 everywhere.
pub const DEFAULT_NON_INTRA_MATRIX: [u8; 64] = [16; 64];

/// Table 7-6, `quantiser_scale` for `q_scale_type` 1, by
/// `quantiser_scale_code` (code 0 is forbidden).
pub const NON_LINEAR_QUANTISER_SCALE: [u8; 32] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 18, 20, 22, 24, 28, 32, 36, 40, 44, 48, 52, 56, 64,
    72, 80, 88, 96, 104, 112,
];

/// `quantiser_scale` for a nonzero 5-bit `quantiser_scale_code` (§7.4.2.2).
pub fn quantiser_scale(code: u32, non_linear: bool) -> i32 {
    if non_linear {
        NON_LINEAR_QUANTISER_SCALE
            .get(code as usize)
            .map_or(0, |&scale| i32::from(scale))
    } else {
        (code as i32) * 2
    }
}

/// A transmitted matrix (always in zig-zag order, §6.3.11) in raster order.
pub fn matrix_to_raster(transmitted: &[u8; 64]) -> [u8; 64] {
    let mut raster = [0; 64];
    for (&weight, &position) in transmitted.iter().zip(&ZIGZAG) {
        raster[usize::from(position)] = weight;
    }
    raster
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    /// No code of the coefficient or DC size table matches.
    InvalidCode,
    /// Coefficients ran past the 64th.
    RunOverflow,
    /// An escape coded level 0 or -2048 (§7.2.2.3).
    ForbiddenLevel,
}

/// `dct_dc_differential` after its size code (§7.2.1).
#[inline]
pub fn dc_differential(bits: &mut SliceReader<'_>, sizes: &Direct<u8>) -> Result<i32, BlockError> {
    let entry = sizes.get(bits.peek32());
    if entry.len == 0 {
        return Err(BlockError::InvalidCode);
    }
    bits.skip(u32::from(entry.len));
    let size = u32::from(entry.value);
    if size == 0 {
        return Ok(0);
    }
    let value = bits.read(size) as i32;
    Ok(if value >> (size - 1) == 0 {
        value + 1 - (1 << size)
    } else {
        value
    })
}

/// The next run and signed level, or `None` at end of block.
#[inline(always)]
fn run_level(
    bits: &mut SliceReader<'_>,
    table: &ByZeros<RunLevel>,
) -> Result<Option<(usize, i32)>, BlockError> {
    let word = bits.peek32();
    let entry = table.get(word);
    let len = u32::from(entry.len);
    if len == 0 {
        return Err(BlockError::InvalidCode);
    }
    let RunLevel { run, level } = entry.value;
    if run < 64 {
        let magnitude = i32::from(level);
        let negative = (word >> (31 - len)) & 1 == 1;
        bits.skip(len + 1);
        return Ok(Some((
            usize::from(run),
            if negative { -magnitude } else { magnitude },
        )));
    }
    if entry.value == EOB {
        bits.skip(len);
        return Ok(None);
    }
    // Escape: 6-bit code, 6-bit run, 12-bit two's-complement level.
    let run = ((word >> 20) & 63) as usize;
    let level = ((word << 12) as i32) >> 20;
    bits.skip(24);
    if level == 0 || level == -2048 {
        return Err(BlockError::ForbiddenLevel);
    }
    Ok(Some((run, level)))
}

/// Mismatch control (§7.4.4): an even coefficient sum toggles the LSB of
/// `F[7][7]`.
#[inline(always)]
fn mismatch_control(block: &mut [i32; 64], sum: i32) {
    if sum & 1 == 0 {
        block[63] ^= 1;
    }
}

/// Decodes an intra block's AC coefficients into `block`, which must be
/// zero on entry. `dc` is the reconstructed `F''[0][0]`.
#[inline]
pub fn decode_intra(
    bits: &mut SliceReader<'_>,
    table: &ByZeros<RunLevel>,
    scan: &[u8; 64],
    weights: &[u8; 64],
    quantiser_scale: i32,
    dc: i32,
    block: &mut [i32; 64],
) -> Result<(), BlockError> {
    let dc = dc.clamp(-2048, 2047);
    block[0] = dc;
    let mut sum = dc;
    let mut n = 1;
    while let Some((run, level)) = run_level(bits, table)? {
        n += run;
        let Some(&position) = scan.get(n) else {
            return Err(BlockError::RunOverflow);
        };
        let position = usize::from(position);
        let value =
            (level * i32::from(weights[position]) * quantiser_scale / 16).clamp(-2048, 2047);
        block[position] = value;
        sum += value;
        n += 1;
    }
    mismatch_control(block, sum);
    Ok(())
}

/// Decodes a non-intra block (Table B-14) into `block`, which must be zero
/// on entry.
#[inline]
pub fn decode_non_intra(
    bits: &mut SliceReader<'_>,
    table: &ByZeros<RunLevel>,
    scan: &[u8; 64],
    weights: &[u8; 64],
    quantiser_scale: i32,
    block: &mut [i32; 64],
) -> Result<(), BlockError> {
    let reconstruct = |level: i32, weight: u8| {
        ((2 * level + level.signum()) * i32::from(weight) * quantiser_scale / 32).clamp(-2048, 2047)
    };
    let mut sum = 0;
    let mut n = 0;
    // dct_coeff_first: `1s` is run 0, level 1 (Table B-14 note).
    let word = bits.peek32();
    if word >> 31 == 1 {
        bits.skip(2);
        let level = if (word >> 30) & 1 == 1 { -1 } else { 1 };
        let position = usize::from(scan[0]);
        let value = reconstruct(level, weights[position]);
        block[position] = value;
        sum += value;
        n = 1;
    }
    while let Some((run, level)) = run_level(bits, table)? {
        n += run;
        let Some(&position) = scan.get(n) else {
            return Err(BlockError::RunOverflow);
        };
        let position = usize::from(position);
        let value = reconstruct(level, weights[position]);
        block[position] = value;
        sum += value;
        n += 1;
    }
    mismatch_control(block, sum);
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/block/tests.rs"]
mod tests;
