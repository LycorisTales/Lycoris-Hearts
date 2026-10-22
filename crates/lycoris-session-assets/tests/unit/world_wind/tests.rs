use super::*;
#[test]
fn world_wind_run_001cbdac_rotates_negative_y_without_translation_or_normalization() {
    let m = [
        [1., 2., 3., 100.],
        [4., 5., 6., 200.],
        [7., 8., 9., 300.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(direction(&m), [-2., -5., -8.]);
    assert_eq!(
        direction(&lycoris_engine::particles::math::IDENTITY).map(f32::to_bits),
        [0.0f32, -1.0, 0.0].map(f32::to_bits),
        "VU multiply/add retains its signed-zero order"
    );
}
