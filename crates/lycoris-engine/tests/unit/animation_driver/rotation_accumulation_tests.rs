use super::*;
use crate::{
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
struct Rotations;
impl EventAssets for Rotations {
    fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([0, 0]))
    }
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
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        Ok(Some(vec![crate::animation_colour::ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: false,
            channels: vec![crate::animation_colour::ControllerChannel {
                type_id: 1,
                selector: 0,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }]))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 2.0,
                root_rotation_type: Some(1),
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: Some(0),
            last_key_frame: 2.0,
        }))
    }
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        pose.clear();
        pose.row_mut(0).unwrap().rotation = Some(if request.frame == 0.0 {
            [0.0, 0.0, 0.0, 1.0]
        } else if request.frame >= 2.0 {
            [2.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 3.0, 0.0, 0.0]
        });
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
fn setup(repeat: u32) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(3, 5122);
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            repeats: repeat as i32,
            behaviour: behaviour::ROTATION_DIFFER,
            ..Default::default()
        })
        .unwrap();
    world.animation.take_switch(
        &mut world.actors,
        &mut Rotations,
        id,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    Ok((world, id))
}
#[test]
fn outgoing_rotation_precedes_incoming_and_survives_restore() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: behaviour::ROTATION_DIFFER,
            ..Default::default()
        })
        .unwrap();
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .finish_actor_tick(&mut world.actors, &mut Rotations, id, 3.0, false)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.anim.running().unwrap().index,
            2,
            "counter {} flags {}",
            actor.anim.counter(),
            actor.anim.flags()
        );
        assert_eq!(
            actor.animation.root_rotation_delta,
            Some([2.0, 0.0, 0.0, 0.0])
        );
        assert_eq!(
            actor.animation.root_rotation_previous,
            Some([0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(actor.anim.counter(), 0.0);
        world
            .animation
            .finish_actor_tick(&mut world.actors, &mut Rotations, id, 1.0, false)?;
        assert_eq!(
            world.actors.get(id).unwrap().animation.root_rotation_delta,
            Some([0.0, 3.0, 0.0, 0.0])
        );
    }
    Ok(())
}
#[test]
fn multiple_loop_backedges_preserve_raw_rotation_magnitude() -> io::Result<()> {
    let (mut world, id) = setup(3)?;
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world
            .animation
            .finish_actor_tick(&mut world.actors, &mut Rotations, id, 5.0, false)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.animation.root_rotation_delta,
            Some([0.0, -12.0, 0.0, 0.0])
        );
        assert_eq!(actor.anim.counter(), 1.0);
        assert_eq!(actor.anim.remaining_repeats(), Some(1));
    }
    Ok(())
}
#[test]
fn pending_rotation_has_checkpoint_and_digest_identity() -> io::Result<()> {
    let (mut world, id) = setup(0)?;
    let before = world.seeded_digest("rotation".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .root_switch_rotation = Some([2.0, 0.0, 0.0, 0.0]);
    let pending = world.seeded_digest("rotation".into());
    assert_ne!(before, pending);
    let saved = WorldState::capture(&world);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .root_switch_rotation = None;
    assert_eq!(world.seeded_digest("rotation".into()), before);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("rotation".into()), pending);
    Ok(())
}
