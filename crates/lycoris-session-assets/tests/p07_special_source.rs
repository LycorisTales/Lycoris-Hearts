//! Original USA Command2A cases through the interpreter and full actor stages.
//! Scene/model setup is deliberately bounded; no full cutscene claim.
use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    commands::DecodedCommand,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires original USA source; set LYCORIS_GAME_PATH"]
fn authored_straight_move_completes_through_actor_stages_and_restores() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?,
    );
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let payload = assets
        .payload(false, 408, 1)?
        .ok_or_else(|| io::Error::other("408/1 absent"))?;
    let parsed = Script::parse_slice(&payload, payload.len(), 65535)?;
    let instruction = parsed.script.instruction(0x27ec)?;
    let command = DecodedCommand::from_instruction(&instruction)?;
    assert_eq!(
        (command.opcode, command.argument, command.keep_going),
        (0x2a, 0x51, true)
    );
    assert_eq!(
        command.operands,
        vec![
            0x467, 0xd, 0, 0, 0, 0, 0xbc23d70a, 0, 0, 0xbc23d70a, 0, 0x43480000
        ]
    );
    let mut bounded = payload[..12].to_vec();
    bounded[4..12].fill(0);
    bounded.extend_from_slice(&payload[0x27ec..command.ordinary_next()]);
    // Synthetic wait observer then terminator; unchanged authored move bytes.
    for word in [0x0000_0203u32, 0x0002_0006, 0x467, 0] {
        bounded.extend_from_slice(&word.to_le_bytes());
    }
    assert_eq!(
        &bounded[12..12 + command.ordinary_next() - 0x27ec],
        &payload[0x27ec..command.ordinary_next()]
    );
    let mut world = World::new(build, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(0x467, 0, None, 0)? else {
        return Err(io::Error::other("actor creation refused"));
    };
    // Explicit attached-handler admission and differential publication, no animation,
    // ground collision, scene setup, or map resource claimed by this fixture.
    world.actors.get_mut(id).unwrap().render.differential_motion = true;
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let start = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        bounded.into(),
        1,
        1,
        0x467,
        0,
        0.0,
    )?;
    let slot = start.slot.expect("source movement slot");
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 5);
    // Native 2DBB20..2DBB70 checks the PREVIOUS cumulative length. With
    // start=0, acceleration=-0.01 and sync=1, y_n=-0.01*n*(n+1)/2.
    // n=199 is -199; n=200 is -201; completion is the following Run.
    for n in 1..=50 {
        world.run_actors(&mut assets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.movement.state(), 5);
        let p = actor.local_position().as_array();
        assert_eq!((p[0], p[2]), (0.0, 0.0));
        assert!((p[1] + 0.005 * (n * (n + 1)) as f32).abs() < 0.002);
        let report = interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        assert!(report.blocked.contains(&slot));
    }
    let checkpoint = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut runs = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        let mut trace = Vec::new();
        for n in 51..=201 {
            world.run_actors(&mut assets, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            let position = actor.local_position().as_array();
            let running = actor.movement.running();
            assert_eq!(running, n <= 200, "native distance retirement on Run {n}");
            let motion_n = n.min(200);
            assert!(
                (position[1] + 0.005 * (motion_n * (motion_n + 1)) as f32).abs() < 0.002,
                "Run {n}: {position:?}"
            );
            let report = interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            })?;
            assert_eq!(report.blocked.contains(&slot), running);
            assert_eq!(interpreter.slot(slot).unwrap().live(), running);
            trace.push((
                position,
                running,
                world.seeded_digest("source-408-1".into()),
            ));
        }
        runs.push(trace);
    }
    assert_eq!(
        runs[0], runs[1],
        "all actor state and wait completion must replay"
    );
    println!(
        "USA 408/1: authored straight command, 200 motion Runs, retirement/wait release on Run201; {} identical restored Runs",
        runs[0].len()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source; set LYCORIS_GAME_PATH"]
fn authored_throw_retires_on_native_ground_miss_and_restores() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?,
    );
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let payload = assets
        .payload(false, 602, 11)?
        .ok_or_else(|| io::Error::other("602/11 absent"))?;
    let parsed = Script::parse_slice(&payload, payload.len(), 65535)?;
    let instruction = parsed.script.instruction(0x1e98)?;
    let command = DecodedCommand::from_instruction(&instruction)?;
    assert_eq!(
        (command.opcode, command.argument, command.keep_going),
        (0x2a, 0x31, true)
    );
    assert_eq!(
        command.operands,
        vec![0x12d, 0x44898000, 0x3f490fdb, 0x44752a8f, 0x3f000000]
    );
    let mut bounded = payload[..12].to_vec();
    bounded[4..12].fill(0);
    bounded.extend_from_slice(&payload[0x1e98..command.ordinary_next()]);
    // Synthetic wait observer then terminator; unchanged authored move bytes.
    for word in [0x0000_0203u32, 0x0002_0006, 0x12d, 0] {
        bounded.extend_from_slice(&word.to_le_bytes());
    }
    assert_eq!(
        &bounded[12..12 + command.ordinary_next() - 0x1e98],
        &payload[0x1e98..command.ordinary_next()]
    );
    let mut world = World::new(build, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(0x12d, 0, None, 0)? else {
        return Err(io::Error::other("actor creation refused"));
    };
    // Explicit harness origin and differential publication, no model/animation,
    // scene setup or map resource. Ground miss uses native scalar input Y.
    world.actors.get_mut(id).unwrap().render.differential_motion = true;
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let start = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        bounded.into(),
        1,
        1,
        0x12d,
        0,
        0.0,
    )?;
    let slot = start.slot.expect("source movement slot");
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 4);
    // Native Run samples the current t, then increments it by sync/60.
    // With this source's 1100 speed, pi/4 pitch and gravity980.665, the
    // first descending sample is t=49/60, on Run50. Missing landscape
    // returns desired Y, so Bound runs there; the reflected speed is <50.
    // This f64 analytic trajectory is independent of the runtime integrator.
    let speed = f64::from(f32::from_bits(command.operands[1]));
    let pitch = f64::from(f32::from_bits(command.operands[2]));
    let gravity = f64::from(f32::from_bits(command.operands[3]));
    let expected = |run: usize| {
        let time = (run.min(50) - 1) as f64 / 60.0;
        [
            0.0,
            -speed * pitch.sin() * time + 0.5 * gravity * time * time,
            speed * pitch.cos() * time,
        ]
    };
    assert!(expected(49)[1] < expected(48)[1]);
    assert!(expected(50)[1] > expected(49)[1]);
    assert!((speed * pitch.sin() - gravity * 50.0 / 60.0).abs() * 0.5 < 50.0);
    let check_position = |run: usize, position: [f32; 3]| {
        for (actual, expected) in position.into_iter().zip(expected(run)) {
            assert!(
                (f64::from(actual) - expected).abs() < 0.003,
                "Run {run}: actual {position:?}, expected {expected}"
            );
        }
    };
    for n in 1..=20 {
        world.run_actors(&mut assets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.movement.state(), 4);
        check_position(n, actor.local_position().as_array());
        let report = interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        assert!(report.blocked.contains(&slot));
    }
    let checkpoint = WorldState::capture(&world);
    let slots = interpreter.slots_snapshot();
    let mut runs = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
            interpreter.restore_slots(slots.clone())?;
        }
        let mut trace = Vec::new();
        let mut idle_expected = None;
        for n in 21..=51 {
            world.run_actors(&mut assets, 1.0)?;
            let actor = world.actors.get(id).unwrap();
            let position = actor.local_position().as_array();
            let running = actor.movement.running();
            assert_eq!(running, n < 50, "native ground-miss retirement on Run {n}");
            if n <= 50 {
                check_position(n, position);
            } else {
                assert_eq!(position, idle_expected.unwrap());
                assert_eq!(world.root_delta(id).unwrap().as_array(), [0.0; 3]);
            }
            if n == 50 {
                idle_expected = Some(position);
            }
            let report = interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut assets,
            })?;
            assert_eq!(report.blocked.contains(&slot), running);
            assert_eq!(interpreter.slot(slot).unwrap().live(), running);
            trace.push((
                position,
                running,
                world.seeded_digest("source-602-11".into()),
            ));
        }
        runs.push(trace);
    }
    assert_eq!(
        runs[0], runs[1],
        "all actor state and wait completion must replay"
    );
    println!(
        "USA 602/11: authored throw command, ground-miss retirement/wait release on Run50; {} identical restored Runs",
        runs[0].len()
    );
    Ok(())
}
