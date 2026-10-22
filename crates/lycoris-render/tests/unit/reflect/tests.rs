use super::*;

#[test]
fn live_basis_changes_azimuth_and_strips_nonuniform_scale() -> io::Result<()> {
    // Local D points +Z and N points +Y: native reflector yields -Z.
    // Identity therefore emits U=1; rotating local Z onto world X emits
    // U=1/4. These quadrant endpoints come directly from ENG328660/6D0,
    // independently of reflected_uv and its polynomial implementation.
    for (world, expected_u) in [
        (
            [
                [2., 0., 0., 4.],
                [0., 3., 0., 5.],
                [0., 0., 4., 6.],
                [0., 0., 0., 1.],
            ],
            1.0,
        ),
        (
            [
                [0., 0., 4., 4.],
                [0., 3., 0., 5.],
                [-2., 0., 0., 6.],
                [0., 0., 0., 1.],
            ],
            0.25,
        ),
    ] {
        let mut uv = [[0.; 2]];
        apply_record(
            &[[0, 1]],
            &[transform(&world, [0.; 3], true)],
            &[transform(&world, [0., 1., 0.], false)],
            &mut uv,
            &world,
            transform(&world, [0., 0., 10.], true),
        )?;
        assert!((uv[0][0] - expected_u).abs() <= 2.0 / 4096.0, "{uv:?}");
        assert!((uv[0][1] - 0.5).abs() <= 2.0 / 4096.0, "{uv:?}");
    }
    Ok(())
}

#[test]
fn identity_reflector_uses_native_vector_sign_and_quadrants() -> io::Result<()> {
    for (eye, u) in [
        ([1., 0., 0.], 0.25),
        ([-1., 0., 0.], 0.75),
        ([0., 0., 1.], 1.0),
        ([0., 0., -1.], 0.5),
    ] {
        assert_eq!(reflected_uv([0.; 3], [0., 1., 0.], eye)?, [u, 0.5]);
    }
    Ok(())
}

#[test]
fn ee_packed_uv_truncates_then_keeps_the_low_halfword() {
    assert_eq!(packed(1.75 / 4096.0), 1.0 / 4096.0);
    assert_eq!(packed(-1.75 / 4096.0), -1.0 / 4096.0);
    assert_eq!(packed(9.25), -6.75);
}
