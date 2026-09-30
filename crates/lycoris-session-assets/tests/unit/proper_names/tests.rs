use super::*;
use lycoris_formats::{rmf::english_glyph_table, source::open_source};
use std::path::PathBuf;

#[test]
fn usa_source_supplies_raw_character_and_item_glyphs() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .filter(|path| path.exists())
    else {
        return Ok(());
    };
    let source = open_source(&path, 512 * 1024 * 1024)?;
    let names = ProperNames::load(source.as_ref(), GameBuild::Usa)?;
    let glyphs = english_glyph_table()?;
    let decode = |words: Vec<u16>| -> String {
        words
            .iter()
            .map(|word| glyphs.get(*word).unwrap_or("?"))
            .collect()
    };
    assert_eq!(decode(names.words(0, 1).unwrap()), "Jack");
    assert_eq!(decode(names.words(2, 81).unwrap()), "Iron Edge");
    assert_eq!(names.words(1, 81), None);
    Ok(())
}
