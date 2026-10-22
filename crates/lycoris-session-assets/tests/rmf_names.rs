//! Same-RMF dialogue-name assets: build-qualified packet tables, referenced
//! packets, and the message file's own tile page.
use lycoris_core::GameBuild;
use lycoris_formats::rmf::TableBase;
use lycoris_session_assets::message_asset_from_rmf;
use std::io;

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
