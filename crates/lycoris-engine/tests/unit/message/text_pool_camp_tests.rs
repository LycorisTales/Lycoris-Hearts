use super::*;

/// An id lookup answers an index's id while it holds one and otherwise the
/// bitmap's first free id; the cache clear (every update) frees the ids and
/// marks their cells stale but leaves the message slots, which only clearing
/// the message or the next message release.
#[test]
fn update_retakes_ids_and_clear_msg_cache_keeps_the_slots() {
    let mut pool = TextPool::new();
    let mut ids = CampMsgIds::camp();
    let mut window = CampWindowText::new(1);
    let id = window.get_msg_id(&mut ids, 0);
    assert_eq!(id, 1);
    assert_eq!(window.get_msg_id(&mut ids, 0), 1);
    assert_eq!(window.get_msg_id(&mut ids, 4), -1);
    window.set_words(0, id, Some(&[0x0130u16, 0x0131, 0][..]), &mut pool);
    assert_eq!(window.message(0).slot, 1);
    assert_eq!(pool.held_cells(), 2);

    window.clear_msg_cache(&mut ids, &mut pool);
    assert_eq!(window.ids, [-1; 4]);
    assert!(!ids.held(1));
    assert!(pool.slot_live(1));
    assert_eq!(pool.held_cells(), 0);

    // The next update takes id 1 again; the character name setter frees
    // slot 1 before writing, which takes it again.
    let id = window.get_msg_id(&mut ids, 0);
    assert_eq!(id, 1);
    window.set_words(0, id, Some(&[0x0130u16][..]), &mut pool);
    assert_eq!(window.message(0).slot, 1);
    assert_eq!(pool.live_slots(), 1);
}

/// Shift-JIS conversion: a two-byte code found in the font's tables is its
/// glyph word, 0x8140 and an unknown code are spaces, `\n\n` is one newline
/// and any other single byte writes nothing. Writing then looks up a cell
/// per glyph; the space takes a draw index.
#[test]
fn sjis_conversion_and_its_cells_follow_convet_string_from_sjis() {
    let bytes = [
        0x81, 0x48, 0x81, 0x40, 0x0A, 0x0A, 0x41, 0x82, 0x4F, 0x81, 0x48,
    ];
    let tokens = convert_sjis(&bytes, |code| (code == 0x4881).then_some(0x0130));
    assert_eq!(
        tokens,
        [
            SjisToken::Glyph(0x0130),
            SjisToken::Space,
            SjisToken::Newline,
            SjisToken::Space,
            SjisToken::Glyph(0x0130),
        ]
    );
    let mut pool = TextPool::new();
    let (slot, dropped) = pool.text_out_sjis(0xFA, 1, &tokens);
    assert_eq!(slot, 1);
    assert!(dropped.is_empty());
    assert_eq!(pool.held_cells(), 1);
}
