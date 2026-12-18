//! Combine signed gain controls and prepare the per-channel gain vector.
use super::pass1::VuArithmetic;
use std::io;

/// Combines the two signed gain controls, divides by 128 toward zero, then
/// stores the low halfword for both channels. Control-source meaning/defaults
/// remain outside this arithmetic helper.
pub fn combine_controls(first: i16, second: i16) -> i16 {
    ((i32::from(first) * i32::from(second)) / 128) as i16
}

/// Expand the signed VIF halfword to all four lanes. Keep the final lane's
/// add-one and subtract-one steps separate to preserve rounding.
pub fn prepare(value: i16, arithmetic: &mut impl VuArithmetic) -> io::Result<[u32; 4]> {
    let scalar = arithmetic.itof0(i32::from(value))?;
    let mut gain = [0; 4];
    for (lane, result) in gain.iter_mut().enumerate() {
        *result = arithmetic.add(if lane == 3 { 0x3f80_0000 } else { 0 }, scalar)?;
    }
    gain[3] = arithmetic.sub(gain[3], 0x3f80_0000)?;
    Ok(gain)
}

#[cfg(test)]
#[path = "../../tests/unit/sac/gain/tests.rs"]
mod tests;
