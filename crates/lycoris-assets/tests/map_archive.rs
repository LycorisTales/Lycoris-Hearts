use lycoris_assets::map_archive::PreparedMapArchive;
use lycoris_core::DiskIndex;
use lycoris_formats::{revision::SourceRevision, source::AssetSource};
use std::{cell::Cell, io};

struct Source {
    bytes: Vec<u8>,
    reads: Cell<usize>,
    changed: bool,
}

#[test]
fn attachment_decoding_obeys_aggregate_budget() -> io::Result<()> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&10u32.to_le_bytes());
    for value in [
        u32::MAX,
        0,
        20,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    for payload in [*b"RBAD", *b"Kods"] {
        bytes.extend_from_slice(b"SLZ\0");
        for word in [4u32, 4, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&payload);
    }
    let source = Source {
        bytes,
        reads: Cell::new(0),
        changed: false,
    };
    let prepared =
        PreparedMapArchive::load(&source, 303, 100)?.ok_or_else(|| io::Error::other("missing"))?;
    let decoded = prepared.decode_attachments(8)?;
    assert_eq!(decoded[0].as_deref(), Some(b"RBAD".as_slice()));
    assert_eq!(decoded[1].as_deref(), Some(b"Kods".as_slice()));
    assert!(decoded[2..].iter().all(Option::is_none));
    assert!(prepared.decode_attachments(7).is_err());
    assert_eq!(source.reads.get(), 1);
    Ok(())
}
impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Ok(SourceRevision::Folder {
            root: "fixture".into(),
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
        vec![DiskIndex(509)]
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        assert_eq!(disk, DiskIndex(509));
        Ok(self.bytes.len() as u64)
    }
    fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
        Ok(self.bytes.clone())
    }
}

/// A read made inside an open session must not re-establish the session's
/// identity: `AssetSource::revision` is `O(files)` on a folder source and
/// `validate_revision`'s default takes it a second time, so one call is two
/// full enumerations — half a second on a full game folder, charged to
/// whichever thread asked. `lycoris_formats::revision` states the rule
/// ("preparation-boundary metadata revisions, never invoked from
/// simulation/audio") and this test is where it is kept.
#[test]
fn a_session_read_takes_no_source_revision_and_a_preparation_read_still_does() -> io::Result<()> {
    struct Counting {
        inner: Source,
        revisions: Cell<usize>,
        validations: Cell<usize>,
    }
    impl AssetSource for Counting {
        fn revision(&self) -> io::Result<SourceRevision> {
            self.revisions.set(self.revisions.get() + 1);
            self.inner.revision()
        }
        fn validate_revision(&self, expected: &SourceRevision) -> io::Result<()> {
            self.validations.set(self.validations.get() + 1);
            self.inner.validate_revision(expected)
        }
        fn indices(&self) -> Vec<DiskIndex> {
            self.inner.indices()
        }
        fn size(&self, disk: DiskIndex) -> io::Result<u64> {
            self.inner.size(disk)
        }
        fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            self.inner.read_range(disk, offset, length)
        }
    }
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&2u32.to_le_bytes());
    for value in [u32::MAX, u32::MAX] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    let source = Counting {
        inner: Source {
            bytes,
            reads: Cell::new(0),
            changed: false,
        },
        revisions: Cell::new(0),
        validations: Cell::new(0),
    };
    let session = PreparedMapArchive::load_in_session(&source, 303, 100)?
        .ok_or_else(|| io::Error::other("missing"))?;
    assert_eq!(source.inner.reads.get(), 1, "the archive was still read");
    assert!(
        session.revision.is_none(),
        "a session read carries no revision because it took none"
    );
    assert_eq!((source.revisions.get(), source.validations.get()), (0, 0));
    let prepared =
        PreparedMapArchive::load(&source, 303, 100)?.ok_or_else(|| io::Error::other("missing"))?;
    assert!(prepared.revision.is_some());
    assert_eq!(
        (source.revisions.get(), source.validations.get()),
        (1, 1),
        "the preparation boundary still brackets its read"
    );
    assert_eq!(prepared.bytes(), session.bytes());
    assert_eq!(prepared.attachments(), session.attachments());
    Ok(())
}

#[test]
fn preparation_bounds_reads_and_retains_attachment_order() -> io::Result<()> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&10u32.to_le_bytes());
    for value in [
        u32::MAX,
        4,
        0,
        4,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        8,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&[0; 12]);
    let mut source = Source {
        bytes,
        reads: Cell::new(0),
        changed: false,
    };
    assert!(PreparedMapArchive::load(&source, 303, 59).is_err());
    assert_eq!(source.reads.get(), 0);
    let prepared =
        PreparedMapArchive::load(&source, 303, 60)?.ok_or_else(|| io::Error::other("missing"))?;
    assert_eq!(
        prepared.attachments(),
        &[
            Some(52),
            Some(48),
            Some(52),
            None,
            None,
            None,
            None,
            None,
            Some(56)
        ]
    );
    assert_eq!(prepared.bytes(), source.bytes);
    source.changed = true;
    assert!(PreparedMapArchive::load(&source, 303, 60).is_err());
    source.changed = false;
    source.bytes[12..16].copy_from_slice(&100u32.to_le_bytes());
    // Each slot resolves on its own: an attachment pointing past the
    // archive is absent and the rest are kept.
    let damaged =
        PreparedMapArchive::load(&source, 303, 60)?.ok_or_else(|| io::Error::other("missing"))?;
    assert_eq!(damaged.attachments()[0], None);
    assert_eq!(damaged.attachments()[1..], prepared.attachments()[1..]);
    Ok(())
}

/// One attachment read takes the slot table and that block, and answers as
/// the whole-archive read does.
#[test]
fn one_attachment_read_takes_only_its_block() -> io::Result<()> {
    struct Ranged {
        bytes: Vec<u8>,
        read: Cell<u64>,
    }
    impl AssetSource for Ranged {
        fn indices(&self) -> Vec<DiskIndex> {
            vec![DiskIndex(509)]
        }
        fn size(&self, disk: DiskIndex) -> io::Result<u64> {
            if disk == DiskIndex(509) {
                Ok(self.bytes.len() as u64)
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        }
        fn read_range(&self, _: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            self.read.set(self.read.get() + length);
            let start = usize::try_from(offset).map_err(io::Error::other)?;
            let end = usize::try_from(offset + length).map_err(io::Error::other)?;
            self.bytes
                .get(start..end)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
        }
    }
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&10u32.to_le_bytes());
    for value in [
        u32::MAX,
        0,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        20,
        u32::MAX,
        u32::MAX,
        100_000,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    for payload in [*b"RBAD", *b"NAME"] {
        bytes.extend_from_slice(b"SLZ\0");
        for word in [4u32, 4, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&payload);
    }
    bytes.resize(8192, 0);
    let source = Ranged {
        bytes,
        read: Cell::new(0),
    };
    let name = PreparedMapArchive::read_attachment_in_session(&source, 303, 6, 1 << 20, 64)?;
    assert_eq!(name, Some(Some(b"NAME".to_vec())));
    assert!(source.read.get() < 4096, "read {} bytes", source.read.get());
    let whole = PreparedMapArchive::load_in_session(&source, 303, 1 << 20)?
        .ok_or_else(|| io::Error::other("missing"))?;
    for slot in [1, 2, 6, 9, 10] {
        assert_eq!(
            PreparedMapArchive::read_attachment_in_session(&source, 303, slot, 1 << 20, 64)?,
            Some(whole.decode_attachment(slot, 64)?),
            "slot {slot}"
        );
    }
    assert!(PreparedMapArchive::read_attachment_in_session(&source, 303, 6, 1 << 20, 3).is_err());
    assert!(whole.decode_attachment(6, 3).is_err());
    assert!(PreparedMapArchive::read_attachment_in_session(&source, 303, 6, 100, 64).is_err());
    let absent = PreparedMapArchive::read_attachment_in_session(&source, 304, 6, 1 << 20, 64)?;
    assert_eq!(absent, None);
    Ok(())
}
