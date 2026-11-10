use super::*;

/// CCharaFaceIcon::DrawFaceIcon 3168B0: the sheet's first call only starts
/// the face file's load (3168DC..3168FC); the next, which reads the load
/// status, compounds its face into entry 0 (GetEmptyIndex 316470), whose
/// colours reach the texture only with UpdateIcon (316320). An entry nobody
/// asked for since ResetUsedFlag (316430) is cleared by UpdateIcon, its texels
/// staying behind.
#[test]
fn the_first_draw_only_requests_the_file_and_update_icon_shows_the_rest() {
    let mut sheet = FaceIconSheet::EMPTY;
    sheet.init(0xC0, 0x40);
    assert_eq!(sheet.slots().len(), 6, "(0xC0 >> 6) * (0x40 >> 6) * 2");
    assert_eq!(sheet.draw(9, 1), 0);
    assert!(sheet.slots().iter().all(|slot| !slot.occupied));
    assert_eq!(sheet.draw(2, 1), 0);
    assert_eq!(sheet.draw(3, 1), 0);
    assert_eq!(
        (sheet.slots()[0].character, sheet.slots()[1].character),
        (2, 3)
    );
    assert_eq!(sheet.shown(0), None, "no UpdateIcon yet");
    sheet.update_icon();
    assert_eq!(
        (sheet.shown(0), sheet.shown(1)),
        (Some((2, 1)), Some((3, 1)))
    );
    assert_eq!(sheet.face_icon_info(9, 1), None, "the joiner never drew");

    sheet.reset_used_flag();
    assert_eq!(sheet.draw(3, 1), 0, "SearchFaceIconInfo: marked used");
    sheet.update_icon();
    assert!(!sheet.slots()[0].occupied, "2 was not asked for: cleared");
    assert_eq!(sheet.face_icon_info(2, 1), None);
    assert_eq!(sheet.shown(0), Some((2, 1)), "its texels and colours stay");
    assert_eq!(sheet.draw(4, 1), 0);
    assert_eq!(sheet.slots()[0].character, 4, "the cleared entry is reused");
    assert_eq!(sheet.shown(0), None, "4's texels under 2's colours");
}

/// A sheet with every entry occupied draws nothing (316ACC: GetEmptyIndex
/// answers the count, DrawFaceIcon answers 1), and SetFaceIcon 325830 with no
/// entry for the character leaves the sprite on its old cell (325984).
#[test]
fn a_full_sheet_draws_nothing_and_the_sprite_keeps_its_cell() {
    let mut sheet = FaceIconSheet::EMPTY;
    sheet.init(0x80, 0x40);
    assert_eq!(sheet.slots().len(), 4);
    sheet.draw(1, 1);
    for character in 2..6 {
        assert_eq!(sheet.draw(character, 1), 0);
    }
    let mut sprite = FaceSprite::default();
    sprite.set_face_icon(&mut sheet, 5, 1);
    assert_eq!(sprite.cell, Some(3));
    assert_eq!(sheet.draw(6, 1), 1, "every entry is occupied");
    sprite.set_face_icon(&mut sheet, 6, 1);
    assert_eq!(sprite.cell, Some(3), "no entry for 6");
    sheet.update_icon();
    assert_eq!(
        sprite.shown(&sheet),
        Some((5, 1)),
        "the card shows 5's face"
    );
    sprite.set_face_icon(&mut sheet, 0, 0);
    assert_eq!(sprite.cell, None, "character 0 hides the sprite (325864)");
}
