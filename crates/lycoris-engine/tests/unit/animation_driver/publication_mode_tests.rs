use super::*;
use crate::actors::CreateOutcome;
use crate::animation_colour::{
    ColourControllerTrack, ColourModelLayout, ControllerChannel, ControllerEntry,
    ControllerInterface, ControllerTarget, ModelColourState,
};
use crate::animation_publication::{PublicationAction, PublicationFlags91};
use crate::checkpoint::WorldState;
use crate::world::{EventAssets, PlaybackPolicy, World};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[derive(Default)]
struct SparseRoot {
    requests: Vec<(f32, Vec<(usize, usize)>)>,
}
impl EventAssets for SparseRoot {
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        let entries = request
            .root_only_entries
            .expect("seeded bit2 calls SetOneValue");
        self.requests.push((request.frame, entries.to_vec()));
        assert!(request.include_script_only);
        assert!(!request.second_controller);
        pose.prepare(2)?;
        if entries.contains(&(0, 0)) {
            pose.row_mut(0).unwrap().position = Some([request.frame, 0.0, 0.0]);
        }
        // An adversarial provider row proves the driver copies only the
        // selected private proxy, never a full non-root result.
        pose.row_mut(1).unwrap().position = Some([999.0, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 2,
            ..Default::default()
        }))
    }
}
fn channel() -> ControllerChannel {
    ControllerChannel {
        type_id: 1,
        selector: 0,
        axis: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        key_count: 1,
        parameter: Vec::new(),
    }
}
fn fixture() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            behaviour: behaviour::POSITION_DIFFER,
            ..Default::default()
        })
        .unwrap();
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 20.0,
            root_position_type: Some(1),
            ..Default::default()
        },
        1.0,
    )?;
    let address = ClipAddress {
        disk: file.unwrap().disk,
        set: 1025,
        index: 1,
        slot: 3,
    };
    actor.animation.clip = Some(address);
    actor.animation.root_track = Some(0);
    actor.animation.root_previous = Some([1.0, 0.0, 0.0]);
    actor.animation.stored_proxy_position = Some([1.0, 0.0, 0.0]);
    actor.animation.pose.prepare(2)?;
    actor.animation.pose.row_mut(0).unwrap().position = Some([1.0, 0.0, 0.0]);
    actor.animation.pose.row_mut(1).unwrap().position = Some([9.0, 0.0, 0.0]);
    actor
        .animation
        .pose
        .record(address, 1.0, 0.0, PoseOutcome::default());
    actor
        .animation
        .main_pose
        .copy_sample_from(&actor.animation.pose)?;
    let mut model = ModelColourState::new(Arc::new(ColourModelLayout { nodes: Vec::new() }))?;
    model.main_tracks = Some(
        vec![0, 1]
            .into_iter()
            .map(|_| ColourControllerTrack {
                name: [0; 16],
                name_hash: 0,
                lookup_name: false,
                channels: vec![channel()],
            })
            .collect(),
    );
    model.main_entries = Some(vec![
        ControllerEntry {
            track: 1,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Node(0),
        },
        ControllerEntry {
            track: 0,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
    ]);
    actor.animation.colours = Some(model);
    // This is a deliberately seeded native state, not a claimed production setter.
    actor.animation.publication_flags_91 = PublicationFlags91::seed_raw_for_test(7);
    Ok((world, id))
}
#[test]
fn seeded_root_only_uses_saved_f23_and_preserves_nonroot_and_skip_baselines() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let checkpoint = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
        }
        let mut assets = SparseRoot::default();
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_phase_counter(4.0);
        let action = world
            .animation
            .sample(&mut world.actors, &mut assets, id, Some(2.5))?;
        assert_eq!(action, PublicationAction::RootOnly { frame: 2.5 });
        assert_eq!(assets.requests, vec![(2.5, vec![(0, 0)])]);
        world
            .animation
            .publish_root_delta(&mut world.actors, id, action);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.animation.pose.row(0).unwrap().position,
            Some([2.5, 0.0, 0.0])
        );
        assert_eq!(
            actor.animation.pose.row(1).unwrap().position,
            Some([9.0, 0.0, 0.0])
        );
        assert_eq!(actor.animation.root_delta, [1.5, 0.0, 0.0]);
        assert!(actor.animation.pose.controller_nonnegative_applied());
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .pose
            .row_mut(1)
            .unwrap()
            .position = Some([888.0, 0.0, 0.0]);
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_phase_counter(-1.0);
        let before = world.actors.get(id).unwrap().animation.root_previous;
        let action = world
            .animation
            .sample(&mut world.actors, &mut assets, id, None)?;
        assert_eq!(action, PublicationAction::Skip);
        assert_eq!(assets.requests.len(), 1);
        world
            .animation
            .publish_root_delta(&mut world.actors, id, action);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.root_previous, before);
        assert_eq!(
            actor.animation.pose.row(1).unwrap().position,
            Some([9.0, 0.0, 0.0])
        );
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        traces.push(world.seeded_digest("seeded-publication-mode".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn saved_negative_f23_does_not_stamp_first_apply_latch() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let mut assets = SparseRoot::default();
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_phase_counter(4.0);
    let action = world
        .animation
        .sample(&mut world.actors, &mut assets, id, Some(-0.5))?;
    assert_eq!(action, PublicationAction::RootOnly { frame: -0.5 });
    assert_eq!(assets.requests, vec![(-0.5, vec![(0, 0)])]);
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .animation
            .main_pose
            .controller_nonnegative_applied()
    );
    let action = world
        .animation
        .sample(&mut world.actors, &mut assets, id, Some(1.0))?;
    assert_eq!(action, PublicationAction::RootOnly { frame: 1.0 });
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .main_pose
            .controller_nonnegative_applied()
    );
    Ok(())
}
#[test]
fn frame_reset_uses_sparse_target_and_first_apply_gate() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let mut assets = SparseRoot::default();
    world
        .animation
        .reset_root_at(&mut world.actors, &mut assets, id, 3.0)?;
    assert_eq!(assets.requests, vec![(3.0, vec![(0, 0)])]);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.root_previous, Some([3.0, 0.0, 0.0]));
    assert_eq!(
        actor.animation.pose.row(1).unwrap().position,
        Some([9.0, 0.0, 0.0])
    );
    assert!(actor.animation.main_pose.controller_nonnegative_applied());

    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .colours
        .as_mut()
        .unwrap()
        .main_tracks
        .as_mut()
        .unwrap()[0]
        .channels[0]
        .per_object_flag = 1;
    world
        .animation
        .reset_root_at(&mut world.actors, &mut assets, id, 4.0)?;
    assert_eq!(assets.requests[1], (4.0, vec![]));
    let animation = &world.actors.get(id).unwrap().animation;
    assert_eq!(
        animation.root_previous, None,
        "ChangeFrame clears the first-write latch even when +6A skips the entry"
    );
    assert_eq!(animation.stored_proxy_values().0, Some([3.0, 0.0, 0.0]));
    Ok(())
}
#[derive(Default)]
struct OrderedRoots {
    requests: Vec<Vec<(usize, usize)>>,
}
impl EventAssets for OrderedRoots {
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        let entries = request.root_only_entries.unwrap_or(&[(0, 0), (2, 0)]);
        self.requests.push(entries.to_vec());
        pose.prepare(3)?;
        if entries.contains(&(0, 0)) {
            pose.row_mut(0).unwrap().position = Some([request.frame, 0.0, 0.0]);
        }
        if entries.contains(&(2, 0)) {
            pose.row_mut(2).unwrap().position = Some([request.frame + 5.0, 0.0, 0.0]);
        }
        pose.row_mut(1).unwrap().position = Some([999.0, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 3,
            ..Default::default()
        }))
    }
}
#[test]
fn seeded_two_movebox_entries_publish_last_successful_write_and_reset_baseline() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    let model = actor.animation.colours.as_mut().unwrap();
    model
        .main_tracks
        .as_mut()
        .unwrap()
        .push(ColourControllerTrack {
            name: [0; 16],
            name_hash: 0,
            lookup_name: false,
            channels: vec![channel()],
        });
    model.main_entries.as_mut().unwrap().push(ControllerEntry {
        track: 2,
        channel: 0,
        interface: ControllerInterface::Present,
        target: ControllerTarget::Differential,
    });
    let saved = WorldState::capture(&world);
    let mut digests = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let mut assets = OrderedRoots::default();
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_phase_counter(4.0);
        let action = world
            .animation
            .sample(&mut world.actors, &mut assets, id, Some(2.5))?;
        assert_eq!(action, PublicationAction::RootOnly { frame: 2.5 });
        assert_eq!(assets.requests, vec![vec![(0, 0), (2, 0)]]);
        world
            .animation
            .publish_root_delta(&mut world.actors, id, action);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.animation.pose.row(0).unwrap().position,
            Some([7.5, 0.0, 0.0])
        );
        assert_eq!(
            actor.animation.pose.row(1).unwrap().position,
            Some([9.0, 0.0, 0.0])
        );
        assert_eq!(actor.animation.root_delta, [6.5, 0.0, 0.0]);
        world
            .animation
            .reset_root_at(&mut world.actors, &mut assets, id, 3.0)?;
        assert_eq!(assets.requests[1], vec![(0, 0), (2, 0)]);
        assert_eq!(
            world.actors.get(id).unwrap().animation.root_previous,
            Some([8.0, 0.0, 0.0])
        );
        digests.push(world.seeded_digest("ordered-movebox".into()));
    }
    assert_eq!(digests[0], digests[1]);
    Ok(())
}
#[test]
fn full_list_two_movebox_entries_publish_last_successful_write() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.publication_flags_91 = PublicationFlags91::default();
    let model = actor.animation.colours.as_mut().unwrap();
    model
        .main_tracks
        .as_mut()
        .unwrap()
        .push(ColourControllerTrack {
            name: [0; 16],
            name_hash: 0,
            lookup_name: false,
            channels: vec![channel()],
        });
    model.main_entries.as_mut().unwrap().push(ControllerEntry {
        track: 2,
        channel: 0,
        interface: ControllerInterface::Present,
        target: ControllerTarget::Differential,
    });
    model.main_targets = Some(vec![None; 3]);
    let mut assets = OrderedRoots::default();
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_phase_counter(2.5);
    let action = world
        .animation
        .sample(&mut world.actors, &mut assets, id, Some(99.0))?;
    assert_eq!(action, PublicationAction::FullList { frame: 2.5 });
    assert_eq!(assets.requests, vec![vec![(0, 0), (2, 0)]]);
    world
        .animation
        .publish_root_delta(&mut world.actors, id, action);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation.pose.row(0).unwrap().position,
        Some([7.5, 0.0, 0.0])
    );
    assert_eq!(
        actor.animation.main_pose.row(0).unwrap().position,
        Some([7.5, 0.0, 0.0])
    );
    assert_eq!(
        actor.animation.pose.row(1).unwrap().position,
        Some([999.0, 0.0, 0.0])
    );
    assert_eq!(actor.animation.root_delta, [6.5, 0.0, 0.0]);
    Ok(())
}
#[test]
fn all_bound_movebox_tracks_stay_out_of_downstream_hierarchies() -> io::Result<()> {
    let mut animation = ActorAnimation::default();
    animation.root_track = Some(0);
    animation.pose.prepare(63)?;
    animation.pose.row_mut(0).unwrap().position = Some([1.0, 0.0, 0.0]);
    animation.pose.row_mut(1).unwrap().position = Some([9.0, 0.0, 0.0]);
    animation.pose.row_mut(62).unwrap().position = Some([7.0, 0.0, 0.0]);
    // An unqualified fixture falls back to the canonical first root.
    assert!(animation.is_motion_proxy_track(0));
    assert!(!animation.is_motion_proxy_track(62));

    let mut model = ModelColourState::new(Arc::new(ColourModelLayout { nodes: Vec::new() }))?;
    model.main_entries = Some(vec![
        ControllerEntry {
            track: 0,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
        ControllerEntry {
            track: 1,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Node(0),
        },
        ControllerEntry {
            track: 62,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
    ]);
    animation.colours = Some(model);
    let forwarded = (0..animation.pose.len())
        .filter(|&track| !animation.is_motion_proxy_track(track))
        .filter_map(|track| {
            animation
                .pose
                .row(track)
                .and_then(|row| row.position)
                .map(|value| (track, value))
        })
        .collect::<Vec<_>>();
    assert_eq!(forwarded, vec![(1, [9.0, 0.0, 0.0])]);
    assert!(animation.is_motion_proxy_track(0));
    assert!(animation.is_motion_proxy_track(62));
    assert!(!animation.is_motion_proxy_track(1));
    // A resolved non-differential entry supersedes the legacy root hint.
    animation
        .colours
        .as_mut()
        .unwrap()
        .main_entries
        .as_mut()
        .unwrap()[0]
        .target = ControllerTarget::Node(0);
    assert!(!animation.is_motion_proxy_track(0));
    Ok(())
}
#[test]
fn skipped_movebox_position_uses_stored_object_posture_for_yaw() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.publication_flags_91 = PublicationFlags91::default();
    actor.anim.set_phase_counter(4.0);
    actor.animation.pose.row_mut(0).unwrap().position = None;
    actor.animation.root_previous = None;
    actor.animation.raw_proxy_position_delta = [1.0, 0.0, 0.0];
    let half = std::f32::consts::FRAC_PI_4;
    actor.animation.stored_proxy_posture = Some([0.0, -half.sin(), 0.0, half.cos()]);
    world.animation.publish_root_delta(
        &mut world.actors,
        id,
        PublicationAction::FullList { frame: 4.0 },
    );
    let delta = world.actors.get(id).unwrap().animation.root_delta;
    assert!(delta[0].abs() < 0.00001, "{delta:?}");
    assert_eq!(delta[1], 0.0);
    assert!((delta[2] - 1.0).abs() < 0.00001, "{delta:?}");
    Ok(())
}
