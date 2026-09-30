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
#[test]
fn map_file_resolution_checks_range_and_source_length() -> io::Result<()> {
    struct MapSource;
    impl AssetSource for MapSource {
        fn indices(&self) -> Vec<DiskIndex> {
            vec![]
        }
        fn size(&self, disk: DiskIndex) -> io::Result<u64> {
            match disk.0 {
                206 => Ok(12),
                509 => Ok(4096),
                1205 => Ok(8),
                207 => Ok(0),
                208 => Err(io::ErrorKind::NotFound.into()),
                209 => Err(io::ErrorKind::PermissionDenied.into()),
                _ => panic!("unexpected lookup"),
            }
        }
        fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            unreachable!()
        }
    }
    use lycoris_formats::datacenter::{MapFile, map_file};
    for (map, disk, bytes) in [(0, 206, 12), (303, 509, 4096), (999, 1205, 8)] {
        assert_eq!(
            map_file(&MapSource, map)?,
            Some(MapFile {
                disk: DiskIndex(disk),
                bytes
            })
        );
    }
    for map in [1, 2, 1000, u32::MAX] {
        assert_eq!(map_file(&MapSource, map)?, None);
    }
    assert_eq!(
        map_file(&MapSource, 3).err().map(|error| error.kind()),
        Some(io::ErrorKind::PermissionDenied)
    );
    Ok(())
}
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
fn engine_range_boundaries() -> io::Result<()> {
    assert_eq!(entity_ids().count(), 1215);
    for (id, disk, group, slot) in [
        (1, 1207, 0, 1),
        (304, 1510, 0, 304),
        (1001, 1512, 1, 1),
        (1176, 1687, 1, 176),
        (2001, 1689, 2, 1),
        (2250, 1938, 2, 250),
        (3001, 1940, 3, 1),
        (3186, 2125, 3, 186),
        (4001, 2127, 4, 1),
        (4299, 2425, 4, 299),
    ] {
        let value = entity_lookup(id).ok_or_else(|| io::Error::other("missing range"))?;
        assert_eq!((value.disk.0, value.group, value.slot), (disk, group, slot));
    }
    for id in [
        0,
        305,
        1000,
        1177,
        2000,
        2251,
        3000,
        3187,
        4000,
        4300,
        u32::MAX,
    ] {
        assert!(entity_lookup(id).is_none());
    }
    Ok(())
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

/// Source-backed archive span regression. Requires LYCORIS_GAME_PATH.
#[test]
fn playback_757_2_packages_load_under_the_global_entity_key() -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    for (disk, relative, global) in PLAYBACK_757_2_REFUSALS {
        let index = DiskIndex(disk);
        let bytes = source.size(index)?;
        let regions = center.regions_of_disk(index, bytes)?;
        assert_eq!(regions.len(), 9, "disk {disk} lost a kind region");
        // The nine kind regions cover the archive exactly; external_span enforces this bound.
        assert_eq!(
            regions
                .iter()
                .map(|region| region.offset + region.bytes)
                .max(),
            Some(bytes),
            "disk {disk} does not tile its own archive"
        );
        assert!(
            regions
                .iter()
                .find(|region| region.kind == 0)
                .is_some_and(|region| region.entries.iter().any(|entry| entry.bytes != 0)),
            "disk {disk} has no non-empty kind-0 model entry"
        );
        assert_eq!(center.regions_of_disk(index, bytes)?.len(), regions.len());
        assert_eq!(entity_for_disk(index), Some(global));
        // The group-relative index keys another group's table against this
        // file's length; that pairing is what the six run notes reported.
        let refusal = center
            .regions(relative, bytes)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(
            refusal.contains("outside") && refusal.contains(&format!("entity {relative}")),
            "disk {disk} keyed by the group-relative index {relative} did not refuse: {refusal}"
        );
    }
    source.validate_revision(&revision)?;
    Ok(())
}
