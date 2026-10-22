use super::*;

#[test]
fn results_task_admission_uses_disc31_and_refuses_wrong_overlay_identity_and_truncated_segments()
-> io::Result<()> {
    struct Source(Vec<u8>);
    impl AssetSource for Source {
        fn indices(&self) -> Vec<DiskIndex> {
            vec![DiskIndex(31)]
        }
        fn size(&self, index: DiskIndex) -> io::Result<u64> {
            assert_eq!(index, DiskIndex(31));
            Ok(self.0.len() as u64)
        }
        fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            assert_eq!(
                (index, offset, length),
                (DiskIndex(31), 0, self.0.len() as u64)
            );
            Ok(self.0.clone())
        }
    }
    let mut source = Source(vec![0; 0x68]);
    for (offset, word) in [(4, 6u32), (8, 0x3f5800), (12, 0x20), (16, 8)] {
        source.0[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    }
    let artifact = prepare(&source, 5)?.expect("admitted results source");
    assert_eq!(
        (artifact.number, artifact.disk, artifact.overlay_index),
        (5, 31, 6)
    );
    source.0[4..8].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(
        prepare(&source, 5).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    source.0[4..8].copy_from_slice(&6u32.to_le_bytes());
    source.0.pop();
    assert_eq!(
        prepare(&source, 5).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}
