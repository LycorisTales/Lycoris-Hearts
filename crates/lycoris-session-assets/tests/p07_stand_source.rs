use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    commands::DecodedCommand,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

const FILE: u32 = 513;
const SCRIPT: u32 = 8;
const OFFSET: usize = 0x308c;
const MAP: u32 = 513;
const ACTOR: u32 = 12;

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

fn authored_slice(payload: &[u8]) -> io::Result<Arc<[u8]>> {
    let script = Script::parse_slice(payload, payload.len(), 65535)?;
    let instruction = script.script.instruction(OFFSET)?;
    let command = DecodedCommand::from_instruction(&instruction)?;
    assert_eq!(
        (command.opcode, command.argument, command.operand_count),
        (0x28, 3, 7)
    );
    assert_eq!(
        command.operands,
        vec![
            0x000c,
            0xff8c,
            0x00d1,
            0x0320_03e8,
            0x0034,
            0x0001_0000,
            0x0320_03e8
        ]
    );
    assert!(command.keep_going);
    assert_eq!(command.operands[5] >> 16 & 1, 1);
    assert_eq!(command.operands[4] & 0xffff, 52);
    let end = command.ordinary_next();
    let mut bounded = payload
        .get(..12)
        .ok_or_else(|| io::Error::other("EVD header absent"))?
        .to_vec();
    bounded[4..12].fill(0); // no unrelated prologue or marker table
    bounded.extend_from_slice(
        payload
            .get(OFFSET..end)
            .ok_or_else(|| io::Error::other("authored opcode 0x28 absent"))?,
    );
    bounded.extend_from_slice(&0xff_u32.to_le_bytes()); // close original keep-going chain
    assert_eq!(&bounded[12..12 + end - OFFSET], &payload[OFFSET..end]);
    Ok(bounded.into())
}

fn points(world: &World) -> io::Result<Vec<[i16; 3]>> {
    let id = world
        .actors
        .find(ACTOR, 0)
        .ok_or_else(|| io::Error::other("actor 12 absent"))?;
    let actor = world
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor slot absent"))?;
    Ok(actor
        .movement
        .points()
        .iter()
        .map(|p| [p.x, p.y, p.z])
        .collect())
}

#[test]
fn source_513_8_stand_route_reaches_buffer_and_restores() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(MAP, || false)?;
    let payload = assets
        .payload(false, FILE, SCRIPT)?
        .ok_or_else(|| io::Error::other("event 513/8 absent"))?;
    let bounded = authored_slice(&payload)?;
    let source_stand = assets
        .map_stand_position(MAP, 52)?
        .ok_or_else(|| io::Error::other("map 513 stand 52 absent"))?;
    assert!(!source_stand.empty);
    assert_eq!(source_stand.authored, [-266.0, -35.0, 241.0]);

    let mut world = World::new(build, PlaybackPolicy::default());
    world.map.displayed = Some(MAP);
    let CreateOutcome::Created(id) = world.actors.create(ACTOR, 0, None, 0)? else {
        return Err(io::Error::other("actor 12 creation refused"));
    };
    // This bounded command fixture supplies the mask1 classes normally
    // constructed by native AttachData before Command28 reaches Move.
    let actor = world.actors.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let start = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        bounded,
        1,
        SCRIPT,
        ACTOR as u16,
        0,
        0.0,
    )?;
    assert_eq!(start.slot, Some(0));
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    let expected = vec![[-116, 0, 209], [-266, -35, 241]];
    assert_eq!(points(&world)?, expected);
    assert!(world.actors.get(id).unwrap().movement.total_distance() > 0.0);

    let checkpoint = WorldState::capture(&world);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .alloc_buffer(1, 0)?;
    assert_ne!(points(&world)?, expected);
    checkpoint.restore(&mut world)?;
    assert_eq!(points(&world)?, expected);

    use lycoris_engine::movement::TickInput;
    let mut input = TickInput {
        sync_count: 1.0,
        position: [0.0; 3],
        posture_yaw: 0.0,
        root_delta: [0.0, 0.0, 1.0],
        collision_attribute: 0,
        idle_request: Some(11),
        motion_switch_present: false,
    };
    let start = world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_start(0x100, 0.0, &input);
    assert_eq!(start.result, 0);
    input.position = start.teleport.unwrap().position;
    assert_eq!(input.position, [-116.0, 0.0, 209.0]);

    let mut wait_bytes = payload[..12].to_vec();
    wait_bytes[4..12].fill(0);
    for word in [0x0000_0203u32, 0x0002_0006, ACTOR, 0] {
        wait_bytes.extend_from_slice(&word.to_le_bytes());
    }
    let mut waiter = Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(2));
    let installed = waiter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        wait_bytes.into(),
        1,
        SCRIPT + 1,
        ACTOR as u16,
        0,
        0.0,
    )?;
    let wait_slot = installed.slot.expect("movement observer slot");
    // Installation may only prepare the slot; Run executes Command03.
    if waiter
        .slot(wait_slot)
        .unwrap()
        .triggers
        .iter()
        .all(Option::is_none)
    {
        waiter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
    }
    let check_wait = |waiter: &mut Interpreter,
                      world: &mut World,
                      assets: &mut SourceAssets,
                      running: bool|
     -> io::Result<()> {
        let report = waiter.run(&mut WorldHost { world, assets })?;
        assert_eq!(report.blocked.contains(&wait_slot), running);
        let slot = waiter.slot(wait_slot).unwrap();
        assert_eq!(
            slot.live(),
            running,
            "Command00 must follow actual completion"
        );
        assert_eq!(slot.triggers.iter().any(Option::is_some), running);
        Ok(())
    };
    check_wait(&mut waiter, &mut world, &mut assets, true)?;
    let mut walking_runs = 0;
    loop {
        let step = world.actors.get_mut(id).unwrap().movement.run(&input);
        check_wait(&mut waiter, &mut world, &mut assets, true)?;
        if step.state == 2 {
            assert_eq!(step.world_position, None);
            break;
        }
        assert_eq!(
            step.state, 1,
            "arrival must not complete before the final leg"
        );
        input.position = step.world_position.unwrap();
        walking_runs += 1;
        assert!(
            walking_runs < 1000,
            "source route failed to reach its transition"
        );
    }
    assert!(walking_runs > 0);
    for _ in 0..5 {
        let step = world.actors.get_mut(id).unwrap().movement.run(&input);
        assert_eq!(step.state, 2);
        check_wait(&mut waiter, &mut world, &mut assets, true)?;
        input.position = step.world_position.unwrap();
    }
    assert_ne!(input.position, [-116.0, 0.0, 209.0]);
    assert_ne!(input.position, [-266.0, -35.0, 241.0]);
    let mid_route = WorldState::capture(&world);
    let restored_input = input;
    let saved_slots = waiter.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            mid_route.restore(&mut world)?;
            input = restored_input;
            waiter.restore_slots(saved_slots.clone())?;
            check_wait(&mut waiter, &mut world, &mut assets, true)?;
        }
        let mut trace = Vec::new();
        for _ in 0..1000 {
            let step = world.actors.get_mut(id).unwrap().movement.run(&input);
            input.position = step.world_position.unwrap();
            check_wait(&mut waiter, &mut world, &mut assets, step.state != 0)?;
            trace.push((step.state, input.position));
            if step.state == 0 {
                break;
            }
        }
        assert_eq!(trace.last(), Some(&(0, [-266.0, -35.0, 241.0])));
        assert!(
            trace[..trace.len() - 1]
                .iter()
                .all(|(state, _)| *state == 2)
        );
        traces.push(trace);
    }
    assert_eq!(
        traces[0], traces[1],
        "restore must preserve every position and completion Run"
    );
    println!(
        "USA 513/8 stand52: terminal interpolation and script wait completed; {} identical post-restore Runs",
        traces[0].len()
    );
    Ok(())
}
