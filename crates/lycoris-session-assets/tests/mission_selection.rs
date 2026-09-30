//! Actual USA Thanos mission selection and the Mission1 close/result handshake.
use lycoris_engine::{
    flags::EventFlags,
    game_state::SessionSeed,
    message::{
        WindowInput,
        mission_window::{MissionFocus, MissionPhase},
    },
    pad::{CIRCLE, CROSS, InputContext, Ps2PadState},
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

fn field_from_seed(seed: &SessionSeed) -> io::Result<PlaybackSession> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let map = seed.ready().unwrap().entry.active_map.unwrap();
    assets.prepare_map_for_script(map, || false)?;
    let payload = assets
        .map_script(map, 0)?
        .ok_or_else(|| io::Error::other("map initializer missing"))?;
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: map as i32,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |entry| match entry.mode {
            3 => assets.map_script(entry.map.unwrap_or(map), entry.script),
            1 => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(map);
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 30;
    options.policy.message_auto_advance = true;
    options.policy.window_auto_confirm = None;
    PlaybackSession::start_field(prepared, Box::new(assets), options, seed)
}

fn set_pose(seed: &mut SessionSeed, position: [f32; 3], yaw: f32) {
    let ready = seed.ready_mut().unwrap();
    let position = [position[0], position[1], position[2], 1.0];
    let posture = [0.0f32, yaw, 0.0, 1.0];
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
}

fn mission_day() -> io::Result<PlaybackSession> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (assets, _, _) = SourceAssets::open(Path::new(&path))?;
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    // Cross activates this authored map994 contact.
    // Its script197 invokes800/6. That event offers its confirmation, enables
    // mission flags, sets07:00/resync and flag836, and transfers to map504.
    // A bare R2 title seed has none of that story state.
    set_pose(&mut seed, [16.764292, -2.0, 1345.4662], 7.489655);
    let mut session = field_from_seed(&seed)?;
    for _ in 0..120 {
        session.run()?;
    }
    session.set_pad_state(Ps2PadState {
        connected: true,
        held: CROSS,
        pressed: CROSS,
        ..Default::default()
    });
    session.run()?;
    session.set_pad_state(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    let mut saw_setup = false;
    let mut completed = false;
    for elapsed in 0..1800 {
        session.run()?;
        saw_setup |= session
            .interpreter()
            .slots_snapshot()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 6);
        let world = session.world();
        if saw_setup
            && world.map.displayed == Some(504)
            && session.interpreter().flags.get(836)
            && !session.interpreter().flags.get(0)
            && !world.talk.runtime.window_open()
            && world
                .persons
                .get(32)
                .is_some_and(|person| person.map == 504 && person.phase == 16)
            && !session
                .interpreter()
                .slots_snapshot()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 6)
        {
            completed = true;
            break;
        }
        if elapsed % 12 == 0 && world.talk.snapshot.balloon.live.is_some() {
            session.push_window_input(WindowInput::Confirm);
        }
        if elapsed % 300 == 0 {
            eprintln!(
                "MISSION_SETUP tick={} map={:?} seen800_6={saw_setup} control={} eligible={} rows={} persons_stage={} clock={:?}",
                session.tick().0,
                session.world().map.displayed,
                session.interpreter().flags.get(0),
                session.interpreter().flags.get(836),
                lycoris_engine::message::mission_window::rows(&session.interpreter().flags).len(),
                session.world().persons.rebuild_stage,
                session.world().map.time_transition
            );
        }
    }
    assert!(
        saw_setup,
        "Cross at the supplied debug-room contact must start authored800/6"
    );
    assert!(
        completed,
        "authored800/6 must populate the mission day and finish map504 transition"
    );
    assert!(
        !lycoris_engine::message::mission_window::rows(&session.interpreter().flags).is_empty()
    );
    let mut seed = SessionSeed::Ready(Box::new(session.session_seed().unwrap().clone()));
    seed.ready_mut().unwrap().entry.active_map = Some(504);
    // Only the approach pose changes at this saved-state boundary; all story,
    // inventory, clock and chosen daily schedules come from completed800/6.
    set_pose(&mut seed, [104.573685, -0.50000167, 131.38333], 6.332851);
    super::person_interaction::export_visual_seed(seed.ready().unwrap(), None)?;
    eprintln!(
        "MISSION_SETUP_DONE tick={} globals18_21={:?} day={} time={}",
        session.tick().0,
        &session.interpreter().values.global[18..22],
        session.interpreter().values.global[37],
        session.world().map.world_clock.counters[0]
    );
    field_from_seed(&seed)
}

fn hero_position(session: &PlaybackSession) -> [f32; 3] {
    session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap()
        .placement
        .position
        .as_array()
}

fn item_count(session: &PlaybackSession, item: u32) -> io::Result<u32> {
    let seed = session.session_seed().unwrap();
    let bytes = &seed.resources.item_parameters;
    let table = lycoris_formats::item_parameters::ItemParameters::parse(bytes, bytes.len() / 28)?;
    let person = seed
        .state
        .people
        .get(u32::from(seed.state.config.current_character()))
        .unwrap();
    person.inventory.one_item_num(&table, item)
}

fn field_recovered(session: &PlaybackSession) -> bool {
    let world = session.world();
    let person = world.persons.get(32).unwrap();
    person.phase == 16
        && person.flags[2] & 12 == 0
        && !session.interpreter().flags.get(0)
        && !world.talk.runtime.window_open()
        && world.talk.snapshot.balloon.live.is_none()
        && !world
            .messages
            .windows
            .processes()
            .iter()
            .any(|p| p.id == 1 || p.id == 24)
        && world.input_context() == InputContext::Overworld
}

fn talk(session: &mut PlaybackSession) -> io::Result<()> {
    session.set_pad_state(Ps2PadState {
        connected: true,
        held: CIRCLE,
        pressed: CIRCLE,
        ..Default::default()
    });
    session.run()?;
    session.set_pad_state(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_thanos_selects_mission_finishes_authored_acceptance_and_recovers() -> io::Result<()> {
    let mut session = mission_day()?;
    for _ in 0..120 {
        session.run()?;
    }
    let hero = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap();
    assert!(
        hero.floor_hit,
        "supplied approach pose must remain walkable"
    );
    assert_eq!(session.interpreter().values.global[19], 0);
    // Script6 mission1 arm +0x13C copies item24 to its own local1000.
    // The receipt +0x68C must resolve item reference9900 from that same slot.
    let receipt_before = item_count(&session, 24)?;
    let start = session.tick();
    talk(&mut session)?;
    let mut selected = None;
    let mut saw_take_ask = false;
    let mut saw_item_get = false;
    let mut recovered = false;
    let mut saw_dialogue = false;
    let mut greetings = 0;
    let mut exported_list = false;
    for elapsed in 0..3600 {
        session.run()?;
        let world = session.world();
        let view = &world.talk.snapshot;
        saw_dialogue |= view.page.is_some() && view.total > 0;
        if !exported_list
            && view.windows.mission.as_ref().is_some_and(|mission| {
                mission.phase == MissionPhase::Active && mission.focus == MissionFocus::List
            })
        {
            super::person_interaction::export_visual_checkpoint(
                &session,
                "mission-list",
                Some(32),
            )?;
            exported_list = true;
        }
        if let Some(mission) = &view.windows.mission {
            if mission.phase == MissionPhase::Active && mission.focus == MissionFocus::TakeAsk {
                saw_take_ask = true;
                selected = mission.selected_mission;
            }
        }
        saw_item_get |= world
            .messages
            .windows
            .processes()
            .iter()
            .any(|p| p.id == 24);
        if saw_item_get && field_recovered(&session) {
            recovered = true;
            super::person_interaction::export_visual_checkpoint(
                &session,
                "mission-return",
                Some(32),
            )?;
            break;
        }
        if selected.is_none() && saw_dialogue && field_recovered(&session) {
            // Member4 +0x130 first gives packet96 and sets personal script bit0.
            // Re-interact after that authored greeting; do not pre-set the bit.
            greetings += 1;
            assert!(
                greetings <= 3,
                "mission-day dialogue did not reach its authored mission option"
            );
            saw_dialogue = false;
            talk(&mut session)?;
            continue;
        }
        if elapsed % 12 == 0
            && (view.balloon.live.is_some()
                || view.windows.mission.is_some()
                || world
                    .messages
                    .windows
                    .processes()
                    .iter()
                    .any(|p| p.id == 24))
        {
            session.push_window_input(WindowInput::Confirm);
        }
        if elapsed % 300 == 0 {
            eprintln!(
                "MISSION_PROGRESS tick={} globals18_21={:?} control={} mission={:?} windows={:?} slots={:?}",
                session.tick().0,
                &session.interpreter().values.global[18..22],
                session.interpreter().flags.get(0),
                session.world().talk.snapshot.windows.mission,
                session
                    .world()
                    .messages
                    .windows
                    .processes()
                    .iter()
                    .map(|p| (p.id, p.result()))
                    .collect::<Vec<_>>(),
                session
                    .interpreter()
                    .slots_snapshot()
                    .iter()
                    .filter(|s| s.live())
                    .map(|s| (
                        s.index,
                        s.mode(),
                        s.script_number,
                        s.cursor.0,
                        s.defaults.character,
                        s.triggers
                    ))
                    .collect::<Vec<_>>()
            );
        }
    }
    let selected = selected.expect("authored list must open Take Mission confirmation");
    assert!(saw_take_ask);
    assert_eq!(
        selected, 1,
        "the authored debug mission day lists mission1 first"
    );
    assert_eq!(
        session.interpreter().values.global[19],
        u32::from(selected),
        "native accept writes current mission global19"
    );
    assert!(
        saw_item_get,
        "authored script6 must pass Mission1 close polling and open its item receipt"
    );
    assert!(
        recovered,
        "authored mission acceptance must finish and restore field control"
    );
    assert_eq!(
        item_count(&session, 24)?,
        receipt_before + 1,
        "script6 local1000 must grant one actual item24 through receipt24"
    );
    let accepted = session.tick();
    let before_move = hero_position(&session);
    let target = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 32)
        .unwrap()
        .placement
        .position;
    let camera = &session.world().camera;
    let camera_yaw = lycoris_engine::field_control::camera_base_yaw(
        camera.target.x - camera.position.x,
        camera.target.z - camera.position.z,
    );
    let away_yaw = lycoris_engine::movement::look_at(target.as_array(), before_move).1;
    let stick_angle = away_yaw - camera_yaw + std::f32::consts::FRAC_PI_2;
    let raw_axis = |axis: f32| -> u8 {
        if axis.abs() < 0.5 {
            128
        } else {
            (128.0 + axis.signum() * (axis.abs() + 32.0))
                .round()
                .clamp(0.0, 255.0) as u8
        }
    };
    session.set_pad_state(Ps2PadState {
        connected: true,
        sticks: [
            raw_axis(stick_angle.cos() * 90.0),
            raw_axis(stick_angle.sin() * 90.0),
            128,
            128,
        ],
        ..Default::default()
    });
    for _ in 0..45 {
        session.run()?;
    }
    session.set_pad_state(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    session.run()?;
    let after_move = hero_position(&session);
    assert_ne!(
        before_move, after_move,
        "mission acceptance must release actual pad movement"
    );
    let end = session.tick();
    session.seek(start, |_| false)?;
    assert_eq!(session.interpreter().values.global[19], 0);
    session.seek(end, |_| false)?;
    assert_eq!(session.interpreter().values.global[19], u32::from(selected));
    assert_eq!(hero_position(&session), after_move);
    assert!(field_recovered(&session));
    assert_eq!(item_count(&session, 24)?, receipt_before + 1);
    eprintln!(
        "MISSION_ACCEPT selected={selected} receipt=true item24_delta=1 recovered_at={} end={} before_move={before_move:?} after_move={after_move:?}",
        accepted.0, end.0
    );
    Ok(())
}
