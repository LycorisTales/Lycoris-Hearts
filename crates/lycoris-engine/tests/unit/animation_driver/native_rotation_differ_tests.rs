use super::*;
use crate::{
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
struct Rotations {
    previous: [f32; 4],
    current: [f32; 4],
}
impl EventAssets for Rotations {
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
                length: 10.0,
                root_rotation_type: Some(1),
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: Some(0),
            last_key_frame: 10.0,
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
            self.previous
        } else {
            self.current
        });
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
#[test]
fn nonunit_root_differential_uses_inverse_and_raw_product_through_publication_and_restore()
-> io::Result<()> {
    for (previous, current, expected) in [
        (
            [0.0, 0.0, 0.0, 2.0],
            [0.0, 0.0, 0.0, 6.0],
            [0.0, 0.0, 0.0, 3.0],
        ),
        (
            [2.0, 0.0, 0.0, 0.0],
            [0.0, 3.0, 0.0, 0.0],
            [0.0, 0.0, -1.5, 0.0],
        ),
    ] {
        for enabled in [false, true] {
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
            actor
                .anim
                .set_animation(AnimationRequest {
                    index: 1,
                    slot: 3,
                    behaviour: if enabled {
                        behaviour::ROTATION_DIFFER
                    } else {
                        0
                    },
                    ..Default::default()
                })
                .unwrap();
            let mut assets = Rotations { previous, current };
            world.animation.take_switch(
                &mut world.actors,
                &mut assets,
                id,
                SwitchArm::NothingRunning,
                1.0,
            )?;
            let saved = WorldState::capture(&world);
            let mut traces = Vec::new();
            for replay in 0..2 {
                if replay != 0 {
                    saved.restore(&mut world)?;
                }
                world
                    .actors
                    .get_mut(id)
                    .unwrap()
                    .anim
                    .set_phase_counter(1.0);
                let action = world
                    .animation
                    .sample(&mut world.actors, &mut assets, id, None)?;
                world
                    .animation
                    .publish_root_delta(&mut world.actors, id, action);
                let actor = world.actors.get(id).unwrap();
                assert_eq!(
                    actor.animation.root_rotation_previous,
                    Some(current),
                    "baseline advances even when rotation publication is disabled"
                );
                assert_eq!(
                    actor.animation.root_rotation_delta,
                    enabled.then_some(expected)
                );
                traces.push((
                    actor.animation.root_rotation_delta,
                    world.seeded_digest("raw-rotation-differ".into()),
                ));
            }
            assert_eq!(traces[0], traces[1]);
        }
    }
    Ok(())
}
