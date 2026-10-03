use super::*;

fn flags() -> EventFlags {
    EventFlags::from_words([0; 256])
}

#[test]
fn source_link_sound_callbacks_cover_navigation_denial_detail_and_rank() {
    let mut flags = flags();
    let mut link = LinkState::from_flags(&flags);
    let sound = |link: &mut LinkState, flags: &mut EventFlags, pressed| {
        link.run_input_with_sound(pressed, flags).unwrap().1
    };
    assert_eq!(sound(&mut link, &mut flags, RIGHT), Some(CampSound::Cursor));
    assert_eq!(
        sound(&mut link, &mut flags, RIGHT),
        None,
        "stationary cursor"
    );
    assert_eq!(
        sound(&mut link, &mut flags, SQUARE),
        Some(CampSound::Warning)
    );
    write_bits(&mut flags, SLOT_FIRST_FLAG + 16, 8, 1);
    assert_eq!(sound(&mut link, &mut flags, SQUARE), Some(CampSound::Ok));
    assert_eq!(link.detail_id, Some(1));
    assert_eq!(sound(&mut link, &mut flags, DOWN), None);
    assert_eq!(link.slot, 2, "dismissal does not move the retained cursor");
    assert_eq!(sound(&mut link, &mut flags, SQUARE), Some(CampSound::Ok));
    assert_eq!(sound(&mut link, &mut flags, CIRCLE), Some(CampSound::Ok));
    assert_eq!(
        link.stage,
        LinkStage::Navi,
        "detail dismissal is not Navi cancel"
    );
    assert_eq!(sound(&mut link, &mut flags, CROSS), Some(CampSound::Ok));
    assert_eq!(sound(&mut link, &mut flags, UP), Some(CampSound::Cursor));
    link.list_equipped_id = 0;
    link.list_cursor = link.list_rows.len() as u8;
    assert_eq!(
        sound(&mut link, &mut flags, CROSS),
        Some(CampSound::Warning)
    );
    assert_eq!(
        sound(&mut link, &mut flags, SQUARE),
        Some(CampSound::Warning)
    );
    assert_eq!(
        sound(&mut link, &mut flags, CIRCLE),
        Some(CampSound::Cancel)
    );
    assert_eq!(sound(&mut link, &mut flags, CROSS), None, "released child");
    link.stage = LinkStage::Rank;
    link.rank_cursor = 0;
    assert_eq!(sound(&mut link, &mut flags, CROSS), Some(CampSound::Ok));
    assert_eq!(sound(&mut link, &mut flags, DOWN), Some(CampSound::Cursor));
    assert_eq!(sound(&mut link, &mut flags, CROSS), Some(CampSound::Ok));
    assert_eq!(
        sound(&mut link, &mut flags, CIRCLE),
        Some(CampSound::Cancel)
    );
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

#[test]
fn rank_cancel_reopens_list_with_candidate_cursor_hint() {
    let mut flags = flags();
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 2);
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 1);
    write_bits(&mut flags, LIST_FIRST_FLAG + 4, 4, 2);
    flags.set(UNLOCK_FIRST_FLAG + 1, true);
    flags.set(UNLOCK_FIRST_FLAG + 2, true);
    let mut link = LinkState::new();
    link.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 1); // equipped ID2
    link.list_cursor = 0; // choose ID1
    link.run_input(CROSS, &mut flags).unwrap();
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Rank);
    link.run_input(CIRCLE, &mut flags).unwrap();
    assert_eq!(link.stage, LinkStage::RankResult);
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::List);
    assert_eq!(link.list_equipped_id, 1);
    assert_eq!(link.list_cursor, 0);
    assert_eq!(
        LinkState::slot_id(&flags, 0),
        Some(2),
        "cancel must not persist candidate"
    );
}

#[test]
fn cancel_and_clear_respect_distinct_child_boundaries() {
    let mut flags = flags();
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 4);
    let mut link = LinkState::new();
    link.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(link.list_rows, vec![0; 10]);
    link.list_cursor = link.list_rows.len() as u8;
    link.run_input(CROSS, &mut flags).unwrap(); // userdata 11 closes list
    assert_eq!(LinkState::slot_id(&flags, 0), Some(4));
    assert!(link.advance_parent(&mut flags)); // Navi Work clears slot
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    link.run_input(CROSS, &mut flags).unwrap();
    link.list_cursor = link.list_rows.len() as u8;
    link.run_input(CROSS, &mut flags).unwrap(); // empty-slot Return is denied
    assert_eq!(link.stage, LinkStage::List);
    link.run_input(CIRCLE, &mut flags).unwrap();
    assert_eq!(link.stage, LinkStage::ListResult);
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Navi);
    assert_eq!(
        link.run_input(CIRCLE, &mut flags),
        Ok(LinkAction::NaviClosed)
    );
    assert_eq!(link.stage, LinkStage::Returning);
}

#[test]
fn list_init_cursor_uses_captured_equipped_id() {
    let mut flags = flags();
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 2);
    write_bits(&mut flags, LIST_FIRST_FLAG + 4, 4, 3);
    flags.set(UNLOCK_FIRST_FLAG + 2, true);
    flags.set(UNLOCK_FIRST_FLAG + 3, true);
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 3);
    let mut found = LinkState::new();
    found.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(found.list_cursor, 1);
    assert_eq!(found.list_equipped_id, 3);
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 4);
    let mut missing = LinkState::new();
    missing.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(usize::from(missing.list_cursor), missing.list_rows.len());
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 0);
    let mut zero = LinkState::new();
    zero.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(zero.list_cursor, 0);

    for slot in 0..10 {
        write_bits(&mut flags, LIST_FIRST_FLAG + slot * 4, 4, 15);
    }
    let mut empty = LinkState::new();
    empty.run_input(CROSS, &mut flags).unwrap();
    assert!(empty.list_rows.is_empty());
    assert_eq!(empty.list_cursor, 0); // Return index
}

#[test]
fn navi_cross_cursor_uses_native_fixed_direction_targets() {
    let mut flags = flags();
    let mut link = LinkState::new();
    link.run_input(RIGHT, &mut flags).unwrap();
    assert_eq!(link.slot, 2);
    link.run_input(UP, &mut flags).unwrap();
    assert_eq!(link.slot, 1);
    link.run_input(DOWN, &mut flags).unwrap();
    assert_eq!(link.slot, 3);
    link.run_input(LEFT, &mut flags).unwrap();
    assert_eq!(link.slot, 0);
}

#[test]
fn detail_child_is_read_only_and_zero_does_not_construct_it() {
    let mut flags = flags();
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 3);
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 11);
    flags.set(UNLOCK_FIRST_FLAG + 11, true);
    let original = flags.clone();
    let mut link = LinkState::new();
    assert_eq!(link.run_input(SQUARE, &mut flags), Ok(LinkAction::None));
    assert_eq!(link.detail_id, Some(3));
    link.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(
        link.stage,
        LinkStage::Navi,
        "dismissal press does not enter List"
    );
    assert_eq!(link.detail_id, None);
    link.run_input(CROSS, &mut flags).unwrap();
    link.list_cursor = 1;
    link.run_input(SQUARE, &mut flags).unwrap();
    assert_eq!(link.detail_id, None, "ID zero invokes denial without DInfo");
    link.list_cursor = 0;
    assert_eq!(
        link.run_input(CROSS, &mut flags),
        Err(LinkGap::RankIdOutOfRange(11))
    );
    assert_eq!(flags, original);
    assert_eq!(link.stage, LinkStage::List);
}

#[test]
fn rank_window_follows_navi_and_list_hover_then_rebuilds_diagram() {
    let mut flags = flags();
    // Slot 0 equips Link 2, slot 3 equips Link 4; list rows are 1 and 2.
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 2);
    write_bits(&mut flags, SLOT_FIRST_FLAG + 3 * 8, 8, 4);
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 1);
    write_bits(&mut flags, LIST_FIRST_FLAG + 4, 4, 2);
    flags.set(UNLOCK_FIRST_FLAG + 1, true);
    flags.set(UNLOCK_FIRST_FLAG + 2, true);
    for (start, rank) in RANK_FLAG_STARTS[3].into_iter().zip([3, 2, 1, 0]) {
        write_bits(&mut flags, u32::from(start), 3, rank);
    }
    let mut link = LinkState::from_flags(&flags);
    // Navi Init seeds slot 0; its diagram waits for PAF564 to settle.
    assert_eq!(link.rank_view_id, 2);
    link.tick_animation(8.0);
    assert_eq!(link.diagram_id, None);
    link.tick_animation(1.0);
    assert_eq!(link.diagram_id, Some(2));
    // Navi OnCursorMoveStart: slot 3 (DOWN) reads flags 1739.. = Link 4.
    link.run_input(DOWN, &mut flags).unwrap();
    assert_eq!(link.rank_view_id, 4);
    assert_eq!(link.rank_view_ranks, [3, 2, 1, 0]);
    link.tick_animation(1.0);
    assert_eq!(link.diagram_id, Some(4));
    // The refreshed window is already settled, so the rebuild lands in
    // this same Run and its PAF574 has advanced one frame.
    assert_eq!(link.diagram_clock(), 1.0);
    let digest = |link: &LinkState| {
        let mut words = Vec::new();
        link.fold_digest(&mut |word| words.push(word));
        words
    };
    let before = digest(&link);

    link.run_input(DOWN, &mut flags).unwrap();
    assert_eq!(digest(&link), before);
    // Link 4 is not listed, so List Init selects Return (userdata 11),
    // which keeps the captured equipped ID on the rank window.
    link.run_input(CROSS, &mut flags).unwrap();
    assert_eq!(link.stage, LinkStage::List);
    assert_eq!(usize::from(link.list_cursor), link.list_rows.len());
    assert_eq!(link.rank_view_id, 4);
    // Moving onto row 0 (Link 1) refreshes to that row's ID.
    link.run_input(DOWN, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 0);
    assert_eq!(link.rank_view_id, 1);
    assert_eq!(link.rank_view_ranks, read_ranks(&flags, 1));
}
