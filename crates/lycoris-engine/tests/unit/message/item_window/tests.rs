use super::*;

#[test]
fn the_row_is_centred_on_the_plate_and_ordered_icon_caption_name() {
    // The card's own numbers: PAF member 180 primitive 1 is 256 wide at
    // scale 1.85 and sits at x -792 before the entry slide.
    let layout = row_layout(-232, 473, 32, 96, 128);
    assert_eq!(layout.row_width, 32 + 96 + 128);
    // The pen is a running float truncated at each store: (473 - 256) /
    // 2 - 232 = -123.5, then +32 and +96. `cvt.w.s` rounds toward zero,
    // so the three answers are -123, -91 and 4 — not -123, -91, 5.
    assert_eq!(layout.icon_x, -123);
    assert_eq!(layout.caption_x, -91);
    assert_eq!(layout.name_x, 4);
    assert_eq!(layout.icon_dy, -4, "the icon is raised 4 units");
    // The row's own centre is the plate's centre, to the one unit the two
    // `cvt.w.s` truncations can differ by.
    let row_centre = layout.icon_x + layout.row_width / 2;
    assert!((row_centre - (-232 + 473 / 2)).abs() <= 1, "{row_centre}");
}

#[test]
fn japanese_reward_row_places_name_between_icon_and_caption() {
    let english = row_layout_for_build(lycoris_core::GameBuild::Usa, -200, 400, 32, 80, 120);
    let japanese = row_layout_for_build(lycoris_core::GameBuild::Japan, -200, 400, 32, 80, 120);
    assert_eq!(english.icon_x, japanese.icon_x);
    assert_eq!(english.row_width, japanese.row_width);
    assert_eq!(japanese.name_x, japanese.icon_x + 32);
    assert_eq!(japanese.caption_x, japanese.name_x + 120);
    assert_eq!(japanese.caption_x + 80, english.name_x + 120);
}
