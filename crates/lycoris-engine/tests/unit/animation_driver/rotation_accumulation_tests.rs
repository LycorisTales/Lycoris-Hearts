use super::*;
use crate::{
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
struct Rotations;
impl EventAssets for Rotations {
    fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([0, 0]))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<crate::animation_colour::ColourModelLayout>>> {
        Ok(Some(std::sync::Arc::new(
            crate::animation_colour::ColourModelLayout { nodes: Vec::new() },
        )))
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        Ok(Some(vec![crate::animation_colour::ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: false,
            channels: vec![crate::animation_colour::ControllerChannel {
                type_id: 1,
                selector: 0,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }]))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 2.0,
                root_rotation_type: Some(1),
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: Some(0),
            last_key_frame: 2.0,
        }))
    }
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        pose.clear();
        pose.row_mut(0).unwrap().rotation = Some(if request.frame == 0.0 {
            [0.0, 0.0, 0.0, 1.0]
        } else if request.frame >= 2.0 {
            [2.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 3.0, 0.0, 0.0]
        });
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
fn setup(repeat: u32) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(3, 5122);
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            repeats: repeat as i32,
            behaviour: behaviour::ROTATION_DIFFER,
            ..Default::default()
        })
        .unwrap();
    world.animation.take_switch(
        &mut world.actors,
        &mut Rotations,
        id,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    Ok((world, id))
}
#[test]
fn outgoing_rotation_precedes_incoming_and_survives_restore() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: behaviour::ROTATION_DIFFER,
            ..Default::default()
        })
        .unwrap();
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .finish_actor_tick(&mut world.actors, &mut Rotations, id, 3.0, false)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.anim.running().unwrap().index,
            2,
            "counter {} flags {}",
            actor.anim.counter(),
            actor.anim.flags()
        );
        assert_eq!(
            actor.animation.root_rotation_delta,
            Some([2.0, 0.0, 0.0, 0.0])
        );
        assert_eq!(
            actor.animation.root_rotation_previous,
            Some([0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(actor.anim.counter(), 0.0);
        world
            .animation
            .finish_actor_tick(&mut world.actors, &mut Rotations, id, 1.0, false)?;
        assert_eq!(
            world.actors.get(id).unwrap().animation.root_rotation_delta,
            Some([0.0, 3.0, 0.0, 0.0])
        );
    }
    Ok(())
}
#[test]
fn outgoing_and_final_rotations_multiply_in_chronological_order() -> io::Result<()> {
    let (mut world, id) = setup(1)?;
    world
        .animation
        .finish_actor_tick(&mut world.actors, &mut Rotations, id, 3.0, false)?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.root_rotation_delta,
        Some([0.0, 0.0, 6.0, 0.0])
    );
    Ok(())
}
#[test]
fn multiple_loop_backedges_preserve_raw_rotation_magnitude() -> io::Result<()> {
    let (mut world, id) = setup(3)?;
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .finish_actor_tick(&mut world.actors, &mut Rotations, id, 5.0, false)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.animation.root_rotation_delta,
            Some([0.0, -12.0, 0.0, 0.0])
        );
        assert_eq!(actor.anim.counter(), 1.0);
        assert_eq!(actor.anim.remaining_repeats(), Some(1));
    }
    Ok(())
}
#[test]
fn loop_endpoint_raw_commit_precedes_change_frame_baseline_and_restores() -> io::Result<()> {
    let (mut world, id) = setup(1)?;
    let saved = WorldState::capture(&world);
    let mut digests = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let was_finished = world
            .animation
            .advance_actor_clock(&mut world.actors, id, 3.0, false)
            .unwrap();
        let phase = world
            .animation
            .prepare_actor_markers(&world.actors, &mut Rotations, id)?
            .unwrap();
        let seek = world.animation.resolve_actor_transition_prepared(
            &mut world.actors,
            &mut Rotations,
            id,
            3.0,
            was_finished,
            Some(phase),
        )?;
        assert!(seek.is_some_and(|seek| seek.reenter));
        let animation = &world.actors.get(id).unwrap().animation;
        assert_eq!(
            animation.raw_proxy_differential().1,
            [2.0, 0.0, 0.0, 0.0],
            "outgoing endpoint raw +0x70 survives ChangeFrame_sub"
        );
        assert_eq!(
            animation.stored_proxy_values().1,
            Some([0.0, 0.0, 0.0, 1.0]),
            "successful change frame sub resets object+0x30 after endpoint publication"
        );
        assert_eq!(animation.root_rotation_previous, Some([0.0, 0.0, 0.0, 1.0]));
        digests.push(world.seeded_digest("loop-reset-stored-posture".into()));
    }
    assert_eq!(digests[0], digests[1]);
    Ok(())
}
#[test]
fn interpreter_path_consumes_accumulated_rotation_and_restores() -> io::Result<()> {
    let (mut world, id) = setup(1)?;
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(1),
        );
        world.run_actors_with_scripts(&mut Rotations, 3.0, Some(&mut interpreter))?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.counter(), 1.0);
        assert!(
            actor.animation.root_rotation_delta.is_none(),
            "rotation manager consumed the publication"
        );
        let posture = actor.local_posture();
        assert_eq!(posture.pitch, 0.0);
        assert_eq!(posture.yaw, 0.0);
        assert!(
            (posture.roll.abs() - std::f32::consts::PI).abs() < 0.00001,
            "{posture:?}"
        );
        traces.push(world.seeded_digest("rotation-main".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
#[test]
fn outgoing_rotation_survives_disabled_incoming_gate_and_complement() -> io::Result<()> {
    for (blend, enabled) in [(0.0, false), (2.0, true), (2.0, false)] {
        let (mut world, id) = setup(0)?;
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                blend,
                behaviour: if enabled {
                    behaviour::ROTATION_DIFFER
                } else {
                    0
                },
                ..Default::default()
            })
            .unwrap();
        let saved = WorldState::capture(&world);
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world
                .animation
                .finish_actor_tick(&mut world.actors, &mut Rotations, id, 3.0, false)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(
                actor.animation.root_rotation_delta,
                Some([2.0, 0.0, 0.0, 0.0])
            );
            assert_eq!(actor.anim.counter(), -blend);
        }
    }
    Ok(())
}
#[test]
fn retirement_advances_endpoint_baseline_even_when_outgoing_gate_is_closed() -> io::Result<()> {
    for enabled in [false, true] {
        let (mut world, id) = setup(0)?;
        if !enabled {
            world
                .actors
                .get_mut(id)
                .unwrap()
                .anim
                .set_differ_modes(1, 1);
        }
        let saved = WorldState::capture(&world);
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world
                .animation
                .finish_actor_tick(&mut world.actors, &mut Rotations, id, 3.0, false)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(
                actor.animation.root_rotation_previous,
                Some([2.0, 0.0, 0.0, 0.0])
            );
            assert_eq!(
                actor.animation.root_rotation_delta,
                enabled.then_some([2.0, 0.0, 0.0, 0.0])
            );
        }
    }
    Ok(())
}
#[test]
fn pending_rotation_has_checkpoint_and_digest_identity() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    let before = world.seeded_digest("rotation".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .root_switch_rotation = Some([2.0, 0.0, 0.0, 0.0]);
    let pending = world.seeded_digest("rotation".into());
    assert_ne!(before, pending);
    let saved = WorldState::capture(&world);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .root_switch_rotation = None;
    assert_eq!(world.seeded_digest("rotation".into()), before);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("rotation".into()), pending);
    Ok(())
}
#[test]
fn cancelled_frame_seek_keeps_outgoing_rotation_before_new_baseline() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    world.actors.get_mut(id).unwrap().anim.advance_clock(3.0);
    let mut phase = world
        .animation
        .prepare_actor_markers(&world.actors, &mut Rotations, id)?
        .unwrap();
    world.actors.get_mut(id).unwrap().anim.request_frame(0.0);
    world
        .animation
        .marker_frame_seek_root(&mut world.actors, &mut Rotations, id, &mut phase)?;
    phase.cancel_for_marker_frame_seek();
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.animation.resolve_actor_transition_prepared(
            &mut world.actors,
            &mut Rotations,
            id,
            1.0,
            false,
            Some(phase),
        )?;
        world
            .animation
            .publish_actor_tick(&mut world.actors, &mut Rotations, id, 1.0, None)?;
        assert_eq!(
            world.actors.get(id).unwrap().animation.root_rotation_delta,
            Some([2.0, 0.0, 0.0, 0.0])
        );
    }
    Ok(())
}
struct GatedEndpoint;
impl EventAssets for GatedEndpoint {
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        if !pose.controller_nonnegative_applied() {
            pose.row_mut(0).unwrap().rotation = Some([9.0, 0.0, 0.0, 0.0]);
        }
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
#[test]
fn endpoint_and_final_fold_retain_raw_object_delta_after_first_apply_gate() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    let actor = world.actors.get_mut(id).unwrap();
    // setup has just switched: USA28C810 rearms full-list application.
    // This fixture models a later Run, after that first full pose store.
    assert!(!actor.animation.main_pose.controller_nonnegative_applied());
    actor
        .animation
        .main_pose
        .mark_controller_nonnegative_applied();
    actor.animation.pose.mark_controller_nonnegative_applied();
    actor.animation.raw_proxy_rotation_delta = [2.0, 0.0, 0.0, 0.0];
    actor.anim.set_phase_counter(1.0);
    let saved = WorldState::capture(&world);
    let pending = world.seeded_digest("raw-proxy-retained".into());
    let mut digests = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let endpoint = world
            .animation
            .outgoing_root_at(&world.actors, &mut GatedEndpoint, id, 2.0)?
            .unwrap();
        assert_eq!(endpoint.rotation, Some([2.0, 0.0, 0.0, 0.0]));
        assert_eq!(endpoint.raw_rotation_delta, [2.0, 0.0, 0.0, 0.0]);
        assert_eq!(world.seeded_digest("raw-proxy-retained".into()), pending);
        world.animation.publish_root_delta(
            &mut world.actors,
            id,
            crate::animation_publication::PublicationAction::FullList { frame: 1.0 },
        );
        let actor = world.actors.get_mut(id).unwrap();
        assert_eq!(
            actor.animation.take_root_rotation_delta(),
            Some([2.0, 0.0, 0.0, 0.0])
        );
        assert_eq!(
            actor.animation.raw_proxy_differential().1,
            [2.0, 0.0, 0.0, 0.0]
        );
        digests.push(world.seeded_digest("raw-proxy-retained".into()));
    }
    assert_eq!(digests[0], digests[1]);
    Ok(())
}

struct OrderedEndpoint;
impl EventAssets for OrderedEndpoint {
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(3)?;
        pose.row_mut(0).unwrap().rotation = Some([2.0, 0.0, 0.0, 0.0]);
        pose.row_mut(2).unwrap().rotation = Some([0.0, 3.0, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 3,
            ..Default::default()
        }))
    }
}
#[test]
fn outgoing_rotation_uses_last_differential_entry_not_first_movebox() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.main_pose.reset_controller_apply_state();
    actor.animation.root_rotation_previous = Some([0.0, 0.0, 0.0, 1.0]);
    let model = actor.animation.colours.as_mut().unwrap();
    model
        .main_entries
        .as_mut()
        .unwrap()
        .push(crate::animation_colour::ControllerEntry {
            track: 2,
            channel: 0,
            interface: crate::animation_colour::ControllerInterface::Present,
            target: crate::animation_colour::ControllerTarget::Differential,
        });
    let outgoing = world
        .animation
        .outgoing_root_at(&world.actors, &mut OrderedEndpoint, id, 2.0)?
        .unwrap();
    assert_eq!(outgoing.posture, Some([0.0, 3.0, 0.0, 0.0]));
    assert_eq!(outgoing.rotation, Some([0.0, 3.0, 0.0, 0.0]));
    assert_eq!(outgoing.raw_rotation_delta, [0.0, 3.0, 0.0, 0.0]);
    Ok(())
}
#[test]
fn native_raw_differential_constructor_is_zero_not_quaternion_identity() {
    let mut animation = ActorAnimation::default();
    assert_eq!(animation.raw_proxy_differential(), ([0.0; 3], [0.0; 4]));
    assert_eq!(animation.stored_proxy_values(), (None, None));
    animation.raw_proxy_position_delta = [1.0, 2.0, 3.0];
    animation.raw_proxy_rotation_delta = [2.0, 0.0, 0.0, 0.0];
    animation.clear_motion_proxy();
    assert_eq!(
        animation.raw_proxy_differential(),
        ([1.0, 2.0, 3.0], [2.0, 0.0, 0.0, 0.0])
    );
    animation.reset_raw_proxy_constructor();
    assert_eq!(animation.raw_proxy_differential(), ([0.0; 3], [0.0; 4]));
}
#[test]
fn zero_cross_seeds_native_raw_identities_and_frame_zero_baseline() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    let actor = world.actors.get_mut(id).unwrap();
    assert!(actor.anim.set_differ_modes(2, 2));
    actor.anim.set_phase_counter(-0.5);
    actor.animation.raw_proxy_position_delta = [1.0, 2.0, 3.0];
    actor.animation.raw_proxy_rotation_delta = [2.0, 0.0, 0.0, 0.0];
    actor.animation.root_switch_delta = Some([9.0, 0.0, 0.0]);
    actor.animation.root_switch_rotation = Some([2.0, 0.0, 0.0, 0.0]);
    let saved = WorldState::capture(&world);
    let mut digests = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .advance_actor_clock(&mut world.actors, id, 1.0, false);
        assert!(world.actors.get(id).unwrap().anim.crossed_zero());
        world
            .animation
            .zero_cross_motion_proxy(&mut world.actors, &mut Rotations, id)?;
        let animation = &world.actors.get(id).unwrap().animation;
        assert_eq!(
            animation.raw_proxy_differential(),
            ([0.0; 3], [0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(
            animation.stored_proxy_values().1,
            Some([0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(animation.root_rotation_previous, Some([0.0, 0.0, 0.0, 1.0]));
        assert!(
            !animation.main_pose.controller_nonnegative_applied(),
            "native clears +6A after frame-zero SetOneValue"
        );
        assert_eq!(animation.root_switch_delta, Some([9.0, 0.0, 0.0]));
        assert_eq!(animation.root_switch_rotation, Some([2.0, 0.0, 0.0, 0.0]));
        digests.push(world.seeded_digest("zero-cross-raw".into()));
    }
    assert_eq!(digests[0], digests[1]);
    Ok(())
}
#[test]
fn clone_constructs_fresh_raw_differential_object() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    let source = world.actors.get_mut(id).unwrap();
    source.animation.raw_proxy_position_delta = [1.0, 2.0, 3.0];
    source.animation.raw_proxy_rotation_delta = [2.0, 0.0, 0.0, 0.0];
    source.animation.stored_proxy_position = Some([4.0, 5.0, 6.0]);
    source.animation.stored_proxy_posture = Some([0.0, 1.0, 0.0, 0.0]);
    let crate::actors::CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 100, 0)?
    else {
        return Err(io::Error::other("clone allocation failed"));
    };
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .raw_proxy_differential(),
        ([0.0; 3], [0.0; 4])
    );
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .stored_proxy_values(),
        (None, None)
    );
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .raw_proxy_differential(),
        ([1.0, 2.0, 3.0], [2.0, 0.0, 0.0, 0.0])
    );
    Ok(())
}
