use super::*;

/// Map 740 script 23 uses the ordinary `control=4` form for its approach
/// to stand 136. At an 80-unit distance the first Run advances four units;
/// treating 4 as the span and distance/4 as the rate teleports to the stand.
#[test]
fn command_30_distance_rate_advances_at_the_authored_units_per_frame() {
    let from = [0.0, 0.0, 0.0];
    let to = [0.0, 0.0, 80.0];
    let (frames, speed) = move_position_timing(from, to, 4, true);
    assert_eq!(frames, 20.0);
    assert_eq!(speed, 1.0);

    let mut rate = movement::VectorRate::set_param(frames, from, to, speed);
    assert!(rate.run(1.0));
    assert_eq!(rate.value(), [0.0, 0.0, 4.0]);
}

#[test]
fn eye_command_33_preserves_selector_and_manual_call_order() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.attributes = Some(crate::actors::AttributeFacts {
        option_class: true,
        ..Default::default()
    });
    actor.setting_option_class();
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 0,
        script: 3,
    };
    let mode = |selector: u32| DecodedCommand {
        offset: 0x80,
        header: 0,
        opcode: 0x33,
        argument: 4,
        operand_count: 1,
        keep_going: false,
        operands: vec![selector << 8],
    };
    let manual = DecodedCommand {
        operand_count: 2,
        operands: vec![(3 << 8) | (20 << 16) | (246 << 24), 10.0f32.to_bits()],
        ..mode(3)
    };
    let mut assets = super::super::NoAssets;
    let mut send = |world: &mut World, command: &DecodedCommand| {
        world
            .actor_semantics_command_with_values(&mut assets, origin, command, None)
            .unwrap();
    };
    send(&mut world, &mode(2));
    send(&mut world, &mode(4));
    assert_eq!(
        (
            world.actors.get(id).unwrap().head_look.eye.move_type(),
            world
                .actors
                .get(id)
                .unwrap()
                .head_look
                .eye
                .saved_move_type()
        ),
        (3, 2)
    );
    send(&mut world, &mode(5));
    assert_eq!(
        world.actors.get(id).unwrap().head_look.eye.move_type(),
        2,
        "same-tick 3 then 4 restores the saved type"
    );
    send(&mut world, &manual);
    assert_eq!(world.actors.get(id).unwrap().head_look.eye.move_type(), 0);
    send(&mut world, &mode(1));
    assert_eq!(
        world.actors.get(id).unwrap().head_look.eye.move_type(),
        1,
        "manual then mode leaves the mode active"
    );
    send(&mut world, &mode(2));
    send(&mut world, &manual);
    let eye = &world.actors.get(id).unwrap().head_look.eye;
    assert_eq!(eye.move_type(), 0, "mode then manual leaves manual active");
    assert_eq!(eye.goal, [1.2, -0.3]);
}

#[test]
fn fall_call_gates_actual_move_presence_and_executes_inertia_once() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor")
    };
    let origin = RequestOrigin {
        tick: 4,
        slot: 0,
        mode: 0,
        script: 2,
    };
    let fall = DecodedCommand {
        offset: 0x68,
        header: 0,
        opcode: 0x2a,
        argument: 0x70,
        operand_count: 4,
        keep_going: false,
        operands: vec![2, 1.0f32.to_bits(), 0, 3.0f32.to_bits()],
    };
    let mut assets = super::super::NoAssets;
    world
        .actor_semantics_command_with_values(&mut assets, origin, &fall, None)
        .unwrap();
    assert!(
        world.actors.get(id).unwrap().fall.is_none(),
        "compatibility movement storage cannot admit a native Move call"
    );
    let actor = world.actors.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    actor.attributes = Some(crate::actors::AttributeFacts {
        option_class: false,
        ..Default::default()
    });
    actor.setting_option_class();
    world
        .actor_semantics_command_with_values(&mut assets, origin, &fall, None)
        .unwrap();
    let retained = world.actors.get(id).unwrap().fall.as_ref().unwrap();
    // The vector inertia move scales by the fast sin/cos of the posture's
    // Euler angles: its cos 0 is 0x3F80001E, not 1.0.
    let cos0 = f32::from_bits(0x3f80_001e);
    assert_eq!(
        retained.inertia.to_f32(),
        [cos0, 0.0, crate::camera_runtime::r5900::mul(3.0, cos0), 1.0]
    );
    assert_eq!(retained.flags & 8, 8, "bit1 arms inertia");
    assert_eq!(retained.section, 0);
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
}

#[test]
fn command_24_speed_from_differ_respects_the_target_gate() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 1,
    };
    let main_speed = DecodedCommand {
        offset: 0x44,
        header: 0x24,
        opcode: 0x24,
        argument: 0,
        operand_count: 3,
        keep_going: false,
        operands: vec![6, 0x3f80_0000, 0x4000_0000],
    };
    let mut assets = super::super::NoAssets;

    world
        .actor_semantics_command_with_values(&mut assets, origin, &main_speed, None)
        .unwrap();
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        unreachable!()
    };
    world
        .actor_semantics_command_with_values(&mut assets, origin, &main_speed, None)
        .unwrap();
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation_speed_from_differ
            .rate,
        1.0
    );

    let sub_speed = DecodedCommand {
        argument: 0x40,
        header: 0x0040_0024,
        operand_count: 2,
        operands: vec![1, 0x3f80_0000],
        ..main_speed.clone()
    };
    world
        .actor_semantics_command_with_values(&mut assets, origin, &sub_speed, None)
        .unwrap();
}

/// The position code 30..38 lookup zeroes its point first. A code 1 source
/// character that is not live returns with the point still zero, and command
/// 0x30 places the character there regardless.
#[test]
fn command_30_missing_source_character_places_at_the_origin() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor");
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_local_position(crate::placement::Vector3::new(10.0, 20.0, 30.0));
    let command = DecodedCommand {
        offset: 0x80,
        header: 0,
        opcode: 0x30,
        // Code 1 (bits 5..7), no node name, no offset.
        argument: 0x20,
        operand_count: 2,
        keep_going: false,
        operands: vec![0, 99],
    };
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 0,
        script: 3,
    };
    world
        .actor_semantics_command_with_values(&mut super::super::NoAssets, origin, &command, None)
        .unwrap();
    assert_eq!(
        world.actors.get(id).unwrap().local_position().as_array(),
        [0.0; 3]
    );
}

#[test]
fn field_hero_uses_only_the_base_variant_and_its_linked_loads() -> io::Result<()> {
    struct Shared;
    impl EventAssets for Shared {
        fn character_file_source_owned(&self) -> bool {
            true
        }
    }
    let mut world = World::new(lycoris_core::GameBuild::Debug, Default::default());
    world.policy.current_character = 7;
    world.actors.create(7, 3, None, 0)?;
    let alternate = world.actors.find(7, 3).unwrap();
    world.request_field_hero(&mut crate::world::NoAssets)?;
    let hero = world.actors.find(7, 0).unwrap();
    assert_eq!(world.actors.get(alternate).unwrap().animation_slot(0), None);
    assert_eq!(
        world.actors.get(hero).unwrap().animation_slot(0),
        Some(0x401)
    );
    world.actors.get_mut(alternate).unwrap().shared_model_load = Some(1);
    let base = world.actors.get_mut(hero).unwrap();
    base.data_attached = true;
    base.option_present = true;
    base.face.face_number = Some(6);
    base.model_load = crate::actors::ModelLoadState::Idle;
    base.shared_model_load = Some(4);
    assert!(!world.finish_field_hero(&mut Shared)?);
    world.actors.get_mut(hero).unwrap().shared_model_load = Some(0);
    world.actors.create(317, 7 << 8, None, 0)?;
    let linked = world.actors.find(317, 0).unwrap();
    world.actors.get_mut(linked).unwrap().shared_model_load = Some(4);
    assert!(!world.finish_field_hero(&mut Shared)?);
    world.actors.get_mut(linked).unwrap().shared_model_load = Some(0);
    assert!(world.finish_field_hero(&mut Shared)?);
    let base = world.actors.get(hero).unwrap();
    assert!(base.render.differential_motion && base.render.hierarchy_transform);
    assert_eq!(base.face.face_number, Some(0));
    assert_eq!(base.face.blink, Some(0));
    assert_eq!(base.face.mouth, Some((0, 255, 255)));
    Ok(())
}

#[test]
fn forced_creation_reuses_zero_when_the_selected_variant_wraps() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Debug, Default::default());
    for variant in std::iter::once(0).chain(199..=255) {
        world.actors.create(7, variant, None, 0)?;
    }
    let base = world.actors.find(7, 0).unwrap();
    let command = DecodedCommand {
        offset: 0,
        header: 0x410220,
        opcode: 0x20,
        argument: 0x41,
        operand_count: 2,
        keep_going: false,
        operands: vec![(199 << 16) | 7, 0],
    };
    let origin = RequestOrigin {
        tick: 1,
        mode: 0,
        script: 1,
        slot: 0,
    };
    world.actor_semantics_command_with_values(
        &mut crate::world::NoAssets,
        origin,
        &command,
        None,
    )?;
    assert_eq!(world.actors.find(7, 0), Some(base));
    assert_eq!(world.actors.find(7, 1), None);
    assert_eq!(world.actors.iter().count(), 58);
    assert_eq!(world.pending_event_value_17, Some(7));
    Ok(())
}
