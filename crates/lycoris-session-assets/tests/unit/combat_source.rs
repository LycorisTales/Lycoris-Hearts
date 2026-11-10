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
    let prepared = cache.prepare_tables(&source, GameBuild::Usa, None)?;
    assert_eq!(prepared.fall_coefficients[1], [0x3fc00000, 0x3f6b851f]);
    assert_eq!(prepared.fall_coefficients[11], [0, 0x47]);
    assert_eq!(
        *prepared.battle_window_native,
        crate::embedded::BATTLE_WINDOW_NATIVE[..]
    );
    assert_eq!(prepared.battle_window_descriptors.len(), 0x118);
    assert_eq!(
        *prepared.results_window_native,
        crate::embedded::RESULTS_WINDOW_NATIVE[..]
    );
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
            &cache.prepare_tables(&source, GameBuild::Usa, None)?
        ));
    }
    assert_eq!(source.reads.get(), reads);
    assert_eq!(source.revisions.get(), revisions);
    assert!(cache.tables_bytes() >= prepared.retained_bytes());
    Ok(())
}

#[test]
fn results_native_and_skill_bytes_are_retained_and_folded_independently() -> io::Result<()> {
    let mut cache = Cache::default();
    let original = cache.prepare_tables(&source(0), GameBuild::Usa, None)?;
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
    // No record matches style 3: an empty slot (SetupTecData USA31BC90), not
    // a broken source.
    assert!(
        cached_technique_names(Some(&archive), 1, 3, 6)
            .is_err_and(|error| lycoris_formats::camp_technique::is_empty_slot(&error))
    );
    // No alias for character 2 (GetData USA31B9D8): also an empty slot.
    assert!(
        cached_technique_names(Some(&archive), 2, 2, 6)
            .is_err_and(|error| lycoris_formats::camp_technique::is_empty_slot(&error))
    );
    assert!(cached_technique_names(None, 1, 2, 6)?.is_none());
    assert_eq!(source.reads.get(), reads);
    assert_eq!(source.revisions.get(), revisions);
    Ok(())
}

#[test]
fn table_provenance_hashes_exact_source_bytes_including_unparsed_apc_padding() -> io::Result<()> {
    let mut a = Cache::default();
    let mut b = Cache::default();
    let a = a.prepare_tables(&source(0), GameBuild::Usa, None)?;
    let b = b.prepare_tables(&source(0xa5), GameBuild::Usa, None)?;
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
    assert!(
        cache
            .prepare_tables(&broken_source, GameBuild::Usa, None)
            .is_err()
    );
    assert!(cache.tables.is_none());
    assert!(cache.experience_thresholds.is_none());
    assert!(cache.revision.is_none());
    let mut changing = source(0);
    changing.changes_after_read = Some(8);
    assert!(
        cache
            .prepare_tables(&changing, GameBuild::Usa, None)
            .is_err()
    );
    assert!(cache.tables.is_none());
    assert!(cache.revision.is_none());
    assert!(
        cache
            .prepare_tables(&source(0), GameBuild::Usa, Some("wrong session revision"))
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

#[test]
fn japan_battle_window_keeps_the_usa_layout_with_japanese_names() {
    let usa = crate::embedded::battle_window_native(GameBuild::Usa);
    let japan = crate::embedded::battle_window_native(GameBuild::Japan);
    // Everything before the name strings is the same once relocated.
    assert_eq!(usa[..0xf08], japan[..0xf08]);
    let name = |native: &[u8], address: usize| {
        let at = address - 0x3f2cc0;
        let end = native[at..].iter().position(|&b| b == 0).unwrap();
        native[at..at + end].to_vec()
    };
    assert_eq!(name(japan, 0x3f3bd0), [0x83, 0x7d, 0x83, 0x71]); // マヒ
    assert_eq!(name(japan, 0x3f3cc8), [0x92, 0x6e]); // 地
    assert_eq!(name(japan, 0x3f3d20), [0x82, 0xc8, 0x82, 0xb5]); // なし
    assert_eq!(name(usa, 0x3f3d18), name(japan, 0x3f3d18)); // ／
    assert_eq!(usa[0x1070..], japan[0x1070..]);
}
