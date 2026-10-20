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
fn consecutive_battle_map_selection_observes_primary_deletion_before_display_retirement()
-> io::Result<()> {
    use crate::background::{BackgroundSlot, BackgroundSlots};
    struct NoSources;
    impl EventAssets for NoSources {}
    let mut world = field_world()?;
    let mut sound = crate::bgm_control::BgmController::new(
        crate::bgm_control::QualifiedBgmInit::usa_small_ring(false),
    )
    .unwrap();
    sound
        .install_sound(crate::native_sound::NativeSoundProfile {
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            room_table_sha256: [0; 32],
            rooms: [crate::native_sound::RoomParameters {
                mode: 5,
                depth: 0x1fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 5000, -31072],
            }; 8],
        })
        .unwrap();
    world.audio.native_bgm = Some(sound);
    world.map.displayed = Some(282);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 282 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(MapResource {
            map: 282,
            serial: 1,
            disk: None,
        }),
    }));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let mut host = BattleHost {
        world: &mut world,
        assets: &mut NoSources,
        interpreter: &mut interpreter,
        sync: 1.0,
    };
    assert_eq!(
        host.observe(BattlePhase::EntryLoadOverlay)?
            .entry
            .unwrap()
            .current_map,
        282
    );
    host.execute_scene(&BattleEffect::DeleteBackgroundData(0))?;
    assert_eq!(
        host.world.map.displayed,
        Some(282),
        "last presentation can survive teardown"
    );
    assert_eq!(host.world.map.slots.slots()[0].map, 0);
    assert_eq!(
        host.observe(BattlePhase::LoadMapStart)?
            .entry
            .unwrap()
            .current_map,
        0,
        "same-arena entry must reload the deleted primary instead of taking SettingMap(empty)"
    );
    Ok(())
}

#[test]
fn battle_map_detach_retires_tutorial_launcher_before_scripts_resume() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}
    for (deleted_slot, status, retired) in [(0, 0x40, true), (1, 0x40, false), (0, 4, false)] {
        let mut world = field_world()?;
        world.map.slots =
            crate::background::BackgroundSlots::from_slots(std::array::from_fn(|_| {
                crate::background::BackgroundSlot {
                    map: 994,
                    status,
                    flags: 0,
                    resource: None,
                }
            }));
        let mut interpreter = Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(17),
        );
        // As in debug994/195, the launcher's next instruction after yielding
        // belongs to another tutorial branch. It must never resume on detach.
        let payload: std::sync::Arc<[u8]> = [
            0x0144_5645u32,
            0,
            0,
            0x0f, // Yielding NOP; opcode0 would terminate the script.
            0x8000_0314,
            0x0000_0f10,
            34,
            999,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
        for (mode, script) in [(3, 195), (3, 297), (2, 2)] {
            interpreter.set_prepared_script_number(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut NoSources,
                },
                payload.clone(),
                mode,
                script,
                0,
                0,
                0.0,
            )?;
            world
                .pending_script_starts
                .push(super::super::PendingScriptStart {
                    mode,
                    script,
                    character: 0,
                    variant: 0,
                });
        }
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut NoSources,
        })?;
        assert_eq!(interpreter.values.global[34], 0);
        assert!(interpreter.script_running(3, 195));
        assert!(interpreter.script_running(3, 297));
        assert!(interpreter.script_running(2, 2));
        BattleHost {
            world: &mut world,
            assets: &mut NoSources,
            interpreter: &mut interpreter,
            sync: 1.0,
        }
        .execute_scene(&BattleEffect::DeleteBackgroundData(deleted_slot))?;
        for number in [195, 297] {
            assert_eq!(interpreter.script_running(3, number), !retired);
        }
        assert!(interpreter.script_running(2, 2));
        assert_eq!(
            world.pending_script_starts.len(),
            if retired { 1 } else { 3 }
        );
        // Keep the independent action-script owner parked, then check that no old
        // map instruction (party setup or ambient BGM) can run after unhalt.
        let event_slot = interpreter
            .slots()
            .iter()
            .position(|slot| slot.mode() == 2)
            .unwrap();
        interpreter.stop_slot(
            &mut WorldHost {
                world: &mut world,
                assets: &mut NoSources,
            },
            event_slot,
        );
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut NoSources,
        })?;
        assert_eq!(interpreter.values.global[34], if retired { 0 } else { 999 });
    }
    Ok(())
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

#[test]
fn battle_map_change_waits_only_for_native_initializer_slot() -> io::Result<()> {
    use crate::{
        bgm_control::{BgmController, QualifiedBgmInit},
        native_sound::{NativeSoundProfile, RoomParameters},
    };
    struct NoSources;
    impl EventAssets for NoSources {}
    let mut world = field_world()?;
    let mut sound = BgmController::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    sound
        .install_sound(NativeSoundProfile {
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            room_table_sha256: [0; 32],
            rooms: [RoomParameters {
                mode: 5,
                depth: 0x1fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 5000, -31072],
            }; 8],
        })
        .unwrap();
    world.audio.native_bgm = Some(sound);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    // USA3D2764..277C passes mode3, script0 and wildcard character0 to
    // SearchScriptSlot. Its 2C6A58..6A64 checks the script number even zero.
    // An unrelated long-running map script must not hold battle admission;
    // both active and deferred initializer slots must still hold it.
    for (status, number, cursor, expected) in [
        (3, 298, Some(12), false),
        (1, 0, Some(12), false),
        (3, 0, Some(12), true),
        (0x43, 0, None, true),
        (3, 0, None, false),
    ] {
        let slot = interpreter.slot_mut(0).unwrap();
        slot.clear();
        slot.defaults.status = status;
        slot.defaults.character = 99; // Native character0 query is a wildcard.
        slot.script_number = number;
        slot.cursor.0 = cursor;
        let evidence = BattleHost {
            world: &mut world,
            assets: &mut NoSources,
            interpreter: &mut interpreter,
            sync: 1.0,
        }
        .observe(BattlePhase::ChangeMapWait)?;
        assert_eq!(
            evidence.loading.unwrap().type3_script_live,
            expected,
            "status={status:#x}, script={number}, cursor={cursor:?}"
        );
    }
    Ok(())
}

#[test]
fn preview_application_is_installed_only_after_source_backed_battle_task_start() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}

    // Isolate the application lifecycle from unrelated scene resources. The
    // scene's task effects and readiness still use the ordinary World owner;
    // the real watcher below executes the complete battle TaskStart.
    struct SceneTasks<'a>(BattleHost<'a>);
    impl BattleLifecycleHost for SceneTasks<'_> {
        fn observe(&self, _: BattlePhase) -> io::Result<BattleEvidence> {
            let map = u16::try_from(self.0.world.map.displayed.unwrap()).unwrap();
            Ok(BattleEvidence {
                entry: Some(EntryEvidence {
                    current_map: map,
                    fallback_map: map,
                    field_return_map: map,
                    task4_readiness: self.0.world.application.task_readiness(4),
                    ..EntryEvidence::default()
                }),
                ..BattleEvidence::default()
            })
        }

        fn execute(&mut self, effect: &BattleEffect) -> io::Result<BattleReply> {
            match effect {
                BattleEffect::SetTask { .. }
                | BattleEffect::RunTask { .. }
                | BattleEffect::ReleaseTask(_) => self.0.execute_scene(effect),
                BattleEffect::DeleteAllCharacters(_) => Ok(BattleReply::Integer(0)),
                _ => Ok(BattleReply::Done),
            }
        }
    }

    fn scene_step(
        world: &mut World,
        runtime: &mut BattleRuntime,
        interpreter: &mut Interpreter,
    ) -> io::Result<RuntimeStep> {
        runtime.run_scene_host(&mut SceneTasks(BattleHost {
            world,
            assets: &mut NoSources,
            interpreter,
            sync: 1.0,
        }))
    }

    let mut world = field_world()?;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    assert!(!world.application.installed);
    assert!(!world.field_active);
    assert!(
        BattleHost {
            world: &mut world,
            assets: &mut NoSources,
            interpreter: &mut interpreter,
            sync: 1.0,
        }
        .execute_scene(&BattleEffect::PublishTaskStarted(4))
        .is_err()
    );
    assert!(!world.application.installed);

    let mut runtime = BattleRuntime::new(crate::combat::setup::BattleSetup::default(), true);
    for expected in [BattlePhase::EntryFadeAndSave, BattlePhase::EntryLoadOverlay] {
        assert_eq!(
            scene_step(&mut world, &mut runtime, &mut interpreter)?.after,
            expected
        );
    }
    assert_eq!(world.application.task_readiness(4), 1);
    assert!(!world.application.installed);
    // The ordinary preload publisher rejects incorrect overlay metadata and
    // leaves the scene waiting for its registered row's source completion.
    assert!(!world.publish_battle_preload_application_artifact(task_artifact(4)));
    assert_eq!(
        scene_step(&mut world, &mut runtime, &mut interpreter)?.after,
        BattlePhase::EntryLoadOverlay
    );
    let mut source = task_artifact(4);
    source.overlay_index = 4;
    assert!(world.publish_battle_preload_application_artifact(source));
    assert_eq!(world.application.task_readiness(4), 2);
    assert!(!world.application.installed);

    for expected in [
        BattlePhase::EntryLoadPacking,
        BattlePhase::EntryDeleteCharacters,
        BattlePhase::EntryReleaseHold,
        BattlePhase::TaskStart,
    ] {
        assert_eq!(
            scene_step(&mut world, &mut runtime, &mut interpreter)?.after,
            expected
        );
        assert!(!world.application.installed);
    }
    assert_eq!(world.application.task_readiness(4), 3);
    assert!(!world.battle.managers_present);
    world.battle.runtime = Some(runtime);
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    assert_eq!(
        world.battle.runtime.as_ref().unwrap().phase(),
        BattlePhase::Start
    );
    assert!(world.application.installed);
    assert!(world.battle.managers_present);
    assert_eq!(world.application.task_readiness(4), 4);
    assert_eq!(world.application.game_mode_tag, 4);
    assert!(!world.field_active);
    assert_eq!(world.application.task_readiness(2), 0);
    assert_eq!(world.application.task_readiness(1), 0);
    Ok(())
}

#[test]
fn volty_completion_matches_requesting_character_instance_mode_and_event() {
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pending = PendingVolty {
        user: BattleId {
            number: 12,
            instance: 0,
        },
        script: Some(15),
    };
    // These live events have the same number or actor but must not retain
    // Elwen's completed Volty: other actor, copied instance, mode, event.
    for (index, (character, instance, mode, script)) in [
        (1, 0, 2, 15),
        (12, 1, 2, 15),
        (12, 0, 4, 15),
        (12, 0, 2, 14),
    ]
    .into_iter()
    .enumerate()
    {
        let slot = interpreter.slot_mut(index).unwrap();
        slot.defaults.status = mode;
        slot.defaults.character = character;
        slot.defaults.variant = instance;
        slot.script_number = script;
        slot.cursor = crate::script::Cursor(Some(12));
    }
    assert!(
        interpreter.script_running(2, 15),
        "the old broad predicate would hold"
    );
    assert!(!volty_script_live(&interpreter, Some(&pending)));
    let own = interpreter.slot_mut(4).unwrap();
    own.defaults.status = 2;
    own.defaults.character = 12;
    own.defaults.variant = 0;
    own.script_number = 15;
    own.cursor = crate::script::Cursor(Some(12));
    assert!(volty_script_live(&interpreter, Some(&pending)));
    interpreter.slot_mut(4).unwrap().defaults.status = 0;
    interpreter.slot_mut(4).unwrap().cursor = crate::script::Cursor(None);
    assert!(!volty_script_live(&interpreter, Some(&pending)));
    assert!(!volty_script_live(&interpreter, None));
    assert!(!volty_script_live(
        &interpreter,
        Some(&PendingVolty {
            script: None,
            ..pending
        })
    ));
}

#[test]
fn a_field_only_session_finishes_the_field_task_end_for_a_title_reset() -> io::Result<()> {
    struct NoSources;
    impl EventAssets for NoSources {}
    // Event 811/6's GameMode 5: Reset releases the running field task with no
    // battle ever started, so no BattleRuntime exists.
    let mut world = field_world()?;
    world.field_active = true;
    let field = world.application.set_process_task(2, 0).unwrap();
    assert!(world.application.publish_artifact(task_artifact(2)));
    assert!(world.application.publish_started(2));
    assert!(world.application.publish_releasing(2));
    assert_eq!(world.application.records[field].status, 9);
    assert!(world.battle.runtime.is_none());
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    // USA2B51A8: TaskEnd (CGame 385550) runs, then the row reaches status8,
    // which Reset's stage 1 then clears.
    assert_eq!(world.application.records[field].status, 8);
    assert!(!world.field_active);
    Ok(())
}
