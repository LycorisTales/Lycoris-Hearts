//! Original USA character root: Command32 Visibility and Scale read live local fields.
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
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

fn visibility_command(duration: i32, to: f32) -> DecodedCommand {
    let operands = vec![4026, 0x2_0000, duration as u32, to.to_bits()];
    DecodedCommand {
        offset: 0,
        header: 0x8000_0000 | (1 << 16) | (4 << 8) | 0x32,
        opcode: 0x32,
        argument: 1,
        operand_count: 4,
        keep_going: true,
        operands,
    }
}

#[test]
fn original_usa_root_visibility_reads_constructor_and_publishes_live_value() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    let file = character_file(4026, build)
        .ok_or_else(|| io::Error::other("source target 4026 has no character file"))?;
    let mut world = World::new(build, PlaybackPolicy::default());
    let id = match world.actors.create(4026, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("target not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let send = |world: &mut World, assets: &mut SourceAssets, command| {
        world.execute(
            assets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 0,
                    script: 16,
                },
                command,
            }),
        )
    };
    send(&mut world, &mut assets, visibility_command(2, 0.25))?;
    let actor = world.actors.get(id).unwrap();
    assert!(
        actor
            .auto_rate
            .node_visibilities()
            .iter()
            .any(|row| row.node == 0)
    );
    assert_eq!(
        actor
            .animation
            .applied
            .object_fields(0)
            .unwrap()
            .visibility_200,
        Some(1.0)
    );
    let saved = WorldState::capture(&world);
    let first = world.seeded_digest("root-visibility".into());
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .object_fields(0)
            .unwrap()
            .visibility_200,
        Some(1.0)
    );
    world.run_actors(&mut assets, 1.0)?;
    let half = 0.625;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .object_fields(0)
            .unwrap()
            .visibility_200,
        Some(half)
    );
    let second = world.seeded_digest("root-visibility".into());
    assert_ne!(second, first);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("root-visibility".into()), first);
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.seeded_digest("root-visibility".into()), second);
    send(&mut world, &mut assets, visibility_command(0, 0.6))?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .object_fields(0)
            .unwrap()
            .visibility_200,
        Some(0.6)
    );
    Ok(())
}

fn scale_command(duration: i32, to: f32) -> DecodedCommand {
    let operands = vec![
        4026,
        0x800,
        duration as u32,
        to.to_bits(),
        to.to_bits(),
        to.to_bits(),
    ];
    DecodedCommand {
        offset: 0,
        header: 0x8000_0000 | (1 << 16) | (6 << 8) | 0x32,
        opcode: 0x32,
        argument: 1,
        operand_count: 6,
        keep_going: true,
        operands,
    }
}

#[test]
fn original_usa_root_scale_omitted_from_reads_previous_set_scale() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    let file = character_file(4026, build)
        .ok_or_else(|| io::Error::other("source target 4026 has no character file"))?;
    let mut world = World::new(build, PlaybackPolicy::default());
    let id = match world.actors.create(4026, 0, Some(file), 0)? {
        CreateOutcome::Created(id) | CreateOutcome::Existing(id) => id,
        other => return Err(io::Error::other(format!("target not created: {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let send = |world: &mut World, assets: &mut SourceAssets, command| {
        world.execute(
            assets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 0,
                    script: 16,
                },
                command,
            }),
        )
    };

    send(&mut world, &mut assets, scale_command(0, 1.25))?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .point(0)
            .unwrap()
            .scale,
        [1.25; 3]
    );
    send(&mut world, &mut assets, scale_command(2, 2.25))?;
    let saved = WorldState::capture(&world);
    let first = world.seeded_digest("root-scale-omitted".into());
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .point(0)
            .unwrap()
            .scale,
        [1.25; 3]
    );
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .point(0)
            .unwrap()
            .scale,
        [1.75; 3]
    );
    let second = world.seeded_digest("root-scale-omitted".into());
    assert_ne!(first, second);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("root-scale-omitted".into()), first);
    world.run_actors(&mut assets, 1.0)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.seeded_digest("root-scale-omitted".into()), second);
    Ok(())
}
