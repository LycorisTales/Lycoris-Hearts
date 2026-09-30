use super::{ActorAnimation, ActorPose, AnimationDriver, AnimationLimits, PoseSnapshot};
use crate::actors::{ActorStore, CLONE_WITH_CHILDREN, CloneOutcome, CreateOutcome};
struct EmptyAssets;
impl crate::world::EventAssets for EmptyAssets {}

#[test]
fn a_clone_takes_the_sources_frame_and_no_root_motion() {
    let mut store = ActorStore::new();
    let Ok(CreateOutcome::Created(source)) = store.create(1, 0, None, 0) else {
        panic!("the source takes a slot");
    };
    if let Some(actor) = store.get_mut(source) {
        actor.data_attached = true;
        actor.anim.set_data_attached();
    }
    let Ok(CloneOutcome::Created(clone)) =
        store.create_clone(source, CLONE_WITH_CHILDREN, 0x4000_00F0, 0)
    else {
        panic!("the clone is made");
    };
    // The source moves on: a different clip, a switch, and a root delta.
    if let Some(actor) = store.get_mut(source) {
        actor.animation.switches = 7;
        actor.animation.blends = 2;
        actor.animation.root_delta = [1.0, 2.0, 3.0];
        actor.animation.sub_frame = 12.5;
    }
    // And the clone drifts, as it did before this arm existed.
    if let Some(actor) = store.get_mut(clone) {
        actor.animation.switches = 1;
        actor.animation.sub_frame = 3.0;
    }
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver
        .animation_proc_clone(&mut store, &mut EmptyAssets, source)
        .unwrap();
    let Some(cloned) = store.get(clone) else {
        panic!("the clone is live");
    };
    assert_eq!(cloned.animation.switches, 7, "the source's own state");
    assert_eq!(cloned.animation.blends, 2);
    assert!(
        cloned.animation.sub_frame == 0.0,
        "an absent sub controller must not copy stale source sample metadata"
    );
    assert_eq!(
        cloned.animation.root_delta, [0.0; 3],
        "0x002A1090: the clone's root-motion quadword stays zero"
    );
    let Some(origin) = store.get(source) else {
        panic!("the source is live");
    };
    assert_eq!(
        origin.animation.root_delta,
        [1.0, 2.0, 3.0],
        "the source keeps its own displacement"
    );
}

/// An actor that is not a clone is untouched, which is why no fixture's
/// digest can move: `clone_of` is `None` on every actor in all ten.
#[test]
fn a_plain_actor_is_not_touched_by_the_clone_arm() {
    let mut store = ActorStore::new();
    let Ok(CreateOutcome::Created(actor)) = store.create(1, 0, None, 0) else {
        panic!("the actor takes a slot");
    };
    if let Some(entry) = store.get_mut(actor) {
        entry.animation.switches = 5;
        entry.animation.root_delta = [4.0, 5.0, 6.0];
    }
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver
        .animation_proc_clone(&mut store, &mut EmptyAssets, actor)
        .unwrap();
    let Some(entry) = store.get(actor) else {
        panic!("the actor is live");
    };
    assert_eq!(entry.animation.switches, 5);
    assert_eq!(entry.animation.root_delta, [4.0, 5.0, 6.0]);
}

#[test]
fn redirected_move_box_does_not_overwrite_the_hierarchy_snapshot() {
    let mut hierarchy = PoseSnapshot::default();
    hierarchy
        .prepare(1)
        .unwrap_or_else(|error| panic!("prepare snapshot: {error}"));
    let mut pose = ActorPose::default();
    pose.prepare(1)
        .unwrap_or_else(|error| panic!("prepare pose: {error}"));
    pose.set_name(0, b"MoveBox");
    if let Some(row) = pose.row_mut(0) {
        row.position = Some([0.0, -81.590_675, -140.0]);
    }

    hierarchy.apply_pose_except(&pose, Some(0), Some(0));

    let point = hierarchy
        .point(0)
        .unwrap_or_else(|| panic!("prepared hierarchy point"));
    assert_eq!(point.position, [0.0; 3]);
    assert!(!point.stamped);
}

#[test]
fn every_switch_relatches_the_motion_proxy_and_keeps_the_endpoint_fold() {
    let mut animation = ActorAnimation {
        root_previous: Some([1.0, 2.0, 3.0]),
        root_rotation_previous: Some([0.0, 0.5, 0.0, 0.5]),
        root_delta: [9.0, 9.0, 9.0],
        ..ActorAnimation::default()
    };

    animation.begin_ordinary_switch(Some([4.0, 5.0, 6.0]));
    assert_eq!(animation.root_previous, None);
    assert_eq!(animation.root_rotation_previous, None);
    assert_eq!(animation.root_delta, [0.0; 3]);
    assert_eq!(animation.root_switch_delta, Some([4.0, 5.0, 6.0]));

    let first = animation.advance_motion_proxy_position([40.0, 0.0, 0.0]);
    assert_eq!(first, [0.0; 3]);
    assert_eq!(animation.root_previous, Some([40.0, 0.0, 0.0]));

    animation.clear_motion_proxy();
    assert_eq!(animation.root_previous, None);
    assert_eq!(animation.root_rotation_previous, None);
    assert_eq!(animation.root_switch_delta, None);
}

#[test]
fn suppressed_root_publication_still_advances_the_proxy_baseline() {
    let mut animation = ActorAnimation {
        root_previous: Some([0.0, 0.0, 25.0]),
        ..ActorAnimation::default()
    };

    let delta = animation.advance_motion_proxy_position([0.0, 0.0, 40.0]);

    assert_eq!(delta, [0.0, 0.0, 15.0]);
    assert_eq!(animation.root_previous, Some([0.0, 0.0, 40.0]));
}

#[test]
fn a_stopped_animation_leaves_the_proxy_to_the_next_relatch() {
    let mut animation = ActorAnimation {
        root_previous: Some([0.0, 0.0, -140.0]),
        root_delta: [1.0, 2.0, 3.0],
        ..ActorAnimation::default()
    };

    animation.clear_motion_proxy();
    assert_eq!(animation.root_previous, None);
    assert_eq!(animation.root_delta, [0.0; 3]);

    // A clip 500 units away from the stopped one still differences to zero
    // on its first sample.
    let first = animation.advance_motion_proxy_position([0.0, 0.0, 360.0]);
    assert_eq!(first, [0.0; 3]);
    assert_eq!(animation.root_previous, Some([0.0, 0.0, 360.0]));
}

/// The native `+0x6A` byte belongs to the controller object. Ordinary
/// per-tick pose clearing and checkpoint cloning preserve it, while
/// destroying/recreating the controller clears it.
#[test]
fn second_controller_apply_once_state_has_controller_lifetime() {
    let mut pose = ActorPose::default();
    assert!(!pose.controller_nonnegative_applied());

    pose.mark_controller_nonnegative_applied();
    pose.clear();
    assert!(pose.controller_nonnegative_applied());
    assert!(pose.clone().controller_nonnegative_applied());

    pose.reset_controller_apply_state();
    assert!(!pose.controller_nonnegative_applied());
}
