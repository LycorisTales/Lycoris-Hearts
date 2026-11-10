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

#[test]
fn saved_field_stand_saturates_and_uses_libm_atan2f() -> io::Result<()> {
    use crate::fall_control::ee;
    // 2C3B7C `cvt.w.s` saturates a position past the word range instead of
    // refusing; the low half of 0x7FFFFFFF is -1.
    let stand = saved_field_stand([1.0e10, -3.7, 12.9], [1.0, 0.0, 1.0])?;
    assert_eq!(&stand[..3], &[-1, -3, 12]);
    // 2C3B40..2C3B78: atan2f(x, z), `mul.s` 4096, `div.s` 0x40C90FDA.
    let yaw = crate::world::fall_ground::atan2f(1.0, 1.0);
    let expected = ee::cvt_w_s(ee::div(ee::mul(4096.0, yaw), f32::from_bits(0x40c9_0fda)));
    assert_eq!(stand[3], expected as i16);
    Ok(())
}
