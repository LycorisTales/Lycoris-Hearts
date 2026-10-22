use super::*;
use std::f64::consts::PI;

/// The pseudo-random generator IEEE 1180-1990 specifies.
struct Ieee1180Random(i32);

impl Ieee1180Random {
    fn next(&mut self, low: i64, high: i64) -> i64 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let i = self.0 & 0x7FFF_FFFE;
        let x = f64::from(i) / f64::from(0x7FFF_FFFF) * (low + high + 1) as f64;
        x as i64 - low
    }
}

fn basis() -> [[f64; 8]; 8] {
    std::array::from_fn(|k| {
        let scale = if k == 0 { (0.125_f64).sqrt() } else { 0.5 };
        std::array::from_fn(|n| scale * ((2 * n + 1) as f64 * k as f64 * PI / 16.0).cos())
    })
}

/// Separable double-precision transform; `inverse` picks the direction.
fn reference(input: &[f64; 64], inverse: bool) -> [f64; 64] {
    let c = basis();
    let pass = |data: &[f64; 64], transpose_out: bool| {
        let mut out = [0.0; 64];
        for row in 0..8 {
            #[allow(clippy::needless_range_loop)]
            for i in 0..8 {
                let sum: f64 = (0..8)
                    .map(|j| {
                        let weight = if inverse { c[j][i] } else { c[i][j] };
                        weight * data[row * 8 + j]
                    })
                    .sum();
                let index = if transpose_out {
                    i * 8 + row
                } else {
                    row * 8 + i
                };
                out[index] = sum;
            }
        }
        out
    };
    pass(&pass(input, true), true)
}

#[test]
fn meets_ieee_1180() {
    for (low, high) in [(256, 255), (5, 5), (300, 300)] {
        for sign in [1, -1] {
            let mut random = Ieee1180Random(1);
            let mut error_sum = [0_i64; 64];
            let mut error_squares = [0_i64; 64];
            let mut peak = 0;
            let iterations = 10_000;
            for _ in 0..iterations {
                let pixels: [f64; 64] =
                    std::array::from_fn(|_| (random.next(low, high) * sign) as f64);
                let coefficients =
                    reference(&pixels, false).map(|value| value.round().clamp(-2048.0, 2047.0));
                let expected = reference(&coefficients, true)
                    .map(|value| value.round().clamp(-256.0, 255.0) as i64);
                let mut block = coefficients.map(|value| value as i32);
                idct(&mut block);
                for i in 0..64 {
                    let error = i64::from(block[i].clamp(-256, 255)) - expected[i];
                    peak = peak.max(error.abs());
                    error_sum[i] += error;
                    error_squares[i] += error * error;
                }
            }
            let n = iterations as f64;
            let case = format!("range -{low}..={high}, sign {sign}");
            assert!(peak <= 1, "{case}: peak error {peak}");
            for i in 0..64 {
                let mse = error_squares[i] as f64 / n;
                let mean = error_sum[i] as f64 / n;
                assert!(mse <= 0.06, "{case}: pixel {i} mse {mse}");
                assert!(mean.abs() <= 0.015, "{case}: pixel {i} mean {mean}");
            }
            let overall_mse = error_squares.iter().sum::<i64>() as f64 / (64.0 * n);
            let overall_mean = error_sum.iter().sum::<i64>() as f64 / (64.0 * n);
            assert!(overall_mse <= 0.02, "{case}: overall mse {overall_mse}");
            assert!(
                overall_mean.abs() <= 0.0015,
                "{case}: overall mean {overall_mean}"
            );
        }
    }
}

#[test]
fn zero_in_zero_out_and_extremes_do_not_overflow() {
    let mut block = [0; 64];
    idct(&mut block);
    assert_eq!(block, [0; 64]);

    // A DC-only block is flat: F[0][0] / 8.
    let mut block = [0; 64];
    block[0] = 1024;
    idct(&mut block);
    assert_eq!(block, [128; 64]);

    // Saturated coefficients with signs aligned to one output sample.
    let c = basis();
    let mut block: [i32; 64] = std::array::from_fn(|i| {
        if c[i / 8][0] * c[i % 8][0] >= 0.0 {
            2047
        } else {
            -2048
        }
    });
    idct(&mut block);
    let expected = reference(
        &std::array::from_fn(|i| {
            if c[i / 8][0] * c[i % 8][0] >= 0.0 {
                2047.0
            } else {
                -2048.0
            }
        }),
        true,
    );
    assert!((f64::from(block[0]) - expected[0]).abs() <= 1.0);
}
