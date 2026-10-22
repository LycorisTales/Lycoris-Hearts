use super::*;
use lycoris_formats::source::open_source;
use std::{collections::BTreeMap, path::PathBuf};

fn revision() -> SourceRevision {
    SourceRevision::Folder {
        root: "combat-data-fixture".into(),
        files: vec![],
    }
}

fn set_file(kind: BattleSetKind, id: u16) -> Vec<u8> {
    let header_bytes = if kind == BattleSetKind::Tactics {
        24
    } else {
        16
    };
    let mut data = vec![0u8; 12 + header_bytes + 60];
    let (magic, version) = match kind {
        BattleSetKind::Item => (&b"0IPA"[..], 0x0001_0205u32),
        BattleSetKind::Tactics => (&b"0TPA"[..], 0x0001_0504u32),
    };
    data[..4].copy_from_slice(magic);
    data[4..8].copy_from_slice(&version.to_le_bytes());
    data[8..10].copy_from_slice(&1u16.to_le_bytes());
    data[12..14].copy_from_slice(&id.to_le_bytes());
    data[14] = 1;
    data[15] = 5;
    let parameter = 12 + header_bytes;
    data[parameter + 0x1C..parameter + 0x20].copy_from_slice(&u32::MAX.to_le_bytes());
    data
}

fn decoded() -> CombatDataDecoded {
    let mut persons = vec![0u8; 2 * PERSONAL_STRIDE];
    persons[PERSONAL_STRIDE..PERSONAL_STRIDE + 4].copy_from_slice(&300i32.to_le_bytes());
    let mut enemies = vec![0u8; 4 * 0x6C];
    for (row, id, variant, money, experience) in [
        (1usize, 1001u16, 0u8, 30u16, 40u16),
        (2, 1001, 2, 300, 400),
        (3, 1002, 0, 50, 60),
    ] {
        let at = row * 0x6C;
        enemies[at + 0x10..at + 0x14].copy_from_slice(&(u32::from(variant) << 5).to_le_bytes());
        enemies[at + 0x26..at + 0x28].copy_from_slice(&id.to_le_bytes());
        enemies[at + 0x28..at + 0x2A].copy_from_slice(&money.to_le_bytes());
        enemies[at + 0x2A..at + 0x2C].copy_from_slice(&experience.to_le_bytes());
        enemies[at + 0x54..at + 0x58].copy_from_slice(&[0x34, 0x12, 7, 0xA5]);
        enemies[at + 0x68] = 90;
    }
    let mut items = vec![0u8; 2 * 28];
    items[28 + 0x14] = 0x10;
    items[28 + 6..28 + 8].copy_from_slice(&0x5123u16.to_le_bytes());
    let mut growth = vec![0u8; 2 * 99 * 5];
    growth[99 * 5..99 * 5 + 5].copy_from_slice(&[1, 2, 3, 4, 5]);
    growth[(2 * 99 - 1) * 5..2 * 99 * 5].copy_from_slice(&[6, 7, 8, 9, 10]);
    CombatDataDecoded {
        person_parameters: Arc::from(persons),
        enemy_parameters: Arc::from(enemies),
        item_parameters: Arc::from(items),
        experience_growth: Arc::from(growth),
        item_attacks: Arc::from(set_file(BattleSetKind::Item, 823)),
        tactics: Arc::from(set_file(BattleSetKind::Tactics, 1)),
        battle_window_text: BTreeMap::from([
            (2, Arc::from([2u8])),
            (5, Arc::from([5u8])),
            (6, Arc::from([6u8])),
            (7, Arc::from([7u8])),
        ]),
        skills: Arc::from([[0x1A, 3, 6, 10, 15, 20], [0x20, 1, 2, 3, 4, 5]]),
        thresholds: std::array::from_fn(|class| {
            std::array::from_fn(|index| (class * 100 + index) as u16)
        }),
        experience_thresholds: Arc::from((0..297).collect::<Vec<i32>>()),
    }
}

fn stored(bytes: &[u8]) -> Vec<u8> {
    let mut data = b"SLZ\0".to_vec();
    for word in [bytes.len() as u32, bytes.len() as u32, 0] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data.extend_from_slice(bytes);
    data
}

fn table(values: &[u32]) -> Vec<u8> {
    let mut data = b"Kods".to_vec();
    data.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for value in values {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data
}

fn internal(members: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut values = Vec::new();
    let mut payload = Vec::new();
    for member in members {
        values.push(match member {
            Some(bytes) => {
                let offset = payload.len() as u32;
                payload.extend_from_slice(bytes);
                offset
            }
            None => u32::MAX,
        });
    }
    let mut data = table(&values);
    data.extend_from_slice(&payload);
    data
}

struct Source {
    files: BTreeMap<DiskIndex, Vec<u8>>,
    reads: Cell<usize>,
    changed: bool,
    short: Option<DiskIndex>,
}
impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Ok(revision())
    }
    fn validate_revision(&self, _: &SourceRevision) -> io::Result<()> {
        if self.changed {
            Err(io::Error::other("changed"))
        } else {
            Ok(())
        }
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
        let bytes = self.files.get(&disk).ok_or(io::ErrorKind::NotFound)?;
        let end = (offset + length) as usize - usize::from(self.short == Some(disk));
        bytes
            .get(offset as usize..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}

fn source() -> Source {
    let data = decoded();
    let mut htd = b"0DTH".to_vec();
    htd.extend_from_slice(&0x0001_0001u32.to_le_bytes());
    for row in data.thresholds {
        for value in row {
            htd.extend_from_slice(&value.to_le_bytes());
        }
    }
    let other2 = internal(&[
        None,
        Some(stored(&data.tactics)),
        Some(stored(&data.battle_window_text[&2])),
        Some(stored(&data.item_attacks)),
        Some(htd),
        Some(stored(&data.battle_window_text[&5])),
        Some(stored(&data.battle_window_text[&6])),
        Some(stored(&data.battle_window_text[&7])),
    ]);
    let exp: Vec<u8> = data
        .experience_thresholds
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let skills: Vec<u8> = data
        .skills
        .iter()
        .flatten()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let other5 = internal(&[None, Some(exp), Some(skills)]);
    let a = other2.len() as u32;
    let b = a + other5.len() as u32;
    let z = b + data.experience_growth.len() as u32;
    let directory = table(&[0, 0, 0, a, a, a, b, z]);
    let mut root = vec![None; 26];
    root[25] = Some(directory);
    let mut regions = other2;
    regions.extend_from_slice(&other5);
    regions.extend_from_slice(&data.experience_growth);
    Source {
        files: BTreeMap::from([
            (DiskIndex(5), internal(&root)),
            (DiskIndex(206), regions),
            (DiskIndex(18), stored(&data.person_parameters)),
            (DiskIndex(19), stored(&data.enemy_parameters)),
            (DiskIndex(23), stored(&data.item_parameters)),
        ]),
        reads: Cell::new(0),
        changed: false,
        short: None,
    }
}

#[test]
fn raw_snapshots_reuse_person_item_layouts_and_native_enemy_variant_fallback() -> io::Result<()> {
    let data = decoded();
    let original = data.person_parameters.clone();
    let prepared = PreparedCombatData::from_decoded(revision(), data, CombatDataLimits::default())?;
    assert!(Arc::ptr_eq(&original, &prepared.person_parameters()));
    let person = prepared
        .person_record(1)
        .ok_or_else(|| io::Error::other("fixture person missing"))?;
    assert_eq!(
        i32::from_le_bytes([person[0], person[1], person[2], person[3]]),
        300
    );
    assert!(prepared.person_record(2).is_none());
    assert_eq!(prepared.item_table()?.record(1)?.kind(), 1);
    assert_eq!(prepared.item_table()?.record(1)?.special_effect(), 0x5123);
    let enemy = prepared
        .enemy_record(1001, 2)
        .ok_or_else(|| io::Error::other("fixture enemy missing"))?;
    assert_eq!(
        (
            enemy.character(),
            enemy.variant(),
            enemy.money(),
            enemy.experience(),
            enemy.normal_drop_rate()
        ),
        (1001, 2, 300, 400, 90)
    );
    assert_eq!(
        enemy.drops()[0],
        EnemyDrop {
            item: 0x1234,
            count: 7,
            flags: 0xA5
        }
    );
    assert_eq!(enemy.life_prefix().len(), 0x54);
    assert_eq!(
        prepared.enemy_record(1001, 3).map(|enemy| enemy.money()),
        Some(30)
    );
    assert_eq!(
        prepared
            .enemy_record(1001, 0x82)
            .map(|enemy| enemy.variant()),
        Some(2)
    );
    assert_eq!(
        prepared.enemy_record(1002, 0).map(|enemy| enemy.money()),
        Some(50),
        "the final nonzero row needs no artificial terminator"
    );
    assert!(prepared.enemy_record(999, 0).is_none());
    assert!(prepared.enemy_record(1000, 0).is_none());
    assert!(prepared.enemy_record(1003, 0).is_none());
    assert_eq!(prepared.growth(1, 1), Some([1, 2, 3, 4, 5]));
    assert_eq!(prepared.growth(1, 99), Some([6, 7, 8, 9, 10]));
    assert!(prepared.growth(1, 0).is_none());
    assert!(prepared.growth(1, 100).is_none());
    assert!(prepared.growth(2, 1).is_none());
    Ok(())
}

#[test]
fn prepares_real_directory_member_addresses_once_and_lookups_do_not_read() -> io::Result<()> {
    let source = source();
    let prepared = PreparedCombatData::load(
        &source,
        lycoris_core::GameBuild::Usa,
        CombatDataLimits::default(),
    )?;
    assert_eq!(prepared.thresholds()[2][7], 207);
    assert_eq!(prepared.skills()[0], [0x1A, 3, 6, 10, 15, 20]);
    assert_eq!(prepared.experience_thresholds()[99], 99);
    assert_eq!(
        prepared.read_bytes(),
        source.files.values().map(Vec::len).sum::<usize>()
    );
    assert!(
        prepared.decoded_bytes() > prepared.retained_bytes(),
        "working OtherData containers are counted in the output budget"
    );
    let reads = source.reads.get();
    for _ in 0..32 {
        assert!(prepared.person_record(1).is_some());
        assert!(prepared.enemy_record(1001, 2).is_some());
        prepared.item_table()?;
    }
    assert_eq!(source.reads.get(), reads);
    Ok(())
}

#[test]
fn refuses_malformed_table_extents_and_each_preparation_budget() {
    let data = decoded();
    let limits = CombatDataLimits::default();
    for limits in [
        CombatDataLimits {
            decoded_bytes: 1,
            ..limits
        },
        CombatDataLimits {
            person_records: 1,
            ..limits
        },
        CombatDataLimits {
            enemy_records: 3,
            ..limits
        },
        CombatDataLimits {
            item_records: 1,
            ..limits
        },
        CombatDataLimits {
            skill_rows: 1,
            ..limits
        },
        CombatDataLimits {
            attack_sets: ApcLimits {
                groups: 0,
                sets: 1,
                parameters: 2,
            },
            ..limits
        },
        CombatDataLimits {
            attack_sets: ApcLimits {
                groups: 0,
                sets: 2,
                parameters: 1,
            },
            ..limits
        },
    ] {
        assert!(PreparedCombatData::from_decoded(revision(), data.clone(), limits).is_err());
    }
    let mut malformed = data.clone();
    malformed.person_parameters = Arc::from(&malformed.person_parameters[..PERSONAL_STRIDE + 1]);
    assert!(PreparedCombatData::from_decoded(revision(), malformed, limits).is_err());
    let mut malformed = data.clone();
    malformed.enemy_parameters = Arc::from(&malformed.enemy_parameters[..0x6C + 1]);
    assert!(PreparedCombatData::from_decoded(revision(), malformed, limits).is_err());
    let mut malformed = data.clone();
    malformed.experience_growth = Arc::from(&malformed.experience_growth[..10]);
    assert!(PreparedCombatData::from_decoded(revision(), malformed, limits).is_err());
    let mut malformed = data;
    malformed.experience_thresholds = Arc::from([0i32; 2]);
    assert!(PreparedCombatData::from_decoded(revision(), malformed, limits).is_err());
}

#[test]
fn rejects_source_changes_short_reads_and_output_limits_before_publication() {
    let mut source = source();
    let limits = CombatDataLimits::default();
    assert!(
        PreparedCombatData::load(
            &source,
            lycoris_core::GameBuild::Usa,
            CombatDataLimits {
                read_bytes: 1,
                ..limits
            }
        )
        .is_err()
    );
    assert_eq!(source.reads.get(), 0);
    assert!(
        PreparedCombatData::load(
            &source,
            lycoris_core::GameBuild::Usa,
            CombatDataLimits {
                decoded_bytes: 1,
                ..limits
            }
        )
        .is_err()
    );
    source.changed = true;
    assert!(
        PreparedCombatData::load(&source, lycoris_core::GameBuild::Usa, limits)
            .is_err_and(|error| error.to_string() == "changed")
    );
    source.changed = false;
    source.short = Some(DiskIndex(5));
    assert_eq!(
        PreparedCombatData::load(&source, lycoris_core::GameBuild::Usa, limits)
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::UnexpectedEof)
    );
    source.short = None;
    source.files.remove(&DiskIndex(206));
    assert!(PreparedCombatData::load(&source, lycoris_core::GameBuild::Usa, limits).is_err());
}

#[test]
fn usa_retail_battle_tables_from_configured_source() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(&PathBuf::from(path), 32 * 1024 * 1024)?;
    let prepared = PreparedCombatData::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        CombatDataLimits::default(),
    )?;
    assert_eq!(prepared.person_parameters().len(), 305 * PERSONAL_STRIDE);
    assert_eq!(prepared.enemy_parameters().len(), 206 * 0x6C);
    assert_eq!(prepared.skills().len(), 50);
    assert_eq!(prepared.thresholds()[0][2], 15);
    assert!(prepared.enemy_record(1001, 0).is_some());
    assert!(prepared.person_record(1).is_some());
    assert_eq!(
        BattleSetFile::parse(
            &prepared.item_attacks(),
            BattleSetKind::Item,
            ApcLimits::default()
        )?
        .sets()
        .len(),
        46
    );
    assert_eq!(
        BattleSetFile::parse(
            &prepared.tactics(),
            BattleSetKind::Tactics,
            ApcLimits::default()
        )?
        .sets()
        .len(),
        30
    );
    Ok(())
}
