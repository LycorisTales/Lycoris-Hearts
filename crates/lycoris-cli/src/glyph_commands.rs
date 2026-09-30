//! Local font evidence export. Native character codes and original pixels are
//! kept together so Unicode labels and picture-glyph aliases can be reviewed.

use lycoris_formats::{
    build,
    font::{self, Font, Limits},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use serde_json::json;
use std::{error::Error, fs::OpenOptions, io::Write, path::Path};

pub fn export(game_path: &Path, output: &Path) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = build::identify(source.as_ref())?;
    let font = Font::load(source.as_ref(), identity.build, &Limits::default())?;
    let mut glyphs = Vec::new();
    for (&(page, half), tiles) in font.pages() {
        let source_id = match (page, half) {
            (1, half @ 0..=1) => half,
            (0, 1) => font::GLYPH_SOURCE_FONT_MEMBER0,
            _ => continue,
        };
        for index in 0..tiles.tile_count() {
            let high = u16::try_from(index / font::GLYPHS_PER_FONT_PAGE)?;
            let low =
                u16::try_from(index % font::GLYPHS_PER_FONT_PAGE)? + font::RECORD_LOW_BYTE_MAX;
            if high > 0x3f {
                return Err("font index exceeds the glyph word's page bits".into());
            }
            let word = (u16::from(source_id) << 14) | (high << 8) | low;
            let tile = tiles.tile(index).ok_or("font tile is missing")?;
            let tile_hex: String = tile.iter().map(|byte| format!("{byte:02x}")).collect();
            glyphs.push(json!({
                "word": word,
                "page": page,
                "half": half,
                "index": index,
                "shift_jis_bytes": font.shift_jis_code(word).map(font::shift_jis_pair),
                "tile_hex": tile_hex,
            }));
        }
    }
    source.validate_revision(&revision)?;
    let document = json!({
        "schema": "lycoris.font-glyph-evidence.v1",
        "build": identity.build,
        "tile_format": "32x32, four-bit palette indices, low nibble first, row-major",
        "glyphs": glyphs,
    });
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    file.write_all(serde_json::to_string_pretty(&document)?.as_bytes())?;
    file.write_all(b"\n")?;
    println!("exported {} glyphs to {}", glyphs.len(), output.display());
    Ok(())
}
