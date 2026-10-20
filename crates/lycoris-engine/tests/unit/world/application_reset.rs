use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    rng::EngineRandom,
};

struct Assets;
impl EventAssets for Assets {}

fn reset_world() -> io::Result<(World, Interpreter)> {
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "reset-owner-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world
        .global_visual
        .install_persistence_main_loop(global_visual::ORDINARY_USA_PERSISTENCE)?;
    world.application.installed = true;
    world.application.game_mode_tag = 4;
    world.map.displayed = Some(241);
    let interpreter = Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        EngineRandom::from_seed(7),
    );
    Ok((world, interpreter))
}

#[test]
fn reset_all_config_preserves_only_six_settings_bytes_and_selects_jack() -> io::Result<()> {
    let mut bytes = vec![0xa5; crate::game_state::CONFIG_BYTES];
    bytes[..8].copy_from_slice(&[3, 0x91, 0xf2, 0xff, 9, 8, 7, 6]);
    let (config, settings) = reset_all_config(&ConfigState::from_bytes(&bytes)?)?;
    assert_eq!(settings, [3, 0x91, 9, 8, 7, 6]);
    let mut expected = vec![0; bytes.len()];
    expected[..2].copy_from_slice(&bytes[..2]);
    expected[4..8].copy_from_slice(&bytes[4..8]);
    expected[0x830] = 1;
    assert_eq!(config.bytes(), expected);
    Ok(())
}

#[test]
fn title_request_refuses_either_pending_scene_alias() -> io::Result<()> {
    let command = DecodedCommand {
        offset: 12,
        header: 0x0005_000a,
        opcode: 0x0a,
        argument: 5,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    for (mode, battle_mode) in [(3, 0), (0, 4)] {
        let (mut world, _) = reset_world()?;
        world.game_mode.pending = mode;
        world.battle.scene_mode = battle_mode;
        assert!(world.apply_title_mode_request(&command));
        assert_eq!(world.field_transition_flags.last(), Some(&(0, false)));
        assert_eq!(world.game_mode.pending, mode);
        assert_eq!(world.battle.scene_mode, battle_mode);
        assert!(world.application.reset.is_none());
    }
    let (mut world, _) = reset_world()?;
    assert!(world.apply_title_mode_request(&command));
    assert_eq!(world.field_transition_flags.last(), Some(&(0, true)));
    assert_eq!(world.game_mode.pending, 5);
    Ok(())
}

#[test]
fn release_waits_for_physical_task_end_then_deletes_before_title_registration() -> io::Result<()> {
    let (mut world, mut interpreter) = reset_world()?;
    // Controlled pending global CFileObject: player release in stage1 does
    // not release DataCenter+58 until Initialize in native stage3.
    world.vibration_sources.global_file_status = 2;
    world.tick = 40;
    world.application.records[6] = application::ProcessTask {
        number: 5,
        status: 7,
        task_present: false,
        ..Default::default()
    };
    world.game_mode.pending = 5;
    world.run_title_mode()?;
    assert_eq!(world.application.flags_174 & 0xe0, 0x20);
    assert!(world.application.reset.unwrap().display_masked);
    world.run_application_reset(&mut Assets, &mut interpreter)?;
    assert_eq!(world.application.records[6].status, 9);
    assert_eq!(world.application.reset.unwrap().stage, 1);
    assert!(world.native_title_reset().is_none());
    // Factual native watcher completion, no invented delay/readiness receipt.
    world.application.records[6].status = 8;
    world.run_application_reset(&mut Assets, &mut interpreter)?;
    assert_eq!(world.application.reset.unwrap().stage, 2);
    assert_eq!(world.vibration_sources.global_file_status, 2);
    assert!(world.application.records.iter().all(|row| row.status == 0));
    assert!(world.native_title_reset().is_none());
    world.run_application_reset(&mut Assets, &mut interpreter)?;
    assert_eq!(world.application.reset.unwrap().stage, 3);
    assert_eq!(world.vibration_sources.global_file_status, 2);
    assert!(world.native_title_reset().is_none());
    world.tick = 44;
    world.run_application_reset(&mut Assets, &mut interpreter)?;
    let receipt = world.native_title_reset().unwrap();
    assert_eq!(world.vibration_sources.global_file_status, 0);
    assert_eq!(
        (
            receipt.reason,
            receipt.requested_tick,
            receipt.tick,
            receipt.game_mode_tag
        ),
        (1, 40, 44, 4)
    );
    assert_eq!(world.application.records[0].number, 1);
    assert_eq!(world.application.records[0].status, 1);
    assert_eq!(world.application.flags_174, 0);
    assert_eq!(world.system_parameters.app_flags_177(), 0);
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .current_character(),
        1
    );
    Ok(())
}

#[test]
fn reset_preserves_cpp_stores_rng_people_and_absolute_tick() -> io::Result<()> {
    let (mut world, mut interpreter) = reset_world()?;
    world
        .global_visual
        .persistence
        .as_mut()
        .unwrap()
        .alpha_cap_enabled = false;
    world.global_visual.main_loop_serial = 200;
    let cpp = world.global_visual.persistence;
    let people = world.session_seed.as_ref().unwrap().state.people.clone();
    let random = interpreter.random.clone();
    world.map.next_load_serial = 73;
    world.audio.map_bank_serial = 91;
    world.audio.queue_map_sound_bank(
        121,
        audio::MapSoundBank::Bank {
            content_digest: [17; 32],
            bytes: 400,
            sequence_count: 5,
        },
    )?;
    let crate::actors::CreateOutcome::Created(old_actor) = world.actors.create(7, 0, None, 0)?
    else {
        unreachable!()
    };
    let old_registration = world.object_registration.register_actor(old_actor)?;
    interpreter.set_tick(200);
    world.tick = 200;
    world.game_mode.pending = 5;
    world.run_title_mode()?;
    for _ in 0..3 {
        world.run_application_reset(&mut Assets, &mut interpreter)?;
    }
    assert_eq!(world.global_visual.persistence, cpp);
    assert_eq!(world.global_visual.main_loop_serial, 200);
    assert_eq!(world.global_visual.blend_bits, 0);
    assert_eq!(world.session_seed.as_ref().unwrap().state.people, people);
    assert_eq!(interpreter.random, random);
    assert_eq!(interpreter.tick(), 200);
    assert_eq!(
        world.audio.map_bank_serial, 92,
        "old ReadyData completions cannot alias a title-era map request"
    );
    assert!(
        world.audio.pending_map_bank.is_none(),
        "Reset releases RadiSound DC/D8"
    );
    assert!(
        world.audio.prepared_map_bank.is_none(),
        "Reset clears the native map sequence count"
    );
    assert_eq!(world.map.next_load_serial, 73);
    let crate::actors::CreateOutcome::Created(new_actor) = world.actors.create(7, 0, None, 200)?
    else {
        unreachable!()
    };
    assert_eq!(new_actor.index, old_actor.index);
    assert_ne!(new_actor.generation, old_actor.generation);
    assert!(world.actors.get(old_actor).is_none());
    assert!(world.object_registration.register_actor(new_actor)? > old_registration);
    let reset = world.application.reset.unwrap();
    let clone = reset;
    let mut words = Vec::new();
    reset.fold_digest(&mut |word| words.push(word));
    let mut cloned = Vec::new();
    clone.fold_digest(&mut |word| cloned.push(word));
    assert_eq!(words, cloned);
    Ok(())
}

#[test]
fn reset_stage_one_destroys_battle_windows_before_resources_and_characters() -> io::Result<()> {
    use crate::combat::presentation::{BattleWindow, HeroHud};
    let (mut world, mut interpreter) = reset_world()?;
    let source = Arc::new(
        lycoris_formats::paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives: vec![lycoris_formats::paf::Primitive::default(); 17],
            scratch_records: 0,
        }
        .snapshot(),
    );
    world
        .battle
        .presentation
        .windows
        .insert(8, BattleWindow::default());
    world.battle.presentation.hud = Some(HeroHud::new(source.clone(), 0.0));
    world
        .battle
        .presentation
        .retiring_huds
        .push(HeroHud::new(source, 0.0));
    world.battle.presentation.conversation_fence_in();
    let crate::actors::CreateOutcome::Created(actor) = world.actors.create(7, 0, None, 0)? else {
        return Err(io::Error::other("reset actor fixture absent"));
    };
    world.game_mode.pending = 5;
    world.run_title_mode()?;
    world.run_application_reset(&mut Assets, &mut interpreter)?;
    assert_eq!(world.application.reset.unwrap().stage, 2);
    assert!(world.actors.get(actor).is_some());
    assert!(world.battle.presentation.windows.is_empty());
    assert!(world.battle.presentation.hud.is_none());
    assert!(world.battle.presentation.retiring_huds.is_empty());
    let mut actual = Vec::new();
    world
        .battle
        .presentation
        .fold_digest(&mut |word| actual.push(word));
    let mut expected = Vec::new();
    crate::combat::presentation::BattlePresentation::default()
        .fold_digest(&mut |word| expected.push(word));
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn native_reset_preserves_display_option_through_each_teardown_stage() -> io::Result<()> {
    for config_byte in [0x91, 0x93] {
        let (mut world, mut interpreter) = reset_world()?;
        let option = camera::DisplayOption::from_config_byte(config_byte);
        world.camera_system.display_option = option;
        world.game_mode.pending = 5;
        world.run_title_mode()?;
        for stage in [2, 3, 3] {
            world.run_application_reset(&mut Assets, &mut interpreter)?;
            assert_eq!(world.application.reset.unwrap().stage, stage);
            assert_eq!(world.camera_system.display_option, option);
        }
        assert!(world.native_title_reset().is_some());
        assert_eq!(
            world.camera_system.display_option.widescreen(),
            config_byte & 2 != 0
        );
    }
    Ok(())
}

#[test]
fn an_event_reset_from_the_field_takes_the_same_logo_route_as_a_game_over() {
    let receipt = |game_mode_tag| TitleResetReceipt {
        reason: 1,
        requested_tick: 10,
        tick: 12,
        game_mode_tag,
        settings: [0; 6],
        primitive_horizontal_scale_bits: 1.0f32.to_bits(),
    };
    // CTitle::TaskStart 3843D0: tags 5/6 -> MemoryCardLoadField (0x48),
    // 0 -> power-on checks (0x11), everything else -> EnixLogoInit (0x21).
    for tag in [0, 3, 4, 1, 2, 7] {
        assert!(receipt(tag).continues_through_logo(), "tag {tag}");
    }
    for tag in [5, 6] {
        assert!(!receipt(tag).continues_through_logo(), "tag {tag}");
    }
    assert!(
        !TitleResetReceipt {
            reason: 2,
            ..receipt(3)
        }
        .continues_through_logo()
    );
}
