use super::{ActorAnimation, AnimationDriver, AnimationLimits};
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
