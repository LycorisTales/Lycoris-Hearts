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

/// CCampCursor::Run USA31EF60..31EF78: a new button drops both words'
/// directions; with none, the repeat word moves the cursor.
#[test]
fn camp_cursor_words_drop_directions_under_a_new_button() {
    use crate::pad::{L1, LEFT, TRIANGLE};
    assert_eq!(camp_cursor_words(DOWN, DOWN | LEFT), (DOWN, DOWN | LEFT));
    assert_eq!(
        camp_cursor_words(CROSS | DOWN, CROSS | DOWN),
        (CROSS, CROSS)
    );
    assert_eq!(camp_cursor_words(L1 | UP, L1 | UP | R2), (L1, L1 | R2));
    assert_eq!(
        camp_cursor_input(CROSS | DOWN, CROSS | DOWN),
        Some(WindowInput::Confirm)
    );
    assert_eq!(
        camp_cursor_input(CROSS | CIRCLE, 0),
        Some(WindowInput::Confirm)
    );
    assert_eq!(
        camp_cursor_input(CIRCLE | UP, UP),
        Some(WindowInput::Cancel)
    );
    assert_eq!(camp_cursor_input(TRIANGLE | UP, UP), None);
    assert_eq!(
        camp_cursor_input(0, DOWN),
        Some(WindowInput::Down),
        "a repeat pulse"
    );
    assert_eq!(camp_cursor_input(0, UP | DOWN), Some(WindowInput::Up));
    assert_eq!(
        camp_cursor_input(0, CROSS),
        None,
        "Cross acts on the new press only"
    );
}

/// CCampCursor::Run USA31EF7C..31F010: a cursor outside +-0x140 (+-0x1AB
/// with the 16:9 bit) by +-0xF0 loses a new Cross from both words.
#[test]
fn an_off_screen_cursor_drops_a_new_cross() {
    use crate::pad::{CIRCLE, CROSS, DOWN};
    assert!(!camp_cursor_offscreen(Some([320.0, -240.0]), false));
    assert!(camp_cursor_offscreen(Some([321.0, 0.0]), false));
    assert!(!camp_cursor_offscreen(Some([427.0, 0.0]), true));
    assert!(camp_cursor_offscreen(Some([-428.0, 0.0]), true));
    assert!(camp_cursor_offscreen(Some([0.0, 241.0]), true));
    assert!(!camp_cursor_offscreen(None, false));
    // The direction mask (31EF60) applies first; Cross then goes.
    assert_eq!(drop_offscreen_cross(CROSS | DOWN, CROSS | DOWN), (0, 0));
    assert_eq!(drop_offscreen_cross(CROSS | CIRCLE, CROSS), (CIRCLE, 0));
    // Without a new Cross the words pass untouched.
    assert_eq!(drop_offscreen_cross(DOWN, DOWN), (DOWN, DOWN));
}
