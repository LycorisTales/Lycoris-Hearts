use super::*;

const VIEW: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn unpack(address: u16, rows: &[[u32; 4]]) -> Vec<u8> {
    let mut bytes = (0x6c00_0000u32 | ((rows.len() as u32) << 16) | u32::from(address))
        .to_le_bytes()
        .to_vec();
    for word in rows.iter().flatten() {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

#[test]
fn shader_chain_uses_matching_parameter_lane_and_stops_at_zero() -> io::Result<()> {
    let mut header = [[0u32; 4]; 7];
    header[4] = [80, 93, 95, 96];
    header[5] = [4, 48, SELECTOR as u32, 0];
    let mut bytes = unpack(0, &header);
    // Padding and state writes must be walked, not treated as a new record.
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0x0100_0101u32.to_le_bytes());
    bytes.extend(unpack(
        94,
        &[
            [9.0f32.to_bits(), 0, 0, 9.0f32.to_bits()],
            [76.8f32.to_bits(), 0, 0, (-12.8f32).to_bits()],
            [19.2f32.to_bits(), 0, 0, 38.4f32.to_bits()],
        ],
    ));
    assert_eq!(
        record_fresnel(&bytes, 0)?,
        Some(Fresnel {
            bias: 76.8,
            squared_scale: -12.8
        })
    );
    header[5] = [4, 48, 0, SELECTOR as u32];
    let mut terminated = unpack(0, &header);
    terminated.extend_from_slice(&bytes[4 + 7 * 16..]);
    assert_eq!(record_fresnel(&terminated, 0)?, None);
    header[5] = [SELECTOR as u32, SELECTOR as u32, 0, 0];
    header[4] = [95, 96, 0, 0];
    let mut repeated = unpack(0, &header);
    repeated.extend_from_slice(&bytes[4 + 7 * 16..]);
    assert_eq!(
        record_fresnel(&repeated, 0)?,
        Some(Fresnel {
            bias: 19.2,
            squared_scale: 38.4
        })
    );
    Ok(())
}

#[test]
fn native_enemy_coefficients_replace_alpha_after_one_plus_normal_z() -> io::Result<()> {
    // Retail 1602 member1 main body, q5=[4,48,44,0]. Offline native GIF
    // TEX0 0x000788061D30B040 emits alpha64..76; paired additive TEX0
    // 0x00078A061D40B0C0 emits19..57. These are authored coefficients,
    // not fitted opacity constants.
    let body = Fresnel {
        bias: 76.8,
        squared_scale: -12.8,
    };
    let sheen = Fresnel {
        bias: 19.2,
        squared_scale: 38.4,
    };
    for (z, body_alpha, sheen_alpha) in
        [(-1.0, 76, 19), (-0.5, 73, 28), (0.0, 64, 57), (1.0, 64, 57)]
    {
        assert_eq!(body.alpha([0.0, 0.0, z], &VIEW)?, body_alpha);
        assert_eq!(sheen.alpha([0.0, 0.0, z], &VIEW)?, sheen_alpha);
    }
    let mut rotated = VIEW;
    rotated[2] = [1.0, 0.0, 0.0, 1234.0];
    assert_eq!(body.alpha([-1.0, 0.0, 0.0], &rotated)?, 76);
    assert_eq!(body.alpha([-1.0, 0.0, 0.0], &VIEW)?, 64);
    // No invented absolute-value/lower clamp or normal normalisation.
    assert_eq!(body.alpha([0.0, 0.0, -2.0], &VIEW)?, 64);
    let raw = Fresnel {
        bias: -1.9,
        squared_scale: 0.0,
    };
    assert_eq!(raw.alpha([0.0; 3], &VIEW)?, 255);
    assert!(body.alpha([f32::NAN, 0.0, 0.0], &VIEW).is_err());
    Ok(())
}
