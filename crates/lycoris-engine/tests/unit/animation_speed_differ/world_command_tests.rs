use crate::{
    actors::CreateOutcome,
    animation_driver::{ActorPose, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    complement::{AnimationRequest, ClipFacts},
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::io;

/// Full Run has consumed Character+10. Preserve the numerical motion check
/// through applied local travel, and independently require pending consumption.
fn applied_root_step(actor: &crate::actors::Actor, before: [f32; 3]) -> [f32; 3] {
    assert_eq!(
        actor.animation.root_delta, [0.0; 3],
        "Reflect consumed the pending step"
    );
    assert!(!actor.animation.root_delta_world_space);
    assert!(!actor.animation.root_delta_native_frame);
    assert!(
        actor.render.differential_motion,
        "fixture admits applied translation"
    );
    let after = actor.local_position().as_array();
    std::array::from_fn(|lane| after[lane] - before[lane])
}

struct MovingClip;
impl EventAssets for MovingClip {
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<crate::animation_colour::ColourModelLayout>>> {
        Ok(Some(std::sync::Arc::new(
            crate::animation_colour::ColourModelLayout { nodes: Vec::new() },
        )))
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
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

#[test]
fn command24_stored_rate_drives_next_frame_and_restores() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1141, 0);
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.render.differential_motion = true;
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
    }
    // Establish a moving controller before the rate command, as in a live event.
    world.run_actors(&mut MovingClip, 1.0)?;
    let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
    world.run_actors(&mut MovingClip, 1.0)?;
    assert_eq!(
        applied_root_step(world.actors.get(id).unwrap(), before_root_step),
        [1.0, 0.0, 0.0]
    );
    let command = EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 1,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x24,
            opcode: 0x24,
            argument: 0,
            operand_count: 2,
            keep_going: false,
            operands: vec![2, (-2.0f32).to_bits()],
        },
    });
    world.execute(&mut MovingClip, command)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation_speed_from_differ
            .rate,
        2.0
    );
    let digest = world.seeded_digest("speed-owner".into());
    let saved = WorldState::capture(&world);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation_speed_from_differ
        .set_rate(9.0);
    assert_ne!(world.seeded_digest("speed-owner".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("speed-owner".into()), digest);

    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let mut samples = MovingClip;
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors(&mut samples, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(applied_root_step(actor, before_root_step), [1.0, 0.0, 0.0]);
        assert_eq!(actor.anim.play_speed(), 0.5);
        let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
        world.run_actors(&mut samples, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(applied_root_step(actor, before_root_step), [0.5, 0.0, 0.0]);
        assert_eq!(actor.anim.play_speed(), 0.25);
        traces.push((
            actor.anim.counter(),
            actor.anim.play_speed(),
            world.seeded_digest("speed-owner".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
