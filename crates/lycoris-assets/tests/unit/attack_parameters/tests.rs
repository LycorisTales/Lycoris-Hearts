use super::*;
use lycoris_core::DiskIndex;
use lycoris_formats::source::open_source;
use std::{cell::Cell, path::PathBuf};

fn apc(power: f32) -> Vec<u8> {
    let mut data = vec![0u8; 0x40 + 12 + 16 + 0x3C];
    data[..4].copy_from_slice(b"0CPA");
    data[4..8].copy_from_slice(&0x0002_0A00u32.to_le_bytes());
    data[8..10].copy_from_slice(&1u16.to_le_bytes());
    data[0x40] = 3;
    data[0x43] = 1;
    data[0x4A..0x4C].copy_from_slice(&88u16.to_le_bytes());
    data[0x4E] = 1;
    data[0x4F] = 5;
    data[0x5E] = 0x80;
    data[0x6B] = 1;
    data[0x70..0x74].copy_from_slice(&power.to_le_bytes());
    data
}

fn stored(payload: &[u8], next_delta: u32) -> Vec<u8> {
    let mut data = b"SLZ\0".to_vec();
    for word in [payload.len() as u32, payload.len() as u32, next_delta] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data.extend_from_slice(payload);
    data
}

fn archive(members: &[Vec<u8>], slots: &[Option<usize>]) -> Vec<u8> {
    let mut offsets = Vec::new();
    let mut offset = 0usize;
    for member in members {
        offsets.push(offset);
        offset += member.len();
    }
    let mut data = b"Kods".to_vec();
    data.extend_from_slice(&(slots.len() as u32).to_le_bytes());
    for slot in slots {
        let value = slot.map_or(u32::MAX, |member| offsets[member] as u32);
        data.extend_from_slice(&value.to_le_bytes());
    }
    for member in members {
        data.extend_from_slice(member);
    }
    data
}

struct Source {
    bytes: Vec<u8>,
    reads: Cell<usize>,
    validations: Cell<usize>,
    changed: bool,
    short: bool,
    without_revision: bool,
}

impl Source {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            reads: Cell::new(0),
            validations: Cell::new(0),
            changed: false,
            short: false,
            without_revision: false,
        }
    }
}

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        if self.without_revision {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "fixture has no revision",
            ));
        }
        Ok(SourceRevision::Folder {
            root: "attack-fixture".into(),
            files: vec![],
        })
    }

    fn validate_revision(&self, _: &SourceRevision) -> io::Result<()> {
        self.validations.set(self.validations.get() + 1);
        if self.changed {
            Err(io::Error::other("changed"))
        } else {
            Ok(())
        }
    }

    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(183)]
    }

    fn size(&self, file: DiskIndex) -> io::Result<u64> {
        assert_eq!(file, DiskIndex(183));
        Ok(self.bytes.len() as u64)
    }

    fn read_range(&self, file: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        assert_eq!(
            (file, offset, length),
            (DiskIndex(183), 0, self.bytes.len() as u64)
        );
        self.reads.set(self.reads.get() + 1);
        Ok(self.bytes[..self.bytes.len() - usize::from(self.short)].to_vec())
    }
}

#[test]
fn prepares_both_compression_layers_and_retains_aliases_and_missing_slots() -> io::Result<()> {
    let member = stored(&apc(1.25), 0);
    let encoded = stored(&archive(&[member], &[Some(0), None, Some(0)]), 0);
    let source = Source::new(encoded);
    let prepared = PreparedAttackParameters::load(&source, AttackPreparationLimits::default())?;
    assert_eq!(
        (
            prepared.slot_count(),
            prepared.live_slot_count(),
            prepared.member_count()
        ),
        (3, 2, 1)
    );
    assert_eq!(
        prepared.counts(),
        ApcCounts {
            groups: 1,
            sets: 1,
            parameters: 1
        }
    );
    assert_eq!(source.reads.get(), 1);
    assert_eq!(source.validations.get(), 1);
    let first = prepared
        .member(0)
        .ok_or_else(|| io::Error::other("fixture member missing"))?;
    let alias = prepared
        .member(2)
        .ok_or_else(|| io::Error::other("fixture alias missing"))?;
    assert!(
        std::ptr::eq(first, alias),
        "aliased slots share one immutable parsed member"
    );
    assert!(prepared.member(1).is_none());
    assert!(prepared.member(3).is_none());
    for _ in 0..64 {
        let group = prepared
            .select(2, [3, 7, 8])
            .ok_or_else(|| io::Error::other("fixture group missing"))?;
        assert_eq!(group.sets()[0].parameters()[0].power, 1.25);
        assert!(prepared.select(2, [4, 7, 8]).is_none());
    }
    assert_eq!(source.reads.get(), 1, "lookups retain no source access");
    Ok(())
}

#[test]
fn decodes_block_zero_and_accepts_unwrapped_native_payloads() -> io::Result<()> {
    let mut member = stored(&apc(2.0), 0xFFFF);
    member.extend_from_slice(b"unconsumed following block");
    let raw_archive = archive(&[member], &[Some(0)]);
    let mut bytes = stored(&raw_archive, 0xFFFF);
    bytes.extend_from_slice(b"unconsumed following outer block");
    let prepared =
        PreparedAttackParameters::load(&Source::new(bytes), AttackPreparationLimits::default())?;
    assert_eq!(prepared.counts().parameters, 1);
    let raw_archive = archive(&[apc(3.0)], &[Some(0)]);
    let prepared = PreparedAttackParameters::load(
        &Source::new(raw_archive),
        AttackPreparationLimits::default(),
    )?;
    assert_eq!(prepared.member_count(), 1);
    Ok(())
}

#[test]
fn enforces_aggregate_decoded_and_parsed_budgets_across_distinct_members() -> io::Result<()> {
    let member = apc(1.0);
    let raw_archive = archive(
        &[stored(&member, 0), stored(&apc(2.0), 0)],
        &[Some(0), Some(0), None, Some(1)],
    );
    let decoded_bytes = raw_archive.len() + member.len() * 2;
    let source = Source::new(stored(&raw_archive, 0));
    let exact = AttackPreparationLimits {
        read_bytes: source.bytes.len(),
        decoded_bytes,
        slots: 4,
        apc: ApcLimits {
            groups: 2,
            sets: 2,
            parameters: 2,
        },
    };
    let prepared = PreparedAttackParameters::load(&source, exact)?;
    assert_eq!(prepared.decoded_bytes(), decoded_bytes);
    assert_eq!(
        prepared.counts(),
        ApcCounts {
            groups: 2,
            sets: 2,
            parameters: 2
        }
    );
    assert_eq!(prepared.live_slot_count(), 3);
    for limits in [
        AttackPreparationLimits {
            read_bytes: source.bytes.len() - 1,
            ..exact
        },
        AttackPreparationLimits {
            decoded_bytes: raw_archive.len() - 1,
            ..exact
        },
        AttackPreparationLimits {
            decoded_bytes: decoded_bytes - 1,
            ..exact
        },
        AttackPreparationLimits { slots: 3, ..exact },
        AttackPreparationLimits {
            apc: ApcLimits {
                groups: 1,
                ..exact.apc
            },
            ..exact
        },
        AttackPreparationLimits {
            apc: ApcLimits {
                sets: 1,
                ..exact.apc
            },
            ..exact
        },
        AttackPreparationLimits {
            apc: ApcLimits {
                parameters: 1,
                ..exact.apc
            },
            ..exact
        },
    ] {
        assert!(
            PreparedAttackParameters::load(&source, limits).is_err(),
            "budget {limits:?}"
        );
    }
    Ok(())
}

#[test]
fn bounds_source_reads_and_refuses_short_or_changed_sources_before_publication() {
    let mut source = Source::new(stored(&archive(&[stored(&apc(1.0), 0)], &[Some(0)]), 0));
    let limits = AttackPreparationLimits::default();
    assert!(
        PreparedAttackParameters::load(
            &source,
            AttackPreparationLimits {
                read_bytes: 1,
                ..limits
            }
        )
        .is_err()
    );
    assert_eq!(source.reads.get(), 0);
    source.without_revision = true;
    assert!(PreparedAttackParameters::load(&source, limits).is_err());
    assert_eq!(source.reads.get(), 0);
    source.without_revision = false;
    source.short = true;
    assert_eq!(
        PreparedAttackParameters::load(&source, limits)
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::UnexpectedEof)
    );
    assert_eq!(source.validations.get(), 0);
    source.short = false;
    source.changed = true;
    assert!(
        PreparedAttackParameters::load(&source, limits)
            .is_err_and(|error| error.to_string() == "changed")
    );
    assert_eq!(source.validations.get(), 1);
}

#[test]
fn rejects_malformed_container_pointers_compression_and_member_headers() {
    let raw_archive = archive(&[stored(&apc(1.0), 0)], &[Some(0)]);
    let mut malformed = raw_archive.clone();
    malformed[8..12].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
    assert!(
        PreparedAttackParameters::load(&Source::new(malformed), AttackPreparationLimits::default())
            .is_err()
    );
    for at in [0usize, 12] {
        let mut malformed = raw_archive.clone();
        malformed[at] ^= 0xFF;
        assert!(
            PreparedAttackParameters::load(
                &Source::new(malformed),
                AttackPreparationLimits::default()
            )
            .is_err()
        );
    }
    let encoded = stored(&raw_archive, 0);
    for length in [0usize, 3, 15, encoded.len() - 1] {
        let malformed = encoded[..length].to_vec();
        assert!(
            PreparedAttackParameters::load(
                &Source::new(malformed),
                AttackPreparationLimits::default()
            )
            .is_err()
        );
    }
    for (at, word) in [(4usize, u32::MAX), (8, u32::MAX)] {
        let mut malformed = encoded.clone();
        malformed[at..at + 4].copy_from_slice(&word.to_le_bytes());
        assert!(
            PreparedAttackParameters::load(
                &Source::new(malformed),
                AttackPreparationLimits::default()
            )
            .is_err()
        );
    }
    let mut malformed = encoded;
    malformed[3] = 4;
    assert!(
        PreparedAttackParameters::load(&Source::new(malformed), AttackPreparationLimits::default())
            .is_err()
    );
    let malformed = archive(&[stored(&b"0CPA"[..], 0)], &[Some(0)]);
    assert!(
        PreparedAttackParameters::load(&Source::new(malformed), AttackPreparationLimits::default())
            .is_err()
    );
}

/// Optional full-disc acceptance, with no checked-in game bytes or machine path.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH pointing to the USA retail game source"]
fn usa_retail_attack_archive_from_configured_source() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "set LYCORIS_GAME_PATH to the USA retail game source",
        )
    })?;
    let limits = AttackPreparationLimits::default();
    let source = open_source(&PathBuf::from(path), limits.read_bytes as u64)?;
    let prepared = PreparedAttackParameters::load(source.as_ref(), limits)?;
    assert_eq!(prepared.slot_count(), 1172);
    assert_eq!(prepared.live_slot_count(), 331);
    assert_eq!(prepared.member_count(), 331);
    assert_eq!(
        prepared.counts(),
        ApcCounts {
            groups: 355,
            sets: 1062,
            parameters: 1237
        }
    );
    Ok(())
}
