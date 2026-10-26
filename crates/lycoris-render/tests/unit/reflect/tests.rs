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
            &CameraUvBlock::reflect(vec![[0, 1]]),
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

fn refract_uv(eye: [f32; 3], coefficient: f32, pole: bool) -> io::Result<[f32; 2]> {
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let mut uv = [[0.; 2]];
    apply_record(
        &CameraUvBlock {
            kind: CameraUvKind::Refract { coefficient },
            pole,
            pairs: vec![[0, 1]],
        },
        &[[0.; 3]],
        &[[0., 1., 0.]],
        &mut uv,
        &identity,
        eye,
    )?;
    Ok(uv[0])
}

#[test]
fn refract_looks_along_the_view_vector_and_flips_v() -> io::Result<()> {
    // k = 0 leaves R = D: eye +X is the |z| < |x| quadrant with x >= 0, U 3/4
    // (Reflect mirrors the same eye to 1/4).
    assert_eq!(refract_uv([1., 0., 0.], 0.0, false)?, [0.75, 0.5]);
    // Eye +Y: v = 0.5 - (18/49)(1 + 1/6), below Reflect's 0.5 + ...
    let [_, v] = refract_uv([0., 1., 0.], 0.0, false)?;
    assert!(
        (v - (0.5 - 18.0 / 49.0 * (7.0 / 6.0))).abs() <= 1.0 / 4096.0,
        "{v}"
    );
    Ok(())
}

#[test]
fn the_pole_matrix_turns_local_z_onto_negative_y() -> io::Result<()> {
    // m_mPoleMatrix row 1 = (0, 0, -1): eye +Z becomes y = -1, so v rises.
    let [u, v] = refract_uv([0., 0., 1.], 0.0, true)?;
    assert_eq!(u, 0.5);
    assert!(
        (v - (0.5 + 18.0 / 49.0 * (7.0 / 6.0))).abs() <= 1.0 / 4096.0,
        "{v}"
    );
    Ok(())
}
