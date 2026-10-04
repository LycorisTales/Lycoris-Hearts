use crate::{
    actors::CreateOutcome,
    animation_driver::{EzProcessor, EzResolution, FieldLasting},
    checkpoint::WorldState,
    complement::{AnimationRequest, ClipFacts, EzRequest, SwitchArm},
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::{DiskIndex, GameBuild};
use std::io;

struct FieldPresence;
impl EventAssets for FieldPresence {
    fn field_motion_presence(&mut self, _: DiskIndex, _: u32, _: u8) -> io::Result<Option<u8>> {
        Ok(Some(0xff))
    }
}

fn request(motion: u8, flags: u8, speed: f32) -> FieldLasting {
    FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion,
            group: 0,
            index: u32::from(motion),
            set: (1 << 10) | 1,
            slot: 3,
        },
        request: EzRequest {
            request: motion,
            flags,
            play_speed: speed,
            pending_blend: None,
        },
        pending_blend: None,
    }
}

#[test]
fn negative_blend_defers_then_replays_through_world_with_restore() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor create");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, (1 << 10) | 1);
    actor.animation.motion_active_slot = 3;
    actor.anim.set_animation(AnimationRequest {
        index: 1,
        slot: 3,
        blend: 4.0,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 10.0,
            ..Default::default()
        },
        1.0,
    )?;
    assert_eq!(actor.anim.counter(), -4.0);
    actor.animation.field_lasting = Some(request(1, 0, 1.0));
    actor.animation.field_immediate = Some((5, request(2, 0x10, 2.0)));

    world.run_actors(&mut FieldPresence, 0.0)?;
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.field_immediate.is_none());
    assert_eq!(
        actor.animation.field_deferred,
        Some((5, request(2, 0x10, 2.0)))
    );
    let pending = world.seeded_digest("request-scheduler".into());
    let saved = WorldState::capture(&world);
    world.actors.get_mut(id).unwrap().animation.field_deferred = Some((6, request(3, 0, 1.0)));
    assert_ne!(world.seeded_digest("request-scheduler".into()), pending);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("request-scheduler".into()), pending);

    let mut results = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .actors
            .get_mut(id)
            .unwrap()
            .anim
            .set_phase_counter(0.0);
        world.run_actors(&mut FieldPresence, 0.0)?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.field_deferred.is_none());
        assert!(actor.animation.field_immediate.is_none());
        results.push((
            actor.anim.next_parked(),
            world.seeded_digest("request-scheduler".into()),
        ));
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0].0.map(|block| block.index), Some(2));
    Ok(())
}
#[test]
fn forced_deferred_replay_clears_direct_count_before_processor_with_restore() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor create");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, (1 << 10) | 1);
    actor.animation.motion_active_slot = 3;
    actor.anim.set_animation(AnimationRequest {
        index: 1,
        slot: 3,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 10.0,
            ..Default::default()
        },
        1.0,
    )?;
    actor.animation.direct_motion_count = 7;
    actor.animation.motion_status = 2;
    actor.animation.field_deferred = Some((5, request(2, 1, 2.0)));
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.run_actors(&mut FieldPresence, 0.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.direct_motion_count, 0);
        assert_eq!(actor.animation.motion_status, 1);
        assert!(actor.animation.field_deferred.is_none());
        assert!(actor.animation.field_immediate.is_none());
        outcomes.push((
            actor.anim.next_parked(),
            world.seeded_digest("forced-deferred".into()),
        ));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    assert_eq!(outcomes[0].0.map(|block| block.index), Some(3));
    Ok(())
}
#[test]
fn battle_status_one_finishes_from_stored_processor_without_request() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor create");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, (3 << 10) | 1);
    actor.animation.motion_active_slot = 3;
    actor.animation.motion_processor = Some(EzProcessor::Battle);
    actor.animation.motion_status = 1;
    actor.anim.set_animation(AnimationRequest {
        index: 5,
        slot: 3,
        repeats: 0,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 10.0,
            ..Default::default()
        },
        1.0,
    )?;
    actor.anim.set_play_speed(1.5);
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .invoke_main_finish(&mut world.actors, &mut FieldPresence, id)?;
        let actor = world.actors.get(id).unwrap();
        let next = actor
            .anim
            .next_parked()
            .expect("battle motion 5 idle successor");
        assert_eq!(
            (
                next.index,
                next.slot,
                next.repeats,
                next.play_speed,
                next.blend
            ),
            (1, 3, -1, 1.5, 0.0)
        );
        outcomes.push(world.seeded_digest("battle-finish".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    Ok(())
}
#[test]
fn battle_get_next_parks_authored_start_with_restore() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor create");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, (3 << 10) | 1);
    actor.animation.motion_active_slot = 3;
    actor.animation.field_lasting = Some(FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Battle,
            motion: 2,
            group: 2,
            index: 102,
            set: (3 << 10) | 1,
            slot: 3,
        },
        request: EzRequest {
            request: 0x22,
            flags: 0,
            play_speed: 2.0,
            pending_blend: None,
        },
        pending_blend: None,
    });
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.run_actors(&mut FieldPresence, 0.0)?;
        let actor = world.actors.get(id).unwrap();
        let next = actor.anim.next_parked().expect("authored battle start");
        assert_eq!(
            (next.index, next.slot, next.repeats, next.play_speed),
            (103, 3, 0, 2.0)
        );
        assert_eq!(actor.animation.motion_processor, Some(EzProcessor::Battle));
        outcomes.push(world.seeded_digest("battle-start".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    Ok(())
}

#[test]
fn battle_waits_for_current_clip_then_replays_saved_stop_with_restore() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor create");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, (3 << 10) | 1);
    actor.animation.motion_active_slot = 3;
    actor.anim.set_animation(AnimationRequest {
        index: 103,
        slot: 3,
        repeats: 0,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 10.0,
            ..Default::default()
        },
        1.0,
    )?;
    actor.animation.field_lasting = Some(FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Battle,
            motion: 1,
            group: 0,
            index: 1,
            set: (3 << 10) | 1,
            slot: 3,
        },
        request: EzRequest {
            request: 0x11,
            flags: 6,
            play_speed: 1.0,
            pending_blend: None,
        },
        pending_blend: None,
    });
    world.run_actors(&mut FieldPresence, 0.0)?;
    let actor = world.actors.get(id).unwrap();
    assert!(actor.anim.next_parked().is_none());
    assert_eq!(
        actor
            .animation
            .battle_pending_transition
            .unwrap()
            .plan
            .row
            .start_motion,
        6
    );
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .invoke_main_finish(&mut world.actors, &mut FieldPresence, id)?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.battle_pending_transition.is_none());
        assert_eq!(
            actor
                .anim
                .next_parked()
                .map(|block| (block.index, block.repeats)),
            Some((106, 0))
        );
        outcomes.push(world.seeded_digest("battle-saved-stop".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    Ok(())
}
