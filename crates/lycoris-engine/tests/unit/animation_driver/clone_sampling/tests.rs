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
