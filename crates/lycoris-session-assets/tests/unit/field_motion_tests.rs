use super::*;
use lycoris_formats::revision::SourceRevision;
use std::{cell::Cell, path::PathBuf};

fn kods(words: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(words.len() as u32).to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn members(live: &[usize]) -> Vec<u8> {
    members_count(live, 374)
}

fn members_count(live: &[usize], count: usize) -> Vec<u8> {
    let mut words = vec![u32::MAX; count];
    for index in live {
        words[*index * 2] = 0;
    }
    let mut bytes = kods(&words);

    bytes.push(0x42);
    bytes
}

struct Source {
    index: Vec<u8>,
    entity: Vec<u8>,
    reads: Cell<usize>,
    revisions: Cell<usize>,
    stable: bool,
    revision_supported: bool,
    short: bool,
}

impl Source {
    fn new(entity: Vec<u8>, entries: usize) -> Self {
        Self::new_kind(entity, entries, FIELD_MOTION_KIND as usize)
    }

    fn new_kind(entity: Vec<u8>, entries: usize, kind: usize) -> Self {
        let mut pointers = [u32::MAX; 20];
        pointers[10] = 0;
        pointers[10 + kind + 1] = 48;
        let mut group = kods(&pointers);
        let mut regions = [entity.len() as u32; 10];
        regions[..=kind].fill(0);
        group.extend(kods(&regions));
        let mut offsets = vec![0u32; entries + 1];
        offsets[entries] = entity.len() as u32;
        group.extend(kods(&offsets));
        let mut index = kods(&[u32::MAX, u32::MAX, 0]);
        index.extend_from_slice(b"SLZ\0");
        for word in [group.len() as u32, group.len() as u32, 0] {
            index.extend_from_slice(&word.to_le_bytes());
        }
        index.extend(group);
        Self {
            index,
            entity,
            reads: Cell::new(0),
            revisions: Cell::new(0),
            stable: true,
            revision_supported: true,
            short: false,
        }
    }
}

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        self.revisions.set(self.revisions.get() + 1);
        if !self.revision_supported {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(SourceRevision::Folder {
            root: PathBuf::from("field-motion-fixture"),
            files: Vec::new(),
        })
    }
    fn validate_revision(&self, _: &SourceRevision) -> io::Result<()> {
        if self.stable {
            Ok(())
        } else {
            Err(io::Error::other("fixture source changed"))
        }
    }
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5), DiskIndex(1207)]
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        match disk.0 {
            5 => Ok(self.index.len() as u64),
            1207 => Ok(self.entity.len() as u64),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = match disk.0 {
            5 => &self.index,
            1207 => {
                self.reads.set(self.reads.get() + 1);
                &self.entity
            }
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("fixture range overflow"))?;
        let mut result = bytes
            .get(start..end)
            .ok_or_else(|| io::Error::other("fixture bad range"))?
            .to_vec();
        if self.short && disk.0 == 1207 {
            result.pop();
        }
        Ok(result)
    }
}

#[test]
fn sparse_aliases_use_pointer_presence_and_init_precedence() -> io::Result<()> {
    let bytes = members(&[2, 3, 4, 5, 6, 33, 65, 186]);
    assert_eq!(decode(&bytes)?, [0x1d, 2, 4, 0, 0, 0, 8]);
    assert_eq!(decode(&members(&[]))?, [0; 7]);
    assert_eq!(decode(&kods(&[]))?, [0; 7]);
    Ok(())
}

#[test]
fn battle_groups_use_five_stride_fifty_rows_and_the_same_bounded_cache() -> io::Result<()> {
    let bytes = members_count(&[2, 3, 4, 5, 6, 53, 105, 206], 500);
    let source = Source::new_kind(bytes.clone(), 1, BATTLE_MOTION_KIND as usize);
    assert_eq!(decode_groups(&bytes, 5, 50)?, [0x1d, 2, 4, 0, 8, 0, 0]);
    let mut cache = Cache::default();
    let packed = BATTLE_MOTION_KIND << ANIM_KIND_SHIFT;
    for (group, expected) in [0x1d, 2, 4, 0, 8].into_iter().enumerate() {
        assert_eq!(
            cache.presence(&source, DiskIndex(1207), packed, group as u8)?,
            Some(expected)
        );
    }
    assert_eq!(cache.presence(&source, DiskIndex(1207), packed, 5)?, None);
    assert_eq!(
        cache.action(&source, DiskIndex(1207), packed, 206)?,
        Some(true)
    );
    assert_eq!(
        cache.action(&source, DiskIndex(1207), packed, 205)?,
        Some(false)
    );
    assert_eq!(source.reads.get(), 1);
    assert_eq!(cache.len(), 1);
    Ok(())
}

#[test]
fn malformed_selected_pointer_is_an_error_and_unused_walk_keeps_precedence() -> io::Result<()> {
    let mut bytes = members(&[4]);
    // Index3 is not queried when index4 exists, matching Init's else branch.
    bytes[8 + 6 * 4..12 + 6 * 4].copy_from_slice(&0xffff_fffeu32.to_le_bytes());
    assert_eq!(decode(&bytes)?[0], 1);
    bytes[8 + 8 * 4..12 + 8 * 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&bytes).is_err());
    assert!(decode(b"not a Kods").is_err());
    Ok(())
}

#[test]
fn all_groups_share_one_read_and_cache_is_fixed_fifo() -> io::Result<()> {
    let source = Source::new(members(&[3]), 1);
    let mut cache = Cache::default();
    for group in 0..7 {
        assert_eq!(
            cache.presence(&source, DiskIndex(1207), 1024, group)?,
            Some(if group == 0 { 2 } else { 0 })
        );
    }
    assert_eq!(source.reads.get(), 1);
    assert_eq!(
        source.revisions.get(),
        0,
        "neither a hit nor a miss may scan the source: this runs inside a Run"
    );
    let bytes = cache.bytes();
    for set in 1..65 {
        assert_eq!(
            cache.presence(&source, DiskIndex(1207), 1024 + set, 0)?,
            None
        );
    }
    assert_eq!(cache.len(), 64);
    assert_eq!(cache.bytes(), bytes);
    assert_eq!(cache.presence(&source, DiskIndex(1207), 1024, 0)?, Some(2));
    assert_eq!(source.reads.get(), 2, "oldest entry was evicted");
    assert_eq!(cache.len(), 64);
    Ok(())
}

#[test]
fn unsupported_inputs_do_not_read_and_a_failed_read_caches_nothing() -> io::Result<()> {
    let mut source = Source::new(members(&[3]), 1);
    let mut cache = Cache::default();
    assert_eq!(cache.presence(&source, DiskIndex(1207), 0, 0)?, None);
    assert_eq!(cache.presence(&source, DiskIndex(1207), 1024, 7)?, None);
    assert_eq!(source.revisions.get(), 0);
    // A short read is a refusal, and a refusal stores nothing: the next call
    // reads again rather than answering out of a half-built entry.
    source.short = true;
    assert!(cache.presence(&source, DiskIndex(1207), 1024, 0).is_err());
    assert_eq!(cache.len(), 0);
    source.short = false;

    source.stable = false;
    source.revision_supported = false;
    for _ in 0..3 {
        assert_eq!(cache.presence(&source, DiskIndex(1207), 1024, 0)?, Some(2));
    }
    assert_eq!(cache.len(), 1);
    assert_eq!(
        source.reads.get(),
        2,
        "one read for the short refusal, one kept"
    );
    assert_eq!(
        source.revisions.get(),
        0,
        "no revision scan on any path through the cache"
    );
    assert!(cache.presence(&source, DiskIndex(9999), 1024, 0).is_err());
    Ok(())
}
