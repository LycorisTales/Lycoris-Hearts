use super::*;

fn flags() -> EventFlags {
    EventFlags::from_words([0; 256])
}

#[test]
fn list_projection_uses_source_bitfields_and_unlocks() {
    let mut flags = flags();
    for (slot, id) in [0u32, 2, 15, 11, 2, 14, 1, 0, 3, 10]
        .into_iter()
        .enumerate()
    {
        write_bits(&mut flags, LIST_FIRST_FLAG + slot as u32 * 4, 4, id);
    }
    flags.set(UNLOCK_FIRST_FLAG + 2, true);
    flags.set(UNLOCK_FIRST_FLAG + 11, true);
    flags.set(UNLOCK_FIRST_FLAG + 14, true);
    assert_eq!(LinkState::available_ids(&flags), [0, 2, 11, 2, 14, 0]);
    flags.set(UNLOCK_FIRST_FLAG + 1, true);
    assert_eq!(LinkState::available_ids(&flags), [0, 2, 11, 2, 14, 1, 0]);
}

#[test]
fn rank_swap_commit_persists_four_noncontiguous_bitfields() {
    let mut flags = flags();
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 1);
    flags.set(UNLOCK_FIRST_FLAG + 1, true);
    for (start, rank) in RANK_FLAG_STARTS[0].into_iter().zip([0, 1, 2, 7]) {
        write_bits(&mut flags, u32::from(start), 3, rank);
    }
    let mut link = LinkState::new();
    link.run_input(CROSS, &mut flags).unwrap(); // list
    assert_eq!(link.list_rows, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    link.run_input(CROSS, &mut flags).unwrap(); // list child closes
    assert_eq!(link.stage, LinkStage::ListResult);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    assert!(link.advance_parent(&mut flags)); // Navi Work creates rank
    assert_eq!(link.ranks, [0, 1, 2, -1]);
    assert_eq!(link.rank_cursor, 4, "native rank Init selects userdata 5");
    link.rank_cursor = 0;
    link.run_input(CROSS, &mut flags).unwrap(); // select rank 0
    link.run_input(DOWN, &mut flags).unwrap();
    link.run_input(DOWN, &mut flags).unwrap();
    link.run_input(CROSS, &mut flags).unwrap(); // swap with rank 2
    assert_eq!(link.ranks, [2, 1, 0, -1]);
    link.run_input(DOWN, &mut flags).unwrap();
    link.run_input(DOWN, &mut flags).unwrap(); // confirm userdata 5
    link.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(link.stage, LinkStage::RankResult);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Navi);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(1));
    assert_eq!(read_ranks(&flags, 1), [2, 1, 0, -1]);
    assert_eq!(read_bits(&flags, 861, 3), 7);
}
