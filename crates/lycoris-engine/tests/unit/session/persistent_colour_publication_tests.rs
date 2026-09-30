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
