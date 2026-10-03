use super::*;

fn create(store: &mut ActorStore, number: u32) -> io::Result<ActorId> {
    match store.create(number, 0, None, 0)? {
        CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!("create: {other:?}"))),
    }
}

#[test]
fn compatibility_storage_does_not_create_native_move_collision_or_option() -> io::Result<()> {
    let mut store = ActorStore::new();
    let id = create(&mut store, 1)?;
    let actor = store.get_mut(id).unwrap();
    actor
        .movement
        .catch_camera_position(crate::movement::catch_camera_params([1.0; 4]));
    actor.floor.attribute = 2;
    assert!(actor.fall.is_none());
    assert!(!actor.collision_present);
    assert!(!actor.option_present);
    assert!(
        actor.option_qualified,
        "InitParam has a known null Option row"
    );
    assert_eq!(actor.fall_flags_0c(), 0);
    Ok(())
}

#[test]
fn mask1_construction_and_setting_distinguish_unknown_disabled_and_existing_option()
-> io::Result<()> {
    let mut store = ActorStore::new();
    let id = create(&mut store, 1)?;
    let actor = store.get_mut(id).unwrap();
    actor.floor.climb_limit = 7.0;
    actor.attach_move_collision_classes().unwrap();
    assert_eq!(actor.fall, Some(FallController::fresh()));
    assert!(actor.collision_present);
    assert_eq!(actor.floor.climb_limit, 100.0);
    assert_eq!(
        actor.floor.last_height.to_bits(),
        crate::movement::FOLLOW_OFF_HEIGHT.to_bits()
    );
    actor.setting_option_class();
    assert!(!actor.option_present && !actor.option_qualified);
    assert!(
        !actor.render.differential_motion,
        "unanswered RCAD is not Setting proof"
    );
    actor.attributes = Some(AttributeFacts {
        option_class: false,
        ..Default::default()
    });
    actor.setting_option_class();
    assert!(!actor.option_present && actor.option_qualified);
    assert!(actor.render.differential_motion);
    actor.attributes.as_mut().unwrap().option_class = true;
    actor.setting_option_class();
    assert!(actor.option_present && actor.option_qualified);
    actor.attributes.as_mut().unwrap().option_class = false;
    actor.setting_option_class();
    assert!(
        actor.option_present,
        "the disabled Setting arm never releases an existing row"
    );
    Ok(())
}

#[test]
fn mask1_destructor_preserves_speed_climb_inhibition_and_other_character_bits() -> io::Result<()> {
    let mut store = ActorStore::new();
    let id = create(&mut store, 1)?;
    let actor = store.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.fall_character_bits = 0x421;
    actor.kick_contact = true;
    actor.event_leave_hold = true;
    actor.reaction_disabled = true;
    actor.option_present = true;
    actor.floor.climb_limit = 0.0;
    actor.animation.motion_speed.fall = 0.75;
    actor.animation.motion_speed.restore = 0.5;
    actor.animation.motion_speed.applied = true;
    let speed = actor.animation.motion_speed;
    actor.detach_move_collision_option_classes().unwrap();
    assert!(actor.fall.is_none());
    assert!(!actor.collision_present && !actor.option_present && actor.option_qualified);
    assert_eq!(actor.fall_flags_0c(), 0x41c);
    assert_eq!(
        actor.floor.climb_limit, 0.0,
        "destructor does not ChangeSection(0)"
    );
    assert_eq!(actor.animation.motion_speed, speed);
    Ok(())
}

#[test]
fn clone_class_callbacks_require_source_rows_and_never_copy_option_or_fall_history()
-> io::Result<()> {
    for present in [false, true] {
        let mut store = ActorStore::new();
        let source = create(&mut store, 1)?;
        let actor = store.get_mut(source).unwrap();
        actor.data_attached = true;
        if present {
            actor.attach_move_collision_classes().unwrap();
        }
        actor.attributes = Some(AttributeFacts {
            option_class: true,
            ..Default::default()
        });
        actor.setting_option_class();
        actor.fall_character_bits = 0x421;
        if let Some(fall) = actor.fall.as_mut() {
            fall.clock_bits = 7.5f32.to_bits();
            fall.section = 5;
            fall.set_selector(9);
        }
        actor.floor.climb_limit = 3.0;
        let CloneOutcome::Created(clone) = store.create_clone(source, 0, 0x4000_00f0, 1)? else {
            return Err(io::Error::other("clone refused"));
        };
        let child = store.get(clone).unwrap();
        assert_eq!(child.fall, present.then(FallController::fresh));
        assert_eq!(child.collision_present, present);
        if present {
            assert_eq!(child.floor.climb_limit, 100.0);
        }
        assert!(!child.option_present && child.option_qualified);
        assert_eq!(child.fall_character_bits, 0);
        assert_eq!(store.get(source).unwrap().fall_character_bits, 0x421);
        assert!(store.get(source).unwrap().option_present);
    }
    Ok(())
}

#[test]
fn hidden_clock_selector_and_option_qualification_enter_world_digest_and_checkpoint()
-> io::Result<()> {
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Usa, Default::default());
    let id = create(&mut world.actors, 1)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()
        .unwrap();
    let saved = crate::checkpoint::WorldState::capture(&world);
    let pose = world.actors.get(id).unwrap().placement;
    let digest = world.seeded_digest("identical visible publication".to_owned());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .clock_bits = (-0.0f32).to_bits();
    let clock_digest = world.seeded_digest("identical visible publication".to_owned());
    assert_ne!(
        clock_digest, digest,
        "raw signed-zero clock future must be retained"
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .set_selector(3);
    let selector_digest = world.seeded_digest("identical visible publication".to_owned());
    assert_ne!(
        selector_digest, clock_digest,
        "selector aliases the raw inertia W lane"
    );
    world.actors.get_mut(id).unwrap().option_qualified = false;
    assert_ne!(
        world.seeded_digest("identical visible publication".to_owned()),
        selector_digest
    );
    assert_eq!(world.actors.get(id).unwrap().placement, pose);
    saved.restore(&mut world)?;
    assert_eq!(
        world.seeded_digest("identical visible publication".to_owned()),
        digest
    );
    assert_eq!(
        world.actors.get(id).unwrap().fall,
        Some(FallController::fresh())
    );
    assert!(world.actors.get(id).unwrap().option_qualified);
    Ok(())
}

#[test]
fn handler_frame_and_prior_collision_quads_are_hidden_checkpoint_futures() -> io::Result<()> {
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Usa, Default::default());
    let id = create(&mut world.actors, 1)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()
        .unwrap();
    let saved = crate::checkpoint::WorldState::capture(&world);
    let pose = world.actors.get(id).unwrap().placement;
    let digest = world.seeded_digest("same published pose".into());
    for future in 0..3 {
        saved.restore(&mut world)?;
        let actor = world.actors.get_mut(id).unwrap();
        match future {
            0 => actor.animation.root_delta_native_frame = true,
            1 => actor.floor.previous_velocity[0] = -0.0,
            2 => actor.floor.previous_posture[1] = -0.0,
            _ => unreachable!(),
        }
        assert_eq!(world.actors.get(id).unwrap().placement, pose);
        assert_ne!(
            world.seeded_digest("same published pose".into()),
            digest,
            "hidden frame/quaternion future {future}"
        );
        let changed = crate::checkpoint::WorldState::capture(&world);
        let changed_digest = world.seeded_digest("same published pose".into());
        saved.restore(&mut world)?;
        assert_eq!(world.seeded_digest("same published pose".into()), digest);
        changed.restore(&mut world)?;
        assert_eq!(
            world.seeded_digest("same published pose".into()),
            changed_digest
        );
    }
    Ok(())
}

#[test]
fn immediate_motion_group_retains_live_slot_priority_and_full_digest_future() -> io::Result<()> {
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Usa, Default::default());
    let id = create(&mut world.actors, 1)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.animation_sets[3] = Some(0x401);
    actor.animation.motion_active_slot = 3;
    let request = crate::fall_control::MotionGroupRequest {
        motion: 3,
        group: 2,
        priority: 8,
        speed: 0.75,
        flags: 0x16,
    };
    assert!(
        world
            .animation
            .queue_motion_group(&mut world.actors, id, request)?
    );
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.motion_active_slot, 3);
    assert!(
        actor.anim.running().is_none(),
        "producer queues a row before the Main consumer"
    );
    let (priority, row) = actor.animation.field_immediate.unwrap();
    assert_eq!(priority, 8);
    assert_eq!(
        (
            row.resolution.slot,
            row.resolution.motion,
            row.resolution.group
        ),
        (3, 3, 2)
    );
    assert_eq!(row.resolution.index, 63);
    assert_eq!(row.request.flags, 0x16);
    assert_eq!(row.request.play_speed, 0.75);
    assert!(!world.animation.queue_motion_group(
        &mut world.actors,
        id,
        crate::fall_control::MotionGroupRequest {
            priority: 7,
            motion: 1,
            ..request
        }
    )?);
    assert_eq!(
        world.actors.get(id).unwrap().animation.field_immediate,
        Some((priority, row))
    );
    let saved = crate::checkpoint::WorldState::capture(&world);
    let pose = world.actors.get(id).unwrap().placement;
    let digest = world.seeded_digest("same unconsumed row pose".into());
    for future in 0..8 {
        saved.restore(&mut world)?;
        let animation = &mut world.actors.get_mut(id).unwrap().animation;
        if future == 0 {
            animation.motion_active_slot = 2;
        } else {
            let (priority, row) = animation.field_immediate.as_mut().unwrap();
            match future {
                1 => *priority = 9,
                2 => row.resolution.group = 3,
                3 => row.resolution.motion = 4,
                4 => row.request.flags ^= 1,
                5 => row.request.play_speed = -0.0,
                6 => row.request.pending_blend = Some(-0.0),
                7 => row.pending_blend = Some(-0.0),
                _ => unreachable!(),
            }
        }
        assert_eq!(world.actors.get(id).unwrap().placement, pose);
        assert_ne!(
            world.seeded_digest("same unconsumed row pose".into()),
            digest,
            "immediate row future {future}"
        );
        saved.restore(&mut world)?;
        assert_eq!(
            world.seeded_digest("same unconsumed row pose".into()),
            digest
        );
        assert_eq!(
            world.actors.get(id).unwrap().animation.field_immediate,
            Some((priority, row))
        );
    }
    Ok(())
}

#[test]
fn collision_allocation_generation_enters_checkpoint_digest_and_refuses_overflow() -> io::Result<()>
{
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Usa, Default::default());
    let id = create(&mut world.actors, 1)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()?;
    let saved = crate::checkpoint::WorldState::capture(&world);
    let original = world.seeded_digest("native collision allocation".into());
    let generation = world.actors.get(id).unwrap().collision_generation;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()?;
    assert_ne!(
        world.seeded_digest("native collision allocation".into()),
        original
    );
    saved.restore(&mut world)?;
    assert_eq!(
        world.actors.get(id).unwrap().collision_generation,
        generation
    );
    assert_eq!(
        world.seeded_digest("native collision allocation".into()),
        original
    );
    let actor = world.actors.get_mut(id).unwrap();
    actor.collision_generation = u32::MAX;
    let before = actor.clone();
    assert!(actor.attach_move_collision_classes().is_err());
    assert!(actor.detach_move_collision_option_classes().is_err());
    assert_eq!(actor.collision_generation, u32::MAX);
    assert_eq!(actor.fall, before.fall);
    assert_eq!(actor.floor, before.floor);
    assert_eq!(actor.collision_present, before.collision_present);
    Ok(())
}
