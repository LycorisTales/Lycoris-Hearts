//! Native L2/R2 paging of CCampItemScrollWindow lists, separate from the
//! L1/R1 sort tabs.
//!
//! Two retail paths page a list (USA):
//! - a list that fits its window pages in its own OnPush, which reads the
//!   new-press word (Radi+54E) behind a `visible < count` guard;
//! - a list whose SetCursorPoints bound its ICampScroll
//!   (CCampCursor::SetScrollParam 31FDC0) pages from CCampCursor::Run
//!   31F1A0/31F238 on the repeat word (Radi+54C), so a held L2/R2 repeats.
//!
//! Both call OnScrollPagePrev 31D3A0 / OnScrollPageNext 31D0B0. In the bound
//! case the cursor first calls the window's OnPush with both words, so a
//! Cross or Circle pressed in the same frame acts first.
use super::window::WindowInput;
use crate::pad::{CIRCLE, CROSS, DOWN, L2, R2, UP};

/// CCampCursor::Run USA31EF60..31EF78: when any button in 0xFF0F is newly
/// pressed (Radi+0x54E), the new-press and the repeat word (Radi+0x54C) both
/// lose their directions for the Run; the buttons, L1/R1 and L2/R2 included,
/// stay.
#[must_use]
pub(crate) fn camp_cursor_words(pressed: u16, repeated: u16) -> (u16, u16) {
    let buttons = pressed & 0xff0f;
    if buttons == 0 {
        (pressed, repeated)
    } else {
        (buttons, repeated & 0xff0f)
    }
}

/// CCampCursor::Run USA31EF7C..31F000: the cursor's position (+0x468,
/// +0x46C), each `cvt.w.s` and taken as its low signed halfword, is off the
/// screen when x is outside +-0x140 (+-0x1AB with the 16:9 config bit,
/// `[Radi+0x164]` bit 1) or y outside +-0xF0.
#[must_use]
pub(crate) fn camp_cursor_offscreen(position: Option<[f32; 2]>, widescreen: bool) -> bool {
    let Some([x, y]) = position.and_then(crate::cursor_orbit::native_cursor_position) else {
        return false;
    };
    let limit: i16 = if widescreen { 0x1AB } else { 0x140 };
    x < -limit || x > limit || !(-0xF0..=0xF0).contains(&y)
}

/// CCampCursor::Run USA31EF60..31F010 for a cursor that is off the screen:
/// after the direction mask ([`camp_cursor_words`]), a new Cross is dropped
/// from both the new-press and the repeat word (31F008..31F010), so OnPush
/// never sees it. Other buttons pass.
#[must_use]
pub(crate) fn drop_offscreen_cross(pressed: u16, repeated: u16) -> (u16, u16) {
    if pressed & 0xff0f & CROSS == 0 {
        return (pressed, repeated);
    }
    let (pressed, repeated) = camp_cursor_words(pressed, repeated);
    (pressed & !CROSS, repeated & !CROSS)
}

/// The push a CCampCursor makes of the Run's real words, named as the port's
/// windows name it. CCampCursor::Run reads Radi+0x54C (USA31EF3C) and
/// Radi+0x54E (31EF4C) itself every Run and consumes nothing, so every open
/// window sees the same words. After the mask above it hands both words to
/// the stop window's OnPush (31F334..31F354), whose else-if chains test the
/// new-press Cross before Circle (CShopItemList::OnPush 2F86A0,
/// CPresentItemList::OnPush 39A490, CPartySelectList::OnPush 39F520/39F610,
/// CEvItemGet_MyItemList::OnPush 3961CC/396290); only a push that left the
/// cursor point alone then moves it, from the repeat word, Up (31F368) before
/// Down (31F3E8).
#[must_use]
pub(crate) fn camp_cursor_input(pressed: u16, repeated: u16) -> Option<WindowInput> {
    let (pressed, repeated) = camp_cursor_words(pressed, repeated);
    if pressed & CROSS != 0 {
        Some(WindowInput::Confirm)
    } else if pressed & CIRCLE != 0 {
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
/// window's own SetScrollParam test (most lists bind once they are longer
/// than their window: USA3A97E8, 38EC2C, 39AAC4, 2F90F8; the camp equipment
/// and Skills lists already at eight rows). A bound list pages on the repeat
/// word (CCampCursor::Run 31F1A0/31F238); an unbound one only on its OnPush's
/// new-press word. L2 is tested first in both. The cursor's Up/Down at a
/// scroll edge (31F050..31F198, [`scroll_edge`]) precedes this.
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

/// CCampCursor::Run 31F050/31F0F8: on a bound list, Up at the top point and
/// Down at the bottom point take the ICampScroll row scroll before L2/R2.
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

/// Whether this Run's page survives the list's OnPush. Every ported list
/// OnPush tests its other buttons before the fits guard and returns, so a
/// list that fits never pages after acting (`pushed`). A bound list pages
/// after OnPush (31F1D0..31F230) only while the cursor point is unchanged, the
/// cursor hold (+470) is clear and the window still works (+D8): `kept` is
/// false once OnPush stopped the window, held the cursor, or opened a child
/// whose SetCursorPoints cleared the points (ClearPoints 31FE50).
pub(crate) fn page_survives(bound: bool, pushed: bool, kept: bool) -> bool {
    !pushed || (bound && kept)
}

/// The viewer's PageUp/PageDown arrive as semantic tabs; on lists whose
/// OnPush tests no L1/R1 they stand for a fresh L2/R2 press.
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

/// CCampItemScrollWindow::OnScrollPagePrev 31D3A0 / OnScrollPageNext 31D0B0
/// on `count` rows shown `visible` at a time from `first`. A page keeps the
/// cursor's row; on the end page the cursor first reaches that page's end,
/// and only a fresh press (Radi+54E) wraps. `Some((first, cursor))` is the
/// native true, answered with the cursor sound (+14) even when a single row
/// stays put; `None` is false.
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
