//! Bounded original USA Command24 source validation.
use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    animation_driver::{ActorPose, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    complement::{AnimationRequest, ClipFacts},
    placement::character_file,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_formats::{evd, source};
use lycoris_session_assets::{EventFiles, SourceAssets};
use std::{io, path::PathBuf, sync::Arc};

struct MovingClip;
impl EventAssets for MovingClip {
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::animation_colour::ColourModelLayout>>> {
        Ok(Some(Arc::new(
            lycoris_engine::animation_colour::ColourModelLayout { nodes: Vec::new() },
        )))
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
        Ok(Some(Vec::new()))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 100.0,
                root_position_type: Some(1),
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: Some(0),
            root_rotation_track: None,
            last_key_frame: 100.0,
        }))
    }
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        pose.clear();
        pose.row_mut(0).unwrap().position = Some([request.frame, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

#[test]
fn original_usa_command24_mode2_source_census() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let source = source::open_source(&path, source::DEFAULT_READ_LIMIT)?;
    let mut files = EventFiles::load(source.as_ref())?;
    let file_count = files.file_count(false)?;
    let mut modes = [0usize; 4];
    let mut examples = Vec::new();
    for file in 0..file_count.min(2048) {
        for script in files
            .scripts(source.as_ref(), false, file as u32)?
            .into_iter()
            .take(64)
        {
            let Some(bytes) =
                files.script_payload(source.as_ref(), false, file as u32, script as u32)?
            else {
                continue;
            };
            let parsed = evd::Script::parse_slice(&bytes, 32 * 1024 * 1024, 65_536)?;
            let mut at = evd::ENTRY_OFFSET;
            while at + 4 <= parsed.payload().len() {
                let Ok(instruction) = parsed.script.instruction(at) else {
                    break;
                };
                if instruction.opcode() == 0x24 {
                    let command = DecodedCommand::from_instruction(&instruction)?;
                    let target_words = usize::from(command.argument & 1 != 0);
                    let mode =
                        command.operands.get(target_words).copied().unwrap_or(0) as usize & 3;
                    modes[mode] += 1;
                    if mode == 2 && examples.len() < 8 {
                        examples.push((file, script, at, command.argument, command.operands));
                    }
                }
                at = instruction.next_offset();
            }
        }
    }
    println!("USA Command24 bounded census: files={file_count} modes={modes:?} mode2={examples:?}");
    Ok(())
}

#[test]
fn source_501_6_mode2_writes_differential_rate_and_restores() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let payload = assets
        .payload(false, 501, 6)?
        .ok_or_else(|| io::Error::other("source 501/6 absent"))?;
    let script = evd::Script::parse_slice(&payload, payload.len(), 65_536)?;
    let instruction = script.script.instruction(7600)?;
    let command = DecodedCommand::from_instruction(&instruction)?;
    assert_eq!(
        (
            command.opcode,
            command.argument,
            command.operands.as_slice()
        ),
        (0x24, 1, &[2083, 2, 0x3fae_b851][..])
    );
    let mut world = World::new(build, PlaybackPolicy::default());
    let file = character_file(2083, build);
    let CreateOutcome::Created(id) = world.actors.create(2083, 0, file, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            behaviour: 2,
            ..Default::default()
        })
        .unwrap();
    let mut moving = MovingClip;
    world.run_actors(&mut moving, 1.0)?;
    world.run_actors(&mut moving, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.root_delta,
        [1.0, 0.0, 0.0]
    );
    world.execute(
        &mut moving,
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 6,
            },
            command,
        }),
    )?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation_speed_from_differ
            .rate
            .to_bits(),
        0x3fae_b851
    );
    let digest = world.seeded_digest("source-501-6-command24".into());
    let saved = WorldState::capture(&world);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation_speed_from_differ
        .set_rate(0.0);
    assert_ne!(world.seeded_digest("source-501-6-command24".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("source-501-6-command24".into()), digest);
    world.run_actors(&mut moving, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.root_delta, [1.0, 0.0, 0.0]);
    assert_eq!(
        actor.anim.play_speed().to_bits(),
        (1.0 / f32::from_bits(0x3fae_b851)).to_bits()
    );
    Ok(())
}

#[test]
fn original_usa_actor2083_auto_rate_child_layout_is_bounded() -> io::Result<()> {
    let Some(path) = source_path() else {
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let disk = character_file(2083, build).unwrap().disk;
    let Some(layout) = assets.actor_auto_rate_layout(disk, None)? else {
        return Err(io::Error::other(
            "actor 2083 selected model layout unavailable",
        ));
    };
    assert!(!layout.nodes.is_empty());
    for (index, node) in layout.nodes.iter().enumerate() {
        assert!(node.children.iter().all(|&child| {
            layout
                .nodes
                .get(child as usize)
                .is_some_and(|child_node| child_node.parent == Some(index as u32))
        }));
    }
    Ok(())
}
