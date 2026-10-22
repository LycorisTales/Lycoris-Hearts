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
