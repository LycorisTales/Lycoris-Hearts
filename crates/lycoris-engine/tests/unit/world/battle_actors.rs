use super::*;
use crate::combat::setup::OrderFlags;
use lycoris_core::GameBuild;

fn shell(world: &mut World, number: u32) -> io::Result<ActorId> {
    world.battle.managers_present = true;
    world
        .battle_make_character(
            &mut NoAssets,
            None,
            BattleOrder {
                character: number,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(0),
            },
            None,
        )?
        .ok_or_else(|| io::Error::other("fixture battle shell was not created"))
}

#[test]
fn kamikaze_effect_deletion_notifies_running_and_paused_members_without_rng() -> io::Result<()> {
    use crate::combat::formation_navigation::{FormationControlStage, FormationNavigation};

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.tables = Some(std::sync::Arc::new(
        crate::combat::assets::BattleSourceTables {
            item_parameters: std::sync::Arc::from(vec![0; crate::game_state::ITEM_PARAMETER_BYTES]),
            ..Default::default()
        },
    ));
    let leader = shell(&mut world, 1)?;
    let members = [shell(&mut world, 2)?, shell(&mut world, 3)?];
    let torpedoes = [shell(&mut world, 4136)?, shell(&mut world, 4137)?];
    let explosions = (4050..4058)
        .map(|number| shell(&mut world, number))
        .collect::<io::Result<Vec<_>>>()?;
    for (index, member) in members.into_iter().enumerate() {
        let plugin = world.battle.plugins.get_mut(&member).unwrap();
        plugin.ids[0] = 0x104;
        plugin.control_halt_masks.insert(0x104, index as u8);
        let mut navigation = FormationNavigation::new(member, leader, index as u8 + 1, 8)?;
        navigation.stage = FormationControlStage::Running;
        navigation.pause_mask = index as u8;
        navigation.torpedo = Some(torpedoes[index]);
        navigation.contacts = 7;
        for slot in 0..8 {
            if slot % 2 == index {
                navigation.explosions[slot] = Some(explosions[slot]);
            }
        }
        world
            .battle
            .progression
            .navigators
            .insert(member, navigation);
    }

    // The battle manager broadcasts deletion even for a lightweight effect with
    // no parameter/AI/RNG owner, and even when a receiving control is paused.
    for (deleted_slot, effect) in explosions.iter().copied().enumerate() {
        world.battle_delete_character(&mut NoAssets, None, effect, true)?;
        assert!(world.battle.character(effect).is_none());
        for (index, member) in members.into_iter().enumerate() {
            let navigation = &world.battle.progression.navigators[&member];
            for slot in 0..8 {
                let expected =
                    (slot > deleted_slot && slot % 2 == index).then_some(explosions[slot]);
                assert_eq!(navigation.explosions[slot], expected);
            }
            assert_eq!(navigation.torpedo, Some(torpedoes[index]));
            assert_eq!(navigation.contacts, 7);
            assert!(!navigation.removed);
            assert_eq!(world.battle.plugins[&member].ids[0], 0x104);
        }
    }
    for (index, effect) in torpedoes.into_iter().enumerate() {
        world.battle_delete_character(&mut NoAssets, None, effect, true)?;
        for (member_index, member) in members.into_iter().enumerate() {
            let navigation = &world.battle.progression.navigators[&member];
            assert_eq!(
                navigation.torpedo,
                (member_index > index).then_some(torpedoes[member_index])
            );
            assert_eq!(
                navigation.contacts,
                if member_index > index { 7 } else { 0 }
            );
        }
    }
    Ok(())
}

#[test]
fn battle_manager_runs_unattached_and_hidden_actors_but_respects_character_halt() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let loading = shell(&mut world, 1)?;
    let hidden = shell(&mut world, 2)?;
    let halted = shell(&mut world, 3)?;
    assert!(!world.actors.get(loading).unwrap().data_attached);
    world.actors.get_mut(hidden).unwrap().render.no_render = true;
    world.actors.get_mut(halted).unwrap().halt_mask = 1;
    world.battle.elapsed = 37.0;
    world.run_character_motion_walk(&mut NoAssets, 1.0, None)?;
    assert_eq!(world.battle.character(loading).unwrap().clock, 37.0);
    assert_eq!(world.battle.character(hidden).unwrap().clock, 37.0);
    assert_eq!(world.battle.character(halted).unwrap().clock, 0.0);
    assert!(!world.actors.manager_run_active());
    Ok(())
}

#[test]
fn prayer_bypass_redirects_the_action_cast_script() {
    use crate::combat::action::{ActionSource, AttackProperties};
    // Flora (59): set14 Purified Rain runs script10; set34 Light of Life script11.
    let props = |script| AttackProperties {
        class: 7,
        target_filter: 0,
        script,
    };
    let cast = |plugin: &BattlePlugins| plugin.action_catalog().attack_properties(14);
    let mut plugin = BattlePlugins::default();
    plugin.catalog.attacks.insert(14, props(10));
    plugin.catalog.attacks.insert(34, props(11));
    plugin.attack_bypass = [14, 34];
    assert_eq!(cast(&plugin), Some(props(10)));
    plugin.ids[3] = 0x401;
    assert_eq!(cast(&plugin), Some(props(11)));
    // Praying with motion 14 stores (0, 14): motion 14 reads its own set again.
    plugin.attack_bypass = [0, 14];
    assert_eq!(cast(&plugin), Some(props(10)));
}

fn motion_fixture(world: &mut World) -> io::Result<ActorId> {
    let id = shell(world, 1)?;
    world.actors.get_mut(id).unwrap().animation_sets[0] = Some((3 << 10) | 1);
    let character = world.battle.character_mut(id).unwrap();
    character.action = ActionState::new(true, [0xff; 5], 4);
    character.action.kind = 1;
    character.action.base_status = 1;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .catalog
        .motions
        .extend([1, 3, 8, 13, 14, 17, 25]);
    Ok(id)
}

#[test]
fn motion_group_request_is_latched_until_process_and_idle_waits_the_next_process() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world.actors.get_mut(id).unwrap().anim.set_play_speed(1.75);
    world.battle.character_mut(id).unwrap().ailment = 1;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(9),
    );
    let before = interpreter.random.clone();
    world.apply_battle_action_effects(
        &mut NoAssets,
        id,
        &[
            ActionEffect::MotionRequest {
                motion: 3,
                action_kind: 3,
                compensation: 0.0,
            },
            ActionEffect::SetMotionSpeed(2.5),
        ],
        &mut interpreter.random,
    )?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .field_immediate
            .is_none()
    );
    assert_eq!(world.actors.get(id).unwrap().anim.play_speed(), 1.75);
    let request = world.battle.plugins[&id].pending_motion_group.unwrap();
    assert_eq!(
        (request.motion, request.priority, request.speed),
        (2, 3, 1.25)
    );
    assert_eq!(world.battle.character(id).unwrap().action.kind, 1);

    world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
    let (priority, row) = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_immediate
        .unwrap();
    assert_eq!(
        (priority, row.resolution.motion, row.request.play_speed),
        (3, 2, 1.25)
    );
    assert_eq!(world.battle.character(id).unwrap().action.kind, 3);
    assert_eq!(
        world.battle.plugins[&id]
            .pending_motion_group
            .unwrap()
            .motion,
        1
    );

    world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
    let (priority, row) = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_immediate
        .unwrap();
    assert_eq!((priority, row.resolution.motion), (3, 1));
    assert_eq!(world.battle.character(id).unwrap().action.kind, 1);
    assert_eq!(interpreter.random, before);
    Ok(())
}

fn play_fixture_motion(
    world: &mut World,
    id: ActorId,
    request: AnimationRequest,
) -> io::Result<()> {
    let actor = world.actors.get_mut(id).unwrap();
    actor.anim.set_data_attached();
    actor.anim.set_animation(request).unwrap();
    actor.anim.switch(
        crate::complement::SwitchArm::NothingRunning,
        &crate::complement::ClipFacts {
            length: 30.0,
            ..Default::default()
        },
        1.0,
    )?;
    Ok(())
}

#[test]
fn bend_holds_only_frame_one_then_replays_the_full_clip_once() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .catalog
        .motions
        .insert(24);
    let mut random = EngineRandom::from_seed(9);
    assert_eq!(
        world.battle_bend(&mut NoAssets, id, 0, 5.0, 10.0, 15.0, &mut random)?,
        0
    );
    let request = world.actors.get(id).unwrap().anim.next_parked().unwrap();
    assert_eq!(
        (
            request.index,
            request.start_frame,
            request.end_frame,
            request.repeats,
            request.blend
        ),
        (24, 0.0, 1.0, -1, -5.0)
    );
    play_fixture_motion(&mut world, id, request)?;
    world.battle_process_bend_timer(&mut NoAssets, id, 14.0, None)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 0);
    world.battle_process_bend_timer(&mut NoAssets, id, 1.0, None)?;
    let replay = world.actors.get(id).unwrap().anim.next_parked().unwrap();
    assert_eq!(
        (
            replay.index,
            replay.start_frame,
            replay.end_frame,
            replay.repeats,
            replay.blend
        ),
        (24, 0.0, 0.0, 0, 0.0)
    );
    world.battle_process_bend_timer(&mut NoAssets, id, 1.0, None)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 1);
    Ok(())
}

#[test]
fn a_refused_bend_replay_stops_the_held_clip_without_failing_the_run() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .catalog
        .motions
        .insert(24);
    let mut random = EngineRandom::from_seed(9);
    assert_eq!(
        world.battle_bend(&mut NoAssets, id, 0, 5.0, 10.0, 15.0, &mut random)?,
        0
    );
    let request = world.actors.get(id).unwrap().anim.next_parked().unwrap();
    play_fixture_motion(&mut world, id, request)?;
    // Slot 0's set now holds members 0 and 1 only: the animation check refuses
    // the replay's member 48, so the direct motion set answers -1.
    let mut set = b"Kods".to_vec();
    set.extend_from_slice(&2u32.to_le_bytes());
    for offset in [0u32, u32::MAX] {
        set.extend_from_slice(&offset.to_le_bytes());
    }
    world.actors.get_mut(id).unwrap().animation.loaded_sources[0] = Some(set.into());
    let observed = world.battle.plugins[&id].observed_direct_count;
    world.battle_process_bend_timer(&mut NoAssets, id, 15.0, None)?;
    let actor = world.actors.get(id).unwrap();
    assert!(actor.anim.running().is_none());
    assert_eq!(actor.anim.parked(), 0);
    assert_eq!(
        (
            actor.animation.direct_motion_count,
            actor.animation.motion_status
        ),
        (0, 0)
    );
    assert_eq!(world.battle.plugins[&id].observed_direct_count, observed);
    world.battle_process_bend_timer(&mut NoAssets, id, 1.0, None)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 0);
    Ok(())
}

#[test]
fn deleting_a_fresh_private_person_restores_field_emotion_without_copying_private_life()
-> io::Result<()> {
    let items: std::sync::Arc<[u8]> =
        std::sync::Arc::from(vec![0; crate::game_state::ITEM_PARAMETER_BYTES]);
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "fresh-copy-emotion".into(),
        items.clone(),
    )?;
    let ready = seed.ready_mut().unwrap();
    let person = ready.state.people.get_mut(2).unwrap();
    for (at, value) in [(0, 37i32), (4, 100), (12, 9999)] {
        person.prefix_mut()[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    person.prefix_mut()[0x24] = 80;
    person.prefix_mut()[0x54] = 3;
    person.prefix_mut()[0x7a..0x7c].copy_from_slice(&(-25i16).to_le_bytes());
    let tables = crate::combat::assets::BattleSourceTables {
        item_parameters: items,
        ..Default::default()
    };
    let order = BattleOrder {
        character: 2,
        instance: 1,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags: OrderFlags((1 << 26) | 1),
    };
    let parameters = BattleParameters::initialize(order, Some(person), &tables)?;
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.battle.tables = Some(std::sync::Arc::new(tables));
    world.battle.managers_present = true;
    let id = world
        .battle_make_character(&mut NoAssets, None, order, None)?
        .unwrap();
    world.battle.plugins.get_mut(&id).unwrap().ids[3] = 0x401;
    world.battle.character_mut(id).unwrap().hp_writable = true;
    world.battle.parameters.insert(id, parameters);
    let person = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    person.prefix_mut()[..4].copy_from_slice(&66i32.to_le_bytes());
    person.prefix_mut()[0x24] = 29;
    person.prefix_mut()[0x54] = 4;
    person.prefix_mut()[0x7a..0x7c].copy_from_slice(&77i16.to_le_bytes());
    let mut random = EngineRandom::from_seed(9);
    world.battle_delete_character_with_random(&mut NoAssets, None, id, true, Some(&mut random))?;
    let person = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(2)
        .unwrap();
    assert_eq!(
        i32::from_le_bytes(person.prefix()[..4].try_into().unwrap()),
        66
    );
    assert_eq!((person.prefix()[0x24], person.prefix()[0x54]), (29, 4));
    assert_eq!(
        i16::from_le_bytes(person.prefix()[0x7a..0x7c].try_into().unwrap()),
        231
    );
    assert!(world.battle.character(id).is_none());
    assert!(
        world.actors.get(id).is_some(),
        "field ownership survives keep_field deletion"
    );
    Ok(())
}

fn camp_combo_fixture() -> io::Result<(World, ActorId, crate::flags::EventFlags)> {
    use lycoris_formats::apc::{ApcFile, ApcLimits};
    use std::sync::Arc;
    let mut items = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    items[28 + 0x14] = 1 << 4;
    items[28 + 0x18] = (1 << 7) | (9 << 3);
    let items: Arc<[u8]> = Arc::from(items);
    let mut seed =
        crate::game_state::SessionSeed::blank(GameBuild::Usa, "Camp-combo".into(), items.clone())?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("Camp combo seed absent"))?;
    ready.state.config.set_current_character(1);
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    let person = ready.state.people.get_mut(1).unwrap();
    person.prefix_mut()[0x77] = 17;
    person.inventory.second[0] = crate::inventory::ItemInfo([1, 0, 1, 1]);
    let presets = [
        [146, 150, 154, 158, 162],
        [166, 170, 174, 178, 182],
        [186, 190, 194, 198, 202],
        [206, 210, 214, 218, 222],
    ];
    set_combo_flags(&mut ready.state.flags, presets[0], [0, 1, 2, 15, 15]);
    let flags = ready.state.flags.clone();
    // A wildcard style group must use the requested tag's style when
    // reflecting its five combo bytes, rather than the authored wildcard0.
    let group_len = 12 + 12 + 3 * (16 + 0x3c);
    let mut bytes = vec![0; 0x40 + group_len];
    bytes[..4].copy_from_slice(b"0CPA");
    bytes[4..8].copy_from_slice(&0x0002_0a00u32.to_le_bytes());
    bytes[8..10].copy_from_slice(&1u16.to_le_bytes());
    bytes[0x10..0x14].copy_from_slice(&0x20u32.to_le_bytes());
    bytes[0x23..0x30].copy_from_slice(&[5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65]);
    bytes[0x43] = 28;
    bytes[0x44] = 3;
    bytes[0x45..0x4a].copy_from_slice(&[0, 1, 2, 255, 255]);
    bytes[0x4a..0x4c].copy_from_slice(&(group_len as u16).to_le_bytes());
    bytes[0x4c..0x58].copy_from_slice(&[25, 26, 27, 11, 12, 13, 21, 22, 23, 31, 32, 33]);
    for index in 0..3 {
        let set = 0x58 + index * (16 + 0x3c);
        bytes[set..set + 2].copy_from_slice(&(25u16 + index as u16).to_le_bytes());
        bytes[set + 2] = 1;
        bytes[set + 7] = 3;
        let parameter = set + 16;
        bytes[parameter + 8..parameter + 10].copy_from_slice(&100u16.to_le_bytes());
        bytes[parameter + 10..parameter + 12].copy_from_slice(&90u16.to_le_bytes());
        bytes[parameter + 15] = 1;
        bytes[parameter + 0x14..parameter + 0x18].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let file = Arc::new(ApcFile::parse(&bytes, ApcLimits::default())?);
    let tables = crate::combat::assets::BattleSourceTables {
        item_parameters: items,
        hero_combo_presets: presets,
        attacks: vec![None, Some(file)],
        ..Default::default()
    };
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.battle.tables = Some(Arc::new(tables));
    let hero = shell(&mut world, 1)?;
    world.actors.get_mut(hero).unwrap().modelling_selector = Some(1);
    world.battle.plugins.get_mut(&hero).unwrap().ids[3] = 0x401;
    let order = world.battle.character(hero).unwrap().order;
    let parameters = BattleParameters::initialize(
        order,
        world.session_seed.as_ref().unwrap().state.people.get(1),
        world.battle.tables.as_ref().unwrap(),
    )?;
    assert_eq!(parameters.weapon_class, 1);
    world.battle.parameters.insert(hero, parameters);
    world.battle_attach_attack_parameters_with_flags(hero, Some(&flags))?;
    Ok((world, hero, flags))
}

fn set_combo_flags(flags: &mut crate::flags::EventFlags, bases: [u16; 5], ids: [u8; 5]) {
    for (base, id) in bases.into_iter().zip(ids) {
        for bit in 0..4 {
            flags.set(u32::from(base) + bit, id & (1 << bit) != 0);
        }
    }
}

#[test]
fn battle_camp_tec_decide_pad_refreshes_the_live_combo_on_the_next_work_once() -> io::Result<()> {
    let (mut world, hero, mut flags) = camp_combo_fixture()?;
    flags.set(220, true);
    let mut costs = [255; 12];
    costs[0] = 1;
    costs[1] = 1;
    costs[2] = 2;
    world.camp_technique_costs.insert((1, 17, 1), costs);
    world.camp_hero_skill_requirements = Some([[0; 11]; 4]);
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.confirm());
    assert!(world.game_mode.menu.start_status_party(1, 0));
    assert!(world.game_mode.menu.start_status_personal(1));
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 7;
    world.refresh_camp_presentations(None)?;
    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.attack_parameter = 2;
    plugin.runtime_set_flags.insert(25, 1);
    let selection = plugin.ai_aux.attack_select.clone();
    let mut interpreter = Interpreter::new(flags, EngineRandom::from_seed(9));
    let press = |pressed| crate::pad::Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.0)?;
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .tec
            .unwrap()
            .list_working
    );
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.0)?;
    assert_eq!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .tec
            .unwrap()
            .edit
            .count,
        1
    );
    world.run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::UP, 0, 1.0)?;
    assert_eq!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .tec
            .unwrap()
            .row,
        10
    );
    for _ in 0..6 {
        world.run_application_mode(&mut interpreter, press(0), 1.0)?;
    }
    let saved = crate::checkpoint::WorldState::capture(&world);
    let saved_flags = interpreter.flags.clone();
    let saved_random = interpreter.random.clone();
    let run = |world: &mut World, interpreter: &mut Interpreter| -> io::Result<()> {
        world.run_application_mode(interpreter, press(crate::pad::CROSS), 1.0)?;
        assert!(
            !world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .tec
                .unwrap()
                .list_working
        );
        assert_eq!(
            world.battle.character(hero).unwrap().action.combo,
            [0, 1, 2, 255, 255],
            "DecideTec writes flags before the parent Work callback"
        );
        world.run_application_mode(interpreter, press(0), 1.0)?;
        assert_eq!(
            world.battle.character(hero).unwrap().action.combo,
            [0, 255, 255, 255, 255]
        );
        assert_eq!(
            world.battle.plugins[&hero]
                .catalog
                .compensation_frames
                .len(),
            1
        );
        assert_eq!(
            world.battle.plugins[&hero].catalog.compensation_frames[&(0, 0)],
            11
        );
        // The source callback is reflection, not an APC reattachment.
        assert_eq!(world.battle.plugins[&hero].attack_parameter, 2);
        assert_eq!(world.battle.plugins[&hero].runtime_set_flags[&25], 1);
        assert_eq!(world.battle.plugins[&hero].ai_aux.attack_select, selection);
        for _ in 0..11 {
            world.run_application_mode(interpreter, press(0), 1.0)?;
        }
        assert!(world.game_mode.menu.status_personal.unwrap().tec.is_none());
        assert_eq!(
            world.battle.character(hero).unwrap().action.combo,
            [0, 255, 255, 255, 255]
        );
        Ok(())
    };
    run(&mut world, &mut interpreter)?;
    saved.restore(&mut world)?;
    let mut replay = Interpreter::new(saved_flags, saved_random);
    run(&mut world, &mut replay)?;
    assert_eq!(replay.random, interpreter.random);
    Ok(())
}

struct ActionApproachQuery;
impl crate::combat::movement::MovementQuery for ActionApproachQuery {
    fn target(&self, _: ActorId) -> Option<crate::combat::movement::MovementTarget> {
        None
    }
    fn steer(
        &self,
        _: crate::combat::movement::SteeringQuery,
    ) -> io::Result<crate::combat::movement::Steering> {
        Ok(crate::combat::movement::Steering {
            direction: [0.0, 0.0, 1.0],
            detour_count: 0,
        })
    }
    fn approach(
        &self,
        _: ActorId,
        _: ActorId,
        _: bool,
    ) -> io::Result<crate::combat::movement::ApproachGeometry> {
        Err(io::Error::other(
            "point/direction fixture unexpectedly queried approach geometry",
        ))
    }
    fn special_stop(&self, _: ActorId, _: ActorId) -> io::Result<bool> {
        Err(io::Error::other(
            "point/direction fixture unexpectedly queried SpecialStop",
        ))
    }
    fn floor_height(&self, _: ActorId, _: [f32; 3]) -> io::Result<f32> {
        Ok(0.0)
    }
}

#[test]
fn action_waits_for_a_new_move_even_when_the_last_request_arrived() -> io::Result<()> {
    use crate::combat::{
        action::{ActionParameters, AttackRequest},
        movement::{MovementFacts, MovementKind, MovementRequest},
    };
    for (selected, kind) in [(0x501, MovementKind::Ground), (0x502, MovementKind::Flying)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let owner = motion_fixture(&mut world)?;
        let target = shell(&mut world, 2)?;
        let plugin = world.battle.plugins.get_mut(&owner).unwrap();
        plugin.ids[4] = selected;
        plugin.movement = MovementState::new(kind);
        plugin.movement.suitable_distance = 1.0;
        let movement_facts = MovementFacts {
            owner,
            position: [0.0; 3],
            public_status: 1,
            holding_target: false,
            sync: 1.0,
        };
        plugin.movement.start(
            owner,
            MovementRequest::Point {
                point: [0.0; 3],
                mode: -1,
                magnitude: 1.0,
                angle_offset: 0.0,
                flags: 0,
            },
            0.0,
        )?;
        plugin
            .movement
            .process(movement_facts, &ActionApproachQuery)?;
        assert_eq!(plugin.movement.result, MovementResult::Arrived);
        assert!(!plugin.movement.is_moving());
        plugin.approach_result = ApproachStatus::Arrived;
        plugin.movement.start(
            owner,
            MovementRequest::Direction {
                mode: -1,
                magnitude: 1.0,
                yaw: 0.0,
                flags: 0,
            },
            0.0,
        )?;
        assert_eq!(plugin.movement.result, MovementResult::Arrived);
        let facts = ActionFrameFacts {
            target: Some(target),
            approach: plugin.action_approach_status()?,
            ..ActionFrameFacts::default()
        };
        assert_eq!(facts.approach, ApproachStatus::Moving);
        let mut source = plugin.catalog.clone();
        source.attacks.insert(
            25,
            crate::combat::action::AttackProperties {
                class: 0,
                target_filter: 3,
                script: 0,
            },
        );
        let mut action = ActionState::new(true, [0, 1, 2, 3, 0xff], 4);
        action.kind = 1;
        action.base_status = 1;
        let parameters = ActionParameters {
            live: true,
            volty: 100,
            ..ActionParameters::default()
        };
        action.do_attack(AttackRequest::NextCombo, Some(target), parameters, &source)?;
        let mut random = EngineRandom::from_seed(7);
        let before = random.clone();
        let effects = action.advance(facts, parameters, &source, &mut random)?;
        assert_eq!(action.attack_phase, 1);
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
        );
        assert_eq!(random, before);
    }
    Ok(())
}

#[test]
fn explicit_stop_with_retained_running_result_aborts_attack_and_charge() -> io::Result<()> {
    use crate::combat::{
        action::{ActionParameters, AttackRequest},
        movement::{MovementFacts, MovementKind, MovementRequest},
    };
    for (selected, kind) in [(0x501, MovementKind::Ground), (0x502, MovementKind::Flying)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let owner = motion_fixture(&mut world)?;
        let target = shell(&mut world, 2)?;
        let plugin = world.battle.plugins.get_mut(&owner).unwrap();
        plugin.ids[4] = selected;
        plugin.movement = MovementState::new(kind);
        plugin.movement.start(
            owner,
            MovementRequest::Direction {
                mode: -1,
                magnitude: 1.0,
                yaw: 0.0,
                flags: 0,
            },
            0.0,
        )?;
        plugin.movement.process(
            MovementFacts {
                owner,
                position: [0.0; 3],
                public_status: 1,
                holding_target: false,
                sync: 1.0,
            },
            &ActionApproachQuery,
        )?;
        assert_eq!(plugin.movement.result, MovementResult::Moving);
        plugin.approach_result = ApproachStatus::Moving;
        plugin.movement.stop();
        assert_eq!(plugin.movement.result, MovementResult::Moving);
        let facts = ActionFrameFacts {
            target: Some(target),
            approach: plugin.action_approach_status()?,
            ..ActionFrameFacts::default()
        };
        assert_eq!(facts.approach, ApproachStatus::Failed);
        let mut source = plugin.catalog.clone();
        for motion in [14, 25] {
            source.attacks.insert(
                motion,
                crate::combat::action::AttackProperties {
                    class: 0,
                    target_filter: 3,
                    script: 0,
                },
            );
        }
        let parameters = ActionParameters {
            live: true,
            luck: 200,
            volty: 100,
            ..ActionParameters::default()
        };
        for magic in [false, true] {
            let mut action = ActionState::new(true, [0, 1, 2, 3, 0xff], 4);
            action.kind = 1;
            action.base_status = 1;
            let mut random = EngineRandom::from_seed(7);
            if magic {
                action.do_magic_charge(1, Some(target), parameters, &source, &mut random)?;
                assert_eq!(action.charge_state, 1);
            } else {
                action.do_attack(AttackRequest::NextCombo, Some(target), parameters, &source)?;
                assert_eq!(action.attack_phase, 1);
            }
            let before = random.clone();
            let effects = action.advance(facts, parameters, &source, &mut random)?;
            assert_eq!((action.attack_phase, action.charge_state), (0, 0));
            assert_eq!(action.attack_target, None);
            assert!(effects.contains(&ActionEffect::StopMovement));
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
            );
            assert_eq!(random, before);
        }
    }
    Ok(())
}

#[test]
fn selected_avert_bit_zero_abandons_at_180_and_exempts_the_controlled_hero() -> io::Result<()> {
    use crate::combat::{
        action::{ActionParameters, AttackRequest},
        movement::{MovementKind, MovementRequest},
    };
    for (selected, kind) in [(0x501, MovementKind::Ground), (0x502, MovementKind::Flying)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let owner = motion_fixture(&mut world)?;
        let target = shell(&mut world, 2)?;
        let plugin = world.battle.plugins.get_mut(&owner).unwrap();
        plugin.ids[4] = selected;
        plugin.movement = MovementState::new(kind);
        plugin.movement.start(
            owner,
            MovementRequest::Direction {
                mode: -1,
                magnitude: 1.0,
                yaw: 0.0,
                flags: 0,
            },
            0.0,
        )?;
        let mut source = plugin.catalog.clone();
        for motion in [14, 25] {
            source.attacks.insert(
                motion,
                crate::combat::action::AttackProperties {
                    class: 0,
                    target_filter: 3,
                    script: 0,
                },
            );
        }
        let parameters = ActionParameters {
            live: true,
            luck: 200,
            volty: 100,
            ..ActionParameters::default()
        };
        for avert in [2, 1, 3] {
            plugin.movement.detour_count = avert;
            let detouring = plugin.action_detouring()?;
            assert_eq!(detouring, avert & 1 != 0);
            for hero in [false, true] {
                for magic in [false, true] {
                    let mut action = ActionState::new(hero, [0, 1, 2, 3, 0xff], 4);
                    action.kind = 1;
                    action.base_status = 1;
                    let mut random = EngineRandom::from_seed(7);
                    if magic {
                        action.do_magic_charge(
                            1,
                            Some(target),
                            parameters,
                            &source,
                            &mut random,
                        )?;
                    } else {
                        action.do_attack(
                            AttackRequest::NextCombo,
                            Some(target),
                            parameters,
                            &source,
                        )?;
                    }
                    // Hero skips this timer entirely, including its reset.
                    // Landscape-only avoidance must discard a previous
                    // character-detour timer, independently of movement.
                    if hero || avert == 2 {
                        action.detour_time = 170.0;
                    }
                    let before = random.clone();
                    let facts = ActionFrameFacts {
                        target: Some(target),
                        approach: plugin.action_approach_status()?,
                        detouring,
                        delta: 179.0,
                        ..ActionFrameFacts::default()
                    };
                    let effects = action.advance(facts, parameters, &source, &mut random)?;
                    assert_eq!(
                        (action.attack_phase, action.charge_state),
                        if magic { (0, 1) } else { (1, 0) }
                    );
                    assert!(!effects.contains(&ActionEffect::StopMovement));
                    assert_eq!(
                        action.detour_time,
                        if hero {
                            170.0
                        } else if avert == 2 {
                            0.0
                        } else {
                            179.0
                        }
                    );
                    let effects = action.advance(
                        ActionFrameFacts {
                            delta: 1.0,
                            ..facts
                        },
                        parameters,
                        &source,
                        &mut random,
                    )?;
                    if !hero && detouring {
                        assert_eq!(action.detour_time, 180.0);
                        assert_eq!((action.attack_phase, action.charge_state), (0, 0));
                        assert!(effects.contains(&ActionEffect::StopMovement));
                    } else {
                        assert_eq!(
                            (action.attack_phase, action.charge_state),
                            if magic { (0, 1) } else { (1, 0) }
                        );
                        assert!(!effects.contains(&ActionEffect::StopMovement));
                        assert_eq!(action.detour_time, if hero { 170.0 } else { 0.0 });
                    }
                    assert!(
                        !effects
                            .iter()
                            .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
                    );
                    assert_eq!(random, before);
                }
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct EquipmentReloadAssets {
    requests: Vec<(u16, u8, u16)>,
}

impl EventAssets for EquipmentReloadAssets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        selector: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        self.requests.push((character, kind, selector));
        Ok(((character == 1 && kind == 3 && [1, 3].contains(&selector))
            || (character == 3001 && kind == 0 && selector == 1))
            .then_some(crate::character_files::SourceSpan {
                disk: 2038,
                offset: u64::from(selector) * 64,
                length: 40,
            }))
    }
}

fn equipment_reload_fixture() -> io::Result<(World, ActorId, Interpreter)> {
    let (mut world, hero, flags) = camp_combo_fixture()?;
    world.battle.character_mut(hero).unwrap().order.placement_c = 1;
    let actor = world.actors.get_mut(hero).unwrap();
    actor.data_attached = true;
    actor.shared_model_load = Some(0);
    actor.set_animation_slot(0, 0xc01);
    // A settled battle slot owns its source. A local detach keeps a pending
    // source-null selector; that is a different lifecycle.
    actor.anim.set_data_attached();
    actor.animation.loaded_sources[0] = Some(std::sync::Arc::from(&b"Kods\0\0\0\0"[..]));
    actor.halt_mask = 1;
    actor.set_local_position(crate::placement::Vector3 {
        x: 13.0,
        y: 17.0,
        z: 19.0,
    });
    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.ids[1] = 0x201;
    plugin.loader_started = true;
    plugin.loader_status = 4;
    plugin.loader_action_stage = 3;
    plugin.loader_animation_type = 2;
    plugin.loader_animation_lists = [1, 0];
    Ok((
        world,
        hero,
        Interpreter::new(flags, EngineRandom::from_seed(91)),
    ))
}

#[test]
fn initial_battle_loader_promotes_equipped_hidden_weapon_and_waits_for_its_model() -> io::Result<()>
{
    let (mut world, hero, mut interpreter) = equipment_reload_fixture()?;
    let items = std::sync::Arc::make_mut(
        &mut world
            .session_seed
            .as_mut()
            .unwrap()
            .resources
            .item_parameters,
    );
    items[28..30].copy_from_slice(&3001u16.to_le_bytes());
    let mut assets = EquipmentReloadAssets::default();
    world.display_equipment_owned_with_scripts(&mut assets, None, hero, &[1], 1, 2)?;
    assert!(
        world
            .equipment_lists
            .get(usize::from(hero.index))
            .unwrap()
            .elements()[0]
            .models[0]
            .character
            .is_none()
    );
    world.battle.plugins.get_mut(&hero).unwrap().loader_started = false;
    world.battle_loader_run(&mut assets, Some(&mut interpreter), hero)?;
    let child = world
        .equipment_lists
        .get(usize::from(hero.index))
        .unwrap()
        .elements()[0]
        .models[0]
        .character
        .unwrap();
    assert_eq!(world.actors.get(child).unwrap().number, 3001);
    assert_eq!(world.actors.get(child).unwrap().shared_model_load, Some(1));
    assert!(!world.actors.get(child).unwrap().data_attached);
    assert_eq!(
        world.battle.plugins[&hero].loader_status, 1,
        "child read gates parent readiness"
    );
    world.battle_loader_run(&mut assets, Some(&mut interpreter), hero)?;
    assert_eq!(
        world
            .equipment_lists
            .get(usize::from(hero.index))
            .unwrap()
            .elements()[0]
            .models[0]
            .character,
        Some(child)
    );
    assert_eq!(
        world
            .actors
            .iter()
            .filter(|actor| actor.number == 3001)
            .count(),
        1
    );
    Ok(())
}

fn collision_lifecycle_fixture() -> io::Result<(World, ActorId)> {
    use crate::animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = shell(&mut world, 1)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.attach_move_collision_classes()?;
    actor.model_load = crate::actors::ModelLoadState::Idle;
    actor.shared_model_load = Some(0);
    actor.floor.attribute = 0xffc0_0040;
    actor.animation.collision_fields =
        CollisionRuntimeState::from_layout(CollisionControllerLayout {
            handler_present: true,
            nodes: vec![CollisionNode {
                volume_index: 0,
                volume_channel: 4,
                broad_channel: 0x24,
                last_sibling: true,
                sphere_words: [0, 0, 0, 8.0f32.to_bits()],
                ..Default::default()
            }],
            volume_count: 1,
            volume_words: vec![[
                8.0f32.to_bits(),
                8.0f32.to_bits(),
                8.0f32.to_bits(),
                0x21,
                0,
                0,
                0,
                8.0f32.to_bits(),
            ]],
        })?;
    world.battle_sync_actor_facts(id)?;
    Ok((world, id))
}

#[test]
fn collision_model_change_defers_only_flags_until_ready_and_checkpoint_replays_once()
-> io::Result<()> {
    let (mut world, id) = collision_lifecycle_fixture()?;
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x601, 0)?;
    assert_eq!(world.battle_attach_character(&mut NoAssets, None, id)?, 0);
    world.battle_set_collision_area(id, 90.0, 0.25)?;
    world.actors.get_mut(id).unwrap().floor.attribute = 0xffc0_0040;
    let plugin = world.battle.plugins.get_mut(&id).unwrap();
    plugin.ids[1] = 0x201;
    plugin.loader_started = true;
    plugin.loader_status = 1;
    world.actors.get_mut(id).unwrap().shared_model_load = Some(4);
    world.battle_collision_modeling_changed(id)?;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected = None;
    for _ in 0..2 {
        assert!(
            world.battle_collision_process_ready(id)?,
            "own phase4 remains eligible"
        );
        assert!(world.battle.plugins[&id].collision_model_changed);
        assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0xffc0_0040);
        world.actors.get_mut(id).unwrap().shared_model_load = Some(0);
        world.battle_loader_run(&mut NoAssets, None, id)?;
        assert_eq!(world.battle_attach_character(&mut NoAssets, None, id)?, 0);
        assert_eq!(world.battle.character(id).unwrap().attach_status, 3);
        assert!(world.battle_collision_process_ready(id)?);
        assert!(world.battle.plugins[&id].collision_model_changed);
        world.battle_loader_run(&mut NoAssets, None, id)?;
        assert_eq!(world.battle.character(id).unwrap().attach_status, 4);
        assert!(world.battle_collision_process_ready(id)?);
        assert!(!world.battle.plugins[&id].collision_model_changed);
        assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x003f_018f);
        assert_eq!(
            world.battle.character(id).unwrap().collision.attack_angle,
            0.25
        );
        assert_eq!(
            world
                .actors
                .get(id)
                .unwrap()
                .animation
                .collision_fields
                .volumes()[0][7],
            90.0f32.to_bits(),
            "ModelingChanged invokes InitCollisionFlag, not Attach's size reset"
        );
        world.actors.get_mut(id).unwrap().floor.attribute |= 0x0080_0000;
        assert!(world.battle_collision_process_ready(id)?);
        assert_ne!(
            world.actors.get(id).unwrap().floor.attribute & 0x0080_0000,
            0
        );
        let digest = world.seeded_digest("collision-model-change".into());
        if let Some(expected) = &expected {
            assert_eq!(&digest, expected);
        } else {
            expected = Some(digest);
        }
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn standard_collision_publishes_stationary_super_armour_before_attack_filter() -> io::Result<()> {
    use crate::movement::battle_floor::{
        BattleBody, BattleGroundQuery, BattleHeight, character_run_battle,
    };
    struct NoGround;
    impl BattleGroundQuery for NoGround {
        fn battle_height(&mut self, _: [f32; 3]) -> io::Result<BattleHeight> {
            Err(io::Error::other("contact-only fixture queried terrain"))
        }
    }

    let (mut world, id) = collision_lifecycle_fixture()?;
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x601, 0)?;
    world.battle_attach_character(&mut NoAssets, None, id)?;
    world.battle.plugins.get_mut(&id).unwrap().ids[2] = 0x301;
    world.battle.character_mut(id).unwrap().action.super_armour = true;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(91),
    );
    assert_eq!(
        world.battle.character(id).unwrap().collision.attribute & 0xffc0_0000,
        0,
        "the writer must run even without an active attack window"
    );
    world.battle_collision_run(&mut NoAssets, &mut interpreter, id)?;
    assert!(world.actors.get(id).unwrap().floor.battle.no_hit_back);

    let input = crate::movement::FloorInput {
        sync_count: 1.0,
        world_position: [0.0; 3],
        differ: [0.0; 3],
        yaw: 0.0,
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.floor.landscape_follow = false;
    let own = BattleBody {
        slot: usize::from(id.index),
        position: input.world_position,
        radius: actor.animation.collision_fields.move_collision_radius(),
        eligible: true,
        team: Some(0),
        teammate_collision_disabled: false,
    };
    assert_eq!(own.radius, 8.0);
    let other = BattleBody {
        slot: own.slot + 1,
        position: [3.0, 0.0, 0.0],
        team: Some(1),
        ..own
    };
    let held = character_run_battle(
        &mut actor.floor,
        &input,
        own,
        &[other],
        false,
        false,
        &[],
        &mut NoGround,
    )?;
    assert!(actor.floor.battle.contact);
    assert_eq!(held.differ, [0.0; 3]);

    // This is the near-stationary gate, not general collision immunity:
    // appreciable incoming motion still takes the ordinary push correction.
    let moving = crate::movement::FloorInput {
        differ: [1.0, 0.0, 0.0],
        ..input
    };
    let corrected = character_run_battle(
        &mut actor.floor,
        &moving,
        own,
        &[other],
        false,
        false,
        &[],
        &mut NoGround,
    )?;
    assert_eq!(corrected.world_position, [-14.0, 0.0, 0.0]);

    world.battle.character_mut(id).unwrap().action.super_armour = false;
    world.battle_collision_run(&mut NoAssets, &mut interpreter, id)?;
    let actor = world.actors.get_mut(id).unwrap();
    assert!(!actor.floor.battle.no_hit_back);
    let released = character_run_battle(
        &mut actor.floor,
        &input,
        own,
        &[other],
        false,
        false,
        &[],
        &mut NoGround,
    )?;
    assert_eq!(released.world_position, [-14.0, 0.0, 0.0]);
    Ok(())
}

fn item_target_fixture() -> io::Result<(World, ActorId, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = shell(&mut world, 1)?;
    let enemy = shell(&mut world, 1009)?;
    world.battle.tables = Some(std::sync::Arc::new(
        crate::combat::assets::BattleSourceTables {
            item_parameters: std::sync::Arc::from(vec![0u8; 28]),
            ..Default::default()
        },
    ));
    let character = world.battle.character_mut(owner).unwrap();
    character.target = Some(enemy);
    character.action.kind = 1;
    character.action.base_status = 1;
    character.action.animation_type = 2;
    Ok((world, owner, enemy))
}

#[test]
fn item_recipient_does_not_replace_the_users_combat_target() -> io::Result<()> {
    use crate::combat::action::ItemUse;
    for target_type in [1, 3, 4] {
        let (mut world, owner, enemy) = item_target_fixture()?;
        let recipient = (target_type == 3).then_some(owner);
        let request = ItemUse {
            number: 0,
            target_type,
            motion_variant: 0,
            target: recipient,
            revive_identity: (target_type == 4).then_some((2, 0)),
        };
        let mut random = EngineRandom::from_seed(17);
        assert_eq!(
            world.battle_use_item(&mut NoAssets, owner, request, &mut random)?,
            0
        );
        let character = world.battle.character(owner).unwrap();
        assert_eq!(
            character.target,
            Some(enemy),
            "item target type{target_type}"
        );
        assert_eq!(character.action.attack_target, recipient);
        assert_eq!(character.action.item.unwrap().target, recipient);
        assert_eq!(character.action.item_state, 2);
    }
    Ok(())
}

#[test]
fn fresh_base_parameter_uses_constant_damage_getters() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = shell(&mut world, 4256)?;
    assert_eq!(world.battle.plugins[&actor].ids[3], 0x400);
    let character = world.battle.character(actor).unwrap();
    // The base character's getters return 1 for all six numeric stats; the two
    // element getters return 0. This is independent of source model data.
    assert_eq!(
        character.damage_stats,
        DamageStats {
            level: 1,
            luck: 1,
            avoidance: 1,
            attack: 1,
            defence: 1,
            dexterous: 1,
            equipment_element: 0,
            defence_element: 0,
        }
    );
    assert_eq!((character.hp, character.hp_max), (1, 1));
    assert!(!character.hp_writable);
    assert!(!character.volty_enabled);
    Ok(())
}

#[test]
fn deletion_notifies_every_other_slot_in_ascending_order() -> io::Result<()> {
    // Deleting a battle character walks the manager's slots from slot 0 and
    // skips the deleted slot.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let first = shell(&mut world, 1)?;
    let second = shell(&mut world, 2)?;
    let third = shell(&mut world, 3)?;
    let mut rows = world.battle.characters.clone();
    rows.reverse();
    assert_eq!(
        deletion_notification_order(&rows, second),
        vec![first, third]
    );
    Ok(())
}

#[test]
fn suck_goal_turns_the_radius_by_fast_sincos_of_the_libm_bearing() {
    // The suck start bears with atan2f and turns with the fast sincos, not the precise one.
    let [cos, sin] =
        crate::particles::math::fast_sincos(crate::world::fall_ground::atan2f(3.0, 4.0));
    let goal = suck_goal_plane([3.0, 1.0, 4.0], 30.0);
    assert_eq!(
        goal[0].to_bits(),
        crate::fall_control::ee::mul(30.0, sin).to_bits()
    );
    assert_eq!(
        goal[2].to_bits(),
        crate::fall_control::ee::mul(30.0, cos).to_bits()
    );
}

#[test]
fn deleted_holder_only_releases_its_hermite_controller() -> io::Result<()> {
    // Deleting the holder only releases its Hermite controller; the suck is not ended.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let holder = shell(&mut world, 1)?;
    let victim = shell(&mut world, 2)?;
    let controller = world.battle.progression.hermite.allocate()?.unwrap();
    world
        .battle
        .plugins
        .get_mut(&holder)
        .unwrap()
        .grab_connection = Some(super::BattleGrabConnection {
        target: victim,
        offset: [0.0; 3],
        controller: Some(controller),
        time: 0.0,
    });
    world.battle_release_deleted_grab(holder)?;
    assert!(world.battle.plugins[&holder].grab_connection.is_none());
    assert!(
        world
            .battle
            .progression
            .hermite
            .release(controller)
            .is_err()
    );
    Ok(())
}

#[test]
fn stand_floor_probe_refuses_rejected_and_marked_floors() {
    use crate::world::fall_ground::BackgroundPayload;
    let floor = BackgroundPayload::reset(false);
    assert!(!stand_floor_refused(Some(floor)));
    assert!(stand_floor_refused(Some(BackgroundPayload::reset(true))));
    for (mark, refused) in [(0x40, true), (0x80, true), (0x20, false)] {
        let mut marked = floor;
        marked.words_1430_145f[0] = mark;
        assert_eq!(stand_floor_refused(Some(marked)), refused);
    }
    assert!(
        stand_floor_refused(None),
        "the initial background state is a rejection"
    );
}

#[test]
fn a_dead_stander_falls_in_place_and_keeps_its_own_yaw() -> io::Result<()> {
    use crate::combat::action::ActionAnimationEvent;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .catalog
        .motions
        .insert(16);
    world.actors.get_mut(id).unwrap().fall = Some(crate::fall_control::FallController::fresh());
    let character = world.battle.character_mut(id).unwrap();
    character.hp_writable = true;
    character.hp = 0;
    character.action.damage_yaw = 2.0;
    let mut random = EngineRandom::from_seed(9);
    let before = random.clone();
    world.battle_dead_stander_fall(&mut NoAssets, id, &mut random)?;
    let action = &world.battle.character(id).unwrap().action;
    assert_eq!(action.pending_kind, Some(17));
    assert_eq!(
        action.damage_yaw, 0.0,
        "no model faces yaw zero, front side"
    );
    let fall = world.actors.get(id).unwrap().fall.as_ref().unwrap();
    assert_eq!(fall.flags & 12, 12);
    assert!(fall.inertia.to_f32()[..3].iter().all(|lane| *lane == 0.0));
    assert_eq!(random, before);
    // Once the damage kind runs the body no longer stands idle.
    let catalog = world.battle.plugins[&id].action_catalog();
    let character = world.battle.character_mut(id).unwrap();
    let parameters = character.action_parameters();
    character.action.apply_animation_event(
        ActionAnimationEvent::ChangeKind(16),
        parameters,
        &catalog,
    )?;
    assert!(!character.action.dead_stander(parameters));
    character.action.damage_yaw = 3.0;
    world.battle_dead_stander_fall(&mut NoAssets, id, &mut random)?;
    assert_eq!(world.battle.character(id).unwrap().action.damage_yaw, 3.0);
    Ok(())
}

#[test]
fn hit_cure_deletes_a_control_with_no_effect_behind_it() -> io::Result<()> {
    use crate::combat::{ailments::AilmentControl, collision::HitEvent};
    for writable in [true, false] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let attacker = shell(&mut world, 2)?;
        let victim = motion_fixture(&mut world)?;
        world.battle.character_mut(victim).unwrap().hp_writable = writable;
        world
            .battle
            .ailments
            .insert(victim, AilmentControl::new(3, false)?);
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(9),
        );
        world.battle_apply_hit_events(
            &mut NoAssets,
            &mut interpreter,
            attacker,
            victim,
            &[HitEvent::ClearAilment { victim }],
        )?;
        assert_eq!(world.battle.ailments.contains_key(&victim), !writable);
    }
    Ok(())
}

/// Mod feature `kh2-combo`: the battle's end takes the pad from Jack (control
/// 0x100, plugins locked), but KH2 keeps him while a move holds him, with
/// every button released, so a jump falls and lands instead of hanging in
/// the air. Once nothing holds him KH2 lets go.
#[test]
fn kh2_jack_plays_out_his_move_after_the_battle_end_takes_the_pad() -> io::Result<()> {
    use crate::combat::kh2_combo::{Data, Flight, Keyblades, State};
    let (mut world, hero, _) = camp_combo_fixture()?;
    world.set_kh2_combo(Some(Data {
        motions: Vec::new(),
        limit: 3,
        defense: None,
        air: None,
        levels: None,
        support: None,
        cues: Default::default(),
        trail: None,
        casters: None,
        shapes: Default::default(),
        knock: None,
        keyblade: Some(Keyblades {
            class: 1,
            set: 1,
            outfit_set: 1,
            first_item: 1,
            last_item: 1,
            base_class: 1,
        }),
        keyblade_sets: Default::default(),
        magic: None,
        limit_attack: None,
        ether: None,
        scan: None,
    }));
    world.battle.character_mut(hero).unwrap().controlled_hero = true;
    let gliding = State {
        flight: Some(Flight {
            stick: [1.0, 0.0],
            jump_held: true,
            glide_held: true,
            ..Flight::default()
        }),
        square_held: true,
        ..State::default()
    };
    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.ids[0] = 0x101;
    plugin.kh2_combo = Some(gliding.clone());
    assert!(world.kh2_combo_owner(hero));
    assert!(!world.kh2_combo_settling(hero));
    // The pad still drives him: his input stays his own.
    world.kh2_combo_settle_input(hero);
    assert_eq!(world.battle.plugins[&hero].kh2_combo, Some(gliding));

    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.ids[0] = 0x100;
    plugin.activation_locked = true;
    assert!(world.kh2_combo_owner(hero));
    assert!(world.kh2_combo_settling(hero));
    world.kh2_combo_settle_input(hero);
    let state = world.battle.plugins[&hero].kh2_combo.clone().unwrap();
    let flight = state.flight.unwrap();
    assert_eq!(flight.stick, [0.0; 2]);
    assert!(!flight.jump_held && !flight.glide_held && !state.square_held);

    // Down and standing: nothing holds him, so KH2 lets go.
    world.battle.plugins.get_mut(&hero).unwrap().kh2_combo = Some(State::default());
    assert!(!world.kh2_combo_owner(hero));
    // The pad taken away mid-battle is not the battle's end.
    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.activation_locked = false;
    plugin.kh2_combo = Some(State {
        motion: Some(0),
        ..State::default()
    });
    assert!(!world.kh2_combo_owner(hero));
    Ok(())
}
