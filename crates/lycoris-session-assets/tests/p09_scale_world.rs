//! Original USA timed Scale command through World and retained hierarchy state.
use lycoris_engine::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    placement::character_file,
    world::{PlaybackPolicy, World},
};
use lycoris_formats::evd;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

#[test]
fn source_416_16_timed_scale_runs_and_restores() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    let payload = assets
        .payload(false, 416, 16)?
        .ok_or_else(|| io::Error::other("source 416/16 absent"))?;
    let script = evd::Script::parse_slice(&payload, payload.len(), 65_536)?;
    let command = DecodedCommand::from_instruction(&script.script.instruction(12344)?)?;
    let file = character_file(4026, build)
        .ok_or_else(|| io::Error::other("source target 4026 has no character file"))?;
    let mut world = World::new(build, PlaybackPolicy::default());
    let id = match world.actors.create(4026, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("target not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.execute(
        &mut assets,
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 16,
            },
            command,
        }),
    )?;
    let actor = world.actors.get(id).unwrap();
    let selected = actor.auto_rate.node_scales();
    assert_eq!(
        selected.len(),
        11,
        "original model selects eleven live hierarchy objects"
    );
    assert_eq!(
        selected.iter().map(|row| row.node).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5, 7, 8, 9, 10, 12]
    );
    assert!(
        selected
            .iter()
            .all(|row| row.value == [1.0; 3] && row.ramp.is_some())
    );
    let initial = world.seeded_digest("source-416-16-scale".into());
    let saved = WorldState::capture(&world);
    world.run_actors(&mut assets, 1.0)?;

    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .point(1)
            .unwrap()
            .scale,
        [1.0; 3]
    );
    world.run_actors(&mut assets, 1.0)?;
    let expected = 1.0 + 0.5 / 60.0;
    let advanced = world.actors.get(id).unwrap();
    for row in advanced.auto_rate.node_scales() {
        assert_eq!(
            advanced
                .animation
                .applied
                .point(row.node as usize)
                .unwrap()
                .scale,
            [expected; 3]
        );
    }
    let second = world.seeded_digest("source-416-16-scale".into());
    assert_ne!(
        second, initial,
        "timed Scale must change checkpoint identity"
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("source-416-16-scale".into()), initial);
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.seeded_digest("source-416-16-scale".into()), second);
    Ok(())
}

#[test]
fn source_410_1_immediate_scale_updates_no_clip_hierarchy() -> io::Result<()> {
    let Some(path) = source_path() else {
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    let payload = assets
        .payload(false, 410, 1)?
        .ok_or_else(|| io::Error::other("source 410/1 absent"))?;
    let script = evd::Script::parse_slice(&payload, payload.len(), 65_536)?;
    let command = DecodedCommand::from_instruction(&script.script.instruction(10532)?)?;
    assert_eq!(command.opcode, 0x32);
    assert_eq!(command.operands[0..3], [4100, 0x908, 0]);
    let file = character_file(4100, build)
        .ok_or_else(|| io::Error::other("source target 4100 has no character file"))?;
    let mut world = World::new(build, PlaybackPolicy::default());
    let id = match world.actors.create(4100, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("target not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    assert!(world.actors.get(id).unwrap().animation.applied.is_empty());
    world.execute(
        &mut assets,
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 1,
            },
            command,
        }),
    )?;
    let actor = world.actors.get(id).unwrap();
    assert!(
        actor.animation.clip.is_none(),
        "source request works without a clip"
    );
    let selected = actor.auto_rate.node_scales();
    assert!(
        !selected.is_empty(),
        "source request addresses live model objects"
    );
    assert!(selected.iter().all(|row| row.ramp.is_none()));
    for row in selected {
        assert_eq!(
            actor
                .animation
                .applied
                .point(row.node as usize)
                .unwrap()
                .scale,
            row.value,
            "immediate SetScale publishes to the renderer hierarchy"
        );
    }
    Ok(())
}
