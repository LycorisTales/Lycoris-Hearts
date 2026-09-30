//! Native field clock, authored common event 800/1 and checkpoint replay.
use lycoris_engine::{
    flags::EventFlags,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::{
        EventAssets,
        clock::{DAY_TICKS, MINUTE_TICKS},
    },
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_natural_midnight_runs_common_event_once_and_restores() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("initializer missing"))?;
    let mut clock = ready.state.config.world_clock();
    clock.counters[0] = DAY_TICKS - 11 * MINUTE_TICKS;
    clock.running[0] = true;
    clock.enabled = true;
    clock.selected = 0;
    ready.state.update_world_clock(clock);
    let map = ready
        .entry
        .active_map
        .ok_or_else(|| io::Error::other("map missing"))?;
    assets.prepare_map_for_script(map, &mut || false)?;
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
        |entry| match (entry.map, entry.mode) {
            (nested_map, 3) => assets.map_script(nested_map.unwrap_or(map), entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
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
    let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    let mut begins = 0;
    let mut was_transition = false;
    let mut common_seen = false;
    let mut middle = None;
    let mut completed = None;
    let mut last_state = None;
    for _ in 0..2400 {
        let result = session.run()?;
        let world = session.world();
        let current = world.map.time_transition.map(|t| (t.step, t.sub_state));
        if current != last_state {
            eprintln!(
                "CLOCK tick={} clock={} transition={current:?} rebuild={} actors={} event={:?}",
                result.tick.0,
                world.map.world_clock.counters[0],
                world.persons.rebuild_stage,
                world.actors.iter().count(),
                world.event_file
            );
            last_state = current;
        }
        if current.is_some() && !was_transition {
            begins += 1;
        }
        if current.is_some() && result.tick.0 % 30 == 0 {
            middle.get_or_insert(result.tick);
        }
        common_seen |= world.event_file == Some(800)
            && session.interpreter().slots().iter().any(|s| {
                s.live() && s.mode() == 1 && s.script_number == 1 && s.defaults.character == 0
            });
        if current.is_none() && was_transition {
            completed = Some(result.tick);
            break;
        }
        was_transition = current.is_some();
    }
    assert_eq!(begins, 1, "natural boundary must arm exactly once");
    assert!(common_seen, "authored 800/1 never started");
    let end = completed.ok_or_else(|| {
        io::Error::other(format!(
            "clock transition stalled: {:?}; flags0={}99={}; personsStage={}",
            session.world().map.time_transition,
            session.interpreter().flags.get(0),
            session.interpreter().flags.get(99),
            session.world().persons.rebuild_stage
        ))
    })?;
    let middle = middle.ok_or_else(|| io::Error::other("transition crossed no checkpoint"))?;
    assert_eq!(session.world().persons.rebuild_stage, 0);
    assert!(session.world().clock_environment.actors.is_empty());
    assert!(!session.world().clock_environment.camera_halted);
    assert_eq!(
        session.world().map.world_clock.counters[0],
        DAY_TICKS + MINUTE_TICKS
    );
    let expected_people = session.world().persons.clone();
    let expected_clock = session.world().map.world_clock;
    let expected_actors: Vec<_> = session
        .world()
        .actors
        .iter()
        .map(|a| (a.id, a.number, a.halt_mask, a.placement.position))
        .collect();
    session.seek(middle, |_| false)?;
    assert!(session.world().map.time_transition.is_some());
    while session.tick() < end {
        session.run()?;
    }
    assert_eq!(session.world().persons, expected_people);
    assert_eq!(session.world().map.world_clock, expected_clock);
    assert_eq!(
        session
            .world()
            .actors
            .iter()
            .map(|a| (a.id, a.number, a.halt_mask, a.placement.position))
            .collect::<Vec<_>>(),
        expected_actors
    );
    let hero = session.world().policy.current_character;
    let before = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(hero))
        .unwrap()
        .placement
        .position;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    for _ in 0..45 {
        pad.sample(true, 0, [128, 255, 128, 128], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
    }
    let after = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(hero))
        .unwrap()
        .placement
        .position;
    assert_ne!(
        before, after,
        "field movement must recover after the clock event"
    );
    assert!(session.world().map.time_transition.is_none());
    eprintln!(
        "CLOCK_ACCEPT end={} checkpoint={} before={before:?} after={after:?}",
        end.0, middle.0
    );
    Ok(())
}
