use super::*;

#[test]
fn title_reset_waits_for_the_exact_old_picture_and_actual_paint() {
    assert!(reset_picture_accepted(
        7,
        7,
        900,
        900,
        Some(900),
        false,
        false,
        false
    ));
    for (epoch, completed, upload, paint, preparation, first) in [
        (8, 900, Some(900), false, false, false),
        (7, 901, Some(900), false, false, false),
        (7, 900, Some(899), false, false, false),
        (7, 900, None, false, false, false),
        (7, 900, Some(900), true, false, false),
        (7, 900, Some(900), false, true, false),
        (7, 900, Some(900), false, false, true),
    ] {
        assert!(!reset_picture_accepted(
            epoch,
            7,
            completed,
            900,
            upload,
            paint,
            preparation,
            first
        ));
    }
}
