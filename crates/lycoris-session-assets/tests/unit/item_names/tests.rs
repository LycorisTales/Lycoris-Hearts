use super::*;

#[test]
fn a_record_with_no_name_has_no_name_here_either() {
    let usa = item_layout(GameBuild::Usa);
    let record = [0u8; 42];
    assert_eq!(decode_name(&record, usa, None), None);
    // An unmapped glyph refuses the whole name rather than half-decoding.
    let table = GlyphTable::from_entries("test", [(0x41u16, "A".to_owned())]);
    let mut record = [0u8; 42];
    record[0] = 0x41;
    record[2] = 0xff;
    record[3] = 0x3f;
    assert_eq!(decode_name(&record, usa, Some(&table)), None);
    let mut only = [0u8; 42];
    only[0] = 0x41;
    assert_eq!(
        decode_name(&only, usa, Some(&table)),
        Some(Name::Text("A".to_owned()))
    );
}

#[test]
fn a_japanese_layout_keeps_the_words_rather_than_guessing_characters() {
    let mut record = [0u8; 32];
    record[0] = 0x11;
    record[1] = 0x40;
    let decoded = decode_name(&record, item_layout(GameBuild::Japan), None);
    assert_eq!(decoded, Some(Name::ShiftJis(vec![0x4011])));
    assert_eq!(decoded.as_ref().and_then(Name::text), None);
}
