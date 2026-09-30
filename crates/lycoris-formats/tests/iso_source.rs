use lycoris_core::DiskIndex;
use lycoris_formats::{
    iso::{
        IsoSource, SECTOR, TOC_BYTES, TOC_ENTRIES, find_toc_lba, parse_root_directory,
        transform_toc,
    },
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
fn elf(lba: u16) -> Vec<u8> {
    let mut bytes = vec![0; 64];
    bytes[..4].copy_from_slice(b"\x7fELF");
    bytes[16..28].copy_from_slice(&[
        0,
        0,
        2,
        0x3c,
        0x2d,
        0x20,
        0x20,
        2,
        lba as u8,
        (lba >> 8) as u8,
        0x42,
        0x34,
    ]);
    bytes
}
fn disc() -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; 54 * SECTOR as usize];
    let pvd = 16 * SECTOR as usize;
    bytes[pvd..pvd + 7].copy_from_slice(&[1, b'C', b'D', b'0', b'0', b'1', 1]);
    bytes[pvd + 0x28..pvd + 0x2f].copy_from_slice(b"FIXTURE");
    let root = record(&[0], 20, 2048, true);
    bytes[pvd + 0x9c..pvd + 0x9c + root.len()].copy_from_slice(&root);
    let boot = record(b"SLUS_212.62;1", 22, 64, false);
    bytes[20 * 2048..20 * 2048 + boot.len()].copy_from_slice(&boot);
    bytes[22 * 2048..22 * 2048 + 64].copy_from_slice(&elf(24));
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
    let source = IsoSource::open(&fixture.0, 2048)?;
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
fn padding_advances_to_next_directory_sector() -> io::Result<()> {
    let mut bytes = vec![0; 4096];
    let a = record(b"A;1", 1, 4, false);
    let b = record(b"B;1", 2, 8, false);
    bytes[..a.len()].copy_from_slice(&a);
    bytes[2048..2048 + b.len()].copy_from_slice(&b);
    let files = parse_root_directory(&bytes, 65536)?;
    assert_eq!(files.len(), 2);
    assert_eq!(files.get("B").map(|e| e.length), Some(8));
    bytes[2048 + 14] ^= 1;
    assert!(parse_root_directory(&bytes, 65536).is_err());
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
fn toc_scan_and_transform_are_bounded() -> io::Result<()> {
    assert_eq!(find_toc_lba(&elf(24))?, 24);
    let mut ambiguous = elf(24);
    ambiguous.extend_from_slice(&elf(25));
    assert!(find_toc_lba(&ambiguous).is_err());
    for n in 0..28 {
        assert!(find_toc_lba(&elf(24)[..n]).is_err());
    }
    assert!(transform_toc(&mut [0; 3]).is_err());
    let mut words: Vec<_> = (0..TOC_ENTRIES * 3).map(|i| i as u32).collect();
    let original = words.clone();
    transform_toc(&mut words)?;
    assert_ne!(words, original);
    transform_toc(&mut words)?;
    assert_eq!(words, original);
    Ok(())
}
#[test]
fn rejects_truncated_image_and_corrupt_pvd() -> io::Result<()> {
    let mut bytes = disc()?;
    bytes[16 * 2048 + 1] = b'X';
    assert!(IsoSource::open(&Fixture::new(&bytes)?.0, 65536).is_err());
    assert!(IsoSource::open(&Fixture::new(&[0; 128])?.0, 65536).is_err());
    let bytes = disc()?;
    assert!(IsoSource::open(&Fixture::new(&bytes[..52 * 2048])?.0, 65536).is_err());
    Ok(())
}

#[test]
fn image_change_requires_reopen_before_reusing_toc() -> io::Result<()> {
    let fixture = Fixture::new(&disc()?)?;
    let source = IsoSource::open(&fixture.0, 65536)?;
    let revision = source.revision()?;
    source.validate_revision(&revision)?;
    let mut file = fs::OpenOptions::new().append(true).open(&fixture.0)?;
    std::io::Write::write_all(&mut file, &[0])?;
    assert!(source.revision().is_err());
    assert!(source.validate_revision(&revision).is_err());
    let reopened = IsoSource::open(&fixture.0, 65536)?;
    assert_ne!(reopened.revision()?, revision);
    Ok(())
}
