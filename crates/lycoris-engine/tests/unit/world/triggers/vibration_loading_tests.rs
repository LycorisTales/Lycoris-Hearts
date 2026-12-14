//! The vibration loading check is a global file predicate. These controlled
//! status cuts do not manufacture a disc-read timer or qualify positive
//! command 0x80 metadata; startup and its refusal are real.
use super::*;
use crate::{accuracy::AccuracyPolicy, checkpoint::WorldState, world::PlaybackPolicy};
use lycoris_core::GameBuild;
use std::io;

fn strict_world() -> World {
    World::new_session(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..Default::default()
        },
    )
}
fn wait() -> TriggerRecord {
    TriggerRecord {
        kind: 2,
        flags: 1,
        ..Default::default()
    }
}

#[test]
fn checkpoint_preserves_both_loading_causes_and_the_ready_cut() -> io::Result<()> {
    let mut world = strict_world();
    world.set_tick(31);
    world.vibration_sources.global_file_status = 2;
    let mut record = wait();
    assert_eq!(loading_mask(&mut world, &mut record, None), 1);
    let saved_record = record;
    let saved = WorldState::capture(&world);
    let saved_digest = world.seeded_digest("vibration-loading-cut".into());
    let complete = |world: &mut World, record: &mut TriggerRecord| {
        // Raw ready state 4 clears file reads; player state 2 remains busy.
        world.set_tick(32);
        world.vibration_sources.global_file_status = 4;
        world.vibration.player.load_flags = 2;
        assert_eq!(loading_mask(world, record, None), 1);
        world.set_tick(33);
        world.vibration.player.load_flags = 1;
        assert_eq!(loading_mask(world, record, None), 0);
        assert!(world.accuracy_fault.is_none());
        let history = &world.loading.waits()[0];
        assert_eq!(history.owned_bits, 1);
        assert_eq!(history.policy_settled_bits, 0);
        assert_eq!(history.hold_runs, 2);
        assert_eq!(history.settled_tick, Some(33));
        world.seeded_digest("vibration-loading-cut".into())
    };
    let expected = complete(&mut world, &mut record);
    saved.restore(&mut world)?;
    world.set_tick(31);
    record = saved_record;
    assert_eq!(world.vibration_sources.global_file_status, 2);
    assert_eq!(world.vibration.player.load_flags, 0);
    assert_eq!(
        world.seeded_digest("vibration-loading-cut".into()),
        saved_digest
    );
    assert_eq!(complete(&mut world, &mut record), expected);
    Ok(())
}

/// The trigger check: type 5 flags 2/4 hold while
/// the camera/target position vibration list that opcode 0x57 fills is non-empty.
#[test]
fn camera_wait_holds_on_the_vibration_lists_0x57_fills() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(camera(&mut world, 6), Some(false));
    world
        .camera_system
        .system
        .push_vibration(crate::camera_runtime::VibrationVector::default(), true);
    assert_eq!(camera(&mut world, 2), Some(false));
    assert_eq!(camera(&mut world, 4), Some(true));
}
