use super::*;
use lycoris_assets::animation::{Sample, max_euler_quaternion};
use lycoris_formats::fas::{Animation, Channel, ControllerClass, FloatKey, Keys, Track, VectorKey};
use std::borrow::Cow;

fn rotation_axis(axis: u8) -> Channel<'static> {
    Channel {
        offset: 0,
        raw_out_of_range: [0; 2],
        axis,
        slot: 0,
        type_id: 12,
        key_count: 1,
        size: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: Some(ControllerClass::FloatLinear),
        parameter: Cow::Borrowed(&[]),
        keys: Keys::Float(vec![FloatKey {
            time: 0.0,
            value: 0.0,
            tangent_in: None,
            tangent_out: None,
        }]),
        spare: Cow::Borrowed(&[]),
        data: Cow::Borrowed(&[]),
    }
}

fn float_channel(type_id: i16) -> Channel<'static> {
    Channel {
        offset: 0,
        raw_out_of_range: [0; 2],
        axis: 0,
        slot: 0,
        type_id,
        key_count: 1,
        size: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: Some(ControllerClass::FloatLinear),
        parameter: Cow::Borrowed(&[]),
        keys: Keys::Float(vec![FloatKey {
            time: 0.0,
            value: 0.0,
            tangent_in: None,
            tangent_out: None,
        }]),
        spare: Cow::Borrowed(&[]),
        data: Cow::Borrowed(&[]),
    }
}

fn vector_channel(type_id: i16) -> Channel<'static> {
    Channel {
        offset: 0,
        raw_out_of_range: [0; 2],
        axis: 0,
        slot: 0,
        type_id,
        key_count: 1,
        size: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: Some(ControllerClass::VectorLinear),
        parameter: Cow::Borrowed(&[]),
        keys: Keys::Vector(vec![VectorKey {
            value: [0.0; 3],
            time: 0.0,
            tangent_in: None,
            tangent_out: None,
        }]),
        spare: Cow::Borrowed(&[]),
        data: Cow::Borrowed(&[]),
    }
}

#[test]
fn source_scale_channels_keep_control_order_and_partial_lanes() -> io::Result<()> {
    let mut first = float_channel(15);
    first.axis = 1;
    let whole = vector_channel(7);
    let mut last = float_channel(14);
    last.axis = 2;
    let animation = Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: 3,
        version: 9,
        duration: 1.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![Track {
            offset: 0,
            name: Cow::Borrowed(b"healstone2"),
            flags: 0,
            channel_count: 3,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![first, whole, last],
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    assert!(sampled.write_sample(0, 0, &animation.tracks[0].channels[0], Sample::Scalar(9.0)));
    assert!(sampled.write_sample(
        0,
        1,
        &animation.tracks[0].channels[1],
        Sample::Vector([2.0, 3.0, 4.0])
    ));
    assert!(sampled.write_sample(0, 2, &animation.tracks[0].channels[2], Sample::Scalar(8.0)));
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    let row = out.row(0).unwrap();
    assert_eq!(row.scale, Some([2.0, 3.0, 4.0]));
    assert_eq!(row.scale_axis, [None, None, Some(8.0)]);
    assert_eq!(sampled.raw_values().len(), 1);
    Ok(())
}

#[test]
fn character_euler_channels_materialize_before_dynamics_reads_the_pose() -> io::Result<()> {
    let channels = vec![rotation_axis(0), rotation_axis(1), rotation_axis(2)];
    let animation = Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: 3,
        version: 9,
        duration: 1.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![Track {
            offset: 0,
            name: Cow::Borrowed(b"fixed-anchor"),
            flags: 0,
            channel_count: 3,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels,
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    for (channel, value) in animation.tracks[0].channels.iter().zip([0.3_f32, 0.7, 1.1]) {
        assert!(sampled.write_sample(0, 0, channel, Sample::Scalar(value)));
    }
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    let row = out
        .row(0)
        .ok_or_else(|| io::Error::other("missing copied pose row"))?;
    assert_eq!(row.rotation_axis, [Some(0.3), Some(0.7), Some(1.1)]);
    assert_eq!(row.rotation, Some(max_euler_quaternion([0.3, 0.7, 1.1])?));
    Ok(())
}

#[test]
fn second_controller_uses_default_dispatch_and_the_native_apply_once_gate() -> io::Result<()> {
    let mut scale = vector_channel(9);
    scale.per_object_flag = 1;
    scale.keys = Keys::Vector(vec![VectorKey {
        value: [0.8, 0.8, 0.8],
        time: 0.0,
        tangent_in: None,
        tangent_out: None,
    }]);
    let mut rgb = vector_channel(39);
    rgb.keys = Keys::Vector(vec![VectorKey {
        value: [0.3, 0.9, 0.0],
        time: 0.0,
        tangent_in: None,
        tangent_out: None,
    }]);
    let mut alpha = float_channel(44);
    alpha.keys = Keys::Float(vec![FloatKey {
        time: 0.0,
        value: 0.0,
        tangent_in: None,
        tangent_out: None,
    }]);
    let mut uv = float_channel(65);
    uv.per_object_flag = 1;
    uv.keys = Keys::Float(vec![FloatKey {
        time: 0.0,
        value: 0.857_142_8,
        tangent_in: None,
        tangent_out: None,
    }]);
    let channels = vec![scale, rgb, alpha, uv];
    let animation = Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: 4,
        version: 9,
        duration: 0.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![Track {
            offset: 0,
            name: Cow::Borrowed(b"gub_ring03"),
            flags: 0,
            channel_count: 4,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels,
        }],
    };
    let sample = |frame, already_applied, sampled: &mut Pose, scratch: &mut Scratch| {
        sample_second_controller_into(
            &animation,
            frame,
            false,
            already_applied,
            sampled,
            scratch,
            None,
        )
    };
    let mut scratch = Scratch::new();
    for frame in [-1.0, 0.0] {
        let mut sampled = Pose::prepare(&animation)?;
        sample(frame, false, &mut sampled, &mut scratch)?;
        let mut sub = ActorPose::default();
        sub.prepare(1)?;
        copy_pose(&animation, &sampled, &mut sub)?;
        let row = sub
            .row(0)
            .ok_or_else(|| io::Error::other("missing initial second-controller row"))?;
        assert_eq!(row.scale, Some([0.8; 3]));
        assert_eq!(row.colour_rate, [0.3, 0.9, 0.0, 0.0]);
        assert!(row.colour_rate_written);
        assert_eq!(sub.colour_writes().len(), 2);
        assert_eq!(
            (
                sub.colour_writes()[0].track,
                sub.colour_writes()[0].channel,
                sub.colour_writes()[0].lanes
            ),
            (0, 1, 7)
        );
        assert_eq!(
            (
                sub.colour_writes()[1].track,
                sub.colour_writes()[1].channel,
                sub.colour_writes()[1].lanes
            ),
            (0, 2, 8)
        );
        assert_eq!(sub.colour_writes()[0].value[..3], [0.3, 0.9, 0.0]);
        assert_eq!(sub.colour_writes()[1].value[3], 0.0);
        assert_eq!(row.uv_modifier, [Some(0.857_142_8), None]);
    }

    let mut sampled = Pose::prepare(&animation)?;
    sample(1.0, true, &mut sampled, &mut scratch)?;
    let mut later = ActorPose::default();
    later.prepare(1)?;
    copy_pose(&animation, &sampled, &mut later)?;
    let row = later
        .row(0)
        .ok_or_else(|| io::Error::other("missing later second-controller row"))?;
    assert_eq!(row.scale, None, "flag 0x20 skips specialized type 9");
    assert_eq!(
        row.colour_rate,
        [0.3, 0.9, 0.0, 0.0],
        "unflagged type 39/44 still use the default dispatch"
    );
    assert!(row.colour_rate_written);
    assert_eq!(
        later
            .colour_writes()
            .iter()
            .map(|write| write.channel)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        row.uv_modifier, [None; 2],
        "flag 0x20 also skips a default-dispatch controller"
    );

    sample_root_only_into(
        &animation,
        0.0,
        &[(0, 0)],
        false,
        &mut sampled,
        &mut scratch,
        None,
    )?;
    let mut selected = ActorPose::default();
    selected.prepare(1)?;
    copy_pose(&animation, &sampled, &mut selected)?;
    let row = selected.row(0).unwrap();
    assert_eq!(row.scale, Some([0.8; 3]));
    assert!(!row.colour_rate_written);
    assert_eq!(row.uv_modifier, [None; 2]);
    assert!(selected.colour_writes().is_empty());
    sample_root_only_into(
        &animation,
        1.0,
        &[(0, 0)],
        true,
        &mut sampled,
        &mut scratch,
        None,
    )?;
    assert!(sampled.scalars().is_empty() && sampled.raw_values().is_empty());
    Ok(())
}

#[test]
fn modifier_sidecar_keeps_ordered_per_channel_rgba_values() -> io::Result<()> {
    use lycoris_engine::animation_driver::{ModifierWrite, ModifierWriteValue};
    let mut axis = float_channel(71);
    axis.axis = 2;
    let channels = vec![
        vector_channel(68),
        axis,
        float_channel(73),
        vector_channel(70),
    ];
    let animation = Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: channels.len() as u32,
        version: 9,
        duration: 1.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![Track {
            offset: 0,
            name: Cow::Borrowed(b"RGBA"),
            flags: 0,
            channel_count: channels.len() as i16,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels,
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    for (channel, sample) in [
        Sample::Vector([0.1, 0.2, 0.3]),
        Sample::Scalar(0.4),
        Sample::Scalar(0.5),
        Sample::Vector([0.6, 0.7, 0.8]),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(sampled.write_sample(0, channel, &animation.tracks[0].channels[channel], sample));
    }
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    assert_eq!(
        out.modifier_writes(),
        &[
            ModifierWrite {
                track: 0,
                channel: 0,
                type_id: 68,
                value: ModifierWriteValue::Vector([0.1, 0.2, 0.3])
            },
            ModifierWrite {
                track: 0,
                channel: 1,
                type_id: 71,
                value: ModifierWriteValue::Scalar(0.4)
            },
            ModifierWrite {
                track: 0,
                channel: 2,
                type_id: 73,
                value: ModifierWriteValue::Scalar(0.5)
            },
            ModifierWrite {
                track: 0,
                channel: 3,
                type_id: 70,
                value: ModifierWriteValue::Vector([0.6, 0.7, 0.8])
            },
        ]
    );
    assert_eq!(
        out.row(0).map(|row| row.rgba),
        Some([Some(0.6), Some(0.7), Some(0.8), Some(0.5)])
    );
    Ok(())
}

/// IDs 37/38/39 are three controller-class variants of one whole RGB
/// destination. Disk 2246's native effect proves id39 writes all three
/// lanes; treating `id - 37` as a lane left every attack sphere at white.
#[test]
fn renderer_colour_rate_vector_copies_all_three_lanes() -> io::Result<()> {
    let channel = vector_channel(39);
    let animation = Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: 1,
        version: 9,
        duration: 1.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![Track {
            offset: 0,
            name: Cow::Borrowed(b"D-Catastrophe3"),
            flags: 0,
            channel_count: 1,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![channel],
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    assert!(sampled.write_sample(
        0,
        0,
        &animation.tracks[0].channels[0],
        Sample::Vector([0.098_350_98, 0.045_312_4, 0.136_005_3]),
    ));
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    let row = out
        .row(0)
        .ok_or_else(|| io::Error::other("missing copied pose row"))?;
    assert_eq!(
        row.colour_rate,
        [0.098_350_98, 0.045_312_4, 0.136_005_3, 1.0]
    );
    assert!(row.colour_rate_written);
    Ok(())
}
