use super::*;
#[test]
fn packing_keeps_low_halfwords_without_reordering_or_saturating() {
    let words = std::array::from_fn(|q| {
        std::array::from_fn(|lane| (0x1234_8000_u32 + (q * 4 + lane) as u32) as i32)
    });
    let bytes = pack_channel(&words);
    for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(
            u16::from_le_bytes([pair[0], pair[1]]),
            0x8000 + index as u16
        );
    }
}
// Ordinary finite cases only. This is not a console arithmetic backend.
struct FiniteTest;
impl VuArithmetic for FiniteTest {
    fn itof0(&mut self, _: i32) -> io::Result<u32> {
        unreachable!()
    }
    fn ftoi0(&mut self, a: u32) -> io::Result<i32> {
        Ok(f32::from_bits(a) as i32)
    }
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) + f32::from_bits(b)).to_bits())
    }
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) - f32::from_bits(b)).to_bits())
    }
    fn mul(&mut self, _: u32, _: u32) -> io::Result<u32> {
        unreachable!()
    }
    fn div(&mut self, _: u32, _: u32) -> io::Result<u32> {
        unreachable!()
    }
}
impl VuOutputArithmetic for FiniteTest {
    fn mini(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(f32::from_bits(a).min(f32::from_bits(b)).to_bits())
    }
    fn max(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(f32::from_bits(a).max(f32::from_bits(b)).to_bits())
    }
}
#[test]
fn clipping_and_truncation_preserve_all_output_positions() -> io::Result<()> {
    let cases = [
        (-40000.0_f32, -32768),
        (-32768.0, -32768),
        (-1.75, -1),
        (-0.5, 0),
        (0.5, 0),
        (1.75, 1),
        (32767.0, 32767),
        (40000.0, 32767),
    ];
    let input = std::array::from_fn(|q| {
        std::array::from_fn(|lane| cases[(q + lane) % cases.len()].0.to_bits())
    });
    let output = convert(&input, &mut FiniteTest)?;
    for (q, vector) in output.iter().enumerate() {
        for (lane, value) in vector.iter().enumerate() {
            assert_eq!(*value, cases[(q + lane) % cases.len()].1);
        }
    }
    Ok(())
}
