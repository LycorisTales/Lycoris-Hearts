use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    world::{EventAssets, PlaybackPolicy, World},
};
struct Frames(Vec<f32>);
impl EventAssets for Frames {
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.0.push(request.frame);
        pose.prepare(1)?;
        pose.clear();
        pose.row_mut(0).unwrap().position = Some([request.frame, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
    fn field_motion_presence(&mut self, _: DiskIndex, _: u32, _: u8) -> io::Result<Option<u8>> {
        Ok(Some(0xff))
    }
}
fn command(speed: f32, control: u32) -> EngineRequest {
    let mut operands = vec![control, speed.to_bits()];
    if control & 4 != 0 {
        operands.push(7.0f32.to_bits());
    }
    EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 1,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x24,
            opcode: 0x24,
            argument: 0,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        },
    })
}
fn lasting(speed: f32) -> FieldLasting {
    FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion: 2,
            group: 0,
            index: 2,
            set: 1025,
            slot: 3,
        },
        request: crate::complement::EzRequest {
            request: 2,
            flags: 1,
            pending_blend: None,
            play_speed: speed,
        },
        pending_blend: None,
    }
}
#[test]
fn derived_requests_survive_base_transition_and_publication_until_return() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, None, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.anim.set_data_attached();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            ..Default::default()
        },
        1.0,
    )?;
    actor.animation.clip = Some(ClipAddress {
        disk: DiskIndex(1),
        set: 5122,
        slot: 3,
        index: 1,
    });
    actor.animation.field_immediate = Some((0, lasting(8.0)));
    actor.animation.field_lasting = Some(lasting(9.0));
    let saved = WorldState::capture(&world);
    for _ in 0..2 {
        let was = world
            .animation
            .advance_actor_clock(&mut world.actors, id, 1.0, false)
            .unwrap();
        world.animation.resolve_actor_transition(
            &mut world.actors,
            &mut Frames(vec![]),
            id,
            1.0,
            was,
        )?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.field_immediate.is_some());
        assert_eq!(actor.animation.field_lasting.unwrap().request.flags & 1, 1);
        world.animation.publish_actor_tick(
            &mut world.actors,
            &mut Frames(vec![]),
            id,
            1.0,
            None,
        )?;
        assert!(
            world
                .actors
                .get(id)
                .unwrap()
                .animation
                .field_immediate
                .is_some()
        );
        AnimationDriver::clear_main_requests(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.field_immediate.is_none());
        assert_eq!(actor.animation.field_lasting.unwrap().request.flags & 1, 0);
        assert_eq!(
            actor.animation.field_lasting.unwrap().request.play_speed,
            9.0
        );
        saved.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn command24_live_speed_reaches_clock_pose_and_restore_without_restarting() -> io::Result<()> {
    for speed in [2.0f32, 0.0, -0.5] {
        let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
        world.slot_defaults = (1141, 0);
        let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
        let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
            unreachable!()
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.set_animation_slot(3, 5122);
        actor
            .anim
            .set_animation(AnimationRequest {
                index: 1,
                slot: 3,
                ..Default::default()
            })
            .unwrap();
        actor.anim.switch(
            SwitchArm::NothingRunning,
            &ClipFacts {
                length: 100.0,
                ..Default::default()
            },
            1.0,
        )?;
        actor.anim.advance(4.0);
        actor.anim.set_speed_multiplier(0.5);
        actor.animation.clip = Some(ClipAddress {
            disk: file.unwrap().disk,
            set: 5122,
            index: 1,
            slot: 3,
        });
        actor
            .anim
            .set_animation(AnimationRequest {
                index: 2,
                slot: 3,
                play_speed: 3.0,
                ..Default::default()
            })
            .unwrap();
        actor
            .animation
            .sub
            .set(
                SubAnimationData {
                    index: 1,
                    slot: 4,
                    play_speed: 0.25,
                    ..Default::default()
                },
                100.0,
                true,
            )
            .unwrap();
        actor.animation.field_lasting = Some(lasting(9.0));
        actor.animation.field_immediate = Some((0, lasting(8.0)));
        let initial_serial = actor.anim.serial();
        let before = WorldState::capture(&world);
        let before_digest = world.seeded_digest("live-speed".into());
        let mut traces = vec![];
        let mut assets = Frames(vec![]);
        for replay in 0..2 {
            if replay != 0 {
                before.restore(&mut world)?;
            }
            world.execute(&mut assets, command(speed, 1))?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.counter(), 4.0);
            assert_eq!(actor.anim.serial(), initial_serial);
            assert_eq!(actor.anim.running().unwrap().play_speed, speed);
            assert_eq!(actor.anim.next_parked().unwrap().play_speed, 3.0);
            assert_eq!(actor.animation.sub.running().unwrap().play_speed, 0.25);
            assert_eq!(
                actor.animation.field_lasting.unwrap().request.play_speed,
                0.0
            );
            assert_eq!(
                actor.animation.field_lasting.unwrap().resolution,
                lasting(9.0).resolution
            );
            assert_eq!(
                actor
                    .animation
                    .field_immediate
                    .unwrap()
                    .1
                    .request
                    .play_speed,
                8.0
            );
            let digest = world.seeded_digest("live-speed".into());
            assert_ne!(digest, before_digest);
            traces.push(digest);
            // Isolate the main production clock from scheduler/sub ownership;
            // their exact untouched request fields were checked above.
            let actor = world.actors.get_mut(id).unwrap();
            actor.animation.field_lasting = None;
            actor.animation.field_immediate = None;
            actor.animation.sub.stop();
            actor.animation.direct_motion_count = 2;
            actor.animation.motion_status = 2;
            assets.0.clear();
            world
                .animation
                .actor_tick(&mut world.actors, &mut assets, id, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            let frame = 4.0 + speed * 0.5;
            assert_eq!(actor.anim.counter(), frame);
            assert_eq!(assets.0, vec![frame]);
            assert_eq!(
                actor.animation.main_pose.row(0).unwrap().position,
                Some([frame, 0.0, 0.0])
            );
            assert_eq!(
                actor.anim.serial(),
                initial_serial,
                "live setter must not restart the clip"
            );
            assert_eq!(actor.anim.next_parked().unwrap().play_speed, 3.0);
            traces.push(world.seeded_digest(format!("frame:{frame:?}")));
            // Native mode2 stores the feedback rate; the combined frame
            // request changes the counter while D4 waits for priority8800.
            let old_rate = actor.anim.play_speed();
            world.execute(&mut assets, command(17.0, 6))?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.play_speed(), old_rate);
            assert_eq!(actor.animation_speed_from_differ.rate, 17.0);
            assert_eq!(actor.anim.counter(), 7.0);
            assert!(actor.anim.frame_pending());
        }
        assert_eq!(&traces[..2], &traces[2..]);
    }
    Ok(())
}
#[test]
fn command24_idle_rate_is_stored_without_handler_and_resets_on_stop() -> io::Result<()> {
    for accuracy in [
        crate::accuracy::AccuracyPolicy::Strict,
        crate::accuracy::AccuracyPolicy::Preview,
    ] {
        let mut world = World::new(
            lycoris_core::GameBuild::Usa,
            PlaybackPolicy {
                accuracy,
                ..Default::default()
            },
        );
        world.slot_defaults = (7, 0);
        let mut assets = Frames(vec![]);
        world.execute(&mut assets, command(2.0, 1))?; // missing target native refusal
        let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
            unreachable!()
        };
        let initial = world.seeded_digest("idle-rate".into());
        world.execute(&mut assets, command(2.0, 1))?;
        assert_ne!(world.seeded_digest("idle-rate".into()), initial);
        let saved = WorldState::capture(&world);
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world
                .animation
                .actor_tick(&mut world.actors, &mut assets, id, 1.0)?;
            assert_eq!(world.actors.get(id).unwrap().anim.counter(), 0.0);
            let actor = world.actors.get_mut(id).unwrap();
            actor.data_attached = true;
            actor.anim.set_data_attached();
            world
                .animation
                .actor_tick(&mut world.actors, &mut assets, id, 1.0)?;
            assert_eq!(world.actors.get(id).unwrap().anim.counter(), 2.0);
            world.animation.stop_animation(&mut world.actors, id);
            assert_eq!(world.actors.get(id).unwrap().anim.play_speed(), 1.0);
            assert_eq!(world.seeded_digest("idle-rate".into()), initial);
        }
    }
    Ok(())
}
#[test]
fn cleared_lasting_speed_inherits_live_rate_for_next_field_transition() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.field_lasting = Some(lasting(3.0));
    actor.animation.motion_active_slot = 3;
    world.animation.set_play_speed(&mut world.actors, id, 0.75);
    let mut assets = Frames(vec![]);
    assert!(
        world
            .animation
            .drive_field_lasting(&mut world.actors, &mut assets, id, false)?
    );
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .anim
            .next_parked()
            .unwrap()
            .play_speed,
        0.75
    );
    Ok(())
}
