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
