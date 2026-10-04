use super::*;
#[derive(Clone, Copy)]
enum NativeBuild {
    Usa,
    Debug,
    Japan,
}
struct NativeImages(std::path::PathBuf);
impl AssetSource for NativeImages {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![
            DiskIndex(27),
            DiskIndex(28),
            DiskIndex(29),
            DiskIndex(30),
            DiskIndex(31),
        ]
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        Ok(self.bytes(index)?.len() as u64)
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self.bytes(index)?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("range overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}
impl NativeImages {
    fn for_build(build: NativeBuild) -> Option<Self> {
        let root = std::env::var_os("LYCORIS_OVERLAY_FIXTURES").map(std::path::PathBuf::from)?;
        let directory = root.join(match build {
            NativeBuild::Usa => "eng",
            NativeBuild::Debug => "debug",
            NativeBuild::Japan => "jpn",
        });
        directory.is_dir().then_some(Self(directory))
    }
    fn bytes(&self, index: DiskIndex) -> io::Result<Vec<u8>> {
        let filename = match index.0 {
            27 => "0027 - step1_00.bin",
            28 => "0028 - step1_01.bin",
            29 => "0029 - step1_02.bin",
            30 => "0030 - step2_00.bin",
            31 => "0031 - step2_01.bin",
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        std::fs::read(self.0.join(filename))
    }
}
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_disc_source_prepares_title_and_battle_preload_without_task_rows() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = super::super::SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    for (number, disk, overlay_index) in [(1, 27, 2), (4, 29, 4), (5, 31, 6)] {
        let artifact = assets
            .prepare_process_task(number)?
            .expect("source task image");
        assert_eq!(
            (artifact.number, artifact.disk, artifact.overlay_index),
            (number, disk, overlay_index)
        );
    }
    Ok(())
}

#[test]
fn native_task_images_are_verified_without_starting_tasks() -> io::Result<()> {
    // Direct provider calls prove source availability; no runtime task row
    // or readiness bit is constructed or published by this test.
    for (build, lengths) in [
        (NativeBuild::Usa, [111488, 260096, 153600, 475392]),
        (NativeBuild::Debug, [115328, 277504, 167424, 625536]),
        (NativeBuild::Japan, [116608, 264448, 153088, 474752]),
    ] {
        let Some(source) = NativeImages::for_build(build) else {
            eprintln!("skipped: optional task images absent; set LYCORIS_OVERLAY_FIXTURES");
            continue;
        };
        let mut hashes = std::collections::BTreeSet::new();
        for ((number, disk, overlay_index), len) in [(1, 27, 2), (2, 28, 3), (3, 30, 5), (4, 29, 4)]
            .into_iter()
            .zip(lengths)
        {
            let artifact = prepare(&source, number)?.expect("native source task image");
            assert_eq!(
                (
                    artifact.number,
                    artifact.disk,
                    artifact.overlay_index,
                    artifact.decoded.len()
                ),
                (number, disk, overlay_index, len)
            );
            assert!(hashes.insert(artifact.sha256));
        }
        assert!(prepare(&source, 7)?.is_none());
        let results = prepare(&source, 5)?.expect("native results overlay");
        assert_eq!(
            (results.number, results.disk, results.overlay_index),
            (5, 31, 6)
        );
        assert!(hashes.insert(results.sha256));
        if matches!(build, NativeBuild::Usa) {
            assert_eq!(results.decoded.len(), 0xbe80);
            assert_eq!(
                u32::from_le_bytes(results.decoded[8..12].try_into().unwrap()),
                0x3f5800
            );
            assert_eq!(
                u32::from_le_bytes(results.decoded[12..16].try_into().unwrap()),
                0xbc40
            );
            assert_eq!(
                u32::from_le_bytes(results.decoded[16..20].try_into().unwrap()),
                0x200
            );
        }
    }
    Ok(())
}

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
