//! Rebuilding RMF1 containers with packets replaced and appended, on
//! synthetic files in both offset-table layouts.
use lycoris_core::GameBuild;
use lycoris_formats::{
    rmf::{MISSING_PACKET, TableBase},
    rmf_writer::{Layout, rebuild_rmf, table_base_for},
};
use std::io;

/// An empty packet (`word_00`, no speakers, `00 00`), tagged in `word_00`.
fn packet(tag: u32) -> Vec<u8> {
    let mut out = tag.to_le_bytes().to_vec();
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
    out
}

/// A file in `base`'s layout: `slots` index into `packets` (`None` absent),
/// then `block` tile bytes and, in the 0x18 layout, `spacing` bytes.
fn file(
    base: TableBase,
    slots: &[Option<usize>],
    packets: &[Vec<u8>],
    block: &[u8],
    spacing: &[u8],
) -> Vec<u8> {
    let table_end = base.offset() + slots.len() * 4;
    let mut starts = Vec::new();
    let mut at = table_end;
    for packet in packets {
        starts.push(at);
        at += packet.len();
    }
    let area_end = at;
    let length = area_end + block.len() + spacing.len();
    let mut out = b"RMF1".to_vec();
    out.extend_from_slice(&206u32.to_le_bytes());
    out.extend_from_slice(&(block.len() as u32).to_le_bytes());
    out.extend_from_slice(&(area_end as u32).to_le_bytes());
    out.extend_from_slice(&(slots.len() as u32).to_le_bytes());
    if base == TableBase::English {
        let spacing_at = if spacing.is_empty() {
            length
        } else {
            area_end + block.len()
        };
        out.extend_from_slice(&(spacing_at as u32).to_le_bytes());
    }
    for slot in slots {
        let offset = slot.map_or(MISSING_PACKET, |index| starts[index] as u32);
        out.extend_from_slice(&offset.to_le_bytes());
    }
    for packet in packets {
        out.extend_from_slice(packet);
    }
    out.extend_from_slice(block);
    out.extend_from_slice(spacing);
    out
}

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

#[test]
fn no_edits_and_self_replacement_give_the_file_back() -> io::Result<()> {
    for base in [TableBase::English, TableBase::Japanese] {
        let data = file(
            base,
            &[Some(0), None, Some(1), Some(0)],
            &[packet(1), packet(2)],
            &[7; 512],
            &[3, 0, 0, 0],
        );
        let (same, appended) = rebuild_rmf(&data, base, &[], &[])?;
        assert_eq!(same, data);
        assert!(appended.is_empty());
        let (same, _) = rebuild_rmf(&data, base, &[(2, packet(2))], &[])?;
        assert_eq!(same, data);
    }
    Ok(())
}

#[test]
fn a_longer_packet_moves_the_rest_and_the_tail_and_updates_the_header() -> io::Result<()> {
    let base = TableBase::English;
    let data = file(
        base,
        &[Some(0), Some(1), None],
        &[packet(1), packet(2)],
        &[7; 512],
        &[3, 0, 0, 0],
    );
    let old = Layout::parse(&data, base)?;
    let mut longer = packet(9);
    longer.extend_from_slice(&[0x13, 0x00, 0x13, 0x00, 0x00, 0x00]);
    let (new, _) = rebuild_rmf(&data, base, &[(0, longer.clone())], &[])?;
    let layout = Layout::parse(&new, base)?;
    longer.resize(longer.len().next_multiple_of(4), 0);
    assert_eq!(layout.packet(&new, 0), Some(longer.as_slice()));
    assert_eq!(layout.packet(&new, 1), old.packet(&data, 1));
    assert_eq!(layout.offsets[2], None);
    let grown = new.len() - data.len();
    assert_eq!(grown, 8);
    assert_eq!(word(&new, 0x0c) as usize, old.area_end + grown);
    assert_eq!(
        word(&new, 0x14) as usize,
        word(&data, 0x14) as usize + grown
    );
    assert_eq!(&new[layout.area_end..], &data[old.area_end..]);
    assert_eq!(word(&new, 0x08), 512);
    assert_eq!(table_base_for(&new, GameBuild::Usa)?, base);
    Ok(())
}

#[test]
fn appended_packets_take_new_slots_and_the_japanese_table_grows_in_place() -> io::Result<()> {
    let base = TableBase::Japanese;
    let data = file(
        base,
        &[Some(0), Some(1)],
        &[packet(1), packet(2)],
        &[5; 512],
        &[],
    );
    let odd = [packet(5), vec![0x13, 0x00, 0x00]].concat();
    let (new, appended) = rebuild_rmf(&data, base, &[], &[packet(3), odd.clone()])?;
    assert_eq!(appended, [2, 3]);
    let layout = Layout::parse(&new, base)?;
    assert_eq!(layout.count, 4);
    assert_eq!(word(&new, 0x10), 4);
    assert_eq!(layout.packet(&new, 0), Some(packet(1).as_slice()));
    assert_eq!(layout.packet(&new, 2), Some(packet(3).as_slice()));
    let mut padded = odd;
    padded.push(0);
    assert_eq!(layout.packet(&new, 3), Some(padded.as_slice()));
    assert_eq!(&new[layout.area_end..], &[5; 512][..]);
    assert_eq!(table_base_for(&new, GameBuild::Japan)?, base);
    Ok(())
}

#[test]
fn replacing_one_alias_keeps_the_other_and_a_missing_slot_can_be_filled() -> io::Result<()> {
    let base = TableBase::English;
    let data = file(base, &[Some(0), None, Some(0)], &[packet(1)], &[], &[]);
    let (new, _) = rebuild_rmf(&data, base, &[(2, packet(2)), (1, packet(4))], &[])?;
    let layout = Layout::parse(&new, base)?;
    assert_eq!(layout.packet(&new, 0), Some(packet(1).as_slice()));
    assert_eq!(layout.packet(&new, 2), Some(packet(2).as_slice()));
    assert_eq!(layout.packet(&new, 1), Some(packet(4).as_slice()));
    // With no glyph block +0x0C and +0x14 stay the file size.
    assert_eq!(word(&new, 0x0c) as usize, new.len());
    assert_eq!(word(&new, 0x14) as usize, new.len());
    Ok(())
}

#[test]
fn bad_edits_and_broken_headers_are_refused() {
    let base = TableBase::English;
    let data = file(base, &[Some(0)], &[packet(1)], &[], &[]);
    assert!(rebuild_rmf(&data, base, &[(1, packet(2))], &[]).is_err());
    assert!(rebuild_rmf(&data, base, &[(0, packet(2)), (0, packet(3))], &[]).is_err());
    assert!(rebuild_rmf(&data[..0x10], base, &[], &[]).is_err());
    assert!(rebuild_rmf(b"RMF0............................", base, &[], &[]).is_err());
}
