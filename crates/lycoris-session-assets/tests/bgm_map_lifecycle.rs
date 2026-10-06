use lycoris_audio::bgm_schedule::{BgmAction, BgmInfo, BgmPending, BgmState};
use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    rng::EngineRandom,
    session::{
        EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent, PreparedIdentity,
        SessionOptions,
    },
    world::{AudioRequestKind, EventAssets, PlaybackPolicy},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn jarvis_tutorial_entry_keeps_authored_battle_music() -> io::Result<()> {
    jarvis_tutorial_entry_session()?;
    Ok(())
}

fn jarvis_tutorial_entry_session() -> io::Result<PlaybackSession> {
    tutorial_entry_session(506, 14, 490, [1, 20, 0, 0, 0])
}

fn tutorial_entry_session(
    file: i32,
    script: u32,
    battle_map: u32,
    party: [u16; 5],
) -> io::Result<PlaybackSession> {
    use lycoris_engine::session::DiscoveryLimits;
    use lycoris_formats::evd::Script;

    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let ready = seed.ready_mut().unwrap();
    // Use a settled field owner before the original battle-entry tail.
    // Jarvis506/14 itself starts in field508.
    ready.entry.active_map = Some(508);
    ready.state.config.set_field_map_and_stand(508, 1);
    ready.state.config.set_current_character(1);
    ready.state.config.set_party(party);
    ready
        .state
        .config
        .set_startup_script(file as u16, script as u16);
    // Keep the original battle setup/order/entry bytes. Only skip the long
    // preceding story dialogue; this checks entry and music, not the lesson.
    let original = assets.event_script(file, script)?.unwrap();
    let parsed = Script::parse_slice(&original, original.len(), 65535)?;
    let mut offset = 12;
    while parsed.script.instruction(offset)?.opcode() != 0x16 {
        offset = parsed.script.instruction(offset)?.next_offset();
    }
    let mut payload = [0x0144_5645u32, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    // Let the native field startup settle where the original preceding
    // dialogue would run. Entering during Step3 is correctly refused.
    for _ in 0..32 {
        payload.extend_from_slice(&0x0fu32.to_le_bytes());
    }
    payload.extend_from_slice(&parsed.script.payload()[offset..]);
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file,
            script,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload.into(),
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (Some(map), 3) => assets.map_script(map, entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(file), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(battle_map);
    prepared.add_map_dependency(508);
    assets.prepare_script_resource_metadata()?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Strict;
    options.policy.preload_trigger_map = false;
    options.policy.message_auto_advance = false;
    let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    let mut battle_music_started = None;
    let mut requests = Vec::new();
    let mut loop_runs = 0;
    // Native incremental model development also drains the title/UI preload
    // queue. Bound startup, then observe one second of the opening lesson.
    for _ in 0..640 {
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
        let outcome = session.run()?;
        assert!(
            session.accuracy_stop().is_none(),
            "{:?}",
            session.accuracy_stop()
        );
        for request in outcome.audio.requests {
            if matches!(
                request.kind,
                AudioRequestKind::BgmSet { .. }
                    | AudioRequestKind::BgmPlay { .. }
                    | AudioRequestKind::BgmStop { .. }
            ) {
                eprintln!("Tutorial BGM tick{} {:?}", request.tick, request.kind);
                requests.push((request.tick, request.kind.clone()));
            }
            if let AudioRequestKind::BgmSet {
                bank: 1, music: 39, ..
            } = request.kind
            {
                battle_music_started = Some(request.tick);
            }
            if let Some(started) = battle_music_started {
                assert!(
                    !matches!(request.kind, AudioRequestKind::BgmPlay { bank: 0 }),
                    "field BGM resumed after tutorial music at tick{started}: {requests:?}"
                );
            }
        }
        if session
            .world()
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| {
                runtime.phase() == lycoris_engine::combat::runtime::BattlePhase::BattleLoop
            })
        {
            loop_runs += 1;
            if loop_runs == 60 {
                break;
            }
        }
    }
    assert!(
        battle_music_started.is_some(),
        "battle entry never selected Teach Me Please: {requests:?}; {:?}",
        session.diagnostics()
    );
    assert_eq!(
        session.world().map.displayed,
        Some(battle_map),
        "battle={:?}; map={:?}; scripts={:?}; diagnostics={:?}",
        session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase()),
        session
            .world()
            .map
            .slots
            .slots()
            .iter()
            .map(|slot| (slot.map, slot.status))
            .collect::<Vec<_>>(),
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
            .collect::<Vec<_>>(),
        session.diagnostics()
    );
    assert!(session.world().battle.managers_present);
    assert_eq!(
        loop_runs, 60,
        "opening lesson was not reached within the entry budget"
    );
    assert_eq!(session.world().audio.bgm_playing_bank, Some(1));
    assert_eq!(session.world().audio.bgm[1].staged_music, Some(39));
    Ok(session)
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn ganz_square_lesson_restores_battle_motion_after_scripted_walk() -> io::Result<()> {
    use lycoris_engine::{interpreter::ScriptHost, pad::Ps2PadState, world::WorldHost};
    use lycoris_formats::evd::Script;
    let session = tutorial_entry_session(500, 7, 388, [1, 2, 0, 0, 0])?;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    assets.prepare_script_resource_metadata()?;
    assets.prepare_map_for_script(388, || false)?;
    let mut world = session.world().clone();
    let mut interpreter = session.interpreter().clone();
    interpreter.stop_mode(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        1,
    )?;
    let jack = world.actors.find(1, 0).unwrap();
    // Original commands, in lesson order. Omit dialogue and scoring; exercise
    // the loaded controller/animation handoff, not an automated battle.
    let phases: &[(u32, &[usize], usize)] = &[
        (1, &[0x5c], 60),
        (2, &[0x264, 0x284], 60),
        (2, &[0x3ec, 0x408, 0x418], 60),
        (6, &[], 150),
        (2, &[0x570], 30),
        (2, &[0x604, 0x63c, 0x64c, 0x65c], 12),
    ];
    for (phase, &(script, offsets, runs)) in phases.iter().enumerate() {
        let original = assets.event_script(0x8005, script)?.unwrap();
        let parsed = Script::parse_slice(&original, original.len(), 65535)?;
        let bytes = if offsets.is_empty() {
            original.to_vec()
        } else {
            let mut bytes = original[..12].to_vec();
            for &offset in offsets {
                let instruction = parsed.script.instruction(offset)?;
                bytes.extend_from_slice(&original[offset..instruction.next_offset()]);
            }
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes
        };
        interpreter.set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            },
            bytes.into(),
            1,
            9999,
            1,
            0,
            0.0,
        )?;
        for _ in 0..runs {
            world.set_tick(world.tick() + 1);
            interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            })?;
            world.prepare_pending_model_reads(&mut assets)?;
            world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        }
        let actor = world.actors.get(jack).unwrap();
        let plugin = &world.battle.plugins[&jack];
        let action = &world.battle.character(jack).unwrap().action;
        eprintln!(
            "Ganz phase{phase}: slot{} motion{:?} loader_type{} action_type{} kind{} status{} interrupt4{}",
            actor.animation.motion_active_slot,
            actor.anim.running().map(|r| (r.slot, r.index)),
            plugin.loader_animation_type,
            action.animation_type,
            action.kind,
            action.public_status(),
            action.can_interrupt(4)
        );
        assert!(
            WorldHost {
                world: &mut world,
                assets: &mut assets
            }
            .accuracy_fault()
            .is_none()
        );
    }
    for _ in 0..20 {
        world.battle.pad = Ps2PadState {
            connected: true,
            sticks: [255, 128, 128, 128],
            ..Default::default()
        };
        world.set_tick(world.tick() + 1);
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
    }
    let running = world.actors.get(jack).unwrap().anim.running().unwrap();
    eprintln!(
        "Ganz full stick: slot{} motion{}",
        running.slot, running.index
    );
    assert_eq!(
        running.slot, 0,
        "full stick must use the battle locomotion package"
    );
    assert!(
        matches!(running.index, 3 | 4),
        "full stick must reach battle running: {running:?}"
    );
    let mut volty_motion = false;
    // Attack id10 is native motion25 in battle variant1, encoded as75.
    // Allow the ordinary approach to finish before the attack starts.
    for run in 0..120 {
        world.battle.pad = Ps2PadState {
            connected: true,
            pressed: if run == 0 {
                lycoris_engine::pad::SQUARE
            } else {
                0
            },
            held: lycoris_engine::pad::SQUARE,
            ..Default::default()
        };
        world.set_tick(world.tick() + 1);
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        world.run_actors_with_scripts(&mut assets, 1.0, Some(&mut interpreter))?;
        volty_motion |= world
            .actors
            .get(jack)
            .unwrap()
            .anim
            .running()
            .is_some_and(|r| r.slot == 0 && r.index == 75);
        if volty_motion {
            eprintln!(
                "Ganz Square: battle motion75 started after {} Runs",
                run + 1
            );
            break;
        }
    }
    assert!(
        volty_motion,
        "Square must play the battle Volty attack clip"
    );
    assert!(
        world.battle.character(jack).unwrap().volty.percent() < 10.0,
        "Square must execute the original lesson's Volty attack"
    );
    assert_eq!(
        world.actors.get(jack).unwrap().animation.motion_active_slot,
        0,
        "ActionStandard must reclaim its battle animation slot"
    );
    assert!(
        WorldHost {
            world: &mut world,
            assets: &mut assets
        }
        .accuracy_fault()
        .is_none()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn jarvis_tutorial_original_exit_party_cleanup_succeeds_in_loaded_battle() -> io::Result<()> {
    use lycoris_engine::{
        interpreter::Interpreter,
        world::{NoAssets, WorldHost},
    };
    use lycoris_formats::evd::Script;
    let session = jarvis_tutorial_entry_session()?;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let original = assets.event_script(0x8006, 1)?.unwrap();
    let parsed = Script::parse_slice(&original, original.len(), 65535)?;
    assert_eq!(parsed.script.instruction(0x510)?.opcode(), 0x18);
    // Execute the source's contiguous Release/Add/Current/Active sequence.
    // This isolates exit ownership; it is not a full lesson playthrough.
    let mut bytes = original[..12].to_vec();
    bytes.extend_from_slice(&original[0x4f8..0x530]);
    bytes.extend_from_slice(&0u32.to_le_bytes());
    let mut world = session.world().clone();
    assert_eq!(world.application.task_readiness(4), 4);
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.config.party(),
        [1, 20, 0, 0, 0]
    );
    let mut interpreter = Interpreter::new(
        session.interpreter().flags.clone(),
        session.interpreter().random.clone(),
    );
    interpreter.values = session.interpreter().values.clone();
    interpreter.context.build = GameBuild::Usa;
    interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        bytes.into(),
        1,
        1,
        1,
        0,
        0.0,
    )?;
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    })?;
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.config.party(),
        [1, 0, 0, 0, 0]
    );
    assert_eq!(world.application.task_readiness(4), 4);
    assert!(
        world
            .battle
            .effects
            .owners
            .iter()
            .filter(|owner| owner.identity.character == 20)
            .all(|owner| owner.elements.is_empty())
    );
    Ok(())
}

fn map_740_requests(
    clock: i32,
    world_clock_running: bool,
    runs: u64,
) -> io::Result<Vec<AudioRequestKind>> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    if build != GameBuild::Usa {
        return Err(io::Error::other(
            "BGM source regression requires USA retail data",
        ));
    }
    assets.prepare_map_for_script(740, || false)?;
    let payload = assets
        .map_script(740, 297)?
        .ok_or_else(|| io::Error::other("USA map 740 script 297 absent"))?;
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 297,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    options.policy = PlaybackPolicy {
        world_clock_start_ticks: Some(clock),
        world_clock_running,
        ..PlaybackPolicy::default()
    };
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    Ok(session
        .advance(runs)?
        .into_iter()
        .flat_map(|outcome| {
            outcome
                .audio
                .requests
                .into_iter()
                .map(|request| request.kind)
        })
        .collect())
}

fn first_map_740_selection(clock: i32) -> io::Result<AudioRequestKind> {
    map_740_requests(clock, false, 20)?
        .into_iter()
        .find(|request| matches!(request, AudioRequestKind::BgmSet { .. }))
        .ok_or_else(|| io::Error::other("map 740 script 297 issued no BGM selection in 20 Runs"))
}

fn map_754_script_0_requests(runs: u64) -> io::Result<(Vec<AudioRequestKind>, bool)> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    if build != GameBuild::Usa {
        return Err(io::Error::other(
            "BGM source regression requires USA retail data",
        ));
    }
    assets.prepare_map_for_script(754, || false)?;
    let payload = assets
        .map_script(754, 0)?
        .ok_or_else(|| io::Error::other("USA map 754 script 0 absent"))?;
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    let requests = session
        .advance(runs)?
        .into_iter()
        .flat_map(|outcome| {
            outcome
                .audio
                .requests
                .into_iter()
                .map(|request| request.kind)
        })
        .collect();
    let stale_297 = session.interpreter().script_running(3, 297);
    Ok((requests, stale_297))
}

/// Script 297 is the live field scheduler, not an entry-time inference. Its
/// USA source reads clock 0, reduces it modulo 5,184,000 and selects music 67
/// before 07:00, then music 7 at the boundary. Both requests retain the
/// authored 30-frame transition field and argument-bit-7 flag.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_map_740_script_297_switches_music_at_the_authored_clock_boundary() -> io::Result<()> {
    assert!(matches!(
        first_map_740_selection(1_512_000 - 1)?,
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 67,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        }
    ));
    assert!(matches!(
        first_map_740_selection(1_512_000)?,
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 7,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        }
    ));
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_map_740_script_297_crosses_dusk_with_one_fade_30_replacement() -> io::Result<()> {
    let requests = map_740_requests(3_996_000 - 180, true, 12)?;
    let selections = requests
        .iter()
        .filter_map(|request| match *request {
            AudioRequestKind::BgmSet {
                bank,
                music,
                volume,
                field_08,
                field_0c,
                flags,
            } => Some(BgmInfo {
                bank,
                music,
                volume,
                field_08,
                field_0c,
                flags,
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    let day = selections
        .iter()
        .copied()
        .find(|info| info.music == 7)
        .ok_or_else(|| io::Error::other("no day selection before dusk"))?;
    let night = selections
        .iter()
        .copied()
        .skip_while(|info| info.music != 7)
        .find(|info| info.music == 67)
        .ok_or_else(|| io::Error::other("no night selection after dusk"))?;
    assert_eq!((day.field_08, night.field_08), (30, 30));
    assert!(
        requests
            .iter()
            .filter(|request| matches!(request, AudioRequestKind::BgmPlay { bank: 0 }))
            .count()
            >= 2
    );

    let mut state = BgmState::new();
    state.set_bgm(day);
    state.play_bgm(0);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start {
            bank: 0,
            music: 7,
            ..
        })
    ));
    state.set_bgm(night);
    state.play_bgm(0);
    assert_eq!(
        state.pending(),
        Some(BgmPending {
            bank: 0,
            music: 67,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        })
    );
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 0, fade: 30 })
    );
    for _ in 0..=30 {
        let step = state.run(1.0);
        assert_eq!(step.action, None);
    }
    assert!(!state.ramp().running());
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start {
            bank: 0,
            music: 67,
            flags: 2,
            ..
        })
    ));
    Ok(())
}

/// USA map 754 owns its silence request. Its real script 0 checks for a running
/// mode-3/script-297 slot, and with no stale outside scheduler reaches the
/// authored bank-0 music-0 request carrying field_08=30.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_map_754_script_0_requests_silence_when_script_297_is_absent() -> io::Result<()> {
    let (requests, stale_297) = map_754_script_0_requests(120)?;
    assert!(!stale_297);
    assert!(requests.iter().any(|request| matches!(
        request,
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 0,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 0,
        }
    )));
    Ok(())
}
