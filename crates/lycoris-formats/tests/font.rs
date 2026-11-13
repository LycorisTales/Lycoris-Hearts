use lycoris_core::GameBuild;
use lycoris_formats::font::{
    self, Clut, Font, GlyphSlot, Limits, TileOrigin, TilePage, glyph_font_index, glyph_page_slot,
    glyph_source,
};
use std::io;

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
fn a_tile_past_page_one_half_zero_reads_on_into_member_three() -> io::Result<()> {
    let font = usa_font()?;
    let page = font
        .page(1, 0)
        .ok_or_else(|| io::Error::other("no page 1 half 0"))?;
    let next = font
        .page(1, 1)
        .and_then(|page| page.tile(0))
        .ok_or_else(|| io::Error::other("no page 1 half 1 tile 0"))?;
    assert_eq!(page.tile_count(), 2);
    assert_eq!(page.readable_tiles(), 4);
    // The high-heap allocation header for member 3's 512 bytes, then its first 480.
    let read = page
        .tile(2)
        .ok_or_else(|| io::Error::other("tile 2 not read on"))?;
    assert_eq!(&read[..8], &[0x20, 0x02, 0, 0, 0, 1, 0x58, 0x40]);
    assert_eq!(&read[0x08..0x10], &[0; 8]);
    assert_eq!(&read[0x10..0x14], &0x0037_FA1Cu32.to_le_bytes());
    assert_eq!(&read[0x1C..0x20], b"yReM");
    assert_eq!(&read[0x20..], &next[..480]);
    // The last 32 bytes of member 3, then memory nobody knows: zero.
    let last = page
        .tile(3)
        .ok_or_else(|| io::Error::other("tile 3 not read on"))?;
    assert_eq!(&last[..0x20], &next[480..]);
    assert!(last[0x20..].iter().all(|&byte| byte == 0));
    assert!(page.tile(4).is_none());
    // Only the USA heap order is established.
    let jpn = Font::parse(&synthetic_font_file(), GameBuild::Japan, &Limits::default())?;
    assert!(jpn.page(1, 0).and_then(|page| page.tile(2)).is_none());
    Ok(())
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

    // Sources 0 and 1 follow the message's font page; 2 and 3 are forced to
    // font page 0.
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

// ---------------------------------------------------- header preservation --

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

// --------------------------------------------------------- built-in table --
