use lycoris_core::GameBuild;
use lycoris_formats::{
    build,
    font::{self, Font, Limits},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use serde_json::{Value, json};
use std::{error::Error, fs::OpenOptions, io::Write, path::Path};

fn open(game_path: &Path) -> Result<(Value, GameBuild, Font), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = build::identify(source.as_ref())?;
    if font::clut_offset(identity.build).is_none() {
        return Err(format!(
            "no font constants are recorded for build {:?} ({}); refusing to guess",
            identity.build, identity.product_code
        )
        .into());
    }
    let font = Font::load(source.as_ref(), identity.build, &Limits::default())?;
    source.validate_revision(&revision)?;
    Ok((serde_json::to_value(&identity)?, identity.build, font))
}

// ------------------------------------------------------------ font-inspect --

pub fn inspect(game_path: &Path, output: &Path, png: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let (identity, _, font) = open(game_path)?;
    let document = json!({
        "format": "Basic font (disc file 26)",
        "identity": identity,
        "font": font.summary(),
        "notes": [
            "Alpha is the GS scale: 0x80 is opaque and bytes above it are over-bright.",
            "Sources 2 and 3 are tiles with no character code anywhere on the disc.",
            "Page 0 half 0 is empty here: attach font never writes it, and it is the slot rmf start installs a message file's own tile block into.",
        ],
    });
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|error| format!("refusing to write {}: {error}", output.display()))?;
    file.write_all(serde_json::to_string_pretty(&document)?.as_bytes())?;
    file.write_all(b"\n")?;
    let png_note = png.map(|dir| {
        format!(
            "skipped: {} not written — PNG tile-sheet export is not implemented, \
             and no image dependency is introduced for a research export",
            dir.display()
        )
    });
    println!(
        "{}",
        json!({
            "output": output.display().to_string(),
            "pages": font.page_count(),
            "tiles": font.pages().map(|(_, page)| page.tile_count()).sum::<usize>(),
            "png": png_note,
        })
    );
    Ok(())
}

// -------------------------------------------------------------- font-check --

/// One reported problem. The count is always exact even when rows are capped.
const FAILURE_ROWS: usize = 200;

#[derive(Default)]
struct Report {
    failure_count: usize,
    failures: Vec<Value>,
}
impl Report {
    fn fail(&mut self, subject: &str, detail: String) {
        self.failure_count += 1;
        if self.failures.len() < FAILURE_ROWS {
            self.failures
                .push(json!({ "subject": subject, "detail": detail }));
        }
    }
}

pub fn check(game_path: &Path) -> Result<(), Box<dyn Error>> {
    let (identity, build, font) = open(game_path)?;
    let mut report = Report::default();
    let summary = font.summary();

    for slot in &summary.container.slots {
        if let Some(error) = &slot.error {
            report.fail(&format!("member {}", slot.slot), error.clone());
        }
    }
    for &member in font.unknown_members() {
        report.fail(
            &format!("member {member}"),
            "present in the font file but not named by AttachFont".to_owned(),
        );
    }

    // Tile pages: whole tiles only, and a spacing table the same length as the
    // page it measures. The Japanese release has no spacing tables at all.
    let mut tiles = 0usize;
    for page in &summary.pages {
        tiles += page.tiles;
        if page.trailing_bytes != 0 {
            report.fail(
                &format!("page {} half {}", page.page, page.half),
                format!(
                    "{} bytes past the last whole 512-byte tile",
                    page.trailing_bytes
                ),
            );
        }
        if page.tiles == 0 {
            report.fail(
                &format!("page {} half {}", page.page, page.half),
                "attached but holds no tiles".to_owned(),
            );
        }
        if page.spacing_matches_tiles == Some(false) {
            report.fail(
                &format!("page {} half {}", page.page, page.half),
                format!(
                    "{:?} spacing entries against {} tiles",
                    page.spacing_entries, page.tiles
                ),
            );
        }
        if font::has_spacing_tables(build)
            && page.page == font::DIALOGUE_FONT_PAGE
            && page.spacing_entries.is_none()
        {
            report.fail(
                &format!("page {} half {}", page.page, page.half),
                "the dialogue page has no spacing table on a build whose put text reads one"
                    .to_owned(),
            );
        }
        if page
            .sjis_entries
            .is_some_and(|entries| entries != page.tiles)
        {
            report.fail(
                &format!("page {} half {}", page.page, page.half),
                format!(
                    "Shift-JIS table has {:?} entries against {} tiles",
                    page.sjis_entries, page.tiles
                ),
            );
        }
    }

    match summary.clut.as_ref() {
        None => report.fail("clut", "no CLUT was attached".to_owned()),
        Some(clut) => {
            if clut.entries != font::CLUT_ENTRIES || clut.stored_words.len() != font::CLUT_ENTRIES {
                report.fail(
                    "clut",
                    format!("{} stored words, expected 64", clut.stored_words.len()),
                );
            }
            if !clut.signature_matches_engine_table {
                report.fail(
                    "clut",
                    format!(
                        "the 64 words at disc file 2 +{:?} are not text message's table",
                        clut.offset
                    ),
                );
            }
            for (index, bank) in clut.banks.iter().enumerate() {
                if bank.len() != font::BANK_ENTRIES {
                    report.fail(
                        &format!("clut bank {index}"),
                        format!("{} entries, expected 16", bank.len()),
                    );
                }
            }
        }
    }

    // Glyph routing, over the ids each attached page actually covers: the id a
    // page/half/index round-trips through must land on that same tile.
    let mut routed = 0usize;
    for (&(page, half), tiles) in font.pages() {
        if half > 1 {
            continue;
        }
        for index in 0..tiles.tile_count() {
            let Some(word) = glyph_id(half, index) else {
                report.fail(
                    &format!("page {page} half {half}"),
                    format!("tile {index} has no representable glyph id"),
                );
                continue;
            };
            match font.resolve(word, page) {
                Some(slot) if slot.page == page && slot.half == half && slot.index == index => {
                    routed += 1;
                }
                other => report.fail(
                    &format!("page {page} half {half}"),
                    format!("tile {index} routed to {other:?} for word {word:#06x}"),
                ),
            }
        }
    }

    let document = json!({
        "identity": identity,
        "font": summary,
        "statistics": {
            "pages": font.page_count(),
            "tiles": tiles,
            "glyph_ids_routed": routed,
            "fixed_pitch": font.fixed_pitch(),
        },
        "failure_count": report.failure_count,
        "failure_detail": report.failures,
    });
    println!("{}", serde_json::to_string_pretty(&document)?);
    if report.failure_count != 0 {
        return Err("font check found failures; see the JSON report".into());
    }
    Ok(())
}

fn glyph_id(half: u8, index: usize) -> Option<u16> {
    let low = u16::try_from(index % font::GLYPHS_PER_FONT_PAGE).ok()? + font::RECORD_LOW_BYTE_MAX;
    let high = u16::try_from(index / font::GLYPHS_PER_FONT_PAGE).ok()?;
    if low > 0xFF || high > 0x3F {
        return None;
    }
    Some((u16::from(half) << 14) | (high << 8) | low)
}
