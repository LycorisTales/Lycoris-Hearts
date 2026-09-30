use lycoris_core::DiskIndex;
use lycoris_formats::{
    source::AssetSource,
    vfs::{Address, Step, Vfs},
};
use std::io;
struct Source(Vec<u8>);
impl AssetSource for Source {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(1)]
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read_range(&self, _: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        Ok(self.0[offset as usize..(offset + length) as usize].to_vec())
    }
}
#[test]
fn path_syntax_and_limits() -> io::Result<()> {
    let a: Address = "1209#0.1/1~0:5".parse()?;
    assert_eq!(a.disk, DiskIndex(1209));
    assert_eq!(a.region, Some((0, Some(1))));
    assert_eq!(
        a.steps,
        [Step::Internal(1), Step::Decompress(0), Step::Segment(5)]
    );
    for text in [
        "",
        "-1",
        "4294967296",
        "1/",
        "1#9",
        "1#0.",
        "1~",
        "1x2",
        "1/é",
        "1 ",
        "1#0#1",
    ] {
        assert!(text.parse::<Address>().is_err(), "{text}");
    }
    assert!(format!("1{}", "/0".repeat(65)).parse::<Address>().is_err());
    Ok(())
}
#[test]
fn internal_decode_and_segment_selection() -> io::Result<()> {
    let mut package = b"FPS\0".to_vec();
    for word in [3u32, 0, 0] {
        package.extend_from_slice(&word.to_le_bytes());
    }
    package.extend_from_slice(b"abc");
    let mut bytes = b"Kods".to_vec();
    for word in [2u32, 0, u32::MAX] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(b"SLZ\0");
    for word in [package.len() as u32, package.len() as u32, 0] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&package);
    bytes.extend_from_slice(b"outer padding");
    let source = Source(bytes);
    let mut vfs = Vfs::new(&source, 4096);
    assert_eq!(vfs.read(&"1/0~0:0".parse()?)?, package);
    assert!(vfs.read(&"1/1".parse()?).is_err());
    assert!(vfs.read(&"1/0~1".parse()?).is_err());
    assert!(vfs.read(&"1/0~0:1".parse()?).is_err());
    assert!(Vfs::new(&source, 1).read(&"1".parse()?).is_err());
    Ok(())
}
