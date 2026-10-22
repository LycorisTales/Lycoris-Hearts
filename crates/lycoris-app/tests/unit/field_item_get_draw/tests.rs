use super::*;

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
