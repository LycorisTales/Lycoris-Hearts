use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    world::{EventAssets, PlaybackPolicy, World},
};
fn command(word: u32, high: u8) -> EngineRequest {
    let mut operands = vec![word];
    if word & 3 == 1 {
        operands.push(1.0f32.to_bits());
    }
    EngineRequest::Actor(ActorCommand {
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
            argument: high,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        },
    })
}
fn arm(actor: &mut crate::actors::Actor) -> io::Result<()> {
    actor
        .anim
        .set_animation(AnimationRequest {
            slot: 3,
            index: 1,
            behaviour: 0x8180,
            ..Default::default()
        })
        .unwrap();
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            root_position_type: Some(1),
            root_rotation_type: Some(1),
            ..Default::default()
        },
        1.0,
    )?;
    Ok(())
}
struct Motion;
impl EventAssets for Motion {
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        pose.clear();
        let row = pose.row_mut(0).unwrap();
        row.position = Some([request.frame, 0.0, 0.0]);
        row.rotation = Some([
            0.0,
            (request.frame * 0.1).sin(),
            0.0,
            (request.frame * 0.1).cos(),
        ]);
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
#[test]
fn command24_differ_controls_gate_publication_without_backlogged_root_motion() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1141, 0);
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    arm(actor)?;
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor.animation.clip = Some(ClipAddress {
        disk: file.unwrap().disk,
        set: 5122,
        index: 1,
        slot: 3,
    });
    actor.animation.root_track = Some(0);
    actor.animation.root_rotation_track = Some(0);
    let mut assets = Motion;
    world
        .animation
        .actor_tick(&mut world.actors, &mut assets, id, 1.0)?;
    let saved = WorldState::capture(&world);
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.execute(&mut assets, command(0x28, 0))?; // disable both
        world
            .animation
            .actor_tick(&mut world.actors, &mut assets, id, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        assert!(actor.animation.root_rotation_delta.is_none());
        assert_eq!(
            actor.animation.main_pose.row(0).unwrap().position,
            Some([2.0, 0.0, 0.0])
        );
        world.execute(&mut assets, command(0, 0))?; // restore both defaults
        world
            .animation
            .actor_tick(&mut world.actors, &mut assets, id, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        let distance = actor
            .animation
            .root_delta
            .iter()
            .map(|x| x * x)
            .sum::<f32>()
            .sqrt();
        assert!(
            (distance - 1.0).abs() < 0.00001,
            "one current frame, not accumulated disabled motion"
        );
        let rotation = actor.animation.root_rotation_delta.unwrap();
        for (actual, expected) in rotation
            .into_iter()
            .zip([0.0, 0.1f32.sin(), 0.0, 0.1f32.cos()])
        {
            assert!((actual - expected).abs() < 0.00001);
        }
        traces.push((
            actor.animation.root_delta,
            rotation,
            world.seeded_digest("published-differ".into()),
        ));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
