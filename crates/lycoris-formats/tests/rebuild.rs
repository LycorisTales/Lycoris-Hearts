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
fn a_new_entity_entry_goes_at_the_end_of_its_kind() -> io::Result<()> {
    use lycoris_formats::datacenter_writer::plan_add_entry;
    let group = jack_group();
    let tables = EntityTables::read(&group, 1)?.ok_or_else(|| io::Error::other("no tables"))?;
    let file = jack_file();
    // Kind 0 has entries 0 and 1; add entry 3 (2 becomes an empty gap).
    let plan = plan_add_entry(file.len() as u64, &tables, 0, 3, &[9; 3000])?;
    let contents: Vec<&[u8]> = plan.contents.iter().map(Vec::as_slice).collect();
    let rebuilt = lycoris_formats::kods::apply_splices(&file, &plan.splices, &contents)?;
    assert_eq!(rebuilt.len(), file.len() + 4096);
    let (_, spans) = datacenter_writer::spans(&plan.tables, rebuilt.len() as u64)?;
    let find = |kind: usize, entry: usize| {
        spans
            .iter()
            .find(|s| s.kind == kind && s.entry == entry)
            .copied()
    };
    let new = find(0, 3).ok_or_else(|| io::Error::other("no entry 3"))?;
    assert_eq!((new.start, new.end), (4096, 8192));
    assert_eq!(&rebuilt[4096..7096], &[9u8; 3000][..]);
    let gap = find(0, 2).ok_or_else(|| io::Error::other("no entry 2"))?;
    assert_eq!(gap.start, gap.end, "the gap is empty");
    // Entries 0 and 1 stay; kind 7 moved after the new entry with its bytes.
    assert_eq!(find(0, 0).map(|s| (s.start, s.end)), Some((0, 2048)));
    assert_eq!(find(0, 1).map(|s| (s.start, s.end)), Some((2048, 4096)));
    let seven = find(7, 0).ok_or_else(|| io::Error::other("no kind 7"))?;
    assert_eq!(
        &rebuilt[seven.start as usize..seven.end as usize],
        &[7u8; 2048][..]
    );
    // Refused: a number the kind has, and a kind whose region holds bytes
    // no table lists.
    assert!(plan_add_entry(file.len() as u64, &tables, 0, 1, b"x").is_err());
    let mut unlisted = tables.clone();
    unlisted.kinds[7] = None;
    assert!(plan_add_entry(file.len() as u64, &unlisted, 7, 1, b"x").is_err());
    // A kind with an empty region and no table gets one.
    let plan = plan_add_entry(file.len() as u64, &tables, 1, 0, b"x")?;
    assert_eq!(
        plan.tables.kinds[1].as_ref().map(|t| t.first.clone()),
        Some(vec![0, 1])
    );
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
    // The same member supplied decompressed: stored (mode 0), never compressed.
    let out = rebuild::replace_nested(&entry, &decompressed, &donor, 1 << 20)?;
    assert_eq!(rebuild::read_nested(&out, &decompressed, 1 << 20)?, donor);
    let stored = rebuild::read_nested(&out, &member, 1 << 20)?;
    assert_eq!(slz::Header::parse(&stored)?.mode, 0);
    others(&out)?;
    // Nothing inside a member is replaced on its own.
    let segment_step = [Step::Internal(1), Step::Decompress(0), Step::Segment(0)];
    assert!(rebuild::replace_nested(&entry, &segment_step, &donor[..116], 1 << 20).is_err());
    assert!(rebuild::read_nested(&entry, &segment_step, 1 << 20).is_err());
    Ok(())
}

mod spliced_members {
    use super::{disc5, empty_group, internal, jack_file, jack_group};
    use lycoris_core::DiskIndex;
    use lycoris_formats::{
        kods::{self, Kods},
        packing::{self, PackIndex},
        rebuild::{self, ReplaceOptions},
        source::{self, AssetSource, SourceLayer},
        spliced::SplicedFile,
    };
    use std::{collections::BTreeMap, io, path::Path, sync::Arc};

    struct Discs(BTreeMap<u32, Vec<u8>>);
    impl AssetSource for Discs {
        fn indices(&self) -> Vec<DiskIndex> {
            self.0.keys().map(|&disk| DiskIndex(disk)).collect()
        }
        fn size(&self, index: DiskIndex) -> io::Result<u64> {
            self.0
                .get(&index.0)
                .map(|bytes| bytes.len() as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing disc"))
        }
        fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            let bytes = self
                .0
                .get(&index.0)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing disc"))?;
            Ok(bytes[offset as usize..(offset + length) as usize].to_vec())
        }
    }

    /// A pack holding one member (`member`) under `alias`.
    fn pack(alias: u32, member: &[u8]) -> Vec<u8> {
        let mut out = b"Kods".to_vec();
        out.extend_from_slice(&0x2002_0002u32.to_le_bytes());
        for value in [0, (member.len() / 4) as u32, alias, 0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(member);
        out
    }

    fn discs() -> io::Result<Discs> {
        let groups = [
            jack_group(),
            empty_group(),
            empty_group(),
            empty_group(),
            empty_group(),
        ];
        let alias = packing::alias(0, 0, 1);
        Ok(Discs(BTreeMap::from([
            (5, disc5(&groups)?),
            (1207, jack_file()),
            // An exact copy of entity 1 entry 0.0, and a variant of it.
            (2426, pack(alias, &[1; 2048])),
            (2427, pack(alias, &[9; 2048])),
        ])))
    }

    fn apply(source: &Discs, rebuild: rebuild::Rebuild) -> io::Result<BTreeMap<u32, Vec<u8>>> {
        let mut files = BTreeMap::new();
        for change in rebuild.changes {
            let spliced = SplicedFile::identity(source.size(change.disk)?)
                .splice(&change.splices, change.contents)?;
            let len = spliced.len();
            files.insert(change.disk.0, spliced.read(source, change.disk, 0, len)?);
        }
        Ok(files)
    }

    fn member(file: &[u8], slot: usize) -> io::Result<Vec<u8>> {
        let found = packing::members(file)?
            .into_iter()
            .find(|member| member.slot == slot)
            .ok_or_else(|| io::Error::other("no member"))?;
        Ok(file[found.start..found.end].to_vec())
    }

    #[test]
    fn spliced_files_compose_and_read_across_parts() -> io::Result<()> {
        let base = Discs(BTreeMap::from([(7, (0u8..100).collect::<Vec<_>>())]));
        let identity = SplicedFile::identity(100);
        assert_eq!(
            identity.read(&base, DiskIndex(7), 10, 5)?,
            [10, 11, 12, 13, 14]
        );
        let splice = |start, end, len| kods::Splice { start, end, len };
        let once = identity.splice(&[splice(20, 30, 3)], vec![Arc::from(vec![200, 201, 202])])?;
        assert_eq!(once.len(), 93);
        assert_eq!(
            once.read(&base, DiskIndex(7), 18, 6)?,
            [18, 19, 200, 201, 202, 30]
        );
        // A second edit inside the bytes the first one added, and one in the base after it.
        let twice = once.splice(
            &[splice(21, 22, 2), splice(40, 41, 0)],
            vec![Arc::from(vec![7, 7]), Arc::from(Vec::new())],
        )?;
        assert_eq!(twice.len(), 93);
        assert_eq!(
            twice.read(&base, DiskIndex(7), 19, 6)?,
            [19, 200, 7, 7, 202, 30]
        );
        assert_eq!(twice.read(&base, DiskIndex(7), 39, 3)?, [45, 46, 48]);
        assert_eq!(twice.owned_bytes(), 4);
        assert!(twice.read(&base, DiskIndex(7), 90, 4).is_err());
        assert!(
            once.splice(&[splice(5, 4, 0)], vec![Arc::from(Vec::new())])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_shared_slot_gets_its_own_copy() -> io::Result<()> {
        // Slots 1 and 2 share "BBBB"; slot 4 points at the end (an empty member).
        let mut bytes = internal(&[
            Some(b"AAAA".to_vec()),
            Some(b"BBBB".to_vec()),
            None,
            Some(b"CCCC".to_vec()),
            None,
        ]);
        let table_len = 8 + 5 * 2;
        for (slot, value) in [0u16, 1, 1, 2, 3].iter().enumerate() {
            bytes[8 + slot * 2..10 + slot * 2].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(bytes.len(), table_len + 12);
        let (splices, contents) = kods::replace_slot_splices(&bytes, 1, b"XXXXXX".to_vec())?;
        let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
        let out = kods::apply_splices(&bytes, &splices, &contents)?;
        let kods = Kods::parse(&out, 0)?;
        let read = |slot: usize| -> io::Result<Vec<u8>> {
            let offset = kods
                .internal_address(slot)?
                .ok_or_else(|| io::Error::other("absent"))?;
            Ok(out[offset..].to_vec())
        };
        assert_eq!(read(0)?[..4], *b"AAAA");
        assert_eq!(read(2)?[..4], *b"BBBB");
        assert_eq!(read(3)?[..4], *b"CCCC");
        assert_eq!(read(1)?, b"XXXXXX\0\0");
        assert!(read(4)?.is_empty(), "the end pointer moves to the new end");
        // An unshared slot is replaced in place.
        let (splices, contents) = kods::replace_slot_splices(&bytes, 0, b"ZZZZ".to_vec())?;
        let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
        let out = kods::apply_splices(&bytes, &splices, &contents)?;
        assert_eq!(out.len(), bytes.len());
        assert_eq!(&out[table_len..table_len + 4], b"ZZZZ");
        Ok(())
    }

    #[test]
    fn packed_copies_follow_the_entry_unless_variants_are_kept() -> io::Result<()> {
        let source = discs()?;
        let packs = PackIndex::build(&source)?;
        let alias = packing::alias(0, 0, 1);
        assert_eq!(
            packs.copies(alias),
            [(DiskIndex(2426), 0), (DiskIndex(2427), 0)]
        );
        let address = "1207#0.0".parse()?;
        let piece = vec![7u8; 3000];
        let mut new_entry = piece.clone();
        new_entry.resize(4096, 0);
        let rebuild = rebuild::replace_at(
            &source,
            &address,
            &piece,
            &ReplaceOptions {
                keep_pack_variants: false,
                packs: Some(&packs),
            },
            1 << 20,
        )?;
        assert!(
            rebuild
                .notes
                .iter()
                .any(|note| note.contains("overwrote pack disc 2427"))
        );
        let files = apply(&source, rebuild)?;
        assert_eq!(&files[&1207][..4096], new_entry.as_slice());
        assert!(files.contains_key(&5), "the layout moved");
        assert_eq!(member(&files[&2426], 0)?, new_entry);
        assert_eq!(member(&files[&2427], 0)?, new_entry);
        // Keeping variants leaves the differing copy alone.
        let rebuild = rebuild::replace_at(
            &source,
            &address,
            &piece,
            &ReplaceOptions {
                keep_pack_variants: true,
                packs: Some(&packs),
            },
            1 << 20,
        )?;
        assert!(
            rebuild
                .notes
                .iter()
                .any(|note| note.contains("kept pack disc 2427"))
        );
        let files = apply(&source, rebuild)?;
        assert_eq!(member(&files[&2426], 0)?, new_entry);
        assert!(!files.contains_key(&2427));
        Ok(())
    }

    #[test]
    fn raw_pieces_for_slz_members_are_stored_not_compressed() -> io::Result<()> {
        let raw: Vec<u8> = (0..200u8).collect();
        let original = lycoris_formats::slz::encode_block(&[5; 64], 3, true)?;
        let entry = internal(&[Some(b"RCAD".to_vec()), Some(original)]);
        let steps = [lycoris_formats::vfs::Step::Internal(1)];
        let out = rebuild::replace_nested(&entry, &steps, &raw, 1 << 20)?;
        let stored = rebuild::read_nested(&out, &steps, 1 << 20)?;
        let header = lycoris_formats::slz::Header::parse(&stored)?;
        assert_eq!((header.mode, header.encrypted), (0, true));
        assert_eq!(
            lycoris_formats::slz::decode_chain(&stored, 1 << 20, 4)?,
            vec![raw]
        );
        Ok(())
    }

    struct Marker;
    struct MarkedSource;
    impl AssetSource for MarkedSource {
        fn indices(&self) -> Vec<DiskIndex> {
            Vec::new()
        }
        fn size(&self, _: DiskIndex) -> io::Result<u64> {
            Ok(4242)
        }
        fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            Ok(Vec::new())
        }
    }
    impl SourceLayer for Marker {
        fn wrap(
            &self,
            path: &Path,
            base: Box<dyn AssetSource>,
        ) -> io::Result<Box<dyn AssetSource>> {
            if path.ends_with("lycoris-layer-test-wrapped") {
                Ok(Box::new(MarkedSource))
            } else {
                Ok(base)
            }
        }
    }

    #[test]
    fn the_layer_wraps_open_source_but_not_open_base_source() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("lycoris-layer-test-{}", std::process::id()));
        let wrapped = root.join("lycoris-layer-test-wrapped");
        std::fs::create_dir_all(&wrapped)?;
        std::fs::write(wrapped.join("5"), [1, 2, 3])?;
        let previous = source::install_layer(Some(Arc::new(Marker)));
        let result = (|| -> io::Result<()> {
            let modded = source::open_source(&wrapped, 1 << 20)?;
            assert_eq!(modded.size(DiskIndex(5))?, 4242);
            let base = source::open_base_source(&wrapped, 1 << 20)?;
            assert_eq!(base.size(DiskIndex(5))?, 3);
            Ok(())
        })();
        source::install_layer(previous);
        std::fs::remove_dir_all(&root)?;
        result
    }
}

mod clips_and_banks {
    use super::table;
    use lycoris_core::DiskIndex;
    use lycoris_formats::{
        rebuild::{self, ReplaceOptions, Target},
        seqw::{SOUND_KINDS, SoundIndex},
        slz,
        source::AssetSource,
        spliced::SplicedFile,
        vfs::Step,
    };
    use std::{collections::BTreeMap, io};

    #[derive(Clone)]
    struct Discs(BTreeMap<u32, Vec<u8>>);
    impl AssetSource for Discs {
        fn indices(&self) -> Vec<DiskIndex> {
            self.0.keys().map(|&disk| DiskIndex(disk)).collect()
        }
        fn size(&self, index: DiskIndex) -> io::Result<u64> {
            self.0
                .get(&index.0)
                .map(|bytes| bytes.len() as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing disc"))
        }
        fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            let bytes = self
                .0
                .get(&index.0)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing disc"))?;
            Ok(bytes[offset as usize..(offset + length) as usize].to_vec())
        }
    }

    /// `source` with `rebuild` applied.
    fn apply(source: &Discs, rebuild: rebuild::Rebuild) -> io::Result<Discs> {
        let mut out = source.clone();
        for change in rebuild.changes {
            let spliced = SplicedFile::identity(source.size(change.disk)?)
                .splice(&change.splices, change.contents)?;
            let len = spliced.len();
            out.0
                .insert(change.disk.0, spliced.read(source, change.disk, 0, len)?);
        }
        Ok(out)
    }

    /// An external table (shift 11, alias table) over sector offsets.
    fn external(offsets: &[u32], aliases: &[u32]) -> Vec<u8> {
        let mut values = offsets.to_vec();
        values.extend_from_slice(aliases);
        let mut out = table(0x200b_0000, &values);
        // `table` counts every value; the count is the slot count.
        out[4..8].copy_from_slice(&(0x200b_0000u32 | offsets.len() as u32).to_le_bytes());
        out
    }

    /// Disc 5: a root Kods of 32 entries; entry 11 indexes texture bank 0
    /// (disc 189) and entry 26 sound kind 4 (disc 179).
    fn discs() -> io::Result<Discs> {
        let mut members: Vec<Vec<u8>> = (0..32u8).map(|entry| vec![entry; 8]).collect();
        // Kind 4: alias 100 is sector 0, 200 sectors 1-2, 300 empty, 400
        // sector 3; 500 repeats 400's alias after it.
        members[26] = external(&[0, 1, 3, 3, 4, 5], &[100, 200, 300, 400, 400, 0]);
        // Bank 0: member 0 is sector 0, member 1 is sectors 1-2 (an SLZ page).
        members[11] = external(&[0, 1, 3], &[0, 0, 0]);
        let mut values = Vec::new();
        let mut payload = Vec::new();
        for member in &members {
            values.push((payload.len() / 4) as u32);
            payload.extend_from_slice(member);
            payload.resize(payload.len().next_multiple_of(4), 0);
        }
        let mut disc5 = table(0x0002_0000, &values);
        disc5.extend(payload);
        disc5.resize(disc5.len().next_multiple_of(2048), 0);

        let mut sounds = Vec::new();
        for (fill, sectors) in [(0xa0u8, 1usize), (0xb0, 2), (0xd0, 1), (0xe0, 1)] {
            sounds.extend(std::iter::repeat_n(fill, sectors * 2048));
        }
        let mut bank = vec![0x11u8; 2048];
        let mut page = slz::encode_block(b"original FIS page", 1, false)?;
        page.resize(4096, 0);
        bank.extend(page);
        Ok(Discs(BTreeMap::from([
            (5, disc5),
            (179, sounds),
            (189, bank),
            (1207, vec![0; 2048]),
        ])))
    }

    fn kind4() -> &'static lycoris_formats::seqw::SoundKind {
        SOUND_KINDS.iter().find(|kind| kind.kind == 4).unwrap()
    }

    /// The bytes of alias `alias` of kind 4, read like `GetSoundDatas`.
    fn clip(source: &Discs, alias: u32) -> io::Result<Vec<u8>> {
        let index = SoundIndex::load(source, 1 << 20)?;
        let table = index.table(kind4())?;
        let size = source.size(table.disk())?;
        let span = table
            .span(table.slot_of(alias)?, size)?
            .ok_or_else(|| io::Error::other("empty"))?;
        source.read_range(table.disk(), span.start, span.end - span.start)
    }

    #[test]
    fn targets_parse_and_print() -> io::Result<()> {
        for text in ["sound:3/501012", "190@3~0", "190@3", "1207#0.1/1~0", "45"] {
            let target: Target = text.parse()?;
            assert_eq!(target.to_string(), text);
        }
        assert_eq!(
            "sound:4/200".parse::<Target>()?,
            Target::Sound {
                kind: 4,
                alias: 200
            }
        );
        assert_eq!(
            "190@3~0".parse::<Target>()?,
            Target::External {
                disk: DiskIndex(190),
                member: 3,
                steps: vec![Step::Decompress(0)]
            }
        );
        for bad in ["sound:9/1", "sound:3", "sound:a/1", "@3", "190@", "190@3#0"] {
            assert!(bad.parse::<Target>().is_err(), "{bad}");
        }
        assert_eq!(rebuild::external_table_entry(DiskIndex(179)), Some(26));
        assert_eq!(rebuild::external_table_entry(DiskIndex(189)), Some(11));
        assert_eq!(rebuild::external_table_entry(DiskIndex(202)), None);
        Ok(())
    }

    #[test]
    fn a_sound_clip_grows_and_later_clips_move() -> io::Result<()> {
        let source = discs()?;
        let piece = vec![0x5a; 5000];
        let target: Target = "sound:4/200".parse()?;
        let rebuild = rebuild::replace_target(
            &source,
            &target,
            &piece,
            &ReplaceOptions::default(),
            1 << 20,
        )?;
        let modded = apply(&source, rebuild)?;
        // Disc 5 keeps its length: only the table's values changed.
        assert_eq!(modded.0[&5].len(), source.0[&5].len());
        assert_eq!(modded.0[&179].len(), source.0[&179].len() + 2048);
        let mut expected = piece.clone();
        expected.resize(6144, 0);
        assert_eq!(clip(&modded, 200)?, expected);
        assert_eq!(clip(&modded, 100)?, clip(&source, 100)?);
        // The first slot with alias 400 wins, before and after.
        assert_eq!(clip(&modded, 400)?, vec![0xd0; 2048]);
        let index = SoundIndex::load(&modded, 1 << 20)?;
        let table = index.table(kind4())?;
        let size = modded.size(table.disk())?;
        // The empty slot stays empty, at its moved place; the last clip ends
        // at the file's end.
        assert_eq!(table.span(2, size)?, Some(8192..8192));
        assert_eq!(table.span(4, size)?, Some(10240..12288));
        assert_eq!(size, 12288);
        // The same clip by slot.
        let by_slot = rebuild::replace_target(
            &source,
            &"179@1".parse()?,
            &piece,
            &ReplaceOptions::default(),
            1 << 20,
        )?;
        assert_eq!(apply(&source, by_slot)?.0, modded.0);
        Ok(())
    }

    #[test]
    fn empty_missing_and_whole_indexed_files_are_refused() -> io::Result<()> {
        let source = discs()?;
        let options = ReplaceOptions::default();
        for target in ["sound:4/300", "sound:4/999", "179@5", "189@7"] {
            let target: Target = target.parse()?;
            assert!(
                rebuild::replace_target(&source, &target, b"x", &options, 1 << 20).is_err(),
                "{target}"
            );
        }
        // Disc 5 holds these files' layout: never replaced whole or in place.
        for target in ["179", "189", "189/1", "1207", "1207/1"] {
            let target: Target = target.parse()?;
            let error = rebuild::replace_target(&source, &target, b"x", &options, 1 << 20)
                .expect_err(target.to_string().as_str());
            assert!(error.to_string().contains("disc 5"), "{target}: {error}");
        }
        Ok(())
    }

    #[test]
    fn a_new_sound_clip_is_added_before_the_terminator() -> io::Result<()> {
        let source = discs()?;
        let piece = vec![0x77; 3000];
        let rebuild = rebuild::add_sound(&source, 4, 777, &piece, 1 << 20)?;
        let modded = apply(&source, rebuild)?;
        let mut expected = piece.clone();
        expected.resize(4096, 0);
        assert_eq!(clip(&modded, 777)?, expected);
        for alias in [100, 200, 400] {
            assert_eq!(
                clip(&modded, alias)?,
                clip(&source, alias)?,
                "alias {alias}"
            );
        }
        // Disc 5 grew by the slot (offset and alias words); the texture
        // table after it still reads.
        assert_eq!(modded.0[&5].len(), source.0[&5].len() + 8);
        let index = &modded.0[&5];
        let top = lycoris_formats::kods::Kods::parse(index, 0)?;
        let bank = lycoris_formats::kods::Kods::parse(index, top.internal_address(11)?.unwrap())?;
        assert_eq!(
            bank.external_span(1, modded.size(DiskIndex(189))?)?,
            Some(2048..6144)
        );
        // An alias the kind has is a replacement, not an addition.
        assert!(rebuild::add_sound(&source, 4, 200, &piece, 1 << 20).is_err());
        Ok(())
    }

    #[test]
    fn a_texture_bank_member_is_replaced_decompressed() -> io::Result<()> {
        let source = discs()?;
        let target: Target = "189@1~0".parse()?;
        let rebuild = rebuild::replace_target(
            &source,
            &target,
            b"a new FIS page",
            &ReplaceOptions::default(),
            1 << 20,
        )?;
        let modded = apply(&source, rebuild)?;
        let bank = &modded.0[&189];
        assert_eq!(&bank[..2048], &source.0[&189][..2048]);
        let blocks = slz::decode_chain(&bank[2048..], 1 << 20, 4)?;
        assert_eq!(blocks, vec![b"a new FIS page".to_vec()]);
        // Stored (mode 0), never compressed by the port.
        assert_eq!(slz::Header::parse(&bank[2048..])?.mode, 0);
        Ok(())
    }
}

/// New members of indexed files, new internal slots, message files
/// in disc 204 and battle-set tables for characters without one.
mod added_members {
    use super::{disc5, empty_group, jack_file, jack_group, table};
    use lycoris_core::DiskIndex;
    use lycoris_formats::{
        datacenter::DataCenter,
        datacenter_writer::DataCenterWriter,
        kods::{Kods, KodsTable},
        rebuild::{self, ReplaceOptions, Target},
        slz,
        source::AssetSource,
        spliced::SplicedFile,
    };
    use std::{collections::BTreeMap, io};

    #[derive(Clone, Debug)]
    struct Discs(BTreeMap<u32, Vec<u8>>);
    impl AssetSource for Discs {
        fn indices(&self) -> Vec<DiskIndex> {
            self.0.keys().map(|&disk| DiskIndex(disk)).collect()
        }
        fn size(&self, index: DiskIndex) -> io::Result<u64> {
            self.0
                .get(&index.0)
                .map(|bytes| bytes.len() as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing disc"))
        }
        fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            let bytes = self
                .0
                .get(&index.0)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing disc"))?;
            Ok(bytes[offset as usize..(offset + length) as usize].to_vec())
        }
    }

    fn apply(source: &Discs, rebuild: rebuild::Rebuild) -> io::Result<Discs> {
        let mut out = source.clone();
        for change in rebuild.changes {
            let spliced = SplicedFile::identity(source.size(change.disk)?)
                .splice(&change.splices, change.contents)?;
            let len = spliced.len();
            out.0
                .insert(change.disk.0, spliced.read(source, change.disk, 0, len)?);
        }
        Ok(out)
    }

    fn sectors(fills: &[(u8, usize)]) -> Vec<u8> {
        fills
            .iter()
            .flat_map(|&(fill, count)| std::iter::repeat_n(fill, count * 2048))
            .collect()
    }

    /// A Kods header whose count is `count` (the `table` helper counts every
    /// value, second-table values included).
    fn header(control: u32, values: &[u32], count: usize) -> Vec<u8> {
        let mut out = table(control, values);
        out[4..8].copy_from_slice(&(control | count as u32).to_le_bytes());
        out
    }

    /// An event's outer Kods (width 4, shift 2): slot 0 a sentinel, then the
    /// scripts, each an SLZ block; the member is padded to a sector.
    fn event(scripts: &[&[u8]]) -> io::Result<Vec<u8>> {
        let mut values = vec![0xffff_ffffu32];
        let mut payload = Vec::new();
        for script in scripts {
            values.push((payload.len() / 4) as u32);
            payload.extend(slz::encode_block(script, 0, false)?);
            payload.resize(payload.len().next_multiple_of(4), 0);
        }
        let mut out = header(0x0002_0000, &values, values.len());
        out.extend(payload);
        out.resize(out.len().next_multiple_of(2048), 0);
        Ok(out)
    }

    /// Disc 5 with: entry 0 the event table of disc 186 (members 0 and 2
    /// hold events, 1 is empty), entry 1 the message table of disc 204
    /// (16-bit, members 0 to 2), entry 11 texture bank 0 (disc 189, with an
    /// alias table), and the entity groups (Jack) at entries 2 to 6.
    fn discs() -> io::Result<Discs> {
        let groups = [
            jack_group(),
            empty_group(),
            empty_group(),
            empty_group(),
            empty_group(),
        ];
        let entity_index = disc5(&groups)?;
        let root = Kods::parse(&entity_index, 0)?;
        let mut members: Vec<Vec<u8>> = (0..32u8).map(|entry| vec![entry; 8]).collect();
        for member in root.internal_slices()? {
            if (2..7).contains(&member.slot) {
                members[member.slot] =
                    entity_index[member.offset..member.offset + member.bytes].to_vec();
            }
        }
        let event_a = event(&[b"script A1", b"script A2"])?;
        let event_c = event(&[b"script C1"])?;
        let a_sectors = (event_a.len() / 2048) as u32;
        let c_sectors = (event_c.len() / 2048) as u32;
        members[0] = header(
            0x000b_0000,
            &[0, a_sectors, a_sectors, a_sectors + c_sectors],
            4,
        );
        members[1] = header(0x001b_0000, &[0, 1, 3, 4], 4);
        members[11] = header(0x200b_0000, &[0, 1, 2, 0x11, 0x22, 0], 3);
        let mut values = Vec::new();
        let mut payload = Vec::new();
        for member in &members {
            values.push((payload.len() / 4) as u32);
            payload.extend_from_slice(member);
            payload.resize(payload.len().next_multiple_of(4), 0);
        }
        let mut index = header(0x0002_0000, &values, values.len());
        index.extend(payload);
        index.resize(index.len().next_multiple_of(2048), 0);
        let mut events = event_a;
        events.extend(event_c);
        Ok(Discs(BTreeMap::from([
            (5, index),
            (186, events),
            (189, sectors(&[(0x11, 1), (0x22, 1)])),
            (204, sectors(&[(0x40, 1), (0x41, 2), (0x42, 1)])),
            (1207, jack_file()),
        ])))
    }

    fn read(source: &Discs, target: &str) -> io::Result<Vec<u8>> {
        rebuild::read_target(source, &target.parse()?, 1 << 20)
    }

    fn add(source: &Discs, target: &str, piece: &[u8], alias: Option<u32>) -> io::Result<Discs> {
        let rebuild = rebuild::add_target(
            source,
            &target.parse()?,
            piece,
            alias,
            &ReplaceOptions::default(),
            1 << 20,
        )?;
        apply(source, rebuild)
    }

    fn padded(piece: &[u8], to: usize) -> Vec<u8> {
        let mut out = piece.to_vec();
        out.resize(out.len().next_multiple_of(to), 0);
        out
    }

    #[test]
    fn a_member_past_the_table_grows_it_and_reads_back() -> io::Result<()> {
        let source = discs()?;
        let unchanged = ["186@0", "186@2", "204@1", "189@1", "1207#7.0"];
        let error = read(&source, "186@9")
            .err()
            .ok_or_else(|| io::Error::other("past the end"))?;
        assert!(error.to_string().contains("[[add]]"), "{error}");
        let piece = vec![0x99; 3000];
        let modded = add(&source, "186@9", &piece, None)?;
        assert_eq!(read(&modded, "186@9")?, padded(&piece, 2048));
        for target in unchanged {
            assert_eq!(read(&modded, target)?, read(&source, target)?, "{target}");
        }
        // Members 3 to 8 are empty, at the old end; the table ends at the
        // new end of the file.
        let index = &modded.0[&5];
        let base = Kods::parse(index, 0)?
            .internal_address(0)?
            .ok_or_else(|| io::Error::other("no event table"))?;
        let events = KodsTable::read(index, base)?;
        assert_eq!(events.first.len(), 11);
        let end = (source.0[&186].len() / 2048) as u32;
        assert!(events.first[3..=9].iter().all(|&value| value == end));
        assert_eq!(events.first[10], end + 2);
        assert_eq!(modded.0[&186].len(), source.0[&186].len() + 4096);
        for empty in 3..9 {
            let error = read(&modded, &format!("186@{empty}"))
                .err()
                .ok_or_else(|| io::Error::other("empty"))?;
            assert!(error.to_string().contains("empty"), "{error}");
        }
        // A second add fills an empty member inside the grown table.
        let again = add(&modded, "186@4", b"four", None)?;
        assert_eq!(read(&again, "186@4")?, padded(b"four", 2048));
        assert_eq!(read(&again, "186@9")?, padded(&piece, 2048));
        assert!(read(&again, "186@3").is_err() && read(&again, "186@5").is_err());
        // A member holding bytes is refused.
        let error = add(&source, "186@0", b"x", None)
            .err()
            .ok_or_else(|| io::Error::other("holds bytes"))?;
        assert!(error.to_string().contains("replace"), "{error}");
        Ok(())
    }

    #[test]
    fn an_empty_member_inside_the_table_is_filled() -> io::Result<()> {
        let source = discs()?;
        assert!(read(&source, "186@1").is_err());
        let piece = vec![0x55; 5000];
        let modded = add(&source, "186@1", &piece, None)?;
        assert_eq!(read(&modded, "186@1")?, padded(&piece, 2048));
        assert_eq!(read(&modded, "186@0")?, read(&source, "186@0")?);
        assert_eq!(read(&modded, "186@2")?, read(&source, "186@2")?);
        assert_eq!(modded.0[&186].len(), source.0[&186].len() + 6144);
        Ok(())
    }

    #[test]
    fn a_new_script_grows_the_event_and_reads_back() -> io::Result<()> {
        let source = discs()?;
        // Stored as given (an SLZ block), and decompressed (`~0`).
        let block = slz::encode_block(b"script A3", 0, false)?;
        let modded = add(&source, "186@0/3", &block, None)?;
        assert_eq!(&read(&modded, "186@0/3")?[..block.len()], block.as_slice());
        assert_eq!(read(&modded, "186@0/3~0")?, b"script A3");
        for target in ["186@0/1~0", "186@0/2~0", "186@2/1~0"] {
            assert_eq!(read(&modded, target)?, read(&source, target)?, "{target}");
        }
        let decoded = add(&modded, "186@0/5~0", b"script A5", None)?;
        assert_eq!(read(&decoded, "186@0/5~0")?, b"script A5");
        assert_eq!(read(&decoded, "186@0/3~0")?, b"script A3");
        assert!(read(&decoded, "186@0/4").is_err(), "slot 4 is a sentinel");
        let stored = slz::Header::parse(&read(&decoded, "186@0/5")?)?;
        assert_eq!((stored.mode, stored.encrypted), (0, false));
        // A slot holding a script is refused; so is a compressed parent.
        assert!(add(&source, "186@0/1", &block, None).is_err());
        let error = add(&source, "186@0/1/0", b"x", None)
            .err()
            .ok_or_else(|| io::Error::other("compressed"))?;
        assert!(error.to_string().contains("~0"), "{error}");
        Ok(())
    }

    #[test]
    fn message_files_of_disc_204_are_members() -> io::Result<()> {
        let source = discs()?;
        assert_eq!(rebuild::external_table_entry(DiskIndex(204)), Some(1));
        assert!(rebuild::indexed_by_disc5(DiskIndex(204)));
        assert_eq!(read(&source, "204@1")?, vec![0x41; 4096]);
        let options = ReplaceOptions::default();
        let rebuilt = rebuild::replace_target(
            &source,
            &"204@1".parse::<Target>()?,
            &[0x77; 7000],
            &options,
            1 << 20,
        )?;
        let modded = apply(&source, rebuilt)?;
        assert_eq!(read(&modded, "204@1")?, padded(&[0x77; 7000], 2048));
        assert_eq!(read(&modded, "204@0")?, vec![0x40; 2048]);
        assert_eq!(read(&modded, "204@2")?, vec![0x42; 2048]);
        // Disc 5 indexes 204, so it is never replaced whole.
        let error = rebuild::replace_target(&source, &"204".parse()?, b"x", &options, 1 << 20)
            .err()
            .ok_or_else(|| io::Error::other("whole 204"))?;
        assert!(error.to_string().contains("disc 5"), "{error}");
        Ok(())
    }

    #[test]
    fn an_alias_table_needs_an_alias() -> io::Result<()> {
        let source = discs()?;
        assert!(add(&source, "189@2", b"page", None).is_err());
        let modded = add(&source, "189@2", b"page", Some(0x33))?;
        assert_eq!(read(&modded, "189@2")?, padded(b"page", 2048));
        let index = &modded.0[&5];
        let base = Kods::parse(index, 0)?
            .internal_address(11)?
            .ok_or_else(|| io::Error::other("no texture table"))?;
        assert_eq!(
            KodsTable::read(index, base)?.second,
            Some(vec![0x11, 0x22, 0x33, 0])
        );
        // No alias table, no alias.
        assert!(add(&source, "186@5", b"x", Some(1)).is_err());
        Ok(())
    }

    #[test]
    fn a_battle_set_starts_a_table_the_character_lacked() -> io::Result<()> {
        let source = discs()?;
        // The fixture has no kind 3 or 4 table and empty regions for them.
        let error = add(&source, "1207#3.1", &[3; 3000], None)
            .err()
            .ok_or_else(|| io::Error::other("no alias"))?;
        assert!(error.to_string().contains("alias"), "{error}");
        let modded = add(&source, "1207#3.1", &[3; 3000], Some(0x40))?;
        let modded = add(&modded, "1207#4.1", &[4; 100], Some(0x40))?;
        assert_eq!(read(&modded, "1207#3.1")?, padded(&[3; 3000], 2048));
        assert_eq!(read(&modded, "1207#4.1")?, padded(&[4; 100], 2048));
        for target in ["1207#0.0", "1207#0.1", "1207#7.0"] {
            assert_eq!(read(&modded, target)?, read(&source, target)?, "{target}");
        }
        let mut writer = DataCenterWriter::new(modded.0[&5].clone(), 1 << 20)?;
        let tables = writer
            .entity_tables(1)?
            .ok_or_else(|| io::Error::other("no tables"))?;
        for kind in [3, 4] {
            let table = tables.kinds[kind]
                .as_ref()
                .ok_or_else(|| io::Error::other("no table"))?;
            assert_eq!(table.flags, 0x601b_0000, "kind {kind}");
            assert_eq!(table.second, Some(vec![0, 0x40, 0, 0]), "kind {kind}");
            assert_eq!(table.first[..2], [0, 0], "kind {kind}");
            assert_eq!(
                table.first[2], table.first[3],
                "an empty entry stops the walk"
            );
        }
        // The decoder the game uses finds the sets.
        let mut center = DataCenter::load(&modded, 1 << 20)?;
        let regions = center.regions(1, modded.size(DiskIndex(1207))?)?;
        let kind3 = regions
            .iter()
            .find(|region| region.kind == 3)
            .ok_or_else(|| io::Error::other("no kind 3"))?;
        assert!(
            kind3
                .entries
                .iter()
                .any(|entry| entry.slot == 1 && entry.bytes == 4096)
        );
        // The other entries of disc 5 keep their bytes (the last one up to
        // the sector padding after it).
        let trimmed = |bytes: &[u8]| -> Vec<u8> {
            let end = bytes
                .iter()
                .rposition(|&byte| byte != 0)
                .map_or(0, |at| at + 1);
            bytes[..end].to_vec()
        };
        let old = Kods::parse(&source.0[&5], 0)?.internal_slices()?;
        let new = Kods::parse(&modded.0[&5], 0)?.internal_slices()?;
        for (a, b) in old
            .iter()
            .zip(&new)
            .filter(|(a, _)| a.slot < 2 || a.slot > 6)
        {
            assert_eq!(
                trimmed(&source.0[&5][a.offset..a.offset + a.bytes]),
                trimmed(&modded.0[&5][b.offset..b.offset + b.bytes]),
                "disc 5 entry {}",
                a.slot
            );
        }
        Ok(())
    }
}
