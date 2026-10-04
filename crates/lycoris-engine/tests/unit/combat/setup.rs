use super::*;

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

fn order(character: u32, instance: u32) -> BattleOrder {
    BattleOrder {
        character,
        instance,
        stand: 150,
        placement_a: -2,
        placement_b: 0,
        placement_c: 0,
        flags: OrderFlags(0x0100_0001),
    }
}

#[test]
fn variable_condition_parameters_preserve_the_following_event_and_packing() {
    let command = command(
        0x16,
        0,
        &[
            (37 << 16) | 388,
            0xffff_ffff,
            0xab04_0009,
            0x8765_4321,
            1800,
            5,
            0x8007_0194,
            (1004 << 16) | 1003,
        ],
    );
    let settings = BattleSettings::decode(&command, 514).unwrap();
    assert_eq!((settings.map, settings.bgm, settings.flags), (388, 37, 3));
    assert_eq!(
        settings.finish,
        [
            FinishCondition::new(9, 0x8765_4321),
            FinishCondition::new(0, 0),
            FinishCondition::new(4, 1800),
        ]
    );
    assert_eq!(settings.script_file(), 0x8005);
    assert_eq!(
        settings.event,
        BattleEvent {
            file: 404,
            script: 7,
            enabled: true
        }
    );
    assert_eq!(settings.packing, [1003, 1004]);
    assert_eq!(settings.field_life_flag, 514);
    for words in 0..command.operands.len() {
        let mut truncated = command.clone();
        truncated.operands.truncate(words);
        assert!(
            BattleSettings::decode(&truncated, -1).is_err(),
            "accepted {words} words"
        );
    }
}

#[test]
fn unknown_nonzero_condition_still_consumes_one_parameter() {
    let settings =
        BattleSettings::decode(&command(0x16, 0, &[0, 0, 0xfe, 600, 0, 0, 0]), -1).unwrap();
    assert_eq!(settings.finish[0], FinishCondition::new(0xfe, 600));
    assert_eq!(settings.script_file(), 0x8001);
    assert!(
        super::super::finish::FinishCheck::new(settings.finish, false)
            .process(&Default::default())
            .result
            .is_none()
    );
}

#[test]
fn locked_configuration_only_ors_options_and_replaces_event() {
    let mut setup = BattleSetup::default();
    let initial = BattleSettings {
        map: 388,
        flags: 1,
        script: 5,
        ..Default::default()
    };
    setup.configure(initial);
    setup.add(order(1, 0));
    setup.set_locked(true);
    let later = BattleSettings {
        map: 503,
        bgm: 10,
        flags: 2,
        event: BattleEvent {
            file: 800,
            script: 3,
            enabled: true,
        },
        ..Default::default()
    };
    setup.configure(later);
    assert_eq!(
        setup.settings,
        BattleSettings {
            flags: 3,
            event: later.event,
            ..initial
        }
    );
    assert_eq!(setup.orders().len(), 1);
    assert_eq!(setup.add(order(2, 0)), AddOrderResult::Locked);
    setup.configure(BattleSettings::default());
    assert_eq!(
        setup.settings.flags, 3,
        "zero option bits do not clear locked flags"
    );
    setup.set_locked(false);
    setup.configure(later);
    assert_eq!(setup.settings, later);
    assert!(setup.orders().is_empty());
}

#[test]
fn participant_payload_keeps_signed_halves_and_discards_reserved_byte() {
    let encoded = command(
        0x17,
        1,
        &[0xab07_03e9, 0xfffe_0096, 0xfd04_1234, 0x0fc3_5f11],
    );
    let decoded = BattleOrder::decode(&encoded, (1, 0), |character, instance| {
        assert_eq!((character, instance), (1001, 7));
        Ok((character, instance))
    })
    .unwrap();
    assert_eq!(
        (
            decoded.stand,
            decoded.placement_a,
            decoded.placement_b,
            decoded.placement_c
        ),
        (150, -2, 0x1234, 4)
    );
    assert_eq!(decoded.flags.team(), 1);
    assert!(decoded.flags.is_leader());
    assert_eq!(decoded.flags.starting_ailment(), None);
    assert!(decoded.flags.ailment_immune());
    assert_eq!(
        (decoded.flags.model_variant(), decoded.flags.enemy_variant()),
        (5, 3)
    );
    assert!(decoded.flags.flying() && decoded.flags.invulnerable() && decoded.flags.battle_voice());
    assert!(decoded.flags.never_miss() && decoded.flags.fresh_person() && decoded.flags.full_hp());
    let defaulted = BattleOrder::decode(&command(0x17, 0, &[0, 0, 0]), (1, 4), |id, instance| {
        assert_eq!((id, instance), (1, 4));
        Ok((id, instance))
    })
    .unwrap();
    assert_eq!((defaulted.character, defaulted.instance), (1, 4));
}

#[test]
fn adding_a_generic_duplicate_moves_the_old_instance_not_the_new_one() {
    let mut setup = BattleSetup::default();
    setup.add(order(1001, 0));
    assert_eq!(
        setup.add(order(1001, 0)),
        AddOrderResult::Added {
            index: 1,
            renumbered: Some(0)
        }
    );
    assert_eq!(
        setup.add(order(1001, 0)),
        AddOrderResult::Added {
            index: 2,
            renumbered: Some(1)
        }
    );
    assert_eq!(
        setup
            .orders()
            .iter()
            .map(|order| order.instance)
            .collect::<Vec<_>>(),
        [1, 2, 0]
    );
    setup.add(order(1002, 7));
    setup.add(order(1002, 0));
    setup.add(order(1002, 7));
    assert_eq!(
        setup.orders()[3].instance,
        1,
        "first unused instance, not highest+1"
    );
    assert_eq!(setup.orders()[5].instance, 7);
}

#[test]
fn unique_people_zero_and_capacity_refusals_leave_roster_unchanged() {
    let mut setup = BattleSetup::default();
    assert_eq!(setup.add(order(0, 0)), AddOrderResult::ZeroCharacter);
    setup.add(order(304, 0));
    assert_eq!(setup.add(order(304, 9)), AddOrderResult::DuplicatePerson);
    for _ in 1..MAX_BATTLE_ORDERS {
        setup.add(order(1001, 0));
    }
    let before = setup.clone();
    assert_eq!(setup.add(order(1001, 0)), AddOrderResult::Full);
    assert_eq!(
        setup, before,
        "full roster must not renumber an existing order"
    );
}

#[test]
fn map_selection_keeps_the_native_1000_sentinel_separate_from_load_id() {
    for (map, fallback, current, expected) in [
        (388, 503, 10, (388, 388)),
        (0xffff, 503, 10, (503, 503)),
        (0xffff, 0, 10, (10, 10)),
        (0, 503, 10, (10, 10)),
        (0, 0, 0, (9, 9)),
        (1000, 0, 10, (1000, 0)),
    ] {
        assert_eq!(
            BattleSettings {
                map,
                ..Default::default()
            }
            .resolve_map(fallback, current),
            expected
        );
    }
}

#[test]
fn authored_setup_drives_finish_only_after_the_enemy_dying_action_finishes() {
    use super::super::finish::{FinishCharacter, FinishCheck, FinishFrame};
    let settings = BattleSettings::decode(&command(0x16, 0, &[388, 0, 9, 0, 5, 0, 0]), -1).unwrap();
    let mut check = FinishCheck::new(settings.finish, true);
    let mut characters = [
        FinishCharacter {
            hero: true,
            hp: 100,
            hp_max: 100,
            ..Default::default()
        },
        FinishCharacter {
            team: 1,
            hp: 0,
            hp_max: 100,
            ..Default::default()
        },
    ];
    assert!(
        check
            .process(&FinishFrame {
                characters: &characters,
                ..Default::default()
            })
            .result
            .is_none()
    );
    characters[1].dying_process_finished = true;
    let result = check
        .process(&FinishFrame {
            characters: &characters,
            ..Default::default()
        })
        .result
        .unwrap();
    assert_eq!(result.word(), 0x109);
}
