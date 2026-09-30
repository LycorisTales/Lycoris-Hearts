//! VU ITOF0/FTOI0 value semantics from SCEI VU User's Manual v3.1,
//! printed pages 24–26, 75 and 79. Integer operations avoid host rounding.
//! No flag changes; instruction scheduling is outside these scalar functions.

/// Convert signed integer to VU float bits, truncating excess precision.
pub fn itof0(value: i32) -> u32 {
    let magnitude = value.unsigned_abs();
    if magnitude == 0 {
        return 0;
    }
    let exponent = 31 - magnitude.leading_zeros();
    let significand = if exponent <= 23 {
        magnitude << (23 - exponent)
    } else {
        magnitude >> (exponent - 23)
    };
    ((value as u32) & 0x8000_0000) | ((exponent + 127) << 23) | (significand & 0x007f_ffff)
}

/// Convert VU float bits to signed integer, truncating and saturating overflow.
/// Exponent zero is VU zero; exponent 255 is a large value, not IEEE NaN/Inf.
pub fn ftoi0(bits: u32) -> i32 {
    let exponent = (bits >> 23) & 255;
    if exponent < 127 {
        return 0;
    }
    let negative = bits & 0x8000_0000 != 0;
    if exponent >= 158 {
        return if negative { i32::MIN } else { i32::MAX };
    }
    let significand = 0x0080_0000 | (bits & 0x007f_ffff);
    let magnitude = if exponent < 150 {
        significand >> (150 - exponent)
    } else {
        significand << (exponent - 150)
    };
    if negative {
        -(magnitude as i32)
    } else {
        magnitude as i32
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sac/conversion/tests.rs"]
mod tests;
