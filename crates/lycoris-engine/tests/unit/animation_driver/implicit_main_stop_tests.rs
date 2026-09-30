use super::*;
use crate::{
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
struct Empty;
impl EventAssets for Empty {}
fn fixture(running: bool) -> io::Result<(World, ActorId)> {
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
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    if running {
        actor.anim.switch(
            SwitchArm::NothingRunning,
            &ClipFacts {
                length: 10.0,
                ..Default::default()
            },
            1.0,
        )?;
    }
    Ok((world, id))
}
#[test]
fn unowned_running_or_queued_animation_stops_at_zero_sync_and_restores() -> io::Result<()> {
    for running in [false, true] {
        let (mut world, id) = fixture(running)?;
        let saved = WorldState::capture(&world);
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world.run_actors(&mut Empty, 0.0)?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.anim.running().is_none());
            assert!(actor.anim.next_parked().is_none());
            assert_eq!(actor.animation.direct_motion_count, 0);
            assert_eq!(actor.animation.motion_status, 0);
        }
    }
    Ok(())
}
#[test]
fn live_request_protects_main_and_zero_sync_still_runs_derived_return() -> io::Result<()> {
    for immediate in [false, true] {
        let (mut world, id) = fixture(true)?;
        let request = FieldLasting {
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
        };
        let actor = world.actors.get_mut(id).unwrap();
        if immediate {
            actor.animation.field_immediate = Some((0, request));
        } else {
            actor.animation.field_lasting = Some(request);
        }
        let saved = WorldState::capture(&world);
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world.run_actors(&mut Empty, 0.0)?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.anim.running().is_some());
            assert_eq!(actor.anim.counter(), 0.0);
            assert_eq!(
                actor.animation.motion_status, 1,
                "status is assigned before immediate cleanup"
            );
            assert!(actor.animation.field_immediate.is_none());
            if !immediate {
                assert_eq!(actor.animation.field_lasting.unwrap().request.flags & 1, 0);
            }
        }
    }
    Ok(())
}
#[test]
fn implicit_stop_obeys_outer_admission_and_direct_ownership() -> io::Result<()> {
    for gate in 0..5 {
        let (mut world, id) = fixture(true)?;
        let actor = world.actors.get_mut(id).unwrap();
        match gate {
            0 => actor.data_attached = false,
            1 => actor.render.no_render = true,
            2 => actor.halt_mask = 1,
            3 => actor.animation.clone_source = Some(id),
            _ => actor.animation.direct_motion_count = 1,
        }
        world.run_actors(&mut Empty, 0.0)?;
        assert!(
            world.actors.get(id).unwrap().anim.running().is_some(),
            "gate {gate}"
        );
    }
    Ok(())
}
