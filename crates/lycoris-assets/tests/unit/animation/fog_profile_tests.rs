use super::*;
use std::borrow::Cow;

fn channel(
    keys: Vec<VectorKey>,
    class: ControllerClass,
    before: u8,
    after: u8,
) -> Channel<'static> {
    Channel {
        offset: 0,
        raw_out_of_range: [before, after],
        axis: 0,
        slot: 0xe2,
        type_id: if class == ControllerClass::VectorHermite {
            82
        } else {
            1
        },
        key_count: keys.len() as i16,
        size: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: Some(class),
        parameter: Cow::Borrowed(&[]),
        keys: Keys::Vector(keys),
        spare: Cow::Borrowed(&[]),
        data: Cow::Borrowed(&[]),
    }
}

fn linear(before: u8, after: u8) -> Channel<'static> {
    channel(
        vec![
            VectorKey {
                value: [0.5, 1.0, 1.5],
                time: 0.0,
                tangent_in: None,
                tangent_out: None,
            },
            VectorKey {
                value: [1.5, 2.0, 2.5],
                time: 10.0,
                tangent_in: None,
                tangent_out: None,
            },
        ],
        ControllerClass::VectorLinear,
        before,
        after,
    )
}

#[test]
fn state_nine_day_fog_reproduces_the_captured_memory_word() -> io::Result<()> {
    // The implicit animation key stored in state 9 directly measures these
    // byte/255 divisions. They use PCSX2's separate nearest division mode.
    assert_eq!(fog_profile::div(147.0, 255.0).to_bits(), 0x3f13_9394);
    assert_eq!(fog_profile::div(188.0, 255.0).to_bits(), 0x3f3c_bcbd);
    assert_eq!(fog_profile::div(205.0, 255.0).to_bits(), 0x3f4d_cdce);

    let frame = fog_profile_day_frame(8_454_840);
    assert_eq!(frame.to_bits(), 0x4296_2a7d, "profile day div.s");

    // These are modeled per-operation receipts for the captured PCSX2
    // profile, not register values read from the savestate.
    let s = fog_profile::div(fog_profile::sub(frame, 60.0), fog_profile::sub(85.0, 60.0));
    assert_eq!(s.to_bits(), 0x3f1a_7324);
    let two_s = fog_profile::mul(2.0, s);
    let minus_one = fog_profile::sub(s, 1.0);
    let h0 = fog_profile::mul(
        fog_profile::mul(minus_one, minus_one),
        fog_profile::add(1.0, two_s),
    );
    let h1 = fog_profile::mul(fog_profile::mul(s, s), fog_profile::sub(3.0, two_s));
    assert_eq!(h0.to_bits(), 0x3eb1_c7b3);
    assert_eq!(h1.to_bits(), 0x3f27_1c25);
    assert_eq!(fog_profile::add(h0, h1).to_bits(), 0x3f7f_fffe);

    let stored = [
        f32::from_bits(0x3f14_9495),
        f32::from_bits(0x3f3d_bdbe),
        f32::from_bits(0x3f4e_ced0),
    ];
    let zero_tangent = Some([0.0, 0.0, 0.0, 1.0]);
    let channel = channel(
        vec![
            VectorKey {
                value: stored,
                time: 60.0,
                tangent_in: zero_tangent,
                tangent_out: zero_tangent,
            },
            VectorKey {
                value: stored,
                time: 85.0,
                tangent_in: zero_tangent,
                tangent_out: zero_tangent,
            },
        ],
        ControllerClass::VectorHermite,
        2,
        2,
    );
    let sampled = sample_vector_channel_fog_profile(&channel, frame).map_err(io::Error::from)?;
    assert_eq!(
        sampled.map(f32::to_bits),
        [0x3f14_9493, 0x3f3d_bdbc, 0x3f4e_cece]
    );
    assert_eq!(
        sampled.map(|value| (f64::from(value) * 255.0) as u8),
        [147, 188, 205]
    );

    // This cancellation is lost in a plain f64 sum. TwoSum keeps it and
    // produces the captured profile's next float toward zero.
    assert_eq!(
        fog_profile::add(1.0, -f32::from_bits(0x0d80_0000)).to_bits(),
        0x3f7f_ffff
    );
    Ok(())
}

#[test]
fn negative_tangents_and_linear_wraps_keep_profile_sign_and_modes() -> io::Result<()> {
    let hermite = channel(
        vec![
            VectorKey {
                value: [0.25, 0.5, 0.75],
                time: 0.0,
                tangent_in: Some([0.0; 4]),
                tangent_out: Some([-0.5, 0.25, -0.25, 0.0]),
            },
            VectorKey {
                value: [0.75, 0.25, 0.5],
                time: 10.0,
                tangent_in: Some([0.25, -0.5, -0.25, 0.0]),
                tangent_out: Some([0.0; 4]),
            },
        ],
        ControllerClass::VectorHermite,
        0,
        0,
    );
    assert_eq!(
        sample_vector_channel_fog_profile(&hermite, 5.0).map_err(io::Error::from)?,
        [0.40625, 0.46875, 0.625]
    );

    assert_eq!(
        sample_vector_channel_fog_profile(&linear(1, 1), 15.0).map_err(io::Error::from)?,
        [1.0, 1.5, 2.0]
    );
    assert_eq!(
        sample_vector_channel_fog_profile(&linear(5, 5), 15.0).map_err(io::Error::from)?,
        [2.0, 2.5, 3.0]
    );
    assert_eq!(
        sample_vector_channel_fog_profile(&linear(2, 2), 15.0).map_err(io::Error::from)?,
        [0.5, 1.0, 1.5]
    );
    assert_eq!(
        sample_vector_channel_fog_profile(&linear(0, 0), 15.0).map_err(io::Error::from)?,
        [1.5, 2.0, 2.5]
    );
    Ok(())
}

#[test]
fn values_outside_the_shipped_fog_envelope_are_refused() {
    let outside = channel(
        vec![VectorKey {
            value: [5.0, 0.0, 0.0],
            time: 0.0,
            tangent_in: None,
            tangent_out: None,
        }],
        ControllerClass::VectorLinear,
        0,
        0,
    );
    assert_eq!(
        sample_vector_channel_fog_profile(&outside, 0.0),
        Err(SampleError::Refused(Refusal::FogProfileDomain))
    );
}

#[test]
fn ambient_quad_keeps_key_time_and_tangent_w_through_cycle_endpoints() -> io::Result<()> {
    let mut lane = channel(
        vec![
            VectorKey {
                value: [0.25; 3],
                time: 0.0,
                tangent_in: Some([0.0, 0.0, 0.0, 1.0]),
                tangent_out: Some([0.0, 0.0, 0.0, 1.0]),
            },
            VectorKey {
                value: [0.75; 3],
                time: 10.0,
                tangent_in: Some([0.0, 0.0, 0.0, 1.0]),
                tangent_out: Some([0.0, 0.0, 0.0, 1.0]),
            },
            VectorKey {
                value: [3.0; 3],
                time: 20.0,
                tangent_in: Some([0.0, 0.0, 0.0, 3.0]),
                tangent_out: Some([0.0, 0.0, 0.0, 3.0]),
            },
        ],
        ControllerClass::VectorHermite,
        2,
        2,
    );
    lane.slot = 0xe0;
    lane.type_id = 79;
    // USA21E550 coefficients at s=.25: .84375,.15625,.140625,-.046875.
    // W is 1.65625, distinct from time2.5, homogeneous1, and RGB.328125.
    assert_eq!(
        sample_vector_channel_ambient_quad_profile(&lane, 2.5).map_err(io::Error::from)?,
        [0.328125, 0.328125, 0.328125, 1.65625]
    );
    // Native substitutes the first complete key/tangent at a Cycle endpoint.
    assert_eq!(
        sample_vector_channel_ambient_quad_profile(&lane, 15.0).map_err(io::Error::from)?,
        [0.5, 0.5, 0.5, 5.0]
    );
    assert_eq!(
        sample_vector_channel_ambient_quad_profile(&lane, 20.0).map_err(io::Error::from)?,
        [0.25, 0.25, 0.25, 0.0]
    );
    assert!(sample_vector_channel_ambient_quad_profile(&lane, 121.0).is_err());
    lane.raw_out_of_range = [0, 0];
    assert!(sample_vector_channel_ambient_quad_profile(&lane, 2.5).is_err());
    Ok(())
}

#[test]
fn ambient_single_key_returns_its_complete_authored_quad() -> io::Result<()> {
    let lane = channel(
        vec![VectorKey {
            value: [0.25, 0.5, 0.75],
            time: 12.0,
            tangent_in: Some([0.0; 4]),
            tangent_out: Some([0.0; 4]),
        }],
        ControllerClass::VectorHermite,
        2,
        2,
    );
    assert_eq!(
        sample_vector_channel_ambient_quad_profile(&lane, 31.0).map_err(io::Error::from)?,
        [0.25, 0.5, 0.75, 12.0]
    );
    Ok(())
}
