use super::*;
#[test]
fn default_sound_listener_tracks_the_camera_without_a_script_command() -> io::Result<()> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world
        .camera_system
        .system
        .set_target_position([0.0, 0.0, 1.0]);
    let mut camera = world
        .camera_system
        .system
        .frame(&crate::camera_runtime::TickInput::default())?;
    camera.world = [
        [1.0, 0.0, 0.0, 100.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    world.camera_system.frame = Some(camera);
    let near = world
        .position_sound_volume([100.0, 0.0, 1500.0], 7)?
        .unwrap();
    assert_eq!((near.left, near.right), (11584, 11584));
    camera.world[2][3] = -9000.0;
    world.camera_system.frame = Some(camera);
    let far = world
        .position_sound_volume([100.0, 0.0, 1500.0], 8)?
        .unwrap();
    assert_eq!((far.left, far.right), (115, 115));
    Ok(())
}

#[test]
fn spatial_inverse_square_and_speaker_sector() -> io::Result<()> {
    let near = stereo_volume(1, [0.0, 0.0, 1500.0], 500.0, 1000.0)?;
    let far = stereo_volume(1, [0.0, 0.0, 10500.0], 500.0, 1000.0)?;
    assert_eq!((near.left, near.right), (11584, 11584));
    assert_eq!((far.left, far.right), (115, 115));
    let left = stereo_volume(2, [-707.1068, 0.0, 1207.1068], 500.0, 1000.0)?;
    assert!(left.right.abs() < 2);
    assert!(left.left.abs() > 16380);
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
    }));
    let snapshot = crate::checkpoint::WorldState::capture(&world);
    let before = world.audio.spatial.clone();
    world.audio.spatial.stop(0x4000_0000, 0x7000_0000, 0, 20);
    assert_ne!(world.audio.spatial, before);
    snapshot.restore(&mut world)?;
    assert_eq!(world.audio.spatial, before);
    Ok(())
}

#[test]
fn automatic_foot_emitters_never_share_script_or_other_actor_tokens() {
    let mut tokens = std::collections::BTreeSet::new();
    for generation in [0, 1, u32::MAX] {
        for index in 0..crate::actors::ACTOR_SLOTS as u16 {
            for lane in 0..4 {
                let token = footstep_token(crate::actors::ActorId { index, generation }, lane);
                assert_ne!(token & (1 << 63), 0);
                assert!(tokens.insert(token));
            }
        }
    }
}
