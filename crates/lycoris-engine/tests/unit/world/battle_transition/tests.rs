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
fn mode_zero_clears_flag_zero_and_skips_flag_99() -> io::Result<()> {
    // ChangeGameMode 2C2E64..2C2EB4 rejects mode 0 before reading any owner.
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.execute(&mut super::super::NoAssets, mode_request(0))?;
    assert_eq!(world.field_transition_flags, [(0, false)]);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn a_mode_past_six_is_admitted_then_left_pending_by_the_scene() -> io::Result<()> {
    // ChangeGameMode 2C2F68 admits it; GameModeChangeProc 2C467C has no arm.
    let mut world = return_owner_world()?;
    world.battle.runtime = None;
    world.execute(&mut super::super::NoAssets, mode_request(9))?;
    assert_eq!(world.field_transition_flags, [(0, true), (99, true)]);
    assert_eq!((world.game_mode.pending, world.game_mode.stage), (9, 0));
    world.run_title_mode()?;
    world.run_title_mode()?;
    assert_eq!((world.game_mode.pending, world.game_mode.stage), (9, 1));
    assert!(world.clock_environment.scripts_halted);
    world.execute(&mut super::super::NoAssets, mode_request(9))?;
    assert_eq!(world.field_transition_flags[2..], [(0, false)]);
    assert!(world.accuracy_fault.is_none());
    Ok(())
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
    // ChangeGameMode sets flag 0; Command_0a 2CD4F8 then sets flag 99.
    assert_eq!(world.field_transition_flags, vec![(0, true), (99, true)]);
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
