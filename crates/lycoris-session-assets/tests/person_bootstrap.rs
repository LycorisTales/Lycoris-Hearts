//! Fresh debug-title R1 semantics using the shipped USA initializer/map scripts.
//! The debug shortcut is ported over retail assets; no populated-day fixture is
//! substituted for the title's 15:00 clock or its empty personal schedule lists.
use lycoris_core::Tick;
use lycoris_engine::{
    boot::TitleScriptFlags,
    flags::EventFlags,
    game_state::{SeedSource, SessionSeed},
    pad::R1,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::{EventAssets, clock::DAY_TICKS},
};
use lycoris_session_assets::SourceAssets;
use std::{collections::BTreeMap, io, path::Path};

fn field_session(path: &Path, seed: &SessionSeed) -> io::Result<PlaybackSession> {
    let (mut assets, build, revision) = SourceAssets::open(path)?;
    let map = seed
        .ready()
        .and_then(|s| s.entry.active_map)
        .ok_or_else(|| io::Error::other("field seed has no map"))?;
    assets.prepare_map_for_script(map, || false)?;
    let payload = assets
        .map_script(map, 0)?
        .ok_or_else(|| io::Error::other("authored map initializer missing"))?;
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
            (nested, 3) => assets.map_script(nested.unwrap_or(map), entry.script),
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
    options.checkpoints.interval = 300;
    PlaybackSession::start_field(prepared, Box::new(assets), options, seed)
}

fn selected(session: &PlaybackSession) -> usize {
    session
        .world()
        .persons
        .people
        .iter()
        .filter(|p| p.list != 0)
        .count()
}

fn visible_people(session: &PlaybackSession) -> Vec<u16> {
    let world = session.world();
    world
        .actors
        .iter()
        .filter_map(|actor| {
            (actor.number != u32::from(world.policy.current_character)
                && actor.packed & 255 == 0
                && actor.data_attached
                && !actor.render.no_render
                && world
                    .persons
                    .get(actor.number as u16)
                    .is_some_and(|p| p.list != 0 && p.phase == 16 && p.flags[2] & 32 == 0))
            .then_some(actor.number as u16)
        })
        .collect()
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH; runs the fresh R1 day"]
fn source_fresh_r1_keeps_empty_schedules_until_native_midnight() -> io::Result<()> {
    let source = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let path = Path::new(&source);
    let (assets, _, _) = SourceAssets::open(path)?;
    let initializer = assets.session_initializer_assets()?;
    let (seed, report) = initializer.fresh_r1_executed()?;
    assert!(report.finished);
    let ready = seed.ready().unwrap();
    assert_eq!(
        TitleScriptFlags::from_event_flags(&ready.state.flags).development_entry(R1),
        Some(SeedSource::FreshR1)
    );
    assert_eq!(ready.entry.active_map, Some(754));
    assert_eq!(ready.state.config.world_clock().counter(0), 8_424_000);
    assert_eq!(ready.entry.global_status, 0);
    assert!(
        ready
            .state
            .people
            .iter()
            .all(|p| p.prefix()[0x70..0x72] == [0, 0])
    );
    let initial_day_value = ready.state.global_values[37];
    drop(assets);
    let mut session = field_session(path, &seed)?;
    let mut transition_started = None;
    let mut selection_started = None;
    let mut completed = None;
    for _ in 0..36_000 {
        let outcome = session.run()?;
        let world = session.world();
        if world.map.time_transition.is_some() && transition_started.is_none() {
            transition_started = Some(outcome.tick);
            eprintln!(
                "R1_BOOT transition tick={} clock={} selected={}",
                outcome.tick.0,
                world.map.world_clock.counter(0),
                selected(&session)
            );
        }
        if transition_started.is_none() {
            assert_eq!(
                selected(&session),
                0,
                "fresh R1 selected schedules before its first native midnight at tick {}",
                outcome.tick.0
            );
            assert_eq!(world.persons.rebuild_stage, 0);
            assert!(!world.persons.requested_refresh);
            assert!(visible_people(&session).is_empty());
            assert!(
                !session
                    .interpreter()
                    .slots()
                    .iter()
                    .any(|s| s.live() && s.mode() == 11)
            );
            assert_eq!(session.interpreter().values.global[37], initial_day_value);
        }
        if world.persons.rebuild_stage != 0 && selection_started.is_none() {
            assert!(transition_started.is_some());
            selection_started = Some(outcome.tick);
            eprintln!(
                "R1_BOOT make_all tick={} clock={} stage={}",
                outcome.tick.0,
                world.map.world_clock.counter(0),
                world.persons.rebuild_stage
            );
        }
        if transition_started.is_some() && world.map.time_transition.is_none() {
            assert!(selection_started.is_some());
            completed = Some(outcome.tick);
            break;
        }
        if outcome.tick.0 % 3_600 == 0 {
            eprintln!(
                "R1_BOOT tick={} clock={} selected={} visible={:?}",
                outcome.tick.0,
                world.map.world_clock.counter(0),
                selected(&session),
                visible_people(&session)
            );
        }
    }
    let completed = completed.ok_or_else(|| {
        io::Error::other(format!(
            "fresh R1 did not finish midnight: tick={} clock={} transition={:?}",
            session.tick().0,
            session.world().map.world_clock.counter(0),
            session.world().map.time_transition
        ))
    })?;
    assert!(
        transition_started.unwrap() > Tick(30_000),
        "the original title clock must run naturally from 15:00"
    );
    assert_eq!(session.world().persons.rebuild_stage, 0);
    assert!(selected(&session) > 20);
    assert_eq!(session.interpreter().values.global[37], 2);
    assert_eq!(
        session.world().map.world_clock.counter(0),
        2 * DAY_TICKS + 3_600
    );
    for _ in 0..8 {
        session.run()?;
    }
    let mut maps = BTreeMap::<u16, usize>::new();
    for p in &session.world().persons.people {
        if p.list != 0 && p.map != 0 && p.map < 990 && p.flags[2] & 32 == 0 {
            *maps.entry(p.map).or_default() += 1;
        }
    }
    let (&map, _) = maps
        .iter()
        .max_by_key(|(map, count)| (**count, std::cmp::Reverse(**map)))
        .ok_or_else(|| io::Error::other("midnight did not populate any authored maps"))?;
    let expected_selected = selected(&session);
    let mut resumed = SessionSeed::Ready(Box::new(session.session_seed().unwrap().clone()));
    resumed.ready_mut().unwrap().entry.active_map = Some(u32::from(map));
    let mut resumed = field_session(path, &resumed)?;
    let mut visible = Vec::new();
    for _ in 0..180 {
        resumed.run()?;
        assert_eq!(
            resumed.world().persons.rebuild_stage,
            0,
            "loading selected records must not run MakeAll again"
        );
        assert_eq!(selected(&resumed), expected_selected);
        visible = visible_people(&resumed);
        if visible.len() >= 2 {
            break;
        }
    }
    assert!(
        visible.len() >= 2,
        "native midnight schedules never attached authored NPC models: map={map}, visible={visible:?}"
    );
    eprintln!(
        "R1_BOOT_ACCEPT start=8424000 first_transition={} first_selection={} complete={} selected={} resumed_map={} visible={visible:?}",
        transition_started.unwrap().0,
        selection_started.unwrap().0,
        completed.0,
        expected_selected,
        map
    );
    Ok(())
}
