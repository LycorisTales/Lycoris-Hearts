//! Engine-formula trigonometry in ordered host f32, not exact VU arithmetic.
use std::io;

fn polynomial(reduced: f32) -> f32 {
    let square = reduced * reduced;
    let mut value = square * f32::from_bits(0x2f2e_c9d3) + f32::from_bits(0xb2d7_2f34);
    for bits in [
        0x3638_ef1b,
        0xb950_0d01,
        0x3c08_8889,
        0xbe2a_aaab,
        0x3f80_0000,
    ] {
        value = value * square + f32::from_bits(bits);
    }
    value
}

pub fn zero_sincos() -> [f32; 2] {
    let reduced = f32::from_bits(0x3fc9_0fdb);
    [polynomial(reduced) * reduced, 0.]
}

/// fast_cosf 0x1FBAE0 uses a degree-nine sine polynomial on pi/2-angle.
/// It shares precious_sincos range reduction, but not its degree-13 accuracy.
pub fn fast_cos(angle: f32) -> io::Result<f32> {
    fast_sine_reduced(f32::from_bits(0x3fc9_0fdb) - angle)
}

/// fast_sincosf 0x1FB8E0..0x1FB9E8, output lanes Z/W: [cosine, sine].
/// Uses the same degree-nine polynomial and parity reduction as fast_cosf.
pub fn fast_sincos(angle: f32) -> io::Result<[f32; 2]> {
    Ok([fast_cos(angle)?, fast_sine_reduced(angle)?])
}

fn fast_sine_reduced(input: f32) -> io::Result<f32> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported fast trigonometry range reduction",
        )
    };
    let quotient = input * f32::from_bits(0x3ea2_f983);
    if !quotient.is_finite() || !(-2147483648.0..2147483648.0).contains(&quotient) {
        return Err(invalid());
    }
    let integer = quotient as i32;
    let reduced = input - (integer as f32) * f32::from_bits(0x4049_0fdb);
    let square = reduced * reduced;
    let mut value = square * f32::from_bits(0x3638_ef1b) + f32::from_bits(0xb950_0d01);
    for bits in [0x3c08_8889, 0xbe2a_aaab, 0x3f80_0000] {
        value = value * square + f32::from_bits(bits);
    }
    let signed = reduced * if integer & 1 == 0 { 1. } else { -1. };
    let result = value * signed;
    if !result.is_finite() {
        return Err(invalid());
    }
    Ok(result)
}

/// precious_sincosf returns [cosine, sine] in result lanes Z/W.
/// Integer reduction follows V FTOI0 truncation and quotient parity. Inputs
/// requiring saturation or nonfinite arithmetic are explicitly unsupported.
pub fn precious_sincos(angle: f32) -> io::Result<[f32; 2]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported precious_sincos range reduction",
        )
    };
    if !angle.is_finite() {
        return Err(invalid());
    }
    let mut result = [0.; 2];
    for (output, input) in result
        .iter_mut()
        .zip([f32::from_bits(0x3fc9_0fdb) - angle, angle])
    {
        let quotient = input * f32::from_bits(0x3ea2_f983);
        if !quotient.is_finite() || !(-2147483648.0..2147483648.0).contains(&quotient) {
            return Err(invalid());
        }
        let integer = quotient as i32;
        let reduced = input - (integer as f32) * f32::from_bits(0x4049_0fdb);
        let signed = reduced * if integer & 1 == 0 { 1. } else { -1. };
        *output = polynomial(reduced) * signed;
        if !output.is_finite() {
            return Err(invalid());
        }
    }
    Ok(result)
}
