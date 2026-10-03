use lycoris_core::DiskIndex;
use lycoris_engine::world::EventAssets;
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn original_ganz_stop_waits_for_the_authored_walk_endpoint() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        actors::{ActorStore, CreateOutcome},
        animation_driver::{
            AnimationDriver, AnimationLimits, EzProcessor, EzResolution, FieldLasting,
        },
        complement::{AnimationRequest, EzRequest, behaviour},
        placement::character_file,
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let file = character_file(2, build).ok_or_else(|| io::Error::other("Ganz file absent"))?;
    assert_eq!(file.disk, DiskIndex(1208));
    // Set3 is the live slot0 set in the marked event route. Set1 independently
    // exercises the same character's other complete field-motion source.
    for entry in [3, 1] {
        let set = (1 << 10) | entry;
        let presence = assets
            .field_motion_presence(file.disk, set, 0)?
            .ok_or_else(|| io::Error::other("Ganz field set absent"))?;
        assert_eq!(
            presence & 0x0c,
            0x0c,
            "both authored stop clips must be present"
        );
        assert_ne!(presence & 0x10, 0, "Ganz owns an authored move-start");
        for (walk, stop) in [(3, 6), (4, 5)] {
            let mut actors = ActorStore::new();
            let CreateOutcome::Created(id) = actors.create(2, 0, Some(file), 0)? else {
                return Err(io::Error::other("Ganz create failed"));
            };
            let actor = actors.get_mut(id).unwrap();
            actor.data_attached = true;
            actor.anim.set_data_attached();
            actor.set_animation_slot(0, set);
            actor.animation.field_lasting = Some(FieldLasting {
                resolution: EzResolution {
                    processor: EzProcessor::Field,
                    motion: 2,
                    group: 0,
                    index: 2,
                    set,
                    slot: 0,
                },
                request: EzRequest {
                    request: 3,
                    flags: 0x66,
                    play_speed: 1.0,
                    pending_blend: None,
                },
                pending_blend: None,
            });
            let mut driver = AnimationDriver::new(AnimationLimits::default());
            assert!(driver.park(
                &mut actors,
                id,
                AnimationRequest {
                    index: 3,
                    slot: 0,
                    // Bound the controller-only fixture to SAF. Event replay separately
                    // checks the original private markers through the real interpreter.
                    behaviour: behaviour::REPLACE | 0x66,
                    ..Default::default()
                }
            ));
            driver.run(&mut actors, &mut assets, 1.0)?;
            // StartingProcess enters walk3 from an absent controller. Reach
            // walk4 by natural succession so this arm owns a live second half.
            let mut startup = 0;
            while actors.get(id).unwrap().anim.running().unwrap().index != walk {
                driver.run(&mut actors, &mut assets, 1.0)?;
                startup += 1;
                assert!(startup < 120, "requested walking half never started");
            }
            driver.run(&mut actors, &mut assets, 1.0)?;
            assert_eq!(actors.get(id).unwrap().anim.running().unwrap().index, walk);
            let before = actors.get(id).unwrap().anim.counter();
            let end = actors.get(id).unwrap().anim.end_frame().unwrap();
            assert!(before < end);
            driver.move_end_differ_bits(&mut actors, id);
            assert!(!driver.field_move_arrival(&mut actors, &mut assets, id)?);
            assert!(actors.get(id).unwrap().anim.next_parked().is_none());
            let mut waited = 0;
            while actors.get(id).unwrap().anim.running().unwrap().index == walk {
                let outgoing = actors.get(id).unwrap().anim.counter();
                driver.run(&mut actors, &mut assets, 1.0)?;
                assert_eq!(actors.get(id).unwrap().animation.root_delta, [0.0; 3]);
                waited += 1;
                if actors.get(id).unwrap().anim.running().unwrap().index != walk {
                    assert!(
                        outgoing + 1.0 >= end,
                        "stop cut the walk before its endpoint"
                    );
                }
                assert!(waited < 120, "authored stop never started");
            }
            let actor = actors.get(id).unwrap();
            assert_eq!(actor.anim.running().unwrap().index, stop);
            assert_eq!(actor.anim.blend(), 0.0);
            assert_eq!(actor.anim.running().unwrap().repeats, 0);
            assert!(waited > 1, "stop must retain the unfinished walking pose");
            eprintln!(
                "GANZ_STOP_SOURCE set={entry} presence={presence:#04x} walk={walk} before={before} end={end} waited={waited} stop={stop} counter={}",
                actor.anim.counter()
            );
        }
    }
    Ok(())
}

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
