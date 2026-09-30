use super::*;
use crate::sac::pass1::VuArithmetic;

// Exact small-integer structural test only; not a hardware float backend.
struct ExactTest;
#[test]
fn window_bias_uses_supplied_pre_gain_signs() -> io::Result<()> {
    let window = [-2.0_f32, 2.0, -2.0, 2.0].map(f32::to_bits);
    let result = crate::sac::window::apply_gain_bias(
        window,
        [(-3.0_f32).to_bits(); 4],
        0xa0,
        &mut ExactTest,
    )?;
    assert_eq!(result, [5.5_f32, -5.5, 5.5, -5.5].map(f32::to_bits));
    assert!(crate::sac::window::apply_gain_bias(window, [0; 4], 1, &mut ExactTest).is_err());
    Ok(())
}
#[test]
fn window_ring_wrap_and_coefficient_columns() -> io::Result<()> {
    let history =
        std::array::from_fn(|q| std::array::from_fn(|lane| ((q + lane) as f32).to_bits()));
    let coefficients = std::array::from_fn(|q| [((q + 1) as f32).to_bits(); 4]);
    let offsets = [
        0, 24, 32, 56, 64, 88, 96, 120, 128, 152, 160, 184, 192, 216, 224, 248,
    ];
    for position in [0, 1, 15, 128, 240, 255] {
        for column in 0..8 {
            let result = crate::sac::window::accumulate(
                &history,
                &coefficients,
                position,
                column,
                &mut ExactTest,
            )?;
            for (lane, value) in result.iter().enumerate() {
                let expected: usize = offsets
                    .iter()
                    .enumerate()
                    .map(|(tap, offset)| {
                        (((position + offset) & 255) + lane) * (column + 8 * tap + 1)
                    })
                    .sum();
                assert_eq!(*value, (expected as f32).to_bits());
            }
        }
    }
    assert!(
        crate::sac::window::accumulate(&history, &coefficients, 256, 0, &mut ExactTest).is_err()
    );
    assert!(crate::sac::window::accumulate(&history, &coefficients, 0, 8, &mut ExactTest).is_err());
    Ok(())
}
impl VuArithmetic for ExactTest {
    fn itof0(&mut self, _: i32) -> io::Result<u32> {
        unreachable!()
    }
    fn ftoi0(&mut self, _: u32) -> io::Result<i32> {
        unreachable!()
    }
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) + f32::from_bits(b)).to_bits())
    }
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) - f32::from_bits(b)).to_bits())
    }
    fn mul(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) * f32::from_bits(b)).to_bits())
    }
    fn div(&mut self, _: u32, _: u32) -> io::Result<u32> {
        unreachable!()
    }
}
impl VuAccumulator for ExactTest {
    type Accumulator = u32;
    fn mula(&mut self, a: u32, b: u32) -> io::Result<u32> {
        self.mul(a, b)
    }
    fn madd(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        let product = self.mul(a, b)?;
        self.add(acc, product)
    }
    fn msub(&mut self, _: u32, _: u32, _: u32) -> io::Result<u32> {
        unreachable!()
    }
}
impl VuDotAccumulator for ExactTest {
    fn madda(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        self.madd(acc, a, b)
    }
}

#[test]
fn full_matrix_layout_matches_exact_integer_dot_products() -> io::Result<()> {
    let scratch =
        std::array::from_fn(|q| std::array::from_fn(|k| ((q % 19) as f32 - k as f32).to_bits()));
    let tables = std::array::from_fn(|q| {
        std::array::from_fn(|k| ((q / 8 + q % 8 + k + 1) as f32).to_bits())
    });
    let result = transform(&scratch, &tables, &mut ExactTest)?;
    for table in 0..32 {
        for block in 0..32 {
            let mut expected = 0_i32;
            for position in 0..32 {
                let input = ((block * 8 + position / 4) % 19) as i32 - (position % 4) as i32;
                let coefficient = (table + position / 4 + position % 4 + 1) as i32;
                expected += input * coefficient;
            }
            assert_eq!(
                result[table * 8 + block / 4][block % 4],
                (expected as f32 * 0.25).to_bits()
            );
        }
    }
    Ok(())
}
