use super::*;

#[test]
fn base64_pads_every_remainder() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
}

#[test]
fn dispatch_follows_the_nibble_rules() {
    assert_eq!(dispatch_index(&[0x0e, 0x24]), Some(0x14));
    assert_eq!(dispatch_index(&[0x0f, 0x25]), Some(0x25));
    assert_eq!(dispatch_index(&[0x06, 0x10]), Some(0x06));
    assert_eq!(dispatch_index(&[0x0e]), Some(0x0e));
    assert_eq!(dispatch_index(&[]), None);
    assert_eq!(callback_name(0x25), "Sentence");
    assert_eq!(callback_name(0x2f), "Err");
}

#[test]
fn embedded_english_table_parses() -> io::Result<()> {
    let table = english_glyph_table()?;
    assert!(table.len() > 400);
    assert_eq!(table.get(1), Some(" "));
    assert_eq!(table.get(10), Some("\n"));
    assert_eq!(table.get(0), None);
    // Source-backed regeneration corrected old aliases and missing entries.
    assert_eq!(table.get(0x0041), Some("\u{a5}"));
    assert_eq!(table.get(0x00e6), Some("\u{3090}"));
    assert_eq!(table.get(0x00e7), Some("\u{3091}"));
    assert_eq!(table.get(0x003b), Some("="));
    assert_eq!(table.get(0x0044), Some("#"));
    assert_eq!(table.get(0x405e), Some("\u{2606}"));
    assert_eq!(table.get(0xc014), Some("[R1]"));
    assert_eq!(table.get(0xc01c), None); // Unused blank tile, not a yen sign.
    assert!(table.provenance().contains("GAME-VERIFIED"));
    Ok(())
}

#[test]
fn json_reader_rejects_malformed_documents() {
    assert!(GlyphTable::from_inventory_json("{").is_err());
    assert!(GlyphTable::from_inventory_json("{\"glyphs\":{}}").is_err());
    assert!(GlyphTable::from_inventory_json("{\"provenance\":\"p\"}").is_err());
    let good = GlyphTable::from_inventory_json(
        "{\"provenance\":\"p\",\"other\":[1,2,{\"a\":null}],\"glyphs\":{\"65\":\"\\u0041\"}}",
    );
    assert_eq!(
        good.ok().and_then(|t| t.get(65).map(str::to_owned)),
        Some("A".into())
    );
}
