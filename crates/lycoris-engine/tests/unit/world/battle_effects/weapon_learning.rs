// USA OtherData2/member4, file206+0x68074. Captured directly from the disc in
// artifacts/combat-batch-2026-10-13/learning/thresholds.json (HTD0 v0x10001).
const THRESHOLDS: [[u16; 11]; 4] = [
    [0, 0, 15, 40, 75, 120, 165, 210, 255, 300, 350],
    [0, 0, 10, 30, 60, 100, 140, 180, 220, 260, 310],
    [0, 0, 10, 30, 60, 100, 140, 180, 220, 260, 310],
    [0, 0, 20, 50, 90, 140, 190, 240, 290, 340, 390],
];

fn learning_world() -> (World, Interpreter) {
    let mut world = world();
    let mut tables = world.battle_effect_tables().unwrap().as_ref().clone();
    let mut items = tables.item_parameters.to_vec();
    for class in 1..=4u16 {
        let at = usize::from(class) * 0x1c + 0x18;
        items[at..at + 2].copy_from_slice(&(class << 7).to_le_bytes());
    }
    tables.item_parameters = Arc::from(items);
    tables.hero_weapon_thresholds = THRESHOLDS;
    world.battle.tables = Some(Arc::new(tables));
    let state = &mut world.session_seed.as_mut().unwrap().state;
    // The shared fixture uses SessionSeed::blank, so it has no configured
    // hero until this test selects Jack. Native383448 compares this exact id.
    state.config.set_current_character(1);
    let mut interpreter = Interpreter::new(state.flags.clone(), EngineRandom::from_seed(1));
    interpreter.values.global = state.global_values;
    (world, interpreter)
}

fn assert_weapon_counters(world: &World, interpreter: &Interpreter, expected: [u32; 4]) {
    let state = &world.session_seed.as_ref().unwrap().state;
    assert_eq!(interpreter.values.global[22..26], expected);
    assert_eq!(state.global_values[22..26], expected);
    for (index, &points) in expected.iter().enumerate() {
        assert_eq!(state.config.weapon_skill_points(index as u8 + 1), points);
    }
    // Checkpoint/save reconstruction must retain the same native config words.
    let restored = crate::game_state::ConfigState::from_bytes(state.config.bytes()).unwrap();
    assert_eq!(restored.global_values()[22..26], expected);
}

#[test]
fn hero_kill_learning_survives_publication_across_victories_and_reaches_authored_thresholds() {
    let (mut world, mut interpreter) = learning_world();
    let mut expected = [0; 4];
    for class in 1..=4u8 {
        world.battle.parameters.get_mut(&id(1)).unwrap().equipment[0] = Some(u16::from(class));
        world.battle.parameters.get_mut(&id(2)).unwrap().equipment[0] = Some(u16::from(class));
        let first_learn = u32::from(THRESHOLDS[usize::from(class - 1)][2]);
        for points in 1..=first_learn {
            world.battle.acquisition = Acquisition::default();
            world.battle.acquisition.init_by_character(Some(class));
            world.battle_add_kill_skill_points(id(2)).unwrap();
            assert_eq!(world.battle.acquisition.weapon_skill_points, [0; 4]);
            world.battle_add_kill_skill_points(id(1)).unwrap();
            let mut earned = [0; 4];
            earned[usize::from(class - 1)] = 1;
            assert_eq!(world.battle.acquisition.weapon_skill_points, earned);
            assert!(
                !world
                    .battle_liquidate(&mut NoAssets, &mut interpreter, 0x100)
                    .unwrap()
            );
            expected[usize::from(class - 1)] = points;
            assert_weapon_counters(&world, &interpreter, expected);

            // Session::RunPhase::Publish synchronizes this exact domain every
            // frame; it previously restored stale zeroes over the new award.
            world.sync_session_seed(&interpreter.flags, interpreter.values.global);
            assert_weapon_counters(&world, &interpreter, expected);
            if points == first_learn {
                assert_eq!(world.battle.acquisition.learned_attacks, [0x20 | class]);
            } else {
                assert!(world.battle.acquisition.learned_attacks.is_empty());
            }
            assert!(world.battle.acquisition.learned_volty.is_empty());
            assert!(
                world
                    .battle_liquidate(&mut NoAssets, &mut interpreter, 0x100)
                    .unwrap()
            );
        }
    }
    #[cfg(feature = "step2-debug")]
    {
        assert!(
            world.debug_editor_open(crate::debug_editors::DebugEditorKind::BattleParameters, 1)
        );
        world.debug_editors.active.as_mut().unwrap().page = 4;
        let frame = world.debug_editor_frame().unwrap();
        for (index, points) in expected.into_iter().enumerate() {
            assert!(frame.texts.iter().any(|text| {
                text.x == 220
                    && text.y == 30 + 18 * index as u16
                    && text.text == format!(": {points}")
            }));
        }
    }
}

#[test]
fn liquidation_uses_live_script_counter_and_publishes_volty_unlock_without_relearning_attacks() {
    let (mut world, mut interpreter) = learning_world();
    world.battle.parameters.get_mut(&id(1)).unwrap().equipment[0] = Some(1);
    // A script/debug edit immediately before settlement shares the original
    // cfg+0x468 word, even before the frame's persistent-domain publication.
    interpreter.values.global[22] = 349;
    interpreter.values.global[21] = 1234;
    interpreter.values.global[26] = 5678;
    world.battle_add_kill_skill_points(id(1)).unwrap();
    assert_eq!(world.battle.acquisition.weapon_skill_points, [1, 0, 0, 0]);
    assert!(
        !world
            .battle_liquidate(&mut NoAssets, &mut interpreter, 0x100)
            .unwrap()
    );
    assert_weapon_counters(&world, &interpreter, [350, 0, 0, 0]);
    assert!(world.battle.acquisition.learned_attacks.is_empty());
    assert_eq!(world.battle.acquisition.learned_volty, [1]);
    assert!(interpreter.flags.get(0x20b));
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(0x20b));
    world.sync_session_seed(&interpreter.flags, interpreter.values.global);
    assert_weapon_counters(&world, &interpreter, [350, 0, 0, 0]);
    assert_eq!(interpreter.values.global[21], 1234);
    assert_eq!(interpreter.values.global[26], 5678);
    assert!(
        world
            .battle_liquidate(&mut NoAssets, &mut interpreter, 0x100)
            .unwrap()
    );

    world.battle.acquisition = Acquisition::default();
    world.battle_add_kill_skill_points(id(1)).unwrap();
    assert!(
        !world
            .battle_liquidate(&mut NoAssets, &mut interpreter, 0x100)
            .unwrap()
    );
    assert_weapon_counters(&world, &interpreter, [351, 0, 0, 0]);
    assert!(world.battle.acquisition.learned_attacks.is_empty());
    assert!(world.battle.acquisition.learned_volty.is_empty());
}
