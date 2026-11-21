use super::*;

/// In-memory disc: the datacenter index (disk 5) and the voice file (0xB4).
struct Source(BTreeMap<DiskIndex, Vec<u8>>);

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Ok(SourceRevision::Folder {
            root: PathBuf::new(),
            files: Vec::new(),
        })
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.0.keys().copied().collect()
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        self.0
            .get(&index)
            .map(|bytes| bytes.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture file absent"))
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self
            .0
            .get(&index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture file absent"))?;
        let start = offset as usize;
        bytes
            .get(start..start + length as usize)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "fixture range"))
    }
}

fn kods(control: u32, words: &[u32]) -> Vec<u8> {
    let mut out = b"Kods".to_vec();
    out.extend_from_slice(&control.to_le_bytes());
    for word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

/// Kind 3 (voice) only. Its byte offsets are [0, 0, 16]: alias 7 sizes to
/// zero against its successor, as a modded table's separators do, and
/// alias 9 owns the 16 bytes before the terminator.
fn source() -> Source {
    // The voice table is outer entry 0x20 - 2; every other entry is empty.
    let mut outer = vec![u32::MAX; 31];
    outer[30] = 0;
    let mut index = kods(31, &outer);
    index.extend(kods(3 | 0x2000_0000, &[0, 0, 16, 7, 9, 0]));
    Source(BTreeMap::from([
        (DiskIndex(5), index),
        (DiskIndex(0xb4), vec![0; 16]),
    ]))
}

#[test]
fn zero_sized_and_missing_file_sources_prepare_as_absent_admissions() -> io::Result<()> {
    let source = source();
    let mut index = None;
    // A zero size answers like a missing alias.
    assert!(read_indexed(&source, &mut index, 3, 7)?.is_none());
    assert!(read_indexed(&source, &mut index, 3, 11)?.is_none());
    assert_eq!(
        read_indexed(&source, &mut index, 3, 9)?.map(|bytes| bytes.len()),
        Some(16)
    );
    let mut cache = Cache::default();
    for alias in [7, 11] {
        let admission = cache
            .prepare(&source, -1, 3, alias, None, None, [None; 3])?
            .expect("a file source with no body is an answer, not a gap");
        assert!(admission.is_absent());
        assert_eq!(
            (admission.slot, admission.kind, admission.alias),
            (-1, 3, alias)
        );
        assert!(admission.vocal.is_none() && admission.alternates.iter().all(Option::is_none));
        admission.validate()?;
    }
    // A resident bank has no absent form; it stays unprepared.
    assert!(
        cache
            .prepare(&source, 2, 3, 7, None, None, [None; 3])?
            .is_none()
    );
    Ok(())
}
