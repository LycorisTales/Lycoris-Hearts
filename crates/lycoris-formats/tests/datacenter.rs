use lycoris_core::DiskIndex;
use lycoris_formats::{
    datacenter::{DataCenter, entity_for_disk, entity_ids, entity_lookup},
    source::AssetSource,
};
use std::io;

const PLAYBACK_757_2_REFUSALS: [(u32, u32, u32); 6] = [
    (1591, 80, 1080),
    (1913, 225, 2225),
    (1940, 1, 3001),
    (2127, 1, 4001),
    (2145, 19, 4019),
    (2215, 89, 4089),
];
struct Source(Vec<u8>);
impl AssetSource for Source {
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
fn kods(values: &[u32]) -> Vec<u8> {
    let mut out = b"Kods".to_vec();
    out.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}
fn fixture() -> Source {
    let mut pointers = [u32::MAX; 20];
    pointers[10] = 0;
    pointers[11] = 48;
    let mut group = kods(&pointers);
    group.extend(kods(&[0, 4, 4, 4, 4, 4, 4, 4, 4, 4]));
    group.extend(kods(&[0, 0, 4]));
    let mut index = kods(&[u32::MAX, u32::MAX, 0]);
    index.extend_from_slice(b"SLZ\0");
    index.extend_from_slice(&(group.len() as u32).to_le_bytes());
    index.extend_from_slice(&(group.len() as u32).to_le_bytes());
    index.extend_from_slice(&0u32.to_le_bytes());
    index.extend(group);
    Source(index)
}
#[test]
fn nested_regions_preserve_empty_entries_and_check_extents() -> io::Result<()> {
    let source = fixture();
    assert!(DataCenter::load(&source, 1).is_err());
    let mut center = DataCenter::load(&source, 4096)?;
    let regions = center.regions(1, 4)?;
    assert_eq!(regions.len(), 9);
    assert_eq!(regions[0].entries.len(), 2);
    assert_eq!(regions[0].entries[0].bytes, 0);
    assert_eq!(regions[0].entries[1].bytes, 4);
    assert_eq!(regions[1].bytes, 0);
    assert!(center.regions(1, 3).is_err());
    assert!(center.regions(0, 4).is_err());
    assert!(center.regions(2, 4)?.is_empty());
    // The refusal names the pairing that caused it, never just the bound.
    let message = center
        .regions(1, 3)
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(message.contains("Kods span 0..4 outside 3-byte external region"));
    assert!(message.contains("kind 0 of entity 1"));
    assert!(message.contains("tiles a 4-byte archive (disk 1207)"));
    // Keyed by the disk, the entity and the length cannot disagree.
    assert_eq!(center.regions_of_disk(DiskIndex(1207), 4)?.len(), 9);
    assert!(center.regions_of_disk(DiskIndex(1206), 4).is_err());
    Ok(())
}

/// A datacenter whose group 0 is `pointers` (entity 1 owns slots 10..=19)
/// followed by `payload`.
fn centre(pointers: &[u32], payload: &[Vec<u8>]) -> io::Result<DataCenter> {
    let mut group = kods(pointers);
    group.extend(payload.concat());
    let mut index = kods(&[u32::MAX, u32::MAX, 0]);
    index.extend_from_slice(b"SLZ\0");
    index.extend_from_slice(&(group.len() as u32).to_le_bytes());
    index.extend_from_slice(&(group.len() as u32).to_le_bytes());
    index.extend_from_slice(&0u32.to_le_bytes());
    index.extend(group);
    DataCenter::load(&Source(index), 4096)
}
/// Entity 1's slots 10..=19 with `live` from slot 10 and sentinels after.
fn slots(live: &[u32]) -> Vec<u32> {
    let mut pointers = vec![u32::MAX; 10];
    pointers.extend_from_slice(live);
    pointers.resize(20, u32::MAX);
    pointers
}
fn entries(region: &lycoris_formats::datacenter::Region) -> Vec<(usize, u64, u64)> {
    region
        .entries
        .iter()
        .map(|entry| (entry.slot, entry.offset, entry.bytes))
        .collect()
}
/// The `Kods` address lookup answers -1 for a slot at or past the count.
/// A modded group can stop short of its last entity's entry tables; those
/// kinds have no entries, the entity still reads.
#[test]
fn entry_tables_past_the_group_count_are_absent() -> io::Result<()> {
    let header = kods(&[0, 4, 8, 8, 8, 8, 8, 8, 8, 8]);
    let kind0 = kods(&[0, 0, 4]);
    // Slots 10 and 11 only: kind 1's entry table (slot 12) is past the count.
    let mut center = centre(
        &[vec![u32::MAX; 10], vec![0, 48]].concat(),
        &[header, kind0],
    )?;
    let regions = center.regions(1, 8)?;
    assert_eq!(regions.len(), 9);
    assert_eq!(entries(&regions[0]), [(0, 0, 0), (1, 0, 4)]);
    assert_eq!((regions[1].offset, regions[1].bytes), (4, 4));
    assert!(regions[1].entries.is_empty());
    Ok(())
}
/// The character file lookup gives up on an empty kind before it reads the
/// kind's entry table, so a table a packer left for an empty kind is never
/// read.
#[test]
fn an_empty_kind_has_no_entries_whatever_table_it_names() -> io::Result<()> {
    let header = kods(&[0, 4, 4, 4, 4, 4, 4, 4, 4, 4]);
    let kind0 = kods(&[0, 0, 4]);
    let kind1 = kods(&[0, 0, 100, 100]);
    let mut center = centre(&slots(&[0, 48, 68]), &[header, kind0, kind1])?;
    let regions = center.regions(1, 4)?;
    assert_eq!(entries(&regions[0]), [(0, 0, 0), (1, 0, 4)]);
    assert_eq!(regions[1].bytes, 0);
    assert!(regions[1].entries.is_empty());
    Ok(())
}
/// The character file data read bounds no entry, and the `Kods` data offset
/// sizes one from the next slot unchecked. An entry that would read past the
/// file (a sentinel end, a backwards end, an end past the file) is absent
/// alone; one that leaves its kind but stays in the file is read where it
/// lies. A modded kind can end with a sentinel slot after its last end.
#[test]
fn entries_past_the_file_fail_alone() -> io::Result<()> {
    // Kind 0: 0..8, kind 1: 8..12, kind 2: 12..16 in a 16-byte file.
    let header = kods(&[0, 8, 12, 16, 16, 16, 16, 16, 16, 16]);
    let kind0 = kods(&[0, 0, 2, 4, 6, 8, 8, u32::MAX]);
    let kind1 = kods(&[0, 4, 2, 6, 12, u32::MAX]);
    let mut center = centre(&slots(&[0, 48, 88]), &[header, kind0, kind1])?;
    let regions = center.regions(1, 16)?;
    assert_eq!(
        entries(&regions[0]),
        [
            (0, 0, 0),
            (1, 0, 2),
            (2, 2, 2),
            (3, 4, 2),
            (4, 6, 2),
            (5, 8, 0)
        ]
    );
    // 0..4 reads; 4..2 runs backwards; 2..6 leaves kind 1 but not the file;
    // 6..12 ends past the file; 12..sentinel never ends.
    assert_eq!(entries(&regions[1]), [(0, 8, 4), (2, 10, 4)]);
    assert_eq!((regions[2].offset, regions[2].bytes), (12, 4));
    assert!(regions[2].entries.is_empty());
    Ok(())
}
#[test]
fn disk_files_resolve_back_to_their_global_entity_id() -> io::Result<()> {
    for id in entity_ids() {
        let location = entity_lookup(id).ok_or_else(|| io::Error::other("missing range"))?;
        assert_eq!(entity_for_disk(location.disk), Some(id));
    }
    for (disk, relative, global) in PLAYBACK_757_2_REFUSALS {
        assert_eq!(entity_for_disk(DiskIndex(disk)), Some(global));
        // The key the failing callers used is a *different* live entity, which
        // is why the mistake reads as a span refusal and not as a lookup miss.
        assert!(entity_lookup(relative).is_some());
        assert_ne!(relative, global);
    }
    for disk in [0, 205, 1206, 1511, 1688, 1939, 2126, 2426, u32::MAX] {
        assert_eq!(entity_for_disk(DiskIndex(disk)), None);
    }
    Ok(())
}

#[test]
fn an_added_equipment_model_is_entry_one_of_its_own_file() -> io::Result<()> {
    use lycoris_formats::datacenter::{added_equipment_disk, added_equipment_entity};
    let disk = added_equipment_disk(3187).expect("added band");
    assert_eq!(added_equipment_entity(disk), Some(3187));
    assert_eq!(entity_for_disk(disk), Some(3187));
    // The disc's own band and anything past the added one are not added.
    assert_eq!(added_equipment_disk(3186), None);
    assert_eq!(added_equipment_disk(3300), None);
    assert_eq!(entity_for_disk(DiskIndex(1940)), Some(3001));
    let mut center = DataCenter::load(&fixture(), 4096)?;
    let regions = center.regions_of_disk(disk, 40960)?;
    assert_eq!(regions.len(), 1);
    assert_eq!((regions[0].kind, regions[0].bytes), (0, 40960));
    assert_eq!(entries(&regions[0]), [(1, 0, 40960)]);
    // A mod that does not supply it leaves it without regions or aliases.
    assert!(center.regions(3187, 0)?.is_empty());
    assert_eq!(center.file_alias(3187, 0, 1)?, None);
    Ok(())
}
