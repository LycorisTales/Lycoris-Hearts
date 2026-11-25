//! L2/R2 paging of camp scroll-window lists, separate from the L1/R1 sort
//! tabs.
//!
//! Two paths page a list:
//! - a list that fits its window pages in its own push handler, which reads
//!   the new-press word behind a `visible < count` guard;
//! - a list whose cursor points bound a scroll pages from the camp cursor on
//!   the repeat word, so a held L2/R2 repeats.
//!
//! Both page the same way. In the bound case the cursor first calls the
//! window's push handler with both words, so a confirm or cancel pressed in the
//! same frame acts first.
use super::window::WindowInput;
use crate::pad::{DOWN, L2, R2, UP, cancel_button, confirm_button};

/// When any button in 0xFF0F is newly pressed, the new-press and the repeat
/// word both lose their directions for the Run; the buttons, L1/R1 and L2/R2
/// included, stay.
#[must_use]
pub(crate) fn camp_cursor_words(pressed: u16, repeated: u16) -> (u16, u16) {
    let buttons = pressed & 0xff0f;
    if buttons == 0 {
        (pressed, repeated)
    } else {
        (buttons, repeated & 0xff0f)
    }
}

/// The cursor's position, each lane `cvt.w.s` and taken as its low signed
/// halfword, is off the screen when x is outside +-0x140 (+-0x1AB with the
/// 16:9 config bit) or y outside +-0xF0.
#[must_use]
pub(crate) fn camp_cursor_offscreen(position: Option<[f32; 2]>, widescreen: bool) -> bool {
    let Some([x, y]) = position.and_then(crate::cursor_orbit::native_cursor_position) else {
        return false;
    };
    let limit: i16 = if widescreen { 0x1AB } else { 0x140 };
    x < -limit || x > limit || !(-0xF0..=0xF0).contains(&y)
}

/// For a cursor that is off the screen: after the direction mask
/// ([`camp_cursor_words`]), a new confirm is dropped from both the new-press
/// and the repeat word, so the push handler never sees it. Other buttons pass.
#[must_use]
pub(crate) fn drop_offscreen_confirm(pressed: u16, repeated: u16) -> (u16, u16) {
    if pressed & 0xff0f & confirm_button() == 0 {
        return (pressed, repeated);
    }
    let (pressed, repeated) = camp_cursor_words(pressed, repeated);
    (pressed & !confirm_button(), repeated & !confirm_button())
}

/// The push a camp cursor makes of the Run's real words, named as this
/// engine's windows name it. The cursor reads the repeat and new-press words
/// itself every Run and consumes nothing, so every open window sees the same
/// words. After the mask above it hands both words to the stop window's push
/// handler, whose else-if chains test the new-press confirm before cancel (the
/// shop, present, party select and item-get lists alike); only a push that
/// left the cursor point alone then moves it, from the repeat word, Up before
/// Down.
#[must_use]
pub(crate) fn camp_cursor_input(pressed: u16, repeated: u16) -> Option<WindowInput> {
    let (pressed, repeated) = camp_cursor_words(pressed, repeated);
    if pressed & confirm_button() != 0 {
        Some(WindowInput::Confirm)
    } else if pressed & cancel_button() != 0 {
        Some(WindowInput::Cancel)
    } else if repeated & UP != 0 {
        Some(WindowInput::Up)
    } else if repeated & DOWN != 0 {
        Some(WindowInput::Down)
    } else {
        None
    }
}

/// Which shoulder pages a list this Run, as `(next, fresh)`. `bound` is the
/// window's own scroll-binding test (most lists bind once they are longer
/// than their window; the camp equipment and Skills lists already at eight
/// rows). A bound list pages on the repeat word; an unbound one only on its
/// push handler's new-press word. L2 is tested first in both. The cursor's
/// Up/Down at a scroll edge ([`scroll_edge`]) precedes this.
pub(crate) fn shoulder_page_bound(
    bound: bool,
    pressed: u16,
    repeated: u16,
) -> Option<(bool, bool)> {
    let word = if bound { pressed | repeated } else { pressed };
    let next = if word & L2 != 0 {
        false
    } else if word & R2 != 0 {
        true
    } else {
        return None;
    };
    Some((next, pressed & if next { R2 } else { L2 } != 0))
}

/// On a bound list, Up at the top point and Down at the bottom point take the
/// bound row scroll before L2/R2.
pub(crate) fn scroll_edge(
    bound: bool,
    input: Option<WindowInput>,
    slot: usize,
    visible: usize,
) -> bool {
    bound
        && match input {
            Some(WindowInput::Up) => slot == 0,
            Some(WindowInput::Down) => slot + 1 == visible,
            _ => false,
        }
}

/// Whether this Run's page survives the list's push handler. Every list
/// handler tests its other buttons before the fits guard and returns, so a
/// list that fits never pages after acting (`pushed`). A bound list pages
/// after its handler only while the cursor point is unchanged, the cursor
/// hold is clear and the window still works: `kept` is false once the
/// handler stopped the window, held the cursor, or opened a child whose
/// cursor points cleared the points.
pub(crate) fn page_survives(bound: bool, pushed: bool, kept: bool) -> bool {
    !pushed || (bound && kept)
}

/// The viewer's PageUp/PageDown arrive as semantic tabs; on lists whose
/// push handler tests no L1/R1 they stand for a fresh L2/R2 press.
pub(crate) fn tab_as_page(
    input: Option<WindowInput>,
    (pressed, repeated): (u16, u16),
) -> (Option<WindowInput>, (u16, u16)) {
    let bit = match input {
        Some(WindowInput::PreviousTab) => L2,
        Some(WindowInput::NextTab) => R2,
        _ => return (input, (pressed, repeated)),
    };
    (None, (pressed | bit, repeated | bit))
}

/// Pages back or forward on `count` rows shown `visible` at a time from
/// `first`. A page keeps the cursor's row; on the end page the cursor first
/// reaches that page's end, and only a fresh press wraps. `Some((first,
/// cursor))` is a page taken, answered with the cursor sound even when a
/// single row stays put; `None` is no page.
pub(crate) fn scroll_page(
    first: usize,
    cursor: usize,
    count: usize,
    visible: usize,
    next: bool,
    fresh: bool,
) -> Option<(usize, usize)> {
    if count == 0 || visible == 0 {
        return None;
    }
    let last_first = count.saturating_sub(visible);
    let points = count.min(visible);
    let first = first.min(last_first);
    let point = cursor.saturating_sub(first).min(points - 1);
    if next {
        if first < last_first {
            let first = (first + visible).min(last_first);
            Some((first, first + point))
        } else if point + 1 == points {
            fresh.then_some((0, 0))
        } else {
            Some((first, count - 1))
        }
    } else if first > 0 {
        let first = first.saturating_sub(visible);
        Some((first, first + point))
    } else if point == 0 {
        fresh.then_some((last_first, count - 1))
    } else {
        Some((0, 0))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/list_navigation/tests.rs"]
mod tests;
