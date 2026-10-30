use super::*;
#[test]
fn d5_field_production_publishes_live_values_and_wildcard_finish() -> std::io::Result<()> {
    use crate::{
        flags::EventFlags,
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        interpreter::Interpreter,
        rng::EngineRandom,
        world::{NoAssets, PlaybackPolicy, WorldHost},
    };
    let seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "D5 effects".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.special_effects = Some(SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    });
    world.map.world_clock.counters = [0, 0x13c680];
    world.map.world_clock.selected = 1;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    interpreter.values.global[52] = 130;
    let run = |world: &mut World,
               interpreter: &mut Interpreter,
               argument: u32,
               words: &[u32]|
     -> std::io::Result<()> {
        let mut script = vec![
            0x01445645,
            0,
            0,
            ((words.len() as u32) << 8) | (argument << 16) | 0xd5,
        ];
        script.extend_from_slice(words);
        script.push(0);
        interpreter.set_prepared_script_number(
            &mut WorldHost {
                world,
                assets: &mut NoAssets,
            },
            script
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
            1,
            1,
            1,
            0,
            0.0,
        )?;
        interpreter.run(&mut WorldHost {
            world,
            assets: &mut NoAssets,
        })?;
        Ok(())
    };
    run(&mut world, &mut interpreter, 3, &[0x2039, 22, 1, 30])?;
    assert_eq!(interpreter.values.global[52], 160);
    run(&mut world, &mut interpreter, 3, &[0x2039, 22, 1, 20])?;
    assert_eq!(interpreter.values.global[52], 180);
    run(&mut world, &mut interpreter, 0x83, &[0x2039, 1, 22])?;
    assert_eq!(interpreter.values.global[52], 150);
    assert_eq!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .elements
            .iter()
            .filter(|e| e.id == 0x2039)
            .map(|e| e.value)
            .collect::<Vec<_>>(),
        vec![20]
    );
    for _ in 0..2 {
        run(&mut world, &mut interpreter, 3, &[0x2077, 22, 1, 0])?;
    }
    assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 2);
    assert!(interpreter.flags.get(914));
    interpreter.flags.set(914, false);
    run(&mut world, &mut interpreter, 0x83, &[0x2077, 1, 22])?;
    assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 1);
    assert!(!interpreter.flags.get(914));
    run(&mut world, &mut interpreter, 3, &[0xc023, 1, 22, 7])?;
    assert_eq!(
        i16::from_le_bytes(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(22)
                .unwrap()
                .prefix()[0x16..0x18]
                .try_into()
                .unwrap()
        ),
        7
    );
    run(&mut world, &mut interpreter, 3, &[0x9008, 1, 22, 0])?;
    run(&mut world, &mut interpreter, 0x83, &[0, 22, 1])?;
    let p = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(22)
        .unwrap()
        .prefix();
    assert_eq!(p[0x54], 0);
    for o in [0x16, 0x1a, 0x1e, 0x22] {
        assert_eq!(i16::from_le_bytes(p[o..o + 2].try_into().unwrap()), 0);
    }
    run(&mut world, &mut interpreter, 3, &[0x2082, 22, 1, 0])?;
    assert!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .contains(0x2082, 0xffff)
    );
    // 907C needs config 220 (2E39A0); C01B fails its group test (2E1398).
    run(&mut world, &mut interpreter, 2, &[0x907c, 22, 0])?;
    run(&mut world, &mut interpreter, 3, &[0xc01b, 22, 22, 5])?;
    assert!(
        !world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(22, 0)
            .unwrap()
            .contains(0xc01b, 0xffff)
    );
    // A number >=305 keys its manager on the instance too (2E44E0..2E4508).
    run(
        &mut world,
        &mut interpreter,
        3,
        &[0xe05d, 22, 0x0003_07d0, 0],
    )?;
    assert!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(2000, 3)
            .unwrap()
            .contains(0xe05d, 0xffff)
    );
    assert!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(2000, 0)
            .is_none()
    );
    run(&mut world, &mut interpreter, 0x83, &[0, 0x0003_07d0, 22])?;
    // ChangeKickSE writes 1 into 0x378..0x379 (2E6100); the tactic row sets
    // 0x3B6 plus a value byte below 50 (2E27E0).
    run(&mut world, &mut interpreter, 3, &[0x2079, 22, 1, 0])?;
    run(&mut world, &mut interpreter, 3, &[0x9056, 22, 1, 3])?;
    assert!(interpreter.flags.get(0x378) && !interpreter.flags.get(0x379));
    assert!(interpreter.flags.get(0x3b9));
    // USA372F60: category 0 creates nothing without flag 220. A category 14
    // marker is a plain field record, cleared by the wildcard Finish below.
    run(&mut world, &mut interpreter, 3, &[0x000a, 22, 1, 0])?;
    run(&mut world, &mut interpreter, 3, &[0xe05d, 22, 1, 0])?;
    let owner = world
        .special_effects
        .as_ref()
        .unwrap()
        .for_character(1, 0)
        .unwrap();
    assert!(owner.contains(0xe05d, 0xffff) && !owner.contains(0x000a, 0xffff));
    run(&mut world, &mut interpreter, 0x83, &[0, 1, 22])?;
    assert_eq!(interpreter.values.global[52], 130);
    assert!(!interpreter.flags.get(914));
    // ChangeKickSE Finish 2E6070 clears both bits at count zero.
    assert!(!interpreter.flags.get(0x378));
    assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 0);
    assert!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .owners
            .iter()
            .all(|o| o.elements.iter().all(|e| e.id == 0))
    );
    Ok(())
}

#[test]
fn cure_only_finishes_owned_status_elements_and_keeps_other_effects() -> std::io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "effect".into(),
        std::sync::Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    seed.ready_mut()
        .unwrap()
        .state
        .people
        .get_mut(22)
        .unwrap()
        .prefix_mut()[0x54] = 7;
    world.install_session_seed(seed.ready().unwrap().clone());
    world.special_effects = Some(SpecialEffectCollection {
        equipment_owned: false,
        run_halt: 0,
        hunter_count: 0,
        kick_count: 0,
        avoid_count: 0,
        skill_parameters: Vec::new(),
        owners: vec![CharacterEffects {
            character: 22,
            variant: 3,
            elements: vec![
                SpecialEffectElement {
                    id: 0x9007,
                    value: 1,
                    runtime: [0; 2],
                },
                SpecialEffectElement {
                    id: 0x2071,
                    value: 0,
                    runtime: [0; 2],
                },
            ],
        }],
    });
    world.abort_field_special_effect((22, 0), 0x9006)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(22)
            .unwrap()
            .prefix()[0x54],
        7
    );
    world.abort_field_special_effect((22, 0), 0x9007)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(22)
            .unwrap()
            .prefix()[0x54],
        0
    );
    let elements = &world.special_effects.as_ref().unwrap().owners[0].elements;
    assert_eq!(elements[0].id, 0);
    assert_eq!(elements[1].id, 0x2071);
    world.special_effects.as_mut().unwrap().equipment_owned = true;
    world
        .special_effects
        .as_mut()
        .unwrap()
        .execute_equipment_effect(
            &mut world.session_seed.as_mut().unwrap().state,
            22,
            0x9008,
            (-1f32).to_bits(),
            &mut crate::world::equipment_effects::FieldEffectHost::default(),
        )?;
    let p = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(22)
        .unwrap();
    assert_eq!(
        i16::from_le_bytes(p.prefix()[0x1e..0x20].try_into().unwrap()),
        -9990
    );
    world.abort_field_special_effect((22, 0), 0x9008)?;
    let p = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(22)
        .unwrap();
    assert_eq!(&p.prefix()[0x1e..0x20], &[0; 2]);
    assert_eq!(&p.prefix()[0x22..0x24], &[0; 2]);
    world.application.records[0] = super::super::application::ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    let state = world.session_seed.as_ref().unwrap().state.clone();
    let effects = world.special_effects.clone();
    assert!(world.abort_field_special_effect((22, 0), 0x9007).is_err());
    assert_eq!(world.session_seed.as_ref().unwrap().state, state);
    assert_eq!(world.special_effects, effects);
    Ok(())
}
