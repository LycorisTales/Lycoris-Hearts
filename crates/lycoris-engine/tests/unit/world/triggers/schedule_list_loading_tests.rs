//! USA2F3680..369C: bit 10 asks IsLoadingScdListData2AA960. Resident
//! schedule assets answer idle; a session without them still refuses.
use super::*;
use crate::{accuracy::AccuracyPolicy, person::ScheduleAssets, world::PlaybackPolicy};
use lycoris_core::GameBuild;
use std::sync::Arc;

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
        flags: 0x0400,
        ..Default::default()
    }
}

#[test]
fn resident_schedule_lists_settle_bit_ten_in_strict_mode() {
    let mut world = strict_world();
    world.set_tick(19);
    world.persons.assets = Some(Arc::new(ScheduleAssets::default()));
    let mut record = wait();
    assert_eq!(loading_mask(&mut world, &mut record), 0);
    assert!(world.accuracy_fault.is_none());
    let history = &world.loading.waits()[0];
    assert_eq!(history.owned_bits, 0x0400);
    assert_eq!(history.policy_settled_bits, 0);
    assert_eq!(history.settled_tick, Some(19));
}

#[test]
fn absent_schedule_assets_keep_the_strict_refusal() {
    let mut world = strict_world();
    assert!(world.persons.assets.is_none());
    assert_eq!(loading_mask(&mut world, &mut wait()), 0x0400);
    assert!(world.accuracy_fault.is_some());
}
