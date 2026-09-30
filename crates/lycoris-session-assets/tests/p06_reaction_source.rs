//! Bounded original-USA reaction gate proof using a resident action member.
use lycoris_core::{GameBuild, SessionGeneration};
use lycoris_engine::{
    character_files::{CharacterFileKey, Completion, FileStatus},
    checkpoint::SessionCheckpoint,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

const CHARACTER: u16 = 201;
const VARIANT: u16 = 0;
const ACTION: u16 = 2;

fn source_path() -> io::Result<PathBuf> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    if path.exists() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("original USA source required: {}", path.display()),
        ))
    }
}

fn actor_command(opcode: u8, argument: u8, operands: Vec<u32>) -> EngineRequest {
    EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 0,
        },
        command: DecodedCommand {
            offset: 0,
            header: u32::from(opcode)
                | ((operands.len() as u32) << 8)
                | (u32::from(argument) << 16),
            opcode,
            argument,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        },
    })
}

#[test]
#[ignore = "requires original USA source; run explicitly with --ignored"]
fn usa_resident_mode13_reaction_gates_clock_exit_and_restores_latch() -> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&source_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_script_resource_metadata()?;
    let span = assets
        .character_file_span(CHARACTER, 7, ACTION)?
        .ok_or_else(|| io::Error::other("USA action source metadata absent"))?;
    assert_eq!(span.disk, 1407);
    let mut world = World::new(build, PlaybackPolicy::default());
    world.field_active = true;
    world.map.displayed = Some(740);
    world.map.world_clock.enabled = true;
    world.map.world_clock.running = [true; 2];
    world.map.world_clock.counters = [1000, 2000];
    let exits = assets.map_exit_records(740)?;
    let exit = exits
        .first()
        .ok_or_else(|| io::Error::other("USA map 740 has no exit record"))?;
    world.execute(
        &mut assets,
        actor_command(
            0x20,
            1,
            vec![
                (u32::from(VARIANT) << 16) | u32::from(CHARACTER),
                2,
                u32::from(ACTION),
            ],
        ),
    )?;
    let actor = world
        .actors
        .find(u32::from(CHARACTER), u32::from(VARIANT))
        .ok_or_else(|| io::Error::other("source actor was not created"))?;
    world.actors.get_mut(actor).unwrap().floor.land_normal = u32::from(exit.exit_id) << 16;
    world.actors.get_mut(actor).unwrap().floor.attribute = 0x10;
    let key = CharacterFileKey::action(CHARACTER, ACTION);
    let incarnation = world
        .character_files
        .incarnation(key)
        .ok_or_else(|| io::Error::other("action file was not admitted"))?;
    assert_eq!(
        world.character_files.status(key, incarnation),
        FileStatus::Pending
    );
    let source = assets
        .prepare_character_file(span)?
        .ok_or_else(|| io::Error::other("action source file absent"))?;
    assert_eq!(
        world.character_files.complete(key, incarnation, source)?,
        Completion::Installed
    );
    let expected = assets
        .person_act_script_for_action(CHARACTER, VARIANT, ACTION, 4, None)?
        .ok_or_else(|| io::Error::other("original action member 4 EVD absent"))?;
    let resident = ScriptHost::script_address(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        13,
        0,
        CHARACTER,
        VARIANT,
    )?
    .ok_or_else(|| io::Error::other("resident mode13 action script absent"))?;
    assert_eq!(&*resident, &*expected);
    let parsed = lycoris_formats::evd::Script::parse_slice(&resident, 16 * 1024 * 1024, 65535)?;
    let first = parsed.script.instruction(12)?;
    println!(
        "USA source char={CHARACTER}/{VARIANT} action={ACTION} member=4 disk={} offset={} length={} evd_bytes={} first_opcode={:#x}",
        span.disk,
        span.offset,
        span.length,
        resident.len(),
        first.opcode()
    );

    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    assert!(!interpreter.flags.get(0) && !interpreter.flags.get(99));
    let outcome = interpreter.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        13,
        0,
        CHARACTER,
        VARIANT,
        0.0,
    )?;
    let slot = outcome
        .slot
        .ok_or_else(|| io::Error::other("source mode13 script completed during install"))?;
    assert!(interpreter.slots()[slot].live());
    // The authored prologue writes an event flag. Clear both native independent
    // clock gates here to isolate the live mode13 reaction owner.
    let authored_flag0 = interpreter.flags.get(0);
    interpreter.flags.set(0, false);
    interpreter.flags.set(99, false);
    println!(
        "authored prologue flag0={authored_flag0}; fixture isolates reaction gate with flags0/99 clear"
    );
    lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
    let before = world.map.world_clock.counters;
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(
        world.map.world_clock.counters, before,
        "live reaction must stop both clock counters"
    );
    // A real actor handle and displayed map reach the exit consumer. Its
    // reaction gate must return before querying a map exit or condition.
    world.run_field_transition(&mut assets, actor, CHARACTER.into(), |_, _, _| {
        panic!("reaction reached walked-exit condition")
    })?;
    assert!(world.field_transition.is_none());
    let saved = SessionCheckpoint::capture(
        SessionGeneration(1),
        &interpreter,
        &world,
        "source-reaction",
    );
    interpreter.stop_mode(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        13,
    )?;
    assert!(!interpreter.slots()[slot].live());

    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(world.map.world_clock.counters, before);
    interpreter.flags.set(562, true);
    lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(world.map.world_clock.counters, before);
    interpreter.flags.set(562, false);
    lycoris_engine::person::run(&mut world, &mut assets, &mut interpreter)?;
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(
        world.map.world_clock.counters,
        [before[0] + 60, before[1] + 60]
    );
    let mut queried = false;
    world.run_field_transition(&mut assets, actor, u32::from(CHARACTER), |_, _, _| {
        queried = true;
        Ok(false)
    })?;
    assert!(
        queried,
        "source exit contact must reach condition evaluation after reaction completes"
    );
    saved.restore(&mut interpreter, &mut world)?;
    assert!(interpreter.slots()[slot].live());
    assert_eq!(world.character_files.incarnation(key), Some(incarnation));
    assert!(
        Arc::ptr_eq(
            &resident,
            &interpreter.slots()[slot].payload.as_ref().unwrap().clone()
        ) || interpreter.slots()[slot].payload.as_ref().unwrap().as_ref() == resident.as_ref()
    );
    world.advance_world_clock_gated(1.0, &interpreter.flags);
    assert_eq!(
        world.map.world_clock.counters, before,
        "restored previous-Run reaction latch must stop the first Sync"
    );
    assert!(!interpreter.flags.get(0) && !interpreter.flags.get(99));
    println!("source mode13 slot={slot} clock_hold={before:?} checkpoint_latch=held");
    Ok(())
}
