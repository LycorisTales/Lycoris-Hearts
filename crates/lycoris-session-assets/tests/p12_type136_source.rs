use lycoris_core::DiskIndex;
use lycoris_engine::{
    animation_driver::{ActorPose, ClipAddress, PoseRequest},
    particles::parameters,
    world::{EventAssets, map_particles::ParticleWrite},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_snowbreak_vector_reaches_acceleration() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("original USA source required"))?,
    );
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                clip: ClipAddress {
                    disk: DiskIndex(2131),
                    set: 5121,
                    index: 1,
                    slot: 0,
                },
                model_selector: Some(1),
                frame: 1.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("snowbreak source pose absent"))?;
    let write = pose
        .particle_writes()
        .iter()
        .find(|w| w.track == 1 && w.channel == 3)
        .ok_or_else(|| io::Error::other("bound snowbreak acceleration absent"))?;
    let ParticleWrite::Vector { id: 136, value } = write.write else {
        panic!("snowbreak channel changed: {:?}", write.write);
    };
    assert!(value.iter().all(|component| component.is_finite()));

    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    let mut emitter = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("particle parameters absent"))?;
    emitter.accel_base = [14.0, 15.0, 16.0, 17.0];
    write.write.apply(&mut emitter);
    assert_eq!(emitter.accel_base[..3], value);
    assert_eq!(emitter.accel_base[3], 17.0);
    Ok(())
}
