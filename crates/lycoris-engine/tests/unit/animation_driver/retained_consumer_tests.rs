use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::*,
    animation_precreate::PrecreatedSourceTable,
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use std::sync::Arc;

struct RetainedOnly {
    source: Arc<[u8]>,
    facts: usize,
    bindings: usize,
    flags: usize,
    scripts: usize,
    samples: Vec<(bool, f32)>,
}
impl RetainedOnly {
    fn check(&self, source: &Arc<[u8]>) {
        assert!(Arc::ptr_eq(source, &self.source));
    }
}
impl EventAssets for RetainedOnly {
    fn actor_node_tree(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        let mut name = [0u8; 16];
        name[..7].copy_from_slice(b"MoveBox");
        let node = crate::dynamics::NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        };
        Ok(Some(Arc::new((
            vec![name],
            vec![node],
            vec![None],
            vec![0],
        ))))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        _: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        panic!("facts followed current address instead of retained source");
    }
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        _: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        panic!("sampling followed current address instead of retained source");
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        panic!("bindings followed current address instead of retained source");
    }
    fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        panic!("flags followed current address instead of retained source");
    }
    fn animation_script(&mut self, _: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        panic!("script followed current address instead of retained source");
    }
    fn retained_clip_facts(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        self.check(&source);
        self.facts += 1;
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 10.0,
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: Some(0),
            root_rotation_track: None,
            last_key_frame: 10.0,
        }))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        self.check(&source);
        self.bindings += 1;
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        Ok(Some(vec![ColourControllerTrack {
            name,
            name_hash: 704,
            lookup_name: true,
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
    fn retained_animation_controller_flags(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        self.check(&source);
        self.flags += 1;
        Ok(Some([0, 0]))
    }
    fn retained_animation_script(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.check(&source);
        self.scripts += 1;
        Ok(None)
    }
    fn sample_retained_pose(
        &mut self,
        request: PoseRequest<'_>,
        source: Arc<[u8]>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.check(&source);
        self.samples
            .push((request.second_controller, request.frame));
        pose.prepare(1)?;
        pose.clear();
        pose.set_name(0, b"MoveBox");
        pose.row_mut(0).unwrap().position = Some([request.frame, 0.0, 0.0]);
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
}
#[test]
fn retained_source_reaches_main_root_sub_clone_and_private_script_consumers() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&6u32.to_le_bytes());
    for _ in 0..6 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let source: Arc<[u8]> = bytes.into();
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 5122);
    actor.animation.precreated_sources[3] = Some(PrecreatedSourceTable::new(source.clone())?);
    let mut name = [0; 16];
    name[..7].copy_from_slice(b"MoveBox");
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 704,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?);
    let mut assets = RetainedOnly {
        source,
        facts: 0,
        bindings: 0,
        flags: 0,
        scripts: 0,
        samples: vec![],
    };
    let request = AnimationRequest {
        index: 1,
        slot: 3,
        end_frame: 2.0,
        behaviour: behaviour::REPLACE | behaviour::POSITION_DIFFER,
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
    assert_eq!((assets.facts, assets.bindings, assets.flags), (1, 1, 1));
    let saved = WorldState::capture(&world);
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        assets.samples.clear();
        world.actors.get_mut(id).unwrap().anim.advance(4.0);
        world
            .animation
            .sample(&mut world.actors, &mut assets, id, None)?;
        assert_eq!(
            assets.samples,
            vec![(false, 4.0)],
            "full-list main evaluates live counter; endpoint fold is separate"
        );
        world.actors.get_mut(id).unwrap().animation.root_previous = Some([0.0; 3]);
        let endpoint = world.animation.outgoing_root_completion(
            &world.actors,
            &mut assets,
            id,
            SwitchArm::NaturalSuccession,
        )?;
        assert_eq!(
            endpoint.and_then(|root| root.translation),
            Some([2.0, 0.0, 0.0])
        );
        let sub = SubAnimationData {
            slot: 3,
            index: 2,
            ..Default::default()
        };
        assert!(
            world
                .animation
                .set_sub_animation(&mut world.actors, &mut assets, id, sub)?
        );
        assert_eq!(
            world.actors.get(id).unwrap().animation.precreated_sources[3]
                .as_ref()
                .unwrap()
                .row_state(2),
            Some(crate::animation_precreate::PrecreatedRowState::ComponentsReady)
        );
        world
            .animation
            .sub_animation_tick(&mut world.actors, &mut assets, id, 1.0)?;
        assert!(assets.samples.iter().any(|(sub, _)| *sub));
        let crate::actors::CloneOutcome::Created(clone) =
            world.actors.create_clone(id, 0, 100, 0)?
        else {
            unreachable!()
        };
        assert!(
            world
                .actors
                .get(clone)
                .unwrap()
                .animation
                .precreated_sources
                .iter()
                .all(Option::is_none)
        );
        let before = assets.samples.len();
        world
            .animation
            .animation_proc_clone(&mut world.actors, &mut assets, id)?;
        assert_eq!(
            assets.samples.len(),
            before + 2,
            "clone samples source main/sub allocation"
        );
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(1),
        );
        crate::animation_script::run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
        traces.push((
            assets.samples.clone(),
            world.seeded_digest("retained-consumers".into()),
        ));
    }
    assert_eq!(assets.scripts, 2);
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
