//! Preparation-boundary metadata revisions, never invoked from simulation/audio.
//! Not a cryptographic identity: restored timestamps require a new source session.
use lycoris_core::DiskIndex;
use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct FileRevision {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: SystemTime,
    pub created: Option<SystemTime>,
}
impl FileRevision {
    pub fn capture(path: &Path) -> io::Result<Self> {
        let path = fs::canonicalize(path)?;
        let metadata = fs::metadata(&path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "revision input is not a file",
            ));
        }
        Ok(Self {
            path,
            bytes: metadata.len(),
            modified: metadata.modified()?,
            created: metadata.created().ok(),
        })
    }
    pub fn validate(&self) -> io::Result<()> {
        if Self::capture(&self.path)? != *self {
            return Err(changed());
        }
        Ok(())
    }
}
pub(crate) fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "source changed; reopen and prepare again",
    )
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub enum SourceRevision {
    Iso(FileRevision),
    Folder {
        root: PathBuf,
        files: Vec<(DiskIndex, FileRevision)>,
    },
    /// A base source with mods applied (`lycoris-mods`): the base's revision
    /// and the active mod set's fingerprint, so preparation caches drop when
    /// the mods change.
    Modded {
        base: Box<SourceRevision>,
        mods: [u8; 32],
    },
}

impl SourceRevision {
    /// The revision of the files on disk, below any mod layer.
    pub fn base(&self) -> &SourceRevision {
        match self {
            Self::Modded { base, .. } => base.base(),
            other => other,
        }
    }
}

/// Every semantic or compiler/layout change must invalidate prepared data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreparedCacheIdentity {
    pub source: SourceRevision,
    pub product_code: String,
    pub semantic_version: String,
    pub layout_version: u32,
}
