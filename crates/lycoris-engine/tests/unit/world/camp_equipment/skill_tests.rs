use super::{battle_fixture, equipment_interpreter};
use crate::{
    accuracy::AccuracyPolicy,
    actors::ActorId,
    interpreter::Interpreter,
    world::{NoAssets, World, special_effects::SpecialEffectCollection},
};
use std::{io, sync::Arc};

fn fixture() -> io::Result<(World, ActorId, Interpreter)> {
    let (mut world, actor) = battle_fixture()?;
    let mut rows = vec![[0; 6]; 25];
    // Native OtherData5/member2 rows: Strength Plus, Luck Plus, HP Plus,
    // and No Stagger. The reported C020 is Luck Plus.
    rows[0] = [0x1a, 3, 6, 10, 15, 20];
    rows[3] = [0x20, 3, 6, 10, 15, 20];
    rows[4] = [0x6c, 20, 50, 100, 200, 300];
    rows[24] = [0x4d, 20, 40, 60, 80, 100];
    Arc::make_mut(world.battle.tables.as_mut().unwrap()).skill_effects = rows.clone().into();
    world.special_effects = Some(SpecialEffectCollection {
        equipment_owned: true,
        skill_parameters: rows,
        ..Default::default()
    });
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .prefix_mut()[0x58..0x5c]
        .copy_from_slice(&[1, 2, 47, 9]);
    world.battle_mirror_personal_life_lane(1, 0x58, 4)?;
    let mut interpreter = equipment_interpreter(&world);
    for (skill, rank, progress) in [(1, 2u8, 47u8), (4, 3, 88), (5, 1, 0), (25, 5, 0)] {
        for (base, count, value) in [(1800, 3, rank), (4000, 8, progress)] {
            for bit in 0..count {
                interpreter
                    .flags
                    .set(base + (skill - 1) * count + bit, value & (1 << bit) != 0);
            }
        }
    }
    world.battle_character_battle_start_effects(
        &mut NoAssets,
        actor,
        &mut interpreter.random,
        false,
    )?;
    Ok((world, actor, interpreter))
}

fn preview_fixture(in_battle: bool) -> io::Result<(World, ActorId, Interpreter)> {
    let (mut world, actor, mut interpreter) = fixture()?;
    if !in_battle {
        world.battle_finish_deleted_effects(&mut NoAssets, actor)?;
        world.battle = Default::default();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .flags
            .set(220, false);
        interpreter.flags.set(220, false);
    }
    Ok((world, actor, interpreter))
}

#[test]
fn browsing_hp_skill_preserves_hp_until_confirming_and_publishes_the_previewed_stats()
-> io::Result<()> {
    for in_battle in [false, true] {
        let (mut world, actor, mut interpreter) = preview_fixture(in_battle)?;
        world.equip_camp_skill(&mut interpreter, 5)?;
        if in_battle {
            world.battle.character_mut(actor).unwrap().set_hp(115);
            world.battle_publish_effect_parameters();
        } else {
            world
                .session_seed
                .as_mut()
                .unwrap()
                .state
                .people
                .get_mut(1)
                .unwrap()
                .prefix_mut()[..4]
                .copy_from_slice(&115i32.to_le_bytes());
        }
        world.open_camp_status_list(&mut interpreter, true)?;
        assert_eq!(
            world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .list
                .unwrap()
                .stat_delta,
            Some([-20, 6, 0, 0, 0])
        );
        let state = world.session_seed.as_ref().unwrap().state.clone();
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .list
            .as_mut()
            .unwrap()
            .tick(9.0);
        world.run_camp_status_list(&mut interpreter, 0, crate::pad::DOWN, crate::pad::DOWN)?;
        let list = world.game_mode.menu.status_personal.unwrap().list.unwrap();
        assert_eq!(
            (list.id(), list.stat_delta),
            (Some(4), Some([-20, 0, 0, 0, 10]))
        );
        assert_eq!(world.session_seed.as_ref().unwrap().state, state);
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .list
            .as_mut()
            .unwrap()
            .tick(9.0);
        world.run_camp_status_list(&mut interpreter, crate::pad::CIRCLE, 0, 0)?;
        assert_eq!(world.session_seed.as_ref().unwrap().state, state);

        world.open_camp_status_list(&mut interpreter, true)?;
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .list
            .as_mut()
            .unwrap()
            .tick(9.0);
        world.run_camp_status_list(&mut interpreter, 0, crate::pad::DOWN, crate::pad::DOWN)?;
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .list
            .as_mut()
            .unwrap()
            .tick(9.0);
        world.run_camp_status_list(&mut interpreter, crate::pad::CROSS, 0, 0)?;
        world.refresh_camp_presentations(None)?;
        let stats = world.game_mode.menu.personal_facts.unwrap().stats;
        assert_eq!(
            (stats.hp, stats.max_hp, stats.luck, stats.skill),
            (100, 100, 10, 4)
        );
        assert!(
            world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .list
                .unwrap()
                .exit_bits
                .is_some()
        );
        if in_battle {
            let live = world.battle.character(actor).unwrap();
            assert_eq!(
                (live.hp, live.hp_max, live.damage_stats.luck),
                (100, 100, 10)
            );
        }
    }
    Ok(())
}

#[test]
fn battle_skill_failure_rolls_back_and_preview_keeps_the_menu_usable() -> io::Result<()> {
    for policy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let (mut world, actor, mut interpreter) = fixture()?;
        world.policy.accuracy = policy;
        // Missing new source row fails after the old skill's Finish callback.
        Arc::make_mut(world.battle.tables.as_mut().unwrap()).skill_effects =
            Arc::from([[0x1a, 3, 6, 10, 15, 20]]);
        let before = world.seeded_digest("camp-skill".into());
        let flags = interpreter.flags.clone();
        let rng = interpreter.random.clone();
        assert!(
            world
                .equip_camp_skill(&mut interpreter, 4)
                .unwrap_err()
                .to_string()
                .contains("innate skill row is absent")
        );
        assert_eq!(world.seeded_digest("camp-skill".into()), before);
        assert_eq!(interpreter.flags, flags);
        assert_eq!(interpreter.random, rng);
        world.open_camp_status_list(&mut interpreter, true)?;
        let list = world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .list
            .as_mut()
            .unwrap();
        list.selected = list.ids[..usize::from(list.count)]
            .iter()
            .position(|id| *id == 4)
            .unwrap() as u8;
        list.tick(9.0);
        let result = world.run_camp_status_list(&mut interpreter, crate::pad::CROSS, 0, 0);
        assert_eq!(result.is_ok(), policy == AccuracyPolicy::Preview);
        assert_eq!(world.battle.parameters[&actor].core.attack, 31);
        assert_eq!(world.battle.parameters[&actor].life[0x58], 1);
        assert_eq!(
            world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .list
                .unwrap()
                .exit_bits,
            None
        );
        if policy == AccuracyPolicy::Preview {
            assert!(
                world
                    .diagnostics()
                    .iter()
                    .any(|d| d.code == "accuracy.preview.fallback"
                        && d.message.contains("innate skill row is absent"))
            );
            world.run_camp_status_list(&mut interpreter, crate::pad::CIRCLE, 0, 0)?;
            assert_eq!(
                world
                    .game_mode
                    .menu
                    .status_personal
                    .unwrap()
                    .list
                    .unwrap()
                    .exit_bits,
                Some(0)
            );
        }
    }
    Ok(())
}
