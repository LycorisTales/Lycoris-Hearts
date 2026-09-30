use lycoris_core::DiskIndex;
use lycoris_formats::{compare::compare_sources, source::AssetSource};
use std::io;

struct Source {
    bytes: Vec<u8>,
    index: DiskIndex,
    short: bool,
}
impl Source {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            index: DiskIndex(42),
            short: false,
        }
    }
}
impl AssetSource for Source {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![self.index]
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        Ok(self.bytes.len() as u64)
    }
    fn read_range(&self, _: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        if self.short {
            return Ok(Vec::new());
        }
        self.bytes
            .get(offset as usize..(offset + length) as usize)
            .map(|s| s.to_vec())
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
    }
}
#[test]
fn compares_in_bounded_chunks_and_cancels() -> io::Result<()> {
    let source = Source::new(vec![7; 2 * 1024 * 1024 + 3]);
    let mut last_bytes = 0;
    let result = compare_sources(&source, &source, |state| {
        assert!(state.bytes_complete - last_bytes <= 1024 * 1024);
        last_bytes = state.bytes_complete;
        true
    })?;
    assert_eq!(result.files_complete, 1);
    assert_eq!(result.bytes_complete, source.bytes.len() as u64);
    assert_eq!(
        compare_sources(&source, &source, |s| s.bytes_complete == 0)
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    assert_eq!(
        compare_sources(&source, &source, |_| false)
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    Ok(())
}
#[test]
fn rejects_sets_sizes_bytes_and_short_reads() {
    let a = Source::new(b"abc".to_vec());
    let b = Source::new(b"abz".to_vec());
    assert!(
        compare_sources(&a, &b, |_| true)
            .err()
            .is_some_and(|e| e.to_string().contains("42 differs at byte 2"))
    );
    assert!(compare_sources(&a, &Source::new(vec![0; 2]), |_| true).is_err());
    let other = Source {
        index: DiskIndex(43),
        ..Source::new(a.bytes.clone())
    };
    assert!(compare_sources(&a, &other, |_| true).is_err());
    let short = Source {
        short: true,
        ..Source::new(a.bytes.clone())
    };
    assert_eq!(
        compare_sources(&a, &short, |_| true)
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::UnexpectedEof)
    );
}
