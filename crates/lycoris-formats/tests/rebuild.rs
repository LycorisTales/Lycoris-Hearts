//! Writers for entity files, disc 5, packing files and nested replacements.
use lycoris_core::DiskIndex;
use lycoris_formats::{
    datacenter::DataCenter,
    datacenter_writer::{self, DataCenterWriter, EntityTables},
    kods::{Kods, KodsTable},
    packing, rebuild, slz,
    source::AssetSource,
    vfs::Step,
};
use std::io;

struct Disc5(Vec<u8>);
impl AssetSource for Disc5 {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5)]
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read_range(&self, _: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        Ok(self.0[offset as usize..(offset + length) as usize].to_vec())
    }
}

fn table(control: u32, values: &[u32]) -> Vec<u8> {
    let mut out = b"Kods".to_vec();
    out.extend_from_slice(&(control | values.len() as u32).to_le_bytes());
    for value in values {
        if (control >> 20) & 3 == 1 {
            out.extend_from_slice(&(*value as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

/// An internal Kods of 4-byte-aligned members, shift 2, 16-bit (a group
/// table's shape); `None` members are sentinel slots.
fn internal(members: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut values = Vec::new();
    let mut payload = Vec::new();
    for member in members {
        match member {
            Some(bytes) => {
                values.push((payload.len() / 4) as u32);
                payload.extend_from_slice(bytes);
                payload.resize(payload.len().next_multiple_of(4), 0);
            }
            None => values.push(0xffff),
        }
    }
    let mut out = table(0x0012_0000, &values);
    out.extend(payload);
    out
}

/// Entity 1's tables: kind 0 has entries at sectors 0 and 1, kind 1 is
/// empty, kind 7 is sector 2; three sectors in all.
fn jack_group() -> Vec<u8> {
    let mut members: Vec<Option<Vec<u8>>> = vec![None; 20];
    members[10] = Some(table(0x401b_0000, &[0, 2, 2, 2, 2, 2, 2, 2, 3, 3]));
    members[11] = Some(table(0x401b_0000, &[0, 1, 2]));
    members[18] = Some(table(0x401b_0000, &[0, 1]));
    internal(&members)
}

fn jack_file() -> Vec<u8> {
    [1u8, 2, 7]
        .iter()
        .flat_map(|&fill| std::iter::repeat_n(fill, 2048))
        .collect()
}

fn disc5(groups: &[Vec<u8>; 5]) -> io::Result<Vec<u8>> {
    let mut members = vec![table(0x401b_0000, &[0, 0])];
    members.push(b"other slot".to_vec());
    for group in groups {
        members.push(slz::encode_block(group, 3, false)?);
    }
    members.push(b"tail".to_vec());
    let mut values = Vec::new();
    let mut payload = Vec::new();
    for member in &members {
        values.push((payload.len() / 4) as u32);
        payload.extend_from_slice(member);
        payload.resize(payload.len().next_multiple_of(4), 0);
    }
    let mut out = table(0x0002_0000, &values);
    out.extend(payload);
    out.resize(out.len().next_multiple_of(2048), 0);
    Ok(out)
}

fn empty_group() -> Vec<u8> {
    internal(&[None, None])
}

#[test]
fn entity_entry_grows_and_later_spans_move() -> io::Result<()> {
    let group = jack_group();
    let tables = EntityTables::read(&group, 1)?.ok_or_else(|| io::Error::other("no tables"))?;
    let file = jack_file();
    let (_, before) = datacenter_writer::spans(&tables, file.len() as u64)?;
    assert_eq!(before.len(), 3);
    let same = datacenter_writer::replace_entries(&file, &tables, &[])?;
    assert_eq!(
        (same.file.as_slice(), &same.tables),
        (file.as_slice(), &tables)
    );
    let rebuilt = datacenter_writer::replace_entries(&file, &tables, &[(0, 0, vec![9; 3000])])?;
    assert_eq!(rebuilt.file.len(), 4 * 2048);
    let (regions, after) = datacenter_writer::spans(&rebuilt.tables, rebuilt.file.len() as u64)?;
    let found: Vec<_> = after
        .iter()
        .map(|s| (s.kind, s.entry, s.start, s.end))
        .collect();
    assert_eq!(
        found,
        [(0, 0, 0, 4096), (0, 1, 4096, 6144), (7, 0, 6144, 8192)]
    );
    assert!(
        regions
            .iter()
            .any(|r| (r.kind, r.start, r.end) == (1, 6144, 6144))
    );
    assert_eq!(&rebuilt.file[..3000], &[9; 3000][..]);
    assert!(rebuilt.file[3000..4096].iter().all(|&b| b == 0));
    assert!(rebuilt.file[4096..6144].iter().all(|&b| b == 2));
    assert!(rebuilt.file[6144..].iter().all(|&b| b == 7));
    // Only the moved values change; kind 1 and kind 7 tables are relative.
    assert_eq!(rebuilt.tables.regions.first, [0, 3, 3, 3, 3, 3, 3, 3, 4, 4]);
    assert_eq!(
        rebuilt.tables.kinds[0].as_ref().map(|t| t.first.clone()),
        Some(vec![0, 2, 3])
    );
    assert_eq!(rebuilt.tables.kinds[7], tables.kinds[7]);
    Ok(())
}

#[test]
fn entity_refuses_absent_empty_and_overlapping_entries() -> io::Result<()> {
    let group = jack_group();
    let tables = EntityTables::read(&group, 1)?.ok_or_else(|| io::Error::other("no tables"))?;
    let file = jack_file();
    assert!(datacenter_writer::replace_entries(&file, &tables, &[(0, 5, vec![1])]).is_err());
    let mut empty = tables.clone();
    empty.kinds[0] = Some(KodsTable::read(&table(0x401b_0000, &[0, 0, 2]), 0)?);
    assert!(datacenter_writer::replace_entries(&file, &empty, &[(0, 0, vec![1])]).is_err());
    // Entry 1 starts inside entry 0's span.
    let mut overlap = tables.clone();
    overlap.kinds[0] = Some(KodsTable::read(&table(0x401b_0000, &[0, 2, 1, 2]), 0)?);
    let (_, spans) = datacenter_writer::spans(&overlap, file.len() as u64)?;
    assert!(
        spans
            .iter()
            .any(|s| (s.entry, s.start, s.end) == (0, 0, 4096))
    );
    assert!(datacenter_writer::replace_entries(&file, &overlap, &[(0, 0, vec![1])]).is_err());
    Ok(())
}

#[test]
fn disc5_rewrites_one_group_and_the_decoder_reads_it() -> io::Result<()> {
    let groups = [
        jack_group(),
        empty_group(),
        empty_group(),
        empty_group(),
        empty_group(),
    ];
    let index = disc5(&groups)?;
    let mut writer = DataCenterWriter::new(index.clone(), 1 << 20)?;
    assert_eq!(writer.to_bytes()?, index);
    let tables = writer
        .entity_tables(1)?
        .ok_or_else(|| io::Error::other("no tables"))?;
    let file = jack_file();
    let rebuilt = datacenter_writer::replace_entries(&file, &tables, &[(7, 0, vec![5; 5000])])?;
    writer.set_entity_tables(1, &rebuilt.tables)?;
    let out = writer.to_bytes()?;
    assert_eq!(out.len() % 2048, 0);
    let mut center = DataCenter::load(&Disc5(out.clone()), 1 << 20)?;
    let regions = center.regions(1, rebuilt.file.len() as u64)?;
    let kind7 = regions
        .iter()
        .find(|r| r.kind == 7)
        .ok_or_else(|| io::Error::other("kind 7"))?;
    assert_eq!((kind7.offset, kind7.bytes), (4096, 6144));
    // Disc 5's other slots keep their bytes.
    let old = Kods::parse(&index, 0)?.internal_slices()?;
    let new = Kods::parse(&out, 0)?.internal_slices()?;
    for (a, b) in old.iter().zip(&new).filter(|(a, _)| a.slot <= 1) {
        assert_eq!(
            index[a.offset..a.offset + a.bytes],
            out[b.offset..b.offset + b.bytes]
        );
    }
    // Re-encoding every group keeps every decoded group.
    let mut all = DataCenterWriter::new(index.clone(), 1 << 20)?;
    for group in 0..5 {
        all.mark_changed(group)?;
    }
    let mut check = DataCenterWriter::new(all.to_bytes()?, 1 << 20)?;
    for (group, original) in groups.iter().enumerate() {
        assert_eq!(check.group(group)?, original.as_slice());
    }
    Ok(())
}

#[test]
fn packing_members_aliases_and_growth() -> io::Result<()> {
    assert_eq!(packing::alias(0, 1, 1), 0x0001_0001);
    assert_eq!(packing::alias_parts(0x7014_0001), (7, 0x14, 1));
    // Shift 2, 32-bit, second table: members of 8 and 4 bytes and a terminator.
    let mut file = b"Kods".to_vec();
    file.extend_from_slice(&0x2002_0003u32.to_le_bytes());
    for value in [0u32, 2, 3, 0x0001_0001, 0x7014_0001, 0] {
        file.extend_from_slice(&value.to_le_bytes());
    }
    file.extend_from_slice(b"AAAAAAAABBBB");
    let list = packing::members(&file)?;
    assert_eq!(list.len(), 2);
    assert_eq!(packing::find(&file, 0x7014_0001)?.map(|m| m.slot), Some(1));
    let out = packing::replace_members(&file, &[(0, b"CCCCCCCCCC".to_vec())])?;
    let after = packing::members(&out)?;
    assert_eq!(&out[after[0].start..after[0].end], b"CCCCCCCCCC\0\0");
    assert_eq!(&out[after[1].start..after[1].end], b"BBBB");
    assert_eq!(after[1].alias, 0x7014_0001);
    assert!(packing::replace_members(&file, &[(2, vec![1])]).is_err());
    Ok(())
}

fn segment(magic: &[u8; 4], payload: &[u8], previous: u32, last: bool) -> Vec<u8> {
    let mut out = magic.to_vec();
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&previous.to_le_bytes());
    let next = if last { 0 } else { 16 + payload.len() as u32 };
    out.extend_from_slice(&next.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn nested_replacement_swaps_whole_members_and_refuses_segments() -> io::Result<()> {
    let mut chain = segment(b"FPS\0", &[1; 40], 0, false);
    chain.extend(segment(b"FSS\0", &[2; 24], 56, true));
    let block = slz::encode_block(&chain, 3, false)?;
    let entry = internal(&[
        Some(b"RCAD".to_vec()),
        Some(block.clone()),
        Some(b"RTA!".to_vec()),
    ]);
    let member = [Step::Internal(1)];
    let decompressed = [Step::Internal(1), Step::Decompress(0)];
    assert_eq!(rebuild::read_nested(&entry, &decompressed, 1 << 20)?, chain);
    let others = |out: &[u8]| -> io::Result<()> {
        assert_eq!(
            rebuild::read_nested(out, &[Step::Internal(0)], 1 << 20)?,
            b"RCAD"
        );
        assert_eq!(
            rebuild::read_nested(out, &[Step::Internal(2)], 1 << 20)?,
            b"RTA!"
        );
        Ok(())
    };
    // A whole member as stored (another model's SLZ block), longer than the old one.
    let mut donor = segment(b"FPS\0", &[3; 100], 0, false);
    donor.extend(segment(b"IDOM", &[4; 8], 116, false));
    donor.extend(segment(b"FSS\0", &[5; 24], 24, true));
    let donor_block = slz::encode_block(&donor, 2, false)?;
    let out = rebuild::replace_nested(&entry, &member, &donor_block, 1 << 20)?;
    assert_eq!(
        rebuild::read_nested(&out, &member, 1 << 20)?[..donor_block.len()],
        donor_block[..]
    );
    assert_eq!(rebuild::read_nested(&out, &decompressed, 1 << 20)?, donor);
    others(&out)?;
    // The same member supplied decompressed: re-encoded in the stored block's mode.
    let out = rebuild::replace_nested(&entry, &decompressed, &donor, 1 << 20)?;
    assert_eq!(rebuild::read_nested(&out, &decompressed, 1 << 20)?, donor);
    let stored = rebuild::read_nested(&out, &member, 1 << 20)?;
    assert_eq!(slz::Header::parse(&stored)?.mode, 3);
    others(&out)?;
    // Nothing inside a member is replaced on its own.
    let segment_step = [Step::Internal(1), Step::Decompress(0), Step::Segment(0)];
    assert!(rebuild::replace_nested(&entry, &segment_step, &donor[..116], 1 << 20).is_err());
    assert!(rebuild::read_nested(&entry, &segment_step, 1 << 20).is_err());
    Ok(())
}
