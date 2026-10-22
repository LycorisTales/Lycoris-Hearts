use super::*;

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
