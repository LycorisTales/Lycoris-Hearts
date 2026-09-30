//! Bounded USA map-754 opcode41 proof against original EVD bytes.
use lycoris_core::GameBuild;
use lycoris_engine::{
    commands::DecodedCommand,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc};

const MAP: u32 = 754;
const COMMAND_OFFSET: usize = 3136;
const NEXT_OFFSET: usize = 3140;

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

fn authored_command_slice(payload: &[u8]) -> io::Result<Arc<[u8]>> {
    let script = Script::parse_slice(payload, payload.len(), 65535)?;
    let command = DecodedCommand::from_instruction(&script.script.instruction(COMMAND_OFFSET)?)?;
    let next = DecodedCommand::from_instruction(&script.script.instruction(NEXT_OFFSET)?)?;
    assert_eq!(
        (command.opcode, command.argument, command.operand_count),
        (0x41, 0, 0)
    );
    assert!(
        !command.keep_going,
        "opcode41 yields before the next command"
    );
    assert_eq!((next.opcode, next.operand_count), (0x02, 3));
    assert_eq!(next.offset, command.ordinary_next());
    // Keep both original command headers and all three condition operands.
    // The bounded EVD header disables the unrelated map-script prologue and
    // marker table; the interpreter still decodes and executes the actual 41.
    let mut slice = payload
        .get(..12)
        .ok_or_else(|| io::Error::other("map script has no EVD header"))?
        .to_vec();
    slice[4..12].fill(0);
    slice.extend_from_slice(
        payload
            .get(COMMAND_OFFSET..NEXT_OFFSET + 16)
            .ok_or_else(|| io::Error::other("map 754 opcode41/next condition missing"))?,
    );
    assert_eq!(&slice[12..16], &payload[COMMAND_OFFSET..NEXT_OFFSET]);
    assert_eq!(&slice[16..32], &payload[NEXT_OFFSET..NEXT_OFFSET + 16]);
    Ok(slice.into())
}

#[test]
fn source_map754_opcode41_is_decoded_and_manager_absence_is_a_noop() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source is unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(MAP, || false)?;
    let payload = assets
        .map_script(MAP, 0)?
        .ok_or_else(|| io::Error::other("map 754 script 0 absent"))?;
    let slice = authored_command_slice(&payload)?;
    let mut world = World::new(build, PlaybackPolicy::default());
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let started = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        slice,
        3,
        0,
        0,
        0,
        0.0,
    )?;
    assert!(!started.failed);
    let slot = started
        .slot
        .ok_or_else(|| io::Error::other("source 41 slot absent"))?;
    let run = interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert_eq!(run.commands, 1);
    assert_eq!(world.actors.iter().count(), 0);
    assert!(world.persons.map_requests.is_empty());
    assert_eq!(interpreter.slots()[slot].cursor.0, Some(16));
    let trace = interpreter
        .trace()
        .last()
        .ok_or_else(|| io::Error::other("opcode41 trace missing"))?;
    assert_eq!(
        (trace.opcode, trace.argument, trace.operand_count),
        (0x41, 0, 0)
    );
    assert_eq!(trace.operands.len(), 0);
    Ok(())
}

#[test]
#[ignore = "requires original USA source and runs authored MakeAll selection"]
fn source_map754_opcode41_enters_selected_people_before_next_command() -> io::Result<()> {
    let path = source_path().ok_or_else(|| io::Error::other("USA source unavailable"))?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(MAP, || false)?;
    assets.prepare_script_resource_metadata()?;
    let payload = assets
        .map_script(MAP, 0)?
        .ok_or_else(|| io::Error::other("map 754 script 0 absent"))?;
    let slice = authored_command_slice(&payload)?;

    let (seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("debug R2 seed absent"))?
        .clone();
    let mut world = World::new(build, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    let mut interpreter = Interpreter::new(ready.state.flags.clone(), EngineRandom::from_seed(17));
    interpreter.values.global = ready.state.global_values;
    world.persons.requested_refresh = true;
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
    assert_eq!(world.persons.rebuild_stage, 0, "MakeAll did not settle");
    let mut maps = BTreeMap::<u16, Vec<(u16, u8)>>::new();
    for p in &world.persons.people {
        if p.number > 1
            && p.number < 305
            && p.list != 0
            && p.map > 0
            && p.map < 990
            && p.priority <= 5
            && (p.schedule.is_some() || p.schedule_executing)
            && p.phase == 0
        {
            maps.entry(p.map).or_default().push((p.number, p.priority));
        }
    }
    // This R2 MakeAll selects real lists/maps for 249 people, all at priority
    // 1. Elevate one of two source-selected people to the native-supported
    // priority 5 to make the 5-to-0 allocation order observable.
    let (map, high, low) = maps
        .iter()
        .find_map(|(map, people)| {
            if people.len() == 2 {
                Some((*map, (people[0].0, 5), people[1]))
            } else {
                None
            }
        })
        .ok_or_else(|| {
            io::Error::other("no source-selected map with exactly two eligible people")
        })?;
    assert_eq!(low.1, 1, "R2 fixture priority changed");
    world.persons.get_mut(high.0).unwrap().priority = high.1;
    assets.prepare_map_for_script(u32::from(map), || false)?;
    world.map.displayed = Some(u32::from(map));

    let started = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        slice,
        3,
        0,
        0,
        0,
        0.0,
    )?;
    assert!(!started.failed);
    let slot = started
        .slot
        .ok_or_else(|| io::Error::other("source 41 slot absent"))?;
    let prior = interpreter.trace().len();
    let run = interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert_eq!(
        run.commands, 1,
        "source 41 yields before source condition02"
    );
    assert_eq!(interpreter.trace()[prior].opcode, 0x41);
    assert_eq!(interpreter.slots()[slot].cursor.0, Some(16));
    assert!(
        world.persons.map_requests.is_empty(),
        "41 entry pass is synchronous"
    );
    let high_actor = world
        .actors
        .find(u32::from(high.0), 0)
        .ok_or_else(|| io::Error::other("high priority source person absent after 41"))?;
    let low_actor = world
        .actors
        .find(u32::from(low.0), 0)
        .ok_or_else(|| io::Error::other("low priority source person absent after 41"))?;
    assert!(
        high_actor.index < low_actor.index,
        "priority 5-to-0 must allocate first"
    );
    assert_eq!(world.persons.get(high.0).unwrap().phase, 1);
    assert_eq!(world.persons.get(low.0).unwrap().phase, 1);
    // Header41 has keep-going clear. Its source condition02 is reached only
    // on the next Run, after both entries have completed. Bound this single
    // condition to avoid following its map-script jump beyond the EVD slice.
    interpreter.limits.commands_per_step = 1;
    let before_condition = interpreter.trace().len();
    let next_run = interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert_eq!(next_run.commands, 1);
    assert_eq!(interpreter.trace()[before_condition].opcode, 0x02);
    assert!(world.actors.find(u32::from(high.0), 0).is_some());
    assert!(world.actors.find(u32::from(low.0), 0).is_some());
    eprintln!(
        "P06_SOURCE map754/0 command41 source-map={map} high={high:?} low={low:?} actor-indices=({}, {})",
        high_actor.index, low_actor.index
    );
    Ok(())
}
