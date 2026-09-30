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
fn original_1214_healstone_scale_reaches_actor_pose() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    for selector in [Some(1), Some(2)] {
        let mut pose = ActorPose::default();
        assets
            .sample_pose(
                PoseRequest {
                    model_selector: selector,
                    clip: ClipAddress {
                        disk: DiskIndex(1214),
                        set: (3 << 10) | 1,
                        index: 26,
                        slot: 7,
                    },
                    frame: 0.0,
                    blend: 0.0,
                    snapshot: None,
                    include_script_only: false,
                    second_controller: false,
                    root_only_entries: None,
                    link_context: None,
                },
                &mut pose,
            )?
            .ok_or_else(|| io::Error::other("1214 healstone clip absent"))?;
        for (track, name) in [
            (96, b"healstone2".as_slice()),
            (99, b"healstone1".as_slice()),
        ] {
            assert_eq!(pose.name(track), Some(name));
            let lanes = pose.row(track).unwrap().scale_axis;
            assert!(
                lanes.iter().all(Option::is_some),
                "original scale track {track} not published"
            );
            assert!(lanes.iter().flatten().all(|value| value.is_finite()));
        }
    }
    Ok(())
}
#[test]
fn original_1207_weapon30_link_survives_actor_pose_and_overlay() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut pose = ActorPose::default();
    let clip = ClipAddress {
        disk: DiskIndex(1207),
        set: (4 << 10) | 3,
        index: 1,
        slot: 7,
    };
    for (frame, expected) in [
        (285.0, b"Bip01 R Hand".as_slice()),
        (286.0, b"MoveBox".as_slice()),
        (470.0, b"Bip01 R Hand".as_slice()),
    ] {
        assets
            .sample_pose(
                PoseRequest {
                    model_selector: None,
                    clip,
                    frame,
                    blend: 0.0,
                    snapshot: None,
                    include_script_only: false,
                    second_controller: false,
                    root_only_entries: None,
                    link_context: None,
                },
                &mut pose,
            )?
            .ok_or_else(|| io::Error::other("1207 link clip absent"))?;
        assert_eq!(pose.name(54), Some(b"Weapon30".as_slice()));
        let name = pose
            .row(54)
            .unwrap()
            .link_parent_name
            .ok_or_else(|| io::Error::other("id26 link not published"))?;
        assert_eq!(&name[..expected.len()], expected, "frame {frame}");
        let restored = pose.clone();
        assert_eq!(restored.row(54).unwrap().link_parent_name, Some(name));
    }
    let mut main = ActorPose::default();
    main.prepare(1)?;
    main.set_name(0, b"Weapon30");
    let mut sub = ActorPose::default();
    sub.prepare(1)?;
    sub.set_name(0, b"Weapon30");
    sub.row_mut(0).unwrap().link_parent_name = Some({
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        name
    });
    main.overlay(&sub, (None, None))?;
    assert_eq!(
        main.row(0).unwrap().link_parent_name,
        sub.row(0).unwrap().link_parent_name
    );
    Ok(())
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

/// Retail 1210's limited-plane controller writes zero friction by name;
/// the written lane must survive source sampling even though its value is zero.
#[test]
fn original_1210_limited_plane_friction_reaches_actor_pose() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: ClipAddress {
                    disk: DiskIndex(1210),
                    set: (5 << 10) | 2,
                    index: 3,
                    slot: 0,
                },
                frame: 0.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("1210 limited-plane clip absent"))?;
    let node = (0..pose.len())
        .find(|&index| pose.name(index) == Some(b"SpCdcLimPln01".as_slice()))
        .ok_or_else(|| io::Error::other("1210 limited-plane track absent"))?;
    assert_eq!(pose.row(node).unwrap().collision_friction, Some(0.0));
    Ok(())
}

#[test]
fn saf323_scalar_reaches_the_actor_collision_friction_lane() -> io::Result<()> {
    let channel = float_channel(323);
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
            name: Cow::Borrowed(b"SpCdcLimPln01"),
            flags: 0,
            channel_count: 1,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![channel],
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    assert!(sampled.write_sample(0, 0, &animation.tracks[0].channels[0], Sample::Scalar(0.0)));
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    assert_eq!(out.row(0).and_then(|row| row.collision_friction), Some(0.0));
    assert!(out.row(0).unwrap().is_driven());
    Ok(())
}

#[test]
fn only_0x117_and_0x118_publish_the_dynamics_manager_blend() -> io::Result<()> {
    let channels = vec![
        float_channel(0x117),
        float_channel(0x118),
        float_channel(0x119),
    ];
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
            name: Cow::Borrowed(b"SpConDyn01"),
            flags: 0,
            channel_count: 3,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels,
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    for (channel, value) in animation.tracks[0]
        .channels
        .iter()
        .zip([0.25_f32, 0.75, 0.99])
    {
        assert!(sampled.write_sample(0, 0, channel, Sample::Scalar(value)));
    }
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    assert_eq!(
        out.row(0).and_then(|row| row.dynamics_blend),
        Some(0.75),
        "the later manager+0x20 writer wins; 0x119 has another destination"
    );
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

/// Source-qualified version of the apply-once test. The supplied DEBUG
/// state has `2410#5.1/4` at frame 126 and the always-running attach clip
/// `2410#6.1/2` at frame 1. Its controller `+0x6A` is already one and every
/// Wave channel carries flag `0x20`, so the main clip's alpha and UV must
/// survive the second-controller pass.
#[test]
fn source_particle_residual_writes_reach_actor_pose_sidecar() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    for (disk, set, index, expected) in [
        (2347, 5121, 1, &[90][..]),
        (1450, 3073, 29, &[98][..]),
        (2332, 5121, 1, &[115][..]),
        (2127, 5121, 1, &[116, 118, 265, 267][..]),
        (2348, 5121, 1, &[117][..]),
        (1807, 5121, 3, &[182, 186][..]),
    ] {
        let mut pose = ActorPose::default();
        let found = assets.sample_pose(
            PoseRequest {
                model_selector: None,
                clip: ClipAddress {
                    disk: DiskIndex(disk),
                    set,
                    index,
                    slot: 0,
                },
                frame: 0.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?;
        assert!(found.is_some(), "disk {disk} missing authored clip");
        let ids = pose
            .particle_writes()
            .iter()
            .map(|entry| match entry.write {
                lycoris_engine::world::map_particles::ParticleWrite::Scalar { id, .. }
                | lycoris_engine::world::map_particles::ParticleWrite::Vector { id, .. } => id,
            })
            .collect::<Vec<_>>();
        for id in expected {
            assert!(ids.contains(id), "disk {disk} missing SetValue{id} sidecar");
        }
    }
    Ok(())
}

#[test]
fn source_2410_high_speed_attach_keeps_the_native_wave_alpha() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut main = ActorPose::default();
    let main_address = ClipAddress {
        disk: DiskIndex(2410),
        set: 5121,
        index: 2,
        slot: 3,
    };
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: main_address,
                frame: 126.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut main,
        )?
        .ok_or_else(|| io::Error::other("2410 main attack pose absent"))?;

    let sub_address = ClipAddress {
        disk: DiskIndex(2410),
        set: 6145,
        index: 1,
        slot: 7,
    };
    let mut sub = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: sub_address,
                frame: 0.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: true,
                root_only_entries: None,
                link_context: None,
            },
            &mut sub,
        )?
        .ok_or_else(|| io::Error::other("2410 attach pose absent"))?;
    let sub_wave = (0..sub.len())
        .find(|index| sub.name(*index) == Some(b"Wave01"))
        .ok_or_else(|| io::Error::other("2410 sub Wave01 track absent"))?;
    let first = sub
        .row(sub_wave)
        .ok_or_else(|| io::Error::other("2410 first Wave01 sub row absent"))?;
    assert_eq!(first.colour_rate, [0.1, 0.1, 0.7, 0.0]);
    assert!(first.colour_rate_written);
    assert_eq!(first.uv_modifier, [Some(0.857_142_8), Some(0.0)]);

    sub.mark_controller_nonnegative_applied();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: sub_address,
                frame: 1.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: true,
                root_only_entries: None,
                link_context: None,
            },
            &mut sub,
        )?
        .ok_or_else(|| io::Error::other("2410 later attach pose absent"))?;
    let later = sub
        .row(sub_wave)
        .ok_or_else(|| io::Error::other("2410 later Wave01 sub row absent"))?;
    assert_eq!(later.colour_rate, [1.0; 4]);
    assert!(!later.colour_rate_written);
    assert_eq!(later.uv_modifier, [None; 2]);
    let wave = (0..main.len())
        .find(|index| &main.raw_name(*index)[..6] == b"Wave01")
        .ok_or_else(|| io::Error::other("2410 Wave01 track absent"))?;
    let before = main
        .row(wave)
        .ok_or_else(|| io::Error::other("2410 Wave01 main row absent"))?;
    assert!((before.colour_rate[3] - 0.895_488).abs() < 1.0e-6);
    assert_eq!(before.uv_modifier, [Some(0.857_142_8), Some(0.0)]);

    main.overlay(&sub, (None, None))?;
    let after = main
        .row(wave)
        .ok_or_else(|| io::Error::other("2410 Wave01 final row absent"))?;
    assert!((after.colour_rate[3] - 0.895_488).abs() < 1.0e-6);
    assert_eq!(after.uv_modifier, [Some(0.857_142_8), Some(0.0)]);
    Ok(())
}

/// Gabriel's running kind-6 controller is already past its first
/// non-negative apply in the supplied state, but none of its halo entries
/// carries flag `0x20`. High-speed default dispatch must therefore retain
/// the exact type-39/44 colours and type-13 ring rotations at frame 202.
#[test]
fn source_1450_high_speed_sub_pose_matches_the_native_halo() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut sub = ActorPose::default();
    sub.mark_controller_nonnegative_applied();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: ClipAddress {
                    disk: DiskIndex(1450),
                    set: 6145,
                    index: 1,
                    slot: 7,
                },
                frame: 202.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: true,
                root_only_entries: None,
                link_context: None,
            },
            &mut sub,
        )?
        .ok_or_else(|| io::Error::other("1450 halo sub pose absent"))?;

    let row = |name: &[u8]| {
        (0..sub.len())
            .find(|index| sub.name(*index) == Some(name))
            .and_then(|index| sub.row(index))
            .ok_or_else(|| {
                io::Error::other(format!(
                    "1450 halo row {} absent",
                    String::from_utf8_lossy(name)
                ))
            })
    };
    let ring = row(b"gub_ring")?;
    assert_eq!(
        ring.colour_rate,
        [1.0, 0.953_305_54, 0.513_222_2, 0.256_795_85]
    );
    assert!(ring.colour_rate_written);

    let ring03 = row(b"gub_ring03")?;
    assert_eq!(ring03.scale, Some([0.883_063_44; 3]));
    assert_eq!(
        ring03.colour_rate,
        [0.330_434_77, 0.933_913_05, 0.0, 0.771_197_2]
    );
    assert!(ring03.colour_rate_written);
    assert_eq!(
        row(b"gub_ring02")?.rotation_axis,
        [Some(5.117_078e-8), Some(-8.150_954e-9), Some(5.288_347_7),]
    );
    assert_eq!(
        row(b"gub_ring01")?.rotation_axis,
        [
            Some(1.889_948_2e-7),
            Some(9.099_727_5e-8),
            Some(4.276_790_6),
        ]
    );
    Ok(())
}

#[test]
fn uv_modifier_channels_keep_axis_and_written_zero_across_copy_pose() -> io::Result<()> {
    let mut u = float_channel(65);
    u.axis = 0;
    let mut v = float_channel(65);
    v.axis = 1;
    let animation = Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: 2,
        version: 9,
        duration: 1.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![Track {
            offset: 0,
            name: Cow::Borrowed(b"Wave01"),
            flags: 0,
            channel_count: 2,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![u, v],
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    assert!(sampled.write_sample(
        0,
        0,
        &animation.tracks[0].channels[0],
        Sample::Scalar(0.857_142_8),
    ));
    assert!(sampled.write_sample(0, 1, &animation.tracks[0].channels[1], Sample::Scalar(0.0),));
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    assert_eq!(
        out.row(0).map(|row| row.uv_modifier),
        Some([Some(0.857_142_8), Some(0.0)])
    );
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

#[test]
fn active_actor_colour_component_preserves_its_axis_and_invalid_axis_is_guarded() -> io::Result<()>
{
    let mut component = float_channel(40);
    component.axis = 1;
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
            name: Cow::Borrowed(b"NODE"),
            flags: 0,
            channel_count: 1,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![component],
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    assert!(sampled.write_sample(0, 0, &animation.tracks[0].channels[0], Sample::Scalar(0.4)));
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    assert!(unsupported_actor_pose_channel(&animation, &sampled, &out).is_none());
    assert_eq!(out.colour_writes().len(), 1);
    assert_eq!(out.colour_writes()[0].lanes, 0b0010);
    assert_eq!(out.colour_writes()[0].value[1], 0.4);
    assert_eq!(
        out.row(0).map(|row| row.colour_rate),
        Some([1.0, 0.4, 1.0, 1.0])
    );
    let mut invalid = animation.clone();
    invalid.tracks[0].channels[0].axis = 4;
    assert_eq!(
        unsupported_actor_pose_channel(&invalid, &sampled, &out).map(|gap| gap.finding),
        Some("AC02")
    );
    Ok(())
}

#[test]
fn light_vector_and_component_follow_control_order() -> io::Result<()> {
    for vector_id in 51..=53 {
        for scalar_id in [54, 55] {
            for lane in 0..3 {
                for vector_first in [true, false] {
                    let mut component = float_channel(scalar_id);
                    component.axis = lane;
                    let vector = vector_channel(vector_id);
                    let channels = if vector_first {
                        vec![vector, component]
                    } else {
                        vec![component, vector]
                    };
                    let animation = Animation {
                        header_offset: 0,
                        track_count: 1,
                        controller_count: 2,
                        version: 9,
                        duration: 1.0,
                        flags: [0; 2],
                        header_unknown: [0; 14],
                        track_offsets: vec![0],
                        tracks: vec![Track {
                            offset: 0,
                            name: Cow::Borrowed(b"LIGHT"),
                            flags: 0,
                            channel_count: 2,
                            unknown_16: 0,
                            name_hash: 0,
                            unknown_1c: 0,
                            channels,
                        }],
                    };
                    let mut sampled = Pose::prepare(&animation)?;
                    for (index, channel) in animation.tracks[0].channels.iter().enumerate() {
                        let sample = if (51..=53).contains(&channel.type_id) {
                            Sample::Vector([0.1, 0.2, 0.3])
                        } else {
                            Sample::Scalar(0.0)
                        };
                        assert!(sampled.write_sample(0, index, channel, sample));
                    }
                    let mut out = ActorPose::default();
                    out.prepare(1)?;
                    copy_pose(&animation, &sampled, &mut out)?;
                    assert!(unsupported_actor_pose_channel(&animation, &sampled, &out).is_none());
                    let mut expected = [Some(0.1), Some(0.2), Some(0.3)];
                    if vector_first {
                        expected[usize::from(lane)] = Some(0.0);
                    }
                    assert_eq!(
                        out.row(0).map(|row| row.light_colour),
                        Some(expected),
                        "vector {vector_id}, component {scalar_id}, lane {lane}, vector_first {vector_first}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn source_1207_light_roll_and_colour_share_published_track() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: ClipAddress {
                    disk: DiskIndex(1207),
                    set: 5148,
                    index: 1,
                    slot: 7,
                },
                frame: 0.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("1207 light clip absent"))?;
    let row = (0..pose.len())
        .find(|index| pose.name(*index) == Some(b"WLD_TL01"))
        .and_then(|index| pose.row(index))
        .ok_or_else(|| io::Error::other("WLD_TL01 published track absent"))?;
    assert!(
        row.target_roll.is_some(),
        "SAF16 target roll was not published"
    );
    assert!(
        row.light_colour.iter().all(Option::is_some),
        "SAF51 colour was not published"
    );
    Ok(())
}
#[test]
fn source_2354_light_vectors_reach_published_actor_rows() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: ClipAddress {
                    disk: DiskIndex(2354),
                    set: 6145,
                    index: 1,
                    slot: 7,
                },
                frame: 0.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("2354 light clip absent"))?;
    for name in [b"Light_Map".as_slice(), b"Light_chr".as_slice()] {
        let row = (0..pose.len())
            .find(|index| pose.name(*index) == Some(name))
            .and_then(|index| pose.row(index))
            .ok_or_else(|| io::Error::other("2354 light track absent"))?;
        assert!(row.light_colour.iter().all(Option::is_some));
    }
    Ok(())
}
#[test]
fn light_component_only_leaves_untouched_lanes_unwritten() -> io::Result<()> {
    let mut component = float_channel(55);
    component.axis = 2;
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
            name: Cow::Borrowed(b"LIGHT"),
            flags: 0,
            channel_count: 1,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![component],
        }],
    };
    let mut sampled = Pose::prepare(&animation)?;
    assert!(sampled.write_sample(0, 0, &animation.tracks[0].channels[0], Sample::Scalar(0.0)));
    let mut out = ActorPose::default();
    out.prepare(1)?;
    copy_pose(&animation, &sampled, &mut out)?;
    assert_eq!(
        out.row(0).map(|row| row.light_colour),
        Some([None, None, Some(0.0)])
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
