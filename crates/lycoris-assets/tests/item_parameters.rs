use lycoris_assets::item_parameters::PreparedItemParameters;
use lycoris_core::DiskIndex;
use lycoris_formats::{revision::SourceRevision, source::AssetSource};
use std::{cell::Cell, io};

struct Source {
    bytes: Vec<u8>,
    reads: Cell<usize>,
    changed: bool,
    short: bool,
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
        vec![DiskIndex(23)]
    }
    fn size(&self, id: DiskIndex) -> io::Result<u64> {
        assert_eq!(id, DiskIndex(23));
        Ok(self.bytes.len() as u64)
    }
    fn read_range(&self, id: DiskIndex, offset: u64, len: u64) -> io::Result<Vec<u8>> {
        assert_eq!(
            (id, offset, len),
            (DiskIndex(23), 0, self.bytes.len() as u64)
        );
        self.reads.set(self.reads.get() + 1);
        Ok(self.bytes[..self.bytes.len() - usize::from(self.short)].to_vec())
    }
}

#[test]
fn preparation_bounds_source_and_block_zero_and_rejects_revision_changes() -> io::Result<()> {
    let mut bytes = b"SLZ\0".to_vec();
    for word in [28u32, 28, 44] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&[0; 28]);
    bytes.extend_from_slice(b"ignored next block");
    let mut source = Source {
        bytes,
        reads: Cell::new(0),
        changed: false,
        short: false,
    };
    assert!(PreparedItemParameters::load(&source, 1, 28, 1).is_err());
    assert_eq!(source.reads.get(), 0);
    let prepared = PreparedItemParameters::load(&source, 100, 28, 1)?;
    assert_eq!(prepared.bytes(), &[0; 28]);
    assert_eq!(prepared.table()?.record(0)?.kind(), 0);
    assert_eq!(source.reads.get(), 1);
    assert!(PreparedItemParameters::load(&source, 100, 27, 1).is_err());
    assert!(PreparedItemParameters::load(&source, 100, 28, 0).is_err());
    source.changed = true;
    assert!(PreparedItemParameters::load(&source, 100, 28, 1).is_err());
    source.changed = false;
    source.short = true;
    assert!(PreparedItemParameters::load(&source, 100, 28, 1).is_err());
    source.short = false;
    source.bytes = vec![0; 28];
    assert_eq!(
        PreparedItemParameters::load(&source, 28, 28, 1)?.bytes(),
        &[0; 28]
    );
    Ok(())
}
