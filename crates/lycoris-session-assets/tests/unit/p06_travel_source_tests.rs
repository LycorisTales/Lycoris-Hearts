//! Bounded source-qualified FL04 travel and same-map reload acceptance.
use crate::SourceAssets;
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    commands::DecodedCommand,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::evd::Script;
use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc};

const SOURCE_MAP: u32 = 754;
const SOURCE_41_OFFSET: usize = 3136;

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> Vec<u8> {
    let header = u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16);
    let mut bytes = header.to_le_bytes().to_vec();
    for word in operands {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn bounded_travel(payload: &[u8], destination: u32) -> io::Result<Arc<[u8]>> {
    let script = Script::parse_slice(payload, payload.len(), 65535)?;
    let source = DecodedCommand::from_instruction(&script.script.instruction(SOURCE_41_OFFSET)?)?;
    assert_eq!(
        (source.opcode, source.argument, source.operand_count),
        (0x41, 0, 0)
    );
    assert!(!source.keep_going);
    let mut bytes = payload
        .get(..12)
        .ok_or_else(|| io::Error::other("source EVD header absent"))?
        .to_vec();
    bytes[4..12].fill(0);
    let authored = payload
        .get(SOURCE_41_OFFSET..SOURCE_41_OFFSET + 4)
        .ok_or_else(|| io::Error::other("source opcode41 absent"))?;
    // This continuation is map script1. Script0 must finish before the
    // initializer's state8 can release and a second transition can begin.
    bytes.extend(command(0x03, 0, &[9]));
    bytes.extend(command(0x40, 0x01, &[destination]));
    // Retain native purge/swap bits. Disable automatic mode-3 map script start
    // to bound this test to the person/map transition and its script owner.
    bytes.extend(command(0x44, 0x13, &[]));
    bytes.extend(command(0x00, 0, &[]));
    assert_eq!(authored.len(), 4);
    Ok(bytes.into())
}

fn run_transition(
    path: &PathBuf,
    seed: &lycoris_engine::game_state::SessionSeed,
    home: u16,
    destination: u32,
    watched: &[u16],
) -> io::Result<()> {
    let (mut assets, build, revision) = SourceAssets::open(path)?;
    assets.prepare_map_for_script(SOURCE_MAP, || false)?;
    assets.prepare_map_for_script(u32::from(home), || false)?;
    assets.prepare_script_resource_metadata()?;
    let source = assets
        .map_script(SOURCE_MAP, 0)?
        .ok_or_else(|| io::Error::other("source map754/0 absent"))?;
    let bounded = bounded_travel(&source, destination)?;
    let mut entry = source[..12].to_vec();
    entry[4..12].fill(0);
    entry.extend_from_slice(&source[SOURCE_41_OFFSET..SOURCE_41_OFFSET + 4]);
    entry.extend(command(0x04, 3, &[1]));
    entry.extend(command(0, 0, &[]));
    // Keep this harness local to the provider: replace only its prepared
    // map-script table, never the ISO. The rest of map/model/person data is
    // the real USA source. Runtime script lookup must see the bounded child;
    // PreparedEvent discovery by itself only collects dependency metadata.
    let mut scripts = b"Kods".to_vec();
    for word in [2u32, 0, entry.len() as u32] {
        scripts.extend(word.to_le_bytes());
    }
    scripts.extend_from_slice(&entry);
    scripts.extend_from_slice(&bounded);
    assets
        .map_scripts
        .insert(u32::from(home), Some(Arc::new(scripts)));
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: i32::from(home),
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        entry.into(),
        DiscoveryLimits::default(),
        |address| Ok((address.mode == 3 && address.script == 1).then(|| bounded.clone())),
    )?;
    prepared.add_map_dependency(u32::from(home));
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 4;
    let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, seed)?;
    let mut states = Vec::new();
    let mut counts = Vec::new();
    let mut started = false;
    let mut file_trace = BTreeMap::new();
    for _ in 0..30 {
        session.run()?;
        let world = session.world();
        file_trace.insert(session.tick().0, world.character_files.clone());
        if !started && !world.map.transition.is_some_and(|t| t.state <= 7) {
            continue; // Bootstrap states 8..10 are not the tested departure.
        }
        counts.push(
            watched
                .iter()
                .filter(|&&n| world.actors.find(u32::from(n), 0).is_some())
                .count(),
        );
        if let Some(transition) = world.map.transition {
            started = true;
            states.push(transition.state);
        } else if started {
            break;
        }
    }
    eprintln!(
        "P06_TRAVEL home={home} destination={destination} tick={} states={states:?} counts={counts:?} phases={:?} files={:?}",
        session.tick().0,
        watched
            .iter()
            .map(|&n| (n, session.world().persons.get(n).unwrap().phase))
            .collect::<Vec<_>>(),
        session
            .world()
            .character_files
            .nodes()
            .iter()
            .filter(|(k, _)| watched.contains(&k.character))
            .map(|(k, v)| (*k, v.references))
            .collect::<Vec<_>>()
    );
    assert!(started, "opcode44 did not start a transition");
    for state in 4..=7 {
        assert!(states.contains(&state), "native state {state} missing");
    }
    assert!(session.world().map.transition.is_none());
    assert_eq!(session.world().map.displayed, Some(destination));
    assert_eq!(
        counts.first(),
        Some(&watched.len()),
        "source opcode41 did not enter both scheduled people"
    );
    let expected = if destination == u32::from(home) {
        watched.len()
    } else {
        0
    };
    assert_eq!(counts.last(), Some(&expected));
    for &person in watched {
        let count = session
            .world()
            .actors
            .iter()
            .filter(|actor| actor.number == u32::from(person) && actor.packed == 0)
            .count();
        assert_eq!(
            count,
            usize::from(destination == u32::from(home)),
            "person {person} actor count"
        );
    }
    let resident: Vec<_> = session
        .world()
        .character_files
        .nodes()
        .iter()
        .filter(|(key, _)| watched.contains(&key.character))
        .collect();
    assert_eq!(
        resident.len(),
        expected,
        "one action file per visible source person"
    );
    for (key, node) in resident {
        assert_eq!(key.kind, lycoris_engine::character_files::ACTION_KIND);
        assert_eq!(
            node.references, 1,
            "same-map reload must not duplicate action refs"
        );
        assert!(matches!(
            node.phase,
            lycoris_engine::character_files::FilePhase::Ready { .. }
        ));
    }
    for &person in watched {
        let phase = session.world().persons.get(person).unwrap().phase;
        if destination == u32::from(home) {
            assert!(phase >= 1, "same-map reload must keep person in the map");
        } else {
            assert_eq!(phase, 0, "departure resets source person phase");
        }
    }
    let end = session.tick();
    let final_people = session.world().persons.clone();
    let final_actors: Vec<_> = session
        .world()
        .actors
        .iter()
        .map(|actor| (actor.number, actor.packed, actor.id))
        .collect();
    session.seek(Tick(end.0.saturating_sub(3)), |_| false)?;
    assert_eq!(
        &session.world().character_files,
        file_trace
            .get(&session.tick().0)
            .expect("original seek boundary"),
        "seek must restore exact shared-file ownership",
    );
    while session.tick() < end {
        session.run()?;
        assert_eq!(
            &session.world().character_files,
            file_trace
                .get(&session.tick().0)
                .expect("original replay Run"),
            "replay must preserve file phases, references, incarnations and bytes",
        );
    }
    assert_eq!(session.world().persons, final_people);
    assert_eq!(
        session
            .world()
            .actors
            .iter()
            .map(|actor| (actor.number, actor.packed, actor.id))
            .collect::<Vec<_>>(),
        final_actors
    );
    Ok(())
}

#[test]
fn source_opcode41_departure_and_same_map_reload() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source is unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("R2 seed missing"))?;
    let mut probe = World::new(build, PlaybackPolicy::default());
    probe.install_session_seed(ready.clone());
    let mut scripts = Interpreter::new(ready.state.flags.clone(), EngineRandom::from_seed(17));
    scripts.values.global = ready.state.global_values;
    probe.persons.requested_refresh = true;
    for tick in 0..200 {
        probe.set_tick(tick);
        scripts.run(&mut WorldHost {
            world: &mut probe,
            assets: &mut assets,
        })?;
        lycoris_engine::person::run(&mut probe, &mut assets, &mut scripts)?;
        if probe.persons.initialized && probe.persons.rebuild_stage == 0 {
            break;
        }
    }
    assert!(probe.persons.initialized);
    assert_eq!(probe.persons.rebuild_stage, 0);
    let mut maps = BTreeMap::<u16, Vec<u16>>::new();
    for person in &probe.persons.people {
        if person.number > 1
            && person.number < 305
            && person.list != 0
            && person.map > 0
            && person.map < 990
            && person.priority <= 5
            && (person.schedule.is_some() || person.schedule_executing)
            && person.phase == 0
        {
            maps.entry(person.map).or_default().push(person.number);
        }
    }
    let (&home, people) = maps
        .iter()
        .find(|(map, people)| **map != SOURCE_MAP as u16 && people.len() == 2)
        .ok_or_else(|| io::Error::other("no source-selected two-person home map"))?;
    probe.sync_session_seed(&scripts.flags, scripts.values.global);
    ready.state = probe.session_seed.as_ref().unwrap().state.clone();
    ready.entry.active_map = Some(u32::from(home));
    run_transition(&path, &seed, home, SOURCE_MAP, people)?;
    run_transition(&path, &seed, home, u32::from(home), people)?;
    Ok(())
}
