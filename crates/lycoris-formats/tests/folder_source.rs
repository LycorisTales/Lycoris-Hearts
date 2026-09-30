//! Folder source enumeration, revision tracking and input validation.
use lycoris_core::DiskIndex;
use lycoris_formats::source::{AssetSource, FolderSource};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> io::Result<Self> {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-fixtures");
        fs::create_dir_all(&base)?;
        let path = base.join(format!(
            "folder-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    fn put(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        fs::write(self.0.join(name), bytes)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn revisions_detect_edits_new_files_and_duplicate_ids() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put("1.bin", b"before")?;
    let source = FolderSource::open(&fixture.0, 1024)?;
    let revision = source.revision()?;
    source.validate_revision(&revision)?;
    fixture.put("1.bin", b"longer after")?;
    assert!(source.validate_revision(&revision).is_err());
    let revision = source.revision()?;
    fixture.put("2.bin", b"new")?;
    assert!(source.revision().is_err());
    fs::remove_file(fixture.0.join("2.bin"))?;
    source.validate_revision(&revision)?;
    fixture.put("01.dat", b"duplicate")?;
    assert!(source.revision().is_err());
    Ok(())
}

#[test]
fn revisions_detect_same_size_changes_with_new_write_time() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put("1.bin", b"abc")?;
    let source = FolderSource::open(&fixture.0, 1024)?;
    let revision = source.revision()?;
    fixture.put("1.bin", b"xyz")?;
    let file = fs::OpenOptions::new()
        .write(true)
        .open(fixture.0.join("1.bin"))?;
    file.set_times(
        fs::FileTimes::new()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(12345)),
    )?;
    assert!(source.validate_revision(&revision).is_err());
    Ok(())
}

#[test]
fn numeric_names_and_fresh_enumeration() -> io::Result<()> {
    let fixture = Fixture::new()?;
    for name in ["0.bin", "12.dat", "004.ext", "53", "notes.txt", "9.1.bin"] {
        fixture.put(name, name.as_bytes())?;
    }
    fs::create_dir(fixture.0.join("90.bin"))?;
    let source = FolderSource::open(&fixture.0, 1024)?;
    assert_eq!(source.indices(), [0, 4, 12, 53].map(DiskIndex));
    assert_eq!(source.read_range(DiskIndex(12), 0, 6)?, b"12.dat");
    fixture.put("99.bin", b"new")?;
    assert!(!source.indices().contains(&DiskIndex(99)));
    assert!(
        FolderSource::open(&fixture.0, 1024)?
            .indices()
            .contains(&DiskIndex(99))
    );
    Ok(())
}

#[test]
fn rejects_empty_missing_ambiguous_and_overflow_indices() -> io::Result<()> {
    let fixture = Fixture::new()?;
    assert!(FolderSource::open(&fixture.0, 1024).is_err());
    assert!(FolderSource::open(&fixture.0.join("missing"), 1024).is_err());
    fixture.put("0001.bin", b"a")?;
    fixture.put("1.dat", b"b")?;
    assert!(FolderSource::open(&fixture.0, 1024).is_err());
    fs::remove_file(fixture.0.join("1.dat"))?;
    fixture.put("4294967296.bin", b"c")?;
    assert!(FolderSource::open(&fixture.0, 1024).is_err());
    Ok(())
}

#[test]
fn reads_are_bounded_exact_and_non_mutating() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put("4.bin", b"abcdef")?;
    let source = FolderSource::open(&fixture.0, 4)?;
    assert_eq!(source.read_range(DiskIndex(4), 2, 3)?, b"cde");
    assert!(source.read_range(DiskIndex(4), 0, 5).is_err());
    assert!(source.read_range(DiskIndex(4), 4, 3).is_err());
    assert!(source.read_range(DiskIndex(4), u64::MAX, 2).is_err());
    assert!(source.read_range(DiskIndex(5), 0, 0).is_err());
    assert_eq!(source.read_range(DiskIndex(4), 6, 0)?, b"");
    assert_eq!(fs::read(fixture.0.join("4.bin"))?, b"abcdef");
    Ok(())
}
