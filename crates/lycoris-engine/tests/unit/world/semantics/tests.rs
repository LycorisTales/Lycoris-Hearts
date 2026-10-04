use super::*;

#[test]
fn script_owned_mutation_retains_create_and_sibling_effect_order() -> io::Result<()> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let actor = ActorRef {
        index: 0,
        number: 1,
        variant: 0,
    };
    let mutation = WorldMutation {
        effects: vec![
            Effect::Call(Call::CreateCharacter {
                number: 1,
                variant: 0,
                mask: 255,
            }),
            Effect::Write(FieldWrite {
                target: Target::Character(actor),
                offset: 10,
                value: FieldValue::Bit { bit: 0, set: true },
            }),
            Effect::Call(Call::StopAnimation { actor, sub: false }),
            Effect::Call(Call::SetNoRenderFlag {
                actor,
                value: false,
            }),
        ],
        ..WorldMutation::default()
    };
    assert!(World::should_own_script_mutation(&mutation));
    world.apply_mutation_with_scripts(
        &mut super::super::NoAssets,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 0,
        },
        0x20,
        mutation,
        &mut interpreter,
    )?;
    let id = world
        .actors
        .find(1, 0)
        .expect("create before lifecycle call must run");
    assert!(
        !world.actors.get(id).unwrap().render.no_render,
        "the effect after stop must run after the earlier field write"
    );
    assert_eq!(world.stats.actors_created, 1);
    Ok(())
}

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
fn command_30_duration_form_keeps_the_authored_frame_span() {
    let from = [0.0, 0.0, 0.0];
    let to = [0.0, 0.0, 90.0];
    let (frames, speed) = move_position_timing(from, to, 30, false);
    assert_eq!(frames, 30.0);
    assert_eq!(speed, 1.0);

    let mut rate = movement::VectorRate::set_param(frames, from, to, speed);
    assert!(rate.run(1.0));
    let value = rate.value();
    assert!((value[2] - 3.0).abs() <= 1.0e-5, "{value:?}");
}
#[test]
fn persistence_all_stops_only_with_an_attached_handler() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor");
    };
    let origin = RequestOrigin {
        tick: 2,
        slot: 0,
        mode: 0,
        script: 4,
    };
    let command = DecodedCommand {
        offset: 0x90,
        header: 0,
        opcode: 0x2c,
        argument: 0,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    let mut assets = super::super::NoAssets;
    world
        .actor_semantics_command_with_values(&mut assets, origin, &command, None)
        .unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    let error = world
        .actor_semantics_command_with_values(&mut assets, origin, &command, None)
        .unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .unwrap();
    assert_eq!(fault.finding, "AM17");
    assert_eq!(fault.offset, Some(0x90));
}

#[test]
fn resolved_option_unknown_refuses_before_effects_but_known_null_keeps_native_branch()
-> io::Result<()> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (8, 0);
    world.actors.create(7, 0, None, 0)?;
    world.actors.create(8, 0, None, 0)?;
    world.actors.create(9, 0, None, 0)?;
    let unknown = world.actors.find(7, 0).unwrap();
    let disabled = world.actors.find(9, 0).unwrap();
    let actor = world.actors.get_mut(unknown).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.setting_option_class();
    actor.render.no_render = true;
    actor.halt_mask = 255;
    actor.head_look.flags |= crate::head_look::flags::IK_ENABLED;
    assert!(!actor.option_present && !actor.option_qualified);
    let actor = world.actors.get_mut(disabled).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.attributes = Some(crate::actors::AttributeFacts::default());
    actor.setting_option_class();
    assert!(!actor.option_present && actor.option_qualified);
    let origin = RequestOrigin {
        tick: 7,
        slot: 3,
        mode: 14,
        script: 21,
    };
    let cases = [
        (0x33, 5, vec![7, 4 << 8]),
        (0x34, 1, vec![7, 0x020100, 0x030405]),
        (0x2d, 1, vec![7, 0x200]),
    ];
    let mut assets = super::super::NoAssets;
    for (opcode, argument, operands) in cases {
        let command = DecodedCommand {
            offset: 0x84,
            header: 0,
            opcode,
            argument,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        };
        let before = world.seeded_digest("option class boundary".to_owned());
        // Exercise both public dispatch and the interpreter-owned validator.
        let mutation = world.decode_actor_mutation(&command, None).unwrap();
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(17),
        );
        for scripts in [false, true] {
            let error = if scripts {
                world
                    .apply_actor_mutation_with_scripts(
                        &mut assets,
                        origin,
                        &command,
                        mutation.clone(),
                        &mut interpreter,
                    )
                    .unwrap_err()
            } else {
                world
                    .actor_semantics_command_with_values(&mut assets, origin, &command, None)
                    .unwrap_err()
            };
            let fault = error
                .get_ref()
                .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                .expect("unknown source class remains a named accuracy refusal");
            assert_eq!(fault.finding, "AM02");
            assert_eq!(
                (fault.opcode, fault.offset, fault.slot, fault.script),
                (Some(opcode), Some(0x84), Some(3), Some(21))
            );
            assert!(fault.form.contains("Option presence"));
            assert_eq!(
                world.seeded_digest("option class boundary".to_owned()),
                before
            );
            assert!(
                world.actors.get(unknown).unwrap().head_look.flags
                    & crate::head_look::flags::IK_ENABLED
                    != 0
            );
        }
        // Both fresh known-null and a qualified disabled RCAD retain the
        // decoder's native return; no global AttachData/source refusal.
        for number in [8, 9] {
            let mut known = command.clone();
            known.operands[0] = number;
            world.actor_semantics_command_with_values(&mut assets, origin, &known, None)?;
        }
    }
    let rotate = DecodedCommand {
        offset: 0x88,
        header: 0,
        opcode: 0x2d,
        argument: 1,
        operand_count: 2,
        keep_going: false,
        operands: vec![7, 0],
    };
    world.actor_semantics_command_with_values(&mut assets, origin, &rotate, None)?;
    assert!(!world.actors.get(unknown).unwrap().option_qualified);
    // A previously owned nonnull pointer remains usable when a later
    // attribute lookup is unanswered; that lookup does not destroy the row.
    world.actors.get_mut(unknown).unwrap().option_present = true;
    let retained = DecodedCommand {
        opcode: 0x33,
        argument: 5,
        operands: vec![7, 4 << 8],
        ..rotate
    };
    world.actor_semantics_command_with_values(&mut assets, origin, &retained, None)?;
    assert_eq!(
        world.actors.get(unknown).unwrap().head_look.eye.move_type(),
        3
    );
    Ok(())
}

#[test]
fn repeated_stateful_eye_call_runs_inline_without_coalescing() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    world.actors.create(7, 0, None, 0).unwrap();
    // This dispatch fixture declares the live native Option row its Eye
    // commands address. InitParam/Create alone leaves that row absent.
    let actor = world.actors.iter_mut().next().unwrap();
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
    let manual_type = DecodedCommand {
        offset: 0x80,
        header: 0,
        opcode: 0x33,
        argument: 4,
        operand_count: 1,
        keep_going: false,
        operands: vec![4 << 8],
    };
    let mut assets = super::super::NoAssets;
    world
        .actor_semantics_command_with_values(&mut assets, origin, &manual_type, None)
        .unwrap();
    world
        .actor_semantics_command_with_values(&mut assets, origin, &manual_type, None)
        .unwrap();
    let eye = &world.actors.iter().next().unwrap().head_look.eye;
    assert_eq!((eye.move_type(), eye.saved_move_type()), (3, 3));
    let native_noop = DecodedCommand {
        operands: vec![6 << 8],
        ..manual_type
    };
    world
        .actor_semantics_command_with_values(&mut assets, origin, &native_noop, None)
        .unwrap();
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
fn eye_binding_comes_from_model_attach_without_a_command() -> io::Result<()> {
    struct EyeAssets;
    impl super::super::EventAssets for EyeAssets {
        fn look_facts_for(
            &mut self,
            _disk: lycoris_core::DiskIndex,
            selector: Option<u8>,
        ) -> io::Result<Option<super::super::LookFacts>> {
            Ok(Some(super::super::LookFacts {
                attributes: crate::head_look::LookAttributes {
                    joints: 0,
                    weights: [0.0; crate::head_look::MAX_JOINTS],
                    axis_z: false,
                    limits: crate::head_look::LookLimits {
                        pitch_min: 0.0,
                        pitch_max: 0.0,
                        yaw: 0.0,
                    },
                },
                eye_enabled: selector != Some(43),
                default_rotation_speed: None,
                movement_angle_limit: None,
                interaction_bounds: None,
                landscape_follow: false,
                collision_attribute: 0,
                bustup: None,
            }))
        }
        fn actor_colour_layout(
            &mut self,
            _disk: lycoris_core::DiskIndex,
            _selector: Option<u8>,
        ) -> io::Result<Option<std::sync::Arc<crate::animation_colour::ColourModelLayout>>>
        {
            use crate::animation_colour::{
                ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId,
            };
            let nodes = [b"Root".as_slice(), b"MorphObject", b"MorphObject"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| {
                    let mut raw = [0; 16];
                    raw[..name.len()].copy_from_slice(name);
                    let object = ColourObjectId {
                        tree_offset: 0x100,
                        node: index,
                    };
                    ColourModelNode {
                        source_node_type: 1,
                        source_group_shadow_volume: false,
                        render_flags: 0,
                        name_hash: 0,
                        name: raw,
                        object,
                        destination: ColourDestination::Mesh(object),
                    }
                })
                .collect();
            Ok(Some(std::sync::Arc::new(ColourModelLayout { nodes })))
        }
        fn actor_node_tree(
            &mut self,
            _disk: lycoris_core::DiskIndex,
            _selector: Option<u8>,
        ) -> io::Result<Option<std::sync::Arc<crate::particles::tree::Hierarchy>>> {
            let mut names = vec![[0; 16]; 3];
            names[0][..4].copy_from_slice(b"Root");
            names[1][..11].copy_from_slice(b"MorphObject");
            names[2][..11].copy_from_slice(b"MorphObject");
            let channels = crate::dynamics::NodeChannels {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                pivot: crate::dynamics::IDENTITY,
                runtime_root: false,
            };
            Ok(Some(std::sync::Arc::new((
                names,
                vec![channels; 3],
                vec![None; 3],
                vec![0; 3],
            ))))
        }
    }
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let file = crate::placement::character_file(7, lycoris_core::GameBuild::Usa);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, file, 0)? else {
        panic!("expected created actor");
    };
    let mut assets = EyeAssets;
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.install_package_facts(&mut assets, id)?;
    let eye = &world.actors.get(id).unwrap().head_look.eye;
    assert_eq!(
        world.actors.get(id).unwrap().face,
        crate::actors::FaceState::default()
    );
    assert!(eye.binding_initialized && eye.enabled && eye.bound);
    assert_eq!((eye.model_morph_node, eye.bound_node), (Some(1), Some(1)));
    assert_eq!(
        eye.model_morph_object,
        Some(crate::animation_colour::ColourObjectId {
            tree_offset: 0x100,
            node: 1
        })
    );

    world.eye_control_stage(None)?;
    assert_eq!(
        world.actors.get(id).unwrap().eye_uv_output,
        Some(crate::head_look::eye::EyeUvOutput {
            object: crate::animation_colour::ColourObjectId {
                tree_offset: 0x100,
                node: 1,
            },
            pair: [0.0, 0.0],
        })
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .head_look
        .eye
        .set_eye_move_type(3);
    world.install_package_facts(&mut assets, id)?;
    assert_eq!(
        world.actors.get(id).unwrap().head_look.eye.move_type(),
        3,
        "cached fact refresh does not Clear the live eye"
    );
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.invalidate_model_facts();
        actor.reset_model_face();
        actor.modelling_selector = Some(43);
    }
    world.install_package_facts(&mut assets, id)?;
    let eye = &world.actors.get(id).unwrap().head_look.eye;
    assert!(eye.binding_initialized);
    assert!(!eye.enabled && !eye.bound);
    assert_eq!((eye.model_morph_node, eye.bound_node), (Some(1), None));
    assert_eq!(
        eye.move_type(),
        0,
        "replacement AttachModeling clears the eye"
    );
    Ok(())
}

#[test]
fn special_move_preserves_missing_actor_and_busy_refusal() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let origin = RequestOrigin {
        tick: 3,
        slot: 1,
        mode: 0,
        script: 9,
    };
    let vibration = DecodedCommand {
        offset: 0x58,
        header: 0,
        opcode: 0x2a,
        argument: 0x20,
        operand_count: 8,
        keep_going: false,
        operands: vec![0x100, 1, 0, 0, 0, 0, 0, 0],
    };
    let mut assets = super::super::NoAssets;
    world
        .actor_semantics_command_with_values(&mut assets, origin, &vibration, None)
        .unwrap();
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor")
    };
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()
        .unwrap();
    world
        .actor_semantics_command_with_values(&mut assets, origin, &vibration, None)
        .unwrap();
    assert_eq!(
        world.actors.get(id).unwrap().movement.state(),
        movement::move_state::VIBRATION
    );

    world
        .actor_semantics_command_with_values(&mut assets, origin, &vibration, None)
        .unwrap();
    assert_eq!(
        world.actors.get(id).unwrap().movement.state(),
        movement::move_state::VIBRATION
    );

    // Mode 1's table entry is an unconditional native return.
    let native_noop = DecodedCommand {
        argument: 0x10,
        operands: vec![],
        operand_count: 0,
        ..vibration
    };
    world
        .actor_semantics_command_with_values(&mut assets, origin, &native_noop, None)
        .unwrap();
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
    assert_eq!(retained.inertia.to_f32(), [1.0, 0.0, 3.0, 1.0]);
    assert_eq!(retained.flags & 8, 8, "bit1 arms inertia");
    assert_eq!(retained.section, 0);
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
}

#[test]
fn command_24_speed_from_differ_respects_native_target_gate() {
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
