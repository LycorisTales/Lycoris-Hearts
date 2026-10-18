use super::*;

#[test]
fn short_lists_reach_the_end_then_wrap_on_a_fresh_press() {
    assert_eq!(scroll_page(0, 2, 6, 10, true, true), Some((0, 5)));
    assert_eq!(scroll_page(0, 5, 6, 10, true, true), Some((0, 0)));
    assert_eq!(scroll_page(0, 5, 6, 10, true, false), None);
    assert_eq!(scroll_page(0, 2, 6, 10, false, true), Some((0, 0)));
    assert_eq!(scroll_page(0, 0, 6, 10, false, true), Some((0, 5)));
    assert_eq!(scroll_page(0, 0, 1, 10, false, true), Some((0, 0)));
    assert_eq!(scroll_page(0, 0, 0, 10, false, true), None);
}

#[test]
fn long_lists_page_by_the_window_keeping_the_row() {
    // 25 rows, ten visible: pages 0, 10, then the clamped end page 15.
    assert_eq!(scroll_page(0, 3, 25, 10, true, false), Some((10, 13)));
    assert_eq!(scroll_page(10, 13, 25, 10, true, false), Some((15, 18)));
    assert_eq!(scroll_page(15, 18, 25, 10, true, false), Some((15, 24)));
    assert_eq!(scroll_page(15, 24, 25, 10, true, false), None);
    assert_eq!(scroll_page(15, 24, 25, 10, true, true), Some((0, 0)));
    assert_eq!(scroll_page(15, 18, 25, 10, false, false), Some((5, 8)));
    assert_eq!(scroll_page(5, 8, 25, 10, false, false), Some((0, 3)));
    assert_eq!(scroll_page(0, 3, 25, 10, false, false), Some((0, 0)));
    assert_eq!(scroll_page(0, 0, 25, 10, false, false), None);
    assert_eq!(scroll_page(0, 0, 25, 10, false, true), Some((15, 24)));
}

#[test]
fn short_lists_take_fresh_shoulders_and_long_lists_the_repeat() {
    assert_eq!(shoulder_page_bound(false, 0, L2), None);
    assert_eq!(shoulder_page_bound(false, R2, R2), Some((true, true)));
    assert_eq!(shoulder_page_bound(true, 0, L2), Some((false, false)));
    assert_eq!(shoulder_page_bound(true, L2, L2 | R2), Some((false, true)));
    assert_eq!(
        shoulder_page_bound(true, 0x0c00, 0x0c00),
        None,
        "L1/R1 sort"
    );
}

#[test]
fn a_page_survives_on_push_only_on_a_bound_list_that_kept_the_cursor() {
    assert!(page_survives(false, false, true));
    assert!(page_survives(true, false, true));
    assert!(!page_survives(false, true, true), "fits guard after Cross");
    assert!(page_survives(true, true, true), "warning Cross, 31F1D0");
    assert!(!page_survives(true, true, false), "SetWorking(false)");
}

#[test]
fn edges_and_viewer_tabs() {
    assert!(scroll_edge(true, Some(WindowInput::Up), 0, 8));
    assert!(scroll_edge(true, Some(WindowInput::Down), 7, 8));
    assert!(!scroll_edge(true, Some(WindowInput::Down), 6, 8));
    assert!(!scroll_edge(false, Some(WindowInput::Up), 0, 8));
    assert_eq!(
        tab_as_page(Some(WindowInput::NextTab), (0x4000, 0)),
        (None, (0x4000 | R2, R2))
    );
    assert_eq!(
        tab_as_page(Some(WindowInput::Confirm), (0x4000, 0x4000)),
        (Some(WindowInput::Confirm), (0x4000, 0x4000))
    );
}
