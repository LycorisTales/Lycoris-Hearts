use super::*;
use lycoris_formats::source::open_source;

#[test]
fn message_collections_share_their_own_local_glyph_artwork() -> io::Result<()> {
    use lycoris_core::GameBuild;
    let make = |ink: u8| {
        let mut bytes = vec![0u8; 36 + 512];
        bytes[..4].copy_from_slice(b"RMF1");
        bytes[8..12].copy_from_slice(&512u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&36u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&24u32.to_le_bytes());
        bytes[24..28].copy_from_slice(&1u32.to_le_bytes());
        bytes[32..34].copy_from_slice(&0x8010u16.to_le_bytes());
        bytes[36..].fill(ink);
        bytes
    };
    let first = ItemDescriptions::from_rmf(&make(0x11), GameBuild::Japan)?;
    let second = ItemDescriptions::from_rmf(&make(0x22), GameBuild::Japan)?;
    assert_eq!(first.packet(0), second.packet(0));
    let a = first.local_tiles_arc().unwrap();
    let b = first.local_tiles_arc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    assert_ne!(a.tile(0), second.local_tiles().unwrap().tile(0));
    Ok(())
}

fn source() -> Option<Box<dyn AssetSource>> {
    let path = std::env::var("LYCORIS_GAME_PATH").ok()?;
    open_source(std::path::Path::new(&path), 512 * 1024 * 1024).ok()
}

/// Original USA camp OtherData 1 member 2.
#[test]
fn usa_hero_skill_requirements_are_the_four_class_level_rows() -> io::Result<()> {
    let Some(source) = source() else {
        return Ok(());
    };
    let table = read_hero_skill_requirements(source.as_ref())?;
    assert_eq!(table[0], [0, 0, 15, 40, 75, 120, 165, 210, 255, 300, 350]);
    assert_eq!(table[1], [0, 0, 10, 30, 60, 100, 140, 180, 220, 260, 310]);
    assert_eq!(table[2], table[1]);
    assert_eq!(table[3], [0, 0, 20, 50, 90, 140, 190, 240, 290, 340, 390]);
    Ok(())
}

#[test]
fn usa_camp_frame_page_respects_its_thirty_two_wide_clut_upload() -> io::Result<()> {
    let Some(source) = source() else {
        return Ok(());
    };
    let page = read_texture_page(source.as_ref(), 0, CAMP_FRAME_TEXTURE_MEMBER)?;
    let image = page.image(MAX_DECODED_BYTES)?;
    assert_eq!(image.dimensions()?, [256, 256]);
    assert_eq!(image.psm, 0x13, "the stored body is PSMT8");
    assert_eq!(image.flags, 0x9001, "the body remains linear");
    assert_eq!(image.clut_entries, 512);
    let clut_offset = image
        .clut_packet_offset
        .ok_or_else(|| invalid("USA camp frame FIS has no CLUT packet"))?;
    let transfer = lycoris_formats::fis::transfer(page.bytes(), clut_offset)?;
    assert_eq!(transfer.destination_psm(), 0, "PSMCT32");
    assert_eq!(transfer.dimensions(), [32, 16]);

    let binding = lycoris_formats::paf::TexturePage::from_word(0x0071_240e)
        .binding(lycoris_formats::paf::PSMT8H);
    assert_eq!(binding.csa, 7);
    assert_eq!(binding.nibble, Some(lycoris_formats::paf::Nibble::Low));
    let palette = page.palette(&binding, MAX_DECODED_BYTES)?;
    assert_eq!(palette[0], [0, 0, 0, 0]);
    assert_eq!(palette[1], [242, 241, 219, 0]);
    assert_eq!(palette[2], [242, 241, 219, 126]);
    assert_eq!(palette[7], [242, 241, 219, 86]);
    assert_eq!(palette[8], [242, 241, 219, 48]);
    Ok(())
}

#[test]
fn the_500_5_items_name_two_different_icon_tiles() {
    let Some(source) = source() else {
        return;
    };
    let Ok(icons) = ItemIcons::load(source.as_ref()) else {
        return;
    };
    assert_eq!(icons.records(), 1024, "1024 x 28 = 28672 bytes");
    let Some(wear) = icons.icon(339) else {
        unreachable!("item 339 is inside a 1024-record table")
    };
    let Some(charter) = icons.icon(8) else {
        unreachable!("item 8 is inside a 1024-record table")
    };
    assert_ne!(
        wear.tile, charter.tile,
        "the card's icon differs per item; that is the whole point of set item icon's record read"
    );
    assert_eq!(wear.source_uv, [0, 64], "tile 32 of a 16-wide 32x32 grid");
    assert_eq!(charter.source_uv, [416, 160], "tile 93");
    assert_eq!(wear.size, [32, 32]);
    // Neither is icon group 1 or 2, so both take PaletteData's default 0.
    assert_eq!(wear.palette, 0);
    assert_eq!(charter.palette, 0);
}

#[test]
fn the_icon_page_is_a_512x256_four_bit_fis() {
    let Some(source) = source() else {
        return;
    };
    let Ok(page) = read_icon_page(source.as_ref()) else {
        return;
    };
    let Ok(image) = page.image(MAX_DECODED_BYTES) else {
        unreachable!("read_icon_page validated the FIS")
    };
    let Ok(dimensions) = image.dimensions() else {
        unreachable!("the FIS header carries its dimensions")
    };
    assert_eq!(dimensions, [512, 256]);
    assert_eq!(image.psm, 0x14, "PSMT4");
    assert_eq!(
        image.clut_entries, 96,
        "six 16-entry blocks: PaletteData's four groups, the default and one spare"
    );
}

/// Camp message data 7 packet 23 is the caption the card prints.
#[test]
fn camp_message_seven_packet_twenty_three_is_the_caption() {
    let Some(source) = source() else {
        return;
    };
    let Ok(bytes) = read_message_data(source.as_ref(), law::CAPTION_MESSAGE_DATA) else {
        return;
    };
    assert!(bytes.starts_with(b"RMF1"), "message data 7 is an RMF1");
    let Ok(Some(asset)) =
        crate::message_asset_from_rmf(&bytes, law::CAPTION_PACKET, lycoris_core::GameBuild::Usa)
    else {
        unreachable!("packet 23 of message data 7 is present")
    };
    assert!(
        !asset.packet.is_empty(),
        "the caption packet carries its own glyph words"
    );
}

#[test]
fn usa_party_skill_messages_are_native_rmf_packets() -> io::Result<()> {
    let Some(source) = source() else {
        return Ok(());
    };
    let messages = SkillMessages::load(source.as_ref(), lycoris_core::GameBuild::Usa)?;
    // The authored RMF has fifty packets; the skill selector admits 1..=39.
    assert_eq!(messages.records(), 50);
    assert_eq!(SKILL_MESSAGE_COUNT, 39);
    assert!(messages.packet(0).is_none());
    assert!(messages.packet(40).is_some());
    assert!(messages.packet(51).is_none());
    let first = messages
        .packet(1)
        .ok_or_else(|| invalid("USA party skill-name RMF has no skill 1 packet"))?;
    let last = messages
        .packet(39)
        .ok_or_else(|| invalid("USA party skill-name RMF has no skill 39 packet"))?;
    assert!(!first.is_empty());
    assert!(!last.is_empty());
    assert_ne!(
        first, last,
        "different skills retain their own glyph packets"
    );
    Ok(())
}

#[test]
fn face_aliases_pair_costume_selectors() {
    assert_eq!(face_icon_alias(1, 1), 1);
    assert_eq!(face_icon_alias(1, 2), 1);
    assert_eq!(face_icon_alias(1, 3), 2_001);
    assert_eq!(face_icon_alias(1, 4), 2_001);
    assert_eq!(face_icon_alias(45, 5), 4_045);
}

#[test]
fn usa_face_archive_resolves_a_real_portrait_and_an_absent_alias() -> io::Result<()> {
    let Some(source) = source() else {
        return Ok(());
    };
    let faces = FaceIcons::load(source.as_ref())?;
    assert!(faces.records() > 200);
    let jack = faces
        .icon(1, 1)?
        .ok_or_else(|| invalid("USA disc file 205 has no Jack base-face alias 1"))?;
    assert_eq!(
        jack.dimensions(MAX_DECODED_BYTES)?,
        [u32::from(FACE_ICON_TILE), u32::from(FACE_ICON_TILE)]
    );
    assert!(faces.icon(147, 1)?.is_none());
    Ok(())
}

/// The first alternate Jack portrait is alias 2001. A character with no
/// alternate alias falls back to its base portrait.
#[test]
fn usa_face_archive_uses_native_aliases_and_base_fallback() -> io::Result<()> {
    let Some(source) = source() else {
        return Ok(());
    };
    let faces = FaceIcons::load(source.as_ref())?;
    assert!(faces.icon(1, 3)?.is_some());
    let base = faces.icon(2, 1)?;
    let fallback = faces.icon(2, 3)?;
    assert_eq!(
        base.as_ref().map(|page| page.bytes()),
        fallback.as_ref().map(|page| page.bytes())
    );
    Ok(())
}

/// The two names the 500/5 card prints, as raw glyph words.
#[test]
fn the_500_5_items_carry_their_own_name_words() {
    let Some(source) = source() else {
        return;
    };
    let Ok(names) = ItemNameWords::load(source.as_ref(), lycoris_core::GameBuild::Usa) else {
        return;
    };
    let wear = names.words(339);
    let charter = names.words(8);
    assert_eq!(wear.len(), "Trainee's Wear".len());
    assert_eq!(charter.len(), "Royal Knight Charter".len());
    assert_ne!(wear, charter);
}
