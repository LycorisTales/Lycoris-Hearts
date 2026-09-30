//! Real file184/185 selection and authored person actions in native field entry.
use lycoris_engine::{
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_field_npcs_attach_from_authored_actions_and_restore() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("initializer missing"))?;
    let mut clock = ready.state.config.world_clock();
    clock.counters[0] = 8 * 3600 * 60;
    clock.enabled = true;
    clock.running[0] = true;
    clock.selected = 0;
    ready.state.update_world_clock(clock);
    let mut probe = World::new(build, PlaybackPolicy::default());
    probe.install_session_seed(ready.clone());
    probe.field_active = true;

    probe.persons.requested_refresh = true;
    let mut scripts = Interpreter::new(ready.state.flags.clone(), EngineRandom::from_seed(17));
    scripts.values.global = ready.state.global_values;
    for tick in 0..200 {
        probe.set_tick(tick);
        scripts.run(&mut WorldHost {
            world: &mut probe,
            assets: &mut assets,
        })?;
        lycoris_engine::person::run(&mut probe, &mut assets, &mut scripts)?;
        if probe.persons.initialized
            && probe.persons.rebuild_stage == 0
            && probe.persons.people.iter().any(|p| p.schedule.is_some())
        {
            break;
        }
    }
    let mut maps = std::collections::BTreeMap::<u16, usize>::new();
    for p in &probe.persons.people {
        if p.list != 0 && p.map != 0 && p.map < 990 {
            *maps.entry(p.map).or_default() += 1;
        }
    }
    let (&map, &count) = maps
        .iter()
        .max_by_key(|(map, count)| (**count, std::cmp::Reverse(**map)))
        .ok_or_else(|| io::Error::other("no native schedule maps"))?;
    assert!(count >= 2);
    eprintln!(
        "PERSON_FIELD selected map={map} people={count} schedules={}",
        probe.persons.people.iter().filter(|p| p.list != 0).count()
    );
    probe.sync_session_seed(&scripts.flags, scripts.values.global);
    ready.state = probe.session_seed.as_ref().unwrap().state.clone();
    ready.entry.active_map = Some(map as u32);
    if let Ok(directory) = std::env::var("LYCORIS_PERSON_FIELD_DIR") {
        std::fs::create_dir_all(&directory)?;
        fn hex(bytes: &[u8]) -> String {
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        }
        let people = ready
            .state
            .people
            .iter()
            .map(|p| format!("\"{}\"", hex(&p.to_bytes())))
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(
            "{{\"initializer\":\"debug_r2_executed_then_make_all\",\"source_revision_utf8_hex\":\"{}\",\"map\":{map},\"hero_position_bits\":{:?},\"hero_posture_bits\":{:?},\"config_hex\":\"{}\",\"flags\":{:?},\"globals\":{:?},\"personal_records_hex\":[{people}]}}",
            hex(ready.provenance.source_revision.as_bytes()),
            ready.entry.hero_position,
            ready.entry.hero_posture,
            hex(ready.state.config.bytes()),
            ready.state.flags.words(),
            ready.state.global_values
        );
        std::fs::write(Path::new(&directory).join("native-field-seed.json"), json)?;
    }

    assets.prepare_map_for_script(map as u32, &mut || false)?;
    let payload = assets
        .map_script(map as u32, 0)?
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
            (Some(map), 3) => assets.map_script(map, entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(map as u32);
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 30;
    let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    let mut max_attached = 0;
    for _ in 0..360 {
        let snapshot = session.run()?;
        let world = session.world();
        let attached = world
            .actors
            .iter()
            .filter(|a| {
                a.packed & 255 == 0
                    && a.number != world.policy.current_character as u32
                    && a.number < 305
                    && a.data_attached
                    && world
                        .persons
                        .get(a.number as u16)
                        .is_some_and(|p| p.list != 0)
            })
            .count();
        max_attached = max_attached.max(attached);
        if snapshot.tick.0 % 60 == 0 {
            eprintln!(
                "PERSON_FIELD tick={} map={:?} attached={attached} actors={} rebuild={} phases={:?}",
                snapshot.tick.0,
                world.map.displayed,
                world.actors.iter().count(),
                world.persons.rebuild_stage,
                world
                    .persons
                    .people
                    .iter()
                    .filter(|p| p.map == map && p.list != 0)
                    .map(|p| (p.number, p.phase, p.action_script, p.flags, p.percent()))
                    .collect::<Vec<_>>()
            );
        }
    }
    for diagnostic in session
        .world()
        .diagnostics()
        .iter()
        .filter(|d| matches!(d.severity, lycoris_core::Severity::Warning))
    {
        eprintln!("PERSON_DIAG {} {}", diagnostic.code, diagnostic.message);
    }
    assert!(
        max_attached >= 2,
        "authored schedule actions did not attach multiple actors"
    );
    if let Ok(directory) = std::env::var("LYCORIS_PERSON_FIELD_DIR") {
        let rows=session.world().actors.iter().filter(|a|a.number<305).map(|a|format!("{{\"number\":{},\"variant\":{},\"attached\":{},\"position\":{:?},\"yaw\":{},\"action\":{}}}",a.number,a.packed&255,a.data_attached,a.placement.position.as_array(),a.placement.posture.yaw,a.action.unwrap_or(0))).collect::<Vec<_>>().join(",");
        std::fs::write(
            Path::new(&directory).join("native-field-actors-360.json"),
            format!("[{rows}]"),
        )?;
    }
    let target = session.tick();
    let people = session.world().persons.clone();
    let actors: Vec<_> = session
        .world()
        .actors
        .iter()
        .map(|a| {
            (
                a.id,
                a.number,
                a.packed,
                a.data_attached,
                a.placement.position,
                a.movement.progress_percentage(),
            )
        })
        .collect();
    session.seek(lycoris_core::Tick(300), |_| false)?;
    while session.tick() < target {
        session.run()?;
    }
    assert_eq!(session.world().persons, people);
    assert_eq!(
        session
            .world()
            .actors
            .iter()
            .map(|a| (
                a.id,
                a.number,
                a.packed,
                a.data_attached,
                a.placement.position,
                a.movement.progress_percentage()
            ))
            .collect::<Vec<_>>(),
        actors
    );
    Ok(())
}
