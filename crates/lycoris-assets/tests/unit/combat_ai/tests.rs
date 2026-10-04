use super::*;
use lycoris_core::DiskIndex;
use lycoris_formats::source::open_source;
use std::{cell::Cell, path::PathBuf};

fn table(values: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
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
    let mut bytes = table(&values);
    bytes.extend_from_slice(&payload);
    bytes
}

fn stored(payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"SLZ\0".to_vec();
    for value in [payload.len() as u32, payload.len() as u32, 0] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

fn bcb() -> Vec<u8> {
    let mut bytes = vec![0u8; 68];
    bytes[..4].copy_from_slice(b"1bcb");
    bytes[4..8].copy_from_slice(&0x0001_1600u32.to_le_bytes());
    bytes[0x10..0x14].copy_from_slice(&64u32.to_le_bytes());
    bytes
}

struct Source {
    files: BTreeMap<DiskIndex, Vec<u8>>,
    reads: Cell<usize>,
    changed: bool,
    short: Option<DiskIndex>,
}
impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Ok(SourceRevision::Folder {
            root: "combat-ai-fixture".into(),
            files: vec![],
        })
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

fn fixture_source(program: &[u8]) -> Source {
    let encoded = stored(program);
    let length = encoded.len() as u32;
    let mut regions = [0u32; 10];
    regions[9] = length;
    let region_header = table(&regions);
    let list_header = table(&[u32::MAX, 0, length]);
    let mut group_members = vec![None; 20];
    group_members[10] = Some(region_header);
    group_members[19] = Some(list_header);
    let group = internal(&group_members);
    let index = internal(&[None, None, Some(stored(&group))]);
    Source {
        files: BTreeMap::from([(DiskIndex(5), index), (DiskIndex(1207), encoded)]),
        reads: Cell::new(0),
        changed: false,
        short: None,
    }
}

#[test]
fn discovers_algorithm_lists_through_existing_data_center_and_retains_missing_selector()
-> io::Result<()> {
    let source = fixture_source(&bcb());
    let prepared = PreparedCombatAi::load(&source, &[1, 1, 305, 4001], CombatAiLimits::default())?;
    assert_eq!(prepared.script_count(), 1);
    assert_eq!(prepared.counts(), BcbCounts::default());
    assert_eq!(prepared.decoded_bytes(), 68);
    assert_eq!(
        prepared.read_bytes(),
        source.files.values().map(Vec::len).sum::<usize>()
    );
    assert!(
        prepared.get(1, 0).is_none(),
        "missing selector is available for the native list1 fallback"
    );
    let program = prepared
        .get(1, 1)
        .ok_or_else(|| io::Error::other("fixture algorithm missing"))?;
    assert_eq!(program.root.every_frame, Some(64));
    assert_eq!(program.decode_instruction(64)?.opcode, 0);
    let reads = source.reads.get();
    for _ in 0..32 {
        assert!(Arc::ptr_eq(
            &program,
            &prepared
                .get(1, 1)
                .ok_or_else(|| io::Error::other("fixture algorithm missing"))?
        ));
    }
    assert_eq!(source.reads.get(), reads);
    assert_eq!(
        prepared.programs().map(|(key, _)| key).collect::<Vec<_>>(),
        [(1, 1)]
    );
    Ok(())
}

#[test]
fn enforces_aggregate_source_output_character_script_and_index_budgets() {
    let source = fixture_source(&bcb());
    let read = source.files.values().map(Vec::len).sum::<usize>();
    let exact = CombatAiLimits {
        read_bytes: read,
        decoded_bytes: 68,
        index_bytes: source.files[&DiskIndex(5)].len(),
        characters: 1,
        scripts: 1,
        ..CombatAiLimits::default()
    };
    assert!(PreparedCombatAi::load(&source, &[1], exact).is_ok());
    for limits in [
        CombatAiLimits {
            read_bytes: read - 1,
            ..exact
        },
        CombatAiLimits {
            decoded_bytes: 67,
            ..exact
        },
        CombatAiLimits {
            index_bytes: 1,
            ..exact
        },
        CombatAiLimits {
            characters: 0,
            ..exact
        },
        CombatAiLimits {
            scripts: 0,
            ..exact
        },
        CombatAiLimits {
            bcb: BcbLimits {
                bytes: 67,
                ..exact.bcb
            },
            ..exact
        },
    ] {
        assert!(
            PreparedCombatAi::load(&source, &[1], limits).is_err(),
            "budget {limits:?}"
        );
    }
}

#[test]
fn refuses_changed_sources_short_reads_and_invalid_algorithm_bytes() {
    let mut source = fixture_source(&bcb());
    source.changed = true;
    assert!(
        PreparedCombatAi::load(&source, &[1], CombatAiLimits::default())
            .is_err_and(|error| error.to_string() == "changed")
    );
    source.changed = false;
    for disk in [DiskIndex(5), DiskIndex(1207)] {
        source.short = Some(disk);
        assert_eq!(
            PreparedCombatAi::load(&source, &[1], CombatAiLimits::default())
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::UnexpectedEof)
        );
    }
    let malformed = fixture_source(&[0; 68]);
    assert!(
        PreparedCombatAi::load(&malformed, &[1], CombatAiLimits::default())
            .is_err_and(|error| error.to_string().contains("character 1 algorithm 1"))
    );
}

#[test]
fn usa_retail_roster_algorithms_from_configured_source() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(&PathBuf::from(path), 64 * 1024 * 1024)?;
    let prepared = PreparedCombatAi::load(
        source.as_ref(),
        &[1, 7, 17, 1001],
        CombatAiLimits::default(),
    )?;
    assert!(prepared.get(1, 1).is_none());
    assert_eq!(
        prepared.get(7, 1).map(|program| program.bytes().len()),
        Some(44_544)
    );
    assert_eq!(
        prepared.get(17, 1).map(|program| program.bytes().len()),
        Some(44_468)
    );
    assert_eq!(
        prepared.get(1001, 1).map(|program| program.bytes().len()),
        Some(5660)
    );
    assert_eq!(prepared.script_count(), 3);
    Ok(())
}
