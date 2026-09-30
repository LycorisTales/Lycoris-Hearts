use super::*;

fn event_cloud_alpha(type_id: i16) -> Channel<'static> {
    Channel {
        offset: 0,
        raw_out_of_range: [1, 1],
        axis: 0,
        slot: 0,
        type_id,
        key_count: 4,
        size: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: Some(ControllerClass::FloatHermite),
        parameter: (&[][..]).into(),
        keys: Keys::Float(vec![
            FloatKey {
                time: 0.0,
                value: 1.0,
                tangent_in: Some(0.0),
                tangent_out: Some(0.0),
            },
            FloatKey {
                time: 50.0,
                value: 1.0,
                tangent_in: Some(-0.0),
                tangent_out: Some(0.0),
            },
            FloatKey {
                time: 150.0,
                value: 0.5,
                tangent_in: Some(-0.0),
                tangent_out: Some(0.0),
            },
            FloatKey {
                time: 250.0,
                value: 1.0,
                tangent_in: Some(-0.0),
                tangent_out: Some(0.0),
            },
        ]),
        spare: (&[][..]).into(),
        data: (&[][..]).into(),
    }
}

fn scalar_bits(channel: &Channel<'_>, frame: f32) -> io::Result<u32> {
    let mut scratch = Scratch::new();
    match try_sample_channel(channel, frame, &mut scratch).map_err(io::Error::from)? {
        Sample::Scalar(value) => Ok(value.to_bits()),
        _ => Err(io::Error::other(
            "float channel returned a non-scalar sample",
        )),
    }
}

#[test]
fn rgba_hermite_uses_the_ee_mac_profile_between_exact_keys() -> io::Result<()> {
    let channel = event_cloud_alpha(75);

    // Exact control points bypass interpolation, just as the retained GIF
    // run at frame 250 is the sole nearby run with selected alpha 38.
    assert_eq!(scalar_bits(&channel, 150.0)?, 0x3f00_0000);
    assert_eq!(scalar_bits(&channel, 250.0)?, 0x3f80_0000);

    // Modes 1/1 wrap 251 and 252 to the equal-one 0..50 segment. The EE
    // coefficient/MAC sequence does not round that polynomial to 1.0.
    assert_eq!(scalar_bits(&channel, 251.0)?, 0x3f7f_fffe);
    assert_eq!(scalar_bits(&channel, 252.0)?, 0x3f7f_ffff);
    assert_eq!(scalar_bits(&channel, 253.0)?, 0x3f7f_ffff);
    Ok(())
}

#[test]
fn ee_scalar_profile_is_bounded_to_float_hermite_rgba_lanes() -> io::Result<()> {
    for type_id in 71..=75 {
        assert_eq!(
            scalar_bits(&event_cloud_alpha(type_id), 252.0)?,
            0x3f7f_ffff,
            "RGBA type {type_id}"
        );
    }

    // A different float-Hermite destination retains the established host
    // sampler until that handler has its own native arithmetic evidence.
    assert_eq!(scalar_bits(&event_cloud_alpha(76), 252.0)?, 0x3f80_0000);
    Ok(())
}
