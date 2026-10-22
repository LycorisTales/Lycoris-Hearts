use lycoris_core::DiskIndex;
use lycoris_formats::{
    embedded::TOC_LBA,
    iso::{IsoSource, SECTOR, TOC_BYTES, TOC_ENTRIES, parse_root_directory, transform_toc},
    source::AssetSource,
};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static SERIAL: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(data: &[u8]) -> io::Result<Self> {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-fixtures");
        fs::create_dir_all(&base)?;
        let path = base.join(format!(
            "iso-{}-{}.iso",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        std::io::Write::write_all(&mut file, data)?;
        Ok(Self(path))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn record(name: &[u8], lba: u32, length: u32, directory: bool) -> Vec<u8> {
    let mut bytes = vec![0; (33 + name.len() + 1) & !1];
    bytes[0] = bytes.len() as u8;
    bytes[2..6].copy_from_slice(&lba.to_le_bytes());
    bytes[6..10].copy_from_slice(&lba.to_be_bytes());
    bytes[10..14].copy_from_slice(&length.to_le_bytes());
    bytes[14..18].copy_from_slice(&length.to_be_bytes());
    bytes[25] = if directory { 2 } else { 0 };
    bytes[32] = name.len() as u8;
    bytes[33..33 + name.len()].copy_from_slice(name);
    bytes
}
/// A valid volume with one boot executable, its TOC at LBA 24 and one 2048-byte
/// payload at LBA 52. It ends far short of the embedded TOC LBA, so it opens
/// through [`IsoSource::open_with_toc_lba`].
fn disc() -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; 54 * SECTOR as usize];
    let pvd = 16 * SECTOR as usize;
    bytes[pvd..pvd + 7].copy_from_slice(&[1, b'C', b'D', b'0', b'0', b'1', 1]);
    bytes[pvd + 0x28..pvd + 0x2f].copy_from_slice(b"FIXTURE");
    let root = record(&[0], 20, 2048, true);
    bytes[pvd + 0x9c..pvd + 0x9c + root.len()].copy_from_slice(&root);
    let boot = record(b"SLUS_212.62;1", 22, 64, false);
    bytes[20 * 2048..20 * 2048 + boot.len()].copy_from_slice(&boot);
    let mut toc = vec![0; TOC_ENTRIES * 3];
    toc[1] = 52;
    toc[TOC_ENTRIES + 1] = 1;
    toc[TOC_ENTRIES * 2 + 1] = 0x12345678;
    transform_toc(&mut toc)?;
    for (i, value) in toc.into_iter().enumerate() {
        bytes[24 * 2048 + i * 4..24 * 2048 + i * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[52 * 2048..53 * 2048].fill(0x5a);
    Ok(bytes)
}
#[test]
fn discovers_indexed_payload_and_synthesizes_toc() -> io::Result<()> {
    let fixture = Fixture::new(&disc()?)?;
    let source = IsoSource::open_with_toc_lba(&fixture.0, 2048, 24)?;
    assert_eq!(source.toc_lba, 24);
    assert_eq!(source.toc.len(), TOC_ENTRIES);
    assert_eq!(
        source.toc.get(1).map(|entry| entry.logical_id),
        Some(0x12345678)
    );
    assert_eq!(source.indices(), [DiskIndex(0), DiskIndex(1)]);
    assert_eq!(source.size(DiskIndex(0))?, TOC_BYTES as u64);
    assert_eq!(source.read_range(DiskIndex(1), 2040, 8)?, [0x5a; 8]);
    assert!(source.read_range(DiskIndex(1), 2040, 9).is_err());
    assert!(source.read_range(DiskIndex(0), 0, 2049).is_err());
    assert!(source.read_range(DiskIndex(1), u64::MAX, 1).is_err());
    assert!(source.size(DiskIndex(2)).is_err());
    Ok(())
}
#[test]
fn reads_toc_at_embedded_lba() -> io::Result<()> {
    let bytes = disc()?;
    assert!(u64::from(TOC_LBA) * SECTOR > bytes.len() as u64);
    let error = IsoSource::open(&Fixture::new(&bytes)?.0, 65536)
        .err()
        .ok_or_else(|| io::Error::other("TOC beyond the image must not open"))?;
    assert_eq!(error.to_string(), "extent exceeds disc image");
    let mut bytes = disc()?;
    bytes[20 * 2048 + 33..20 * 2048 + 37].copy_from_slice(b"XXXX");
    let error = IsoSource::open(&Fixture::new(&bytes)?.0, 65536)
        .err()
        .ok_or_else(|| io::Error::other("missing boot executable must not open"))?;
    assert_eq!(error.to_string(), "expected one SLUS/SLPM boot executable");
    Ok(())
}
#[test]
fn rejects_directory_truncation_duplicates_and_bad_extents() {
    let a = record(b"A;1", 1, 4, false);
    assert!(parse_root_directory(&a[..a.len() - 1], 65536).is_err());
    assert!(parse_root_directory(&[a.clone(), a.clone()].concat(), 65536).is_err());
    assert!(parse_root_directory(&a, 2048).is_err());
    assert!(parse_root_directory(&[1], 65536).is_err());
}

#[test]
fn image_change_requires_reopen_before_reusing_toc() -> io::Result<()> {
    let fixture = Fixture::new(&disc()?)?;
    let source = IsoSource::open_with_toc_lba(&fixture.0, 65536, 24)?;
    let revision = source.revision()?;
    source.validate_revision(&revision)?;
    let mut file = fs::OpenOptions::new().append(true).open(&fixture.0)?;
    std::io::Write::write_all(&mut file, &[0])?;
    assert!(source.revision().is_err());
    assert!(source.validate_revision(&revision).is_err());
    let reopened = IsoSource::open_with_toc_lba(&fixture.0, 65536, 24)?;
    assert_ne!(reopened.revision()?, revision);
    Ok(())
}
