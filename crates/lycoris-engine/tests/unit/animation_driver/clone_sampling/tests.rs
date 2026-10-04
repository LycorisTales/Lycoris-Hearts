use super::*;
use crate::{
    actors::{CloneOutcome, CreateOutcome},
    animation_colour::*,
    checkpoint::WorldState,
    dynamics::{IDENTITY, NodeChannels},
    world::{PlaybackPolicy, World},
};
use std::sync::Arc;

struct Samples {
    frames: Vec<f32>,
    once: bool,
    refuse: bool,
}
impl crate::world::EventAssets for Samples {
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.frames.push(request.frame);
        let skip = self.once && pose.controller_nonnegative_applied();
        pose.prepare(1)?;
        pose.set_name(0, b"Same");
        if !skip {
            let row = pose.row_mut(0).unwrap();
            row.colour_rate_written = true;
            row.colour_rate_lanes = 8;
            row.colour_rate[3] = request.frame / 10.0;
            row.position_axis[1] = Some(request.frame);
        }
        Ok(Some(PoseOutcome {
            tracks: 1,
            confirmed_cuts: usize::from(self.refuse),
            ..Default::default()
        }))
    }
}
fn setup() -> io::Result<(World, ActorId, ActorId)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(source) = world.actors.create(7, 0, None, 0)? else {
        panic!("source");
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
    let mut colours = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    colours.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: true,
            channels: vec![ControllerChannel {
                type_id: 42,
                selector: 0,
                axis: 0,
                per_object_flag: 1,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }],
        true,
    );
    colours.sub_flags = Some([0, 0]);
    let mut seed = ActorPose::default();
    seed.prepare(1)?;
    let row = seed.row_mut(0).unwrap();
    row.colour_rate = [0.2, 0.3, 0.4, 0.8];
    row.colour_rate_written = true;
    row.colour_rate_lanes = 15;
    colours.values.apply_bound(&seed, &[Some(1)], |_| false);
    let actor = world.actors.get_mut(source).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.animation.colours = Some(colours);
    actor.animation.applied.prepare_nodes(
        &[name, name],
        &[NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: IDENTITY,
            runtime_root: false,
        }; 2],
    )?;
    actor
        .animation
        .sub
        .set(SubAnimationData::attach_data_block(), 99.0, true)
        .unwrap();
    actor.animation.sub_clip = Some(ClipAddress {
        disk: DiskIndex(1),
        set: 6145,
        index: 1,
        slot: 7,
    });
    actor.animation.sub.advance(1.0); // Source sampled 0; its clone must sample 1.
    let CloneOutcome::Created(clone) = world.actors.create_clone(source, 0, 0x4000_00f0, 0)? else {
        panic!("clone");
    };
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .animation
        .colours
        .as_mut()
        .unwrap()
        .name_cursor = 1;
    // Explicit later-rebind fixture; native construction itself starts at0.
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .animation
        .clone_controller_serials = None;
    Ok((world, source, clone))
}

#[test]
fn recreated_clone_qualifies_and_samples_its_own_morph_owner() -> io::Result<()> {
    use crate::animation_precreate::modifiers::{
        ModifierEntryStamp, ModifierModelLayout, ModifierOwner, ModifierRuntimeState, ModifierValue,
    };
    let (world, source_id, clone_id) = setup()?;
    let mut source = world.actors.get(source_id).unwrap().animation.clone();
    let mut clone = world.actors.get(clone_id).unwrap().animation.clone();
    let address = source.sub_clip.unwrap();
    let state = source.colours.as_mut().unwrap();
    let mut tracks = state.sub_tracks.clone().unwrap();
    tracks[0].channels[0] = ControllerChannel {
        type_id: 62,
        selector: 22,
        axis: 0,
        per_object_flag: 0,
        parameter_kind: 2,
        key_count: 1,
        parameter: 12u32.to_le_bytes().to_vec(),
    };
    state.bind_tracks(&tracks, true);
    state.sub_flags = Some([0, 1]);
    let owner = |node| ModifierOwner {
        mesh: ColourObjectId {
            tree_offset: 0,
            node,
        },
        modifier: ColourObjectId {
            tree_offset: 0,
            node: node + 10,
        },
        value: ModifierValue::Morph {
            id: 12,
            initial: 0.2f32.to_bits(),
            low: 0.0f32.to_bits(),
            high: 0.8f32.to_bits(),
        },
    };
    source.modifiers = ModifierRuntimeState::from_layout(&ModifierModelLayout {
        owners: vec![owner(0)],
    })?;
    clone.modifiers = ModifierRuntimeState::from_layout(&ModifierModelLayout {
        owners: vec![owner(1)],
    })?;
    let source_before = source.clone();
    clone
        .prepare_clone_bindings(&source, None, Some(address))
        .map_err(io::Error::other)?;
    assert_eq!(
        clone.colours.as_ref().unwrap().sub_targets,
        Some(vec![Some(1)])
    );
    let binding = clone.modifiers.bindings(true)[0];
    assert_eq!(
        binding.owner,
        owner(1),
        "SearchNameCached binds the destination model"
    );
    assert_eq!(
        clone
            .colours
            .as_ref()
            .unwrap()
            .sub_entries
            .as_ref()
            .unwrap()[0]
            .interface,
        ControllerInterface::Present
    );
    clone.sub_pose.prepare(1)?;
    clone.sub_pose.set_name(0, b"Same");
    clone.sub_pose.push_modifier_write(ModifierWrite {
        track: 0,
        channel: 0,
        type_id: 62,
        value: ModifierWriteValue::Scalar(1.0),
    })?;
    apply_clone_sample(&mut clone, true)?;
    assert_eq!(
        clone.modifiers.stamp_for_entry(&binding, 62, 0),
        Ok(ModifierEntryStamp::Scalar(0.8))
    );
    assert_eq!(
        source, source_before,
        "clone stores must not change the original actor"
    );

    let mut missing = clone.clone();
    missing.clone_controller_serials = None;
    missing.modifiers = ModifierRuntimeState::default();
    assert_eq!(
        missing.prepare_clone_bindings(&source, None, Some(address)),
        Err("selected model IDOM metadata unavailable")
    );
    for type_id in [84, 337, -1] {
        let mut invalid = source.clone();
        invalid
            .colours
            .as_mut()
            .unwrap()
            .sub_tracks
            .as_mut()
            .unwrap()[0]
            .channels[0]
            .type_id = type_id;
        let mut candidate = clone.clone();
        candidate.clone_controller_serials = None;
        assert_eq!(
            candidate.prepare_clone_bindings(&invalid, None, Some(address)),
            Err("clone native constructor has no allocation arm")
        );
    }
    Ok(())
}

#[test]
fn clone_samples_advanced_sub_counter_preserves_values_and_restores_apply_once() -> io::Result<()> {
    let (mut world, source, clone) = setup()?;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.accuracy = AccuracyPolicy::Preview;
    let mut assets = Samples {
        frames: Vec::new(),
        once: true,
        refuse: false,
    };
    let source_before = world.actors.get(source).unwrap().animation.clone();
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    assert_eq!(assets.frames, [1.0]);
    let next = &world.actors.get(clone).unwrap().animation;
    assert_eq!(next.sub_frame, 1.0);
    assert_eq!(
        next.colours.as_ref().unwrap().sub_targets,
        Some(vec![Some(1)])
    );
    assert_eq!(
        next.colours.as_ref().unwrap().values.renderers()[1].value,
        [0.2, 0.3, 0.4, 0.1]
    );
    assert_eq!(next.applied.point(0).unwrap().position, [0.0; 3]);
    assert_eq!(next.applied.point(1).unwrap().position, [0.0, 1.0, 0.0]);
    assert_eq!(world.actors.get(source).unwrap().animation, source_before);
    assert!(world.actors.get(clone).unwrap().anim.running().is_none());
    assert!(world.actors.get(clone).unwrap().anim.data_attached());
    assert_eq!(world.actors.get(clone).unwrap().anim.counter(), 0.0);
    assert!(
        next.sub.running().is_none(),
        "clone has a controller, no copied source block"
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("clone".into());
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .animation
        .applied
        .entries[1]
        .position[0] = 7.0;
    assert_ne!(
        world.seeded_digest("clone".into()),
        digest,
        "untouched persistent hierarchy lanes affect later partial writes"
    );
    saved.restore(&mut world)?;
    world
        .actors
        .get_mut(source)
        .unwrap()
        .animation
        .sub
        .advance(1.0);
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    let expected = world.actors.get(clone).unwrap().animation.clone();
    assert_eq!(
        expected.colours.as_ref().unwrap().values.renderers()[1].value[3],
        0.1,
        "destination +6A skips an apply-once store on the second call"
    );
    assert_ne!(world.seeded_digest("clone".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("clone".into()), digest);
    world
        .actors
        .get_mut(source)
        .unwrap()
        .animation
        .sub
        .advance(1.0);
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    assert_eq!(world.actors.get(clone).unwrap().animation, expected);
    world.actors.get_mut(source).unwrap().animation.sub.stop();
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    let stopped = &world.actors.get(clone).unwrap().animation;
    assert!(stopped.sub_clip.is_none());
    assert!(stopped.colours.as_ref().unwrap().sub_targets.is_none());
    assert_eq!(
        stopped.colours.as_ref().unwrap().values,
        expected.colours.as_ref().unwrap().values
    );
    let mut restarted = SubAnimationData::attach_data_block();
    restarted.start_frame = 5.0;
    world
        .actors
        .get_mut(source)
        .unwrap()
        .animation
        .sub
        .set(restarted, 99.0, true)
        .unwrap();
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .values
            .renderers()[1]
            .value,
        [0.2, 0.3, 0.4, 0.5],
        "source rearm rebuilds clone controller and clears its apply-once latch"
    );
    Ok(())
}

#[test]
fn clone_refusal_keeps_destination_atomic_in_strict_and_preview() -> io::Result<()> {
    let (mut world, source, clone) = setup()?;
    let before = world.actors.get(clone).unwrap().animation.clone();
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    let mut assets = Samples {
        frames: Vec::new(),
        once: false,
        refuse: true,
    };
    let error = driver
        .animation_proc_clone(&mut world.actors, &mut assets, source)
        .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<UnsupportedBehavior>()
            .unwrap()
            .finding,
        "AM10"
    );
    assert_eq!(world.actors.get(clone).unwrap().animation, before);
    driver.accuracy = AccuracyPolicy::Preview;
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    assert_eq!(world.actors.get(clone).unwrap().animation, before);
    Ok(())
}

#[test]
fn clone_header_mode_controls_main_complement_inheritance() -> io::Result<()> {
    struct Probe {
        calls: Vec<(f32, bool)>,
    }
    impl crate::world::EventAssets for Probe {
        fn sample_pose(
            &mut self,
            request: PoseRequest<'_>,
            pose: &mut ActorPose,
        ) -> io::Result<Option<PoseOutcome>> {
            self.calls.push((request.blend, request.snapshot.is_some()));
            pose.prepare(1)?;
            pose.set_name(0, b"Same");
            pose.row_mut(0).unwrap().position_axis[0] = Some(request.frame);
            Ok(Some(PoseOutcome {
                tracks: 1,
                ..Default::default()
            }))
        }
    }
    for flag in [0, 1] {
        let (mut world, source_id, clone_id) = setup()?;
        let mut source = world.actors.get(source_id).unwrap().animation.clone();
        let state = source.colours.as_mut().unwrap();
        let mut tracks = state.sub_tracks.clone().unwrap();
        tracks[0].channels[0].per_object_flag = 0;
        tracks[0].channels[0].type_id = 10;
        state.bind_tracks(&tracks, false);
        state.main_flags = Some([0, flag]);
        let address = source.sub_clip.unwrap();
        let mut next = world.actors.get(clone_id).unwrap().animation.clone();
        let mut probe = Probe { calls: Vec::new() };
        let mut driver = AnimationDriver::new(AnimationLimits::default());
        driver.sample_clone_controllers(
            &mut probe,
            clone_id,
            None,
            None,
            &source,
            Some(address),
            None,
            -2.0,
            0.0,
            5.0,
            &mut next,
        )?;
        assert_eq!(
            probe.calls,
            if flag == 0 {
                vec![(5.0, true)]
            } else {
                vec![(0.0, false)]
            }
        );
        assert_eq!(next.applied.point(1).unwrap().position[0], -2.0);
        assert_eq!(
            world.actors.get_mut(source_id).unwrap().animation.sub_frame,
            0.0
        );
    }
    Ok(())
}

#[test]
fn clone_main_once_controller_lifetime_preserves_negative_and_later_values() -> io::Result<()> {
    let (world, source_id, clone_id) = setup()?;
    let mut source = world.actors.get(source_id).unwrap().animation.clone();
    let state = source.colours.as_mut().unwrap();
    let tracks = state.sub_tracks.clone().unwrap();
    state.bind_tracks(&tracks, false);
    state.main_flags = Some([0, 0]);
    let address = source.sub_clip.unwrap();
    let mut next = world.actors.get(clone_id).unwrap().animation.clone();
    let mut samples = Samples {
        frames: Vec::new(),
        once: true,
        refuse: false,
    };
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    for (frame, expected) in [
        (-3.0, -3.0),
        (-2.0, -2.0),
        (0.0, 0.0),
        (2.0, 0.0),
        (-1.0, 0.0),
    ] {
        driver.sample_clone_controllers(
            &mut samples,
            clone_id,
            None,
            None,
            &source,
            Some(address),
            None,
            frame,
            0.0,
            5.0,
            &mut next,
        )?;
        assert_eq!(next.applied.point(1).unwrap().position[1], expected);
    }
    source.switches += 1;
    driver.sample_clone_controllers(
        &mut samples,
        clone_id,
        None,
        None,
        &source,
        Some(address),
        None,
        3.0,
        0.0,
        0.0,
        &mut next,
    )?;
    assert_eq!(next.applied.point(1).unwrap().position[1], 3.0);
    assert!(next.main_pose.controller_nonnegative_applied());
    Ok(())
}

#[test]
fn command_stops_clear_clones_before_a_halted_source_can_run() -> io::Result<()> {
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    let (mut world, source, clone) = setup()?;
    world.slot_defaults = (7, 0);
    let mut samples = Samples {
        frames: Vec::new(),
        once: true,
        refuse: false,
    };
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.accuracy = AccuracyPolicy::Preview;
    driver.animation_proc_clone(&mut world.actors, &mut samples, source)?;
    // Install independently retained main metadata as well, so a stop can
    // prove it destroys one controller while leaving the other intact.
    for id in [source, clone] {
        let anim = &mut world.actors.get_mut(id).unwrap().animation;
        anim.clip = anim.sub_clip;
        let state = anim.colours.as_mut().unwrap();
        state.main_targets = state.sub_targets.clone();
        state.main_tracks = state.sub_tracks.clone();
        state.main_entries = state.sub_entries.clone();
        state.main_flags = state.sub_flags;
    }
    let before = world.actors.get(clone).unwrap().animation.clone();
    assert!(!driver.stop_animation(&mut world.actors, clone));
    assert!(!driver.stop_sub_animation(&mut world.actors, clone));
    assert_eq!(
        world.actors.get(clone).unwrap().animation,
        before,
        "native stop rejects direct calls on clone animation objects"
    );
    world.actors.get_mut(source).unwrap().halt_mask = 1;
    let stop = |sub| {
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 1,
            },
            command: DecodedCommand {
                offset: 24,
                header: 0x25,
                opcode: 0x25,
                argument: if sub { 0x40 } else { 0 },
                operand_count: 0,
                keep_going: true,
                operands: Vec::new(),
            },
        })
    };
    world.execute(&mut samples, stop(false))?;
    let stopped = &world.actors.get(clone).unwrap().animation;
    assert!(stopped.clip.is_none());
    assert!(stopped.colours.as_ref().unwrap().main_targets.is_none());
    assert_eq!(stopped.sub_clip, before.sub_clip);
    assert_eq!(
        stopped.colours.as_ref().unwrap().sub_entries,
        before.colours.as_ref().unwrap().sub_entries
    );
    assert_eq!(stopped.applied, before.applied);
    assert_eq!(
        stopped.colours.as_ref().unwrap().values,
        before.colours.as_ref().unwrap().values
    );
    let checkpoint = WorldState::capture(&world);
    world.actors.get_mut(clone).unwrap().animation.clip = before.clip;
    checkpoint.restore(&mut world)?;
    assert!(world.actors.get(clone).unwrap().animation.clip.is_none());
    world.execute(&mut samples, stop(true))?;
    let stopped = &world.actors.get(clone).unwrap().animation;
    assert!(stopped.sub_clip.is_none());
    assert!(stopped.colours.as_ref().unwrap().sub_entries.is_none());
    assert_eq!(
        stopped.colours.as_ref().unwrap().values,
        before.colours.as_ref().unwrap().values
    );
    assert_eq!(stopped.applied, before.applied);
    assert_eq!(
        samples.frames,
        [1.0],
        "neither command advances animation or resamples the model"
    );
    Ok(())
}

#[test]
fn automatic_sub_attachment_binds_before_source_and_clone_evaluation() -> io::Result<()> {
    struct Attached {
        samples: Samples,
        tracks: Vec<ColourControllerTrack>,
        bindings: usize,
    }
    impl crate::world::EventAssets for Attached {
        fn clip_facts_at(
            &mut self,
            _: ClipAddress,
            _: f32,
            _: bool,
        ) -> io::Result<Option<ResolvedClip>> {
            Ok(Some(ResolvedClip {
                clip: ClipFacts {
                    length: 99.0,
                    root_position_type: None,
                    root_rotation_type: None,
                    root_velocity: [0.0; 3],
                    had_controller: false,
                },
                tracks: 1,
                root_track: None,
                root_rotation_track: None,
                last_key_frame: 99.0,
            }))
        }
        fn animation_binding_tracks(
            &mut self,
            _: ClipAddress,
        ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
            self.bindings += 1;
            Ok(Some(self.tracks.clone()))
        }
        fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
            Ok(Some([0, 0]))
        }
        fn sample_pose(
            &mut self,
            request: PoseRequest<'_>,
            pose: &mut ActorPose,
        ) -> io::Result<Option<PoseOutcome>> {
            self.samples.sample_pose(request, pose)
        }
    }
    let (mut world, source, clone) = setup()?;
    let actor = world.actors.get_mut(source).unwrap();
    actor.file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    actor.modelling_selector = Some(1);
    let tracks = actor
        .animation
        .colours
        .as_ref()
        .unwrap()
        .sub_tracks
        .clone()
        .unwrap();
    let mut assets = Attached {
        samples: Samples {
            frames: Vec::new(),
            once: false,
            refuse: false,
        },
        tracks,
        bindings: 0,
    };
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.accuracy = AccuracyPolicy::Preview;
    driver.all_animation_process(&mut world.actors, &mut assets, 1.0)?;
    assert_eq!(
        assets.bindings, 1,
        "automatic attach owns source binding creation"
    );
    assert_eq!(
        assets.samples.frames,
        [0.0, 1.0],
        "source samples before advance, clone after"
    );
    assert_eq!(
        world
            .actors
            .get(source)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .sub_targets,
        Some(vec![Some(0)])
    );
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .sub_targets,
        Some(vec![Some(1)])
    );
    let file = world.actors.get(source).unwrap().file;
    world.actors.get_mut(clone).unwrap().file = file;
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .set_animation_slot(7, 6145);
    let before = world.actors.get(clone).unwrap().animation.clone();
    assert!(!driver.park(
        &mut world.actors,
        clone,
        AnimationRequest {
            slot: 7,
            index: 2,
            ..Default::default()
        }
    ));
    assert!(!driver.set_sub_animation(
        &mut world.actors,
        &mut assets,
        clone,
        SubAnimationData::attach_data_block()
    )?);
    assert_eq!(
        world.actors.get(clone).unwrap().animation,
        before,
        "direct main/sub requests cannot create private clone clocks or controllers"
    );
    let values = world
        .actors
        .get(clone)
        .unwrap()
        .animation
        .colours
        .as_ref()
        .unwrap()
        .values
        .clone();
    let sampled = assets.samples.frames.clone();
    world.actors.get_mut(source).unwrap().halt_mask = 1;
    let mut block = SubAnimationData::attach_data_block();
    block.index = 2;
    assert!(driver.set_sub_animation(&mut world.actors, &mut assets, source, block)?);
    let child = &world.actors.get(clone).unwrap().animation;
    assert_eq!(
        child.sub_clip.unwrap().index,
        2,
        "setter rebuilds without a clone Run"
    );
    assert!(!child.sub_pose.controller_nonnegative_applied());
    assert_eq!(child.colours.as_ref().unwrap().values, values);
    assert_eq!(
        assets.samples.frames, sampled,
        "controller rebuilding does not evaluate values"
    );
    let saved = WorldState::capture(&world);
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .animation
        .sub_pose
        .mark_controller_nonnegative_applied();
    saved.restore(&mut world)?;
    assert!(
        !world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .sub_pose
            .controller_nonnegative_applied()
    );

    world
        .actors
        .get_mut(source)
        .unwrap()
        .set_animation_slot(0, 0x0401);
    assert!(driver.park(
        &mut world.actors,
        source,
        AnimationRequest {
            slot: 0,
            index: 3,
            end_frame: 99.0,
            ..Default::default()
        }
    ));
    driver.take_switch(
        &mut world.actors,
        &mut assets,
        source,
        SwitchArm::NothingRunning,
        1.0,
    )?;
    let child = &world.actors.get(clone).unwrap().animation;
    assert_eq!(
        child.clip.unwrap().index,
        3,
        "main switch rebuilds before main/clone sampling"
    );
    assert_eq!(
        child.colours.as_ref().unwrap().main_targets,
        Some(vec![Some(1)])
    );
    assert_eq!(
        child.sub_clip.unwrap().index,
        2,
        "main rebuild preserves the sub controller"
    );
    assert_eq!(child.colours.as_ref().unwrap().values, values);
    let mut after_main_switch = sampled.clone();
    after_main_switch.push(0.0);
    assert_eq!(
        assets.samples.frames, after_main_switch,
        "change animation sub evaluates the new controller at frame zero before clone Main"
    );
    let CloneOutcome::Created(fresh) = world.actors.create_clone(source, 0, 0x4000_00f0, 2)? else {
        panic!("fresh clone");
    };
    let fresh_state = &world.actors.get(fresh).unwrap().animation;
    assert_eq!(fresh_state.clip.unwrap().index, 3);
    assert_eq!(fresh_state.sub_clip.unwrap().index, 2);
    assert!(fresh_state.clone_controller_serials.is_some());
    assert_eq!(
        fresh_state.colours.as_ref().unwrap().main_targets,
        Some(vec![Some(0)])
    );
    assert_eq!(
        fresh_state.colours.as_ref().unwrap().sub_targets,
        Some(vec![Some(0)])
    );
    assert!(!fresh_state.sub_pose.controller_nonnegative_applied());
    assert_eq!(
        assets.samples.frames, after_main_switch,
        "clone construction must not sample"
    );
    let saved = WorldState::capture(&world);
    let before = fresh_state.clone();
    world
        .actors
        .get_mut(fresh)
        .unwrap()
        .animation
        .clear_controller_lifetime(true);
    saved.restore(&mut world)?;
    assert_eq!(world.actors.get(fresh).unwrap().animation, before);
    Ok(())
}

#[test]
fn slot_detach_stops_only_the_referenced_controller_without_a_tick() -> io::Result<()> {
    let (mut world, source, clone) = setup()?;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.accuracy = AccuracyPolicy::Preview;
    let mut samples = Samples {
        frames: Vec::new(),
        once: false,
        refuse: false,
    };
    driver.animation_proc_clone(&mut world.actors, &mut samples, source)?;
    let before = world.actors.get(clone).unwrap().animation.clone();
    world.actors.get_mut(source).unwrap().halt_mask = 1;
    driver.stop_animation_slots(&mut world.actors, source, 1);
    assert_eq!(world.actors.get(clone).unwrap().animation, before);
    driver.stop_animation_slots(&mut world.actors, source, 1 << 7);
    let child = &world.actors.get(clone).unwrap().animation;
    assert!(child.sub_clip.is_none());
    assert!(child.colours.as_ref().unwrap().sub_targets.is_none());
    assert_eq!(
        child.colours.as_ref().unwrap().values,
        before.colours.as_ref().unwrap().values
    );
    assert_eq!(samples.frames, [1.0]);
    Ok(())
}

#[test]
fn terminal_source_sub_write_precedes_clone_controller_destruction() -> io::Result<()> {
    let (mut world, source, clone) = setup()?;
    let actor = world.actors.get_mut(source).unwrap();
    actor.file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    actor.set_animation_slot(7, 6145);
    actor.animation.sub_attached_for = Some(None);
    let mut block = SubAnimationData::attach_data_block();
    block.end_frame = 1.0;
    block.repeats = 0;
    actor.animation.sub.set(block, 99.0, true).unwrap();
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.accuracy = AccuracyPolicy::Preview;
    let mut samples = Samples {
        frames: Vec::new(),
        once: false,
        refuse: false,
    };
    driver.all_animation_process(&mut world.actors, &mut samples, 1.0)?;
    assert_eq!(samples.frames, [0.0, 1.0]);
    let values = world
        .actors
        .get(clone)
        .unwrap()
        .animation
        .colours
        .as_ref()
        .unwrap()
        .values
        .clone();
    driver.all_animation_process(&mut world.actors, &mut samples, 1.0)?;
    assert_eq!(
        samples.frames,
        [0.0, 1.0, 1.0],
        "terminal source writes, then clone controller is absent"
    );
    assert!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .sub_clip
            .is_none()
    );
    assert_eq!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .values,
        values
    );
    assert_eq!(
        world
            .actors
            .get(source)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .values
            .renderers()[0]
            .value[3],
        0.1
    );
    assert_eq!(driver.stats().sub_stops, 1);
    Ok(())
}

#[test]
fn clone_creation_refusal_restores_recursive_allocation_and_links() -> io::Result<()> {
    let (mut world, child, _) = setup()?;
    let CreateOutcome::Created(parent) = world.actors.create(8, 0, None, 0)? else {
        panic!("parent");
    };
    world.actors.get_mut(parent).unwrap().data_attached = true;
    world.actors.get_mut(child).unwrap().attachment =
        Some(crate::placement::Attachment::CharacterBone {
            parent,
            bone: [0; 16],
            transform: Default::default(),
        });
    world
        .actors
        .get_mut(child)
        .unwrap()
        .animation
        .colours
        .as_mut()
        .unwrap()
        .sub_flags = None;
    let before = world.seeded_digest("construction".into());
    let live = world.actors.live();
    let order = world.actors.creation_order().to_vec();
    let mut control = world.actors.clone();
    let error = world
        .actors
        .create_clone(parent, crate::actors::CLONE_WITH_CHILDREN, 0x4000_00f0, 9)
        .unwrap_err();
    assert_eq!(
        error
            .get_ref()
            .unwrap()
            .downcast_ref::<UnsupportedBehavior>()
            .unwrap()
            .finding,
        "AM11"
    );
    assert_eq!(world.seeded_digest("construction".into()), before);
    assert_eq!(world.actors.live(), live);
    assert_eq!(world.actors.creation_order(), order);
    assert!(world.actors.get(parent).unwrap().clone_next.is_none());
    // Also prove free-slot generations were rolled back, not just live actors.
    assert_eq!(
        world.actors.create_clone(parent, 0, 0x4000_00f0, 10)?,
        control.create_clone(parent, 0, 0x4000_00f0, 10)?
    );
    Ok(())
}

#[test]
fn bustup_clone_binding_refusal_reaches_strict_accuracy_owner() -> io::Result<()> {
    use crate::commands::{
        DecodedCommand,
        request::{EngineRequest, MessageCommand, RequestOrigin},
    };
    for policy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let (mut world, source, _) = setup()?;
        world.policy.accuracy = policy;
        world.slot_defaults = (7, 0);
        world
            .actors
            .get_mut(source)
            .unwrap()
            .animation
            .colours
            .as_mut()
            .unwrap()
            .sub_flags = None;
        let before = world.actors.live();
        world.execute(
            &mut Samples {
                frames: Vec::new(),
                once: false,
                refuse: false,
            },
            EngineRequest::Message(MessageCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 0,
                    script: 1,
                },
                command: DecodedCommand {
                    offset: 12,
                    header: 0x0040_008b,
                    opcode: 0x8b,
                    argument: 0x40,
                    operand_count: 0,
                    keep_going: false,
                    operands: Vec::new(),
                },
                resolved_character: None,
            }),
        )?;
        assert_eq!(world.actors.live(), before, "no partial bustup actor");
        assert_eq!(
            world
                .accuracy_fault
                .as_ref()
                .map(|gap| gap.finding.as_str()),
            if policy == AccuracyPolicy::Strict {
                Some("AM11")
            } else {
                None
            }
        );
    }
    Ok(())
}

#[test]
fn clone_chain_samples_newest_first_and_detaches_independently_of_character() -> io::Result<()> {
    struct Ordered {
        models: Vec<Option<u8>>,
        samples: Samples,
    }
    impl crate::world::EventAssets for Ordered {
        fn sample_pose(
            &mut self,
            request: PoseRequest<'_>,
            pose: &mut ActorPose,
        ) -> io::Result<Option<PoseOutcome>> {
            self.models.push(request.model_selector);
            self.samples.sample_pose(request, pose)
        }
    }
    let (mut world, source, oldest) = setup()?;
    let CloneOutcome::Created(newest) = world.actors.create_clone(source, 0, 0x4000_00f0, 1)?
    else {
        panic!("clone");
    };
    world.actors.get_mut(oldest).unwrap().modelling_selector = Some(1);
    world.actors.get_mut(newest).unwrap().modelling_selector = Some(2);
    assert_eq!(
        world
            .actors
            .animation_clones_of(source)
            .map(|a| a.id)
            .collect::<Vec<_>>(),
        [newest, oldest]
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("links".into());
    world.actors.get_mut(source).unwrap().animation.clone_next = Some(oldest);
    assert_ne!(world.seeded_digest("links".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("links".into()), digest);
    let mut assets = Ordered {
        models: Vec::new(),
        samples: Samples {
            frames: Vec::new(),
            once: false,
            refuse: false,
        },
    };
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.accuracy = AccuracyPolicy::Preview;
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    assert_eq!(assets.models, [Some(2), Some(1)]);
    let values = world
        .actors
        .get(newest)
        .unwrap()
        .animation
        .colours
        .as_ref()
        .unwrap()
        .values
        .clone();

    driver.stop_animation_slots(&mut world.actors, newest, 0);
    let detached = world.actors.get(newest).unwrap();
    assert_eq!(
        detached.clone_of,
        Some(source),
        "character ownership is independent"
    );
    assert!(detached.animation.clone_source.is_none());
    assert!(detached.animation.clone_next.is_none());
    assert!(detached.animation.sub_clip.is_none());
    assert_eq!(detached.animation.colours.as_ref().unwrap().values, values);
    assets.models.clear();
    driver.animation_proc_clone(&mut world.actors, &mut assets, source)?;
    assert_eq!(assets.models, [Some(1)]);
    saved.restore(&mut world)?;
    assert!(world.actors.remove(newest));
    assert_eq!(
        world
            .actors
            .animation_clones_of(source)
            .map(|a| a.id)
            .collect::<Vec<_>>(),
        [oldest]
    );
    Ok(())
}

#[test]
fn clone_detach_uses_native_source_head_store_not_predecessor_repair() -> io::Result<()> {
    let (mut world, source, oldest) = setup()?;
    let CloneOutcome::Created(newest) = world.actors.create_clone(source, 0, 0x4000_00f0, 1)?
    else {
        panic!("clone");
    };
    assert!(world.actors.detach_clone_animation(oldest));
    //2A5A08..18 stores oldest.next (null) directly to source.next. The
    //newer clone retains its own links but is no longer visited by source.
    assert!(
        world
            .actors
            .get(source)
            .unwrap()
            .animation
            .clone_next
            .is_none()
    );
    assert_eq!(
        world.actors.get(newest).unwrap().animation.clone_next,
        Some(oldest)
    );
    assert_eq!(world.actors.animation_clones_of(source).count(), 0);
    let before = world.actors.get(newest).unwrap().animation.clone();
    AnimationDriver::stop_clone_controllers(&mut world.actors, source, true);
    assert_eq!(world.actors.get(newest).unwrap().animation, before);
    Ok(())
}

#[test]
fn command_animation_slot_load_preserves_equal_set_and_stops_replacement_before_run()
-> io::Result<()> {
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    let (mut world, source, clone) = setup()?;
    world.slot_defaults = (7, 0);
    world
        .actors
        .get_mut(source)
        .unwrap()
        .set_animation_slot(7, 6145);
    world.actors.get_mut(source).unwrap().halt_mask = 1;
    let load = |set| {
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 1,
            },
            command: DecodedCommand {
                offset: 12,
                header: 0x220,
                opcode: 0x20,
                argument: 0,
                operand_count: 2,
                keep_going: false,
                operands: vec![1 << 9, set],
            },
        })
    };
    let mut assets = Samples {
        frames: Vec::new(),
        once: false,
        refuse: false,
    };
    let before_source = world.actors.get(source).unwrap().animation.clone();
    let before_clone = world.actors.get(clone).unwrap().animation.clone();
    world.execute(&mut assets, load(6145))?;
    assert_eq!(world.actors.get(source).unwrap().animation, before_source);
    assert_eq!(world.actors.get(clone).unwrap().animation, before_clone);
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.execute(&mut assets, load(6146))?;
        assert_eq!(
            world.actors.get(source).unwrap().animation_slot(7),
            Some(6146)
        );
        assert!(
            world
                .actors
                .get(source)
                .unwrap()
                .animation
                .sub
                .running()
                .is_none()
        );
        let destination = &world.actors.get(clone).unwrap().animation;
        assert!(destination.sub_clip.is_none());
        assert!(destination.colours.as_ref().unwrap().sub_targets.is_none());
        assert_eq!(
            destination.colours.as_ref().unwrap().values,
            before_clone.colours.as_ref().unwrap().values
        );
        assert!(world.actors.get(source).unwrap().data_attached);
        assert!(assets.frames.is_empty(), "load/stop must not run a sample");
        world.execute(&mut assets, load(0))?;
        assert_eq!(world.actors.get(source).unwrap().animation_slot(7), None);
    }
    saved.restore(&mut world)?;
    let variant = world.actors.get(clone).unwrap().packed as u16;
    world.slot_defaults = (7, variant);
    let before_sets = world.actors.get(clone).unwrap().animation_sets;
    world.execute(&mut assets, load(6147))?;
    assert_eq!(world.actors.get(clone).unwrap().animation_sets, before_sets);
    assert_eq!(world.actors.get(clone).unwrap().animation, before_clone);
    Ok(())
}
