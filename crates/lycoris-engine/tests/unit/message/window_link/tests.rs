use super::*;
use crate::pad::{CIRCLE, CROSS};

fn flags() -> EventFlags {
    EventFlags::from_words([0; 256])
}

/// A fresh press is in both the new-press and the repeat word; party of four.
fn press(link: &mut LinkState, flags: &mut EventFlags, word: u16) {
    link.run_input(word, word, 4, flags).unwrap();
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
    press(&mut link, &mut flags, CROSS); // list
    assert_eq!(link.list_rows, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    press(&mut link, &mut flags, CROSS); // list child closes
    assert_eq!(link.stage, LinkStage::ListResult);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    assert!(link.advance_parent(&mut flags)); // Navi Work creates rank
    assert_eq!(link.ranks, [0, 1, 2, -1]);
    assert_eq!(link.rank_cursor, 4, "native rank Init selects userdata 5");
    // The cursor points are userdata 1..3 then 5, and neither end wraps.
    press(&mut link, &mut flags, DOWN);
    assert_eq!(link.rank_cursor, 4);
    for row in [2, 1, 0, 0] {
        press(&mut link, &mut flags, UP);
        assert_eq!(link.rank_cursor, row);
    }
    press(&mut link, &mut flags, CROSS); // select userdata 1
    assert_eq!(link.selected_rank, Some(0));
    press(&mut link, &mut flags, DOWN);
    press(&mut link, &mut flags, CROSS); // swapping characters 1 and 2 swaps by value
    assert_eq!(link.ranks, [0, 2, 1, -1]);
    press(&mut link, &mut flags, CROSS); // select userdata 2
    press(&mut link, &mut flags, DOWN);
    press(&mut link, &mut flags, DOWN); // confirm is no point while selected
    assert_eq!(link.rank_cursor, 2);
    press(&mut link, &mut flags, CROSS); // nobody holds rank 3: no swap
    assert_eq!(link.ranks, [0, 2, 1, -1]);
    assert_eq!(link.selected_rank, None);
    press(&mut link, &mut flags, DOWN); // confirm userdata 5
    assert_eq!(link.rank_cursor, 4);
    press(&mut link, &mut flags, CROSS);
    assert_eq!(link.stage, LinkStage::RankResult);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Navi);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(1));
    assert_eq!(read_ranks(&flags, 1), [0, 2, 1, -1]);
    assert_eq!(read_bits(&flags, 861, 3), 7);
}

// The camp cursor moves the Link cursor from the repeat word, so a repeat
// pulse with no new press still moves it.
#[test]
fn cursor_moves_on_the_repeat_word() {
    let mut flags = flags();
    let mut link = LinkState::new();
    // Navi: slot 1 has no Up link, so Up|Right takes Right.
    link.run_input(0, UP, 4, &mut flags).unwrap();
    assert_eq!(link.slot, 1);
    link.run_input(0, UP | RIGHT, 4, &mut flags).unwrap();
    assert_eq!(link.slot, 2);
    press(&mut link, &mut flags, CROSS);
    assert_eq!(link.stage, LinkStage::List);
    assert_eq!((link.list_rows.len(), link.list_cursor), (10, 0));
    link.run_input(0, DOWN, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 1);
    // List: the rows and Return are one ring.
    link.run_input(0, UP, 4, &mut flags).unwrap();
    link.run_input(0, UP, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 10);
    link.run_input(0, DOWN, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 0);
    // The new-press word alone does not move the cursor.
    link.run_input(DOWN, 0, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 0);
}

// The Link navigator: Square opens a detail window only while fewer than two
// detail windows are in the list; a closed one stays there while its exit
// PAF 8 plays.
#[test]
fn link_square_waits_for_two_closing_details() {
    let mut flags = flags();
    // Slot 0 holds Link 3 (flags 1715.., eight bits).
    flags.set(1715, true);
    flags.set(1716, true);
    let mut link = LinkState::from_flags(&flags);
    for _ in 0..2 {
        let (_, sound) = link
            .run_input_with_sound(crate::pad::SQUARE, 0, 4, &mut flags)
            .unwrap();
        assert_eq!((link.detail_id, sound), (Some(3), vec![CampSound::Ok]));
        // Any press deletes the DInfo; it keeps exiting in the list.
        link.run_input_with_sound(crate::pad::CIRCLE, 0, 4, &mut flags)
            .unwrap();
        assert_eq!(link.detail_id, None);
    }
    assert_eq!(link.detail_windows(), 2);
    let (_, sound) = link
        .run_input_with_sound(crate::pad::SQUARE, 0, 4, &mut flags)
        .unwrap();
    assert_eq!((link.detail_id, sound), (None, vec![]));
    // Nine frames later both exits are done and Square opens again.
    link.tick_animation(9.0);
    assert_eq!(link.detail_windows(), 0);
    let (_, sound) = link
        .run_input_with_sound(crate::pad::SQUARE, 0, 4, &mut flags)
        .unwrap();
    assert_eq!((link.detail_id, sound), (Some(3), vec![CampSound::Ok]));
}

// The Link list: Square on a row opens that id's detail window, with no range
// test (an id above 10 opens one), and for id 0 warns before the push's OK.
// The Return point (userdata 11) only warns.
#[test]
fn link_list_square_warns_on_zero_and_opens_high_ids() {
    let mut flags = flags();
    let mut link = LinkState::from_flags(&flags);
    link.stage = LinkStage::List;
    link.list_rows = vec![0, 12];
    link.list_cursor = 0;
    let (_, sounds) = link
        .run_input_with_sound(crate::pad::SQUARE, 0, 4, &mut flags)
        .unwrap();
    assert_eq!(link.detail_id, None);
    assert_eq!(sounds, vec![CampSound::Warning, CampSound::Ok]);
    link.list_cursor = 1;
    let (_, sounds) = link
        .run_input_with_sound(crate::pad::SQUARE, 0, 4, &mut flags)
        .unwrap();
    assert_eq!((link.detail_id, sounds), (Some(12), vec![CampSound::Ok]));
    link.run_input_with_sound(crate::pad::CIRCLE, 0, 4, &mut flags)
        .unwrap();
    link.list_cursor = 2;
    let (_, sounds) = link
        .run_input_with_sound(crate::pad::SQUARE, 0, 4, &mut flags)
        .unwrap();
    assert_eq!((link.detail_id, sounds), (None, vec![CampSound::Warning]));
}

// The Link list returns any row id; the navigator opens the Rank window.
// Refreshing reads id 11's row past the ten Link rows (flags from 0xEF40,
// which read as 0), and writing the rank data writes nothing there.
#[test]
fn link_list_cross_on_a_high_id_opens_the_rank_window() {
    let mut flags = flags();
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 11);
    flags.set(UNLOCK_FIRST_FLAG + 11, true);
    let mut link = LinkState::new();
    press(&mut link, &mut flags, CROSS); // list
    assert_eq!(link.list_rows[0], 11);
    press(&mut link, &mut flags, CROSS); // row 0, id 11
    assert_eq!((link.stage, link.list_result), (LinkStage::ListResult, 11));
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Rank);
    assert_eq!(link.ranks, [0; 4]);
    assert_eq!(link.rank_cursor, 4);
    let before = flags.clone();
    press(&mut link, &mut flags, CROSS); // confirm
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Navi);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(11));
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 0);
    assert!(flags == before, "only the slot id was written");
    assert_eq!(read_ranks(&flags, 14), [0; 4]);
    assert_eq!(read_ranks(&flags, 0), [-1; 4]);
}

// The working PAFs queue behind the windows' entry: the navi gives up working
// (616) when the List opens and takes it back (614) when the List returns,
// which deletes the List into its exit; the rank window shows 620 once its
// entry ends. Deleting the page starts the exits; it closes when they end.
#[test]
fn link_working_pafs_queue_and_deleted_windows_exit() {
    let mut flags = flags();
    let mut link = LinkState::new();
    press(&mut link, &mut flags, CROSS); // the List, during the entry
    assert_eq!(link.navi_working_paf(), None);
    assert_eq!(link.rank_working_paf(), None);
    link.tick_animation(10.0);
    assert_eq!(link.navi_working_paf(), Some(NAVI_IDLE_PAF));
    assert_eq!(link.rank_working_paf(), Some(RANK_IDLE_PAF));
    press(&mut link, &mut flags, CIRCLE);
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.navi_working_paf(), Some(NAVI_WORKING_PAF));
    assert_eq!(link.list_exit_clock(), Some(0.0));
    link.tick_animation(9.0);
    assert_eq!(link.list_exit_clock(), None);
    link.delete_windows();
    assert_eq!(link.closing_clock(), Some(0.0));
    assert!(!link.closed());
    link.tick_animation(9.0);
    assert!(link.closed());
}

// Deleting the page mid-entry stops each entry where it stood; the exits play
// on from there.
#[test]
fn link_exits_start_from_the_entry_pose_they_cut() {
    let mut flags = flags();
    let mut link = LinkState::new();
    link.tick_animation(4.0);
    press(&mut link, &mut flags, CROSS); // the List opens
    link.tick_animation(3.0);
    let list_entry = link.child_clock();
    link.delete_windows();
    assert_eq!(link.list_exit_entry(), list_entry);
    link.tick_animation(5.0);
    assert_eq!(link.base_clock(), 7.0);
    assert_eq!(link.child_clock(), list_entry);
    assert_eq!(link.closing_clock(), Some(5.0));
}

// A rank row's select (600 for userdata 1) and deselect (608) PAFs queue in the
// rank window; once both have played out they cancel and leave the queue.
#[test]
fn link_rank_row_select_and_deselect_queue_then_cancel() {
    let mut flags = flags();
    let mut link = LinkState::new();
    link.tick_animation(10.0); // the entry and the init 620 have played
    link.stage = LinkStage::Rank;
    link.rank_cursor = 0;
    press(&mut link, &mut flags, CROSS);
    assert_eq!(link.rank_row_pafs(), vec![(600u16, 0.0f32)]);
    press(&mut link, &mut flags, CIRCLE); // deselect, behind the select
    assert_eq!(link.rank_row_pafs(), vec![(600u16, 0.0f32)]);
    link.tick_animation(7.0);
    assert_eq!(link.rank_row_pafs(), vec![(600u16, 7.0f32), (608, 0.0)]);
    link.tick_animation(7.0);
    assert!(link.rank_row_pafs().is_empty());
}

// Each replaced rank diagram plays its own four-frame exit: two refreshes a
// frame apart keep both exits, and deleting the page adds the current one.
#[test]
fn link_rank_diagram_exits_overlap_until_each_ends() {
    let mut flags = flags();
    write_bits(&mut flags, SLOT_FIRST_FLAG, 8, 1);
    write_bits(&mut flags, SLOT_FIRST_FLAG + 8, 8, 2);
    let mut link = LinkState::from_flags(&flags);
    link.tick_animation(10.0); // the entry and the init 620 have played
    assert_eq!(link.diagram_id, Some(1));
    let exits = |link: &LinkState| {
        link.diagram_exits()
            .iter()
            .map(|exit| (exit.id, exit.clock(), exit.entry()))
            .collect::<Vec<_>>()
    };
    link.run_input(0, UP, 4, &mut flags).unwrap(); // slot 1
    link.tick_animation(1.0);
    assert_eq!(link.diagram_id, Some(2));
    link.run_input(0, LEFT, 4, &mut flags).unwrap(); // back to slot 0
    link.tick_animation(1.0);
    assert_eq!(link.diagram_id, Some(1));
    assert_eq!(exits(&link), vec![(1, 2.0, 1.0), (2, 1.0, 2.0)]);
    link.delete_windows();
    assert_eq!(
        exits(&link),
        vec![(1, 2.0, 1.0), (2, 1.0, 2.0), (1, 0.0, 1.0)]
    );
    link.tick_animation(2.0);
    assert_eq!(exits(&link), vec![(2, 3.0, 2.0), (1, 2.0, 1.0)]);
    link.tick_animation(2.0);
    assert!(exits(&link).is_empty());
}
