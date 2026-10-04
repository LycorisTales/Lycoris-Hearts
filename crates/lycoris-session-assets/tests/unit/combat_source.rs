use super::*;
use lycoris_formats::save::PERSONAL_STRIDE;
use std::cell::Cell;

fn table(words: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(words.len() as u32).to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn internal(members: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut offsets = Vec::new();
    let mut payload = Vec::new();
    for member in members {
        offsets.push(if let Some(member) = member {
            let offset = payload.len() as u32;
            payload.extend_from_slice(member);
            offset
        } else {
            u32::MAX
        });
    }
    let mut bytes = table(&offsets);
    bytes.extend(payload);
    bytes
}

fn stored(bytes: &[u8]) -> Vec<u8> {
    let mut encoded = b"SLZ\0".to_vec();
    for value in [bytes.len() as u32, bytes.len() as u32, 0] {
        encoded.extend_from_slice(&value.to_le_bytes());
    }
    encoded.extend_from_slice(bytes);
    encoded
}

fn set(magic: &[u8; 4], version: u32) -> Vec<u8> {
    // AttachTactics consumes the native eight-byte APT set extension before
    // its parameters; API sets retain the common sixteen-byte header.
    let header = if magic == b"0TPA" { 24 } else { 16 };
    let mut bytes = vec![0u8; 12 + header];
    bytes[..4].copy_from_slice(magic);
    bytes[4..8].copy_from_slice(&version.to_le_bytes());
    bytes[8..10].copy_from_slice(&1u16.to_le_bytes());
    bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
    bytes
}

struct Source {
    files: BTreeMap<DiskIndex, Vec<u8>>,
    reads: Cell<usize>,
    revisions: Cell<usize>,
    changes_after_read: Option<usize>,
    identity: &'static str,
}

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        self.revisions.set(self.revisions.get() + 1);
        Ok(SourceRevision::Folder {
            root: if self
                .changes_after_read
                .is_some_and(|at| self.reads.get() >= at)
            {
                "changed-combat-fixture".into()
            } else {
                self.identity.into()
            },
            files: Vec::new(),
        })
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.files.keys().copied().collect()
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        self.files
            .get(&disk)
            .map(|bytes| bytes.len() as u64)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
        self.files
            .get(&disk)
            .ok_or(io::ErrorKind::NotFound)?
            .get(offset as usize..(offset + length) as usize)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}

fn source(attack_padding: u8) -> Source {
    let mut battle_overlay = vec![0u8; 0x74c00];
    for (offset, value) in [(4, 4u32), (8, 0x381180), (12, 0x709c0), (16, 0x4200)] {
        battle_overlay[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let window_offset = 0x3f3d60 - 0x381180;
    battle_overlay[window_offset..window_offset + 8].copy_from_slice(b"Native\0\0");
    for (index, word) in [0x3c04003fu32, 0x3c03003f, 0x24843410, 0x24633414]
        .into_iter()
        .enumerate()
    {
        let offset = 0x39dc00 - 0x381180 + index * 4;
        battle_overlay[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    }
    for (index, word) in [0x03e00008u32, 0x24020004].into_iter().enumerate() {
        let offset = 0x3f0f80 - 0x381180 + index * 4;
        battle_overlay[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut results_overlay = vec![0u8; 0xbe80];
    for (offset, value) in [(4, 6u32), (8, 0x3f5800), (12, 0xbc40), (16, 0x200)] {
        results_overlay[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (index, word) in [
        0x27bdffe0u32,
        0x24050002,
        0xffbf0010,
        0x7fb00000,
        0x0080802d,
        0x8e190304,
        0x8f390014,
        0x0320f809,
        0x260402f0,
    ]
    .into_iter()
    .enumerate()
    {
        let offset = 0x3f6220 - 0x3f5800 + index * 4;
        results_overlay[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    }
    results_overlay[0xbc80..0xbc88].copy_from_slice(b"Results\0");
    // Both a normal coefficient and the native adjacent-data row are retained.
    for (index, word) in [(2, 0x3fc00000u32), (3, 0x3f6b851f), (22, 0), (23, 0x47)] {
        let offset = 0x3f3410 - 0x381180 + index * 4;
        battle_overlay[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut resident = vec![0u8; 0x1d7b00];
    for (offset, value) in [(4, 1u32), (8, 0x1a2380), (12, 0x1865f0), (16, 0x514d0)] {
        resident[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let binding = 0x2acfe0 - 0x1a2380;
    resident[binding..binding + 12].copy_from_slice(&[
        0x37, 0x00, 0x01, 0x3c, 0x2d, 0x40, 0x40, 0x02, 0x30, 0x26, 0x23, 0x94,
    ]);
    for (row, values) in [
        [4014u16, 1, 0, 0],
        [4014, 2, 5122, 0],
        [4014, 3, 5123, 0],
        [4014, 4, 0, 0],
    ]
    .into_iter()
    .enumerate()
    {
        for (column, value) in values.into_iter().enumerate() {
            let offset = 0x372630 - 0x1a2380 + row * 8 + column * 2;
            resident[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
    for (index, value) in [
        146u16, 150, 154, 158, 162, 166, 170, 174, 178, 182, 186, 190, 194, 198, 202, 206, 222,
        226, 230, 234,
    ]
    .into_iter()
    .enumerate()
    {
        let offset = 0x372680 - 0x1a2380 + index * 2;
        resident[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    let mut thresholds = b"0DTH".to_vec();
    thresholds.extend_from_slice(&0x0001_0001u32.to_le_bytes());
    thresholds.extend_from_slice(&[0; 4 * 11 * 2]);
    let other2 = internal(&[
        None,
        Some(set(b"0TPA", 0x0001_0504)),
        Some(vec![b't', 0]),
        Some(set(b"0IPA", 0x0001_0205)),
        Some(thresholds),
        Some(vec![b'c', 0]),
        Some(vec![b'l', 0]),
        Some(vec![b's', 0]),
    ]);
    let other5 = internal(&[None, Some(vec![0; 3 * 99 * 4]), Some(vec![0; 24])]);
    let other4 = internal(&[None, None, Some(b"RMF1skill-names\0\0".to_vec())]);
    let growth = vec![0; 2 * 99 * 5];
    let a = other2.len() as u32;
    let b = a + other4.len() as u32;
    let c = b + other5.len() as u32;
    let end = c + growth.len() as u32;
    let directory = table(&[0, 0, 0, a, a, b, c, end]);

    let mut program = vec![0u8; 68];
    program[..4].copy_from_slice(b"1bcb");
    program[4..8].copy_from_slice(&0x0001_1600u32.to_le_bytes());
    program[0x10..0x14].copy_from_slice(&64u32.to_le_bytes());
    let encoded = stored(&program);
    let bytes = encoded.len() as u32;
    let mut group_members = vec![None; 20];
    group_members[10] = Some(table(&[0, 0, 0, 0, 0, 0, 0, 0, 0, bytes]));
    let mut aliases = table(&[0, 0]);
    aliases[4..8].copy_from_slice(&0x2000_0002u32.to_le_bytes());
    aliases.extend_from_slice(&0x1234u32.to_le_bytes());
    aliases.extend_from_slice(&0xabcd_u32.to_le_bytes());
    group_members[14] = Some(aliases);
    group_members[19] = Some(table(&[u32::MAX, 0, bytes]));
    let mut root = vec![None; 26];
    root[2] = Some(stored(&internal(&group_members)));
    root[25] = Some(directory);

    let mut apc = vec![0u8; 0x40];
    apc[..4].copy_from_slice(b"0CPA");
    apc[4..8].copy_from_slice(&0x0002_0a00u32.to_le_bytes());
    apc[0x3f] = attack_padding; // ignored by parsed fields, retained in proof
    let mut attacks = table(&[0, u32::MAX, 0]); // slot2 aliases slot0
    attacks.extend_from_slice(&stored(&apc));
    let mut other = other2;
    other.extend_from_slice(&other4);
    other.extend_from_slice(&other5);
    other.extend_from_slice(&growth);
    Source {
        files: BTreeMap::from([
            (DiskIndex(2), resident),
            (DiskIndex(29), battle_overlay),
            (DiskIndex(31), results_overlay),
            (DiskIndex(5), internal(&root)),
            (DiskIndex(206), other),
            (DiskIndex(18), stored(&vec![0; 2 * PERSONAL_STRIDE])),
            (DiskIndex(19), stored(&vec![0; 0x6c])),
            (DiskIndex(23), stored(&vec![0; 28])),
            (DiskIndex(183), stored(&attacks)),
            (DiskIndex(1207), encoded),
        ]),
        reads: Cell::new(0),
        revisions: Cell::new(0),
        changes_after_read: None,
        identity: "combat-provider-fixture",
    }
}

#[test]
fn prepared_loader_aliases_retain_native_slots_without_source_io() -> io::Result<()> {
    let original_source = source(0);
    let mut center = lycoris_formats::datacenter::DataCenter::load(&original_source, 1024 * 1024)?;
    let reads = original_source.reads.get();
    let revisions = original_source.revisions.get();
    assert_eq!(center.file_alias(1, 3, 0)?, Some(0x1234));
    assert_eq!(center.file_alias(1, 3, 1)?, Some(0xabcd));
    assert_eq!(center.file_alias(1, 3, 2)?, None);
    assert_eq!(center.file_alias(1, 8, 0)?, None);
    assert_eq!(center.file_alias(2, 3, 0)?, None);
    assert!(center.file_alias(305, 3, 0).is_err());
    assert_eq!(original_source.reads.get(), reads);
    assert_eq!(original_source.revisions.get(), revisions);
    Ok(())
}

#[test]
fn tables_preserve_native_slots_and_aliases_and_cached_admission_performs_no_io() -> io::Result<()>
{
    let source = source(0);
    let mut cache = Cache::default();
    let prepared = cache.prepare_tables(&source, None)?;
    assert_eq!(prepared.fall_coefficients[1], [0x3fc00000, 0x3f6b851f]);
    assert_eq!(prepared.fall_coefficients[11], [0, 0x47]);
    assert_eq!(prepared.battle_window_native.len(), 0x10a8);
    assert_eq!(&prepared.battle_window_native[0x10a0..], b"Native\0\0");
    assert_eq!(prepared.results_window_native.len(), 0x200);
    assert_eq!(&prepared.results_window_native[..8], b"Results\0");
    assert_eq!(
        prepared.results_skill_names.as_ref(),
        b"RMF1skill-names\0\0"
    );
    assert_eq!(prepared.attacks.len(), 3);
    assert!(prepared.attacks[1].is_none());
    assert!(Arc::ptr_eq(
        prepared.attacks[0].as_ref().unwrap(),
        prepared.attacks[2].as_ref().unwrap()
    ));
    assert_eq!(prepared.person_parameters.len(), 2 * PERSONAL_STRIDE);
    assert_eq!(prepared.item_parameters.len(), 28);
    assert_eq!(prepared.hero_combo_presets[3], [206, 222, 226, 230, 234]);
    assert_eq!(
        prepared.permanent_character_orders,
        [
            [4014, 1, 0, 0],
            [4014, 2, 5122, 0],
            [4014, 3, 5123, 0],
            [4014, 4, 0, 0]
        ]
    );
    assert_eq!(cache.experience_thresholds.as_ref().unwrap().len(), 297);
    let reads = source.reads.get();
    let revisions = source.revisions.get();
    for _ in 0..8 {
        assert!(Arc::ptr_eq(
            &prepared,
            &cache.prepare_tables(&source, None)?
        ));
    }
    assert_eq!(source.reads.get(), reads);
    assert_eq!(source.revisions.get(), revisions);
    assert!(cache.tables_bytes() >= prepared.retained_bytes());
    Ok(())
}

#[test]
fn resident_tables_reject_debug_layout_and_changed_native_binding() -> io::Result<()> {
    let mut source = source(0);
    let resident = source.files.get_mut(&DiskIndex(2)).unwrap();
    resident[8..12].copy_from_slice(&0x1b4280u32.to_le_bytes());
    assert!(ResidentTables::decode(resident).is_err());
    resident[8..12].copy_from_slice(&0x1a2380u32.to_le_bytes());
    resident[0x2acfe0 - 0x1a2380] ^= 1;
    assert!(ResidentTables::decode(resident).is_err());
    Ok(())
}

#[test]
fn results_overlay_rejects_wrong_overlay_binding_and_data_extent() -> io::Result<()> {
    let source = source(0);
    let original = &source.files[&DiskIndex(31)];
    assert_eq!(ResultsOverlay::decode(original)?.len(), 0x200);
    let mut changed = original.clone();
    changed[4..8].copy_from_slice(&5u32.to_le_bytes());
    assert!(ResultsOverlay::decode(&changed).is_err());
    changed.clone_from(original);
    changed[0x3f6224 - 0x3f5800] ^= 1; // member2 must not become member3
    assert!(ResultsOverlay::decode(&changed).is_err());
    changed.clone_from(original);
    changed[16..20].copy_from_slice(&0x1ffu32.to_le_bytes());
    assert!(ResultsOverlay::decode(&changed).is_err());
    assert!(ResultsOverlay::decode(&original[..original.len() - 1]).is_err());
    Ok(())
}

#[test]
fn results_native_and_skill_bytes_are_retained_and_folded_independently() -> io::Result<()> {
    let mut cache = Cache::default();
    let original = cache.prepare_tables(&source(0), None)?;
    let digest = |tables: &BattleSourceTables| {
        let mut words = Vec::new();
        tables.fold_digest(&mut |word| words.push(word));
        words
    };
    let original_digest = digest(&original);
    let mut changed = (*original).clone();
    Arc::make_mut(&mut changed.results_window_native)[0] ^= 1;
    assert_ne!(digest(&changed), original_digest);
    changed.clone_from(&original);
    Arc::make_mut(&mut changed.results_skill_names)[4] ^= 1;
    assert_ne!(digest(&changed), original_digest);
    let retained_before_release = changed.retained_bytes();
    changed.results_window_native = Arc::from([]);
    changed.results_skill_names = Arc::from([]);
    assert_eq!(
        retained_before_release - changed.retained_bytes(),
        original.results_window_native.len() + original.results_skill_names.len()
    );
    Ok(())
}

#[test]
fn prepared_technique_names_use_only_the_admitted_archive() -> io::Result<()> {
    use lycoris_formats::camp_technique::TechniqueArchive;
    let names = b"RMF1cached-technique\0";
    let encoded = stored(names);
    let mut technique = vec![0u8; 16 + 24];
    technique[..4].copy_from_slice(b"0FDC");
    technique[8..10].copy_from_slice(&1u16.to_le_bytes());
    technique[16..18].copy_from_slice(&1u16.to_le_bytes());
    technique[19] = 2; // authored style
    technique[20] = 6; // authored weapon class
    technique[38..40].copy_from_slice(&(24u16 + encoded.len() as u16).to_le_bytes());
    technique.extend_from_slice(&encoded);
    let mut directory = table(&[0, technique.len() as u32]);
    directory[4..8].copy_from_slice(&0x2000_0002u32.to_le_bytes());
    directory.extend_from_slice(&1u32.to_le_bytes()); // exact character alias
    directory.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut root = vec![None; 26];
    root[25] = Some(directory);
    let mut source = source(0);
    source.files.insert(DiskIndex(5), internal(&root));
    source.files.insert(DiskIndex(206), technique);
    let archive = TechniqueArchive::load(&source)?;
    let reads = source.reads.get();
    let revisions = source.revisions.get();
    // Source availability is deliberately revoked after admission. Successful
    // selection must use retained bytes, including SLZ decoding of the RMF.
    source.files.clear();
    for _ in 0..3 {
        assert_eq!(
            cached_technique_names(Some(&archive), 1, 2, 6)?
                .unwrap()
                .as_ref(),
            names
        );
    }
    assert!(cached_technique_names(Some(&archive), 1, 3, 6).is_err());
    assert!(cached_technique_names(None, 1, 2, 6)?.is_none());
    assert_eq!(source.reads.get(), reads);
    assert_eq!(source.revisions.get(), revisions);
    Ok(())
}

#[test]
fn table_provenance_hashes_exact_source_bytes_including_unparsed_apc_padding() -> io::Result<()> {
    let mut a = Cache::default();
    let mut b = Cache::default();
    let a = a.prepare_tables(&source(0), None)?;
    let b = b.prepare_tables(&source(0xa5), None)?;
    assert_eq!(a.attacks[0], b.attacks[0]);
    assert_eq!(a.person_parameters, b.person_parameters);
    assert_ne!(a.content_digest, b.content_digest);
    Ok(())
}

#[test]
fn failed_or_mixed_revision_preparation_never_publishes_a_partial_table() -> io::Result<()> {
    let mut broken_source = source(0);
    broken_source.files.remove(&DiskIndex(183));
    let mut cache = Cache::default();
    assert!(cache.prepare_tables(&broken_source, None).is_err());
    assert!(cache.tables.is_none());
    assert!(cache.experience_thresholds.is_none());
    assert!(cache.revision.is_none());
    let mut changing = source(0);
    changing.changes_after_read = Some(8);
    assert!(cache.prepare_tables(&changing, None).is_err());
    assert!(cache.tables.is_none());
    assert!(cache.revision.is_none());
    assert!(
        cache
            .prepare_tables(&source(0), Some("wrong session revision"))
            .is_err()
    );
    assert!(cache.tables.is_none());
    Ok(())
}

#[test]
fn algorithm_lists_and_absent_characters_are_retained_without_replay_reads() -> io::Result<()> {
    let original_source = source(0);
    let mut cache = Cache::default();
    let prepared = cache.prepare_algorithms(&original_source, None, &[1, 1, 305])?;
    assert_eq!(prepared.keys().copied().collect::<Vec<_>>(), vec![(1, 1)]);
    assert!(!prepared.contains_key(&(1, 0))); // native missing selector remains absent
    assert_eq!(cache.character_count(), 2);
    let program = prepared[&(1, 1)].clone();
    let reads = original_source.reads.get();
    let revisions = original_source.revisions.get();
    for _ in 0..8 {
        let repeated = cache.prepare_algorithms(&original_source, None, &[305, 1])?;
        assert!(Arc::ptr_eq(&program, &repeated[&(1, 1)]));
        assert!(
            cache
                .prepare_algorithms(&original_source, None, &[305])?
                .is_empty()
        );
    }
    assert_eq!(original_source.reads.get(), reads);
    assert_eq!(original_source.revisions.get(), revisions);
    assert!(cache.algorithms_bytes() >= program.retained_bytes());
    let mut changed = source(0);
    changed.identity = "other-source";
    assert!(cache.prepare_algorithms(&changed, None, &[4001]).is_err());
    assert_eq!(cache.character_count(), 2);
    assert_eq!(cache.algorithm_count(), 1);
    Ok(())
}
