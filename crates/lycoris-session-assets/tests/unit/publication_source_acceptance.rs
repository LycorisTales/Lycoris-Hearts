//! Original USA dual-MoveBox publication validation.
use crate::SourceAssets;
use lycoris_core::DiskIndex;
use lycoris_engine::{
    animation_driver::{ActorPose, ClipAddress, PoseRequest},
    world::EventAssets,
};
use std::{io, path::PathBuf};

fn source_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))
}

fn request<'a>(
    address: ClipAddress,
    frame: f32,
    entries: Option<&'a [(usize, usize)]>,
) -> PoseRequest<'a> {
    PoseRequest {
        clip: address,
        model_selector: None,
        frame,
        blend: 0.0,
        snapshot: None,
        include_script_only: entries.is_some(),
        second_controller: false,
        root_only_entries: entries,
        link_context: None,
    }
}

#[test]
#[ignore = "requires original USA game source"]
fn original_1384_two_movebox_tracks_sample_full_and_sparse_in_order() -> io::Result<()> {
    let (mut source, _, _) = SourceAssets::open(&source_path()?)?;
    let address = ClipAddress {
        disk: DiskIndex(1384),
        set: (2 << 10) | 1,
        index: 54,
        slot: 0,
    };
    let tracks = source
        .animation_binding_tracks(address)?
        .ok_or_else(|| io::Error::other("1384#2.1/54 binding tracks missing"))?;
    assert!(tracks.len() > 62);
    assert_eq!(&tracks[0].name[..7], b"MoveBox");
    assert_eq!(&tracks[62].name[..7], b"MoveBox");
    assert_eq!(
        tracks[0]
            .channels
            .iter()
            .map(|c| c.type_id)
            .collect::<Vec<_>>(),
        vec![0, 3]
    );
    assert_eq!(
        tracks[62]
            .channels
            .iter()
            .map(|c| c.type_id)
            .collect::<Vec<_>>(),
        vec![0, 3]
    );
    let entries = [(0, 0), (0, 1), (62, 0), (62, 1)];
    for frame in [0.0, 1.0, 10.0] {
        let mut full = ActorPose::default();
        source
            .sample_pose(request(address, frame, None), &mut full)?
            .ok_or_else(|| io::Error::other("full-list source pose absent"))?;
        let mut sparse = ActorPose::default();
        source
            .sample_pose(request(address, frame, Some(&entries)), &mut sparse)?
            .ok_or_else(|| io::Error::other("SetOneValue source pose absent"))?;
        for track in [0, 62] {
            let a = full
                .row(track)
                .ok_or_else(|| io::Error::other("full MoveBox row absent"))?;
            let b = sparse
                .row(track)
                .ok_or_else(|| io::Error::other("sparse MoveBox row absent"))?;
            assert_eq!(
                (a.position, a.rotation),
                (b.position, b.rotation),
                "track {track} at frame {frame}"
            );
        }
        let last = sparse.row(62).unwrap();
        assert!(
            last.position.is_some() && last.rotation.is_some(),
            "last authored MoveBox must reach the differential object"
        );
        let first = sparse.row(0).unwrap();
        println!(
            "1384#2.1/54 frame={frame} first={:?} last={:?}",
            (first.position, first.rotation),
            (last.position, last.rotation)
        );
    }
    let mut gated = ActorPose::default();
    gated.mark_controller_nonnegative_applied();
    source
        .sample_pose(request(address, 2.0, Some(&entries)), &mut gated)?
        .ok_or_else(|| io::Error::other("gated SetOneValue pose absent"))?;
    assert!(gated.row(0).unwrap().position.is_none());
    assert!(gated.row(62).unwrap().position.is_none());
    Ok(())
}
#[test]
#[ignore = "requires original USA game source"]
fn original_1384_full_list_reaches_world_proxy_and_restores() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        actors::CreateOutcome,
        checkpoint::WorldState,
        complement::{AnimationRequest, behaviour},
        placement::character_file,
        world::{PlaybackPolicy, World},
    };
    let (mut source, _, _) = SourceAssets::open(&source_path()?)?;
    let file = character_file(178, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("entity178 character file absent"))?;
    assert_eq!(file.disk, DiskIndex(1384));
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(178, 0, Some(file), 0)? else {
        return Err(io::Error::other("entity178 actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.set_animation_slot(3, (2 << 10) | 1);
    }
    assert!(world.animation.park(
        &mut world.actors,
        id,
        AnimationRequest {
            index: 54,
            slot: 3,
            behaviour: behaviour::REPLACE,
            blend: 0.0,
            ..Default::default()
        }
    ));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut source, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation.pose.clip(),
        Some(ClipAddress {
            disk: DiskIndex(1384),
            set: (2 << 10) | 1,
            index: 54,
            slot: 3,
        })
    );
    let bindings = actor
        .animation
        .colours
        .as_ref()
        .unwrap()
        .main_entries
        .as_ref()
        .unwrap();
    let differential = bindings
        .iter()
        .filter(|entry| {
            entry.target == lycoris_engine::animation_colour::ControllerTarget::Differential
        })
        .map(|entry| (entry.track, entry.channel))
        .collect::<Vec<_>>();
    assert_eq!(differential, vec![(0, 0), (0, 1), (62, 0), (62, 1)]);
    let first = actor.animation.pose.row(0).unwrap();
    let last = actor.animation.pose.row(62).unwrap();
    assert_eq!(
        (first.position, first.rotation),
        (last.position, last.rotation)
    );
    // USA28C7F8 samples the reset root, then28C810 clears +6A. The first
    // full-list sample must apply the one-shot channels too. The old test
    // incorrectly treated the reset-root latch as the switch's final state.
    assert!(first.position.is_some() && first.rotation.is_some());
    assert!(actor.animation.pose.controller_nonnegative_applied());
    assert_eq!(actor.animation.root_delta, [0.0; 3]);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("1384-dual-movebox".into());
    world.run_actors(&mut source, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    let repeated = actor.animation.pose.row(0).unwrap();
    assert_eq!(
        (repeated.position, repeated.rotation),
        (None, None),
        "ordinary later Runs retain the constant values without reapplying them"
    );
    let next = world.seeded_digest("1384-dual-movebox".into());
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("1384-dual-movebox".into()), digest);
    world.run_actors(&mut source, 1.0)?;
    assert_eq!(world.seeded_digest("1384-dual-movebox".into()), next);
    Ok(())
}
