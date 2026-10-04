use super::*;
use crate::{
    actors::CreateOutcome,
    game_state::SessionSeed,
    placement::{Placement, Posture, Vector3},
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;

fn field_world() -> io::Result<World> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "field-save fixture".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    seed.ready_mut()
        .unwrap()
        .state
        .config
        .set_current_character(1);
    world.install_session_seed(seed.ready().unwrap().clone());
    world.map.displayed = Some(388);
    Ok(world)
}

fn create(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    match world.actors.create(number, instance, None, 0)? {
        CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!(
            "fixture actor was not admitted: {other:?}"
        ))),
    }
}

#[test]
fn scene_environment_pop_discards_snapshot_and_keeps_new_live_owners() -> io::Result<()> {
    let mut world = field_world()?;
    let actor = create(&mut world, 1, 0)?;
    world.actors.get_mut(actor).unwrap().halt_mask = 2;
    world.map.world_clock.counters = [11, 22];
    world.map.world_clock.running = [true, false];
    world.map.animation.set_halt(2, 0xff);
    world.map.environment_colour = Some(0x11223344);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .update_application_flag_byte(3, 0x10, 0x10)?;
    world.battle_push_environment(SaveEnvironment::Scene)?;
    assert_eq!(world.actors.get(actor).unwrap().halt_mask, 10);
    assert_eq!(world.map.animation.halt_byte(), 10);
    assert!(!world.map.world_clock.enabled);
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.config.bytes()[3] & 0x10,
        0
    );

    // These values belong to the newly installed field/map. Native true Pop
    // drops saved allocations and cannot overwrite any of them.
    world.map.world_clock.counters = [33, 44];
    world.map.world_clock.selected = 1;
    world.map.world_clock.running = [false, true];
    world.map.world_clock.enabled = true;
    world.map.animation.set_halt(0x20, 0xff);
    world.actors.get_mut(actor).unwrap().halt_mask = 0x40;
    world.clock_environment.camera_halted = false;
    world.clock_environment.scripts_halted = false;
    world.system_parameters = system_parameters::SystemParameterState::from_app_flags_177(0x20);
    world.map.environment_colour = Some(0x55667788);
    world.battle_pop_environment(SaveEnvironment::Scene);
    assert!(world.battle.scene_environment.is_none());
    assert!(world.battle.scene_environment_colour.is_none());
    assert_eq!(world.battle.scene_time_flag, 0);
    assert_eq!(world.map.world_clock.counters, [33, 44]);
    assert_eq!(world.map.world_clock.selected, 1);
    assert_eq!(world.map.world_clock.running, [false, true]);
    assert!(world.map.world_clock.enabled);
    assert_eq!(world.map.animation.halt_byte(), 0x20);
    assert_eq!(world.actors.get(actor).unwrap().halt_mask, 0x40);
    assert!(!world.clock_environment.camera_halted);
    assert!(!world.clock_environment.scripts_halted);
    assert_eq!(world.system_parameters.app_flags_177(), 0x20);
    assert_eq!(world.map.environment_colour, Some(0x55667788));
    Ok(())
}

#[test]
fn battle_character_environment_pop_restores_physical_slot_halts() -> io::Result<()> {
    let mut world = field_world()?;
    let first = create(&mut world, 1, 0)?;
    let second = create(&mut world, 2, 0)?;
    world.actors.get_mut(first).unwrap().halt_mask = 2;
    world.actors.get_mut(second).unwrap().halt_mask = 0x40;
    world.battle_push_environment(SaveEnvironment::BattleCharacters)?;
    assert_eq!(world.actors.get(first).unwrap().halt_mask, 10);
    assert_eq!(world.actors.get(second).unwrap().halt_mask, 0x48);
    world.battle_pop_environment(SaveEnvironment::BattleCharacters);
    assert_eq!(world.actors.get(first).unwrap().halt_mask, 2);
    assert_eq!(world.actors.get(second).unwrap().halt_mask, 0x40);
    assert!(world.battle.character_halts.is_none());
    Ok(())
}

#[test]
fn field_save_clears_absent_hero_and_records_current_map_without_old_stand() -> io::Result<()> {
    let mut world = field_world()?;
    let config = &mut world.session_seed.as_mut().unwrap().state.config;
    config.set_hero_position([1.0, 2.0, 3.0, 1.0]);
    config.set_hero_posture([0.1, 0.2, 0.3, 0.0]);
    config.set_field_map_and_stand(409, 63);
    world.battle_save_field_state()?;
    let config = &world.session_seed.as_ref().unwrap().state.config;
    assert_eq!(config.hero_position(), [0; 4]);
    assert_eq!(config.hero_posture(), [0; 4]);
    assert_eq!(config.field_map_and_stand(), (388, 0));
    Ok(())
}

#[test]
fn field_save_uses_local_hero_position_and_rotate_target_posture() -> io::Result<()> {
    let mut world = field_world()?;
    let hero = create(&mut world, 1, 0)?;
    let actor = world.actors.get_mut(hero).unwrap();
    actor.data_attached = true;
    actor.placement.position = Vector3::new(100.0, 200.0, 300.0);
    actor.attachment = Some(crate::placement::Attachment::BackgroundRoot {
        name: [0; 16],
        transform: crate::placement::AttachedTransform {
            local: Placement {
                position: Vector3::new(4.0, 5.0, 6.0),
                posture: Posture::default(),
            },
            world: actor.placement,
            resolved: true,
            ..Default::default()
        },
    });
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(0.75));
    let expected = actor.rotate.target_euler_for_save();
    world.battle_save_field_state()?;
    let config = &world.session_seed.as_ref().unwrap().state.config;
    assert_eq!(
        config.hero_position().map(f32::from_bits),
        [4.0, 5.0, 6.0, 1.0]
    );
    assert_eq!(
        config.hero_posture().map(f32::from_bits),
        [expected[0], expected[1], expected[2], 0.0]
    );
    world.actors.get_mut(hero).unwrap().data_attached = false;
    world.battle_save_field_state()?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .hero_position(),
        [0; 4]
    );
    Ok(())
}

#[test]
fn field_save_updates_only_scheduled_instance_zero_person_stands() -> io::Result<()> {
    let mut world = field_world()?;
    let person = create(&mut world, 2, 0)?;
    let actor = world.actors.get_mut(person).unwrap();
    actor.data_attached = true;
    actor.placement = Placement {
        position: Vector3::new(40_000.75, -5.75, 123.5),
        posture: Posture::from_yaw(1.0),
    };
    let duplicate = create(&mut world, 2, 1)?;
    world.actors.get_mut(duplicate).unwrap().placement.position = Vector3::new(8.0, 9.0, 10.0);
    let unscheduled = create(&mut world, 3, 0)?;
    world.actors.get_mut(unscheduled).unwrap().data_attached = true;
    let no_model = create(&mut world, 4, 0)?;
    world.actors.get_mut(no_model).unwrap().placement.position = Vector3::new(500.0, 500.0, 500.0);
    let people = &mut world.session_seed.as_mut().unwrap().state.people;
    people.get_mut(2).unwrap().prefix_mut()[0x70..0x72].copy_from_slice(&7u16.to_le_bytes());
    people.get_mut(3).unwrap().prefix_mut()[0x68..0x70].fill(0x55);
    people.get_mut(4).unwrap().prefix_mut()[0x70..0x72].copy_from_slice(&8u16.to_le_bytes());
    world.battle_save_field_state()?;
    let people = &world.session_seed.as_ref().unwrap().state.people;
    let stand = |number| -> [i16; 4] {
        std::array::from_fn(|index| {
            i16::from_le_bytes(
                people.get(number).unwrap().prefix()[0x68 + 2 * index..0x6a + 2 * index]
                    .try_into()
                    .unwrap(),
            )
        })
    };
    assert_eq!(stand(2), [40_000i32 as i16, -5, 123, 651]);
    assert_eq!(stand(3), [0x5555; 4]);
    assert_eq!(stand(4), [0; 4]);
    Ok(())
}

#[test]
fn field_stand_conversion_preserves_fallback_axis_and_low_halfword() -> io::Result<()> {
    assert_eq!(
        saved_field_stand([40_000.9, -2.9, 0.0], [1.0, 1.0, 0.0])?,
        [40_000i32 as i16, -2, 0, 512]
    );
    assert!(saved_field_stand([f32::INFINITY, 0.0, 0.0], [0.0, 0.0, 1.0]).is_err());
    Ok(())
}

#[test]
fn algorithm_initialization_retires_all_algorithm_references_and_preserves_actions()
-> io::Result<()> {
    use crate::character_files::{CharacterFileKey, SourceSpan};
    let mut world = field_world()?;
    let span = SourceSpan {
        disk: 2u16.into(),
        offset: 0,
        length: 32,
    };
    let algorithm = CharacterFileKey::algorithm(1170, 1);
    let action = CharacterFileKey::action(1170, 1);
    world
        .character_files
        .load_count(algorithm, Some(span), None, 0x8000_0005);
    world
        .character_files
        .load_count(action, Some(span), None, 3);
    assert!(world.character_files.contains(algorithm));
    world.battle_initialize_character_algorithms();
    assert!(!world.character_files.contains(algorithm));
    assert_eq!(world.character_files.node(action).unwrap().references, 3);
    assert!(world.battle.algorithms.is_empty());
    assert!(world.battle.algorithm_digests.is_empty());
    Ok(())
}

#[test]
fn task_four_window_retirement_keeps_resident_processes_and_destroys_battle_managers()
-> io::Result<()> {
    let mut world = field_world()?;
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Battle, true);
    world.window_send(6, 1, None);
    world.window_send(15, 1, None);
    for window in [8, 14, 16, 27] {
        world.battle_window_message(window, 1)?;
    }
    world.battle.presentation.analysis = Some(Default::default());
    world.battle.presentation.tactics = Some(Default::default());
    assert!(world.messages.windows.get(6).is_some());
    assert!(world.messages.windows.get(15).is_some());
    world.battle_stop_windows_for_task(4)?;
    assert!(world.messages.windows.get(6).is_some());
    assert!(world.messages.windows.get(15).is_none());
    assert!(world.battle.presentation.windows.is_empty());
    assert!(world.battle.presentation.analysis.is_none());
    assert!(world.battle.presentation.tactics.is_none());
    assert!(world.battle.presentation.hud.is_none());
    assert!(world.battle.presentation.retiring_huds.is_empty());
    assert!(world.battle.presentation.volty_damage.is_none());
    assert!(world.battle.presentation.retiring_volty_damage.is_empty());
    assert!(
        !world
            .messages
            .windows
            .overlay_running(crate::message::window::Overlay::Battle)
    );
    Ok(())
}

#[test]
fn battle_manager_retirement_releases_cursors_and_ephemeral_result_owners() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}
    let mut world = field_world()?;
    let resident = create(&mut world, 10, 0)?;
    let first = create(&mut world, 0x1029, 0)?;
    let second = create(&mut world, 0xfc3, 0)?;
    let mut cursors = [
        crate::combat::presentation::TargetCursor::new(0x1029),
        crate::combat::presentation::TargetCursor::new(0xfc3),
    ];
    cursors[0].actor = Some(first);
    cursors[1].actor = Some(second);
    world.battle.presentation.cursors = Some(cursors);
    world.battle.managers_present = true;
    world.battle.result_word = 0x8306;
    world.battle.acquisition.money = 371;
    world.battle.acquisition.learned_attacks = vec![3, 4];
    world
        .battle
        .progression
        .item_attacks
        .insert(866, Vec::new());
    world
        .battle
        .progression
        .tactics_attacks
        .insert(5, Vec::new());
    world.battle.conversation.showing_time = 71.0;
    world.battle.conversation.ending = true;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    world.battle_delete_managers(&mut NoSources, &mut interpreter)?;
    assert!(!world.battle.managers_present);
    assert!(world.battle.presentation.cursors.is_none());
    assert!(world.actors.get(first).is_none());
    assert!(world.actors.get(second).is_none());
    assert!(world.actors.get(resident).is_some());
    assert!(world.battle.progression.item_attacks.is_empty());
    assert!(world.battle.progression.tactics_attacks.is_empty());
    assert_eq!(world.battle.acquisition, Default::default());
    assert_eq!(world.battle.conversation, Default::default());
    assert_eq!(world.battle.result_word, 0x8306);
    Ok(())
}

#[test]
fn battle_camera_lifecycle_changes_the_live_camera_and_preserves_its_track_bit() -> io::Result<()> {
    let mut world = field_world()?;
    world.battle_push_environment(SaveEnvironment::Scene)?;
    assert!(world.time_transition_camera_halted());
    world.camera_system.system.set_suspended(true);
    world
        .camera_system
        .system
        .set_camera_flags(true, true, true);
    world.battle_background_camera_byte(1, 0)?;
    assert!(!world.camera_system.system.is_suspended());
    assert!(
        !world.time_transition_camera_halted(),
        "native LoadMapWait clears the scene's camera halt, so Camera Run resumes"
    );
    assert_eq!(world.battle.background_camera_bytes.get(&1), Some(&0));
    world.battle_clear_background_camera_flags();
    let lens = world.camera_system.system.lens();
    assert!(!lens.manager_3e0);
    assert!(!lens.manager_3e1);
    assert!(lens.track_3de);
    // Camera selection copies the retained system flags to a new active lens.
    world.camera_system.system.select_camera(None, None);
    let lens = world.camera_system.system.lens();
    assert!(!lens.manager_3e0);
    assert!(!lens.manager_3e1);
    assert!(lens.track_3de);
    assert!(world.battle.background_camera_bytes.is_empty());
    world.camera_system.system.set_character_position_mode();
    assert_ne!(
        world.camera_system.system.mode(),
        crate::camera_runtime::CameraMode::None
    );
    world.battle_delete_background_cameras();
    assert_eq!(
        world.camera_system.system.mode(),
        crate::camera_runtime::CameraMode::None
    );
    assert_eq!(world.camera_system.system.moving(), 0);
    Ok(())
}

#[test]
fn battle_background_flag_controls_the_existing_collision_visibility_owner() -> io::Result<()> {
    let mut world = field_world()?;
    world.battle_background_flags(0, 2);
    assert!(world.map.object_display.force_visible);
    assert_eq!(world.battle.background_flags & 2, 2);
    // An unrelated native flag update does not overwrite Command4F's live bit.
    world.map.object_display.force_visible = false;
    world.battle_background_flags(0, 4);
    assert!(!world.map.object_display.force_visible);
    world.battle_background_flags(2, 2);
    assert!(world.map.object_display.force_visible);
    world.battle_background_flags(2, 0);
    assert!(!world.map.object_display.force_visible);
    assert_eq!(world.battle.background_flags, 4);
    Ok(())
}

#[test]
fn finish_chain_annulment_clears_both_pending_chain_requests() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}
    use crate::combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        setup::{BattleOrder, OrderFlags},
    };
    let mut world = field_world()?;
    let actor = create(&mut world, 1, 0)?;
    let mut action = ActionState::new(true, [0; 5], 0);
    action.chain_requested = true;
    action.chain_volty = true;
    world.battle.characters.push(BattleCharacter::new(
        actor,
        BattleOrder {
            character: 1,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0x10),
        },
        CharacterParameters::default(),
        action,
    )?);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    BattleHost {
        world: &mut world,
        assets: &mut NoSources,
        interpreter: &mut interpreter,
        sync: 1.0,
    }
    .execute_scene(&BattleEffect::Finish(FinishEffect::AnnulHeroChain))?;
    let action = &world.battle.characters[0].action;
    assert!(action.chain_prohibited);
    assert!(!action.chain_requested);
    assert!(!action.chain_volty);
    Ok(())
}

fn task_artifact(number: u8) -> application::TaskArtifact {
    application::TaskArtifact {
        number,
        disk: u32::from(number) + 25,
        overlay_index: u32::from(number) + 1,
        sha256: format!("native task{number} fixture"),
        decoded: vec![number, 0, 1].into(),
    }
}

#[test]
fn battle_map_display_zero_clears_the_native_no_render_flag() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}
    let mut world = field_world()?;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    for (value, visible) in [(1, false), (0, true)] {
        BattleHost {
            world: &mut world,
            assets: &mut NoSources,
            interpreter: &mut interpreter,
            sync: 1.0,
        }
        .execute_scene(&BattleEffect::SetBackgroundDisplay { selector: 0, value })?;
        assert_eq!(world.map.visibility.display(0), Some(visible));
    }
    Ok(())
}

#[test]
fn native_return_replaces_held_field_source_and_starts_only_after_group_release() -> io::Result<()>
{
    struct NoSources;
    impl EventAssets for NoSources {}
    let mut world = field_world()?;
    world.battle.runtime = Some(crate::combat::runtime::BattleRuntime::new(
        crate::combat::setup::BattleSetup::default(),
        false,
    ));
    let field = world.application.set_process_task(2, 3).unwrap();
    assert!(world.application.publish_artifact(task_artifact(2)));
    assert!(world.application.publish_source_loaded(2));
    let battle = world.application.set_process_task(4, 0).unwrap();
    assert!(world.application.publish_artifact(task_artifact(4)));
    assert!(world.application.publish_task_state(4, 8, false, 0));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let mut assets = NoSources;
    {
        let mut host = BattleHost {
            world: &mut world,
            assets: &mut assets,
            interpreter: &mut interpreter,
            sync: 1.0,
        };
        host.execute_scene(&BattleEffect::ReleaseTask(2))?;
        host.execute_scene(&BattleEffect::SetTask {
            number: 2,
            flags: 3,
        })?;
    }
    assert_eq!(world.application.records[field].status, 1);
    assert!(world.application.artifacts[field].is_none());
    assert!(world.application.publish_artifact(task_artifact(2)));
    assert!(world.application.publish_source_loaded(2));
    world.run_battle_task_watcher(&mut assets, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(2), 2);
    assert_eq!(world.application.task_readiness(4), 6);
    assert!(world.application.artifacts[battle].is_some());
    assert!(world.battle.field_boot.is_none());
    BattleHost {
        world: &mut world,
        assets: &mut assets,
        interpreter: &mut interpreter,
        sync: 1.0,
    }
    .execute_scene(&BattleEffect::RunTask {
        number: 2,
        flags: 0,
    })?;
    world.run_battle_task_watcher(&mut assets, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(2), 4);
    assert_eq!(world.application.task_readiness(4), 0);
    assert!(world.application.artifacts[battle].is_none());
    assert_eq!(world.battle.field_boot.unwrap().stage, 0);
    Ok(())
}

#[test]
fn native_group_admission_waits_for_later_physical_row_task_end() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}
    let mut world = field_world()?;
    world.battle.runtime = Some(crate::combat::runtime::BattleRuntime::new(
        crate::combat::setup::BattleSetup::default(),
        false,
    ));
    let field = world.application.set_process_task(2, 0).unwrap();
    assert!(world.application.publish_artifact(task_artifact(2)));
    assert!(world.application.publish_preloaded(2));
    let title = world.application.set_process_task(1, 0).unwrap();
    assert!(world.application.publish_artifact(task_artifact(1)));
    assert!(world.application.publish_started(1));
    assert!(world.application.publish_releasing(1));
    assert!(field < title);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    assert!(world.battle.field_boot.is_none());
    assert_eq!(world.application.records[field].status, 5);
    assert_eq!(world.application.records[title].status, 8);
    assert!(world.application.artifacts[title].is_some());
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(2), 4);
    assert_eq!(
        world.application.records[title],
        application::ProcessTask::default()
    );
    assert!(world.application.artifacts[title].is_none());
    Ok(())
}
