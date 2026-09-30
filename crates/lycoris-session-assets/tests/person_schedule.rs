use lycoris_engine::{
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};
#[test]
#[ignore = "requires original source through LYCORIS_GAME_PATH"]
fn source_schedule_selection_and_cached_assets() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    let initializer = assets.session_initializer_assets()?;
    let (seed, _) = initializer.debug_r2_executed()?;
    let seed = seed
        .ready()
        .ok_or_else(|| io::Error::other("missing debug seed"))?
        .clone();
    let mut world = World::new(build, PlaybackPolicy::default());
    let mut interpreter = Interpreter::new(seed.state.flags.clone(), EngineRandom::from_seed(0));
    interpreter.values.global = seed.state.global_values;
    world.install_session_seed(seed);
    // Exercise MakeAll explicitly; field initialization is not its trigger.
    world.persons.requested_refresh = true;
    let pack = assets.person_schedule_assets()?.unwrap();
    assert!(pack.selection.len() > 250);
    assert!(pack.lists.len() > 400);
    for _ in 0..200 {
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
        if world.persons.initialized && world.persons.rebuild_stage == 0 {
            break;
        }
    }
    assert_eq!(world.persons.rebuild_stage, 0);
    let selected = world.persons.people.iter().filter(|p| p.list != 0).count();
    eprintln!("selected {selected}");
    assert!(selected > 20);
    if let Ok(directory) = std::env::var("LYCORIS_PERSON_AUDIT_DIR") {
        std::fs::create_dir_all(&directory)?;
        for (number, script) in &pack.selection {
            std::fs::write(
                Path::new(&directory).join(format!("selection-{number}.evd")),
                script.as_ref(),
            )?;
        }

        for person in world
            .persons
            .people
            .iter()
            .filter(|person| person.list != 0)
        {
            if let Some(script) =
                assets.person_act_script_for_action(person.number, 0, person.list, 2, Some(300))?
            {
                std::fs::write(
                    Path::new(&directory).join(format!(
                        "person-{}-action-{}-300.evd",
                        person.number, person.list
                    )),
                    script.as_ref(),
                )?;
            }
            if let Some(script) =
                assets.person_act_script_for_action(person.number, 0, person.list, 5, None)?
            {
                std::fs::write(
                    Path::new(&directory).join(format!(
                        "person-{}-action-{}-kick.evd",
                        person.number, person.list
                    )),
                    script.as_ref(),
                )?;
            }
        }
    }
    let mut warning_counts = std::collections::BTreeMap::new();
    for d in world.diagnostics() {
        if matches!(d.severity, lycoris_core::Severity::Warning) {
            *warning_counts.entry(d.code.clone()).or_insert(0usize) += 1;
        }
    }
    let mut examples = std::collections::BTreeSet::new();
    for d in world.diagnostics() {
        if d.code == "script.condition.base_unimplemented"
            || d.code == "script.command.unimplemented"
            || d.code == "session.battle.unowned"
        {
            if examples.insert(d.message.clone()) {
                eprintln!("{} {}", d.code, d.message);
            }
            if examples.len() >= 20 {
                break;
            }
        }
    }
    eprintln!("diagnostic counts: {warning_counts:?}");
    for code in [
        "script.condition.base_unimplemented",
        "script.command.unimplemented",
        "session.battle.unowned",
    ] {
        assert!(
            !warning_counts.contains_key(code),
            "source schedule dependency remains unowned: {code}"
        );
    }
    assert!(std::sync::Arc::ptr_eq(
        &pack,
        &assets.person_schedule_assets()?.unwrap()
    ));
    Ok(())
}

#[test]
#[ignore = "requires original source through LYCORIS_GAME_PATH"]
fn source_authored_story_flag_selects_distinct_schedule_lists() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    let pack = assets.person_schedule_assets()?.unwrap();
    // Discover a source selector consisting of three flag-run comparisons,
    // followed by three C0 arms. No NPC number, flag, or list is hardcoded.
    let candidate = pack
        .selection
        .iter()
        .find_map(|(person, bytes)| {
            if *person == 0 || *person >= 305 {
                return None;
            }
            let mut commands = Vec::new();
            let mut offset = 12;
            while offset + 4 <= bytes.len() {
                let header = u32::from_le_bytes(bytes[offset..offset + 4].try_into().ok()?);
                let opcode = header as u8;
                let count = if opcode >= 0xf0 {
                    0
                } else {
                    (header >> 8 & 255) as usize
                };
                if offset + 4 + count * 4 > bytes.len() {
                    return None;
                }
                let words = bytes[offset + 4..offset + 4 + count * 4]
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    .collect::<Vec<_>>();
                commands.push((opcode, words));
                offset += 4 + count * 4;
            }
            if commands.len() != 10
                || commands[..3]
                    .iter()
                    .any(|(op, w)| *op != 2 || w.len() != 3 || w[0] >> 24 != 1)
            {
                return None;
            }
            let flag_run = commands[0].1[1];
            if commands[..3].iter().any(|(_, w)| w[1] != flag_run) {
                return None;
            }
            let assignments = [&commands[4], &commands[6], &commands[8]];
            if assignments
                .iter()
                .any(|(op, w)| *op != 0xc0 || w.len() != 2 || w[0] & 65535 != *person)
            {
                return None;
            }
            Some((
                *person as u16,
                flag_run,
                std::array::from_fn::<_, 3, _>(|i| (commands[i].1[2], assignments[i].1[1] as u16)),
            ))
        })
        .ok_or_else(|| io::Error::other("no authored three-way flag schedule selector found"))?;
    let initializer = assets.session_initializer_assets()?;
    let (seed, _) = initializer.debug_r2_executed()?;
    for (value, expected) in candidate.2 {
        let mut seed = seed.ready().unwrap().clone();
        for bit in 0..((candidate.1 >> 16 & 15) + 1) {
            seed.state
                .flags
                .set((candidate.1 & 65535) + bit, value & (1 << bit) != 0);
        }
        let mut interpreter =
            Interpreter::new(seed.state.flags.clone(), EngineRandom::from_seed(0));
        interpreter.values.global = seed.state.global_values;
        let mut world = World::new(build, PlaybackPolicy::default());
        world.install_session_seed(seed);
        world.persons.assets = Some(pack.clone());
        world.persons.initialized = true;
        interpreter.set_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            },
            0xb,
            u32::from(candidate.0),
            candidate.0,
            0,
            0.0,
        )?;
        for _ in 0..8 {
            interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            })?;
        }
        assert_eq!(
            world.persons.get(candidate.0).unwrap().list,
            expected,
            "authored story flag value {value}"
        );
        eprintln!(
            "story selector person={} flag_run={:#x} value={} list={}",
            candidate.0, candidate.1, value, expected
        );
    }
    Ok(())
}
