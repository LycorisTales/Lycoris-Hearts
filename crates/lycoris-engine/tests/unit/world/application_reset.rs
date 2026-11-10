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
    // SetConfigSpeakerAngle(-1) writes the live speaker angles back.
    expected[0x854..0x864].copy_from_slice(&bytes[0x854..0x864]);
    assert_eq!(config.bytes(), expected);
    let (config, _) = reset_all_config(&ConfigState::cleared()?)?;
    assert_eq!(
        config.speaker_angles(),
        Some(crate::game_state::DEFAULT_SPEAKER_ANGLES)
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

/// GameModeChangeProc_Field 2C42C0 from a live field: the released field row
/// refuses SetProcessTask(2,3) (2B4640), and RunProcessTask(2,0) only clears
/// its flags, so no CGame follows.
#[test]
fn field_mode_one_releases_a_live_field_without_reloading_it() -> io::Result<()> {
    let (mut world, mut interpreter) = reset_world()?;
    let field = world.application.set_process_task(2, 0).unwrap();
    assert!(
        world
            .application
            .publish_artifact(application::TaskArtifact {
                number: 2,
                disk: 0,
                overlay_index: 0,
                sha256: String::new(),
                decoded: vec![2, 0, 1].into(),
            })
    );
    assert!(world.application.publish_started(2));
    let command = crate::commands::DecodedCommand {
        offset: 12,
        header: 0x0001_000a,
        opcode: 0x0a,
        argument: 1,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    assert!(world.apply_unhandled_mode_request(&command));
    assert_eq!(world.field_transition_flags, [(0, true), (99, true)]);
    assert_eq!((world.game_mode.pending, world.game_mode.stage), (1, 0));
    world.run_field_mode(&mut Assets, &mut interpreter)?;
    assert_eq!(world.game_mode.stage, 2);
    assert_eq!(world.application.records[field].status, 9);
    assert!(world.field_task_removed());
    assert_eq!(
        world
            .application
            .records
            .iter()
            .filter(|row| row.number == 2)
            .count(),
        1
    );
    // The 60-frame black fade holds stage 2.
    world.run_field_mode(&mut Assets, &mut interpreter)?;
    assert_eq!(world.game_mode.stage, 2);
    world.fade.stop(0);
    for _ in 0..3 {
        world.run_field_mode(&mut Assets, &mut interpreter)?;
    }
    assert_eq!((world.game_mode.pending, world.game_mode.stage), (0, 0));
    assert!(!interpreter.flags.get(0));
    assert!(!world.clock_environment.scripts_halted);
    assert_eq!(world.application.records[field].status, 9);
    assert_eq!(world.application.records[field].flags, 0);
    Ok(())
}

/// SelectCamera 27A180 never refuses: cut 0 and a missing node both take
/// the system's +0x100 (GetCameraObject 27A850). The reset's selection is
/// silent when applied; a node the session could not place is stated once.
#[test]
fn reset_select_camera_outcome_is_applied_or_stated() -> io::Result<()> {
    let (mut world, _) = reset_world()?;
    let count = |world: &World| {
        world
            .diagnostics()
            .iter()
            .filter(|event| event.code == "session.camera.select_outcome")
            .count()
    };
    world.note_select_camera_outcome(camera::CameraOutcome::Applied, "application reset");
    assert_eq!(count(&world), 0);
    let name = camera::SceneCameraName {
        selector: 0,
        cut: 3,
        target: false,
    };
    for _ in 0..2 {
        world.note_select_camera_outcome(
            camera::CameraOutcome::SceneUnresolved(name),
            "application reset",
        );
    }
    assert_eq!(count(&world), 1);
    Ok(())
}
