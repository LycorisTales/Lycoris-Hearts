//! Original Pass3 sixteen-product window accumulation, before gain/bias.
use super::idct::VuDotAccumulator;
use std::io;

/// Apply original 0x502..0x528 stored-result gain/bias operations. `sign_mask`
/// contains MAC sign bits 0x80/0x40/0x20/0x10 captured from the final window MADD,
/// BEFORE multiplication by gain. The caller must establish those flags using
/// its verified VU backend; inferring them from host floats is not assumed.
pub fn apply_gain_bias(
    window: [u32; 4],
    gain: [u32; 4],
    sign_mask: u8,
    arithmetic: &mut impl super::pass1::VuArithmetic,
) -> io::Result<[u32; 4]> {
    apply_gain_bias_with_register(window, gain, sign_mask, arithmetic).map(|(output, _)| output)
}

/// Also retain vf2 for the next outer iteration's original MULx zeroing.
pub(crate) fn apply_gain_bias_with_register(
    window: [u32; 4],
    gain: [u32; 4],
    sign_mask: u8,
    arithmetic: &mut impl super::pass1::VuArithmetic,
) -> io::Result<([u32; 4], [u32; 4])> {
    if sign_mask & 0x0f != 0 {
        return Err(super::invalid(
            "SAC window sign mask contains non-sign bits",
        ));
    }
    let mut output = [0; 4];
    let mut register = [0; 4];
    for lane in 0..4 {
        // vf2.xyz = ADDw vf0,vf0.w; vf2.w is overwritten by MULw.
        let one = if lane == 3 {
            arithmetic.mul(0x3f80_0000, 0x3f80_0000)?
        } else {
            arithmetic.add(0, 0x3f80_0000)?
        };
        let mut bias = arithmetic.mul(one, 0x3f00_0000)?;
        if sign_mask & (0x80 >> lane) != 0 {
            bias = arithmetic.sub(bias, 0x3f80_0000)?;
        }
        let scaled = arithmetic.mul(window[lane], gain[lane])?;
        register[lane] = bias;
        output[lane] = arithmetic.add(scaled, bias)?;
    }
    Ok((output, register))
}

/// Accumulate one output vector from a 256-vector history ring and the
/// 128-vector window table. `position` is the original masked vi4 value;
/// `column` is the 0..7 offset from the original coefficient base vi6=0x100.
/// Caller owns history synthesis, iteration order, gain and rounding bias.
pub fn accumulate(
    history: &[[u32; 4]; 256],
    coefficients: &[[u32; 4]; 128],
    position: usize,
    column: usize,
    arithmetic: &mut impl VuDotAccumulator,
) -> io::Result<[u32; 4]> {
    if position >= 256 || column >= 8 {
        return Err(super::invalid(
            "SAC window position or column outside range",
        ));
    }
    let mut output = [0; 4];
    for (lane, value) in output.iter_mut().enumerate() {
        let mut acc = arithmetic.mula(history[position][lane], coefficients[column][lane])?;
        for tap in 1..15 {
            let offset = 32 * (tap / 2) + 24 * (tap % 2);
            acc = arithmetic.madda(
                acc,
                history[(position + offset) & 255][lane],
                coefficients[column + 8 * tap][lane],
            )?;
        }
        *value = arithmetic.madd(
            acc,
            history[(position + 248) & 255][lane],
            coefficients[column + 120][lane],
        )?;
    }
    Ok(output)
}
