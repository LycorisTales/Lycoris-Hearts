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
fn stand_placement_uses_only_the_attached_primary_landscape_and_native_missing_default()
-> io::Result<()> {
    use crate::{
        background::{BackgroundSlot, BackgroundSlots},
        trigger_entry::StandPose,
        world::MapResource,
    };
    struct Stands(Vec<(u32, u32)>);
    impl EventAssets for Stands {
        fn map_stand_position(&mut self, map: u32, stand: u32) -> io::Result<Option<StandPose>> {
            self.0.push((map, stand));
            Ok(Some(StandPose {
                authored: [20.0, -10.0, 40.0],
                rotation: [0.0, 0.5, 0.0],
                empty: false,
            }))
        }
    }
    // Empty, loading, raw-ready, detached, and attached states can occur
    // while a retained battle loader receives its next callback. The staged
    // secondary and old displayed map must never answer a primary query.
    for status in [0, 2, 4, 0x2000, 0x40] {
        for displayed in [None, Some(262)] {
            for stand in [0, 150, u16::MAX] {
                let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
                let id = shell(&mut world, 1)?;
                world.battle.character_mut(id).unwrap().order.stand = stand;
                world.map.displayed = displayed;
                world.map.slots =
                    BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                        map: if index == 0 { 282 } else { 262 },
                        status: if index == 0 { status } else { 0x40 },
                        flags: 0,
                        resource: Some(MapResource {
                            map: if index == 0 { 282 } else { 262 },
                            serial: index as u64 + 1,
                            disk: None,
                        }),
                    }));
                let actor = world.actors.get_mut(id).unwrap();
                actor.attach_move_collision_classes().unwrap();
                actor.placement.position = Vector3::new(7.0, 8.0, 9.0);
                actor.fall.as_mut().unwrap().section = 3;
                let mut assets = Stands(Vec::new());
                world.battle_set_stand_position(&mut assets, id, -1)?;
                let actor = world.actors.get(id).unwrap();
                let expected = if stand == 0 {
                    [7.0, 8.0, 9.0]
                } else if status == 0x40 {
                    [20.0, -10.0, 40.0]
                } else {
                    [0.0; 3]
                };
                assert_eq!(actor.local_position().as_array(), expected);
                assert_eq!(world.battle.character(id).unwrap().position, expected);
                assert_eq!(actor.fall.as_ref().unwrap().section, 0);
                assert!(actor.floor.unlimited_once);
                if status == 0x40 && stand != 0 {
                    assert_eq!(assets.0, [(282, 150)]);
                    assert_eq!(actor.local_posture().yaw, 0.5);
                } else {
                    assert!(assets.0.is_empty());
                }
            }
        }
    }
    Ok(())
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

    // Manager390DA0 broadcasts deletion even for a lightweight effect with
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
fn native_battle_manager_runs_unattached_and_hidden_actors_but_respects_character_halt()
-> io::Result<()> {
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
fn source_invincibility_disable_removes_one_matching_lock_only_in_active_standard() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let victim = shell(&mut world, 1)?;
    let subject = shell(&mut world, 2)?;
    world
        .battle
        .character_mut(victim)
        .unwrap()
        .action
        .set_rehit_lock(subject, 10.0);
    world
        .battle
        .character_mut(victim)
        .unwrap()
        .action
        .set_rehit_lock(subject, 20.0);
    world.battle_damage_invincibility_disable(victim, subject)?;
    assert_eq!(
        world
            .battle
            .character(victim)
            .unwrap()
            .action
            .rehit_locks
            .len(),
        2
    );
    world.battle.plugins.get_mut(&victim).unwrap().ids[2] = 0x301;
    world.battle_damage_invincibility_disable(victim, subject)?;
    let locks = &world.battle.character(victim).unwrap().action.rehit_locks;
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].remaining, 20.0);
    Ok(())
}

#[test]
fn native_dummy_preserves_unprepared_source_distinction() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = shell(&mut world, 1)?;
    let plugin = world.battle.plugins.get_mut(&actor).unwrap();
    plugin.attack_parameter = 0;
    plugin.runtime_set_flags.insert(10, 1);
    assert_eq!(
        world.battle_attack_for_motion(actor, 10, 0)?,
        RuntimeAttack::native_dummy()
    );
    world.battle.plugins.get_mut(&actor).unwrap().ids[3] = 0x401;
    assert!(world.battle_attack_for_motion(actor, 10, 0).is_err());
    world
        .battle
        .plugins
        .get_mut(&actor)
        .unwrap()
        .attack_parameter = -1;
    assert_eq!(
        world.battle_attack_for_motion(actor, 10, -1)?,
        RuntimeAttack::native_dummy()
    );
    Ok(())
}

#[test]
fn item_attack_copy_preserves_the_script_selected_index_and_unset_sentinel() -> io::Result<()> {
    let mut flee = RuntimeAttack::native_dummy();
    flee.damage.attack_class = 4;
    flee.target_filter = 1;
    flee.add_effects.push(lycoris_formats::apc::ApcAddEffect {
        id: 0x907a,
        value: 0,
    });

    for selected in [-1, 0] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let actor = shell(&mut world, 4136)?;
        let plugin = world.battle.plugins.get_mut(&actor).unwrap();
        plugin.ids[3] = 0x402;
        plugin.modes[3] = 2;
        world
            .battle
            .progression
            .item_attacks
            .insert(866, vec![flee.clone()]);
        if selected == 0 {
            // Flee Ball's authored script8 D0 FF0002FF selects parameter0
            // before SetAttackParamItemID copies item866's attack set.
            world.battle_set_attack_parameter(actor, 0)?;
        }
        assert_eq!(world.battle.plugins[&actor].attack_parameter, selected);

        world.battle_set_item_attack_parameter(actor, 866, None)?;

        assert_eq!(world.battle.plugins[&actor].attack_parameter, selected);
        let expected = if selected == 0 {
            flee.clone()
        } else {
            RuntimeAttack::native_dummy()
        };
        assert_eq!(world.battle_current_attack(actor)?, expected);
        assert_eq!(
            world
                .battle
                .character(actor)
                .unwrap()
                .current_attack
                .as_ref(),
            Some(&expected)
        );
    }
    Ok(())
}

#[test]
fn standard_action_is_deleted_on_replacement_and_recreated_with_native_defaults() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = shell(&mut world, 1)?;
    assert_eq!(
        world.battle_activate_plugin(&mut NoAssets, None, actor, 0x301, 0)?,
        0
    );
    world.battle.character_mut(actor).unwrap().action.chain_step = 3;
    assert!(world.battle.plugins[&actor].cached_ids[2].contains(&0x301));
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x300, 0)?;
    assert!(!world.battle.plugins[&actor].cached_ids[2].contains(&0x301));
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x301, 0)?;
    assert_eq!(world.battle.character(actor).unwrap().action.chain_step, 0);
    assert_eq!(world.battle.plugins[&actor].action_status, 2);
    Ok(())
}

#[test]
fn cached_standard_parameter_restores_status_and_selected_inactive_messages() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.tables = Some(std::sync::Arc::new(
        crate::combat::assets::BattleSourceTables::default(),
    ));
    let actor = shell(&mut world, 1)?;
    let plugin = world.battle.plugins.get_mut(&actor).unwrap();
    plugin.ids[3] = 0x401;
    plugin.cached_ids[3].push(0x401);
    plugin.parameter_status = 2;
    plugin.attack_parameter = 3;
    plugin.attack_bypass = [14, 43];
    let character = world.battle.character_mut(actor).unwrap();
    character.hp = 321;
    character.hp_max = 456;
    character.damage_count_mode = 1;
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x400, 0)?;
    assert_eq!(world.battle.character(actor).unwrap().hp, 1);
    world.battle_selected_parameter_damage_count(actor, 0x401, 7)?;
    assert_eq!(world.battle.character(actor).unwrap().damage_count_mode, 0);
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x401, 0)?;
    assert_eq!(world.battle.character(actor).unwrap().hp, 321);
    assert_eq!(world.battle.character(actor).unwrap().damage_count_mode, 7);
    assert_eq!(world.battle.plugins[&actor].parameter_status, 2);
    assert_eq!(world.battle.plugins[&actor].attack_parameter, 3);
    assert_eq!(world.battle.plugins[&actor].attack_bypass, [14, 43]);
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
    // DoPray(14) stores (0, 14): motion 14 reads its own set again.
    plugin.attack_bypass = [0, 14];
    assert_eq!(cast(&plugin), Some(props(10)));
}

struct PendingBattleModel {
    available_model: u16,
    model_requests: Vec<u16>,
}

impl EventAssets for PendingBattleModel {
    fn character_file_source_owned(&self) -> bool {
        true
    }

    fn character_file_span(
        &mut self,
        _: u16,
        kind: u8,
        selector: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        if kind != 0 {
            return Ok(None);
        }
        self.model_requests.push(selector);
        Ok(
            (selector == self.available_model).then_some(crate::character_files::SourceSpan {
                disk: 2038,
                offset: 0,
                length: 40,
            }),
        )
    }
}

fn assert_battle_loader_defers_attachment(available_model: u16) -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = shell(&mut world, 1)?;
    world.battle.character_mut(id).unwrap().order.placement_c = 2;
    world.battle.plugins.get_mut(&id).unwrap().ids[1] = 0x201;
    let mut source = PendingBattleModel {
        available_model,
        model_requests: Vec::new(),
    };

    world.battle_loader_run(&mut source, None, id)?;

    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.modelling_selector, Some(available_model as u8));
    assert_eq!(actor.shared_model_load, Some(1));
    assert!(!actor.data_attached);
    assert!(source.model_requests.contains(&available_model));
    assert!(world.battle.plugins[&id].loader_started);
    assert_eq!(world.battle.plugins[&id].loader_status, 1);
    // A repeated Run retains the outstanding read; it cannot turn the native
    // deferred attachment into the generic load-check's hidden auto-attach.
    world.battle_loader_run(&mut source, None, id)?;
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(1));
    assert!(!world.actors.get(id).unwrap().data_attached);
    Ok(())
}

#[test]
fn native_battle_loader_defers_handler_attachment_for_the_selected_model() -> io::Result<()> {
    assert_battle_loader_defers_attachment(2)
}

#[test]
fn native_battle_loader_defers_handler_attachment_for_the_fallback_model() -> io::Result<()> {
    assert_battle_loader_defers_attachment(1)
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
fn combat_motion_process_reclaims_slot_after_scripted_field_animation() -> io::Result<()> {
    for slot in [0, 1] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let id = motion_fixture(&mut world)?;
        world.battle.plugins.get_mut(&id).unwrap().motion_slot = slot;
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation_sets[usize::from(slot)] = Some((3 << 10) | 1);
        actor.animation_sets[4] = Some((1 << 10) | 3);
        // Scripted Ez idle selects a separately loaded field-animation package.
        actor.animation.motion_active_slot = 4;
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(9),
        );
        world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.motion_active_slot, slot);
        let (_, idle) = actor.animation.field_immediate.unwrap();
        assert_eq!(idle.resolution.slot, slot);
        assert_eq!(
            idle.resolution.processor,
            crate::animation_driver::EzProcessor::Battle
        );
        // Control may request an attack before the next Action Process. It must
        // still address its own package if a script just selected field idle.
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .motion_active_slot = 4;
        world.battle_motion_request(id, 8, 4, -1.0, false)?;
        assert_eq!(
            world
                .actors
                .get(id)
                .unwrap()
                .anim
                .next_parked()
                .unwrap()
                .slot,
            slot
        );
    }
    Ok(())
}

#[test]
fn combat_field_motion_exception_requires_admission_and_field_package() -> io::Result<()> {
    for (field_package, blocked) in [(false, false), (true, false), (true, true)] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let id = motion_fixture(&mut world)?;
        if field_package {
            world.actors.get_mut(id).unwrap().animation_sets[4] = Some((1 << 10) | 3);
        }
        world
            .battle
            .character_mut(id)
            .unwrap()
            .action
            .use_fb_request = true;
        if blocked {
            assert!(world.animation.queue_motion_group(
                &mut world.actors,
                id,
                MotionGroupRequest {
                    motion: 1,
                    group: 0,
                    priority: 4,
                    speed: 1.0,
                    flags: 6
                }
            )?);
        }
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(9),
        );
        world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
        assert_eq!(
            world.actors.get(id).unwrap().animation.motion_active_slot,
            if field_package && !blocked { 4 } else { 0 }
        );
    }
    Ok(())
}

#[test]
fn tutorial_action_recreation_keeps_loaded_motion_capability() -> io::Result<()> {
    use crate::combat::control::{PadAction, PadFacts};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    let plugin = world.battle.plugins.get_mut(&id).unwrap();
    plugin.ids[1] = 0x201;
    plugin.loader_status = 4;
    plugin.loader_animation_type = 4;
    // Gerald8007/1 parks ActionBase for dialogue. Lesson2 recreates
    // ActionStandard without recreating/reloading Jack's animation loader.
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x301, 0)?;
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x300, 0)?;
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x101, 0)?;
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x301, 0)?;
    assert_eq!(world.battle.plugins[&id].loader_status, 4);
    assert_eq!(world.battle.character(id).unwrap().action.animation_type, 4);
    assert!(world.battle.character(id).unwrap().action.can_interrupt(3));
    // Once the real idle-motion callback is received, native status is1.
    world.battle_animation_event(&mut NoAssets, None, id, ActionAnimationEvent::ChangeKind(1))?;
    let status = world.battle.character(id).unwrap().action.public_status();
    assert_eq!(status, 1);
    world.battle_control_message(&mut NoAssets, None, id, 0x101, 1, 0x8000_0af7)?;
    let input = crate::pad::Ps2PadState {
        connected: true,
        pressed: crate::pad::TRIANGLE,
        held: crate::pad::TRIANGLE,
        sticks: [255, 128, 128, 128],
        ..Default::default()
    };
    let frame = world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .pad
        .as_mut()
        .unwrap()
        .process(
            input,
            PadFacts {
                public_status: status,
                can_use_item: true,
                ..PadFacts::default()
            },
            1.0,
            &mut crate::particles::random::FastRandom::from_seed(9),
        )?;
    assert_eq!(frame.action, Some(PadAction::Camp));
    assert!(frame.movement.is_some_and(|v| v[0] != 0.0 || v[2] != 0.0));
    Ok(())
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

#[test]
fn missing_idle_clips_reach_the_native_switch_without_replacing_the_current_clip() -> io::Result<()>
{
    for ailment in [0, 6, 9] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let id = motion_fixture(&mut world)?;
        world
            .battle
            .plugins
            .get_mut(&id)
            .unwrap()
            .catalog
            .motions
            .remove(&1);
        world.battle.character_mut(id).unwrap().ailment = ailment;
        play_fixture_motion(
            &mut world,
            id,
            AnimationRequest {
                index: 25,
                repeats: -1,
                ..Default::default()
            },
        )?;
        let running = world.actors.get(id).unwrap().anim.running();
        let counter = world.actors.get(id).unwrap().anim.counter();
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(9),
        );
        let before_random = interpreter.random.clone();

        world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
        let (priority, row) = world
            .actors
            .get(id)
            .unwrap()
            .animation
            .field_immediate
            .unwrap();
        assert_eq!(
            (priority, row.resolution.motion, row.resolution.group),
            (1, 1, 0)
        );
        let pending = world.battle.plugins[&id].pending_motion_group.unwrap();
        assert_eq!((pending.motion, pending.group, pending.priority), (1, 0, 3));
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.running(), running);
        assert_eq!(actor.anim.counter(), counter);

        // Missing variant1 also falls back to variant0 without suppressing
        // its next Process request. The normal animation owner consumes it.
        world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
        let (priority, row) = world
            .actors
            .get(id)
            .unwrap()
            .animation
            .field_immediate
            .unwrap();
        assert_eq!(
            (priority, row.resolution.motion, row.resolution.group),
            (3, 1, 0)
        );
        assert_eq!(interpreter.random, before_random);
    }
    Ok(())
}

#[test]
fn constructor_idle_runs_once_even_frozen_and_retains_the_native_blend() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    play_fixture_motion(
        &mut world,
        id,
        AnimationRequest {
            index: 25,
            repeats: -1,
            ..Default::default()
        },
    )?;
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.freeze_flags = 2;
    action.frozen = true;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(9),
    );
    world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
    let (_, row) = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_immediate
        .unwrap();
    assert_eq!(row.request.flags & 1, 1);
    assert_eq!(row.pending_blend, Some(8.0));
    assert!(
        !world
            .battle
            .character(id)
            .unwrap()
            .action
            .initial_idle_request
    );
    world.actors.get_mut(id).unwrap().animation.field_immediate = None;
    world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .field_immediate
            .is_none()
    );
    Ok(())
}

#[test]
fn admitted_direct_idle_suppresses_first_force_and_refused_direct_does_not_set_the_latch()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    let mut request = DirectMotionRequest {
        motion: 99,
        variant: 0,
        action_kind: 2,
        slot: None,
        speed: 1.0,
        compensation: None,
        end_frame: 0.0,
        repeats: -1,
        restart: false,
    };
    assert_eq!(
        world
            .battle_direct_motion_request(id, request, false)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(
        !world
            .battle
            .character(id)
            .unwrap()
            .action
            .direct_motion_requested
    );
    request.motion = 8;
    world.battle_direct_motion_request(id, request, false)?;
    assert!(
        world
            .battle
            .character(id)
            .unwrap()
            .action
            .direct_motion_requested
    );
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.freeze_flags = 2;
    action.frozen = true;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(9),
    );
    world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
    let (_, row) = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_immediate
        .unwrap();
    assert_eq!(row.request.flags & 1, 0);
    // The independent +2B latch survives Process and checkpoint cloning.
    assert!(
        world
            .battle
            .character(id)
            .unwrap()
            .action
            .clone()
            .direct_motion_requested
    );
    Ok(())
}

#[test]
fn motion_process_releases_only_its_lock_and_consumes_a_refused_group_latch() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world.battle_motion_request(id, 3, 3, 0.0, false)?;
    world.animation.queue_motion_group(
        &mut world.actors,
        id,
        MotionGroupRequest {
            motion: 1,
            group: 0,
            priority: 8,
            speed: 4.0,
            flags: 6,
        },
    )?;
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.motion_locked = true;
    action.frozen = true;
    action.freeze_flags = 2;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(9),
    );
    world.battle_process_motion_state(&mut NoAssets, id, &mut interpreter)?;
    let action = &world.battle.character(id).unwrap().action;
    assert!(!action.motion_locked);
    assert!(action.frozen);
    assert_eq!(action.freeze_flags, 2);
    assert_eq!(
        action.kind, 3,
        "native callback follows a refused immediate row"
    );
    assert!(world.battle.plugins[&id].pending_motion_group.is_none());
    assert!(
        !action.initial_idle_request,
        "even refused Process consumes +2A"
    );
    let (priority, row) = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_immediate
        .unwrap();
    assert_eq!(
        (priority, row.resolution.motion, row.request.play_speed),
        (8, 1, 4.0)
    );
    Ok(())
}

#[test]
fn direct_guard_and_charge_loop_and_clear_a_previous_group_request() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    for (kind, motion, repeats) in [
        (2, 8, -1),
        (9, 13, -1),
        (10, 13, -1),
        (11, 14, 0),
        (4, 25, 0),
    ] {
        world.battle_motion_request(id, 3, 3, 0.0, false)?;
        assert!(world.battle.plugins[&id].pending_motion_group.is_some());
        world.battle_motion_request(id, motion, kind, 0.0, false)?;
        assert!(world.battle.plugins[&id].pending_motion_group.is_none());
        let request = world.actors.get(id).unwrap().anim.next_parked().unwrap();
        assert_eq!(
            (request.index, request.repeats),
            (u32::from(motion), repeats)
        );
    }
    Ok(())
}

#[test]
fn stored_move_forces_release_of_a_direct_motion_and_keeps_native_blend() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .native_motion_kind = 2;
    world.battle_motion_request(id, 3, 3, 0.0, false)?;
    world.battle_consume_motion_group(id, 3)?;
    let (priority, row) = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_immediate
        .unwrap();
    assert_eq!(priority, 3);
    assert_ne!(row.request.flags & 1, 0);
    assert_eq!(row.pending_blend, Some(4.0));
    assert!(world.battle.plugins[&id].pending_motion_group.is_none());
    Ok(())
}

fn prepared_pose_source(motions: &[u8]) -> std::sync::Arc<[u8]> {
    let count = motions
        .iter()
        .copied()
        .max()
        .map_or(0, |motion| usize::from(motion) * 2 + 1);
    let mut bytes = vec![0xff; 8 + count * 4];
    bytes[..4].copy_from_slice(b"Kods");
    bytes[4..8].copy_from_slice(&(count as u32).to_le_bytes());
    for motion in motions {
        let at = 8 + usize::from(*motion) * 8;
        bytes[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
    }
    bytes.push(0);
    std::sync::Arc::from(bytes)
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
fn pose_bridge_uses_prepared_slot_three_without_changing_the_active_slot() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world.actors.get_mut(id).unwrap().animation.loaded_sources[3] =
        Some(prepared_pose_source(&[6, 8, 23]));
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .native_motion_kind = 15;
    world.battle.plugins.get_mut(&id).unwrap().bend_stiffness[2] = 7.25;
    let mut random = EngineRandom::from_seed(9);
    let before = random.clone();
    for (pose, actual, repeats) in [(5, 6, -1), (8, 8, 0), (23, 23, -1)] {
        world.dispatch_battle_action(&mut NoAssets, id, &mut random, |character, source, _| {
            character
                .action
                .do_pose(pose, false, character.action_parameters(), source)
        })?;
        let request = world.actors.get(id).unwrap().anim.next_parked().unwrap();
        assert_eq!(
            (request.index, request.slot, request.repeats),
            (actual, 3, repeats)
        );
        assert_eq!(
            (request.blend, request.play_speed, request.end_frame),
            (7.25, 1.0, 0.0)
        );
        assert_eq!(
            world.actors.get(id).unwrap().animation.motion_active_slot,
            0
        );
    }
    world.actors.get_mut(id).unwrap().animation.loaded_sources[3] = None;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .catalog
        .motions
        .insert(5);
    assert_eq!(
        world
            .dispatch_battle_action(&mut NoAssets, id, &mut random, |character, source, _| {
                character
                    .action
                    .do_pose(5, true, character.action_parameters(), source)
            })
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(random, before);
    Ok(())
}

#[test]
fn provoke_and_grab_loop_keep_their_direct_blend_repeat_speed_and_restart() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .catalog
        .motions
        .extend([23, 76]);
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.attack_speed = 3.0;
    world.battle.character_mut(id).unwrap().ailment = 1;
    let mut random = EngineRandom::from_seed(9);
    let before = random.clone();
    world.dispatch_battle_action(&mut NoAssets, id, &mut random, |character, source, _| {
        character
            .action
            .do_provoke(character.action_parameters(), source)
    })?;
    let request = world.actors.get(id).unwrap().anim.next_parked().unwrap();
    assert_eq!(
        (
            request.index,
            request.blend,
            request.repeats,
            request.play_speed
        ),
        (23, 15.0, 0, 0.5)
    );
    play_fixture_motion(
        &mut world,
        id,
        AnimationRequest {
            index: 75,
            behaviour: 1,
            ..Default::default()
        },
    )?;
    let victim = shell(&mut world, 2)?;
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.priority_floor = None;
    action.grab = Some(crate::combat::action::GrabState {
        victim,
        remaining: 130.0,
    });
    world.dispatch_battle_action(&mut NoAssets, id, &mut random, |character, source, _| {
        character.action.do_attack(
            crate::combat::action::AttackRequest::GrabLoop,
            None,
            character.action_parameters(),
            source,
        )
    })?;
    let request = world.actors.get(id).unwrap().anim.next_parked().unwrap();
    assert_eq!(
        (
            request.index,
            request.blend,
            request.repeats,
            request.play_speed
        ),
        (76, 5.0, -1, 0.5)
    );
    assert_ne!(request.behaviour & 1, 0);
    play_fixture_motion(&mut world, id, request)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 0);
    world.battle_direct_motion_request(
        id,
        DirectMotionRequest {
            motion: 26,
            variant: 1,
            action_kind: 4,
            slot: None,
            speed: 1.0,
            compensation: Some(5.0),
            end_frame: 0.0,
            repeats: -1,
            restart: true,
        },
        false,
    )?;
    assert_eq!(
        world.actors.get(id).unwrap().anim.parked(),
        1,
        "the native suck loop restarts even the same playing motion"
    );
    assert_eq!(random, before);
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
    world.battle_process_bend_timer(id, 14.0)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 0);
    world.battle_process_bend_timer(id, 1.0)?;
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
    world.battle_process_bend_timer(id, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 1);
    Ok(())
}

#[test]
fn forced_idle_stops_the_real_motion_before_retaining_the_next_idle_request() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    play_fixture_motion(
        &mut world,
        id,
        AnimationRequest {
            index: 25,
            behaviour: 1,
            ..Default::default()
        },
    )?;
    world.battle_motion_request(id, 3, 3, 0.0, false)?;
    world
        .battle
        .plugins
        .get_mut(&id)
        .unwrap()
        .observed_direct_count = 5;
    world.battle.plugins.get_mut(&id).unwrap().bend_replay_time = 12.0;
    world.battle.character_mut(id).unwrap().action.freeze_flags = 2;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(9),
    );
    let before = interpreter.random.clone();
    world.dispatch_battle_action_with_scripts(
        &mut NoAssets,
        id,
        &mut interpreter,
        |character, source, _| {
            character
                .action
                .do_idle(true, character.action_parameters(), source)
        },
    )?;
    assert!(world.actors.get(id).unwrap().anim.running().is_none());
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 0);
    assert_eq!(world.battle.plugins[&id].observed_direct_count, 0);
    assert_eq!(world.battle.plugins[&id].bend_replay_time, 0.0);
    assert_eq!(
        world.battle.plugins[&id]
            .pending_motion_group
            .unwrap()
            .motion,
        1
    );
    assert_eq!(world.battle.character(id).unwrap().action.freeze_flags, 2);
    assert_eq!(interpreter.random, before);
    Ok(())
}

#[test]
fn first_motion_freeze_cancels_pending_groups_and_preserves_other_override_fields() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world.battle_motion_request(id, 3, 3, 0.0, false)?;
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.interrupt_kind_override = Some(17);
    action.no_down_freeze = true;
    assert!(world.battle_on_motion_freeze_with_scripts(&mut NoAssets, id, 2, None)?);
    assert!(world.battle.plugins[&id].pending_motion_group.is_none());
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .field_immediate
            .is_none()
    );
    let action = &world.battle.character(id).unwrap().action;
    assert_eq!(
        (action.pending_kind, action.priority_floor),
        (Some(0), Some(0))
    );
    assert_eq!(action.interrupt_kind_override, Some(17));
    assert!(action.no_down_freeze);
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
    // A native wildcard style group must use the requested tag's style when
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
fn camp_combo_reflection_updates_shared_and_cached_groups_without_reattaching_attack_state()
-> io::Result<()> {
    let (mut world, hero, mut flags) = camp_combo_fixture()?;
    assert_eq!(world.battle.plugins[&hero].attack_keys, [0, 1, 1]);
    assert_eq!(
        world.battle.character(hero).unwrap().action.combo,
        [0, 1, 2, 255, 255]
    );
    assert_eq!(
        world.battle.plugins[&hero].catalog.compensation_frames[&(0, 1)],
        12
    );
    let make_instance = |world: &mut World, instance| -> io::Result<ActorId> {
        let mut order = world.battle.character(hero).unwrap().order;
        order.instance = instance;
        world
            .battle_make_character(&mut NoAssets, None, order, None)?
            .ok_or_else(|| io::Error::other("shared APC fixture absent"))
    };
    let shared = make_instance(&mut world, 1)?;
    let cached = make_instance(&mut world, 2)?;
    let different_tag = make_instance(&mut world, 3)?;
    let old_frames = world.battle.plugins[&hero]
        .catalog
        .compensation_frames
        .clone();
    for id in [shared, cached, different_tag] {
        world.battle.character_mut(id).unwrap().action.combo = [0, 1, 2, 255, 255];
        let plugin = world.battle.plugins.get_mut(&id).unwrap();
        plugin.ids[3] = 0x401;
        plugin.attack_slot = 1;
        plugin.attack_keys = [0, 1, if id == different_tag { 2 } else { 1 }];
        plugin.catalog.compensation_frames = old_frames.clone();
    }
    world.battle_test_retain_parameter(cached, 0x401)?;
    world.battle_test_clear_parameter_view(cached)?;
    world.battle.plugins.get_mut(&cached).unwrap().ids[3] = 0x400;
    let hero_plugin = world.battle.plugins.get_mut(&hero).unwrap();
    hero_plugin.attack_parameter = 2;
    hero_plugin.runtime_set_flags.insert(25, 1);
    hero_plugin.ai_aux.revenge = [72; 13];
    let selection = hero_plugin.ai_aux.attack_select.clone();
    let current_attack = world.battle.character(hero).unwrap().current_attack.clone();
    let before = crate::checkpoint::WorldState::capture(&world);
    set_combo_flags(&mut flags, [146, 150, 154, 158, 162], [2, 0, 15, 15, 15]);
    let run = |world: &mut World| -> io::Result<()> {
        // Selecting another party member does not refresh the current hero.
        world.battle_camp_reflect_hero_combo(2, &flags)?;
        assert_eq!(
            world.battle.character(hero).unwrap().action.combo,
            [0, 1, 2, 255, 255]
        );
        world.battle_camp_reflect_hero_combo(1, &flags)?;
        for id in [hero, shared] {
            assert_eq!(
                world.battle.character(id).unwrap().action.combo,
                [2, 0, 255, 255, 255]
            );
            assert_eq!(
                world.battle.plugins[&id].catalog.compensation_frames[&(0, 1)],
                31
            );
        }
        assert_eq!(
            world.battle.character(different_tag).unwrap().action.combo,
            [0, 1, 2, 255, 255]
        );
        assert_eq!(
            world.battle.plugins[&different_tag]
                .catalog
                .compensation_frames,
            old_frames
        );
        assert_eq!(world.battle.plugins[&hero].attack_parameter, 2);
        assert_eq!(world.battle.plugins[&hero].runtime_set_flags[&25], 1);
        assert_eq!(world.battle.plugins[&hero].ai_aux.attack_select, selection);
        assert_eq!(world.battle.plugins[&hero].ai_aux.revenge, [72; 13]);
        assert_eq!(
            world.battle.character(hero).unwrap().current_attack,
            current_attack
        );
        // Base/Shot virtual150 is empty even without prepared source tables.
        let tables = world.battle.tables.take();
        world.battle_reflect_hero_combo_with_flags(cached, &flags)?;
        world.battle.tables = tables;
        world.battle_test_restore_parameter(cached, 0x401)?;
        world.battle.plugins.get_mut(&cached).unwrap().ids[3] = 0x401;
        assert_eq!(
            world.battle.character(cached).unwrap().action.combo,
            [2, 0, 255, 255, 255]
        );
        assert_eq!(
            world.battle.plugins[&cached].catalog.compensation_frames[&(0, 1)],
            31
        );
        Ok(())
    };
    run(&mut world)?;
    before.restore(&mut world)?;
    run(&mut world)?;
    Ok(())
}

#[test]
fn camp_action_reset_preserves_the_running_saf_and_rotation_capture() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    world.battle.plugins.get_mut(&id).unwrap().ids[2] = 0x301;
    let playing = AnimationRequest {
        index: 25,
        behaviour: 1,
        ..Default::default()
    };
    play_fixture_motion(&mut world, id, playing)?;
    world.battle_motion_request(id, 3, 3, 0.0, false)?;
    world.battle.plugins.get_mut(&id).unwrap().bend_replay_time = 12.0;
    let action = &mut world.battle.character_mut(id).unwrap().action;
    action.attack_phase = 3;
    action.attack_target = Some(id);
    action.freeze_flags = 3;
    action.interrupt_kind_override = Some(17);
    action.direct_motion_requested = true;
    action.initial_idle_request = false;
    world.actors.get_mut(id).unwrap().rotate.arm(
        crate::movement::RotateCapture::Vector([1.0, 2.0, 3.0]),
        13.0,
        5,
        Posture::from_yaw(0.2),
        Posture::from_yaw(0.7),
    );
    let captured = world.actors.get(id).unwrap().rotate.clone();

    world.battle_reset_action(&mut NoAssets, id, None)?;

    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.running(), Some(playing));
    assert_eq!(actor.anim.parked(), 0);
    assert_eq!(
        actor.rotate.current_quaternion(),
        [0.0, 0.0, 0.0, 1.0],
        "no native model root uses identity"
    );
    assert_eq!(actor.rotate.capture, captured.capture);
    assert_eq!(actor.rotate.duration, captured.duration);
    assert_eq!(actor.rotate.axis_mask, captured.axis_mask);
    assert!(actor.rotate.active);
    let plugin = &world.battle.plugins[&id];
    assert!(plugin.pending_motion_group.is_none());
    assert_eq!(plugin.bend_replay_time, 0.0);
    assert_eq!(plugin.native_motion_kind, 0);
    let action = &world.battle.character(id).unwrap().action;
    assert_eq!(
        (action.kind, action.base_status, action.attack_phase),
        (1, 1, 0)
    );
    assert_eq!(action.freeze_flags, 2);
    assert!(!action.initial_idle_request && action.direct_motion_requested);
    assert!(action.motion_locked);
    assert_eq!(action.interrupt_kind_override, Some(17));
    Ok(())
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

#[test]
fn standard_camp_reset_copies_the_admitted_root_quaternion_and_base_shot_virtuals_are_empty()
-> io::Result<()> {
    use crate::animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    };
    use std::sync::Arc;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = motion_fixture(&mut world)?;
    let model = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 0,
            source_group_shadow_volume: false,
            render_flags: 8,
            name: [0; 16],
            name_hash: 0,
            object: ColourObjectId {
                tree_offset: 0,
                node: 0,
            },
            destination: ColourDestination::Unqualified {
                category: 3,
                node_type: 0,
            },
        }],
    }))?;
    let quaternion = crate::dynamics::root_quaternion([0.2, 0.7, -0.4]).map(|value| -value);
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.animation.colours = Some(model);
    actor.rotate.set_chara_quaternion(quaternion);
    world.battle.plugins.get_mut(&id).unwrap().ids[2] = 0x301;
    world.battle_reset_action(&mut NoAssets, id, None)?;
    assert_eq!(
        world.actors.get(id).unwrap().rotate.current_quaternion(),
        quaternion
    );
    assert_eq!(world.battle.character(id).unwrap().action.kind, 1);
    assert!(world.battle.character(id).unwrap().action.motion_locked);

    for selected in [0x300, 0x302] {
        world.battle.plugins.get_mut(&id).unwrap().ids[2] = selected;
        world.battle.character_mut(id).unwrap().action.kind = 4;
        world.actors.get_mut(id).unwrap().data_attached = false;
        world.battle_reset_action(&mut NoAssets, id, None)?;
        assert_eq!(world.battle.character(id).unwrap().action.kind, 4);
        assert_eq!(
            world.actors.get(id).unwrap().rotate.current_quaternion(),
            quaternion
        );
    }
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
fn base_move_virtual_does_not_publish_the_inactive_standard_result_as_arrival() -> io::Result<()> {
    let mut plugin = BattlePlugins::default();
    plugin.movement.result = MovementResult::Arrived;
    plugin.approach_result = ApproachStatus::Arrived;
    plugin.movement.detour_count = 3;
    assert!(!plugin.movement.is_moving());
    assert!(plugin.selected_move_is_moving()?);
    assert!(!plugin.action_detouring()?);
    assert_eq!(plugin.action_approach_status()?, ApproachStatus::Moving);
    for selected in [0x501, 0x502] {
        plugin.ids[4] = selected;
        assert!(!plugin.selected_move_is_moving()?);
        assert!(plugin.action_detouring()?);
        assert_eq!(plugin.action_approach_status()?, ApproachStatus::Arrived);
        for result in [
            MovementResult::Moving,
            MovementResult::TargetLost,
            MovementResult::TargetHeld,
        ] {
            plugin.movement.result = result;
            assert_eq!(plugin.action_approach_status()?, ApproachStatus::Failed);
        }
        plugin.movement.result = MovementResult::Arrived;
    }
    plugin.ids[4] = 0x503;
    assert_eq!(
        plugin.action_approach_status().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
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
    // A settled battle slot owns its source. Native local detach keeps
    // a pending source-null selector; that is a different lifecycle.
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
fn camp_reload_uses_personal_weapon_and_live_attack_flags_while_character_is_halted()
-> io::Result<()> {
    let (mut world, hero, mut interpreter) = equipment_reload_fixture()?;
    let seed = world.session_seed.as_mut().unwrap();
    let items = std::sync::Arc::make_mut(&mut seed.resources.item_parameters);
    items[2 * 28 + 0x14] = 1 << 4;
    items[2 * 28 + 0x18..2 * 28 + 0x1a].copy_from_slice(&((3u16 << 7) | (4 << 3)).to_le_bytes());
    seed.state.people.get_mut(1).unwrap().inventory.second[0] =
        crate::inventory::ItemInfo([2, 0, 1, 1]);
    std::sync::Arc::make_mut(world.battle.tables.as_mut().unwrap()).item_parameters =
        seed.resources.item_parameters.clone();
    set_combo_flags(
        &mut interpreter.flags,
        [186, 190, 194, 198, 202],
        [2, 1, 0, 15, 15],
    );
    let flags = interpreter.flags.clone();
    let position = world.actors.get(hero).unwrap().placement;
    let life = world.battle.parameters[&hero].life.clone();
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected = None;
    for _ in 0..2 {
        let mut assets = EquipmentReloadAssets::default();
        // Dry-run selection precedes SetEquipment; the old numeric snapshot
        // cannot choose the replacement animation list.
        assert_eq!(world.battle.parameters[&hero].weapon_class, 1);
        world.battle_camp_equipment_changed(&mut assets, hero, Some(&mut interpreter))?;
        assert_eq!(world.battle.parameters[&hero].weapon_class, 3);
        assert_eq!(world.battle.plugins[&hero].loader_status, 0xff);
        assert_eq!(world.battle.character(hero).unwrap().attach_status, 1);
        assert_eq!(world.actors.get(hero).unwrap().animation_slot(0), None);
        world.battle_run_equipment_reload_tasks(&mut assets, Some(&mut interpreter))?;
        assert_eq!(
            world.actors.get(hero).unwrap().animation_slot(0),
            Some(0xc03)
        );
        assert_eq!(world.actors.get(hero).unwrap().shared_model_load, Some(4));
        assert_eq!(world.battle.plugins[&hero].loader_status, 1);
        assert!(world.battle.plugins[&hero].loader_reload_pending);
        assert_eq!(world.battle.plugins[&hero].attack_keys, [0, 1, 3]);
        assert_eq!(
            world.battle.character(hero).unwrap().action.combo,
            [2, 1, 0, 255, 255]
        );
        assert!(assets.requests.contains(&(1, 3, 3)));
        assert!(
            !assets.requests.iter().any(|(_, kind, _)| *kind == 7),
            "reload must retain action20"
        );
        assert_eq!(world.actors.get(hero).unwrap().placement, position);
        assert_eq!(world.battle.parameters[&hero].life, life);
        assert_eq!(
            interpreter.flags, flags,
            "reload must not overwrite selected attacks"
        );
        let digest = world.seeded_digest("camp-equipment-pending".into());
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
fn unchanged_camp_reload_keeps_attack_runtime_and_finishes_without_attach2() -> io::Result<()> {
    let (mut world, hero, mut interpreter) = equipment_reload_fixture()?;
    world
        .battle
        .character_mut(hero)
        .unwrap()
        .action
        .pending_kind = Some(7);
    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.runtime_set_flags.insert(25, 0x71);
    plugin.ai_aux.revenge = [19; 13];
    let position = world.actors.get(hero).unwrap().placement;
    let mut assets = EquipmentReloadAssets::default();
    world.battle_camp_equipment_changed(&mut assets, hero, Some(&mut interpreter))?;
    assert_eq!(
        world.battle.character(hero).unwrap().action.pending_kind,
        Some(7)
    );
    for _ in 0..5 {
        world.battle_run_equipment_reload_tasks(&mut assets, Some(&mut interpreter))?;
    }
    assert!(!world.battle.plugins[&hero].loader_reload_pending);
    assert_eq!(world.battle.character(hero).unwrap().attach_status, 4);
    assert_eq!(world.battle.plugins[&hero].runtime_set_flags[&25], 0x71);
    assert_eq!(world.battle.plugins[&hero].ai_aux.revenge, [19; 13]);
    assert_eq!(
        world.battle.character(hero).unwrap().action.pending_kind,
        Some(7)
    );
    assert_eq!(world.actors.get(hero).unwrap().placement, position);
    Ok(())
}

#[test]
fn same_field_animation_fallback_reloads_its_slot_and_resets_action_and_apc() -> io::Result<()> {
    #[derive(Default)]
    struct Assets {
        requests: Vec<(u16, u8, u16)>,
    }
    impl EventAssets for Assets {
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
            Ok((character == 1 && kind == 1 && selector == 1).then_some(
                crate::character_files::SourceSpan {
                    disk: 2038,
                    offset: 64,
                    length: 40,
                },
            ))
        }
    }
    let (mut world, hero, mut interpreter) = equipment_reload_fixture()?;
    let actor = world.actors.get_mut(hero).unwrap();
    actor.set_animation_slot(0, 0x401);
    // Selecting a different slot clears the fixture's old battle source.
    // This case starts with a settled field source: native28E838 skips
    // clearing a pending source-null selector, unlike this loaded slot.
    actor.animation.loaded_sources[0] = Some(std::sync::Arc::from(&b"Kods\0\0\0\0"[..]));
    let plugin = world.battle.plugins.get_mut(&hero).unwrap();
    plugin.ids[2] = 0x301; // A settled selected ActionStandard, as in battle.
    plugin.loader_animation_type = 1;
    plugin.loader_animation_lists = [0; 2];
    plugin.runtime_set_flags.insert(25, 0x71);
    world
        .battle
        .character_mut(hero)
        .unwrap()
        .action
        .pending_kind = Some(7);
    set_combo_flags(
        &mut interpreter.flags,
        [146, 150, 154, 158, 162],
        [2, 1, 0, 15, 15],
    );
    let flags = interpreter.flags.clone();
    let position = world.actors.get(hero).unwrap().placement;
    let mut assets = Assets::default();
    assert_eq!(world.actors.get(hero).unwrap().modelling_selector, Some(1));
    assert_eq!(
        world.actors.get(hero).unwrap().animation_slot(0),
        Some(0x401)
    );
    assert!(world.actors.get(hero).unwrap().animation.loaded_sources[0].is_some());
    assert_eq!(world.actors.get(hero).unwrap().shared_model_load, Some(0));
    world.battle_camp_equipment_changed(&mut assets, hero, Some(&mut interpreter))?;
    assert!(world.actors.get(hero).unwrap().animation.loaded_sources[0].is_none());
    assert_eq!(world.battle.plugins[&hero].loader_status, 0xff);
    assert_eq!(
        world.actors.get(hero).unwrap().animation_slot(0),
        None,
        "successful field fallback forces native Reload's slot-zero detach even for the same selector"
    );
    assert_eq!(
        world.battle.character(hero).unwrap().action.pending_kind,
        Some(0),
        "Reload's changed bit reaches EquipmentChangeByCamp's ResetAction"
    );
    assert_eq!(
        world.battle.plugins[&hero].runtime_set_flags[&25], 0x71,
        "dry Reload has not replaced APC yet"
    );
    world.battle_run_equipment_reload_tasks(&mut assets, Some(&mut interpreter))?;
    assert_eq!(world.battle.plugins[&hero].loader_animation_type, 1);
    assert_eq!(world.battle.plugins[&hero].loader_status, 1);
    assert_eq!(
        world.actors.get(hero).unwrap().animation_slot(0),
        Some(0x401)
    );
    assert_eq!(world.actors.get(hero).unwrap().shared_model_load, Some(4));
    assert!(
        world.battle.plugins[&hero].runtime_set_flags.is_empty(),
        "actual LoadStart refreshes the APC runtime after the forced animation change"
    );
    assert_eq!(
        world.battle.character(hero).unwrap().action.combo,
        [2, 1, 0, 255, 255]
    );
    assert!(assets.requests.contains(&(1, 1, 1)));
    assert!(!assets.requests.iter().any(|(_, kind, _)| *kind == 7));
    assert_eq!(world.actors.get(hero).unwrap().placement, position);
    assert_eq!(interpreter.flags, flags);
    Ok(())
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
    world.display_equipment_owned(&mut assets, hero, &[1], 1, 2)?;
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
fn collision_attachment_advances_from_loading_without_waiting_for_its_own_ready_phase()
-> io::Result<()> {
    let (mut world, id) = collision_lifecycle_fixture()?;
    let plugin = world.battle.plugins.get_mut(&id).unwrap();
    plugin.ids[1] = 0x201;
    plugin.loader_started = true;
    plugin.loader_status = 1;
    world.actors.get_mut(id).unwrap().shared_model_load = Some(4);
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x601, 0)?;
    assert_eq!(world.battle.plugins[&id].collision_status, 2);
    assert_eq!(world.battle.character(id).unwrap().attach_status, 1);
    assert_eq!(world.battle_attach_character(&mut NoAssets, None, id)?, -1);
    world.battle_loader_run(&mut NoAssets, None, id)?;
    assert_eq!(world.battle.plugins[&id].loader_status, 1);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(91),
    );
    let random = interpreter.random.clone();
    world.battle_collision_run(&mut NoAssets, &mut interpreter, id)?;
    assert_eq!(interpreter.random, random);
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0xffc0_0040);

    // Complete only the fixture's pending animation-read receipt. Real loader
    // and Character Attach methods must advance every subsequent phase.
    world.actors.get_mut(id).unwrap().shared_model_load = Some(0);
    world.battle_loader_run(&mut NoAssets, None, id)?;
    assert_eq!(world.battle.character(id).unwrap().attach_status, 2);
    assert_eq!(world.battle_attach_character(&mut NoAssets, None, id)?, 0);
    assert_eq!(world.battle.plugins[&id].collision_status, 4);
    assert_eq!(world.battle.character(id).unwrap().attach_status, 3);
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x003f_018f);
    assert_eq!(
        world.battle.character(id).unwrap().collision.attribute,
        0x003f_018f
    );
    assert_eq!(
        world
            .battle
            .character(id)
            .unwrap()
            .collision
            .attack_angle
            .to_bits(),
        0x4006_0a92
    );
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .collision_fields
            .volumes()[0][7],
        350.0f32.to_bits()
    );
    world.battle_loader_run(&mut NoAssets, None, id)?;
    assert_eq!(world.battle.character(id).unwrap().attach_status, 4);
    world.actors.get_mut(id).unwrap().floor.attribute |= 0x0040_0000;
    assert_eq!(world.battle_attach_character(&mut NoAssets, None, id)?, 1);
    assert_ne!(
        world.actors.get(id).unwrap().floor.attribute & 0x0040_0000,
        0,
        "repeated Character Attach cannot close a later ASF attack window"
    );
    Ok(())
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
fn collision_shot_attachment_and_model_callback_preserve_source_attributes() -> io::Result<()> {
    let (mut world, id) = collision_lifecycle_fixture()?;
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x602, 0)?;
    assert_eq!(world.battle.plugins[&id].collision_status, 2);
    assert_eq!(world.battle_attach_character(&mut NoAssets, None, id)?, 0);
    assert_eq!(world.battle.plugins[&id].collision_status, 4);
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0xffc0_0040);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .collision_fields
            .volumes()[0][7],
        8.0f32.to_bits()
    );
    world.battle_collision_modeling_changed(id)?;
    assert!(!world.battle.plugins[&id].collision_model_changed);
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x601, 0)?;
    world.battle_collision_modeling_changed(id)?;
    assert!(world.battle.plugins[&id].collision_model_changed);
    world.battle_activate_plugin(&mut NoAssets, None, id, 0x600, 0)?;
    assert_eq!(world.battle.plugins[&id].collision_status, 4);
    assert!(!world.battle.plugins[&id].collision_model_changed);
    assert_eq!(world.battle.character(id).unwrap().attach_status, 4);
    Ok(())
}

#[test]
fn collision_model_change_notification_is_owned_by_body_reload_only() -> io::Result<()> {
    struct Assets(EquipmentReloadAssets);
    impl EventAssets for Assets {
        fn character_file_source_owned(&self) -> bool {
            true
        }
        fn character_file_span(
            &mut self,
            character: u16,
            kind: u8,
            selector: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            if character == 1 && kind == 0 && [1, 2].contains(&selector) {
                return Ok(Some(crate::character_files::SourceSpan {
                    disk: 2038,
                    offset: u64::from(selector) * 64,
                    length: 40,
                }));
            }
            self.0.character_file_span(character, kind, selector)
        }
    }
    for (body_change, weapon_change) in [(false, false), (false, true), (true, false)] {
        let (mut world, id, mut interpreter) = equipment_reload_fixture()?;
        world.battle.plugins.get_mut(&id).unwrap().ids[5] = 0x601;
        world.battle.character_mut(id).unwrap().order.placement_c = if body_change { 2 } else { 1 };
        if weapon_change {
            let seed = world.session_seed.as_mut().unwrap();
            let items = std::sync::Arc::make_mut(&mut seed.resources.item_parameters);
            items[28 + 0x18..28 + 0x1a].copy_from_slice(&((3u16 << 7) | (4 << 3)).to_le_bytes());
        }
        let mut assets = Assets(EquipmentReloadAssets::default());
        assert_eq!(
            world.battle_reload_equipment(&mut assets, Some(&mut interpreter), id)?,
            body_change || weapon_change
        );
        assert!(
            !world.battle.plugins[&id].collision_model_changed,
            "dry Reload does not dispatch ModelingChanged"
        );
        world.battle_run_equipment_reload_tasks(&mut assets, Some(&mut interpreter))?;
        assert_eq!(world.battle.plugins[&id].loader_status, 1);
        assert_eq!(
            world.battle.plugins[&id].collision_model_changed,
            body_change
        );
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

    // This is the native near-stationary gate, not general collision immunity:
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

#[test]
fn collision_no_hit_back_follows_ready_standard_and_selected_action_only() -> io::Result<()> {
    for (collision, status, action, class_present, previous, expected) in [
        (0x601, 2, 0x301, true, false, false),
        (0x601, 4, 0x300, true, true, false),
        (0x602, 4, 0x301, true, false, false),
        (0x602, 4, 0x301, true, true, true),
        (0x601, 4, 0x301, false, false, false),
    ] {
        let (mut world, id) = collision_lifecycle_fixture()?;
        world.battle_activate_plugin(&mut NoAssets, None, id, collision, 0)?;
        world.battle_attach_character(&mut NoAssets, None, id)?;
        let plugin = world.battle.plugins.get_mut(&id).unwrap();
        plugin.collision_status = status;
        plugin.ids[2] = action;
        world.battle.character_mut(id).unwrap().action.super_armour = true;
        let actor = world.actors.get_mut(id).unwrap();
        actor.collision_present = class_present;
        actor.floor.attribute = 0x003f_018f;
        actor.floor.battle.no_hit_back = previous;
        world.battle_sync_actor_facts(id)?;
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(91),
        );
        world.battle_collision_run(&mut NoAssets, &mut interpreter, id)?;
        assert_eq!(
            world.actors.get(id).unwrap().floor.battle.no_hit_back,
            expected,
            "collision={collision:#x} status={status} action={action:#x} present={class_present}"
        );
    }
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
fn refused_self_item_preserves_combat_and_retained_action_targets() -> io::Result<()> {
    use crate::combat::action::ItemUse;
    let (mut world, owner, enemy) = item_target_fixture()?;
    let character = world.battle.character_mut(owner).unwrap();
    character.action.base_status = 9;
    character.action.attack_target = Some(enemy);
    let mut random = EngineRandom::from_seed(17);
    assert_eq!(
        world.battle_use_item(
            &mut NoAssets,
            owner,
            ItemUse {
                number: 0,
                target_type: 3,
                motion_variant: 0,
                target: Some(owner),
                revive_identity: None,
            },
            &mut random
        )?,
        -1
    );
    let character = world.battle.character(owner).unwrap();
    assert_eq!(character.target, Some(enemy));
    assert_eq!(character.action.attack_target, Some(enemy));
    assert!(character.action.item.is_none());
    assert_eq!(character.action.item_state, 0);
    Ok(())
}

#[test]
fn fresh_base_parameter_uses_constant_native_damage_getters() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = shell(&mut world, 4256)?;
    assert_eq!(world.battle.plugins[&actor].ids[3], 0x400);
    let character = world.battle.character(actor).unwrap();
    // Raw USA base virtuals return1 for all six numeric stats; the two
    // element getters return0. This is independent of source model data.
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
fn scripted_action_blocks_banter_and_standard_retains_command_only_mode() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let actor = shell(&mut world, 1)?;
    world.battle.character_mut(actor).unwrap().team = 0;
    world.battle.plugins.get_mut(&actor).unwrap().attached = true;
    // A Base action blocks even an explicit attempt to enable chatter.
    world.battle_action_message(&mut NoAssets, None, actor, 2, 0)?;
    world.battle_request_conversation(&mut NoAssets, None, actor, 0xc8)?;
    assert!(world.battle.conversation.requests().is_empty());
    world.battle_action_message(&mut NoAssets, None, actor, 2, 2)?;
    assert_eq!(
        world
            .battle
            .character(actor)
            .unwrap()
            .action
            .prohibit_conversation,
        0
    );

    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x301, 0)?;
    world.battle_action_message(&mut NoAssets, None, actor, 2, 2)?;
    world.battle_request_conversation(&mut NoAssets, None, actor, 0xc8)?;
    assert!(world.battle.conversation.requests().is_empty());
    world.battle_request_conversation(&mut NoAssets, None, actor, 1)?;
    assert_eq!(world.battle.conversation.requests().len(), 1);

    // The real lesson switches Standard back to Base for closing dialogue.
    // Existing requests are retained; no new ordinary quote may be inserted.
    world.battle_activate_plugin(&mut NoAssets, None, actor, 0x300, 0)?;
    world.battle_request_conversation(&mut NoAssets, None, actor, 0xc8)?;
    assert_eq!(world.battle.conversation.requests().len(), 1);
    assert_eq!(world.battle.conversation.requests()[0].id, 1);
    Ok(())
}

#[test]
fn volty_break_investigator_flags_are_native_masks() -> io::Result<()> {
    use crate::combat::runtime::{BattleEffect, BattleId};
    // State_VoltyBreakStart: user byte0 |= 0x08 (USA 0x3CF63C), its target
    // |= 0x20 (0x3CF678). Finish code 0x11 (training "Release Volty Blast")
    // reads 0x08; the indices must not set took-damage/missed bits 0..2.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let user = shell(&mut world, 1)?;
    let target = shell(&mut world, 1139)?;
    for (actor, bit, mask) in [(user, 3, 0x08), (target, 5, 0x20)] {
        world
            .battle
            .character_mut(actor)
            .unwrap()
            .investigator_mut();
        let character = BattleId::from(world.battle.character(actor).unwrap().order);
        world.battle_character_lifecycle_effect(
            &mut NoAssets,
            None,
            &BattleEffect::InvestigatorFlag { character, bit },
        )?;
        let investigator = world.battle.character(actor).unwrap().investigator;
        assert_eq!(investigator.unwrap().finish.flags, mask);
    }
    Ok(())
}
