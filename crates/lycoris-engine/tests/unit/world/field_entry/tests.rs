use super::*;
use crate::{
    actors::CreateOutcome,
    complement::{AnimationRequest, ClipFacts, SwitchArm, TickState, behaviour},
    world::{NoAssets, PlaybackPolicy},
};

#[test]
fn field_placement_rearms_native_forever_capture_without_enabled_axes() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.camera_system.system.arm_capture(30.0);
    world
        .camera_system
        .system
        .set_capture_offset([1.0, 2.0, 3.0], true);
    world.reset_native_field_placement(&mut NoAssets)?;
    let capture = world.camera_system.system.capture();
    assert_eq!(capture.life_0c, 1.0);
    assert_eq!(capture.flags_05, 0xa0);
    assert_eq!(capture.flags_04, 0);
    assert_eq!(capture.offset_20, [0.0; 4]);
    Ok(())
}

struct FieldEz;

#[test]
fn explicit_hero_placement_fall_clear_retains_native_unwritten_state() -> io::Result<()> {
    use crate::fall_control::{FallController, NativeQuad};
    for move_present in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
            return Err(io::Error::other("hero creation refused"));
        };
        let actor = world.actors.get_mut(id).unwrap();
        if move_present {
            actor.attach_move_collision_classes().unwrap();
            let fall = actor.fall.as_mut().unwrap();
            fall.section = 12;
            fall.flags = 63;
            fall.clock_bits = 0.75f32.to_bits();
            fall.accumulated = NativeQuad([1, 2, 3, 4]);
            fall.definition_mask = 7;
            fall.jump_speed_bits = 2.0f32.to_bits();
            fall.jump_term_bits = 0.5f32.to_bits();
            fall.gravity_scale_bits = 3.0f32.to_bits();
            fall.drag_scale_bits = 4.0f32.to_bits();
        }
        actor.fall_character_bits = 0x421;
        actor.kick_contact = true;
        actor.animation.motion_speed.fall = 0.75;
        actor.animation.motion_speed.restore = 0.6;
        actor.animation.motion_speed.applied = true;
        actor.floor.climb_limit = 7.0;
        actor.animation.root_delta = [4.0, 5.0, 6.0];
        actor.animation.root_delta_world_space = true;
        actor.animation.root_delta_native_frame = true;
        world.reset_native_field_placement(&mut NoAssets)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        assert!(
            !actor.animation.root_delta_world_space && !actor.animation.root_delta_native_frame
        );
        assert_eq!(
            actor.floor.climb_limit, 7.0,
            "FallClear does not ChangeSection(0)"
        );
        assert_eq!(actor.animation.motion_speed.restore, 0.6);
        assert!(actor.animation.motion_speed.applied);
        if move_present {
            let fall = actor.fall.as_ref().unwrap();
            let fresh = FallController::fresh();
            assert_eq!((fall.section, fall.flags, fall.clock_bits), (0, 0, 0));
            assert_eq!(fall.output, fresh.output);
            assert_eq!(fall.inertia, fresh.inertia);
            assert_eq!(fall.velocity, fresh.velocity);
            assert_eq!(fall.duration_bits, fresh.duration_bits);
            assert_eq!(fall.accumulated, NativeQuad([1, 2, 3, 4]));
            assert_eq!(fall.definition_mask, 7);
            assert_eq!(
                (fall.jump_speed_bits, fall.jump_term_bits),
                (2.0f32.to_bits(), 0.5f32.to_bits())
            );
            assert_eq!(
                (fall.gravity_scale_bits, fall.drag_scale_bits),
                (3.0f32.to_bits(), 4.0f32.to_bits())
            );
            assert_eq!(actor.animation.motion_speed.fall, 0.0);
            assert_eq!(actor.fall_flags_0c(), 0x404);
        } else {
            assert!(actor.fall.is_none());
            assert_eq!(actor.animation.motion_speed.fall, 0.75);
            assert_eq!(
                actor.fall_flags_0c(),
                0x425,
                "missing Move does not synthesize FallClear"
            );
        }
    }
    Ok(())
}

impl EventAssets for FieldEz {
    fn ez_motion(
        &mut self,
        _: lycoris_core::DiskIndex,
        request: u8,
        _: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<crate::animation_driver::EzResolution>> {
        if request != 1 {
            return Ok(None);
        }
        let Some(set) = slots.first().copied().flatten() else {
            return Ok(None);
        };
        Ok(Some(crate::animation_driver::EzResolution {
            processor: crate::animation_driver::EzProcessor::Field,
            motion: 1,
            group: 0,
            index: 1,
            set,
            slot: 0,
        }))
    }
}

#[test]
fn same_run_field_entry_priority_rejects_lower_and_replaces_equal_or_higher() -> io::Result<()> {
    for (existing_priority, accepts) in [(11, false), (10, true), (9, true)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let CreateOutcome::Created(hero) =
            world
                .actors
                .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?
        else {
            panic!("hero create");
        };
        let actor = world.actors.get_mut(hero).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.set_animation_slot(0, (1 << 10) | 1);
        world.reset_native_field_placement(&mut FieldEz)?;
        let actor = world.actors.get_mut(hero).unwrap();
        let mut older = actor.animation.field_immediate.unwrap().1;
        older.resolution.motion = 2;
        older.resolution.index = 2;
        older.request.flags = 0x10;
        actor.animation.field_immediate = Some((existing_priority, older));
        // The second placement occurs before an animation Run retires +354.
        world.reset_native_field_placement(&mut FieldEz)?;
        let (priority, row) = world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .unwrap();
        assert_eq!(priority, if accepts { 10 } else { existing_priority });
        assert_eq!(
            (
                row.resolution.motion,
                row.resolution.index,
                row.request.flags
            ),
            if accepts { (1, 1, 6) } else { (2, 2, 0x10) }
        );
    }
    Ok(())
}
#[test]
fn field_placement_removes_root_travel_from_running_event_clip() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("hero creation refused"));
    };
    let actor = world
        .actors
        .get_mut(hero)
        .ok_or_else(|| io::Error::other("hero missing"))?;
    actor.anim.set_data_attached();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 1,
            behaviour: behaviour::REPLACE | behaviour::POSITION_DIFFER | behaviour::ROTATION_DIFFER,
            repeats: 0,
            ..AnimationRequest::default()
        })
        .map_err(|error| io::Error::other(format!("event clip refused: {error:?}")))?;
    assert_eq!(
        actor.anim.advance(0.0),
        TickState::Switch(SwitchArm::NothingRunning)
    );
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 120.0,
            ..ClipFacts::default()
        },
        0.0,
    )?;
    actor.anim.set_root_delta([1.0, 0.0, 3.0]);
    actor.animation.root_delta = [1.0, 0.0, 3.0];
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor.anim.set_animation(AnimationRequest {
        index: 3,
        slot: 1,
        repeats: -1,
        ..AnimationRequest::default()
    })?;

    world.reset_native_field_placement(&mut NoAssets)?;

    let actor = world
        .actors
        .get(hero)
        .ok_or_else(|| io::Error::other("hero missing after placement"))?;
    let running = actor
        .anim
        .running()
        .ok_or_else(|| io::Error::other("event clip was unexpectedly stopped"))?;
    assert_eq!(running.slot, 1);
    assert_eq!(running.behaviour & behaviour::POSITION_DIFFER, 0);
    assert_ne!(running.behaviour & behaviour::ROTATION_DIFFER, 0);
    assert_eq!(actor.anim.root_delta(), [0.0; 3]);
    assert_eq!(actor.animation.root_delta, [0.0; 3]);
    assert!((actor.animation.direct_motion_count != 0));
    assert_eq!(
        actor.anim.parked(),
        1,
        "arrival must evict queued outgoing walks"
    );
    let idle = actor
        .anim
        .next_parked()
        .ok_or_else(|| io::Error::other("arrival idle missing"))?;
    assert_eq!(
        (idle.slot, idle.index, idle.behaviour, idle.repeats),
        (0, 1, behaviour::REPLACE, 0)
    );
    assert_eq!(
        (
            idle.start_frame,
            idle.end_frame,
            idle.play_speed,
            idle.blend
        ),
        (0.0, 1.0, 1.0, 0.0)
    );
    Ok(())
}

#[test]
fn field_entry_refuses_missing_seed_before_creating_map_or_hero() {
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let mut world = World::new(build, PlaybackPolicy::default());
        let error = match world.enter_native_field(&mut NoAssets) {
            Err(error) => error,
            Ok(()) => panic!("invalid field entry must be refused"),
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(world.map.displayed.is_none());
        assert_eq!(world.actors.iter().count(), 0);
        let error = match world.enter_native_script_field(&mut NoAssets) {
            Err(error) => error,
            Ok(()) => panic!("invalid script field entry must be refused"),
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(world.map.displayed.is_none());
        assert_eq!(world.actors.iter().count(), 0);
    }
    let mut other_build = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let error = match other_build.enter_native_field(&mut NoAssets) {
        Err(error) => error,
        Ok(()) => panic!("unsupported field build must be refused"),
    };
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}
