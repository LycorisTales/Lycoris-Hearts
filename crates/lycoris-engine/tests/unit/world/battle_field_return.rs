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

fn step0_state1_world() -> io::Result<World> {
    let seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "cgame-step0-fixture".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 1,
        source_prepared: true,
        event_route: false,
    });
    Ok(world)
}

/// CGame Step0 state1 routes on Radi+182 (USA385048). New game writes the
/// 500/1 startup event and moves on; any other tag stores 3 and stays, and
/// the repeat re-links the listed CCharaPutManager (2830B0): a console hang.
#[test]
fn step0_routes_new_game_and_stops_where_an_unrouted_tag_hangs() -> io::Result<()> {
    let mut interpreter = interpreter();
    let mut world = step0_state1_world()?;
    world.application.game_mode_tag = 1;
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 2);
    assert_eq!(world.application.game_mode_tag, 3);
    let config = &world.session_seed.as_ref().unwrap().state.config;
    assert_eq!(config.startup_script(), Some((500, 1)));
    assert_eq!(config.target_time(), [0, 1, 0]);

    let mut world = step0_state1_world()?;
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 1);
    assert_eq!(world.application.game_mode_tag, 3);
    assert!(world.chara_put_manager.registered());
    let error = world
        .run_battle_field_return(&mut NoSources, &mut interpreter)
        .unwrap_err();
    let fault = error
        .get_ref()
        .unwrap()
        .downcast_ref::<crate::accuracy::UnsupportedBehavior>()
        .unwrap();
    assert_eq!(fault.finding, "FL02");
    Ok(())
}

/// Step0 state0 SetDefaultCameraPara (384F14 -> 27AF70) sizes the lens from
/// DB+0x3C6C/+0x3C6E, the 576x416 draw buffer, even on the 640x224 display.
#[test]
fn battle_return_step0_sizes_the_camera_from_the_draw_buffer() -> io::Result<()> {
    let mut world = step0_state1_world()?;
    world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    world.battle.tables = Some(std::sync::Arc::new(Default::default()));
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 0,
        source_prepared: true,
        event_route: false,
    });
    world.run_battle_field_return(&mut NoSources, &mut interpreter())?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 1);
    assert_eq!(
        *world.camera_system.system.lens(),
        crate::camera_runtime::CameraLens::background_defaults(576, 416)
    );
    Ok(())
}

/// Step0 route4 runs the Radi+32C tail in its own Run (USA3852DC..385334):
/// a list-1 result clears the placement's life flag, and the word resets
/// unless Radi+30B bit7 locks the settings.
#[test]
fn battle_return_step0_clears_the_initiating_life_flag_in_its_own_run() -> io::Result<()> {
    for (result, locked) in [(0x104u16, false), (0x204, true)] {
        let mut world = step0_state1_world()?;
        world.application.game_mode_tag = 4;
        world.policy.current_character = 0;
        // The event route keeps the background (3852C0), so no map load.
        let config = &mut world.session_seed.as_mut().unwrap().state.config;
        config.update_application_flag_byte(2, 0, 1)?;
        world.battle.result_word = result;
        let setup = &mut world.battle_transition.preparation.decoded;
        setup.settings.field_life_flag = 77;
        setup.set_locked(locked);
        let mut interpreter = interpreter();
        interpreter.flags.set(77, true);
        world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
        assert_eq!(world.battle.field_boot.unwrap().stage, 2);
        assert_eq!(world.application.game_mode_tag, 3);
        assert_eq!(interpreter.flags.get(77), result != 0x104);
        assert_eq!(
            world
                .battle_transition
                .preparation
                .decoded
                .settings
                .field_life_flag,
            if locked { 77 } else { -1 }
        );
    }
    Ok(())
}
