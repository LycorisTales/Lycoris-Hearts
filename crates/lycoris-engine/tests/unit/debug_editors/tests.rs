use super::*;

#[test]
fn native_hp_edits_keep_a_positive_hp_cap_alive_and_preserve_bonus() {
    let mut b = [0; 0x84];
    put_i32(&mut b, 0, 75);
    put_i32(&mut b, 4, 95);
    put_i32(&mut b, 8, 20);
    put_i32(&mut b, 12, 110);
    change_common(&mut b, 0, -1000);
    assert_eq!(i32_at(&b, 0), 1);
    change_common(&mut b, 0, 1000);
    assert_eq!(i32_at(&b, 0), 110);
    change_common(&mut b, 1, -1000);
    assert_eq!(i32_at(&b, 4), 0);
    assert_eq!(i32_at(&b, 8), 20);
    assert_eq!(i32_at(&b, 0), 20);
    put_i32(&mut b, 8, 0);
    change_common(&mut b, 1, -1);
    assert_eq!(i32_at(&b, 4), 1);
    assert_eq!(i32_at(&b, 0), 1);
    put_i32(&mut b, 12, 0);
    change_common(&mut b, 1, 1000);
    assert_eq!(i32_at(&b, 0), 0);
    assert_eq!(i32_at(&b, 4), 0);
}

#[test]
fn packed_personal_fields_keep_adjacent_bits_and_native_toggle_semantics() {
    let mut b = [0xa0; 0x84];
    b[0x10] = 0xa0;
    b[0x11] = 0xe1;
    b[0x25] = 47;
    change_common(&mut b, 8, 1000);
    assert_eq!(b[0x10], 0xa8);
    change_common(&mut b, 11, -1000);
    assert_eq!(b[0x10], 0xb8);
    change_common(&mut b, 14, 1000);
    assert_eq!(b[0x10], 0xb9);
    change_common(&mut b, 12, 1000);
    change_common(&mut b, 13, 1000);
    assert_eq!(b[0x11], 0xf5);
    change_common(&mut b, 7, 1000);
    assert_eq!(b[0x25], 47);
    assert_eq!(b[0x12], 0xa0);
}

#[test]
fn personal_money_word_and_emotion_limits_follow_native_signed_comparisons() {
    let mut b = [0; 0x84];
    put_i32(&mut b, 0x5c, 99_999_998);
    change_personal(&mut b, 16, 1000);
    assert_eq!(u32_at(&b, 0x5c), 99_999_999);
    put_i32(&mut b, 0x60, -1);
    change_personal(&mut b, 17, -1);
    assert_eq!(u32_at(&b, 0x60), 0);
    change_personal(&mut b, 25, -1000);
    change_personal(&mut b, 25, -1000);
    assert_eq!(i16_at(&b, 0x7a), -1000);
    change_personal(&mut b, 25, 1000);
    change_personal(&mut b, 25, 1000);
    change_personal(&mut b, 25, 1000);
    assert_eq!(i16_at(&b, 0x7a), 1000);
}

#[test]
fn native_enemy_walk_observes_variant_and_zero_sentinel_and_edits_two_bits() {
    let mut table = vec![0; 5 * ENEMY_PARAMETER_BYTES];
    for (row, id, variant) in [(1, 1001u16, 3u16), (2, 1001, 0), (3, 0, 0), (4, 1002, 0)] {
        let b = &mut table[row * ENEMY_PARAMETER_BYTES..(row + 1) * ENEMY_PARAMETER_BYTES];
        b[0x26..0x28].copy_from_slice(&id.to_le_bytes());
        b[0x10..0x12].copy_from_slice(&(variant << 4).to_le_bytes());
        b[0x50..0x54].copy_from_slice(&0xa5a5a5a5u32.to_le_bytes());
    }
    let mut state = DebugEditorState {
        source: Some(DebugEditorSource {
            enemy_parameters: table,
            personal_names: Vec::new(),
        }),
        ..Default::default()
    };
    let at = state.enemy_offset(1001, 0).unwrap();
    assert_eq!(at, 2 * ENEMY_PARAMETER_BYTES);
    assert_eq!(state.enemy_offset(1001, 3), Some(ENEMY_PARAMETER_BYTES));
    assert_eq!(state.enemy_offset(1002, 0), None);
    let b = &mut state.source.as_mut().unwrap().enemy_parameters[at..at + ENEMY_PARAMETER_BYTES];
    change_enemy(b, 18, 1000);
    assert_eq!(u32_at(b, 0x50), (0xa5a5a5a5 & !(3 << 6)) | (2 << 6));
    change_enemy(b, 25, 1000);
    assert_eq!(b[0x68], 100);
    let clone = state.clone();
    let mut before = Vec::new();
    let mut after = Vec::new();
    state.fold_digest(&mut |v| before.push(v));
    clone.fold_digest(&mut |v| after.push(v));
    assert_eq!(before, after);
}

#[test]
fn native_repeat_delays_the_whole_combination_then_repeats_each_run() {
    let mut repeat = EditorRepeat::default();
    assert_eq!(repeat.run(0x20, 0x20), 0x20);
    for _ in 0..20 {
        assert_eq!(repeat.run(0x20, 0), 0);
    }
    for _ in 0..3 {
        assert_eq!(repeat.run(0x20, 0), 0x20);
    }
    assert_eq!(repeat.run(0x820, 0x800), 0x800);
    for _ in 0..20 {
        assert_eq!(repeat.run(0x820, 0), 0);
    }
    assert_eq!(repeat.run(0x820, 0), 0x820);
    assert_eq!(repeat.run(0, 0), 0);
}

#[test]
fn event_scroll_clamps_without_wrapping_and_keeps_the_native_visible_row() {
    let mut editor = Editor::new(DebugEditorKind::EventFlags, 0, Vec::new());
    editor.move_event_row(-100, 12, 808);
    assert_eq!((editor.top, editor.selected), (0, 0));
    editor.move_event_row(100, 12, 808);
    assert_eq!((editor.top, editor.selected), (89, 11));
    for _ in 0..10 {
        editor.move_event_row(100, 12, 808);
    }
    assert_eq!((editor.top, editor.selected), (808, 11));
    editor.column = 9;
    assert_eq!(editor.event_flag_index(), 8199);
    editor.move_event_row(-10, 12, 808);
    assert_eq!((editor.top, editor.selected), (808, 1));
    editor.move_event_row(-10, 12, 808);
    assert_eq!((editor.top, editor.selected), (799, 0));
}

#[test]
fn event_value_number_format_preserves_native_signed_word_and_int_min_corner() {
    assert_eq!(event_sjis_digits(7, 3), [0x4f82, 0x4f82, 0x5682]);
    assert_eq!(event_value_sjis(0), [0x4f82]);
    assert_eq!(event_value_sjis(u32::MAX), [0x7c81, 0x5082]);
    assert_eq!(event_value_sjis(i32::MIN as u32), [0x7c81, 0x4f82]);
    assert_eq!(event_value_sjis(1000), [0x5082, 0x4f82, 0x4f82, 0x4f82]);
    let words = |number: &str| {
        number
            .bytes()
            .map(|digit| u16::from_le_bytes([0x82, 0x4f + digit - b'0']))
            .collect::<Vec<_>>()
    };
    assert_eq!(event_value_sjis(1_410_065_407), words("1410065407"));
    assert_eq!(event_value_sjis(1_410_065_408), words("111410065408"));
    assert_eq!(event_value_sjis(i32::MAX as u32), words("112147483647"));
    let mut negative_maximum = vec![0x7c81];
    negative_maximum.extend(words("112147483647"));
    assert_eq!(event_value_sjis((-i32::MAX) as u32), negative_maximum);
}
