use lycoris_core::GameBuild;
use lycoris_formats::{
    build,
    fis::AlphaScale,
    font::{
        self, Clut, Font, GlyphSlot, Limits, TileOrigin, TilePage, default_advance, glyph_box,
        glyph_font_index, glyph_page_slot, glyph_source, message_local_block,
    },
    kods::Kods,
    rmf::{self, GlyphTable, Options, PacketEnd, Rmf, TableBase, Token},
    slz,
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use std::{io, path::PathBuf};

// ------------------------------------------------------------- fixture kit --

/// A `Kods` archive with 4-byte offsets, shift 0 and no second table, holding
/// `members` at ascending slots. Everything the font reader treats as a header
/// word comes back out of this.
fn kods_archive(slot_count: usize, members: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let control = (slot_count as u32) & 0xffff;
    let mut out = Vec::from(*b"Kods");
    out.extend_from_slice(&control.to_le_bytes());
    let table = vec![0xffff_ffffu32; slot_count];
    let payload_offset = 8 + slot_count * 4;
    let mut table = table;
    let mut payload = Vec::new();
    for (slot, bytes) in members {
        if let Some(entry) = table.get_mut(*slot) {
            *entry = payload.len() as u32;
        }
        payload.extend_from_slice(bytes);
    }
    for entry in &table {
        out.extend_from_slice(&entry.to_le_bytes());
    }
    assert_eq!(out.len(), payload_offset);
    out.extend_from_slice(&payload);
    out
}

/// One 32x32 4bpp tile whose texel `(x, y)` has index `f(x, y) & 0xF`.
fn tile(f: impl Fn(usize, usize) -> usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(font::TILE_BYTES);
    for y in 0..font::TILE_HEIGHT {
        for x in (0..font::TILE_WIDTH).step_by(2) {
            let low = (f(x, y) & 0xF) as u8;
            let high = (f(x + 1, y) & 0xF) as u8;
            out.push(low | (high << 4));
        }
    }
    out
}

fn signature_words() -> [u32; font::CLUT_ENTRIES] {
    let mut words = [0u32; font::CLUT_ENTRIES];
    for (index, word) in words.iter_mut().enumerate() {
        *word = 0x0100_0000 | index as u32;
    }
    words[0] = 0x0000_0000;
    words[1] = 0x0014_1D2C;
    words[31] = 0x80FF_FFFF;
    words
}

fn synthetic_font_file() -> Vec<u8> {
    let mut half0 = Vec::new();
    half0.extend_from_slice(&tile(|x, y| x + y));
    half0.extend_from_slice(&tile(|_, _| 0));
    kods_archive(
        24,
        &[
            (0, tile(|x, _| x)),
            (2, half0),
            (3, tile(|_, y| y)),
            (7, b"unnamed member".to_vec()),
            // Shift-JIS pairs `81 41` and `81 42`, stored little-endian as the
            // engine's own comparison value.
            (10, vec![0x81, 0x41, 0x81, 0x42]),
            (11, vec![0x88, 0x9F]),
            (22, vec![24, 26]),
            (23, vec![10]),
        ],
    )
}

fn usa_font() -> io::Result<Font> {
    Font::parse(&synthetic_font_file(), GameBuild::Usa, &Limits::default())
}

// ------------------------------------------------------ tiles and geometry --

#[test]
fn a_tile_is_thirty_two_squared_at_four_bits_low_nibble_first() -> io::Result<()> {
    assert_eq!(font::TILE_BYTES, 512);
    assert_eq!(font::TILE_TEXELS, 1024);
    let mut block = tile(|x, y| x + y);
    block.extend_from_slice(&tile(|_, _| 0));
    // Four bytes past the last whole tile: preserved, never rounded away.
    block.extend_from_slice(&[1, 2, 3, 4]);
    let page = TilePage::new(1, 0, TileOrigin::FontMember(2), &block, &Limits::default())?;
    assert_eq!(page.tile_count(), 2);
    assert_eq!(page.trailing(), &[1, 2, 3, 4]);
    assert_eq!(page.tile(0).map(<[u8]>::len), Some(font::TILE_BYTES));
    assert!(page.tile(2).is_none());

    let indices = page
        .indices(0)
        .ok_or_else(|| io::Error::other("no tile 0"))?;
    assert_eq!(indices.len(), font::TILE_TEXELS);
    // Low nibble is the even (left) texel of its byte.
    assert_eq!(indices.first(), Some(&0));
    assert_eq!(indices.get(1), Some(&1));
    assert_eq!(indices.get(font::TILE_WIDTH + 1), Some(&2));
    assert_eq!(
        indices.get(31 * font::TILE_WIDTH + 31),
        Some(&((31 + 31) & 0xF))
    );
    // Index 0 is the transparent entry of the dialogue bank, so it is not ink.
    assert_eq!(page.inked_texels(1), Some(0));
    assert_eq!(page.inked_texels(0), Some(960));
    assert_eq!(page.inked_texels(9), None);
    Ok(())
}

#[test]
fn the_glyph_box_and_the_no_table_advance_follow_the_dimensions() {
    // 22x44 in the 2005 builds, 28x32 in the Japanese one.
    assert_eq!(glyph_box([0x0B33, 0x1666]), [22, 44]);
    assert_eq!(glyph_box([0x0E66, 0x1000]), [28, 32]);
    assert_eq!(default_advance(0x0B33), 22);
    assert_eq!(default_advance(0x0E66), 28);
    assert_eq!(
        font::dialogue_dimensions(GameBuild::Usa),
        Some([0x0B33, 0x1666])
    );
    assert_eq!(
        font::dialogue_dimensions(GameBuild::Japan),
        Some([0x0E66, 0x1000])
    );
    assert_eq!(font::dialogue_dimensions(GameBuild::Unknown), None);
}

// ---------------------------------------------------------------- routing --

#[test]
fn glyph_routing_covers_every_source_and_refuses_control_words() {
    assert_eq!(glyph_source(0x0010), 0);
    assert_eq!(glyph_source(0x4010), 1);
    assert_eq!(glyph_source(0x8010), 2);
    assert_eq!(glyph_source(0xC010), 3);

    // (low - 0x10) + 240 * (high & 0x3F); the top two bits never reach it.
    assert_eq!(glyph_font_index(0x0010), Some(0));
    assert_eq!(glyph_font_index(0x00FF), Some(0xEF));
    assert_eq!(glyph_font_index(0x0110), Some(240));
    assert_eq!(glyph_font_index(0xC110), Some(240));
    assert_eq!(glyph_font_index(0x3F10), Some(63 * 240));
    // A word whose low byte is below 0x10 is a control record, not a glyph.
    for word in [0x0000u16, 0x0001, 0x000A, 0x000F, 0x800F] {
        assert_eq!(glyph_font_index(word), None);
        assert_eq!(glyph_page_slot(word, 1), None);
    }

    // Sources 0 and 1 follow mes+0x0C; 2 and 3 are forced to font page 0.
    let slot = |word, page| glyph_page_slot(word, page);
    assert_eq!(
        slot(0x0111, 1),
        Some(GlyphSlot {
            source: 0,
            page: 1,
            half: 0,
            index: 241
        })
    );
    assert_eq!(
        slot(0x4010, 2),
        Some(GlyphSlot {
            source: 1,
            page: 2,
            half: 1,
            index: 0
        })
    );
    assert_eq!(
        slot(0x8010, 1),
        Some(GlyphSlot {
            source: 2,
            page: 0,
            half: 0,
            index: 0
        })
    );
    assert_eq!(
        slot(0xC012, 2),
        Some(GlyphSlot {
            source: 3,
            page: 0,
            half: 1,
            index: 2
        })
    );
    // The forced page is independent of the attached page, both directions.
    assert_eq!(slot(0x8010, 0), slot(0x8010, 2));
}

#[test]
fn the_font_only_answers_for_pages_it_holds() -> io::Result<()> {
    let font = usa_font()?;
    assert_eq!(font.page_count(), 3);
    assert!(font.glyph_tile(0x0010, 1).is_some());
    // Page 1 half 0 holds two tiles; the third id is simply absent.
    assert!(font.glyph_tile(0x0012, 1).is_none());
    // Page 2 was never attached, and a missing page is not substituted.
    assert!(font.glyph_tile(0x0010, 2).is_none());
    // Source 3 is font member 0, page 0 half 1, which this file does hold.
    assert!(font.glyph_tile(0xC010, 1).is_some());

    assert!(font.glyph_tile(0x8010, 1).is_none());
    assert_eq!(
        font.resolve(0x8010, 1).map(|slot| (slot.page, slot.half)),
        Some((0, 0))
    );
    Ok(())
}

#[test]
fn the_clut_is_sixty_four_words_unswizzled_into_four_banks() -> io::Result<()> {
    let words = signature_words();
    let clut = Clut::from_words(words);
    assert!(clut.is_engine_text_clut());
    assert_eq!(clut.raw_words().len(), font::CLUT_ENTRIES);
    assert_eq!(clut.raw_word(1), Some(0x0014_1D2C));
    assert_eq!(clut.raw_word(font::CLUT_ENTRIES), None);

    for base in [0usize, 32] {
        for i in 0..8 {
            assert_eq!(
                clut.entry((base + 8 + i) / 16, (base + 8 + i) % 16),
                Some(rgba(words[base + 16 + i]))
            );
            assert_eq!(
                clut.entry((base + 16 + i) / 16, (base + 16 + i) % 16),
                Some(rgba(words[base + 8 + i]))
            );
        }
        // Entries outside the swapped window keep their stored position.
        assert_eq!(clut.entry(base / 16, 0), Some(rgba(words[base])));
        assert_eq!(
            clut.entry((base + 24) / 16, (base + 24) % 16),
            Some(rgba(words[base + 24]))
        );
    }
    for bank in 0..font::CLUT_BANKS {
        assert_eq!(clut.bank(bank).map(<[[u8; 4]]>::len), Some(16));
    }
    assert!(clut.bank(font::CLUT_BANKS).is_none());
    assert!(clut.entry(0, font::BANK_ENTRIES).is_none());

    // A table read anywhere else is refused rather than used silently.
    let mut altered = words;
    altered[1] = 0;
    assert!(!Clut::from_words(altered).is_engine_text_clut());
    Ok(())
}

fn rgba(word: u32) -> [u8; 4] {
    [
        (word & 0xFF) as u8,
        ((word >> 8) & 0xFF) as u8,
        ((word >> 16) & 0xFF) as u8,
        ((word >> 24) & 0xFF) as u8,
    ]
}

#[test]
fn a_clut_offset_outside_the_file_is_refused_not_padded() {
    let mut image = vec![0u8; 512];
    for (index, chunk) in image.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *chunk = (index as u32).to_le_bytes();
    }
    assert!(Clut::parse(&image, 0).is_ok());
    // One byte short of the 256 the table needs.
    assert!(Clut::parse(&image, image.len() - 255).is_err());
    assert!(Clut::parse(&image, image.len()).is_err());
    assert!(Clut::parse(&image, usize::MAX).is_err());
    assert!(Clut::parse(&[], 0).is_err());
    // The build with no recorded offset never gets a guessed one.
    assert_eq!(font::clut_offset(GameBuild::Unknown), None);
    assert_eq!(font::clut_offset(GameBuild::Usa), Some(0x001A_D750));
    assert_eq!(font::clut_offset(GameBuild::Japan), Some(0x001A_D4D0));
    assert_eq!(font::ui_page0_offset(GameBuild::Usa), Some(0x0018_BF00));
    assert_eq!(font::ui_page0_offset(GameBuild::Japan), Some(0x0018_BC80));
}

#[test]
fn colour_is_applied_explicitly_and_the_alpha_scale_is_stated() -> io::Result<()> {
    let mut words = [0u32; font::CLUT_ENTRIES];
    // Bank 1 after unswizzling is stored words 8..15 then 24..31.
    for (position, index) in (8..16).chain(24..32).enumerate() {
        words[index] = 0x4000_0000 | (position as u32);
    }
    let font = usa_font()?.with_clut(Clut::from_words(words), None);
    let gs = font.glyph_image(0x0010, 1, font::DIALOGUE_BANK, AlphaScale::GsStored)?;
    assert_eq!(gs.dimensions, [32, 32]);
    assert_eq!(gs.pixels.len(), font::TILE_TEXELS);
    assert_eq!(gs.alpha, AlphaScale::GsStored);
    assert_eq!(gs.pixels.first(), Some(&[0, 0, 0, 0x40]));
    assert_eq!(gs.pixels.get(1), Some(&[1, 0, 0, 0x40]));
    // Host expansion is a deliberate caller step, and it saturates.
    let host = font.glyph_image(0x0010, 1, font::DIALOGUE_BANK, AlphaScale::Host8Bit)?;
    assert_eq!(host.alpha, AlphaScale::Host8Bit);
    assert_eq!(host.pixels.first(), Some(&[0, 0, 0, 0x80]));

    assert!(
        usa_font()?
            .glyph_image(0x0010, 1, 1, AlphaScale::GsStored)
            .is_err()
    );
    assert!(
        font.glyph_image(0x0010, 1, font::CLUT_BANKS, AlphaScale::GsStored)
            .is_err()
    );
    assert!(
        font.glyph_image(0x0000, 1, 1, AlphaScale::GsStored)
            .is_err()
    );
    assert!(
        font.glyph_image(0x8010, 1, 1, AlphaScale::GsStored)
            .is_err()
    );
    Ok(())
}

// ---------------------------------------------------- header preservation --

#[test]
fn every_header_word_and_every_slot_survives_the_read() -> io::Result<()> {
    let file = synthetic_font_file();
    let font = Font::parse(&file, GameBuild::Usa, &Limits::default())?;
    let container = font.container();
    assert_eq!(container.magic, "Kods");
    assert_eq!(container.control_word, 24);
    assert_eq!(container.slot_count, 24);
    assert_eq!(container.table_width, 4);
    assert_eq!(container.table_shift, 0);
    assert!(!container.has_second_table);
    assert_eq!(container.file_bytes, file.len());
    // One record per slot, absent slots included, each carrying its raw word.
    assert_eq!(container.slots.len(), 24);
    let absent = Kods::parse(&file, 0)?.raw(1, false)?;
    assert_eq!(absent, 0xffff_ffff);
    let slot = |index: usize| container.slots.get(index);
    assert_eq!(slot(1).and_then(|s| s.offset), None);
    assert_eq!(slot(1).map(|s| s.raw), Some(0xffff_ffff));
    assert_eq!(slot(2).and_then(|s| s.decoded_bytes), Some(1024));
    assert_eq!(
        slot(2).map(|s| s.role.as_str()),
        Some("tiles page 1 half 0")
    );
    assert_eq!(
        slot(22).map(|s| s.role.as_str()),
        Some("spacing page 1 half 0")
    );
    assert_eq!(
        slot(10).map(|s| s.role.as_str()),
        Some("shift-jis code table half 0")
    );

    assert_eq!(slot(7).map(|s| s.role.as_str()), Some("unknown"));
    assert_eq!(font.unknown_members(), &[7]);
    assert_eq!(slot(7).and_then(|s| s.decoded_bytes), Some(14));
    Ok(())
}

#[test]
fn the_build_selects_the_advance_model_and_the_spacing_members() -> io::Result<()> {
    let file = synthetic_font_file();
    let usa = Font::parse(&file, GameBuild::Usa, &Limits::default())?;
    assert!(!usa.fixed_pitch());
    assert_eq!(usa.spacing(1, 0), Some(&[24u8, 26][..]));
    assert_eq!(usa.spacing_byte(1, 0, 1), Some(26));
    assert_eq!(usa.spacing_byte(1, 0, 2), None);
    // (width * spacing) >> 12 where a table applies, the box width where not.
    assert_eq!(usa.advance(0x0B33, 1, 0, 0), (0x0B33 * 24) >> 12);
    assert_eq!(usa.advance(0x0B33, 1, 0, 2), 22);
    assert_eq!(usa.advance(0x0B33, 0, 0, 0), 22);

    // The same bytes read as the Japanese build: members 22/23 are not attached
    // at all, so every glyph is (width << 5) >> 12 and nothing is measurable.
    let jpn = Font::parse(&file, GameBuild::Japan, &Limits::default())?;
    assert!(jpn.fixed_pitch());
    assert_eq!(jpn.spacing(1, 0), None);
    assert_eq!(jpn.spacing_byte(1, 0, 0), None);
    assert_eq!(jpn.advance(0x0E66, 1, 0, 0), 28);
    assert!(jpn.unknown_members().contains(&7));
    // The unattached members are still visible in the container, labelled.
    let role = jpn
        .container()
        .slots
        .get(22)
        .map(|slot| slot.role.clone())
        .unwrap_or_default();
    assert!(role.contains("not attached"), "{role}");
    Ok(())
}

#[test]
fn shift_jis_codes_come_from_the_disc_and_only_for_sources_zero_and_one() -> io::Result<()> {
    let font = usa_font()?;
    // The table stores the little-endian u16 of the pair, not the SJIS code.
    assert_eq!(font.sjis_table(0), Some(&[0x4181u16, 0x4281][..]));
    assert_eq!(font.sjis_table(1), Some(&[0x9F88u16][..]));
    assert_eq!(font.shift_jis_code(0x0010), Some(0x4181));
    assert_eq!(font::shift_jis_pair(0x4181), [0x81, 0x41]);
    assert_eq!(font.shift_jis_code(0x0011), Some(0x4281));
    assert_eq!(font.shift_jis_code(0x4010), Some(0x9F88));
    assert_eq!(
        font::shift_jis_pair(font::SJIS_IDEOGRAPHIC_SPACE),
        [0x81, 0x40]
    );
    // Off the end of the table, and the two sources that are pictures.
    assert_eq!(font.shift_jis_code(0x0012), None);
    assert_eq!(font.shift_jis_code(0x8010), None);
    assert_eq!(font.shift_jis_code(0xC010), None);
    assert_eq!(font.shift_jis_code(0x0000), None);

    assert_eq!(font.glyph_for_shift_jis(0x4281), Some(0x0011));
    assert_eq!(font.glyph_for_shift_jis(0x9F88), Some(0x4010));
    assert_eq!(font.glyph_for_shift_jis(0x0000), None);
    Ok(())
}

// ------------------------------------------------- the message file's tiles --

#[test]
fn rmf_start_installs_the_local_block_as_page_zero_half_zero() -> io::Result<()> {
    let mut block = tile(|x, _| (x / 2) + 1);
    block.extend_from_slice(&tile(|_, y| (y / 2) + 1));
    let mut font = usa_font()?;
    assert!(font.glyph_tile(0x8010, 1).is_none());
    assert_eq!(font.install_local_tiles(&block, &Limits::default())?, 2);
    assert_eq!(font.page_count(), 4);

    let (slot, tile_bytes) = font
        .glyph_tile(0x8011, 1)
        .ok_or_else(|| io::Error::other("local tile 1 not routed"))?;
    assert_eq!(slot.source, font::GLYPH_SOURCE_MESSAGE_LOCAL);
    assert_eq!((slot.page, slot.half, slot.index), (0, 0, 1));
    assert_eq!(tile_bytes.len(), font::TILE_BYTES);
    assert_eq!(
        font.page(0, 0).map(|page| page.origin),
        Some(TileOrigin::MessageLocalBlock)
    );
    // Installing cannot shadow a font member: page 0 half 1 is member 0 still.
    assert_eq!(
        font.page(0, 1).map(|page| page.origin),
        Some(TileOrigin::FontMember(0))
    );
    // A local glyph has no spacing anywhere, so it takes the box-width advance.
    assert_eq!(font.spacing_byte(0, 0, 0), None);
    assert_eq!(font.advance(0x0B33, 0, 0, 0), 22);

    assert!(font.remove_local_tiles().is_some());
    assert!(font.glyph_tile(0x8010, 1).is_none());
    assert!(font.remove_local_tiles().is_none());
    assert_eq!(
        font.page(0, 1).map(|page| page.origin),
        Some(TileOrigin::FontMember(0))
    );
    Ok(())
}

#[test]
fn the_local_block_gate_is_rmf_starts_own() {
    let data = vec![0xABu8; 2048];
    // +0x08 zero: the 2005 builds skip the whole install.
    assert!(message_local_block(&data, 0, 512).is_none());
    // +0x0C outside the payload, or at zero.
    assert!(message_local_block(&data, 512, 0).is_none());
    assert!(message_local_block(&data, 512, 2048).is_none());
    assert!(message_local_block(&data, 512, 0xFFFF_FFFF).is_none());
    assert_eq!(
        message_local_block(&data, 512, 1536).map(<[u8]>::len),
        Some(512)
    );
    // A still-compressed block is refused rather than installed as tiles.
    let mut compressed = vec![0u8; 1024];
    compressed[512..515].copy_from_slice(b"SLZ");
    assert!(message_local_block(&compressed, 512, 512).is_none());
}

// ------------------------------------------------------------- refusals --

#[test]
fn malformed_font_files_fail_bounded() -> io::Result<()> {
    let limits = Limits::default();
    assert!(Font::parse(b"not a Kods archive", GameBuild::Usa, &limits).is_err());
    assert!(Font::parse(&[], GameBuild::Usa, &limits).is_err());

    // A slot count whose table cannot fit in the file.
    let mut bad_count = kods_archive(2, &[(0, vec![0u8; 8])]);
    bad_count.splice(4..8, 0xffffu32.to_le_bytes());
    assert!(Font::parse(&bad_count, GameBuild::Usa, &limits).is_err());

    // A byte budget the file exceeds.
    let file = synthetic_font_file();
    let tiny = Limits {
        max_file_bytes: 16,
        ..limits
    };
    assert!(Font::parse(&file, GameBuild::Usa, &tiny).is_err());

    // A tile page above the per-page cap.
    let capped = Limits {
        max_tiles_per_page: 1,
        ..limits
    };
    assert!(Font::parse(&file, GameBuild::Usa, &capped).is_err());

    // A truncated page keeps whole tiles and preserves the tail; it is a
    // finding in the report, not a decode failure.
    let mut short = tile(|x, _| x);
    short.extend_from_slice(&tile(|_, y| y)[..3]);
    let truncated = kods_archive(24, &[(2, short)]);
    let font = Font::parse(&truncated, GameBuild::Usa, &limits)?;
    assert_eq!(font.page(1, 0).map(TilePage::tile_count), Some(1));
    assert_eq!(font.page(1, 0).map(|page| page.trailing().len()), Some(3));
    assert!(font.page(1, 0).and_then(|page| page.tile(1)).is_none());

    // A page holding less than one whole tile holds none, and keeps the bytes.
    let stub = kods_archive(24, &[(2, tile(|x, _| x)[..100].to_vec())]);
    let font = Font::parse(&stub, GameBuild::Usa, &limits)?;
    assert_eq!(font.page(1, 0).map(TilePage::tile_count), Some(0));
    assert_eq!(font.page(1, 0).map(|page| page.trailing().len()), Some(100));

    // A member whose compressed block does not decode is reported against its
    // own slot and does not take the rest of the file down with it.
    let mut broken = Vec::from(*b"SLZ\x01");
    broken.extend_from_slice(&64u32.to_le_bytes());
    broken.extend_from_slice(&4096u32.to_le_bytes());
    broken.extend_from_slice(&0u32.to_le_bytes());
    broken.extend_from_slice(&[0u8; 64]);
    let mixed = kods_archive(24, &[(2, tile(|x, _| x)), (3, broken)]);
    let font = Font::parse(&mixed, GameBuild::Usa, &limits)?;
    assert_eq!(font.page(1, 0).map(TilePage::tile_count), Some(1));
    assert!(font.page(1, 1).is_none());
    let reported = font
        .container()
        .slots
        .get(3)
        .and_then(|slot| slot.error.clone());
    assert!(reported.is_some(), "slot 3 reported no error");
    Ok(())
}

// ------------------------------------------------------------ real assets --

fn real_source(variables: &[&str]) -> Option<PathBuf> {
    for variable in variables {
        let Some(value) = std::env::var_os(variable) else {
            continue;
        };
        let path = PathBuf::from(value);
        if path.exists() {
            return Some(path);
        }
        println!(
            "skipped candidate: {variable} {} does not exist",
            path.display()
        );
    }
    println!("skipped: set one of {variables:?} to a game folder or ISO");
    None
}

fn open_build(path: &std::path::Path) -> io::Result<(Box<dyn AssetSource>, GameBuild)> {
    let source = open_source(path, DEFAULT_READ_LIMIT)?;
    let build = build::identify(source.as_ref())?.build;
    Ok((source, build))
}

#[test]
fn the_usa_font_decodes_with_the_expected_pages() -> io::Result<()> {
    let Some(path) = real_source(&["LYCORIS_USA_FOLDER", "LYCORIS_USA_ISO"]) else {
        return Ok(());
    };
    let (source, build) = open_build(&path)?;
    if build != GameBuild::Usa {
        println!(
            "skipped: {} is {build:?}, not the USA release",
            path.display()
        );
        return Ok(());
    }
    let font = Font::load(source.as_ref(), build, &Limits::default())?;
    assert_eq!(font.page_count(), 3);
    assert_eq!(font.page(0, 1).map(TilePage::tile_count), Some(32));
    assert_eq!(font.page(1, 0).map(TilePage::tile_count), Some(304));
    assert_eq!(font.page(1, 1).map(TilePage::tile_count), Some(121));
    // Page 2's members are absent from both discs, so it is never attached.
    assert!(font.page(2, 0).is_none());
    assert!(font.page(2, 1).is_none());
    // Page 0 half 0 stays empty until a message file installs its own block.
    assert!(font.page(0, 0).is_none());

    assert_eq!(font.spacing(1, 0).map(<[u8]>::len), Some(304));
    assert_eq!(font.spacing(1, 1).map(<[u8]>::len), Some(121));
    assert_eq!(font.sjis_table(0).map(<[u16]>::len), Some(304));
    assert_eq!(font.sjis_table(1).map(<[u16]>::len), Some(121));
    assert!(!font.fixed_pitch());
    assert_eq!(font.unknown_members(), &[] as &[usize]);
    for (&(page, half), tiles) in font.pages() {
        assert!(
            tiles.trailing().is_empty(),
            "page {page} half {half} has a tail"
        );
    }
    // Member 10 starts at the Shift-JIS ideographic comma, and the whole table
    // is a code table rather than a repeat of one value.
    let first = font.sjis_table(0).and_then(|table| table.first().copied());
    assert_eq!(first, Some(0x4181));
    assert_eq!(first.map(font::shift_jis_pair), Some([0x81, 0x41]));
    Ok(())
}

#[test]
fn the_clut_is_sixty_four_words_at_the_documented_offsets_on_both_builds() -> io::Result<()> {
    let mut seen = Vec::new();
    for (variables, expected) in [
        (
            &["LYCORIS_USA_FOLDER", "LYCORIS_USA_ISO"][..],
            GameBuild::Usa,
        ),
        (&["LYCORIS_JAPAN_ISO"][..], GameBuild::Japan),
    ] {
        let Some(path) = real_source(variables) else {
            continue;
        };
        let (source, build) = open_build(&path)?;
        if build != expected {
            println!("skipped: {} is {build:?}, not {expected:?}", path.display());
            continue;
        }
        let (clut, offset) = Clut::load(source.as_ref(), build, &Limits::default())?;
        assert_eq!(Some(offset), font::clut_offset(build));
        assert_eq!(clut.raw_words().len(), 64);
        assert!(
            clut.is_engine_text_clut(),
            "{build:?} disc file 2 +{offset:#x} is not CTextMessage's table"
        );
        for bank in 0..font::CLUT_BANKS {
            assert_eq!(clut.bank(bank).map(<[[u8; 4]]>::len), Some(16));
        }
        // Bank 1 is the dialogue ramp: index 0 transparent, index 15 opaque
        // white, and alpha on the GS 0..128 scale throughout.
        let dialogue = clut
            .bank(font::DIALOGUE_BANK)
            .ok_or_else(|| io::Error::other("no dialogue bank"))?;
        assert_eq!(dialogue.first().map(|entry| entry[3]), Some(0));
        assert_eq!(dialogue.get(15), Some(&[0xFF, 0xFF, 0xFF, 0x80]));
        assert!(dialogue.iter().all(|entry| entry[3] <= 0x80));
        // Bank 3 is empty on every disc.
        assert!(
            clut.bank(3)
                .is_some_and(|bank| bank.iter().all(|e| *e == [0; 4]))
        );
        seen.push((build, *clut.raw_words()));
    }
    if seen.len() == 2 {
        assert_eq!(
            seen.first().map(|entry| entry.1),
            seen.get(1).map(|entry| entry.1),
            "the two releases' CLUT words differ"
        );
    } else {
        println!("note: only {} of 2 releases were available", seen.len());
    }
    Ok(())
}

#[test]
fn japanese_event_500_script_13_resolves_local_and_font_tiles() -> io::Result<()> {
    let Some(path) = real_source(&["LYCORIS_JAPAN_ISO"]) else {
        return Ok(());
    };
    let (source, build) = open_build(&path)?;
    if build != GameBuild::Japan {
        println!(
            "skipped: {} is {build:?}, not the Japanese release",
            path.display()
        );
        return Ok(());
    }
    let Some(payload) = event_script_rmf(source.as_ref(), 500, 13)? else {
        println!("skipped: event file 500 script 13 carries no RMF1 member");
        return Ok(());
    };
    let options = Options {
        table_base: TableBase::Japanese,
        packet_end: PacketEnd::LocalGlyphBlock,
    };
    let rmf = Rmf::parse(
        &payload,
        options,
        rmf::Limits::default(),
        &GlyphTable::empty(),
    )?;
    // The Japanese layout declares the block; every English file declares none.
    let block = message_local_block(&payload, rmf.header.unknown_08, rmf.header.unknown_0c)
        .ok_or_else(|| io::Error::other("the Japanese script declares no local glyph block"))?;
    assert_eq!(rmf.header.unknown_08 as usize % font::TILE_BYTES, 0);

    let mut font = Font::load(source.as_ref(), build, &Limits::default())?;
    assert!(font.fixed_pitch());
    let installed = font.install_local_tiles(block, &Limits::default())?;
    assert_eq!(installed, rmf.header.unknown_08 as usize / font::TILE_BYTES);
    assert_eq!(
        font.page(0, 0).map(|page| page.origin),
        Some(TileOrigin::MessageLocalBlock)
    );

    // Packet 3: seven glyphs, all out of the attached font, all with a code.
    let packet3 = packet_words(&rmf, 3)?;
    assert!(packet3.iter().all(|&word| glyph_source(word) < 2));
    let codes: Vec<Option<u16>> = packet3
        .iter()
        .map(|&word| font.shift_jis_code(word))
        .collect();

    assert_eq!(
        codes,
        vec![
            Some(0x5783),
            Some(0x8383),
            Some(0x5B81),
            Some(0x6283),
            Some(0x4E83),
            Some(0x4981),
            Some(0x4981),
        ]
    );
    assert_eq!(font::shift_jis_pair(0x5783), [0x83, 0x57]);
    for &word in &packet3 {
        assert!(font.glyph_tile(word, font::DIALOGUE_FONT_PAGE).is_some());
    }

    // Packet 5: the five glyphs that only the file's own block can draw.
    let packet5 = packet_words(&rmf, 5)?;
    let local: Vec<u16> = packet5
        .iter()
        .copied()
        .filter(|&word| glyph_source(word) == font::GLYPH_SOURCE_MESSAGE_LOCAL)
        .collect();
    assert_eq!(local.len(), 5, "packet 5 source-2 words: {local:04x?}");
    for word in &local {
        let (slot, tile_bytes) = font
            .glyph_tile(*word, font::DIALOGUE_FONT_PAGE)
            .ok_or_else(|| io::Error::other(format!("local glyph {word:#06x} has no tile")))?;
        assert_eq!((slot.page, slot.half), (0, 0));
        assert!(slot.index < installed);
        assert_eq!(tile_bytes.len(), font::TILE_BYTES);
        let inked = font
            .page(0, 0)
            .and_then(|page| page.inked_texels(slot.index))
            .unwrap_or(0);
        assert!(inked > 0, "local glyph {word:#06x} is blank");
        // A local glyph is a picture: no character code, and fixed pitch.
        assert_eq!(font.shift_jis_code(*word), None);
        assert_eq!(font.advance(0x0E66, slot.page, slot.half, slot.index), 28);
    }
    // Every other word of the packet comes out of the attached font's page 1,
    // and those do have a Shift-JIS code on this build.
    for word in packet5.iter().filter(|&&w| glyph_source(w) < 2) {
        assert!(
            font.glyph_tile(*word, font::DIALOGUE_FONT_PAGE).is_some(),
            "font glyph {word:#06x} has no tile"
        );
        assert!(font.shift_jis_code(*word).is_some(), "{word:#06x}");
    }

    font.remove_local_tiles();
    for word in &local {
        assert!(font.glyph_tile(*word, font::DIALOGUE_FONT_PAGE).is_none());
        assert_eq!(
            font.resolve(*word, font::DIALOGUE_FONT_PAGE)
                .map(|slot| (slot.page, slot.half)),
            Some((0, 0))
        );
    }
    println!(
        "500/13: packet 3 has {} font glyphs, packet 5 has {} of {} through the \
         file's own {installed}-tile block",
        packet3.len(),
        local.len(),
        packet5.len()
    );
    Ok(())
}

/// Every glyph word of one packet, sentence payloads included.
fn packet_words(rmf: &Rmf<'_>, index: usize) -> io::Result<Vec<u16>> {
    let body = rmf
        .packets
        .get(index)
        .and_then(|packet| packet.body.as_ref())
        .ok_or_else(|| io::Error::other(format!("packet {index} has no command stream")))?;
    let mut words = Vec::new();
    collect_words(body.tokens.as_deref().unwrap_or_default(), &mut words);
    Ok(words)
}

/// Word tokens of a packet, descending into sentence payloads.
fn collect_words(tokens: &[Token<'_>], out: &mut Vec<u16>) {
    for token in tokens {
        match token {
            Token::Word(word) => out.push(word.word),
            Token::Glyph(glyph) => out.push(glyph.word),
            Token::Record(record) => {
                if let Some(rmf::FieldValue::Tokens(nested)) =
                    record.callback_fields.get("payload_tokens")
                {
                    collect_words(nested, out);
                }
            }
            Token::TrailingByte(_) => {}
        }
    }
}

fn event_script_rmf(
    source: &dyn AssetSource,
    event_file: u32,
    script: usize,
) -> io::Result<Option<Vec<u8>>> {
    const DECODE_LIMIT: usize = 64 * 1024 * 1024;
    const BLOCK_LIMIT: usize = 256;
    let center = lycoris_core::DiskIndex(5);
    let events = lycoris_core::DiskIndex(186);
    let index = source.read_range(center, 0, source.size(center)?)?;
    let Some(offset) = Kods::parse(&index, 0)?.internal_address(0)? else {
        return Ok(None);
    };
    let tail = index
        .get(offset..)
        .ok_or_else(|| io::Error::other("event directory offset outside disc file 5"))?;
    let directory = if matches!(tail.get(..3), Some(b"SLZ" | b"SLE")) {
        slz::decode_chain(tail, DECODE_LIMIT, BLOCK_LIMIT)?
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::other("empty event directory block"))?
    } else {
        tail.to_vec()
    };
    let file_bytes = source.size(events)?;
    let Some(span) = Kods::parse(&directory, 0)?.external_span(event_file as usize, file_bytes)?
    else {
        return Ok(None);
    };
    let outer = source.read_range(events, span.start, span.end - span.start)?;
    let Some(at) = Kods::parse(&outer, 0)?.internal_address(script)? else {
        return Ok(None);
    };
    let slice = outer
        .get(at..)
        .ok_or_else(|| io::Error::other("script offset outside its event file"))?;
    let decoded = if matches!(slice.get(..3), Some(b"SLZ" | b"SLE")) {
        slz::decode_chain(slice, DECODE_LIMIT, BLOCK_LIMIT)?
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::other("empty script block"))?
    } else {
        slice.to_vec()
    };
    if decoded.get(..4) != Some(b"Kods") {
        return Ok(None);
    }
    let inner = Kods::parse(&decoded, 0)?;
    let slices = inner.internal_slices()?;
    let Some(member) = slices.iter().find(|slice| slice.slot == 1) else {
        return Ok(None);
    };
    let bytes = decoded
        .get(member.offset..member.offset.saturating_add(member.bytes))
        .unwrap_or_default();
    if bytes.get(..4) != Some(&rmf::MAGIC) {
        return Ok(None);
    }
    Ok(Some(bytes.to_vec()))
}
