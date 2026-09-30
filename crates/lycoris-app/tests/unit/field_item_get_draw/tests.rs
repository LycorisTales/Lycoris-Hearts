use super::*;

#[test]
fn item_row_keeps_the_phrase_centered_in_each_language() {
    // Unequal widths catch a swapped anchor that still centers one run.
    let english = item_get_row_positions(GameBuild::Usa, -170, 340, 74, 121);
    let japanese = item_get_row_positions(GameBuild::Japan, -170, 340, 74, 121);
    assert_eq!(english, [-98, -24]);
    assert_eq!(japanese, [23, -98]);
    assert_eq!(english[0] + 74, english[1]);
    assert_eq!(japanese[1] + 121, japanese[0]);
    assert_eq!(english[0], japanese[1]);
    assert_eq!(english[1] + 121, japanese[0] + 74);
}

#[test]
fn currency_caption_follows_the_complete_japanese_number_field() {
    let digit_pitch = 12;
    let full_field = digit_pitch * 8;
    let marker = 16;
    let [caption, number] =
        item_get_row_positions(GameBuild::Japan, -192, 384, 87, full_field + marker);
    assert_eq!(caption, number + full_field + marker);
    assert!((number + caption + 87).abs() <= 1);
}
