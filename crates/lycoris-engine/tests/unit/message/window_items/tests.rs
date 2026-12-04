use super::*;

#[test]
fn items_cursor_ring_and_scroll_boundaries() {
    let mut child = CampItemsChild {
        tab: ItemTab::All,
        selected_row: 0,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Active,
        hand: Default::default(),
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
