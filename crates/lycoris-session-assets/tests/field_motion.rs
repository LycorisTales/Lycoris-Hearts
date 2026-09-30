use lycoris_core::DiskIndex;
use lycoris_engine::world::EventAssets;
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn original_jack_set43_has_walk_without_start() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let flags = assets
        .field_motion_presence(DiskIndex(1207), (1 << 10) | 43, 0)?
        .ok_or_else(|| io::Error::other("Jack kind1/set43 field motion source absent"))?;
    assert_eq!(flags & 0x10, 0, "init: index2 start absent");
    assert_ne!(flags & 3, 0, "init: walk/run pointer present");
    assert_eq!(
        assets.field_motion_presence(DiskIndex(1207), (1 << 10) | 43, 0)?,
        Some(flags)
    );
    assert_eq!(assets.counts().field_motion_entries, 1);
    eprintln!(
        "M4FIELDMOTION Jack disk1207 kind1 set43 group0={flags:#04x} fixed_bytes={}",
        assets.counts().field_motion_fixed_bytes
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn original_jack_set43_named_proxy_has_forward_velocity() -> io::Result<()> {
    use lycoris_engine::animation_driver::ClipAddress;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    for index in [3, 4] {
        for (frame, z) in [(0.0f32, 2.333_333_5f32), (10.0, 2.333_330_2)] {
            let address = ClipAddress {
                disk: DiskIndex(1207),
                set: (1 << 10) | 43,
                index,
                slot: 0,
            };
            let facts = assets
                .clip_facts_at(address, frame, false)?
                .ok_or_else(|| io::Error::other("Jack43 proxy clip absent"))?;
            assert_eq!(facts.root_track, Some(0));
            assert_eq!(facts.clip.root_position_type, Some(2));
            assert_eq!(facts.clip.root_rotation_type, Some(3));
            assert_eq!(facts.clip.root_velocity[2].to_bits(), z.to_bits());
            eprintln!(
                "M4ROOTPROXY {address} frame={frame} track={:?} velocity={:?}",
                facts.root_track, facts.clip.root_velocity
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn original_adele_event_clip_exposes_both_root_tracks() -> io::Result<()> {
    use lycoris_engine::animation_driver::{ActorPose, ClipAddress, PoseRequest};
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let address = ClipAddress {
        disk: DiskIndex(1486),
        set: (5 << 10) | 5,
        index: 2,
        slot: 3,
    };
    let facts = assets
        .clip_facts_at(address, 33.0, false)?
        .ok_or_else(|| io::Error::other("Adele event clip absent"))?;
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: address,
                frame: 33.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("Adele pose absent"))?;
    eprintln!(
        "ADELE_ROOT position={:?} rotation={:?} posrow={:?} rotrow={:?}",
        facts.root_track,
        facts.root_rotation_track,
        facts.root_track.and_then(|track| pose.row(track)),
        facts.root_rotation_track.and_then(|track| pose.row(track))
    );
    assert!(facts.root_track.is_some());
    assert!(facts.root_rotation_track.is_some());
    Ok(())
}
