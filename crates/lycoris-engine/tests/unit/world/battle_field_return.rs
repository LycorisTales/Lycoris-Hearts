use super::*;
use crate::{checkpoint::WorldState, flags::EventFlags, rng::EngineRandom, world::PlaybackPolicy};
use lycoris_core::GameBuild;
use std::sync::Arc;

struct NoSources;
impl EventAssets for NoSources {}

fn interpreter() -> Interpreter {
    Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    )
}

#[test]
fn field_return_initializes_the_native_lens_without_an_aa_owner() -> io::Result<()> {
    for progressive in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.field_active = false;
        world
            .global_visual
            .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
        if progressive {
            world
                .global_visual
                .install_config(crate::world::global_visual::CopyConfig::ordinary(true))?;
        }
        world.battle.tables = Some(Arc::new(
            crate::combat::assets::BattleSourceTables::default(),
        ));
        world.battle.field_boot = Some(BattleFieldReturn {
            stage: 0,
            source_prepared: true,
            event_route: false,
        });
        world.chara_put_manager.prepare(Some(&[0; 12]))?;
        world.run_battle_field_return(&mut NoSources, &mut interpreter())?;
        assert_eq!(world.battle.field_boot.unwrap().stage, 1);
        assert!(world.field_active);
        assert!(world.persons.initialized);
        assert!(
            !world.chara_put_manager.registered(),
            "Step0 state0 does not register class2"
        );
        assert_eq!(
            world.camera_system.system.lens(),
            &crate::camera_runtime::CameraLens::background_defaults(
                640,
                if progressive { 448 } else { 224 },
            )
        );
        assert_eq!(world.global_visual.video_provider, None);
        if !progressive {
            assert_eq!(world.global_visual.config, None);
        }
    }
    Ok(())
}

#[test]
fn return_event_step2_waits_for_map_request_and_survives_checkpoint() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 6,
        source_prepared: true,
        event_route: true,
    });
    world.application.flags_176 = 0x78;
    let mut interpreter = interpreter();
    assert!(!world.battle_field_starting());
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 6);
    assert!(world.field_transition.is_none());
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("return-event".into());

    world.application.flags_174 |= 1;
    assert!(world.battle_field_starting());
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert!(world.battle.field_boot.is_none());
    assert_eq!(world.application.flags_176 & 8, 0);
    let transition = world.field_transition.unwrap();
    assert_eq!(transition.state, 1);
    assert!(!transition.fade_seen_held);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("return-event".into()), digest);
    assert_eq!(world.battle.field_boot.unwrap().stage, 6);
    assert!(world.field_transition.is_none());
    Ok(())
}

#[test]
fn field_task_retirement_drops_live_return_event_owner() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 6,
        source_prepared: true,
        event_route: true,
    });
    world.field_active = true;
    world.chara_put_manager.prepare(Some(&[0; 12])).unwrap();
    world.chara_put_manager.register();
    world
        .battle_retire_field_task(&mut NoSources, &mut interpreter())
        .unwrap();
    assert!(world.battle.field_boot.is_none());
    assert!(!world.field_active);
    assert!(!world.chara_put_manager.registered());
    assert_eq!(world.chara_put_manager.retained_bytes(), 0);
}

#[test]
fn field_group_manager_registers_at_step0_state1_before_map_and_hero_admission() -> io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "native field class2 registration".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    world.install_session_seed(seed.ready().unwrap().clone());
    // A genuine pending field event skips map selection in Step0. A missing
    // hero returns from HeroLoading before any model reads are needed.
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .update_application_flag_byte(2, 1, 1)?;
    world.policy.current_character = 0;
    world.chara_put_manager.prepare(Some(&[0; 12]))?;
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 1,
        source_prepared: true,
        event_route: false,
    });
    assert!(!world.chara_put_manager.registered());
    world.run_battle_field_return(&mut NoSources, &mut interpreter())?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 2);
    assert!(world.battle.field_boot.unwrap().event_route);
    assert!(world.chara_put_manager.registered());
    assert!(world.map.transition.is_none());
    let saved = WorldState::capture(&world);
    world.battle_retire_field_task(&mut NoSources, &mut interpreter())?;
    saved.restore(&mut world)?;
    assert!(world.chara_put_manager.registered());
    assert_eq!(world.battle.field_boot.unwrap().stage, 2);
    Ok(())
}

#[test]
fn field_return_group_source_missing_never_marks_preparation_complete() -> io::Result<()> {
    struct MissingGroups;
    impl EventAssets for MissingGroups {
        fn person_schedule_assets(
            &mut self,
        ) -> io::Result<Option<Arc<crate::person::ScheduleAssets>>> {
            Ok(Some(Arc::new(crate::person::ScheduleAssets::default())))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.field_boot = Some(BattleFieldReturn::default());
    let error = world
        .prepare_battle_field_return(&mut MissingGroups)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(!world.battle.field_boot.unwrap().source_prepared);
    Ok(())
}

#[test]
fn field_return_group_source_preparation_validates_completed_table() -> io::Result<()> {
    struct Groups {
        bytes: Arc<[u8]>,
    }
    impl EventAssets for Groups {
        fn person_schedule_assets(
            &mut self,
        ) -> io::Result<Option<Arc<crate::person::ScheduleAssets>>> {
            Ok(Some(Arc::new(crate::person::ScheduleAssets::default())))
        }
        fn chara_put_groups(&mut self) -> io::Result<Option<Arc<[u8]>>> {
            Ok(Some(self.bytes.clone()))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.field_boot = Some(BattleFieldReturn::default());
    let mut source = Groups {
        bytes: vec![0; 4].into(),
    };
    assert_eq!(
        world
            .prepare_battle_field_return(&mut source)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!world.battle.field_boot.unwrap().source_prepared);
    // A complete declared table with count0 is a loaded source, unlike None.
    source.bytes = vec![0; 12].into();
    world.prepare_battle_field_return(&mut source)?;
    assert!(world.battle.field_boot.unwrap().source_prepared);
    assert!(!world.chara_put_manager.registered());
    assert!(world.chara_put_manager.retained_bytes() > 0);
    Ok(())
}

#[test]
fn field_return_model_readiness_requires_an_owned_completed_answer() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 3,
        source_prepared: true,
        event_route: false,
    });
    let mut interpreter = interpreter();
    assert!(
        world
            .run_battle_field_return(&mut NoSources, &mut interpreter)
            .is_err()
    );
    assert_eq!(world.battle.field_boot.unwrap().stage, 3);
    world.model_reads_idle = Some(false);
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 3);
    world.model_reads_idle = Some(true);
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 4);
    Ok(())
}

#[test]
fn field_return_waits_for_animation_reads_but_accepts_ready_four_after_checkpoint() -> io::Result<()>
{
    use crate::{
        character_files::SourceSpan,
        model_resources::{Key, Locator, Source},
    };
    struct PendingAnimation;
    impl Locator for PendingAnimation {
        fn locate(&mut self, _: u16, _: u8, _: u16) -> io::Result<Option<Source>> {
            Ok(Some(Source {
                span: SourceSpan {
                    disk: 1,
                    offset: 0,
                    length: 1,
                },
                packed: None,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.model_reads_idle = Some(true);
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 3,
        source_prepared: true,
        event_route: false,
    });
    let key = Key {
        character: 4046,
        selector: 0x1401,
    };
    world
        .model_resources
        .load_animation(key, 0x8000_0000, false, None, &mut PendingAnimation)?;
    let incarnation = world
        .model_resources
        .animation(key)
        .unwrap()
        .file
        .incarnation;
    let mut interpreter = interpreter();
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.model_resources.animation(key).unwrap().file.status, 2);
    assert_eq!(world.battle.field_boot.unwrap().stage, 3);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("field-animation-read".into());

    for replay in [false, true] {
        if replay {
            saved.restore(&mut world)?;
            assert_eq!(world.seeded_digest("field-animation-read".into()), digest);
            world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
            assert_eq!(world.battle.field_boot.unwrap().stage, 3);
        }
        assert!(
            world
                .model_resources
                .complete_animation(key, incarnation, Arc::from([42u8]),)?
        );
        assert_eq!(world.model_resources.animation(key).unwrap().file.status, 4);
        world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
        assert_eq!(world.battle.field_boot.unwrap().stage, 4);
    }
    Ok(())
}

#[test]
fn field_task_end_clears_person_character_slots_for_reentry() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let person = world.persons.get_mut(304).unwrap();
    person.phase = 16;
    person.reaction = 3;
    person.percent_bounds = [100, 9000];
    person.through_state = 130;
    person.through_ticks = 5;
    person.includes = [0x0105_0201, 0];
    world.battle_retire_field_task(&mut NoSources, &mut interpreter())?;
    // USA EnablePersonManager(false) 283270 -> DeleteCharacterSlot 29C1F0.
    let person = world.persons.get(304).unwrap();
    assert_eq!(person.phase, 0);
    assert_eq!(person.reaction, 0);
    assert_eq!(person.percent_bounds, [0; 2]);
    assert_eq!((person.through_state, person.through_ticks), (0, 0));
    assert_eq!(person.includes, [0x0100_0201, 0]);
    Ok(())
}

#[test]
fn field_return_step0_rearms_scheduled_persons_after_the_first_field_start() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = false;
    world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    world.battle.tables = Some(Arc::new(
        crate::combat::assets::BattleSourceTables::default(),
    ));
    world.chara_put_manager.prepare(Some(&[0; 12]))?;
    // The battle left a field whose Step0 already ran once.
    world.persons.initialized = true;
    for (number, list) in [(57, 12), (58, 0)] {
        let person = world.persons.get_mut(number).unwrap();
        person.list = list;
        person.flags[2] = 0;
        person.attributes = 0;
        person.current_time = 7200;
        person.last_clock = 7260;
    }
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 0,
        source_prepared: true,
        event_route: false,
    });
    world.run_battle_field_return(&mut NoSources, &mut interpreter())?;
    // USA Step0 3851A8: the zero clocks send the first ScheduleRun through
    // RestartScheduleList, the only thing that recreates the person's actor.
    let scheduled = world.persons.get(57).unwrap();
    assert_eq!((scheduled.current_time, scheduled.last_clock), (0, 0));
    assert_eq!(scheduled.flags[2] & 1, 1);
    assert_eq!(scheduled.attributes & 64, 64);
    let idle = world.persons.get(58).unwrap();
    assert_eq!((idle.current_time, idle.last_clock), (7200, 7260));
    assert_eq!((idle.flags[2], idle.attributes), (0, 0));
    Ok(())
}
