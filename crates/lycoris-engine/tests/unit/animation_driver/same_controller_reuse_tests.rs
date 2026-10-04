use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::*,
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use std::sync::Arc;

struct Metadata {
    binds: usize,
}
impl EventAssets for Metadata {
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 20.0,
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 20.0,
        }))
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        self.binds += 1;
        let mut name = [0; 16];
        name[..4].copy_from_slice(b"Same");
        Ok(Some(vec![ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: true,
            channels: vec![],
        }]))
    }
    fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([0, 0]))
    }
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        if let Some(entries) = request.root_only_entries {
            assert!(entries.is_empty());
        }
        pose.prepare(1)?;
        pose.clear();
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
    fn sample_retained_pose(
        &mut self,
        request: PoseRequest<'_>,
        _: Arc<[u8]>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.sample_pose(request, pose)
    }
    fn retained_clip_facts(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
        frame: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        self.clip_facts_at(address, frame, had)
    }
    fn retained_animation_binding_tracks(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        self.animation_binding_tracks(address)
    }
    fn retained_animation_controller_flags(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        self.animation_controller_flags(address)
    }
}

#[test]
fn same_main_identity_keeps_bindings_until_stop_or_different_clip() -> io::Result<()> {
    main_binding_lifecycle(false)
}
#[test]
fn constructed_mode1_main_reuses_then_rebuilds_components_and_retains_rows() -> io::Result<()> {
    main_binding_lifecycle(true)
}
fn main_binding_lifecycle(precreated: bool) -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    let nodes = (0..2)
        .map(|node| {
            let object = ColourObjectId {
                tree_offset: 0,
                node,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 390,
                object,
                destination: ColourDestination::Mesh(object),
            }
        })
        .collect();
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes,
    }))?);
    let mut assets = Metadata { binds: 0 };
    if precreated {
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&6u32.to_le_bytes());
        for _ in 0..6 {
            bytes.extend_from_slice(&0u32.to_le_bytes());
        }
        bytes.extend_from_slice(b"FAS\0");
        world.actors.get_mut(id).unwrap().animation.loaded_sources[3] = Some(bytes.into());
        world.slot_defaults = (1141, 0);
        world.execute(
            &mut assets,
            crate::commands::request::EngineRequest::Actor(
                crate::commands::request::ActorCommand {
                    origin: crate::commands::request::RequestOrigin {
                        tick: 0,
                        slot: 0,
                        mode: 0,
                        script: 1,
                    },
                    command: crate::commands::DecodedCommand {
                        offset: 12,
                        header: 0x2b,
                        opcode: 0x2b,
                        argument: 0x40,
                        operand_count: 1,
                        keep_going: false,
                        operands: vec![3],
                    },
                },
            ),
        )?;
        assert_eq!(
            assets.binds, 0,
            "bare mode1 rows must not construct components"
        );
        assert_eq!(
            world.actors.get(id).unwrap().animation.precreated_sources[3]
                .as_ref()
                .unwrap()
                .rows(),
            &[Some(32); 3]
        );
    }
    let request = AnimationRequest {
        index: 1,
        slot: 3,
        behaviour: behaviour::REPLACE,
        ..Default::default()
    };
    assert!(world.animation.park(&mut world.actors, id, request));
    world.animation.take_switch(
        &mut world.actors,
        &mut assets,
        id,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    assert_eq!(assets.binds, 1);
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .animation
            .pose
            .controller_nonnegative_applied(),
        "ChangeAnimation_sub must rearm the full pose after the root reset"
    );
    let bindings = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .colours
        .as_ref()
        .unwrap()
        .main_targets
        .clone();
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .colours
        .as_mut()
        .unwrap()
        .name_cursor = 1;
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let calls = assets.binds;
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .pose
            .mark_controller_nonnegative_applied();
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .main_pose
            .mark_controller_nonnegative_applied();
        assert!(world.animation.park(&mut world.actors, id, request));
        world.animation.take_switch(
            &mut world.actors,
            &mut assets,
            id,
            SwitchArm::ForcedReplace,
            1.0,
        )?;
        assert_eq!(
            assets.binds, calls,
            "same object must not repeat construction lookup"
        );
        let state = world
            .actors
            .get(id)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap();
        assert_eq!(state.main_targets, bindings);
        assert_eq!(state.name_cursor, 1);
        assert!(
            !world
                .actors
                .get(id)
                .unwrap()
                .animation
                .pose
                .controller_nonnegative_applied(),
            "reusing the controller still rearms its constant channels"
        );
    }
    assert!(world.animation.stop_animation(&mut world.actors, id));
    if precreated {
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.clip.is_none());
        let table = actor.animation.precreated_sources[3].as_ref().unwrap();
        assert_eq!(table.rows(), &[Some(32); 3]);
        assert!(Arc::ptr_eq(
            table.source(),
            actor.animation.loaded_sources[3].as_ref().unwrap()
        ));
    }
    let calls = assets.binds;
    assert!(world.animation.park(&mut world.actors, id, request));
    world.animation.take_switch(
        &mut world.actors,
        &mut assets,
        id,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    assert_eq!(
        assets.binds,
        calls + 1,
        "stopped controller must be newly constructed"
    );
    assert!(world.animation.park(
        &mut world.actors,
        id,
        AnimationRequest {
            index: 2,
            ..request
        }
    ));
    world.animation.take_switch(
        &mut world.actors,
        &mut assets,
        id,
        SwitchArm::ForcedReplace,
        1.0,
    )?;
    assert_eq!(
        assets.binds,
        calls + 2,
        "different identity must bind a new controller"
    );
    Ok(())
}
