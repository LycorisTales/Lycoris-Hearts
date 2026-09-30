use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};

struct Assets;
impl EventAssets for Assets {
    fn actor_colour_layout(
        &mut self,
        _: DiskIndex,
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
        use crate::animation_colour::{ColourControllerTrack, ControllerChannel};
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        Ok(Some(vec![ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: false,
            channels: vec![ControllerChannel {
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
    fn field_motion_presence(&mut self, _: DiskIndex, _: u32, _: u8) -> io::Result<Option<u8>> {
        Ok(Some(3))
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
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        _: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 3.0,
                ..Default::default()
            },
            ..Default::default()
        }))
    }
}

#[test]
fn noncoincident_lasting_idle_does_not_replace_field_finish_successor() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa)
        .ok_or_else(|| io::Error::other("test file absent"))?;
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, Some(file), 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, 1);
    actor.animation.motion_active_slot = 0;
    actor.animation.motion_status = 1;
    actor.animation.motion_processor = Some(EzProcessor::Field);
    actor.anim.set_animation(AnimationRequest {
        index: 3,
        slot: 0,
        behaviour: behaviour::REPLACE,
        repeats: 0,
        end_frame: 3.0,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 3.0,
            ..Default::default()
        },
        1.0,
    )?;
    actor.animation.field_lasting = Some(FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion: 1,
            group: 0,
            index: 1,
            set: 1,
            slot: 0,
        },
        request: crate::complement::EzRequest {
            request: 11,
            flags: 0,
            pending_blend: None,
            play_speed: 1.0,
        },
        pending_blend: None,
    });
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let mut assets = Assets;
        world
            .animation
            .invoke_main_finish(&mut world.actors, &mut assets, id)?;
        assert_eq!(
            world
                .actors
                .get(id)
                .unwrap()
                .anim
                .next_parked()
                .unwrap()
                .index,
            4
        );
        let seek = world.animation.resolve_actor_transition(
            &mut world.actors,
            &mut assets,
            id,
            1.0,
            false,
        )?;
        assert_eq!(seek.map(|row| row.frame), Some(0.0));
        let actor = world.actors.get(id).unwrap();
        assert_eq!(
            actor.anim.running().map(|row| (row.slot, row.index)),
            Some((0, 4))
        );
        assert_eq!(actor.anim.counter(), 0.0);
        assert_eq!(actor.anim.blend(), 0.0);
        assert_eq!(actor.animation.field_lasting.unwrap().resolution.motion, 1);
        traces.push(world.seeded_digest("field-finished-successor".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn kick_finish_rewrites_lasting_byte_without_old_slot_match() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa)
        .ok_or_else(|| io::Error::other("test file absent"))?;
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, Some(file), 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, 1);
    actor.set_animation_slot(1, 1);
    actor.animation.motion_status = 1;
    actor.animation.motion_processor = Some(EzProcessor::Field);
    actor.animation.motion_active_slot = 1;
    actor.anim.set_animation(AnimationRequest {
        index: 8,
        slot: 0,
        behaviour: behaviour::REPLACE,
        repeats: 0,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 3.0,
            ..Default::default()
        },
        1.0,
    )?;
    actor.animation.field_lasting = Some(FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion: 4,
            group: 0,
            index: 8,
            set: 1,
            slot: 1,
        },
        request: crate::complement::EzRequest {
            request: 5,
            flags: 0,
            pending_blend: None,
            play_speed: 1.0,
        },
        pending_blend: None,
    });
    world
        .animation
        .invoke_main_finish(&mut world.actors, &mut Assets, id)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.field_lasting.unwrap().resolution.motion, 1);
    assert_eq!(actor.anim.next_parked().unwrap().index, 1);
    assert_eq!(actor.anim.next_parked().unwrap().slot, 1);
    Ok(())
}
