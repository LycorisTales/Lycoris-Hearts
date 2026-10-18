use super::*;

#[test]
fn original_usa_cursor_ring_and_scroll_boundaries() {
    let mut child = CampItemsChild {
        tab: ItemTab::All,
        selected_row: 0,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Active,
    };
    assert!(!child.move_row(true, 1));
    assert!(!child.move_row(false, 1));
    for _ in 0..7 {
        assert!(child.move_row(true, 8));
    }
    assert_eq!(child.selected_row, 7);
    assert_eq!(child.visible_window(8), 0..8);
    assert!(child.move_row(true, 8));
    assert_eq!(child.selected_row, 0);
    assert!(child.move_row(false, 8));
    assert_eq!(child.selected_row, 7);
    child.selected_row = 0;
    for _ in 0..8 {
        assert!(child.move_row(true, 9));
    }
    assert_eq!(child.selected_row, 8);
    assert_eq!(child.visible_window(9), 1..9);
    assert!(child.move_row(true, 9));
    assert_eq!(child.selected_row, 0);
    assert_eq!(child.visible_window(9), 0..8);
    assert!(child.move_row(false, 9));
    assert_eq!(child.selected_row, 8);
    assert_eq!(child.visible_window(9), 1..9);
    child.selected_row = 8;
    child.first_visible_row = 1;
    assert!(child.select_tab(ItemTab::Consumables));
    assert_eq!(child.selected_row, 0);
    assert_eq!(child.first_visible_row, 0);
    child.selected_row = 8;
    child.first_visible_row = 1;
    assert!(child.select_bank(true));
    assert_eq!(child.selected_row, 0);
    assert_eq!(child.first_visible_row, 0);
    child.selected_row = 8;
    child.first_visible_row = 1;
    assert!(child.refresh_selection(7));
    assert_eq!(child.selected_row, 0);
    assert_eq!(child.visible_window(7), 0..7);
}

#[test]
fn usa_l2_r2_page_keeps_row_then_ends_then_wraps_on_fresh_press() {
    // OnScrollPageNext31D0B0 / OnScrollPagePrev31D3A0, page size 8.
    let mut child = CampItemsChild {
        tab: ItemTab::All,
        selected_row: 2,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Active,
    };
    let at = |c: &CampItemsChild| (c.first_visible_row, c.selected_row);
    assert!(child.page(true, 20, true));
    assert_eq!(at(&child), (8, 10));
    assert!(child.page(true, 20, true));
    assert_eq!(at(&child), (12, 14), "the last top is count-8");
    assert!(child.page(true, 20, true));
    assert_eq!(at(&child), (12, 19), "last page first moves to the end");
    assert!(!child.page(true, 20, false), "a held repeat never wraps");
    assert!(child.page(true, 20, true));
    assert_eq!(at(&child), (0, 0));
    assert!(child.page(false, 20, true));
    assert_eq!(at(&child), (12, 19), "PagePrev at row0 wraps to the end");
    assert!(child.page(false, 20, true));
    assert_eq!(at(&child), (4, 11));
    assert!(child.page(false, 20, true));
    assert_eq!(at(&child), (0, 7));
    assert!(child.page(false, 20, true));
    assert_eq!(at(&child), (0, 0));
    // A single page only moves the cursor to its ends.
    assert!(child.page(true, 5, true));
    assert_eq!(at(&child), (0, 4));
    assert!(!child.page(false, 0, true));
    child.phase = ItemsPhase::Returning;
    assert!(!child.page(false, 5, true));
}
