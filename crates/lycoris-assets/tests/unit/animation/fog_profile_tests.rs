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

    // The adder keeps one guard bit: an operand 100 binades below the other
    // (exponent difference >= 25) is aligned away entirely, so 1 - 2^-100
    // stays 1.0 (ee-division-rounding.md "Screen matrix check"); an exact
    // sum would chop to 0x3F7FFFFF.
    assert_eq!(
        fog_profile::add(1.0, -f32::from_bits(0x0d80_0000)).to_bits(),
        0x3f80_0000
    );
    // A difference of 1 binade keeps the whole smaller operand (no bit lost).
    assert_eq!(fog_profile::sub(3.0, 1.5).to_bits(), 1.5f32.to_bits());
    Ok(())
}

#[test]
fn clamped_ambient_quad_holds_its_boundary_keys_and_keeps_the_last_segment() -> io::Result<()> {
    fn quad(channel: &Channel<'_>, frame: f32) -> io::Result<[f32; 4]> {
        sample_vector_channel_ambient_quad_profile(channel, frame).map_err(io::Error::from)
    }
    // Map 754's AmbientColor is a clamp/clamp `V` controller. Zero tangents
    // keep each operation exact: W interpolates the key times.
    let key = |value: f32, time: f32| VectorKey {
        value: [value; 3],
        time,
        tangent_in: Some([0.0; 4]),
        tangent_out: Some([0.0; 4]),
    };
    let keys = vec![key(0.25, 30.0), key(0.5, 35.0), key(0.75, 85.0)];
    let clamp = channel(keys.clone(), ControllerClass::VectorHermite, 0, 0);
    // GetValue 1D2368/1D23B0 return the boundary key's whole quad.
    assert_eq!(quad(&clamp, 10.0)?, [0.25, 0.25, 0.25, 30.0]);
    assert_eq!(quad(&clamp, 100.0)?, [0.75, 0.75, 0.75, 85.0]);
    // Inside the keys the far end is the last key itself; only a cycle side
    // substitutes key 0's quad there (1D24A0).
    assert_eq!(quad(&clamp, 60.0)?, [0.625, 0.625, 0.625, 60.0]);
    let cycle = channel(keys, ControllerClass::VectorHermite, 2, 2);
    assert_eq!(quad(&cycle, 60.0)?, [0.375, 0.375, 0.375, 32.5]);
    // Other out-of-range modes stay unqualified.
    let extend = channel(
        vec![key(0.25, 30.0), key(0.5, 35.0)],
        ControllerClass::VectorHermite,
        4,
        4,
    );
    assert_eq!(
        sample_vector_channel_ambient_quad_profile(&extend, 10.0),
        Err(SampleError::Refused(Refusal::FogProfileDomain))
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
