use super::*;
use crate::{
    actors::CreateOutcome, animation_colour::*, animation_driver::ActorPose, checkpoint::WorldState,
};

#[test]
fn retained_transform_survives_no_store_cache_and_checkpoint() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let mut name = [0; 16];
    name[..5].copy_from_slice(b"Joint");
    let object = ColourObjectId {
        tree_offset: 32,
        node: 1,
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 0,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?);
    actor.animation.applied.prepare_nodes(
        &[name],
        &[crate::dynamics::NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )?;
    let mut once = ActorPose::default();
    once.prepare(1)?;
    once.set_name(0, b"Joint");
    once.row_mut(0).unwrap().rotation = Some([0., 0., 0.6, 0.8]);
    actor.animation.applied.apply_pose(&once);
    // Next controller call skips the once channel; no sampled row is left.
    once.clear();
    actor.animation.applied.apply_pose(&once);
    let checkpoint = WorldState::capture(&world);
    let mut cache = PublicationCache::default();
    let first = cache.poses(&world.actors, AnimationLimits::default());
    let held = cache.poses(&world.actors, AnimationLimits::default());
    assert!(first[0].tracks.is_empty());
    assert_eq!(
        first[0].tracks.local_transforms()[0].rotation,
        [0., 0., 0.6, 0.8]
    );
    assert!(Arc::ptr_eq(&first[0].tracks, &held[0].tracks));
    once.row_mut(0).unwrap().position_axis[0] = Some(3.);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .apply_pose(&once);
    let changed = cache.poses(&world.actors, AnimationLimits::default());
    assert_ne!(changed[0].tracks.digest(), first[0].tracks.digest());
    assert_eq!(
        changed[0].tracks.local_transforms()[0].rotation,
        [0., 0., 0.6, 0.8]
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(
        cache.poses(&world.actors, AnimationLimits::default()),
        first
    );
    Ok(())
}

#[test]
fn light_presence_and_lane_bits_change_published_page_digest() {
    let name = {
        let mut name = [0; TRACK_NAME_BYTES];
        name[..5].copy_from_slice(b"LIGHT");
        name
    };
    let page = |colour: [Option<f32>; 3], intensity: Option<f32>| {
        let mut pose = TrackPose::default();
        pose.light_colour = colour;
        pose.light_intensity = intensity;
        PosePage::shared(vec![PublishedTrack { name, pose }])
    };
    let absent = page([None; 3], None);
    let zero = page([Some(0.0), None, None], None);
    let rgb = page([Some(0.1), Some(0.2), Some(0.3)], Some(0.5));
    let later_component = page([Some(0.1), Some(0.0), Some(0.3)], Some(0.5));
    let changed_intensity = page([Some(0.1), Some(0.0), Some(0.3)], Some(0.6));
    assert_ne!(absent.digest(), zero.digest());
    assert_ne!(rgb.digest(), later_component.digest());
    assert_ne!(later_component.digest(), changed_intensity.digest());
    assert_eq!(
        later_component.digest(),
        page([Some(0.1), Some(0.0), Some(0.3)], Some(0.5)).digest()
    );
}
#[test]
fn colour_owner_publishes_without_sample_and_restores() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Mesh");
    let object = ColourObjectId {
        tree_offset: 32,
        node: 1,
    };
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            object,
            name,
            name_hash: 397,
            destination: ColourDestination::Mesh(object),
        }],
    }))?;
    let mut sample = ActorPose::default();
    sample.prepare(1)?;
    sample.set_name(0, b"Mesh");
    let row = sample.row_mut(0).unwrap();
    row.colour_rate = [0.2, 0.3, 0.4, 0.5];
    row.colour_rate_written = true;
    row.colour_rate_lanes = 15;
    state.main_targets = Some(vec![Some(0)]);
    state.apply_sample(&sample, false).unwrap();
    world.actors.get_mut(id).unwrap().animation.colours = Some(state);
    let checkpoint = WorldState::capture(&world);
    let mut cache = PublicationCache::default();
    let first = cache.poses(&world.actors, AnimationLimits::default());
    assert_eq!(first.len(), 1);
    assert!(first[0].clip.is_none() && first[0].tracks.is_empty());
    assert_eq!(
        first[0].object_colours.as_ref().unwrap()[0].value,
        [0.2, 0.3, 0.4, 0.5]
    );
    world.actors.get_mut(id).unwrap().animation.colours = None;
    assert!(
        cache
            .poses(&world.actors, AnimationLimits::default())
            .is_empty()
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(
        cache.poses(&world.actors, AnimationLimits::default()),
        first
    );
    Ok(())
}

fn bitwise_cache_fixture() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let mut name = [0; TRACK_NAME_BYTES];
    name[..5].copy_from_slice(b"Joint");
    let object = ColourObjectId {
        tree_offset: 32,
        node: 1,
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 0,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?);
    actor.animation.applied.prepare_nodes(
        &[name],
        &[crate::dynamics::NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )?;
    actor.animation.pose.prepare(2)?;
    actor.animation.pose.set_name(0, b"Joint");
    actor.animation.pose.set_name(1, b"Hidden");
    Ok((world, id))
}

fn fixture_page(cache: &mut PublicationCache, world: &World, id: ActorId) -> Arc<PosePage> {
    let actor = world.actors.get(id).unwrap();
    cache.page(actor, &actor.animation.pose, 1).unwrap()
}

fn assert_fresh_page(page: &PosePage, world: &World, id: ActorId) {
    assert_eq!(
        page.digest(),
        fixture_page(&mut PublicationCache::default(), world, id).digest(),
        "retained cache content must match a fresh encoding of this boundary"
    );
}

#[test]
fn cached_rows_keep_signed_zero_presence_nan_payload_and_restore_order() -> io::Result<()> {
    let (mut world, id) = bitwise_cache_fixture()?;
    let mut cache = PublicationCache::default();
    let absent = fixture_page(&mut cache, &world, id);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .pose
        .row_mut(0)
        .unwrap()
        .visibility = Some(0.);
    let positive = fixture_page(&mut cache, &world, id);
    assert_ne!(positive.digest(), absent.digest());
    let checkpoint = WorldState::capture(&world);

    // Exercise both directions and restore into a cache from the abandoned
    // boundary, as repeated seeks do. Leased old pages stay immutable.
    for _ in 0..2 {
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .pose
            .row_mut(0)
            .unwrap()
            .visibility = Some(-0.);
        let negative = fixture_page(&mut cache, &world, id);
        assert_ne!(negative.digest(), positive.digest());
        assert!(!Arc::ptr_eq(&negative, &positive));
        assert_eq!(
            negative.tracks()[0].pose.visibility.unwrap().to_bits(),
            (-0.0f32).to_bits()
        );
        assert_fresh_page(&negative, &world, id);
        checkpoint.restore(&mut world)?;
        let restored = fixture_page(&mut cache, &world, id);
        assert_eq!(restored.digest(), positive.digest());
        assert!(!Arc::ptr_eq(&restored, &negative));
        assert_fresh_page(&restored, &world, id);
    }

    let first_nan = f32::from_bits(0x7fc0_0011);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .pose
        .row_mut(0)
        .unwrap()
        .collision_friction = Some(first_nan);
    let nan = fixture_page(&mut cache, &world, id);
    let before = cache.stats();
    let identical = fixture_page(&mut cache, &world, id);
    assert!(
        Arc::ptr_eq(&nan, &identical),
        "identical NaN bits are unchanged page content"
    );
    assert_eq!(cache.stats().pages_rotated, before.pages_rotated);
    assert_eq!(cache.stats().scratch_capacity, before.scratch_capacity);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .pose
        .row_mut(0)
        .unwrap()
        .collision_friction = Some(f32::from_bits(0x7fc0_0012));
    let other_nan = fixture_page(&mut cache, &world, id);
    assert_ne!(nan.digest(), other_nan.digest());
    assert_fresh_page(&other_nan, &world, id);

    // These fields are outside the encoded page: its one published row must
    // keep sharing even when an unpublished row/sidecar or lane metadata changes.
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.pose.row_mut(0).unwrap().colour_rate_lanes = 15;
    actor.animation.pose.row_mut(1).unwrap().visibility = Some(-0.);
    actor.animation.pose.set_name(1, b"ChangedHidden");
    actor
        .animation
        .pose
        .push_morph_write(crate::animation_driver::TrackMorphWrite {
            track: 1,
            channel: 2,
            target_id: 7,
            weight: first_nan,
        })?;
    let hidden_change = fixture_page(&mut cache, &world, id);
    assert!(Arc::ptr_eq(&other_nan, &hidden_change));

    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .pose
        .row_mut(0)
        .unwrap()
        .colour_rate_written = true;
    let presence = fixture_page(&mut cache, &world, id);
    assert_ne!(presence.digest(), hidden_change.digest());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .pose
        .row_mut(0)
        .unwrap()
        .link_parent_name = Some([3; TRACK_NAME_BYTES]);
    let linked = fixture_page(&mut cache, &world, id);
    assert_ne!(linked.digest(), presence.digest());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .pose
        .set_name(0, b"OtherJoint");
    let renamed = fixture_page(&mut cache, &world, id);
    assert_ne!(renamed.digest(), linked.digest());
    assert_fresh_page(&renamed, &world, id);
    Ok(())
}

fn fixture_morphs(
    world: &mut World,
    id: ActorId,
    writes: &[crate::animation_driver::TrackMorphWrite],
) -> io::Result<()> {
    let mut pose = ActorPose::default();
    pose.prepare(2)?;
    pose.set_name(0, b"Joint");
    pose.set_name(1, b"Hidden");
    for write in writes {
        pose.push_morph_write(*write)?;
    }
    world.actors.get_mut(id).unwrap().animation.pose = pose;
    Ok(())
}

#[test]
fn cached_morphs_keep_weight_bits_and_order_through_restore() -> io::Result<()> {
    use crate::animation_driver::TrackMorphWrite;
    let (mut world, id) = bitwise_cache_fixture()?;
    let mut cache = PublicationCache::default();
    let mut writes = [
        TrackMorphWrite {
            track: 0,
            channel: 2,
            target_id: 7,
            weight: 0.,
        },
        TrackMorphWrite {
            track: 0,
            channel: 3,
            target_id: 8,
            weight: 1.,
        },
    ];
    fixture_morphs(&mut world, id, &writes)?;
    let positive = fixture_page(&mut cache, &world, id);
    let checkpoint = WorldState::capture(&world);
    writes[0].weight = -0.;
    fixture_morphs(&mut world, id, &writes)?;
    let negative = fixture_page(&mut cache, &world, id);
    assert_ne!(negative.digest(), positive.digest());
    assert_fresh_page(&negative, &world, id);
    checkpoint.restore(&mut world)?;
    let restored = fixture_page(&mut cache, &world, id);
    assert_eq!(restored.digest(), positive.digest());
    assert!(!Arc::ptr_eq(&restored, &negative));
    writes[0].weight = 0.;
    writes.swap(0, 1);
    fixture_morphs(&mut world, id, &writes)?;
    let reordered = fixture_page(&mut cache, &world, id);
    assert_ne!(reordered.digest(), positive.digest());
    assert_fresh_page(&reordered, &world, id);

    writes[0].weight = f32::from_bits(0x7fc0_0021);
    fixture_morphs(&mut world, id, &writes)?;
    let nan = fixture_page(&mut cache, &world, id);
    assert!(Arc::ptr_eq(&nan, &fixture_page(&mut cache, &world, id)));
    writes[0].weight = f32::from_bits(0x7fc0_0022);
    fixture_morphs(&mut world, id, &writes)?;
    let other_nan = fixture_page(&mut cache, &world, id);
    assert_ne!(nan.digest(), other_nan.digest());
    assert_fresh_page(&other_nan, &world, id);
    Ok(())
}

fn fixture_local(world: &mut World, id: ActorId, lanes: [f32; 10]) -> io::Result<()> {
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"Joint");
    let row = pose.row_mut(0).unwrap();
    row.position = Some([lanes[0], lanes[1], lanes[2]]);
    row.rotation = Some([lanes[3], lanes[4], lanes[5], lanes[6]]);
    row.scale = Some([lanes[7], lanes[8], lanes[9]]);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .apply_pose(&pose);
    Ok(())
}

#[test]
fn cached_retained_locals_keep_each_float_bit_through_restore() -> io::Result<()> {
    let (mut world, id) = bitwise_cache_fixture()?;
    let mut cache = PublicationCache::default();
    fixture_local(&mut world, id, [0.; 10])?;
    let positive = fixture_page(&mut cache, &world, id);
    assert_eq!(positive.local_transforms().len(), 1);
    let checkpoint = WorldState::capture(&world);
    for lane in 0..10 {
        let mut lanes = [0.; 10];
        lanes[lane] = -0.;
        fixture_local(&mut world, id, lanes)?;
        let negative = fixture_page(&mut cache, &world, id);
        assert_ne!(
            negative.digest(),
            positive.digest(),
            "local transform lane{lane} preserves signed zero"
        );
        assert_fresh_page(&negative, &world, id);
        checkpoint.restore(&mut world)?;
        let restored = fixture_page(&mut cache, &world, id);
        assert_eq!(restored.digest(), positive.digest());
        assert!(!Arc::ptr_eq(&restored, &negative));
        assert_fresh_page(&restored, &world, id);
    }
    let mut lanes = [0.; 10];
    lanes[0] = f32::from_bits(0x7fc0_0031);
    fixture_local(&mut world, id, lanes)?;
    let nan = fixture_page(&mut cache, &world, id);
    let before = cache.stats();
    assert!(Arc::ptr_eq(&nan, &fixture_page(&mut cache, &world, id)));
    assert_eq!(cache.stats().pages_rotated, before.pages_rotated);
    assert_eq!(cache.stats().scratch_capacity, before.scratch_capacity);
    lanes[0] = f32::from_bits(0x7fc0_0032);
    fixture_local(&mut world, id, lanes)?;
    let other_nan = fixture_page(&mut cache, &world, id);
    assert_ne!(nan.digest(), other_nan.digest());
    assert_fresh_page(&other_nan, &world, id);
    Ok(())
}

#[test]
fn retained_rgba_survives_sparse_sample_stop_cache_and_checkpoint() -> io::Result<()> {
    use crate::animation_precreate::modifiers::{
        ModifierEntryBinding, ModifierModelLayout, ModifierOwner, ModifierRuntimeState,
        ModifierValue,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(4175, 0, None, 0)? else {
        panic!("actor");
    };
    let owner = ModifierOwner {
        mesh: ColourObjectId {
            tree_offset: 119760,
            node: 7,
        },
        modifier: ColourObjectId {
            tree_offset: 119760,
            node: 8,
        },
        value: ModifierValue::Rgba {
            initial: [1.0f32, 1.0, 1.0, 0.0].map(f32::to_bits),
        },
    };
    let binding = ModifierEntryBinding {
        track: 0,
        channel: 2,
        owner,
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: Vec::new(),
    }))?);
    actor.animation.modifiers = ModifierRuntimeState::from_layout(&ModifierModelLayout {
        owners: vec![owner],
    })?;
    actor
        .animation
        .modifiers
        .apply_rgba_lanes(&binding, [None, None, None, Some(1.0)])
        .map_err(io::Error::other)?;
    // The current SAF sample is empty and both controllers have been stopped.
    // These are no-stores to the model-owned RGBA multiplier.
    actor.animation.modifiers.clear_bindings(false);
    actor.animation.modifiers.clear_bindings(true);
    let saved = WorldState::capture(&world);
    let mut cache = PublicationCache::default();
    let first = cache.poses(&world.actors, AnimationLimits::default());
    let held = cache.poses(&world.actors, AnimationLimits::default());
    assert!(first[0].tracks.is_empty());
    assert_eq!(first[0].tracks.rgba_modifiers()[0].value, [1.0; 4]);
    assert!(Arc::ptr_eq(&first[0].tracks, &held[0].tracks));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .modifiers
        .apply_rgba_lanes(&binding, [None, None, None, Some(0.0)])
        .map_err(io::Error::other)?;
    let hidden = cache.poses(&world.actors, AnimationLimits::default());
    assert!(hidden[0].tracks.rgba_modifiers().is_empty());
    assert_ne!(hidden[0].tracks.digest(), first[0].tracks.digest());
    saved.restore(&mut world)?;
    assert_eq!(
        cache.poses(&world.actors, AnimationLimits::default()),
        first
    );
    Ok(())
}

#[test]
fn retained_visibility_without_rate_or_transform_survives_cache_and_checkpoint() -> io::Result<()> {
    let (mut world, id) = bitwise_cache_fixture()?;
    world.actors.get_mut(id).unwrap().animation.pose = ActorPose::default();
    let mut cache = PublicationCache::default();
    let absent = cache.poses(&world.actors, AnimationLimits::default());
    assert!(absent[0].tracks.object_visibilities().is_empty());
    let write = |world: &mut World, value| -> io::Result<()> {
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.applied.write_visibility_for_node(
            actor.animation.colours.as_ref().unwrap(),
            0,
            value,
        )
    };
    write(&mut world, 1.0)?;
    let saved = WorldState::capture(&world);
    let visible = cache.poses(&world.actors, AnimationLimits::default());
    let page = &visible[0].tracks;
    assert!(page.is_empty());
    assert!(
        page.local_transforms().is_empty(),
        "visibility does not require a PRS write"
    );
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .node_visibilities()
            .is_empty()
    );
    assert_eq!(page.object_visibilities().len(), 1);
    let retained = page.object_visibilities()[0];
    assert_eq!(
        retained.object,
        ColourObjectId {
            tree_offset: 32,
            node: 1
        }
    );
    assert_eq!(retained.value, 1.0);
    assert_ne!(page.digest(), absent[0].tracks.digest());
    let held = cache.poses(&world.actors, AnimationLimits::default());
    assert!(Arc::ptr_eq(page, &held[0].tracks));
    let steady = cache.stats();
    for _ in 0..3 {
        let next = cache.poses(&world.actors, AnimationLimits::default());
        assert!(Arc::ptr_eq(page, &next[0].tracks));
    }
    assert_eq!(cache.stats().pages_rotated, steady.pages_rotated);
    assert_eq!(cache.stats().scratch_capacity, steady.scratch_capacity);
    let mut previous = Arc::clone(page);
    for value in [
        0.0,
        -0.0,
        f32::from_bits(0x3eff_ffff),
        0.5,
        f32::from_bits(0x7fc0_0051),
        f32::from_bits(0x7fc0_0052),
    ] {
        write(&mut world, value)?;
        let changed = cache.poses(&world.actors, AnimationLimits::default());
        let current = &changed[0].tracks;
        assert_eq!(
            current.object_visibilities()[0].value.to_bits(),
            value.to_bits()
        );
        assert_ne!(previous.digest(), current.digest());
        let fresh = PublicationCache::default().poses(&world.actors, AnimationLimits::default());
        assert_eq!(current.digest(), fresh[0].tracks.digest());
        let same = cache.poses(&world.actors, AnimationLimits::default());
        assert!(
            Arc::ptr_eq(current, &same[0].tracks),
            "reuse compares native float bits"
        );
        previous = Arc::clone(current);
    }
    saved.restore(&mut world)?;
    assert_eq!(
        cache.poses(&world.actors, AnimationLimits::default()),
        visible
    );
    assert_eq!(
        page.object_visibilities()[0].value,
        1.0,
        "leased picture is immutable"
    );
    Ok(())
}
