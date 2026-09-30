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
#[test]
fn ordinary_startup_reset_qualifies_globals_until_command16_or_battle() {
    let mut state = BattleTransition::default();
    assert_eq!(state.script_system_parameter_5(), None);
    assert_eq!(state.script_condition_finish_word(), None);
    state.native_reset_parameter_ready = true;
    assert_eq!(state.script_system_parameter_5(), Some(1));
    assert_eq!(state.script_condition_finish_word(), Some(0));
    let mut setup = command(0x16, 0);
    setup.operands = vec![0, 0];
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
fn preparation_does_not_start_combat_and_unavailable_is_not_a_result() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    world.slot_defaults = (22, 0);
    world.prepare_battle_transition(&command(0x16, 0));
    world.prepare_battle_transition(&command(0x17, 0));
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
    assert_eq!(world.field_transition_flags, vec![(0, false)]);
    let request = world.battle_transition.last_request.as_ref().unwrap();
    assert_eq!(request.character, 22);
    assert_eq!(request.result, BattleTransitionResult::Unavailable);
    assert_eq!(request.preparation.participants.len(), 1);
    assert!(!request.alternate);
    assert!(world.apply_battle_transition(origin, &command(0x0a, 6)));
    assert_eq!(world.battle_transition.sequence, 2);
    assert!(
        world
            .battle_transition
            .last_request
            .as_ref()
            .unwrap()
            .alternate
    );
}
#[test]
fn strict_transition_stops_before_unavailable_continuation() {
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
    assert_eq!(
        world
            .accuracy_fault
            .as_ref()
            .map(|fault| fault.finding.as_str()),
        Some("WG10")
    );
    assert!(world.battle_transition.last_request.is_none());
    assert_eq!(world.battle_transition.sequence, 0);
    assert!(
        world
            .battle_transition
            .reaction_flag_zero
            .contains_key(&(22, 0))
    );
    assert!(world.field_transition_flags.is_empty());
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
