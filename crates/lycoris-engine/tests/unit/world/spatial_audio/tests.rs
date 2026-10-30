use super::*;

#[test]
fn spatial_inverse_square_and_speaker_sector() -> io::Result<()> {
    let speakers = crate::game_state::DEFAULT_SPEAKER_ANGLES;
    let near = stereo_volume(1, [0.0, 0.0, 1500.0], 500.0, 1000.0, speakers)?;
    let far = stereo_volume(1, [0.0, 0.0, 10500.0], 500.0, 1000.0, speakers)?;
    assert_eq!((near.left, near.right), (11584, 11584));
    assert_eq!((far.left, far.right), (115, 115));
    let source = [-707.1068, 0.0, 1207.1068];
    let left = stereo_volume(2, source, 500.0, 1000.0, speakers)?;
    assert!(left.right.abs() < 2);
    assert!(left.left.abs() > 16380);
    // Speaker Settings: a front left speaker moved to 30 degrees from
    // straight ahead puts the same source past it, between it and the rear.
    let mut moved = speakers;
    moved[1] = 120f32.to_radians();
    let moved = stereo_volume(2, source, 500.0, 1000.0, moved)?;
    assert_ne!((moved.left, moved.right), (left.left, left.right));
    Ok(())
}

#[test]
fn positional_foot_source_uses_the_existing_listener_and_survives_checkpoint() -> io::Result<()> {
    use crate::{actors::ActorId, world::PlaybackPolicy};
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.audio.spatial.listener = 5;
    world.audio.spatial.direct = [100f32.to_bits(), 0, 0];
    let volume = world
        .position_sound_volume([100., 0., 10500.], 42)?
        .unwrap();
    assert_eq!((volume.left, volume.right), (115, 115));
    world.audio.spatial.sources.push(Some(Source {
        map: 14,
        actor: Some(ActorId {
            index: 3,
            generation: 7,
        }),
        name: *b"FootBox_L1\0\0\0\0\0\0",
        root: false,
        key: 0x4000_0000,
        volume,
        expires: u64::MAX,
        voice: false,
    }));
    let snapshot = crate::checkpoint::WorldState::capture(&world);
    let before = world.audio.spatial.clone();
    world.audio.spatial.stop(0x4000_0000, 0x7000_0000, 0, 20);
    assert_ne!(world.audio.spatial, before);
    snapshot.restore(&mut world)?;
    assert_eq!(world.audio.spatial, before);
    Ok(())
}

/// USA Command79 2D8A40: modes 6/7 keep the listener but still store the 0x20
/// offset/radius (2D8C28); a 0x40 map-object listener captures for one Run
/// (2DE8DC..2DE918, Capture2919E8) and then holds that pose.
#[test]
fn listener_modes_keep_or_capture_like_command79() -> io::Result<()> {
    use crate::world::PlaybackPolicy;
    struct Assets;
    impl EventAssets for Assets {}
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let command = |argument: u8, operands: Vec<u32>| DecodedCommand {
        offset: 0,
        header: (u32::from(argument) << 16) | 0x79,
        opcode: 0x79,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands,
    };
    let offset = command(0x26, vec![7f32.to_bits(), 9f32.to_bits()]);
    assert!(world.spatial_listener_command(&offset, None)?);
    assert_eq!(world.audio.spatial.listener, 4);
    assert_eq!(world.audio.spatial.capture, None);
    assert_eq!(world.audio.spatial.offset, 7f32.to_bits());
    assert_eq!(world.audio.spatial.radius, 9f32.to_bits());

    let name = u32::from_le_bytes(*b"Obj\0");
    let map_object = command(0x4b, vec![name, 0, 0, 0]);
    assert!(world.spatial_listener_command(&map_object, None)?);
    assert_eq!(world.audio.spatial.listener, 3);
    let capture = world.audio.spatial.capture.unwrap();
    assert_eq!(capture.target, CaptureTarget::Map);
    assert_eq!(&capture.name[..4], b"Obj\0");
    assert!(!capture.indefinite);
    // No displayed map: Capture_sub fails, so the unit pose is captured.
    world.capture_sound_listener(&mut Assets)?;
    assert_eq!(world.audio.spatial.pose, UNIT_POSE);
    assert!(f32::from_bits(world.audio.spatial.capture.unwrap().life) <= 0.0);
    Ok(())
}

#[test]
fn surround_voice_tokens_name_their_speaker_and_no_other_source() {
    use crate::{
        actors::ActorId,
        world::audio::{voice_pan_row, voice_pan_token},
    };
    let token = voice_pan_token(3, 10_101_001);
    assert_eq!(voice_pan_row(token), Some(3));
    assert_eq!(token as u32, 10_101_001, "the alias stays in the low word");
    // Footstep tokens (bit 63) and plain script request serials never read
    // as a page voice, so no other spatial source is ever re-aimed as one.
    assert_eq!(
        voice_pan_row(super::footstep_token(
            ActorId {
                index: 3,
                generation: 7
            },
            1
        )),
        None
    );
    assert_eq!(voice_pan_row(42), None);
}
