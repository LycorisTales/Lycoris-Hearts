//! A source field initializer, live pad movement, event battle entry and the
//! native return task. Only the encounter launcher is declared test EVD; the
//! field initializer, maps, models and combat programs are original USA data.
use lycoris_core::{GameBuild, Tick, sha256::Sha256};
use lycoris_engine::{
    combat::runtime::BattlePhase,
    flags::EventFlags,
    game_state::ReturnLocation,
    pad::{CIRCLE, CROSS, Ps2PadState, R3},
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path, sync::Arc};

const FIELD_MAP: u32 = 163;
const BATTLE_MAP: u32 = 241;
const FIELD_INITIALIZER_HASH: &str =
    "e1e84db033b003a98880b98d20cecb00bf397bf24d34cfabd53c52f0c95518c6";

fn command(words: &mut Vec<u32>, opcode: u8, argument: u8, operands: &[u32]) {
    words.push(u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16));
    words.extend_from_slice(operands);
}

fn field_encounter() -> (Arc<[u8]>, usize) {
    let mut words = vec![0x0144_5645, 0, 0];
    // Start and wait for the untouched source map initializer. Command04's
    // high argument bit installs the started script's native type7 wait.
    command(&mut words, 0x04, 0x83, &[0]);
    command(&mut words, 0x03, 0, &[9]);
    let gate = words.len() * 4;
    // Yield before each conditional branch. A branch straight back to itself
    // would spin inside one interpreter Run rather than polling live input.
    command(&mut words, 0x03, 0, &[1, 0.0f32.to_bits()]);
    let branch = words.len() * 4;
    let displacement = ((gate as i32 - (branch as i32 + 16)) / 4) as u32 & 0x00ff_ffff;
    // Condition83 is inverted raw-pad condition3. Holding R3 authorizes this
    // declared encounter; no post-start World or interpreter mutation occurs.
    command(
        &mut words,
        0x02,
        0,
        &[0x8300_0000 | displacement, u32::from(R3), 0],
    );
    command(
        &mut words,
        0x16,
        0,
        &[BATTLE_MAP | (1 << 16), 0, 0x0006_0302, 0, 0, 0, 1, 0, 0],
    );
    command(&mut words, 0x17, 1, &[1, 150, 0, 0x10]);
    // Ant MODEL3 matches the original kind3/list1 battle alias00C0; the
    // second placement word retains Command17's native model selector.
    command(&mut words, 0x17, 1, &[1008, 151, 3 << 16, 0x11]);
    // Ordinary game mode2 exercises the captured native BattleIn effect.
    command(&mut words, 0x0a, 2, &[]);
    command(&mut words, 0, 0, &[]);
    (
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        gate,
    )
}

fn start() -> io::Result<(PlaybackSession, usize)> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let path = Path::new(&path);
    let (mut assets, build, revision) = SourceAssets::open(path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(FIELD_MAP, || false)?;
    let authored = assets
        .map_script(FIELD_MAP, 0)?
        .ok_or_else(|| io::Error::other("USA field163 initializer is absent"))?;
    assert_eq!(Sha256::digest_hex(&authored), FIELD_INITIALIZER_HASH);
    let pose = assets
        .map_stand_position(FIELD_MAP, 1)?
        .filter(|pose| !pose.empty)
        .ok_or_else(|| io::Error::other("USA field163 stand1 is absent"))?;
    assert_eq!(pose.authored, [-43.0, -3.0, -302.0]);
    let (mut seed, initialized) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(initialized.finished);
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    let position = [pose.authored[0], pose.authored[1], pose.authored[2], 1.0];
    let posture = [pose.rotation[0], pose.rotation[1], pose.rotation[2], 1.0];
    let returned = ReturnLocation {
        map: FIELD_MAP,
        position: pose.authored.map(|value| value as i32),
    };
    ready.entry.active_map = Some(FIELD_MAP);
    ready.entry.return_location = Some(returned);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(returned);
    ready
        .state
        .config
        .set_field_map_and_stand(FIELD_MAP as u16, 1);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    ready.state.config.set_startup_script(500, 1);
    let (launcher, gate) = field_encounter();
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        launcher,
        DiscoveryLimits::default(),
        |entry| match entry.mode {
            3 => assets.map_script(entry.map.unwrap_or(FIELD_MAP), entry.script),
            1 => assets.event_script(entry.file.unwrap_or(500), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(FIELD_MAP);
    prepared.add_map_dependency(BATTLE_MAP);
    assets.prepare_script_resource_metadata()?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Strict;
    options.policy.preload_trigger_map = false;
    options.policy.message_auto_advance = true;
    options.policy.window_auto_confirm = Some(30);
    options.checkpoints.interval = 60;
    let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    assert!(session.world().global_visual.source_qualified_host_aa());
    assert!(!session.world().global_visual.source_qualified_video());
    Ok((session, gate))
}

fn step(
    session: &mut PlaybackSession,
    pad: &mut Ps2PadState,
    buttons: u16,
    sticks: [u8; 4],
) -> io::Result<()> {
    if let Some(frame) = session
        .world()
        .battle
        .presentation
        .battle_in_frame()
        .filter(|frame| frame.capture_pending)
    {
        session.set_battle_capture_ready(frame.id);
    }
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    pad.sample(true, buttons, sticks, [0; 12]);
    session.set_pad_state(*pad);
    session.run().map_err(|error| {
        io::Error::other(format!(
            "field combat tick {} phase {:?}: {error}",
            session.tick().0,
            session
                .world()
                .battle
                .runtime
                .as_ref()
                .map(|runtime| runtime.phase()),
        ))
    })?;
    if let Some(fault) = session.accuracy_stop() {
        return Err(io::Error::other(format!("field combat stopped: {fault:?}")));
    }
    super::playtest_combat::verify_combat_diagnostics(session)?;
    Ok(())
}

#[derive(Debug, Clone)]
struct FieldPose {
    actor_slot: u16,
    position: [f32; 4],
    posture: [f32; 4],
    actor_halt: u8,
    map_halt: u8,
    camera_halted: bool,
    camera_eye: [f32; 3],
    camera_target: [f32; 3],
}
fn field_pose(session: &PlaybackSession) -> io::Result<FieldPose> {
    let world = session.world();
    let hero = world
        .actors
        .find(1, 0)
        .and_then(|id| world.actors.get(id))
        .filter(|actor| actor.data_attached)
        .ok_or_else(|| io::Error::other("field Jack model is not attached"))?;
    let position = hero.local_position();
    let posture = hero.rotate.target_euler_for_save();
    let camera = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("field camera has no completed source frame"))?;
    Ok(FieldPose {
        actor_slot: hero.id.index,
        position: [position.x, position.y, position.z, 1.0],
        posture: [posture[0], posture[1], posture[2], 0.0],
        actor_halt: hero.halt_mask,
        map_halt: world.map.animation.halt_byte(),
        camera_halted: world.clock_environment.camera_halted,
        camera_eye: camera.eye,
        camera_target: camera.target,
    })
}

fn waiting_at_encounter_gate(session: &PlaybackSession, gate: usize) -> bool {
    let world = session.world();
    world.field_active
        && world.map.displayed == Some(FIELD_MAP)
        && world.field_transition.is_none()
        && world.map.transition.is_none()
        && world.application.flags_174 & 1 == 0
        && world.application.task_readiness(2) == 4
        && !session.interpreter().flags.get(0)
        && !session.interpreter().flags.get(99)
        && session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && slot.mode() == 1
                && slot.script_number == 1
                && slot
                    .cursor
                    .0
                    .is_some_and(|offset| (gate..gate + 28).contains(&offset))
        })
}

fn returned_to_field(session: &PlaybackSession) -> bool {
    let world = session.world();
    world
        .battle
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.finished() && runtime.teardown_complete())
        && world
            .battle
            .field_boot
            .is_none_or(|boot| boot.stage >= 6 && world.application.flags_174 & 1 == 0)
        && world.battle.field_return.is_none()
        && world.field_active
        && world.field_transition.is_none()
        && world.map.transition.is_none()
        && world.map.displayed == Some(FIELD_MAP)
        && world.application.task_readiness(2) == 4
}

fn assert_saved_pose(session: &PlaybackSession, expected: &FieldPose) {
    let config = &session.world().session_seed.as_ref().unwrap().state.config;
    assert_eq!(config.field_map_and_stand(), (FIELD_MAP as u16, 0));
    assert_eq!(config.hero_position(), expected.position.map(f32::to_bits));
    assert_eq!(config.hero_posture(), expected.posture.map(f32::to_bits));
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_native_field_battle_saves_live_pose_and_returns_to_the_authored_map() -> io::Result<()> {
    let (mut session, gate) = start()?;
    let mut pad = Ps2PadState::default();
    for _ in 0..2400 {
        if waiting_at_encounter_gate(&session, gate) {
            break;
        }
        step(&mut session, &mut pad, 0, [128; 4])?;
    }
    assert!(
        waiting_at_encounter_gate(&session, gate),
        "authored field initializer never settled before the encounter"
    );
    let authored_pose = field_pose(&session)?;
    assert_eq!(authored_pose.actor_halt & 8, 0);
    assert!(!authored_pose.camera_halted);
    let field_tick = session.tick();
    // A real field-control move makes the saved pose differ from stand1 and
    // prevents a config-only restore from satisfying the return assertion.
    for _ in 0..24 {
        step(&mut session, &mut pad, 0, [255, 128, 128, 128])?;
    }
    for _ in 0..24 {
        step(&mut session, &mut pad, 0, [128; 4])?;
    }
    let moved = field_pose(&session)?;
    assert!(
        moved.position[0] != authored_pose.position[0]
            || moved.position[2] != authored_pose.position[2],
        "live field pad never moved Jack away from authored stand1"
    );
    let mut expected = moved;
    let mut saw_capture = false;
    let mut saw_scene_save = false;
    let mut saved = false;
    let mut control: Option<Tick> = None;
    for run in 0..6000 {
        let world = session.world();
        let phase = world.battle.runtime.as_ref().map(|runtime| runtime.phase());
        if phase.is_none() {
            expected = field_pose(&session)?;
        }
        if let Some(environment) = world.battle.scene_environment.as_ref() {
            saw_scene_save = true;
            assert_eq!(environment.map_halt, expected.map_halt);
            assert_eq!(environment.camera_halted, expected.camera_halted);
            assert_eq!(
                environment.actor_halts[usize::from(expected.actor_slot)],
                expected.actor_halt
            );
        }
        saw_capture |= world.battle.presentation.battle_in_frame().is_some();
        if phase == Some(BattlePhase::EntryLoadOverlay) {
            assert_saved_pose(&session, &expected);
            saved = true;
        }
        if phase == Some(BattlePhase::BattleLoop) {
            control.get_or_insert(session.tick());
        }
        if returned_to_field(&session) {
            break;
        }
        let buttons =
            if matches!(session.world().application.task_readiness(5), 3 | 4) && run % 30 == 0 {
                CROSS
            } else if phase.is_none() {
                R3
            } else if phase == Some(BattlePhase::BattleLoop) && run % 12 == 0 {
                CIRCLE
            } else {
                0
            };
        step(&mut session, &mut pad, buttons, [128; 4])?;
    }
    assert!(
        saw_capture,
        "ordinary field entry never created its BattleIn capture owner"
    );
    assert!(
        saw_scene_save && saved,
        "field pose was not saved at the native scene boundary"
    );
    assert!(control.is_some(), "battle never reached native control");
    assert!(
        returned_to_field(&session),
        "native field task did not restore map163"
    );
    assert_eq!(session.world().battle.result_word, 0x0102);
    assert_saved_pose(&session, &expected);
    let returned = field_pose(&session)?;
    for lane in [0, 2] {
        assert!(
            (returned.position[lane] - expected.position[lane]).abs() < 0.01,
            "returned live hero position lane{lane} differs from field save: {:?} != {:?}",
            returned.position,
            expected.position
        );
    }
    assert_eq!(
        returned.posture.map(f32::to_bits),
        expected.posture.map(f32::to_bits)
    );
    assert_eq!(returned.actor_halt & 8, 0);
    assert_eq!(returned.map_halt & 8, 0);
    assert!(!returned.camera_halted);
    assert!(!session.world().clock_environment.scripts_halted);
    assert!(
        returned
            .camera_eye
            .into_iter()
            .chain(returned.camera_target)
            .all(f32::is_finite)
    );
    assert!(
        expected
            .camera_eye
            .into_iter()
            .chain(expected.camera_target)
            .all(f32::is_finite)
    );
    for diagnostic in session.diagnostics() {
        let unsupported = diagnostic.code == "accuracy.preview.fallback"
            || diagnostic.code.contains("unimplemented")
            || diagnostic.code.ends_with(".unowned");
        assert!(
            !unsupported,
            "field battle reached an unqualified consumer: {diagnostic:?}"
        );
    }
    let end = session.tick();
    let digest = session.last_digest().to_owned();
    session.seek(field_tick, |_| false)?;
    assert_eq!(session.world().map.displayed, Some(FIELD_MAP));
    assert!(session.world().battle.runtime.is_none());
    let replay = session.seek(end, |_| false)?;
    assert_eq!(
        replay.digest, digest,
        "field move, battle capture, outcome and return must replay identically"
    );
    assert!(returned_to_field(&session));
    assert_saved_pose(&session, &expected);
    Ok(())
}

#[test]
fn field_encounter_poll_branches_to_a_yield_and_uses_the_normal_entry_mode() -> io::Result<()> {
    let (payload, gate) = field_encounter();
    let script = lycoris_formats::evd::Script::parse(&payload, 1 << 20, 65_536)?;
    assert_eq!(script.instruction(12)?.argument(), 0x83);
    assert_eq!(script.instruction(gate)?.opcode(), 3);
    let branch = script.instruction(gate + 12)?;
    let control = u32::from_le_bytes(branch.operands[..4].try_into().unwrap());
    let displacement = ((control << 8) as i32 >> 8) * 4;
    assert_eq!(gate + 12 + 16, (gate as i32 - displacement) as usize);
    let mut offset = gate + 28;
    let mut entry_mode = None;
    while offset < script.payload().len() {
        let instruction = script.instruction(offset)?;
        if instruction.opcode() == 0x0a {
            entry_mode = Some(instruction.argument());
        }
        offset = instruction.next_offset();
    }
    assert_eq!(entry_mode, Some(2));
    Ok(())
}
