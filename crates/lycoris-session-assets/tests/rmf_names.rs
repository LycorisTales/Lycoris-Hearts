//! Same-RMF dialogue-name assets: build-qualified packet tables, referenced
//! packets, and the message file's own tile page.
use lycoris_core::GameBuild;
use lycoris_engine::{
    message::{AttachMode, FixedPitch, MessageAsset, MessagePacket, PageStyle},
    world::EventAssets,
};
use lycoris_formats::rmf::TableBase;
use lycoris_session_assets::{SourceAssets, message_asset_from_rmf};
use std::{io, path::PathBuf};

const TOKEN_LIMIT: usize = 1 << 16;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn packet_bytes(glyphs: u32, speakers: &[(u16, u16)], stream: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&glyphs.to_le_bytes());
    out.extend_from_slice(&(speakers.len() as u32).to_le_bytes());
    for &(character, variant) in speakers {
        out.extend_from_slice(&character.to_le_bytes());
        out.extend_from_slice(&variant.to_le_bytes());
    }
    out.extend_from_slice(stream);
    out
}

fn name_record(mode: u16, packet: u16) -> Vec<u8> {
    let mut out = vec![0x0E, 0x4E];
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&mode.to_le_bytes());
    out.extend_from_slice(&64i16.to_le_bytes());
    out.extend_from_slice(&packet.to_le_bytes());
    out
}

fn synthetic_rmf(table_base: TableBase) -> Vec<u8> {
    let mut dialogue = vec![0x0F, 0x25, 0, 0, 1, 0];
    dialogue.extend(name_record(2, 1));
    dialogue.extend_from_slice(&0x0041u16.to_le_bytes());
    dialogue.extend_from_slice(&0u16.to_le_bytes());
    let dialogue = packet_bytes(1, &[(280, 0)], &dialogue);
    let simple = packet_bytes(1, &[], &[0x10, 0x80, 0, 0]);
    let table_at = table_base.offset();
    let packet0 = table_at + 8;
    let packet1 = packet0 + dialogue.len();
    let local = packet1 + simple.len();
    let mut out = vec![0u8; packet0];
    out[..4].copy_from_slice(b"RMF1");
    out[8..12].copy_from_slice(&1u32.to_le_bytes());
    out[12..16].copy_from_slice(&(local as u32).to_le_bytes());
    out[16..20].copy_from_slice(&2u32.to_le_bytes());
    out[table_at..table_at + 4].copy_from_slice(&(packet0 as u32).to_le_bytes());
    out[table_at + 4..table_at + 8].copy_from_slice(&(packet1 as u32).to_le_bytes());
    out.extend(dialogue);
    out.extend(simple);
    out.extend(std::iter::repeat_n(0x11, lycoris_formats::font::TILE_BYTES));
    out
}

#[test]
fn both_packet_tables_and_the_local_name_tile_are_retained() -> io::Result<()> {
    for (layout, build) in [
        (TableBase::English, GameBuild::Usa),
        (TableBase::Japanese, GameBuild::Japan),
        // The documented 57-file USA map exception: build-first +0x18 fails,
        // then the structurally valid +0x14 table wins.
        (TableBase::Japanese, GameBuild::Usa),
    ] {
        let bytes = synthetic_rmf(layout);
        let asset = message_asset_from_rmf(&bytes, 0, build)?
            .ok_or_else(|| invalid("synthetic RMF did not resolve packet 0"))?;
        assert_eq!(asset.table_base, Some(layout));
        assert!(asset.simple_packet(1).is_some());
        let tiles = asset
            .local_tiles
            .as_ref()
            .ok_or_else(|| invalid("local tile page was not retained"))?;
        assert_eq!(tiles.tile_count(), 1);
        assert_eq!(tiles.tile(0), Some(&vec![0x11; 512][..]));
    }
    Ok(())
}

fn source_iso(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from)
}

fn packet_mode(asset: &MessageAsset) -> io::Result<u8> {
    let packet = MessagePacket::parse(0, &asset.packet, PageStyle::default(), TOKEN_LIMIT)?;
    packet
        .tokens
        .iter()
        .find(|token| token.dispatch() == Some(0x1E))
        .and_then(|token| token.byte(4))
        .ok_or_else(|| invalid("packet has no name-window record"))
}

fn simple_text(asset: &MessageAsset, index: u16) -> io::Result<String> {
    let raw = asset
        .simple_packet(index)
        .ok_or_else(|| invalid(format!("same-RMF packet {index} was not retained")))?;
    let packet = MessagePacket::parse(usize::from(index), raw, PageStyle::default(), TOKEN_LIMIT)?;
    let glyphs = lycoris_formats::rmf::english_glyph_table()?;
    Ok(packet
        .simple_page(
            [0, 0],
            lycoris_engine::message::Dimensions::DIALOGUE_2005,
            &FixedPitch,
        )
        .text(&glyphs))
}

fn event_asset(
    assets: &mut SourceAssets,
    file: i32,
    script: u32,
    packet: u16,
) -> io::Result<MessageAsset> {
    assets
        .message_asset(
            AttachMode::ScriptMessages,
            file,
            script,
            None,
            (0, 0),
            packet,
        )?
        .ok_or_else(|| invalid(format!("event {file}/{script} packet {packet} is absent")))
}

#[test]
fn shipped_usa_name_rows_resolve_their_same_rmf_packets() -> io::Result<()> {
    let Some(path) = source_iso("LYCORIS_USA_ISO") else {
        println!("skipped: LYCORIS_USA_ISO is unset");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let man = event_asset(&mut assets, 500, 4, 5)?;
    assert_eq!(packet_mode(&man)?, 2);
    assert_eq!(simple_text(&man, 1)?, "Man");
    // The on-disc packet table is zero-based: the research transcript's
    // "packet 3" is row three, index 2.
    let steward = event_asset(&mut assets, 500, 4, 2)?;
    assert_eq!(simple_text(&steward, 0)?, "Steward");
    let trio = event_asset(&mut assets, 400, 1, 7)?;
    assert_eq!(simple_text(&trio, 6)?, "Trio");

    let authored = event_asset(&mut assets, 402, 1, 5)?;
    assert_eq!(packet_mode(&authored)?, 2);
    assert_eq!(simple_text(&authored, 9)?, "???");

    let anonymous = event_asset(&mut assets, 513, 2, 4)?;
    assert_eq!(packet_mode(&anonymous)?, 6);
    assert_eq!(simple_text(&anonymous, 0)?, "Arnold");

    let mut raw_fives = 0usize;
    for packet in 0..64u16 {
        let Some(asset) =
            assets.message_asset(AttachMode::ScriptMessages, 400, 1, None, (0, 0), packet)?
        else {
            continue;
        };
        let parsed = MessagePacket::parse(
            usize::from(packet),
            &asset.packet,
            PageStyle::default(),
            TOKEN_LIMIT,
        )?;
        raw_fives += parsed
            .tokens
            .iter()
            .filter(|token| token.dispatch() == Some(0x1E) && token.byte(4) == Some(5))
            .count();
    }
    assert_eq!(
        raw_fives, 3,
        "400/1's three engine-generated anonymous names"
    );
    Ok(())
}

#[test]
fn shipped_japanese_rows_use_the_japanese_packet_table() -> io::Result<()> {
    let Some(path) = source_iso("LYCORIS_JAPAN_ISO") else {
        println!("skipped: LYCORIS_JAPAN_ISO is unset");
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Japan);
    for (file, script, packet, raw_mode) in [(500, 4, 5, 2), (402, 1, 5, 2), (513, 2, 4, 6)] {
        let asset = event_asset(&mut assets, file, script, packet)?;
        assert_eq!(asset.table_base, Some(TableBase::Japanese));
        assert_eq!(packet_mode(&asset)?, raw_mode);
    }
    Ok(())
}

#[test]
fn map_slot_six_messages_resolve_on_both_releases() -> io::Result<()> {
    for (name, build, base) in [
        ("LYCORIS_USA_ISO", GameBuild::Usa, TableBase::Japanese),
        ("LYCORIS_JAPAN_ISO", GameBuild::Japan, TableBase::Japanese),
    ] {
        let Some(path) = source_iso(name) else {
            println!("skipped: {name} is absent");
            continue;
        };
        let (mut assets, identified, _) = SourceAssets::open(&path)?;
        assert_eq!(identified, build);
        let asset = assets
            .message_asset(AttachMode::MapMessages, 0, 0, Some(42), (0, 0), 0)?
            .ok_or_else(|| invalid(format!("{name}: map 42 slot-6 packet 0 is absent")))?;
        assert_eq!(
            asset.table_base,
            Some(base),
            "{name}: map 42's slot-6 RMF reads at {base:?}"
        );
        assert!(
            !asset.packet.is_empty(),
            "{name}: the resolved packet carries bytes"
        );
    }
    Ok(())
}
