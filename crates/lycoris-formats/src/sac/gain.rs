//! Gain preparation recovered from USA IOP and original VU instructions.
use super::pass1::VuArithmetic;
use std::io;

/// USA Csd 0x2c18..0x2c44 combines signed controls at +0xb6 and +0x499a,
/// divides by 128 toward zero, then stores the low halfword for both channels.
/// Control-source meaning/defaults remain outside this arithmetic helper.
pub fn combine_controls(first: i16, second: i16) -> i16 {
    ((i32::from(first) * i32::from(second)) / 128) as i16
}

/// Prepare the gain vector stored by Pass3 at VU address zero. The input is
/// the signed VIF-unpacked halfword: ITOF0, ADDx with vf0, then SUBw on w.
/// Other lanes converted by the original ITOF0 do not reach this stored value.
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
