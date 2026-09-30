use super::*;
use crate::{
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
struct Samples;
impl EventAssets for Samples {
    fn sample_pose(
        &mut self,
        r: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        pose.row_mut(0).unwrap().position = Some([r.frame, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
fn request(speed: f32, flags: u8) -> FieldLasting {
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
            flags,
            pending_blend: None,
            play_speed: speed,
        },
        pending_blend: None,
    }
}
fn fixture() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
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
        disk: file.unwrap().disk,
        set: 5122,
        index: 1,
        slot: 3,
    });
    Ok((world, id))
}
#[test]
fn native_main_speed_precedence_reaches_clock_pose_and_restores() -> io::Result<()> {
    for (fall, restore, immediate, lasting, expected, cleared) in [
        (2.0, 3.0, Some((4.0, 0x40)), Some((5.0, 0x40)), 2.0, true),
        (0.0, 3.0, Some((4.0, 0x40)), Some((5.0, 0x40)), 3.0, true),
        (0.0, 0.0, Some((4.0, 0x40)), Some((5.0, 0x40)), 4.0, true),
        (0.0, 0.0, Some((4.0, 0)), Some((5.0, 0x40)), 1.0, false),
        (0.0, 0.0, None, Some((5.0, 0x40)), 5.0, true),
        (0.0, 0.0, None, Some((0.0, 0x40)), 1.0, false),
        (-0.5, 0.0, None, None, -0.5, true),
    ] {
        let (mut world, id) = fixture()?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.motion_speed = MotionSpeedState {
            fall,
            restore,
            applied: false,
        };
        actor.animation.field_immediate =
            immediate.map(|(speed, flags)| (0, request(speed, flags)));
        actor.animation.field_lasting = lasting.map(|(speed, flags)| request(speed, flags));
        let saved = WorldState::capture(&world);
        let mut traces = vec![];
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world.run_actors(&mut Samples, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.anim.counter(), expected);
            assert_eq!(actor.animation.pose.frame(), expected);
            assert_eq!(
                actor.animation.motion_speed,
                MotionSpeedState {
                    fall,
                    ..Default::default()
                }
            );
            if let Some((speed, _)) = lasting {
                assert_eq!(
                    actor.animation.field_lasting.unwrap().request.play_speed,
                    if cleared { 0.0 } else { speed }
                );
            }
            traces.push(world.seeded_digest("main-speed".into()));
        }
        assert_eq!(traces[0], traces[1]);
    }
    Ok(())
}
#[test]
fn applied_speed_latch_and_restore_input_survive_checkpoint_until_main_return() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let before = world.seeded_digest("speed".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .motion_speed
        .restore = 3.0;
    assert_ne!(before, world.seeded_digest("speed".into()));
    world.animation.apply_main_speed(&mut world.actors, id);
    assert!(world.actors.get(id).unwrap().animation.motion_speed.applied);
    let saved = WorldState::capture(&world);
    let pending = world.seeded_digest("speed".into());
    AnimationDriver::clear_main_requests(&mut world.actors, id);
    assert_ne!(pending, world.seeded_digest("speed".into()));
    saved.restore(&mut world)?;
    assert_eq!(pending, world.seeded_digest("speed".into()));
    world.run_actors(&mut Samples, 0.0)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.counter(), 0.0);
    assert_eq!(actor.anim.play_speed(), 3.0);
    assert_eq!(actor.animation.motion_speed, MotionSpeedState::default());
    Ok(())
}
