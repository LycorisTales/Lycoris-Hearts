//! Original final clamp/FTOI0 stage, VU 0x530..0x559.
use super::pass1::VuArithmetic;
use std::io;

pub fn pack_channel(words: &[[i32; 4]; 256]) -> [u8; 2048] {
    let mut bytes = [0; 2048];
    for (word, destination) in words
        .iter()
        .flatten()
        .zip(bytes.as_chunks_mut::<2>().0.iter_mut())
    {
        destination.copy_from_slice(&(*word as u16).to_le_bytes());
    }
    bytes
}

/// VU min/max selection policy is explicit, including unusual raw operands.
pub trait VuOutputArithmetic: VuArithmetic {
    fn mini(&mut self, a: u32, b: u32) -> io::Result<u32>;
    fn max(&mut self, a: u32, b: u32) -> io::Result<u32>;
}

/// Convert the final 256 vectors to the original signed integer output words.
/// Input must already include original synthesis, gain and rounding bias.
/// This does not implement EE sample packing, stereo interleaving or playback.
/// See sac-pcm-expressions.json for the issue-order stored-expression proof.
pub fn convert(
    input: &[[u32; 4]; 256],
    arithmetic: &mut impl VuOutputArithmetic,
) -> io::Result<[[i32; 4]; 256]> {
    let mut upper = [0; 4];
    for (lane, limit) in upper.iter_mut().enumerate() {
        *limit = arithmetic.add(if lane == 3 { 0x3f80_0000 } else { 0 }, 0x46ff_fe00)?;
    }
    upper[3] = arithmetic.sub(upper[3], 0x3f80_0000)?;
    let mut output = [[0; 4]; 256];
    for (source, destination) in input.iter().zip(output.iter_mut()) {
        for lane in 0..4 {
            let bounded = arithmetic.mini(source[lane], upper[lane])?;
            let bounded = arithmetic.max(bounded, 0xc700_0000)?;
            destination[lane] = arithmetic.ftoi0(bounded)?;
        }
    }
    Ok(output)
}

#[cfg(test)]
#[path = "../../tests/unit/sac/output/tests.rs"]
mod tests;
