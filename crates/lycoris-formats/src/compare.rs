use crate::source::AssetSource;
use std::io;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ComparisonProgress {
    pub files_complete: usize,
    pub files_total: usize,
    pub bytes_complete: u64,
}

/// Return false from `progress` to cancel. Called before reading and after each
/// <=1 MiB pair, including empty files. No entire-file diagnostics are retained.
pub fn compare_sources(
    actual: &dyn AssetSource,
    expected: &dyn AssetSource,
    mut progress: impl FnMut(ComparisonProgress) -> bool,
) -> io::Result<ComparisonProgress> {
    let indices = actual.indices();
    if indices != expected.indices() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "indexed file sets differ",
        ));
    }
    let mut state = ComparisonProgress {
        files_total: indices.len(),
        ..Default::default()
    };
    let cancelled = || io::Error::new(io::ErrorKind::Interrupted, "source comparison cancelled");
    if !progress(state) {
        return Err(cancelled());
    }
    for index in indices {
        let size = actual.size(index)?;
        if size != expected.size(index)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("disk index {} sizes differ", index.0),
            ));
        }
        let mut offset = 0;
        while offset < size {
            let length = (size - offset).min(1024 * 1024);
            let a = actual.read_range(index, offset, length)?;
            let b = expected.read_range(index, offset, length)?;
            if a.len() as u64 != length || b.len() as u64 != length {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "source returned a short range",
                ));
            }
            if let Some(delta) = a.iter().zip(&b).position(|(a, b)| a != b) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "disk index {} differs at byte {}",
                        index.0,
                        offset + delta as u64
                    ),
                ));
            }
            offset += length;
            state.bytes_complete = state
                .bytes_complete
                .checked_add(length)
                .ok_or_else(|| io::Error::other("comparison byte counter overflow"))?;
            if !progress(state) {
                return Err(cancelled());
            }
        }
        state.files_complete += 1;
        if !progress(state) {
            return Err(cancelled());
        }
    }
    Ok(state)
}
