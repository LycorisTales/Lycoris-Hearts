//! Native Mission/Training shoulder admission, separate from party sort tabs.

pub(super) fn shoulder_cursor(
    cursor: usize,
    count: usize,
    visible: usize,
    next: bool,
) -> Option<usize> {
    if count == 0 || count > visible {
        return None;
    }
    let last = count - 1;
    Some(if next {
        if cursor == last { 0 } else { last }
    } else if cursor == 0 {
        last
    } else {
        0
    })
}

#[cfg(test)]
#[path = "../../tests/unit/message/list_navigation/tests.rs"]
mod tests;
