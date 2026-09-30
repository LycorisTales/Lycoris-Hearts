use super::{LOADING_BIT_BACKGROUND, LOADING_BITS, LoadingWaits, loading_bit};

#[test]
fn loading_bits_name_subsystems_and_reserved_entries() {
    assert_eq!(LOADING_BITS.len(), 16);
    assert_eq!(loading_bit(LOADING_BIT_BACKGROUND), "background");
    for bit in 11..=14u32 {
        assert_eq!(loading_bit(bit), "reserved (never clears)");
    }
    assert_eq!(loading_bit(15), "storage queue");
    assert_eq!(loading_bit(99), "undocumented");
}

/// A wait that holds for three Runs and then settles reports exactly three
/// held Runs, the tick it was installed on and the tick it settled.
#[test]
fn a_wait_counts_the_runs_it_cost_the_script() {
    let mut waits = LoadingWaits::default();
    let mut progress = crate::wait::LoadingProgress::default();
    for (held, tick) in (10..13u64).enumerate() {
        assert_eq!(progress.held_runs as usize, held);
        waits.record_wait(&mut progress, tick, 0x0418, 0x0418, 0, 0);
    }
    waits.record_wait(&mut progress, 13, 0x0418, 0, 0, 0x0418);
    let wait = &waits.waits()[0];
    assert_eq!(wait.hold_runs, 3);
    assert_eq!(wait.first_tick, 10);
    assert_eq!(wait.settled_tick, Some(13));
    assert_eq!(wait.policy_settled_bits, 0x0418);
    assert_eq!(waits.hold_runs, 3);
    assert_eq!(waits.checks, 4);
    // A later wait on the same mask opens a new row.
    progress = Default::default();
    waits.record_wait(&mut progress, 40, 0x0418, 0, 0, 0x0418);
    assert_eq!(waits.waits().len(), 2);
    assert_eq!(waits.waits()[1].first_tick, 40);
}

#[test]
fn an_empty_mask_opens_no_row() {
    let mut waits = LoadingWaits::default();
    let mut progress = crate::wait::LoadingProgress::default();
    waits.record_wait(&mut progress, 1, 0, 0, 0, 0);
    assert!(waits.waits().is_empty());
    assert_eq!(waits.checks, 1);
}
