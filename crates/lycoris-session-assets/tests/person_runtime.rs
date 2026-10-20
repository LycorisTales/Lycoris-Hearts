//! Opt-in acceptance against original schedule EVDs, no synthetic NPC routines.
use lycoris_engine::{
    checkpoint::WorldState,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{PlaybackPolicy, World, WorldHost},
};
use lycoris_session_assets::SourceAssets;
use std::{collections::BTreeSet, io, path::Path};

fn settle(
    world: &mut World,
    assets: &mut SourceAssets,
    interpreter: &mut Interpreter,
) -> io::Result<()> {
    // Progression/travel tests start after an explicit MakeAll boundary.
    // Native fresh title entry itself must not select schedules.
    world.persons.requested_refresh = true;
    for _ in 0..300 {
        interpreter.run(&mut WorldHost { world, assets })?;
        lycoris_engine::person::run(world, assets, interpreter)?;
        if world.persons.initialized && world.persons.rebuild_stage == 0 {
            return Ok(());
        }
    }
    Err(io::Error::other("real schedule selection did not settle"))
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_person_clocks_and_checkpoint_across_day_boundaries() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    let (seed, _) = assets.session_initializer_assets()?.debug_r2_executed()?;
    let seed = seed
        .ready()
        .ok_or_else(|| io::Error::other("debug seed absent"))?
        .clone();
    let mut interpreter = Interpreter::new(seed.state.flags.clone(), EngineRandom::from_seed(0));
    interpreter.values.global = seed.state.global_values;
    let mut world = World::new(build, PlaybackPolicy::default());
    world.field_active = true;
    world.install_session_seed(seed);
    settle(&mut world, &mut assets, &mut interpreter)?;
    let selected: Vec<_> = world
        .persons
        .people
        .iter()
        .filter(|p| p.list != 0)
        .map(|p| p.number)
        .collect();
    assert!(
        selected.len() > 20,
        "source selected only {} people",
        selected.len()
    );
    let mut maps = BTreeSet::new();
    let mut transitions = 0;
    for hour in [0, 6, 12, 18, 23] {
        world.map.world_clock.counters[0] = hour * 3600 * 60;
        for p in &mut world.persons.people {
            if p.list != 0 {
                p.last_clock = 0;
            }
        }
        lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
        for number in &selected {
            let p = world.persons.get(*number).unwrap();
            if p.map != 0 {
                maps.insert(p.map);
            }
        }
        let before = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let flags = interpreter.flags.clone();
        let values = interpreter.values.clone();
        let random = interpreter.random.clone();
        world.map.world_clock.counters[0] += 60;
        lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
        let expected = world.persons.clone();
        transitions += expected
            .people
            .iter()
            .zip(before.persons.people.iter())
            .filter(|(a, b)| a.current_time != b.current_time)
            .count();
        before.restore(&mut world)?;
        interpreter.restore_slots(slots)?;
        interpreter.flags = flags;
        interpreter.values = values;
        interpreter.random = random;
        world.map.world_clock.counters[0] += 60;
        lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
        assert_eq!(
            world.persons, expected,
            "person checkpoint mismatch at hour {hour}"
        );
    }
    eprintln!(
        "source persons={} maps={maps:?} progressed={transitions}",
        selected.len()
    );
    assert!(maps.len() > 3, "real schedules should span multiple maps");
    assert!(transitions > 20, "off-map clocks must progress");
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_person_travel_keeps_identity_and_off_map_clock() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    let (seed, _) = assets.session_initializer_assets()?.debug_r2_executed()?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("debug seed absent"))?
        .clone();
    let mut interpreter = Interpreter::new(ready.state.flags.clone(), EngineRandom::from_seed(0));
    interpreter.values.global = ready.state.global_values;
    let mut world = World::new(build, PlaybackPolicy::default());
    world.field_active = true;
    world.install_session_seed(ready);
    settle(&mut world, &mut assets, &mut interpreter)?;
    let mut counts = std::collections::BTreeMap::new();
    for p in &world.persons.people {
        if p.list != 0 && p.map > 0 && p.map < 990 {
            *counts.entry(p.map).or_insert(0usize) += 1;
        }
    }
    let mut maps: Vec<_> = counts.into_iter().collect();
    maps.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    assert!(maps.len() >= 2);
    let first = maps[0].0;
    let second = maps[1].0;
    let identities: Vec<_> = world
        .persons
        .people
        .iter()
        .filter(|p| p.list != 0 && p.map == first)
        .map(|p| (p.number, p.list))
        .collect();
    let mut tick = 1;
    for (visit, map) in [first, second, first].into_iter().enumerate() {
        assets.prepare_map_for_script(map as u32, || false)?;
        // Each visit is a field restart as retail performs it: TaskEnd
        // (385550, EnablePersonManager(false) releases every person's
        // character) and then Step0 on the new map, whose re-arm (3851A8)
        // lets each person's first ScheduleRun recreate its actor through
        // RestartScheduleList's CheckMapInOut. The session-owned people are
        // retained, not rebuilt.
        if visit != 0 {
            world.battle_retire_field_task(&mut assets, &mut interpreter)?;
        }
        world.session_seed.as_mut().unwrap().entry.active_map = Some(map as u32);
        world.enter_native_field(&mut assets)?;
        // CGame::Step0 state0 leaves Radi+0x182 = 3 (385348..385350).
        assert_eq!(world.application.game_mode_tag, 3);
        for _ in 0..8 {
            world.set_tick(tick);
            tick += 1;
            interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            })?;
            lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
            world.run_actors(&mut assets, 1.0)?;
            world.map.world_clock.counters[0] += 60;
        }
        let mut visible = BTreeSet::new();
        for actor in world.actors.iter() {
            if actor.packed & 255 == 0 && actor.number > 1 && actor.number < 305 {
                assert!(
                    visible.insert(actor.number),
                    "duplicate native person actor"
                );
            }
        }
        for (number, list) in &identities {
            let p = world.persons.get(*number).unwrap();
            assert_eq!(p.list, *list, "map travel must not reselect NPC schedules");
            if map == second && p.map == first && p.flags[2] & 16 == 0 {
                assert!(
                    world.actors.find(*number as u32, 0).is_none(),
                    "off-map actor {number} remained attached"
                );
            }
        }
        eprintln!("native travel map={map} actors={visible:?}");
    }
    assert!(
        identities
            .iter()
            .any(|(number, _)| world.actors.find(*number as u32, 0).is_some()),
        "returning map must recreate its scheduled actors"
    );
    Ok(())
}
