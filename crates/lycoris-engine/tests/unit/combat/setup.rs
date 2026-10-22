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
