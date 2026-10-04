use super::*;
use crate::world::{EventAssets, PlaybackPolicy, World};
use lycoris_core::GameBuild;
struct Facts;
impl EventAssets for Facts {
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
        Ok(Some(Vec::new()))
    }
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(0)?;
        Ok(Some(PoseOutcome::default()))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 100.0,
                had_controller: had,
                ..Default::default()
            },
            tracks: 0,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 100.0,
        }))
    }
}
#[test]
fn finished_battle_direct_motion_installs_queued_idle_in_the_active_slot() -> io::Result<()> {
    struct BattleFacts;
    impl EventAssets for BattleFacts {
        fn field_motion_presence(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: u32,
            _: u8,
        ) -> io::Result<Option<u8>> {
            Ok(Some(0x1f))
        }
    }
    for motion in [12, 25, 75] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let crate::actors::CreateOutcome::Created(id) =
            world
                .actors
                .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?
        else {
            panic!("actor");
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.set_animation_slot(0, (3 << 10) | 1);
        actor.animation.motion_active_slot = 0;
        actor.data_attached = true;
        actor.anim.set_data_attached();
        assert!(world.animation.park_direct(
            &mut world.actors,
            id,
            AnimationRequest {
                index: motion,
                slot: 0,
                behaviour: behaviour::REPLACE,
                repeats: 0,
                ..Default::default()
            }
        ));
        world.animation.take_switch(
            &mut world.actors,
            &mut Facts,
            id,
            SwitchArm::NothingRunning,
            1.0,
        )?;
        world.animation.queue_motion_group(
            &mut world.actors,
            id,
            crate::fall_control::MotionGroupRequest {
                motion: 1,
                group: 0,
                priority: 1,
                speed: 1.0,
                flags: 0,
            },
        )?;
        world
            .animation
            .invoke_main_finish(&mut world.actors, &mut BattleFacts, id)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.direct_motion_count, 0);
        let idle = actor
            .anim
            .next_parked()
            .expect("finished direct motion must queue idle");
        assert_eq!((idle.slot, idle.index, idle.repeats), (0, 1, -1));
        assert!(idle.replaces());
        world.animation.take_switch(
            &mut world.actors,
            &mut Facts,
            id,
            SwitchArm::ForcedReplace,
            1.0,
        )?;
        AnimationDriver::clear_main_requests(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            (
                actor.anim.running().unwrap().slot,
                actor.anim.running().unwrap().index
            ),
            (0, 1)
        );
        assert_eq!(actor.animation.motion_status, 1);
    }
    Ok(())
}

#[test]
fn independent_finish_honors_repeat_and_queue_gates_without_switching() -> io::Result<()> {
    for repeats in [-1, 0, 2] {
        for queued in [false, true] {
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
            let mut assets = Facts;
            let actor = world.actors.get_mut(id).unwrap();
            actor.set_animation_slot(3, 5122);
            actor.data_attached = true;
            actor.anim.set_data_attached();
            assert!(world.animation.park_direct(
                &mut world.actors,
                id,
                AnimationRequest {
                    index: 2,
                    slot: 3,
                    behaviour: behaviour::REPLACE,
                    repeats,
                    ..Default::default()
                }
            ));
            world.animation.take_switch(
                &mut world.actors,
                &mut assets,
                id,
                SwitchArm::NothingRunning,
                1.0,
            )?;
            // Model a re-entry pass: changing clips retains bit5; do not
            // advance the outer clock, which would clear it on the next Run.
            world
                .actors
                .get_mut(id)
                .unwrap()
                .anim
                .set_phase_counter(1.5);
            if queued {
                assert!(world.animation.park_direct(
                    &mut world.actors,
                    id,
                    AnimationRequest {
                        index: 3,
                        slot: 3,
                        ..Default::default()
                    }
                ));
            }
            let saved = crate::checkpoint::WorldState::capture(&world);
            let mut traces = Vec::new();
            for replay in 0..2 {
                if replay != 0 {
                    saved.restore(&mut world)?;
                }
                let mut phase = world
                    .animation
                    .prepare_actor_markers(&world.actors, &mut assets, id)?
                    .unwrap();
                assert_eq!(phase.state, TickState::Playing);
                phase.reread_marker_ring(&world.actors.get(id).unwrap().anim);
                assert!(
                    world
                        .animation
                        .resolve_actor_transition_prepared(
                            &mut world.actors,
                            &mut assets,
                            id,
                            1.0,
                            false,
                            Some(phase)
                        )?
                        .is_none()
                );
                AnimationDriver::clear_main_requests(&mut world.actors, id);
                let actor = world.actors.get(id).unwrap();
                let count = 1 + u32::from(queued) - u32::from(repeats <= 0);
                assert_eq!(actor.animation.direct_motion_count, count);
                assert_eq!(
                    actor.animation.motion_status,
                    if count == 0 { 0 } else { 2 }
                );
                assert_eq!(actor.anim.running().unwrap().index, 2);
                assert_eq!(actor.anim.counter(), 1.5);
                assert_eq!(actor.anim.remaining_repeats(), Some(repeats));
                assert_eq!(actor.anim.parked(), usize::from(queued));
                assert_eq!(actor.anim.flags() & running_flags::FINISHED, 0);
                traces.push(world.seeded_digest("independent-finish-gates".into()));
            }
            assert_eq!(traces[0], traces[1]);
        }
    }
    Ok(())
}

#[test]
fn ring_replacement_retains_original_reentry_flag_and_remainder() -> io::Result<()> {
    for (end, expected_reentry, expected_remainder) in [(10.0, false, 0.0), (3.0, true, 0.5)] {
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
        let mut assets = Facts;
        let actor = world.actors.get_mut(id).unwrap();
        actor.set_animation_slot(3, 5122);
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor
            .anim
            .set_animation(AnimationRequest {
                index: 1,
                slot: 3,
                end_frame: end,
                repeats: 2,
                ..Default::default()
            })
            .unwrap();
        world.animation.take_switch(
            &mut world.actors,
            &mut assets,
            id,
            SwitchArm::NothingRunning,
            1.0,
        )?;
        world.actors.get_mut(id).unwrap().anim.advance_clock(3.5);
        let mut phase = world
            .animation
            .prepare_actor_markers(&world.actors, &mut assets, id)?
            .unwrap();
        assert!(world.animation.park_direct(
            &mut world.actors,
            id,
            AnimationRequest {
                index: 2,
                slot: 3,
                behaviour: behaviour::REPLACE,
                ..Default::default()
            }
        ));
        phase.reread_marker_ring(&world.actors.get(id).unwrap().anim);
        let seek = world
            .animation
            .resolve_actor_transition_prepared(
                &mut world.actors,
                &mut assets,
                id,
                1.0,
                false,
                Some(phase),
            )?
            .unwrap();
        assert_eq!(seek.reenter, expected_reentry, "s1=2 must not overwrite s2");
        assert_eq!(
            seek.overshoot, expected_remainder,
            "s1=2 must not overwrite f24"
        );
    }
    Ok(())
}

#[test]
fn direct_command_admission_clears_lasting_but_preserves_prior_ownership_on_refusal()
-> io::Result<()> {
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    for prior in [false, true] {
        for index in [0, 1] {
            let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
            world.slot_defaults = (1141, 0);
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
            actor.animation.direct_motion_count = u32::from(prior);
            actor.animation.motion_status = if prior { 2 } else { 0 };
            actor.animation.field_lasting = Some(FieldLasting {
                resolution: EzResolution {
                    processor: EzProcessor::Field,
                    motion: 2,
                    group: 0,
                    index: 2,
                    set: 5122,
                    slot: 3,
                },
                request: crate::complement::EzRequest {
                    request: 2,
                    flags: 1,
                    pending_blend: None,
                    play_speed: 1.0,
                },
                pending_blend: None,
            });
            let saved = crate::checkpoint::WorldState::capture(&world);
            let mut traces = Vec::new();
            for replay in 0..2 {
                if replay != 0 {
                    saved.restore(&mut world)?;
                }
                world.execute(
                    &mut Facts,
                    EngineRequest::Actor(ActorCommand {
                        origin: RequestOrigin {
                            tick: 0,
                            slot: 0,
                            mode: 0,
                            script: 1,
                        },
                        command: DecodedCommand {
                            offset: 12,
                            header: 0x23,
                            opcode: 0x23,
                            argument: 0,
                            operand_count: 2,
                            keep_going: false,
                            operands: vec![0, 0x04000000 | index],
                        },
                    }),
                )?;
                let actor = world.actors.get(id).unwrap();
                assert!(
                    actor.animation.field_lasting.is_none(),
                    "clear precedes admission"
                );
                assert_eq!(
                    actor.animation.direct_motion_count,
                    u32::from(prior) + u32::from(index != 0)
                );
                assert_eq!(
                    actor.animation.motion_status,
                    if prior || index != 0 { 2 } else { 0 }
                );
                assert_eq!(actor.anim.parked(), usize::from(index != 0));
                traces.push(world.seeded_digest("direct-admission".into()));
            }
            assert_eq!(traces[0], traces[1]);
        }
    }
    Ok(())
}

#[test]
fn replacement_resets_direct_count_and_forced_getnext_clears_before_provider() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(1141, 0, None, 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.direct_motion_count = 7;
    actor.animation.motion_status = 2;
    assert!(world.animation.park_direct(
        &mut world.actors,
        id,
        AnimationRequest {
            index: 1,
            slot: 3,
            behaviour: behaviour::REPLACE,
            ..Default::default()
        }
    ));
    let actor = world.actors.get_mut(id).unwrap();
    assert_eq!(actor.animation.direct_motion_count, 1);
    actor.animation.field_immediate = Some((
        0,
        FieldLasting {
            resolution: EzResolution {
                processor: EzProcessor::Field,
                motion: 2,
                group: 0,
                index: 2,
                set: 5122,
                slot: 3,
            },
            request: crate::complement::EzRequest {
                request: 2,
                flags: 1,
                pending_blend: None,
                play_speed: 1.0,
            },
            pending_blend: None,
        },
    ));
    assert!(
        !world
            .animation
            .drive_field_lasting(&mut world.actors, &mut Facts, id, false)?
    );
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.direct_motion_count, 0);
    assert_eq!(
        actor.animation.motion_status, 2,
        "GetNext does not write status"
    );
    AnimationDriver::clear_main_requests(&mut world.actors, id);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation.motion_status, 1,
        "status observes immediate BEFORE cleanup"
    );
    assert!(actor.animation.field_immediate.is_none());
    Ok(())
}

#[test]
fn prepared_arm2_survives_frame_change_without_reclassifying_as_playing() -> io::Result<()> {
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
    let mut assets = Facts;
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(3, 5122);
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            end_frame: 3.0,
            ..Default::default()
        })
        .unwrap();
    world.animation.take_switch(
        &mut world.actors,
        &mut assets,
        id,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    let actor = world.actors.get_mut(id).unwrap();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            start_frame: 7.0,
            ..Default::default()
        })
        .unwrap();
    actor.anim.advance_clock(3.5);
    let phase = world
        .animation
        .prepare_actor_markers(&world.actors, &mut assets, id)?
        .unwrap();
    assert_eq!(phase.state, TickState::Switch(SwitchArm::ForcedReplace));
    assert_eq!(phase.overshoot, 0.0);
    // Ordinary frame callbacks do not cancel s1=2; World also retains
    // this prepared arm through the represented finish callback.
    world.actors.get_mut(id).unwrap().anim.request_frame(1.0);
    assert_eq!(
        world.actors.get(id).unwrap().anim.transition_state(),
        TickState::Playing
    );
    let seek = world
        .animation
        .resolve_actor_transition_prepared(
            &mut world.actors,
            &mut assets,
            id,
            1.0,
            false,
            Some(phase),
        )?
        .unwrap();
    assert_eq!(seek.overshoot, 0.0);
    assert_eq!(
        world.actors.get(id).unwrap().anim.running().unwrap().index,
        2
    );
    assert_eq!(world.actors.get(id).unwrap().anim.counter(), 7.0);
    Ok(())
}
