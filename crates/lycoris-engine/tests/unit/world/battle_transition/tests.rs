use super::*;
fn command(opcode: u8, argument: u8) -> DecodedCommand {
    DecodedCommand {
        offset: 12,
        header: u32::from(opcode) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    }
}

fn return_owner_world() -> io::Result<World> {
    let seed = crate::game_state::SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "authored-battle-field-return".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.install_session_seed(seed.ready().unwrap().clone());
    world.application.installed = true;
    world.map.displayed = Some(241);
    world.battle.runtime = Some(crate::combat::runtime::BattleRuntime::new(
        BattleSetup::default(),
        true,
    ));
    Ok(world)
}

fn mode_request(mode: u8) -> crate::commands::request::EngineRequest {
    crate::commands::request::EngineRequest::ScriptSystem(
        crate::commands::request::ScriptSystemCommand {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 1,
                script: 1,
            },
            command: command(0x0a, mode),
        },
    )
}

#[test]
fn authored_mode_one_battle_return_reaches_strict_owner_and_rejects_a_pending_scene()
-> io::Result<()> {
    let mut world = return_owner_world()?;
    world.application.flags_176 = 0x78;
    world.game_mode.stage = 4;
    world.execute(&mut super::super::NoAssets, mode_request(0x81))?;
    assert_eq!(world.battle.scene_mode, 1);
    assert_eq!(world.game_mode.stage, 0);
    assert_eq!(world.application.flags_176, 0x58);
    assert_eq!(world.field_transition_flags, [(0, true)]);
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(0));
    assert!(world.accuracy_fault.is_none());
    assert!(world.diagnostics.is_empty());
    // ChangeGameMode2C2E64 returns -1 without replacing the pending request.
    world.execute(&mut super::super::NoAssets, mode_request(1))?;
    assert_eq!(world.battle.scene_mode, 1);
    assert_eq!(world.field_transition_flags, [(0, true), (0, false)]);
    assert!(!world.session_seed.as_ref().unwrap().state.flags.get(0));
    Ok(())
}

#[test]
fn authored_field_return_preserves_native_rejection_order_and_unknown_boundary() -> io::Result<()> {
    let mut world = return_owner_world()?;
    world.battle.scene_mode = 3;
    world.map.displayed = None;
    world.execute(&mut super::super::NoAssets, mode_request(1))?;
    assert_eq!(world.battle.scene_mode, 3);
    assert_eq!(world.field_transition_flags, [(0, false)]);
    assert!(world.accuracy_fault.is_none());
    // Only after the pending-scene gate succeeds does native read BG+14E8.
    world.battle.scene_mode = 0;
    world.execute(&mut super::super::NoAssets, mode_request(1))?;
    assert!(
        world
            .accuracy_fault
            .as_ref()
            .is_some_and(|fault| fault.finding == "FL02")
    );
    assert_eq!(world.battle.scene_mode, 0);
    assert_eq!(world.field_transition_flags, [(0, false)]);

    let mut world = return_owner_world()?;
    world.application.flags_174 = 0x08;
    world.execute(&mut super::super::NoAssets, mode_request(1))?;
    assert_eq!(world.battle.scene_mode, 0);
    assert_eq!(world.application.flags_174, 0x08);
    assert_eq!(world.field_transition_flags, [(0, false)]);
    assert!(world.accuracy_fault.is_none());

    let mut world = return_owner_world()?;
    let transition = super::super::MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 241,
        started_tick: 1,
        fade_frames: 60,
        state: 2,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    };
    world.map.transition = Some(transition);
    world.execute(&mut super::super::NoAssets, mode_request(1))?;
    assert_eq!(world.battle.scene_mode, 0);
    assert_eq!(world.map.transition, Some(transition));
    assert_eq!(world.field_transition_flags, [(0, false)]);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn authored_game_over_mode_five_reaches_qualified_reset_owner() -> io::Result<()> {
    let mut world = return_owner_world()?;
    world
        .global_visual
        .install_persistence_main_loop(super::super::global_visual::ORDINARY_USA_PERSISTENCE)?;
    world.execute(&mut super::super::NoAssets, mode_request(5))?;
    assert_eq!(world.game_mode.pending, 5);
    assert_eq!(world.field_transition_flags, [(0, true)]);
    assert!(world.accuracy_fault.is_none());
    assert!(world.diagnostics.is_empty());
    // Deferring the catalogue never fabricates the missing native owner.
    let mut missing = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    missing.execute(&mut super::super::NoAssets, mode_request(5))?;
    assert!(
        missing
            .accuracy_fault
            .as_ref()
            .is_some_and(|fault| fault.finding == "SC03")
    );
    assert_eq!(missing.game_mode.pending, 0);
    Ok(())
}
#[test]
fn ordinary_startup_reset_qualifies_globals_until_command16_or_battle() {
    let mut state = BattleTransition::default();
    assert_eq!(state.script_system_parameter_5(), None);
    assert_eq!(state.script_condition_finish_word(), None);
    state.native_reset_parameter_ready = true;
    assert_eq!(state.script_system_parameter_5(), Some(1));
    assert_eq!(state.script_condition_finish_word(), Some(0));
    let mut setup = command(0x16, 0);
    setup.operands = vec![0, 0, 0, 0, 0, 0];
    state
        .preparation
        .decoded
        .configure(BattleSettings::decode(&setup, -1).unwrap());
    state.preparation.configuration = Some(BattlePreparationCommand {
        command: setup,
        character: 1,
        variant: 0,
    });
    assert_eq!(state.script_system_parameter_5(), Some(0));
    assert_eq!(state.script_condition_finish_word(), Some(0));
    state.last_request = Some(BattleRequest {
        sequence: 1,
        origin: RequestOrigin {
            tick: 1,
            slot: 0,
            mode: 3,
            script: 0,
        },
        character: 1,
        variant: 0,
        alternate: false,
        preparation: state.preparation.clone(),
        result: BattleTransitionResult::Unavailable,
    });
    assert_eq!(state.script_system_parameter_5(), None);
    assert_eq!(state.script_condition_finish_word(), None);
}
#[test]
fn preparation_starts_native_combat_only_after_an_accepted_request() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    world.slot_defaults = (22, 0);
    let mut setup = command(0x16, 0);
    setup.operands = vec![0, 0, 9, 0, 0, 0, 0];
    world.prepare_battle_transition(&setup, None).unwrap();
    let mut participant = command(0x17, 0);
    participant.operands = vec![0, 0, 0];
    world.prepare_battle_transition(&participant, None).unwrap();
    assert!(world.battle_transition.last_request.is_none());
    let origin = RequestOrigin {
        tick: 40,
        slot: 4,
        mode: 12,
        script: 0,
    };
    assert!(!world.apply_battle_transition(origin, &command(0x0a, 3)));
    let mut flags = crate::flags::EventFlags::from_words([0; 256]);
    world.capture_reaction_battle_flags(22, 0, &flags);
    flags.set(0, true); // Authored fight prelude, before Command0A.
    assert!(world.apply_battle_transition(origin, &command(0x0a, 0x82)));
    assert_eq!(world.field_transition_flags, vec![(0, true)]);
    let request = world.battle_transition.last_request.as_ref().unwrap();
    assert_eq!(request.character, 22);
    assert_eq!(request.result, BattleTransitionResult::Running);
    assert_eq!(request.preparation.participants.len(), 1);
    assert!(!request.alternate);
    assert!(world.apply_battle_transition(origin, &command(0x0a, 6)));
    // A second request while the battle owns the scene takes ChangeGameMode's
    // native rejection path; it cannot replace the live receipt or roster.
    assert_eq!(world.battle_transition.sequence, 1);
    assert_eq!(world.field_transition_flags.last(), Some(&(0, false)));
    assert!(
        !world
            .battle_transition
            .last_request
            .as_ref()
            .unwrap()
            .alternate
    );
}
#[test]
fn strict_transition_admits_native_combat_without_a_preview_reconstruction() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (22, 0);
    world
        .battle_transition
        .reaction_flag_zero
        .insert((22, 0), false);
    let origin = RequestOrigin {
        tick: 2,
        slot: 1,
        mode: 12,
        script: 0,
    };
    assert!(world.apply_battle_transition(origin, &command(0x0a, 6)));
    assert!(world.accuracy_fault.is_none());
    assert_eq!(
        world
            .battle_transition
            .last_request
            .as_ref()
            .unwrap()
            .result,
        BattleTransitionResult::Running
    );
    assert_eq!(world.battle_transition.sequence, 1);
    assert!(world.battle.active());
    assert!(
        !world
            .battle_transition
            .reaction_flag_zero
            .contains_key(&(22, 0))
    );
    assert_eq!(world.field_transition_flags, vec![(0, true)]);
}
#[test]
fn clock_transition_rejects_battle_without_receipt() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.map.time_transition = Some(super::super::clock::TimeTransition {
        mode: 1,
        target_hour: 0,
        target_minute: 0,
        step: 4,
        sub_state: 3,
        started_tick: 1,
        applied_tick: None,
        load_hold: 0,
    });
    let before = world.map.time_transition;
    assert!(world.apply_battle_transition(
        RequestOrigin {
            tick: 2,
            slot: 1,
            mode: 12,
            script: 0
        },
        &command(0x0a, 2)
    ));
    assert_eq!(world.map.time_transition, before);
    assert!(world.battle_transition.last_request.is_none());
    assert_eq!(world.battle_transition.sequence, 0);
    assert_eq!(world.field_transition_flags, vec![(0, false)]);
}

fn configure(map: u16) -> DecodedCommand {
    let mut command = command(0x16, 0);
    command.operands = vec![u32::from(map), 0, 9, 0, 5, 0, 0];
    command.operand_count = command.operands.len() as u8;
    command
}

fn participant(character: u16, instance: u8) -> DecodedCommand {
    let mut command = command(0x17, 1);
    command.operands = vec![
        u32::from(character) | (u32::from(instance) << 16),
        150,
        0,
        1,
    ];
    command.operand_count = command.operands.len() as u8;
    command
}

#[test]
fn preparation_captures_live_identity_and_field_life_flag() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (1001, 3);
    world.chara_put_manager.prepare(Some(&[0; 12])).unwrap();
    world.chara_put_manager.register();
    world.attach_life_flag_record(1001, 3, 400);
    world
        .prepare_battle_transition(&configure(388), None)
        .unwrap();
    world.policy.current_character = 22;
    world
        .prepare_battle_transition(&participant(9900, 0), None)
        .unwrap();
    world.policy.current_character = 1;
    let captured = &world.battle_transition.preparation.decoded;
    assert_eq!(captured.settings.field_life_flag, 400);
    assert_eq!(
        captured.orders()[0].character,
        22,
        "resolve at execution, not at later battle entry"
    );
    assert!(world.battle_transition.last_request.is_none());
}

#[test]
fn invalid_setup_and_missing_local_context_leave_preparation_unchanged() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world
        .prepare_battle_transition(&configure(388), None)
        .unwrap();
    world
        .prepare_battle_transition(&participant(1001, 0), None)
        .unwrap();
    let before = world.battle_transition.clone();
    let mut incomplete = configure(503);
    incomplete.operands.pop();
    assert!(world.prepare_battle_transition(&incomplete, None).is_err());
    assert_eq!(world.battle_transition, before);
    assert!(
        world
            .prepare_battle_transition(&participant(9953, 0), None)
            .is_err()
    );
    assert_eq!(world.battle_transition, before);
    assert!(
        world
            .prepare_battle_transition(&participant(1, 200), None)
            .is_err()
    );
    assert_eq!(world.battle_transition, before);
}

#[test]
fn checkpoint_and_digest_preserve_resolved_orders_and_renumbered_instances() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world
        .prepare_battle_transition(&configure(388), None)
        .unwrap();
    world
        .prepare_battle_transition(&participant(1001, 0), None)
        .unwrap();
    let first = world.seeded_digest(String::from("same-scene"));
    world
        .prepare_battle_transition(&participant(1001, 0), None)
        .unwrap();
    let captured = world.battle_transition.clone();
    let saved_digest = world.seeded_digest(String::from("same-scene"));
    assert_ne!(first, saved_digest);
    assert_eq!(captured.preparation.decoded.orders()[0].instance, 1);
    assert_eq!(captured.preparation.decoded.orders()[1].instance, 0);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    assert!(
        world.battle_transition.retained_bytes()
            >= 2 * std::mem::size_of::<crate::combat::setup::BattleOrder>()
    );
    world
        .prepare_battle_transition(&configure(503), None)
        .unwrap();
    assert_ne!(
        saved_digest,
        world.seeded_digest(String::from("same-scene"))
    );
    checkpoint.restore(&mut world).unwrap();
    assert_eq!(world.battle_transition, captured);
    assert_eq!(
        saved_digest,
        world.seeded_digest(String::from("same-scene"))
    );
}

#[test]
fn participant_refusals_do_not_leave_a_raw_order_without_a_resolved_order() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world
        .prepare_battle_transition(&configure(388), None)
        .unwrap();
    world
        .prepare_battle_transition(&participant(1, 0), None)
        .unwrap();
    world
        .prepare_battle_transition(&participant(1, 1), None)
        .unwrap();
    let captured = &world.battle_transition.preparation;
    assert_eq!(captured.participants.len(), 1);
    assert_eq!(captured.decoded.orders().len(), 1);
}
