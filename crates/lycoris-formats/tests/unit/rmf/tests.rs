use super::*;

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
